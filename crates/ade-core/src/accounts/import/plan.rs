use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use ade_platform::FileId;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    store::{
        AccountRecord, ProjectRecord, Store,
        account_import::{PendingRole, RoleWrite},
    },
    wire::{
        accounts::{
            AccountBinding, AccountClient, AccountKind, AccountProjectEntry,
            AccountProjectSettings, ImportAccountChoice, ImportAccountOption, ImportAccountRow,
            ImportChoices, ImportPinChoice, ImportPinRow, ImportPreview, ImportProject,
            ImportRoleChoice, ImportRoleRow, ResolvedBy,
        },
        agents::{AdapterRole, AdapterRoleState},
        control::{ControlRole, ControlSet},
        projects::ProjectState,
    },
};

use super::super::{Home, Service, new_account, now, timestamp};
use super::{
    ImportError, ImportResult,
    input::{Inputs, rows},
};

pub(super) struct Ids {
    preview: String,
    accounts: Vec<String>,
    roles: Vec<String>,
}

impl Ids {
    pub(super) fn new(inputs: &Inputs) -> Self {
        let ids = |len| (0..len).map(|_| Uuid::now_v7().to_string()).collect();
        Self {
            preview: Uuid::now_v7().to_string(),
            accounts: ids(rows(&inputs.accounts, "accounts").len()),
            roles: ids(rows(&inputs.compact, "sessions").len()),
        }
    }
}

pub(super) struct Plan {
    pub at: i64,
    pub view: ImportPreview,
    pub paths: Vec<FileId>,
    pub accounts: Vec<(AccountRecord, bool)>,
    pub pins: Vec<AccountProjectSettings>,
    pub roles: Vec<RoleWrite>,
}

pub(super) fn build(
    service: &Service,
    store: &Store,
    inputs: &Inputs,
    ids: &Ids,
    choices: &ImportChoices,
) -> ImportResult<Plan> {
    let source_accounts = rows(&inputs.accounts, "accounts");
    let source_pins = rows(&inputs.accounts, "projects");
    let source_roles = rows(&inputs.compact, "sessions");
    if choices.accounts.len() > source_accounts.len()
        || choices.pins.len() > source_pins.len()
        || choices.roles.len() > source_roles.len()
    {
        return Err(ImportError::Decision("unknown_row"));
    }
    let live = store.accounts()?;
    let projects: Vec<_> = store
        .projects(false)?
        .into_iter()
        .filter(|project| project_current(service, project))
        .collect();
    let at = now();
    let mut plan = Plan {
        at,
        view: ImportPreview {
            preview_id: ids.preview.clone(),
            ready: false,
            accounts: vec![],
            pins: vec![],
            roles: vec![],
            projects: projects
                .iter()
                .map(|project| ImportProject {
                    id: project.id.clone(),
                    name: project.name.clone(),
                })
                .collect(),
            account_options: vec![],
            not_imported: inputs.not_imported.clone(),
        },
        paths: projects
            .iter()
            .map(|project| project.file_id.clone())
            .collect(),
        accounts: vec![],
        pins: vec![],
        roles: vec![],
    };
    let mut accounts = Accounts {
        service,
        store,
        live: &live,
        source: source_accounts,
        choices: &choices.accounts,
        switch_at: percent(&inputs.accounts["claudeSwitchAtPct"]).map(|value| value.floor() as u8),
        ids: &ids.accounts,
        at,
    }
    .build(&mut plan)?;
    let paused_ids: HashSet<_> = source_accounts
        .iter()
        .filter(|row| paused(row))
        .filter_map(|row| row["id"].as_str())
        .collect();
    let pins = Pins {
        service,
        store,
        projects: &projects,
        accounts: &accounts,
    };
    let pin_matches = pins.build(source_pins, &choices.pins, &mut plan)?;

    // Unavailable, held or explicitly skipped source accounts cannot become role preferences.
    let unavailable: HashSet<_> = accounts
        .iter()
        .filter(|(source, account)| paused_ids.contains(*source) || !account.available)
        .map(|(_, account)| account.id.clone())
        .collect();
    accounts.retain(|source, _| !paused_ids.contains(source));
    let options: HashMap<_, _> = live
        .iter()
        .filter(|row| {
            !unavailable.contains(&row.account.id) && row.account.limit_ceiling_percent != Some(0)
        })
        .filter(|row| account_current(service, row))
        .map(|row| (row.account.id.clone(), Candidate::live(row)))
        .chain(
            accounts
                .values()
                .filter(|candidate| candidate.available)
                .map(|candidate| (candidate.selection.clone(), candidate.clone())),
        )
        .collect();

    let roles = Roles {
        service,
        store,
        projects: &projects,
        compact_projects: rows(&inputs.compact, "projects"),
        paused_projects: source_pins
            .iter()
            .zip(&pin_matches)
            .filter(|(row, _)| paused(row))
            .filter_map(|(_, project)| *project)
            .collect(),
        options: &options,
        ids: &ids.roles,
        pin_matches: &pin_matches,
        source_pins,
        accounts: &accounts,
        at,
    };
    roles.build(source_roles, &choices.roles, &mut plan)?;
    plan.view.account_options = options
        .into_values()
        .map(|candidate| ImportAccountOption {
            selection: candidate.selection,
            label: candidate.label,
            client: candidate.client,
            home: candidate.home,
        })
        .collect();
    plan.view
        .account_options
        .sort_by(|a, b| a.label.cmp(&b.label).then(a.selection.cmp(&b.selection)));
    plan.view.ready = choices.holds_reviewed
        && plan.view.accounts.iter().all(|row| row.issue.is_none())
        && plan.view.pins.iter().all(|row| row.issue.is_none())
        && plan.view.roles.iter().all(|row| row.issue.is_none());
    Ok(plan)
}

#[derive(Clone)]
struct Candidate {
    id: String,
    selection: String,
    client: AccountClient,
    label: String,
    home: String,
    available: bool,
}

impl Candidate {
    fn live(row: &AccountRecord) -> Self {
        let account = &row.account;
        Self {
            id: account.id.clone(),
            selection: account.id.clone(),
            client: account.client,
            label: account.label.clone(),
            home: account.home.path.clone(),
            available: account.limit_ceiling_percent != Some(0),
        }
    }
}

type SourceAccounts<'a> = HashMap<&'a str, Candidate>;

struct Accounts<'a> {
    service: &'a Service,
    store: &'a Store,
    live: &'a [AccountRecord],
    source: &'a [Value],
    choices: &'a [ImportAccountChoice],
    switch_at: Option<u8>,
    ids: &'a [String],
    at: i64,
}

impl<'a> Accounts<'a> {
    fn build(&self, plan: &mut Plan) -> ImportResult<SourceAccounts<'a>> {
        let default_choice = ImportAccountChoice::default();
        let mut home_counts = HashMap::new();
        let mut records = Vec::new();
        for (index, source) in self.source.iter().enumerate() {
            let choice = self.choices.get(index).unwrap_or(&default_choice);
            let client = match source["client"].as_str() {
                Some("claude") => AccountClient::ClaudeCode,
                Some("codex") => AccountClient::Codex,
                Some("qwen") => AccountClient::QwenCode,
                Some("agy") => AccountClient::Antigravity,
                Some("openai-api") => AccountClient::Codex,
                _ => {
                    return Err(ImportError::source(
                        "accounts.json",
                        format!("/accounts/{index}/client"),
                        "unknown_client",
                    ));
                }
            };
            let deferred = source.get("api").is_some() || source["client"] == "openai-api";
            let replacement = client == AccountClient::QwenCode && source.get("keyFile").is_some();
            let home = (!deferred)
                .then(|| self.home(client, source, choice, replacement))
                .flatten();
            if !choice.skip
                && let Some(home) = &home
            {
                *home_counts.entry(home.file_id.clone()).or_insert(0) += 1;
            }
            records.push((source, choice, client, deferred, replacement, home));
        }
        let mut client_new = HashMap::<_, Vec<_>>::new();
        let mut mapped = HashMap::new();
        for (index, (source, choice, client, deferred, replacement, home)) in
            records.into_iter().enumerate()
        {
            let id = source["id"].as_str().expect("validated ID");
            let mut row = ImportAccountRow {
                source_id: id.into(),
                label: choice.label.clone().unwrap_or_else(|| id.into()),
                client: (source["client"] != "openai-api").then_some(client),
                home: home.as_ref().map(|home| home.canonical.as_str().into()),
                disposition: "new".into(),
                issue: None,
                review: replacement || source.get("credits").is_some(),
                replacement_required: replacement,
                paused: paused(source),
                kind: choice.kind,
                overage: choice.overage,
                current_ceiling: None,
                reserve_ceiling: percent(&source["reservePct"])
                    .filter(|value| *value > 0.0)
                    .map(|value| (100.0 - value).floor() as u8),
                switch_ceiling: (client == AccountClient::ClaudeCode)
                    .then_some(self.switch_at)
                    .flatten(),
                ceiling: choice.ceiling,
                is_default: false,
            };
            if deferred {
                row.disposition = "deferred".into();
            } else if choice.skip {
                row.disposition = "skipped".into();
            } else {
                row.issue = (match home {
                    Some(home) => {
                        plan.paths.push(home.file_id.clone());
                        self.record(
                            index,
                            &mut row,
                            home,
                            choice,
                            &home_counts,
                            &mut client_new,
                            plan,
                            &mut mapped,
                        )?
                    }
                    None if replacement => Some("replacement_required"),
                    None => Some("home_unavailable"),
                })
                .map(str::to_owned);
            }
            plan.view.accounts.push(row);
        }
        for (client, candidates) in client_new {
            if self.live.iter().any(|row| row.account.client == client) {
                for (_, index, makes_default) in candidates {
                    if makes_default {
                        plan.view.accounts[index].issue = Some("keep_existing_default".into());
                    }
                }
                continue;
            }
            let selected: Vec<_> = candidates
                .iter()
                .filter(|(_, _, default)| *default)
                .collect();
            let chosen = match selected.as_slice() {
                [item] => Some(**item),
                [] if candidates.len() == 1 => candidates.first().copied(),
                _ => None,
            };
            if let Some((write, index, _)) = chosen {
                plan.accounts[write].0.account.is_default = true;
                plan.view.accounts[index].is_default = true;
            } else {
                for (_, index, _) in candidates {
                    plan.view.accounts[index].issue = Some("choose_client_default".into());
                }
            }
        }
        Ok(mapped)
    }

    fn home(
        &self,
        client: AccountClient,
        value: &Value,
        choice: &ImportAccountChoice,
        replacement: bool,
    ) -> Option<Home> {
        let paths = &self.service.platform.paths;
        let path = if replacement {
            let row = self.live.iter().find(|row| {
                Some(&row.account.id) == choice.replacement.as_ref() && row.account.client == client
            })?;
            Path::new(&row.account.home.path).to_owned()
        } else if client == AccountClient::Antigravity {
            client.owner_paths(None, paths.home()).into_iter().next()?
        } else {
            let field = match client {
                AccountClient::ClaudeCode => "configDir",
                AccountClient::Codex => "codexHome",
                AccountClient::QwenCode => "qwenHome",
                _ => return None,
            };
            absolute_path(value[field].as_str()?, paths.home())?
        };
        self.service
            .inspect_home_metadata(path.to_str()?, client, "account.import.preview", false)
            .ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        index: usize,
        view: &mut ImportAccountRow,
        home: Home,
        choice: &ImportAccountChoice,
        counts: &HashMap<FileId, usize>,
        new: &mut HashMap<AccountClient, Vec<(usize, usize, bool)>>,
        plan: &mut Plan,
        mapped: &mut SourceAccounts<'a>,
    ) -> ImportResult<Option<&'static str>> {
        if counts[&home.file_id] > 1 {
            return Ok(Some("duplicate_home"));
        }
        let existing = self
            .live
            .iter()
            .find(|row| row.canonical == home.canonical || row.file_id == home.file_id);
        let client = view.client.expect("supported account row");
        if let Some(row) = existing {
            if row.account.client != client {
                return Ok(Some("home_taken"));
            }
            if row.canonical != home.canonical || row.file_id != home.file_id {
                return Ok(Some("home_changed"));
            }
            view.disposition = "reuse".into();
            view.label.clone_from(&row.account.label);
            view.kind = Some(row.account.kind);
            view.overage = Some(row.account.overage);
            view.is_default = row.account.is_default;
            view.current_ceiling = row.account.limit_ceiling_percent;
        } else if self
            .store
            .import_removed_home(home.canonical.as_str(), home.file_id.as_str())?
        {
            return Ok(Some("removed_account"));
        } else if client == AccountClient::Antigravity
            && (home.location != crate::wire::accounts::HomeLocation::ClientDefault
                || self.live.iter().any(|row| row.account.client == client))
        {
            return Ok(Some("fixed_home"));
        }
        if view.review && !choice.reviewed {
            return Ok(Some("review_deferred_policy"));
        }
        if view.paused
            && (view.kind != Some(AccountKind::Subscription) || choice.ceiling != Some(0))
        {
            return Ok(Some("hold_requires_zero_or_skip"));
        }
        if choice
            .ceiling
            .is_some_and(|cap| cap > 100 || view.kind != Some(AccountKind::Subscription))
        {
            return Ok(Some("invalid_ceiling"));
        }
        let mut record = if let Some(row) = existing {
            if choice.make_default && !row.account.is_default {
                return Ok(Some("keep_existing_default"));
            }
            row.clone()
        } else {
            if view.label.trim().is_empty()
                || view.label.chars().count() > 80
                || view.label.contains(char::is_control)
            {
                return Ok(Some("invalid_account_label"));
            }
            let (Some(kind), Some(overage)) = (choice.kind, choice.overage) else {
                return Ok(Some("choose_kind_overage"));
            };
            let mut row = new_account(client, view.label.clone(), kind, home, self.at);
            row.account.id.clone_from(&self.ids[index]);
            row.account.overage = overage;
            new.entry(client)
                .or_default()
                .push((plan.accounts.len(), index, choice.make_default));
            row
        };
        view.ceiling = choice.ceiling.or(view.current_ceiling);
        record.account.limit_ceiling_percent = view.ceiling;
        let mut candidate = Candidate::live(&record);
        candidate.selection = format!("source:{index}");
        let id = self.source[index]["id"].as_str().expect("validated ID");
        mapped.insert(id, candidate);
        if existing.is_none() || view.ceiling != view.current_ceiling {
            record.touch(self.at);
            plan.accounts.push((record, existing.is_none()));
        }
        Ok(None)
    }
}

fn absolute_path(value: &str, home: &Path) -> Option<std::path::PathBuf> {
    if value == "~" {
        return Some(home.to_owned());
    }
    if let Some(path) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return Some(home.join(path));
    }
    Path::new(value).is_absolute().then(|| value.into())
}

fn percent(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| (0.0..=100.0).contains(value))
}

fn paused(value: &Value) -> bool {
    value["paused"]
        .as_str()
        .is_some_and(|reason| !reason.is_empty())
}

fn project_current(service: &Service, project: &ProjectRecord) -> bool {
    let paths = &service.platform.paths;
    project.state == ProjectState::Ok
        && paths.canonicalize(Path::new(&project.path)).ok().as_ref()
            == Some(&project.canonical_path)
        && paths
            .file_id(project.canonical_path.as_path())
            .ok()
            .as_ref()
            == Some(&project.file_id)
}

fn account_current(service: &Service, row: &AccountRecord) -> bool {
    let paths = &service.platform.paths;
    paths
        .canonicalize(Path::new(&row.account.home.path))
        .ok()
        .as_ref()
        == Some(&row.canonical)
        && paths.file_id(row.canonical.as_path()).ok().as_ref() == Some(&row.file_id)
        && row.canonical.as_path().is_dir()
}

struct Pins<'a, 'b> {
    service: &'a Service,
    store: &'a Store,
    projects: &'a [ProjectRecord],
    accounts: &'b SourceAccounts<'a>,
}

impl<'a> Pins<'a, '_> {
    fn build(
        &self,
        source: &[Value],
        choices: &[ImportPinChoice],
        plan: &mut Plan,
    ) -> ImportResult<Vec<Option<&'a ProjectRecord>>> {
        let mut counts = HashMap::new();
        let matches: Vec<_> = source
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let project = row["root"]
                    .as_str()
                    .and_then(|root| match_project(self.service, self.projects, root));
                if let Some(project) = project
                    && !choices.get(index).is_some_and(|choice| choice.skip)
                {
                    *counts.entry(project.id.as_str()).or_insert(0) += 1;
                }
                project
            })
            .collect();
        let default = ImportPinChoice::default();
        for (index, (row, project)) in source.iter().zip(&matches).enumerate() {
            let choice = choices.get(index).unwrap_or(&default);
            let mut pin = ImportPinRow {
                name: row["name"].as_str().expect("validated name").into(),
                project_id: project.map(|project| project.id.clone()),
                disposition: "keep".into(),
                issue: None,
                original: rows(row, "accounts")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                reduced: vec![],
                current: vec![],
                current_share: None,
                share: None,
            };
            if choice.skip || row.get("root").is_none() {
                pin.disposition = "skipped".into();
            } else if paused(row) {
                pin.issue = Some("project_paused".into());
            } else if let Some(project) = project {
                if counts[project.id.as_str()] > 1 {
                    pin.issue = Some("duplicate_project".into());
                } else {
                    self.settings(&mut pin, &project.id, choice, plan)?;
                }
            } else {
                pin.issue = Some("project_unavailable".into());
            }
            plan.view.pins.push(pin);
        }
        Ok(matches)
    }

    fn settings(
        &self,
        pin: &mut ImportPinRow,
        project: &str,
        choice: &ImportPinChoice,
        plan: &mut Plan,
    ) -> ImportResult<()> {
        let saved = self.store.project_accounts(project)?;
        let mut settings = saved.clone();
        pin.current_share = saved.limit_share_percent;
        pin.share = choice.share.or(saved.limit_share_percent);
        let mut seen = HashSet::new();
        let candidates: Vec<_> = pin
            .original
            .iter()
            .filter_map(|source| {
                let candidate = self.accounts.get(source.as_str())?;
                (candidate.available && seen.insert(&candidate.id)).then_some((source, candidate))
            })
            .collect();
        pin.reduced = candidates
            .iter()
            .map(|(source, _)| (*source).clone())
            .collect();
        let live = self.store.accounts()?;
        pin.current = saved
            .allowed
            .iter()
            .map(|entry| {
                live.iter()
                    .find(|row| row.account.id == entry.account_id)
                    .map_or_else(|| entry.account_id.clone(), |row| row.account.label.clone())
            })
            .collect();
        if candidates.is_empty() {
            pin.issue = Some("pin_empty".into());
            return Ok(());
        }
        if candidates.len() != pin.original.len() && !(choice.reduced && choice.apply) {
            pin.issue = Some("confirm_reduced_pin".into());
            return Ok(());
        }
        if choice.share.is_some_and(|share| share > 100) {
            pin.issue = Some("invalid_share".into());
            return Ok(());
        }
        if choice.apply {
            settings.allowed = candidates
                .into_iter()
                .map(|(_, candidate)| AccountProjectEntry {
                    account_id: candidate.id.clone(),
                    client: Some(candidate.client),
                    spend_cap: saved
                        .allowed
                        .iter()
                        .find(|entry| entry.account_id == candidate.id)
                        .and_then(|entry| entry.spend_cap.clone()),
                })
                .collect();
        }
        settings.limit_share_percent = pin.share;
        if settings != saved {
            pin.disposition = "update".into();
            plan.pins.push(settings);
        } else if choice.apply {
            pin.disposition = "unchanged".into();
        }
        Ok(())
    }
}

fn match_project<'a>(
    service: &Service,
    projects: &'a [ProjectRecord],
    root: &str,
) -> Option<&'a ProjectRecord> {
    let path = Path::new(root);
    if !path.is_absolute() {
        return None;
    }
    let canonical = service.platform.paths.canonicalize(path).ok()?;
    let mut matches = projects
        .iter()
        .filter(|project| project.canonical_path == canonical);
    let matched = matches.next()?;
    matches.next().is_none().then_some(matched)
}

struct Roles<'a, 'b> {
    service: &'a Service,
    store: &'a Store,
    projects: &'a [ProjectRecord],
    compact_projects: &'a [Value],
    paused_projects: Vec<&'a ProjectRecord>,
    options: &'a HashMap<String, Candidate>,
    ids: &'a [String],
    pin_matches: &'a [Option<&'a ProjectRecord>],
    source_pins: &'a [Value],
    accounts: &'b SourceAccounts<'a>,
    at: i64,
}

impl Roles<'_, '_> {
    fn build(
        &self,
        source: &[Value],
        choices: &[ImportRoleChoice],
        plan: &mut Plan,
    ) -> ImportResult<()> {
        let mut counts = HashMap::new();
        let default = ImportRoleChoice::default();
        let mut rows = Vec::new();
        for (index, source) in source.iter().enumerate() {
            let choice = choices.get(index).unwrap_or(&default);
            let title = source["role"].as_str().expect("validated title");
            let (suggested_key, ambiguous) = seat_key(title);
            let key = choice.key.clone().unwrap_or(suggested_key);
            let project = self.project(source, choice);
            if !choice.skip
                && let Some(project) = project
            {
                *counts
                    .entry((project.id.as_str(), key.clone()))
                    .or_insert(0) += 1;
            }
            rows.push((
                source,
                choice,
                project,
                ImportRoleRow {
                    title: title.into(),
                    session_id: source["sessionId"]
                        .as_str()
                        .expect("validated session ID")
                        .into(),
                    source_revision: role_source_revision(source),
                    project_id: project.map(|project| project.id.clone()),
                    seat: ControlSet::for_owner_key(&key),
                    key,
                    disposition: "new".into(),
                    issue: (ambiguous && choice.key.is_none()).then(|| "ambiguous_seat".into()),
                    suggested_account: None,
                    selected_account: choice.account.clone(),
                    effort_deferred: source.get("effort").is_some(),
                },
            ));
        }
        let existing = self.store.roles(None, false)?;
        for (index, (source, choice, project, mut view)) in rows.into_iter().enumerate() {
            if choice.skip {
                view.disposition = "skipped".into();
                view.issue = None;
            } else if let Some(project) = project {
                view.suggested_account = self.suggest(project);
                if self
                    .paused_projects
                    .iter()
                    .any(|item| item.id == project.id)
                {
                    view.issue = Some("project_paused".into());
                } else if view.issue.is_none() {
                    view.issue = (if counts[&(project.id.as_str(), view.key.clone())] > 1 {
                        Some("duplicate_role_key")
                    } else if view.key == "agent"
                        || self.service.platform.paths.check_slug(&view.key).is_err()
                    {
                        Some("invalid_role_key")
                    } else if choice.key.is_none()
                        || view.title.trim().is_empty()
                        || view.title.chars().count() > 100
                    {
                        Some("confirm_role_key")
                    } else if let Some(account) = choice
                        .account
                        .as_ref()
                        .and_then(|key| self.options.get(key))
                    {
                        let old = existing
                            .iter()
                            .find(|role| role.project_id == project.id && role.key == view.key);
                        self.record(index, &mut view, source, old, account, plan)?
                    } else {
                        Some("choose_role_account")
                    })
                    .map(str::to_owned);
                }
            } else {
                view.issue = Some(if source.get("project").is_some() {
                    "source_project_unavailable".into()
                } else {
                    "choose_role_project".into()
                });
            }
            plan.view.roles.push(view);
        }
        Ok(())
    }

    fn project<'a>(&'a self, row: &Value, choice: &ImportRoleChoice) -> Option<&'a ProjectRecord> {
        if let Some(root) = row["project"].as_str() {
            let count = self
                .compact_projects
                .iter()
                .filter(|project| project["root"] == root)
                .count();
            (count == 1)
                .then(|| match_project(self.service, self.projects, root))
                .flatten()
        } else {
            self.projects
                .iter()
                .find(|project| Some(&project.id) == choice.project_id.as_ref())
        }
    }

    fn suggest(&self, project: &ProjectRecord) -> Option<String> {
        self.source_pins
            .iter()
            .zip(self.pin_matches)
            .filter(|(pin, matches)| {
                !paused(pin) && matches.is_some_and(|candidate| candidate.id == project.id)
            })
            .flat_map(|(pin, _)| rows(pin, "accounts"))
            .filter_map(Value::as_str)
            .filter_map(|source| self.accounts.get(source))
            .find(|candidate| self.options.contains_key(&candidate.selection))
            .map(|candidate| candidate.selection.clone())
    }

    fn record(
        &self,
        index: usize,
        view: &mut ImportRoleRow,
        source: &Value,
        existing: Option<&AdapterRole>,
        account: &Candidate,
        plan: &mut Plan,
    ) -> ImportResult<Option<&'static str>> {
        let mut read_paths = Vec::new();
        for entry in rows(source, "read") {
            let path = entry
                .as_str()
                .or_else(|| entry["path"].as_str())
                .expect("validated path");
            let Some(path) = absolute_path(path, self.service.platform.paths.home()) else {
                return Ok(Some("read_path_not_absolute"));
            };
            let Some(path) = path.to_str().filter(|path| !path.contains('\0')) else {
                return Ok(Some("read_path_not_absolute"));
            };
            read_paths.push(path.to_owned());
        }
        let pending = PendingRole {
            client: account.client,
            account_id: account.id.clone(),
            session_id: view.session_id.clone(),
            language: source["language"].as_str().map(str::to_owned),
            read_paths,
        };
        let project_id = view.project_id.clone().expect("matched project");
        let at = timestamp(self.at);
        let mut row = existing.cloned().unwrap_or_else(|| AdapterRole {
            id: self.ids[index].clone(),
            project_id,
            key: view.key.clone(),
            title: view.title.clone(),
            client: account.client,
            model: None,
            effort: None,
            worktree_id: None,
            terminal_id: None,
            session: None,
            history: vec![],
            state: AdapterRoleState::NeverStarted,
            usage: None,
            created_at: at.clone(),
            updated_at: at.clone(),
            removed_at: None,
            standing: None,
            first_prompt_set: None,
            handover: None,
            control: Some(ControlRole::owner(view.seat)),
            recovery: None,
        });
        if self
            .store
            .import_session_holder(&pending.session_id)?
            .is_some_and(|holder| holder != row.id)
        {
            return Ok(Some("session_already_pending"));
        }
        if let Some(existing) = existing {
            let saved = self.store.import_pending_role(&existing.id)?;
            let preference = self.store.role_account(&row.id, account.client)?;
            if row.client != account.client
                || row
                    .control
                    .as_ref()
                    .is_none_or(|control| control.set != view.seat)
            {
                return Ok(Some("role_client_or_set_conflict"));
            }
            if saved.as_ref().is_some_and(|item| {
                item.session_id != pending.session_id || item.client != pending.client
            }) || row.session.as_ref().is_some_and(|session| {
                session.id.as_ref() != Some(&pending.session_id) || session.client != account.client
            }) {
                return Ok(Some("role_session_conflict"));
            }
            if row.model.is_some()
                && row.effort.as_deref().is_some_and(|effort| {
                    source["effort"] == effort
                        && row
                            .client
                            .definition()
                            .capabilities
                            .effort_options
                            .contains(&effort)
                })
            {
                view.effort_deferred = false;
            }
            if saved.as_ref() == Some(&pending) && preference.as_ref() == Some(&account.id) {
                view.disposition = "unchanged".into();
                return Ok(None);
            }
            if row.terminal_id.is_some()
                || !matches!(
                    row.state,
                    AdapterRoleState::Ended | AdapterRoleState::NeverStarted
                )
            {
                return Ok(Some("role_occupied"));
            }
            view.disposition = "reuse".into();
        }
        row.updated_at = at;
        plan.roles.push(RoleWrite {
            row,
            new: existing.is_none(),
            pending,
            binding: AccountBinding {
                client: account.client,
                account_id: account.id.clone(),
                resolved_by: ResolvedBy::Role,
            },
        });
        Ok(None)
    }
}

fn role_source_revision(source: &Value) -> String {
    let read_paths: Vec<_> = rows(source, "read")
        .iter()
        .map(|entry| entry.as_str().or_else(|| entry["path"].as_str()))
        .collect();
    let metadata = json!([
        source["role"],
        source["project"],
        source["language"],
        source["effort"],
        read_paths,
    ]);
    crate::homes::hashing::hex(&Sha256::digest(metadata.to_string().as_bytes()))
}

fn seat_key(title: &str) -> (String, bool) {
    let words: Vec<_> = title
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let pm = words.iter().any(|word| word.eq_ignore_ascii_case("pm"));
    let lead = words.iter().any(|word| word.eq_ignore_ascii_case("lead"));
    let key = match (pm, lead) {
        (true, false) => "pm".into(),
        (false, true) => "lead".into(),
        _ => words
            .iter()
            .filter(|word| word.is_ascii())
            .map(|word| word.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join("-"),
    };
    (key, pm && lead)
}
