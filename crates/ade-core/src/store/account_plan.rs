//! Managed account plan storage. The lifecycle must enforce the plan before
//! negotiated clients can activate it.

use std::collections::HashSet;

use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{
    Store, StoreError,
    entities::{from_text, optional_json, read_many, read_one, to_json},
};
use crate::wire::accounts::{AccountClient, AccountProjectEntry, AccountProjectSettings};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlanMode {
    #[default]
    Legacy,
    Managed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPlanEntry {
    #[serde(flatten)]
    pub account: AccountProjectEntry,
    pub limit_share_percent: Option<u8>,
    pub five_hour_share_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverflowMaximum {
    /// The exact normalized name from the account's vendor window.
    pub window: String,
    pub max_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOverflowEntry {
    pub account_id: String,
    pub client: Option<AccountClient>,
    pub maximum: Option<OverflowMaximum>,
}

/// Accounts that a plan takes by a rule and not by a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlanAccounts {
    /// Every connected subscription, the ones connected later too. Never a paid key.
    All,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPlan {
    /// With `all` a project's `allowed` is made of the accounts at every read and never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<AccountPlanAccounts>,
    pub auto_move: bool,
    pub allowed: Vec<AccountPlanEntry>,
    #[serde(default)]
    pub overflow: Vec<AccountOverflowEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAccountPlan {
    pub mode: AccountPlanMode,
    pub revision: i64,
    pub plan: AccountPlan,
    pub legacy_share_percent: Option<u8>,
    pub legacy_policy: Option<AccountProjectSettings>,
}

impl ProjectAccountPlan {
    /// Seed a draft with the legacy order, cap and switching setting. The
    /// editor can review both windows before committing the managed plan.
    pub fn adoption_draft(&self) -> AccountPlan {
        let mut plan = self.plan.clone();
        if self.mode == AccountPlanMode::Legacy {
            for entry in &mut plan.allowed {
                entry.limit_share_percent = self.legacy_share_percent;
            }
        }
        plan
    }
}

/// Where a project's effective plan comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlanSource {
    /// The plan saved for the project.
    Project,
    /// The ordered list and share the project had before managed plans.
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AccountPlanRevision {
    source: AccountPlanSource,
    revision: i64,
}

/// The accounts a routed start may use, in order (pick.md, step 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveAccountPlan {
    pub source: AccountPlanSource,
    pub revision: i64,
    pub plan: AccountPlan,
}

impl EffectiveAccountPlan {
    pub(crate) fn revision(&self) -> AccountPlanRevision {
        AccountPlanRevision {
            source: self.source,
            revision: self.revision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultAccountPlan {
    pub revision: i64,
    pub plan: Option<AccountPlan>,
}

#[derive(Serialize)]
pub(crate) struct ClaudeCopyAccounts {
    pub(crate) eligible: Vec<String>,
    pub(crate) approved: Vec<String>,
}

impl Store {
    pub fn project_account_plan(&self, project: &str) -> Result<ProjectAccountPlan, StoreError> {
        self.read_snapshot(|store| store.project_account_plan_in_snapshot(project))
    }

    /// The plan with its accounts of now, for a draft that names a rule and not a list.
    pub(crate) fn with_accounts(&self, mut plan: AccountPlan) -> Result<AccountPlan, StoreError> {
        if plan.accounts.is_some() {
            plan.allowed = subscriptions(&self.connection)?;
        }
        Ok(plan)
    }

    /// What a project made now would get, with its accounts of now.
    pub(crate) fn new_project_plan(&self) -> Result<Option<AccountPlan>, StoreError> {
        let plan = for_new_project(&self.connection)?;
        plan.map(|plan| self.with_accounts(plan)).transpose()
    }

    /// Whether the plan keeps the role's agent off this account. In a project on all accounts one
    /// outside them stays allowed for the one role that a person named it for (accounts.md 3.4).
    pub(crate) fn outside_plan(
        &self,
        plan: &AccountPlan,
        role: &str,
        account: &str,
    ) -> Result<bool, StoreError> {
        if crate::accounts::gate::managed::entry(plan, account).is_some() {
            return Ok(false);
        }
        if plan.accounts.is_none() {
            return Ok(true);
        }
        Ok(self
            .role_choice(role)?
            .is_none_or(|(_, chosen)| chosen != account))
    }

    pub(crate) fn project_account_plan_in_snapshot(
        &self,
        project: &str,
    ) -> Result<ProjectAccountPlan, StoreError> {
        read_project(&self.connection, project)
    }

    /// Call under the authorized project write fence after feature negotiation.
    pub fn replace_account_plan(
        &mut self,
        project: &str,
        expected_revision: i64,
        plan: AccountPlan,
    ) -> Result<ProjectAccountPlan, StoreError> {
        self.replace_account_plan_with_copy_accounts(project, expected_revision, Some(plan), None)
    }

    pub(crate) fn replace_account_plan_with_copy_accounts(
        &mut self,
        project: &str,
        expected_revision: i64,
        plan: Option<AccountPlan>,
        approved: Option<&[String]>,
    ) -> Result<ProjectAccountPlan, StoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(plan) = plan {
            replace_in_transaction(&tx, project, expected_revision, plan)?;
        } else {
            let current = read_project(&tx, project)?;
            require_revision(expected_revision, current.revision)?;
        }
        let mut stored = read_project(&tx, project)?;
        if let Some(approved) = approved {
            let mut approved = approved.to_vec();
            approved.sort_unstable();
            let scope = claude_copy_accounts(&tx, project, &stored.plan)?;
            // A nonempty approval covers the exact list the person saw. With All Accounts,
            // the eligible list can change independently of the plan revision.
            if !approved.is_empty() && (!stored.plan.auto_move || approved != scope.eligible) {
                return Err(StoreError::InvalidData("Claude copy account list changed"));
            }
            if approved != scope.approved {
                tx.execute(
                    "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1",
                    [project],
                )?;
                for account in &approved {
                    tx.execute(
                        "INSERT INTO project_claude_copy_accounts (project_id, account_id)
                         VALUES (?1, ?2)",
                        [project, account],
                    )?;
                }
                if stored.revision == expected_revision {
                    tx.execute(
                        "UPDATE project_account_settings SET revision = revision + 1
                         WHERE project_id = ?1",
                        [project],
                    )?;
                    stored.revision += 1;
                }
            }
        }
        tx.commit()?;
        Ok(stored)
    }

    pub(crate) fn claude_copy_accounts(
        &self,
        project: &str,
        plan: &AccountPlan,
    ) -> Result<ClaudeCopyAccounts, StoreError> {
        claude_copy_accounts(&self.connection, project, plan)
    }

    pub(crate) fn allows_claude_copy(
        &self,
        project: &str,
        account: &str,
    ) -> Result<bool, StoreError> {
        let plan = self.project_account_plan_in_snapshot(project)?.plan;
        if !plan.auto_move {
            return Ok(false);
        }
        let scope = self.claude_copy_accounts(project, &plan)?;
        Ok(scope.eligible.iter().any(|id| id == account)
            && scope.approved.iter().any(|id| id == account))
    }

    pub fn default_account_plan(&self) -> Result<DefaultAccountPlan, StoreError> {
        read_default(&self.connection)
    }

    /// Call under the authorized owner settings write fence.
    pub fn set_default_account_plan(
        &mut self,
        expected_revision: i64,
        mut plan: Option<AccountPlan>,
    ) -> Result<DefaultAccountPlan, StoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved = read_default(&tx)?;
        require_revision(expected_revision, saved.revision)?;
        if let Some(plan) = &mut plan {
            validate(&tx, plan, saved.plan.as_ref())?;
        }
        if plan != saved.plan {
            tx.execute(
                "UPDATE account_plan_default SET revision = revision + 1, plan = ?1 WHERE singleton = 1",
                [plan.as_ref().map(to_json).transpose()?],
            )?;
        }
        let stored = read_default(&tx)?;
        tx.commit()?;
        Ok(stored)
    }
}

fn claude_copy_accounts(
    connection: &Connection,
    project: &str,
    plan: &AccountPlan,
) -> Result<ClaudeCopyAccounts, StoreError> {
    let listed = account_ids(plan);
    let mut eligible = subscriptions(connection)?
        .into_iter()
        .filter(|entry| entry.account.client == Some(AccountClient::ClaudeCode))
        .map(|entry| entry.account.account_id)
        .filter(|account| listed.contains(account))
        .collect::<Vec<_>>();
    eligible.sort_unstable();
    let approved = read_many(
        connection,
        "SELECT account_id FROM project_claude_copy_accounts WHERE project_id = ?1
         ORDER BY account_id",
        [project],
        |row| Ok(row.get(0)?),
    )?;
    Ok(ClaudeCopyAccounts { eligible, approved })
}

pub(super) fn is_managed(connection: &Connection, project: &str) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_account_settings WHERE project_id = ?1 AND plan_mode = 'managed')",
        [project],
        |row| row.get(0),
    )?)
}

fn takes_all(connection: &Connection, project: &str) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_account_settings
         WHERE project_id = ?1 AND plan_mode = 'managed' AND all_accounts = 1)",
        [project],
        |row| row.get(0),
    )?)
}

/// Every connected subscription: the default of its client first, then the oldest.
fn subscriptions(connection: &Connection) -> Result<Vec<AccountPlanEntry>, StoreError> {
    read_many(
        connection,
        "SELECT id, client FROM accounts
         WHERE removed_at IS NULL AND profile_retired = 0 AND kind = 'subscription'
         ORDER BY is_default DESC, created_at, id",
        [],
        |row| {
            Ok(AccountPlanEntry {
                account: AccountProjectEntry {
                    account_id: row.get("id")?,
                    client: Some(from_text(row, "client")?),
                    spend_cap: None,
                },
                limit_share_percent: None,
                five_hour_share_percent: None,
            })
        },
    )
}

/// The project's accounts in their order. Every reader of the list goes through here, so a
/// project that works on all subscriptions gives each of them the same ones.
pub(super) fn read_primary(
    connection: &Connection,
    project: &str,
) -> Result<Vec<AccountPlanEntry>, StoreError> {
    if takes_all(connection, project)? {
        return subscriptions(connection);
    }
    read_many(
        connection,
        "SELECT p.account_id, p.spend_cap, a.client, p.limit_share_percent, p.five_hour_share_percent
         FROM project_accounts p JOIN accounts a ON a.id = p.account_id WHERE p.project_id = ?1
         ORDER BY p.position, p.account_id",
        [project],
        |row| {
            Ok(AccountPlanEntry {
                account: AccountProjectEntry {
                    account_id: row.get("account_id")?,
                    client: Some(from_text(row, "client")?),
                    spend_cap: optional_json(row, "spend_cap")?,
                },
                limit_share_percent: row.get("limit_share_percent")?,
                five_hour_share_percent: row.get("five_hour_share_percent")?,
            })
        },
    )
}

fn read_project(connection: &Connection, project: &str) -> Result<ProjectAccountPlan, StoreError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1 AND removed_at IS NULL)",
        [project],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::InvalidData("unknown project"));
    }
    let (managed, revision, legacy_share_percent, legacy_policy) = read_one(
        connection,
        "SELECT plan_mode = 'managed', revision, limit_share_percent, legacy_policy
         FROM project_account_settings WHERE project_id = ?1",
        [project],
        |row| {
            Ok((
                row.get::<_, bool>(0)?,
                row.get(1)?,
                row.get(2)?,
                optional_json(row, "legacy_policy")?,
            ))
        },
    )?
    .unwrap_or_default();
    let overflow = read_many(
        connection,
        "SELECT p.account_id, a.client, p.max_percent, p.window
         FROM project_account_overflow p JOIN accounts a ON a.id = p.account_id
         WHERE p.project_id = ?1 ORDER BY p.position, p.account_id",
        [project],
        |row| {
            let maximum = match row.get("max_percent")? {
                Some(max_percent) => Some(OverflowMaximum {
                    max_percent,
                    window: row.get("window")?,
                }),
                None => None,
            };
            Ok(AccountOverflowEntry {
                account_id: row.get("account_id")?,
                client: Some(from_text(row, "client")?),
                maximum,
            })
        },
    )?;
    Ok(ProjectAccountPlan {
        mode: if managed {
            AccountPlanMode::Managed
        } else {
            AccountPlanMode::Legacy
        },
        revision,
        plan: AccountPlan {
            accounts: takes_all(connection, project)?.then_some(AccountPlanAccounts::All),
            auto_move: super::limit_policy::read(connection, Some(project))?
                .effective
                .moves(),
            allowed: read_primary(connection, project)?,
            overflow,
        },
        legacy_share_percent,
        legacy_policy,
    })
}

fn read_default(connection: &Connection) -> Result<DefaultAccountPlan, StoreError> {
    read_one(
        connection,
        "SELECT revision, plan FROM account_plan_default WHERE singleton = 1",
        [],
        |row| {
            Ok(DefaultAccountPlan {
                revision: row.get(0)?,
                plan: optional_json(row, "plan")?,
            })
        },
    )?
    .ok_or(StoreError::InvalidData(
        "missing default account plan settings",
    ))
}

fn require_revision(expected: i64, revision: i64) -> Result<(), StoreError> {
    if expected != revision {
        return Err(StoreError::AccountPlanConflict { revision });
    }
    Ok(())
}

fn validate(
    connection: &Connection,
    plan: &mut AccountPlan,
    saved: Option<&AccountPlan>,
) -> Result<(), StoreError> {
    if plan.accounts.is_some() && !(plan.allowed.is_empty() && plan.overflow.is_empty()) {
        return Err(StoreError::InvalidData("all accounts take no list"));
    }
    let retained: HashSet<&str> = saved
        .into_iter()
        .flat_map(|plan| {
            plan.allowed
                .iter()
                .map(|entry| entry.account.account_id.as_str())
                .chain(plan.overflow.iter().map(|entry| entry.account_id.as_str()))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut has_live = false;
    for entry in &mut plan.allowed {
        check_percent(entry.limit_share_percent)?;
        check_percent(entry.five_hour_share_percent)?;
        let (client, live) = validate_account(
            connection,
            &mut seen,
            &retained,
            &entry.account.account_id,
            entry.account.client,
        )?;
        entry.account.client = Some(client);
        has_live |= live;
    }
    for entry in &mut plan.overflow {
        if let Some(maximum) = &entry.maximum {
            check_percent(Some(maximum.max_percent))?;
            if maximum.window.is_empty()
                || maximum.window.trim() != maximum.window
                || maximum.window.chars().any(char::is_control)
            {
                return Err(StoreError::InvalidData("invalid overflow window"));
            }
        }
        let (client, live) = validate_account(
            connection,
            &mut seen,
            &retained,
            &entry.account_id,
            entry.client,
        )?;
        entry.client = Some(client);
        has_live |= live;
    }
    if !seen.is_empty() && !has_live {
        return Err(StoreError::AccountPlanEmpty);
    }
    Ok(())
}

fn check_percent(percent: Option<u8>) -> Result<(), StoreError> {
    if percent.is_some_and(|percent| percent > 100) {
        return Err(StoreError::InvalidData(
            "account plan percentage must be between 0 and 100",
        ));
    }
    Ok(())
}

fn validate_account<'a>(
    connection: &Connection,
    seen: &mut HashSet<&'a str>,
    retained: &HashSet<&str>,
    id: &'a str,
    expected_client: Option<AccountClient>,
) -> Result<(AccountClient, bool), StoreError> {
    if !seen.insert(id) {
        return Err(StoreError::InvalidData("duplicate account in plan"));
    }
    let (client, removed) = read_one(
        connection,
        "SELECT client, removed_at IS NOT NULL OR profile_retired = 1 FROM accounts WHERE id = ?1",
        [id],
        |row| Ok((from_text(row, "client")?, row.get::<_, bool>(1)?)),
    )?
    .ok_or(StoreError::InvalidData("unknown account in plan"))?;
    if removed && !retained.contains(id) {
        return Err(StoreError::InvalidData("removed account in plan"));
    }
    if expected_client.is_some_and(|expected| expected != client) {
        return Err(StoreError::InvalidData("account plan client mismatch"));
    }
    Ok((client, !removed))
}

pub(super) fn replace_in_transaction(
    tx: &rusqlite::Transaction<'_>,
    project: &str,
    expected_revision: i64,
    mut plan: AccountPlan,
) -> Result<(), StoreError> {
    let saved = read_project(tx, project)?;
    require_revision(expected_revision, saved.revision)?;
    validate(tx, &mut plan, Some(&saved.plan))?;
    super::limit_policy::put_explicit_action(tx, project, plan.auto_move)?;
    let unchanged = if plan.accounts.is_some() {
        (plan.accounts, plan.auto_move) == (saved.plan.accounts, saved.plan.auto_move)
    } else {
        plan == saved.plan
    };
    if saved.mode == AccountPlanMode::Managed && unchanged {
        return Ok(());
    }
    let listed = saved.mode == AccountPlanMode::Managed && saved.plan.accounts.is_none();
    let mut before: Vec<String> = if listed {
        account_ids(&saved.plan)
    } else {
        // Until now the project could work on every subscription.
        subscription_ids(tx)?
    };
    let after = if plan.accounts.is_some() {
        subscription_ids(tx)?
    } else {
        account_ids(&plan)
    };
    before.retain(|account| !after.contains(account));
    let legacy = saved.legacy_policy.or_else(|| {
        (saved.mode == AccountPlanMode::Legacy).then(|| AccountProjectSettings {
            project_id: project.into(),
            auto_move: saved.plan.auto_move,
            limit_share_percent: saved.legacy_share_percent,
            allowed: saved
                .plan
                .allowed
                .into_iter()
                .map(|entry| entry.account)
                .collect(),
        })
    });
    write_project(tx, project, &plan, legacy.as_ref())?;
    // The person has just taken these away, so an earlier choice of one no longer holds an agent
    // there.
    for account in before {
        tx.execute(
            "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id = ?2",
            [project, account.as_str()],
        )?;
        tx.execute(
            "UPDATE role_accounts SET chosen_by = NULL WHERE account_id = ?1
             AND role_id IN (SELECT id FROM roles WHERE project_id = ?2)",
            [account.as_str(), project],
        )?;
    }
    Ok(())
}

fn account_ids(plan: &AccountPlan) -> Vec<String> {
    let allowed = plan.allowed.iter().map(|entry| &entry.account.account_id);
    let overflow = plan.overflow.iter().map(|entry| &entry.account_id);
    allowed.chain(overflow).cloned().collect()
}

fn subscription_ids(connection: &Connection) -> Result<Vec<String>, StoreError> {
    let rows = subscriptions(connection)?.into_iter();
    Ok(rows.map(|entry| entry.account.account_id).collect())
}

fn write_project(
    connection: &Connection,
    project: &str,
    plan: &AccountPlan,
    legacy: Option<&AccountProjectSettings>,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO project_account_settings (project_id, auto_move, plan_mode, revision, legacy_policy, all_accounts)
         VALUES (?1, ?2, 'managed', 1, ?3, ?4)
         ON CONFLICT (project_id) DO UPDATE SET auto_move = excluded.auto_move,
         all_accounts = excluded.all_accounts,
         plan_mode = 'managed', revision = revision + 1, legacy_policy = excluded.legacy_policy",
        params![project, plan.auto_move, legacy.map(to_json).transpose()?, plan.accounts.is_some()],
    )?;
    replace_primary(
        connection,
        project,
        plan.allowed.iter().map(|entry| {
            (
                &entry.account,
                entry.limit_share_percent,
                entry.five_hour_share_percent,
            )
        }),
    )?;
    connection.execute(
        "DELETE FROM project_account_overflow WHERE project_id = ?1",
        [project],
    )?;
    for (position, entry) in (0_i64..).zip(&plan.overflow) {
        connection.execute(
            "INSERT INTO project_account_overflow (project_id, account_id, position, max_percent, window)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project, entry.account_id, position,
                entry.maximum.as_ref().map(|maximum| maximum.max_percent),
                entry.maximum.as_ref().map(|maximum| &maximum.window)],
        )?;
    }
    Ok(())
}

pub(super) fn replace_primary<'a>(
    connection: &Connection,
    project: &str,
    entries: impl Iterator<Item = (&'a AccountProjectEntry, Option<u8>, Option<u8>)>,
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM project_accounts WHERE project_id = ?1",
        [project],
    )?;
    for (position, (entry, weekly, five_hour)) in (0_i64..).zip(entries) {
        connection.execute(
            "INSERT INTO project_accounts
             (project_id, account_id, position, spend_cap, limit_share_percent, five_hour_share_percent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![project, entry.account_id, position,
                entry.spend_cap.as_ref().map(to_json).transpose()?, weekly, five_hour],
        )?;
    }
    Ok(())
}

/// The accounts a new project works on: the template, and without one every connected subscription
/// with moves at a limit. Where no subscription is connected the project gets no plan, so an agent
/// still starts on a paid key that is its program's default (accounts.md 3.4).
fn for_new_project(connection: &Connection) -> Result<Option<AccountPlan>, StoreError> {
    Ok(match read_default(connection)?.plan {
        Some(plan) => Some(plan),
        None if subscriptions(connection)?.is_empty() => None,
        None => Some(AccountPlan {
            accounts: Some(AccountPlanAccounts::All),
            auto_move: true,
            ..AccountPlan::default()
        }),
    })
}

pub(super) fn snapshot_default(connection: &Connection, project: &str) -> Result<(), StoreError> {
    match for_new_project(connection)? {
        Some(plan) => write_project(connection, project, &plan, None),
        None => Ok(()),
    }
}
