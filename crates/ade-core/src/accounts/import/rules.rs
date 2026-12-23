//! The router's rules that the pick policy has a place for (import.md, Selection rules). A rule
//! is written only when the owner takes it, and the policy file is the only place it goes to.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::{
    pick::{self, ActivePolicy, Effort, Kind, Policy, Revision},
    store::{AccountRecord, ProjectRecord, Store},
    wire::accounts::{
        AccountClient, AccountKind, ImportAccountRow, ImportClaudeReserve, ImportEffort,
        ImportEffortLevel, ImportRule, ImportRuleChoice, ImportRuleRow, ImportRules,
    },
};

use super::super::Service;
use super::{ImportError, ImportResult, input::rows};

/// The policy file as the import found it.
pub(super) struct Current {
    /// `None` when the file is damaged or cannot be read.
    policy: Option<ActivePolicy>,
    pub revision: Option<Revision>,
    exists: bool,
}

impl Current {
    pub(super) fn read(service: &Service, store: &Store) -> Self {
        let config = &service.platform.paths.dirs().config;
        let exists = config.join(pick::POLICY_FILE).exists();
        let (policy, revision) = match pick::for_edit(config, store) {
            Ok(Ok(policy)) => {
                let revision = policy.revision().clone();
                (Some(policy), Some(revision))
            }
            Ok(Err((_, revision))) => (None, Some(revision)),
            Err(_) => (None, None),
        };
        Self {
            policy,
            revision,
            exists,
        }
    }

    /// Whether the owner's file holds this policy.
    pub(super) fn in_force(&self, revision: &Revision) -> bool {
        self.exists && self.revision.as_ref() == Some(revision)
    }
}

/// The policy with the rules the owner took, to be written after the store commits.
pub(super) struct Taken {
    pub policy: ActivePolicy,
    pub expected: Revision,
    pub count: usize,
}

pub(super) struct Rules {
    pub view: Option<ImportRules>,
    pub taken: Option<Taken>,
    /// What the project lists are shown with: the rules taken, without the pauses, which would
    /// leave a paused project's list with no account to review.
    pub shown: Option<ActivePolicy>,
}

/// An account of the router that this import adds or uses.
struct Target<'a> {
    source: &'a Value,
    view: &'a ImportAccountRow,
    /// `None` while a new account still waits for a choice.
    id: Option<&'a str>,
}

struct Source<'a> {
    accounts: &'a Value,
    targets: Vec<Target<'a>>,
    /// Projects whose list names a pause, or names that there is none.
    pauses: BTreeMap<&'a str, (&'a str, bool)>,
}

pub(super) fn build(
    current: &Current,
    accounts: &Value,
    views: &[ImportAccountRow],
    ids: &HashMap<&str, String>,
    live: &[AccountRecord],
    pins: &[Option<&ProjectRecord>],
    choices: &[ImportRuleChoice],
) -> ImportResult<Rules> {
    let mut pauses = BTreeMap::new();
    for (row, project) in rows(accounts, "projects").iter().zip(pins) {
        if let Some(project) = project
            && row.get("paused").is_some()
        {
            let pause = pauses
                .entry(project.id.as_str())
                .or_insert((project.name.as_str(), false));
            pause.1 |= super::plan::paused(row);
        }
    }
    let targets = rows(accounts, "accounts")
        .iter()
        .zip(views)
        .filter(|(_, view)| matches!(view.disposition.as_str(), "new" | "reuse"))
        .map(|(source, view)| Target {
            source,
            view,
            id: ids
                .get(view.source_id.as_str())
                .map(String::as_str)
                .or_else(|| {
                    let home = view.home.as_deref()?;
                    let row = live.iter().find(|row| row.canonical.as_str() == home)?;
                    Some(row.account.id.as_str())
                }),
        })
        .collect();
    let source = Source {
        accounts,
        targets,
        pauses,
    };
    let Some(policy) = &current.policy else {
        let damaged = !source.rows(&ActivePolicy::release()).is_empty();
        return Ok(Rules {
            view: damaged.then(|| ImportRules {
                damaged,
                creates_file: false,
                rows: vec![],
            }),
            taken: None,
            shown: None,
        });
    };
    let rows = source.rows(policy);
    let taken: Vec<_> = rows
        .iter()
        .filter(|row| {
            choices
                .iter()
                .any(|choice| choice.take && choice.id == row.id)
        })
        .collect();
    let mut next: Policy = (**policy).clone();
    let mut count = 0;
    let mut write = |next: &mut Policy, pauses: bool| {
        for row in &taken {
            if matches!(row.rule, ImportRule::ProjectPause { .. }) == pauses
                && source.write(&row.rule, next)
            {
                count += 1;
            }
        }
    };
    write(&mut next, false);
    let shown = validated(&next)?;
    write(&mut next, true);
    let taken = if count > 0 {
        Some(Taken {
            policy: validated(&next)?,
            expected: policy.revision().clone(),
            count,
        })
    } else {
        None
    };
    Ok(Rules {
        view: (!rows.is_empty()).then_some(ImportRules {
            damaged: false,
            creates_file: !current.exists,
            rows,
        }),
        taken,
        shown: Some(shown),
    })
}

fn validated(policy: &Policy) -> ImportResult<ActivePolicy> {
    let bytes = serde_json::to_vec(policy).map_err(|_| ImportError::Rules)?;
    ActivePolicy::parse(&bytes).map_err(|_| ImportError::Rules)
}

impl Source<'_> {
    /// The rules the router sets and the policy has otherwise. A rule the file leaves out, and an
    /// equal one, have no row.
    fn rows(&self, policy: &Policy) -> Vec<ImportRuleRow> {
        let mut rows = Vec::new();
        let mut add = |id: String, rule| rows.push(ImportRuleRow { id, rule });
        let owner = &self.accounts["ownerPolicy"];
        if let Some(router) = owner["fable"].as_bool()
            && router != policy.owner.allow_fable
        {
            let current = policy.owner.allow_fable;
            add("fable".into(), ImportRule::Fable { current, router });
        }
        if let Some(router) = EffortCeilings::of(&owner["maxEffort"]) {
            let efforts = router.differences(policy);
            if !efforts.is_empty() {
                add("effort".into(), ImportRule::Effort { efforts });
            }
        }
        if let Some(router) = claude_reserve(self.accounts) {
            let current = ImportClaudeReserve {
                enabled: policy.claude_reserve.enabled,
                stay_kinds: ordered(policy.claude_reserve.stay_kinds.iter().copied()),
            };
            if router.enabled != current.enabled
                || router.enabled && router.stay_kinds != current.stay_kinds
            {
                add(
                    "claude_reserve".into(),
                    ImportRule::ClaudeReserve { current, router },
                );
            }
        }
        if let Some(value) = self.accounts["burstMax"].as_f64() {
            let router = burst(value);
            let current: BTreeSet<_> = self
                .targets
                .iter()
                .map(|target| rule(policy, target).burst_max)
                .collect();
            if router.is_none() || current.iter().any(|current| Some(*current) != router) {
                let current = current.into_iter().collect();
                add("burst".into(), ImportRule::Burst { current, router });
            }
        }
        for target in &self.targets {
            let router = reserve(target);
            let current = rule(policy, target).reserve_pct;
            if let Some(router) = router
                && router != current
            {
                let source_id = target.view.source_id.clone();
                add(
                    format!("account_reserve:{source_id}"),
                    ImportRule::AccountReserve {
                        source_id,
                        label: target.view.label.clone(),
                        current,
                        router,
                    },
                );
            }
        }
        for (project, (name, router)) in &self.pauses {
            let current = policy
                .projects
                .get(*project)
                .is_some_and(|rule| rule.paused);
            if current != *router {
                add(
                    format!("project_pause:{project}"),
                    ImportRule::ProjectPause {
                        project_id: (*project).into(),
                        name: (*name).into(),
                        current,
                        router: *router,
                    },
                );
            }
        }
        rows
    }

    /// Whether the rule has a value the policy can hold.
    fn write(&self, rule: &ImportRule, policy: &mut Policy) -> bool {
        match rule {
            ImportRule::Fable { router, .. } => policy.owner.allow_fable = *router,
            ImportRule::Effort { .. } => {
                let ceilings = &self.accounts["ownerPolicy"]["maxEffort"];
                let Some(router) = EffortCeilings::of(ceilings) else {
                    return false;
                };
                router.write(policy);
            }
            ImportRule::ClaudeReserve { router, .. } => {
                policy.claude_reserve.enabled = router.enabled;
                if router.enabled {
                    policy
                        .claude_reserve
                        .stay_kinds
                        .clone_from(&router.stay_kinds);
                }
            }
            ImportRule::Burst { router, .. } => {
                let Some(router) = router else { return false };
                for id in self.targets.iter().filter_map(|target| target.id) {
                    let rule = policy.account_rules.entry(id.into()).or_default();
                    rule.burst_max = *router;
                }
            }
            ImportRule::AccountReserve {
                source_id, router, ..
            } => {
                let id = self
                    .targets
                    .iter()
                    .find(|target| target.view.source_id == *source_id)
                    .and_then(|target| target.id);
                let Some(id) = id else { return false };
                let rule = policy.account_rules.entry(id.into()).or_default();
                rule.reserve_pct = *router;
            }
            ImportRule::ProjectPause {
                project_id, router, ..
            } => {
                policy
                    .projects
                    .entry(project_id.to_string())
                    .or_default()
                    .paused = *router;
            }
        }
        true
    }
}

fn rule(policy: &Policy, target: &Target<'_>) -> pick::AccountRule {
    target
        .id
        .map(|id| policy.account_rule(id))
        .unwrap_or_default()
}

/// The reserve of a subscription in whole percent, never less than the router keeps.
fn reserve(target: &Target<'_>) -> Option<u8> {
    let subscription = target
        .view
        .kind
        .is_none_or(|kind| kind == AccountKind::Subscription);
    super::plan::percent(&target.source["reservePct"])
        .filter(|_| subscription)
        .map(|value| value.ceil() as u8)
}

/// The router refuses a start once the count reaches the number, so the next whole number is the
/// same rule. Zero and less stop every new session, which the policy has no value for.
fn burst(value: f64) -> Option<u32> {
    (value > 0.0).then(|| value.ceil().min(f64::from(u32::MAX)) as u32)
}

/// Without `claudeReserveStays` the router keeps its own two kinds of work.
fn claude_reserve(accounts: &Value) -> Option<ImportClaudeReserve> {
    let stays = accounts.get("claudeReserveStays");
    let enabled = accounts["claudeReserve"].as_bool();
    if enabled.is_none() && stays.is_none() {
        return None;
    }
    let stay_kinds = match stays {
        None => ordered([Kind::Critical, Kind::Design]),
        // A word that is no kind of work never kept anything on Claude in the router either.
        Some(_) => ordered(
            rows(accounts, "claudeReserveStays")
                .iter()
                .filter_map(|kind| serde_json::from_value(kind.clone()).ok()),
        ),
    };
    Some(ImportClaudeReserve {
        enabled: enabled.unwrap_or(true),
        stay_kinds,
    })
}

fn ordered(kinds: impl IntoIterator<Item = Kind>) -> Vec<Kind> {
    kinds
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

type Level = (Effort, Option<ImportEffortLevel>);

/// The router's ceiling for each client. There a client's own value replaces the default, while
/// in the policy the lower of the two holds.
pub(super) struct EffortCeilings {
    clients: BTreeMap<AccountClient, Level>,
    fable: Level,
}

impl EffortCeilings {
    /// `None` without the rule, and for a word that is no effort level.
    pub(super) fn of(value: &Value) -> Option<Self> {
        let level = |name: &str| -> Option<Option<Level>> {
            value
                .get(name)
                .map_or(Some(None), |value| effort_level(value.as_str()?).map(Some))
        };
        if let Some(word) = value.as_str() {
            let level = effort_level(word)?;
            return Some(Self {
                clients: AccountClient::REGISTERED
                    .map(|client| (client, level))
                    .into(),
                fable: level,
            });
        }
        value.as_object()?;
        let default = level("default")?.unwrap_or((Effort::Xhigh, None));
        let mut clients = BTreeMap::new();
        for client in AccountClient::REGISTERED {
            let own = match client {
                AccountClient::ClaudeCode => level("claude")?,
                AccountClient::Codex => level("codex")?,
                AccountClient::QwenCode => level("qwen")?,
                AccountClient::Antigravity => level("agy")?,
                AccountClient::OpenCode2 => None,
            };
            clients.insert(client, own.unwrap_or(default));
        }
        Some(Self {
            clients,
            fable: level("fable")?.unwrap_or((Effort::High, None)),
        })
    }

    fn differences(&self, policy: &Policy) -> Vec<ImportEffort> {
        let owner = &policy.owner;
        let current = |client: AccountClient| {
            let own = owner.effort_by_client.get(&client).copied();
            own.map_or(owner.effort_ceiling, |own| own.min(owner.effort_ceiling))
        };
        let mut differences: Vec<_> = self
            .clients
            .iter()
            .map(|(client, level)| (Some(*client), current(*client), *level))
            .filter(|(_, current, level)| *current != level.0)
            .collect();
        // Claude's own ceiling holds for Fable too.
        let claude = AccountClient::ClaudeCode;
        let fable = current(claude).min(owner.fable_effort_ceiling);
        if fable != self.fable.0.min(self.clients[&claude].0) {
            differences.push((None, fable, self.fable));
        }
        differences
            .into_iter()
            .map(|(client, current, (router, router_level))| ImportEffort {
                client,
                current,
                router,
                router_level,
            })
            .collect()
    }

    /// The highest value becomes the general ceiling, and each client below it gets its own.
    fn write(&self, policy: &mut Policy) {
        let levels = || {
            self.clients
                .iter()
                .map(|(client, level)| (*client, level.0))
        };
        let highest = levels().map(|(_, level)| level).max();
        let highest = highest.expect("every client has a ceiling");
        policy.owner.effort_ceiling = highest;
        policy.owner.effort_by_client = levels().filter(|(_, level)| *level < highest).collect();
        policy.owner.fable_effort_ceiling = self.fable.0;
    }
}

/// The policy ends at `max`; the two levels the router has above it are named and become `max`.
fn effort_level(word: &str) -> Option<Level> {
    match word {
        "persistent" => Some((Effort::Max, Some(ImportEffortLevel::Persistent))),
        "ultra" => Some((Effort::Max, Some(ImportEffortLevel::Ultra))),
        word => serde_json::from_value(json!(word))
            .ok()
            .map(|effort| (effort, None)),
    }
}
