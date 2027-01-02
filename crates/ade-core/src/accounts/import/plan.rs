use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use ade_platform::FileId;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    claude::compaction,
    pick,
    store::{
        AccountRecord, ProjectRecord, Store,
        account_import::{PendingRole, PinWrite, RoleWrite, SeatWrite},
        account_plan::{AccountPlan, AccountPlanEntry, AccountPlanMode},
        control::ProjectCompactionSettings,
    },
    wire::{
        accounts::{
            AccountBinding, AccountClient, AccountKind, AccountModelOption, AccountProjectEntry,
            ImportAccountChoice, ImportAccountOption, ImportAccountRow, ImportCandidates,
            ImportChoices, ImportLanguageStatus, ImportModelOutcome, ImportModelStatus,
            ImportOmission, ImportPinChoice, ImportPinPlan, ImportPinRow, ImportPreview,
            ImportProject, ImportQuota, ImportRoleChoice, ImportRoleLanguage, ImportRoleModel,
            ImportRoleRow, ImportRuleChoice, ImportedLanguage, ResolvedBy,
        },
        agents::{AdapterRole, AdapterRoleState, AnswerLanguage, RoleProfile},
        control::{ControlRole, ControlSet},
        projects::{CreateStanding, ProjectState, StandingArea, StandingReason},
    },
};

use super::super::{Home, Service, new_account, now, timestamp};
use super::{
    ImportError, ImportResult,
    input::{Inputs, rows},
    reread, rules,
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

/// What clients list, by the ID of a registered account. Without a list a model stays unchecked.
pub(super) type ModelLists = HashMap<String, ModelList>;

pub(super) struct ModelList {
    pub models: Vec<AccountModelOption>,
    /// Only a current list can say that a model is missing.
    pub current: bool,
}

pub(super) struct Plan {
    pub at: i64,
    pub view: ImportPreview,
    pub paths: Vec<FileId>,
    pub accounts: Vec<(AccountRecord, bool)>,
    pub pins: Vec<PinWrite>,
    pub roles: Vec<RoleWrite>,
    /// Roles that have no language and get the file's, the otherwise unchanged ones included.
    pub languages: Vec<ImportedLanguage>,
    /// Roles whose reread or standing changes, the otherwise unchanged ones included.
    pub seats: Vec<SeatWrite>,
    pub project_rereads: Vec<(String, ProjectCompactionSettings)>,
    pub rules: Option<rules::Taken>,
}

pub(super) fn build(
    service: &Service,
    store: &Store,
    inputs: &Inputs,
    ids: &Ids,
    choices: &ImportChoices,
    models: &ModelLists,
    policy: &rules::Current,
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
            without_effect: inputs.without_effect.clone(),
            rules: None,
            rereads: vec![],
        },
        paths: projects
            .iter()
            .map(|project| project.file_id.clone())
            .collect(),
        accounts: vec![],
        pins: vec![],
        roles: vec![],
        languages: vec![],
        seats: vec![],
        project_rereads: vec![],
        rules: None,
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
    let pin_matches: Vec<_> = source_pins
        .iter()
        .map(|row| match_project(service, &projects, row["root"].as_str()?))
        .collect();
    let rules = rules::build(
        policy,
        &inputs.accounts,
        &plan.view.accounts,
        &accounts
            .iter()
            .map(|(source, account)| (*source, account.id.clone()))
            .collect(),
        &live,
        &pin_matches,
        &choices.rules,
    )?;
    plan.view.rules = rules.view;
    plan.rules = rules.taken;
    let pins = Pins {
        live: &live,
        policy: rules.shown,
        service,
        store,
        accounts: &accounts,
    };
    pins.build(source_pins, &pin_matches, &choices.pins, &mut plan)?;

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
        options: &options,
        ids: &ids.roles,
        pin_matches: &pin_matches,
        source_pins,
        accounts: &accounts,
        models,
        at,
    };
    roles.build(source_roles, &choices.roles, &mut plan)?;
    roles.projects(&choices.rereads, &mut plan)?;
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
    subscription: bool,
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
            subscription: account.kind == AccountKind::Subscription,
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
        // A ceiling that can never be measured is not set anew (accounts.md 4.4); 0 pauses.
        let measured = client.definition().capabilities.use_measured;
        if choice.ceiling.is_some_and(|cap| {
            cap > 100
                || view.kind != Some(AccountKind::Subscription)
                || (!measured && cap > 0 && view.current_ceiling != Some(cap))
        }) {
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
            row.set_person_overage(overage);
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

pub(super) fn absolute_path(value: &str, home: &Path) -> Option<std::path::PathBuf> {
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

pub(super) fn percent(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| (0.0..=100.0).contains(value))
}

pub(super) fn paused(value: &Value) -> bool {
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
    live: &'a [AccountRecord],
    policy: Option<pick::ActivePolicy>,
    service: &'a Service,
    store: &'a Store,
    accounts: &'b SourceAccounts<'a>,
}

impl Pins<'_, '_> {
    fn build(
        &self,
        source: &[Value],
        matches: &[Option<&ProjectRecord>],
        choices: &[ImportPinChoice],
        plan: &mut Plan,
    ) -> ImportResult<()> {
        let mut counts = HashMap::new();
        for (index, project) in matches.iter().enumerate() {
            if let Some(project) = project
                && !choices.get(index).is_some_and(|choice| choice.skip)
            {
                *counts.entry(project.id.as_str()).or_insert(0) += 1;
            }
        }
        let default = ImportPinChoice::default();
        for (index, (row, project)) in source.iter().zip(matches).enumerate() {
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
                omitted: vec![],
                current: vec![],
                plan: None,
                current_share: None,
                share: None,
            };
            if choice.skip || row.get("root").is_none() {
                pin.disposition = "skipped".into();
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
        Ok(())
    }

    fn settings(
        &self,
        pin: &mut ImportPinRow,
        project: &str,
        choice: &ImportPinChoice,
        plan: &mut Plan,
    ) -> ImportResult<()> {
        let saved = self.store.project_account_plan_in_snapshot(project)?;
        let managed = saved.mode == AccountPlanMode::Managed;
        let mut draft = saved.adoption_draft();
        pin.current_share = saved.legacy_share_percent;
        pin.share = choice.share.or(pin.current_share);
        pin.current = draft
            .allowed
            .iter()
            .map(|entry| {
                let id = &entry.account.account_id;
                self.live
                    .iter()
                    .find(|row| &row.account.id == id)
                    .map_or_else(|| id.clone(), |row| row.account.label.clone())
            })
            .collect();

        // An existing overflow entry cannot also be approved as a primary.
        // Leave that pool untouched and show the resulting reduction.
        let overflow: HashSet<_> = draft
            .overflow
            .iter()
            .map(|entry| &entry.account_id)
            .collect();
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for source in &pin.original {
            let reason = match self.accounts.get(source.as_str()) {
                None => "unmapped",
                Some(candidate) if !candidate.available => "zero_ceiling",
                Some(candidate) if overflow.contains(&candidate.id) => "in_overflow",
                Some(candidate) if !seen.insert(&candidate.id) => "duplicate",
                Some(candidate) => {
                    pin.reduced.push(source.clone());
                    candidates.push((source, candidate));
                    continue;
                }
            };
            pin.omitted.push(ImportOmission {
                source_id: source.clone(),
                reason: reason.into(),
            });
        }
        if candidates.is_empty() {
            pin.issue = Some("pin_empty".into());
            return Ok(());
        }
        if candidates.len() != pin.original.len() && !(choice.reduced && choice.apply) {
            pin.issue = Some("confirm_reduced_pin".into());
        }

        let mut edits = HashMap::new();
        for quota in &choice.quotas {
            if quota.limit_share_percent.is_some_and(|v| v > 100)
                || quota.five_hour_share_percent.is_some_and(|v| v > 100)
                || edits.insert(&quota.source_id, quota).is_some()
            {
                pin.issue = Some("invalid_share".into());
                return Ok(());
            }
        }
        if choice.share.is_some_and(|share| share > 100) {
            pin.issue = Some("invalid_share".into());
            return Ok(());
        }
        let mut quotas = Vec::new();
        let mut allowed = Vec::new();
        for (source, candidate) in candidates {
            let retained = draft
                .allowed
                .iter()
                .find(|entry| entry.account.account_id == candidate.id);
            let mut entry = retained.cloned().unwrap_or_else(|| AccountPlanEntry {
                account: AccountProjectEntry {
                    account_id: candidate.id.clone(),
                    client: Some(candidate.client),
                    spend_cap: None,
                },
                limit_share_percent: None,
                five_hour_share_percent: None,
            });
            if candidate.subscription {
                if let Some(quota) = edits.remove(source) {
                    entry.limit_share_percent = quota.limit_share_percent;
                    entry.five_hour_share_percent = quota.five_hour_share_percent;
                } else if !managed || retained.is_none() {
                    // Older previews could supply a single owner-entered weekly percentage.
                    // A repeated import must not reset an edited managed entry.
                    entry.limit_share_percent = choice.share.or(entry.limit_share_percent);
                }
                quotas.push(ImportQuota {
                    source_id: source.clone(),
                    limit_share_percent: entry.limit_share_percent,
                    five_hour_share_percent: entry.five_hour_share_percent,
                });
            }
            allowed.push(entry);
        }
        if !edits.is_empty() {
            pin.issue = Some("invalid_share".into());
            return Ok(());
        }
        draft.allowed = allowed;
        // A pin names its accounts, so the project no longer works on all of them.
        draft.accounts = None;
        let current_auto_move = draft.auto_move;
        draft.auto_move = choice.auto_move.unwrap_or(current_auto_move);
        let Some(policy) = &self.policy else {
            pin.issue = Some("invalid_pick_policy".into());
            return Ok(());
        };
        pin.plan = Some(ImportPinPlan {
            managed,
            current_auto_move,
            auto_move: draft.auto_move,
            quotas,
            candidates: self.by_kind(project, &draft, saved.revision, policy, plan)?,
        });
        if choice.apply && pin.issue.is_none() {
            if managed && draft == saved.plan && choice.auto_move.is_none() {
                pin.disposition = "unchanged".into();
            } else {
                pin.disposition = "update".into();
                plan.pins.push(PinWrite {
                    project_id: project.into(),
                    revision: saved.revision,
                    plan: draft,
                    save_switch: choice.auto_move.is_some(),
                });
            }
        }
        Ok(())
    }

    // C1 can project order before sign-in, but cannot inspect credentials, probe
    // vendors or predict the review subject. Launch rechecks actual eligibility.
    fn by_kind(
        &self,
        project: &str,
        draft: &AccountPlan,
        revision: i64,
        policy: &pick::ActivePolicy,
        plan: &Plan,
    ) -> ImportResult<Vec<ImportCandidates>> {
        use crate::accounts::gate::managed;
        let mut snapshot = pick::Snapshot {
            at: plan.at,
            plan_revision: revision,
            accounts: Vec::new(),
            profiles: Vec::new(),
            capacity_blocks: Vec::new(),
            review: None,
            room_percent: self.service.accounts.limits.room_percent,
            fresh_ms: self.service.accounts.limits.fresh_ms,
        };
        let mut labels = HashMap::new();
        let marks = self.store.account_paces();
        for (id, entry) in managed::entries(draft) {
            let Some(record) = plan
                .accounts
                .iter()
                .map(|(record, _)| record)
                .chain(self.live)
                .find(|row| row.account.id == id)
            else {
                continue;
            };
            let account = &record.account;
            let limits = managed::project(
                self.store,
                record,
                project,
                entry,
                plan.at,
                snapshot.fresh_ms,
            )?;
            if limits.unavailable.is_some() {
                continue;
            }
            labels.insert(id, &account.label);
            let pool = match entry {
                managed::Entry::Primary(_) => pick::Pool::Primary,
                managed::Entry::Overflow(_) => pick::Pool::Overflow,
            };
            snapshot.accounts.push(pick::PlanAccount {
                id: id.into(),
                client: account.client,
                pool,
                unavailable: None,
                vendor_off: record.vendor_off(plan.at).is_some(),
                ceiling: account.limit_ceiling_percent,
                full_until: marks.until(record, plan.at),
                hold_until: None,
                reading: account.limits.clone(),
                gates: limits.gates,
                history: self.store.account_limit_history(id)?,
                starts: self
                    .store
                    .account_session_starts(id, plan.at - 20 * 60 * 1000)?
                    .into_iter()
                    .map(|(at, pending)| pick::RecentStart { at, pending })
                    .collect(),
            });
        }
        Ok(policy
            .kinds
            .keys()
            .map(|&kind| {
                let request = pick::Request {
                    project_id: project.into(),
                    kind,
                    risk: None,
                    needs: Default::default(),
                    image_attachments: false,
                    intent: pick::Intent::New {
                        unbound_worker: kind != pick::Kind::Standing,
                    },
                    purpose: pick::Purpose::Start,
                    limit_stops: Vec::new(),
                };
                let decision = pick::evaluate(policy, &request, &snapshot);
                // There is deliberately no launch profile in C1. Show the native
                // ranking conditional on model access and missing readings only.
                // No candidate here authorizes a start or overrides a known stop.
                let mut ranked = decision
                    .candidates
                    .iter()
                    .filter(|row| {
                        row.account_id.is_some()
                            && row.blockers.iter().all(|block| {
                                matches!(
                                    block.reason,
                                    "model_unsupported"
                                        | "limits_unknown"
                                        | "ceiling_unknown"
                                        | "share_unknown"
                                        | "overflow_maximum_unknown"
                                        | "vendor_limit_unknown"
                                )
                            })
                    })
                    .peekable();
                let Some(first) = ranked.peek().copied() else {
                    let mut policy_clients = Vec::new();
                    for option in policy.options(project, kind) {
                        if !policy_clients.contains(&option.client) {
                            policy_clients.push(option.client);
                        }
                    }
                    return ImportCandidates {
                        kind,
                        model: None,
                        accounts: Vec::new(),
                        policy_clients,
                    };
                };
                let accounts = ranked
                    .filter(|row| row.tuple == first.tuple && row.pool == first.pool)
                    .filter_map(|row| labels.get(row.account_id.as_deref()?).copied().cloned())
                    .collect();
                ImportCandidates {
                    kind,
                    model: Some(first.tuple.model.clone()),
                    accounts,
                    policy_clients: Vec::new(),
                }
            })
            .collect())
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
    options: &'a HashMap<String, Candidate>,
    ids: &'a [String],
    pin_matches: &'a [Option<&'a ProjectRecord>],
    source_pins: &'a [Value],
    accounts: &'b SourceAccounts<'a>,
    models: &'a ModelLists,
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
                    by_plan: None,
                    standing: None,
                    model: source_model(source),
                    reread: None,
                    language: (!choice.skip && answer_language(source) == Some(None)).then_some(
                        ImportRoleLanguage {
                            status: ImportLanguageStatus::Unknown,
                            answer_language: None,
                        },
                    ),
                    permission: None,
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
                let old = existing
                    .iter()
                    .find(|role| role.project_id == project.id && role.key == view.key);
                view.permission = Some(old.map_or_else(
                    || self.service.new_roles_permission(),
                    AdapterRole::permission,
                ));
                // A PM and a lead stand by their set. A role that ADE has stays as it is until the
                // owner says otherwise.
                view.standing = (!compaction::standing(
                    &ControlRole::owner(view.seat),
                    old.is_some_and(|role| role.standing.is_some()),
                ))
                .then(|| choice.standing.unwrap_or(old.is_none()));
                if let Some((model, role)) = view.model.as_mut().zip(old) {
                    model.current_model.clone_from(&role.model);
                    model.current_effort.clone_from(&role.effort);
                }
                let accounts = self.plan_accounts(&project.id, plan)?;
                view.by_plan = accounts.as_ref().map(|_| choice.by_plan);
                // A word the import does not know leaves the role the language it has.
                if let Some(language) = &mut view.language {
                    language.answer_language = old.and_then(saved_language);
                }
                if view.issue.is_none() {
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
                    } else if let Some(account) = self.account(choice, old, accounts.as_deref()) {
                        self.record(index, &mut view, (source, choice), old, account, plan)?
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

    /// The files each project's roles reread, for the projects of the file that ADE has.
    fn projects(&self, choices: &[ImportRuleChoice], plan: &mut Plan) -> ImportResult<()> {
        for row in self.compact_projects {
            let repeated = self
                .compact_projects
                .iter()
                .filter(|other| other["root"] == row["root"])
                .count();
            let project = row["root"]
                .as_str()
                .filter(|_| repeated == 1)
                .and_then(|root| match_project(self.service, self.projects, root));
            let Some(project) = project else {
                for name in ["rules", "decisions"] {
                    let field = format!("compact.json/projects[]/{name}");
                    if (row[name].is_string() || !rows(row, name).is_empty())
                        && !plan.view.not_imported.contains(&field)
                    {
                        plan.view.not_imported.push(field);
                    }
                }
                continue;
            };
            let settings = self.store.compaction_settings(&project.id)?;
            let changed = plan.seats.iter();
            let changed: Vec<_> = changed
                .filter(|role| role.project_id == project.id)
                .collect();
            let mut controls: Vec<_> = changed.iter().map(|role| role.control.clone()).collect();
            for role in self.store.roles(Some(&project.id), false)? {
                if changed.iter().all(|write| write.role_id != role.id) {
                    controls.extend(role.control);
                }
            }
            controls.retain(|control| control.idle_compaction);
            let checkout = self.checkout(project, &settings);
            let Some((view, next)) = reread::project(&checkout, row, project, &controls) else {
                continue;
            };
            let take = choices
                .iter()
                .any(|choice| choice.take && choice.id == project.id);
            if take && view.differs && view.limit.is_none() {
                plan.project_rereads.push((project.id.clone(), next));
            }
            plan.view.rereads.push(view);
        }
        plan.view.not_imported.sort();
        Ok(())
    }

    fn checkout<'b>(
        &'b self,
        project: &'b ProjectRecord,
        settings: &'b ProjectCompactionSettings,
    ) -> reread::Checkout<'b> {
        reread::Checkout {
            paths: self.service.platform.paths.as_ref(),
            root: &project.canonical_path,
            settings,
        }
    }

    /// The primary accounts of the project's plan after this import, in order. `None` without a
    /// plan.
    fn plan_accounts(&self, project: &str, plan: &Plan) -> ImportResult<Option<Vec<String>>> {
        let ids = |plan: &AccountPlan| -> Vec<String> {
            let entries = plan.allowed.iter();
            entries
                .map(|entry| entry.account.account_id.clone())
                .collect()
        };
        if let Some(pin) = plan.pins.iter().find(|pin| pin.project_id == project) {
            return Ok(Some(ids(&pin.plan)));
        }
        let saved = self.store.project_account_plan_in_snapshot(project)?;
        Ok((saved.mode == AccountPlanMode::Managed).then(|| ids(&saved.plan)))
    }

    /// The account the owner named, or the one a plan's role waits on: the first of the plan that
    /// this import can use.
    fn account(
        &self,
        choice: &ImportRoleChoice,
        role: Option<&AdapterRole>,
        plan: Option<&[String]>,
    ) -> Option<&Candidate> {
        if !choice.by_plan {
            return self.options.get(choice.account.as_ref()?);
        }
        plan?.iter().find_map(|id| {
            self.options.values().find(|account| {
                account.id == *id && role.is_none_or(|role| role.client == account.client)
            })
        })
    }

    fn suggest(&self, project: &ProjectRecord) -> Option<String> {
        self.source_pins
            .iter()
            .zip(self.pin_matches)
            .filter(|(_, matches)| matches.is_some_and(|candidate| candidate.id == project.id))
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
        (source, choice): (&Value, &ImportRoleChoice),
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
            refused_starts: Vec::new(),
            legacy_title: None,
            local: None,
            sandbox: None,
            sandbox_by: None,
            profile: self.service.new_role_profile(account.client, None),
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
            unread_mail: false,
            unread_mail_count: None,
        });
        view.permission = Some(row.permission());
        if self
            .store
            .import_session_holder(&pending.session_id)?
            .is_some_and(|holder| holder != row.id)
        {
            return Ok(Some("session_already_pending"));
        }
        let mut same = false;
        if let Some(existing) = existing {
            let saved = self.store.import_pending_role(&existing.id)?;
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
            let chosen = self.store.role_choice(&row.id)?;
            let account_same = if choice.by_plan {
                chosen.is_none()
                    && self.store.role_account(&row.id, account.client)?.as_ref()
                        == Some(&account.id)
            } else {
                chosen.is_some_and(|(client, id)| client == account.client && id == account.id)
            };
            same = saved.as_ref() == Some(&pending) && account_same;
        }
        let stands = view.standing == Some(true);
        if stands {
            row.standing = Some(standing(&row.key));
        }
        let mut control = row
            .control
            .clone()
            .unwrap_or_else(|| ControlRole::owner(view.seat));
        if let Some(project) = self.projects.iter().find(|item| item.id == row.project_id) {
            let settings = self.store.compaction_settings(&project.id)?;
            view.reread = reread::role(
                &self.checkout(project, &settings),
                source,
                choice.reread.as_ref(),
                &row,
                &mut control,
            );
        }
        let seat = (stands || row.control.as_ref() != Some(&control)).then(|| SeatWrite {
            role_id: row.id.clone(),
            project_id: row.project_id.clone(),
            control: control.clone(),
            standing: row.standing,
        });
        if seat.is_some() {
            row.control = Some(control);
        }
        if let Some(shown) = &mut view.model {
            let take = if choice.by_plan {
                Some(false)
            } else {
                choice.take_model
            };
            let list = self.models.get(&account.id);
            settle_model(shown, &mut row, existing.is_none(), take, list);
        }
        let outcome = view.model.as_ref().map(|model| model.outcome);
        if existing.is_none() && outcome == Some(ImportModelOutcome::Choose) {
            return Ok(Some("choose_role_model"));
        }
        if same && outcome != Some(ImportModelOutcome::Take) {
            view.disposition = (if seat.is_some() { "reuse" } else { "unchanged" }).into();
            copy_language(view, source, &mut row, plan);
            plan.seats.extend(seat);
            return Ok(None);
        }
        if existing.is_some() {
            view.disposition = "reuse".into();
            if row.terminal_id.is_some()
                || !matches!(
                    row.state,
                    AdapterRoleState::Ended | AdapterRoleState::NeverStarted
                )
            {
                return Ok(Some("role_occupied"));
            }
        }
        if choice.by_plan {
            // The plan picks both at each start. A pair left here would come back without a plan.
            row.model = None;
            row.effort = None;
        }
        row.updated_at = at;
        copy_language(view, source, &mut row, plan);
        plan.seats.extend(seat);
        plan.roles.push(RoleWrite {
            row,
            new: existing.is_none(),
            pending,
            binding: AccountBinding {
                client: account.client,
                account_id: account.id.clone(),
                resolved_by: if choice.by_plan {
                    ResolvedBy::Role
                } else {
                    ResolvedBy::Explicit
                },
            },
            by_plan: choice.by_plan,
        });
        Ok(None)
    }
}

/// The record of a role that the router kept as standing. Its area is known only where the key
/// names one.
fn standing(key: &str) -> CreateStanding {
    CreateStanding {
        area: serde_json::from_value(json!(key)).unwrap_or(StandingArea::Other),
        reason: StandingReason::Router,
    }
}

/// The file's pair before the row has an account to check it against.
fn source_model(source: &Value) -> Option<ImportRoleModel> {
    let text = |name: &str| source[name].as_str().map(str::to_owned);
    let (model, effort) = (text("model"), text("effort"));
    if model.is_none() && effort.is_none() {
        return None;
    }
    Some(ImportRoleModel {
        model,
        effort,
        status: ImportModelStatus::NotChecked,
        effort_unsupported: false,
        current_model: None,
        current_effort: None,
        outcome: ImportModelOutcome::Keep,
    })
}

/// Check the file's pair and give it to the role when the owner takes it. ADE never puts another
/// model in its place (import.md, Model and effort).
fn settle_model(
    shown: &mut ImportRoleModel,
    row: &mut AdapterRole,
    new: bool,
    take: Option<bool>,
    list: Option<&ModelList>,
) {
    let model = shown.model.clone().or_else(|| row.model.clone());
    let entry = model
        .as_ref()
        .zip(list)
        .and_then(|(id, list)| list.models.iter().find(|item| item.id == *id));
    shown.status = match (entry, list) {
        _ if shown.model.is_none() => ImportModelStatus::NotChecked,
        (Some(_), _) => ImportModelStatus::Listed,
        (None, Some(list)) if list.current => ImportModelStatus::NotListed,
        _ => ImportModelStatus::NotChecked,
    };
    let known = row.client.definition().capabilities.effort_options;
    shown.effort_unsupported = shown.effort.as_ref().is_some_and(|effort| {
        !known.contains(&effort.as_str())
            || entry
                .and_then(|entry| entry.efforts.as_ref())
                .is_some_and(|efforts| !efforts.contains(effort))
    });
    // An effort belongs to its model: the role's own one stays only with the model it has.
    let effort = match &shown.effort {
        Some(_) if shown.effort_unsupported => None,
        Some(effort) => Some(effort.clone()),
        None => row.effort.clone().filter(|_| model == row.model),
    };
    shown.outcome = match take {
        _ if model == row.model && effort == row.effort => ImportModelOutcome::Unchanged,
        Some(true) => ImportModelOutcome::Take,
        Some(false) => ImportModelOutcome::Keep,
        None if !new || shown.status == ImportModelStatus::NotListed => ImportModelOutcome::Choose,
        None => ImportModelOutcome::Take,
    };
    if shown.outcome == ImportModelOutcome::Take {
        row.model = model;
        row.effort = effort;
    }
}

/// The file's language, `Some(None)` for a word that is not one of these (import.md).
fn answer_language(source: &Value) -> Option<Option<AnswerLanguage>> {
    let text = source["language"].as_str()?.trim().to_lowercase();
    match text.as_str() {
        "" => None,
        "ru" | "russian" | "русский" => Some(Some(AnswerLanguage::Ru)),
        "en" | "english" => Some(Some(AnswerLanguage::En)),
        _ => Some(None),
    }
}

fn saved_language(role: &AdapterRole) -> Option<AnswerLanguage> {
    role.profile.and_then(|profile| profile.answer_language)
}

/// Give the role the file's language when it has none of its own and its client can take one.
fn copy_language(view: &mut ImportRoleRow, source: &Value, row: &mut AdapterRole, plan: &mut Plan) {
    let Some(Some(language)) = answer_language(source) else {
        return;
    };
    let kept = saved_language(row);
    let (status, answer_language) = if !row.client.definition().capabilities.role_profile {
        (ImportLanguageStatus::ClientUnavailable, kept)
    } else if kept.is_some() {
        (ImportLanguageStatus::Kept, kept)
    } else {
        row.profile = Some(RoleProfile {
            answer_language: Some(language),
            ..row.profile.unwrap_or_default()
        });
        plan.languages.push(ImportedLanguage {
            role_id: row.id.clone(),
            title: row.shown_title().into(),
            answer_language: language,
        });
        (ImportLanguageStatus::Copied, Some(language))
    };
    view.language = Some(ImportRoleLanguage {
        status,
        answer_language,
    });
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
        source["model"],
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
