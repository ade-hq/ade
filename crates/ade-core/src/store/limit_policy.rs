//! Live subscription policy and the evidence that holds a project at its threshold.

use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    accounts::gate::threshold,
    supervisor::now,
    wire::accounts::{AccountGateStop, AccountLimitReading},
};

use super::{
    Store, StoreError,
    entities::{read_many, read_one},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitAction {
    Move,
    WaitForReset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct LimitPolicy {
    pub(crate) used_percent: u8,
    pub(crate) action: LimitAction,
}

impl LimitPolicy {
    fn from_row(used_percent: u8, auto_move: bool) -> Self {
        Self {
            used_percent,
            action: if auto_move {
                LimitAction::Move
            } else {
                LimitAction::WaitForReset
            },
        }
    }

    pub(crate) fn moves(self) -> bool {
        self.action == LimitAction::Move
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct LimitPolicyView {
    pub(crate) revision: i64,
    default_revision: i64,
    #[serde(rename = "override")]
    pub(crate) own: Option<LimitPolicy>,
    pub(crate) effective: LimitPolicy,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ThresholdWindow {
    pub(crate) name: String,
    pub(crate) resets_at: Option<i64>,
}

pub(crate) struct ThresholdStop {
    pub(crate) stopped_at: i64,
    pub(crate) stop: AccountGateStop,
    pub(crate) windows: Vec<ThresholdWindow>,
}

pub(super) fn read(db: &Connection, project: Option<&str>) -> Result<LimitPolicyView, StoreError> {
    let (default_revision, default, project_revision, own) = db.query_row(
        "SELECT defaults.revision, defaults.used_percent, defaults.auto_move,
                policy.revision, policy.used_percent, policy.auto_move
         FROM default_limit_policy AS defaults
         LEFT JOIN project_limit_policy AS policy ON policy.project_id = ?1
         WHERE defaults.singleton = 1",
        [project],
        |row| {
            let percent: Option<u8> = row.get(4)?;
            let moves: Option<bool> = row.get(5)?;
            Ok((
                row.get(0)?,
                LimitPolicy::from_row(row.get(1)?, row.get(2)?),
                row.get::<_, Option<i64>>(3)?,
                percent
                    .zip(moves)
                    .map(|(percent, moves)| LimitPolicy::from_row(percent, moves)),
            ))
        },
    )?;
    let (revision, own) = if project.is_some() {
        (project_revision.unwrap_or(0), own)
    } else {
        (default_revision, Some(default))
    };
    Ok(LimitPolicyView {
        revision,
        default_revision,
        own,
        effective: own.unwrap_or(default),
    })
}

fn put_project(
    db: &Connection,
    project: &str,
    policy: Option<LimitPolicy>,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO project_limit_policy (project_id, revision, used_percent, auto_move)
         VALUES (?1, 1, ?2, ?3)
         ON CONFLICT (project_id) DO UPDATE SET revision = revision + 1,
             used_percent = excluded.used_percent, auto_move = excluded.auto_move",
        params![
            project,
            policy.map(|value| value.used_percent),
            policy.map(LimitPolicy::moves)
        ],
    )?;
    Ok(())
}

/// Adapters that explicitly write the old switch keep that choice without changing its percentage.
pub(super) fn put_explicit_action(
    db: &Connection,
    project: &str,
    moves: bool,
) -> Result<(), StoreError> {
    let current = read(db, Some(project))?;
    if current.effective.moves() != moves {
        put_project(
            db,
            project,
            Some(LimitPolicy::from_row(current.effective.used_percent, moves)),
        )?;
    }
    Ok(())
}

/// Import review explicitly selected this project's action, even if it equals the default.
pub(super) fn save_imported_action(db: &Connection, project: &str) -> Result<(), StoreError> {
    let current = read(db, Some(project))?;
    if current.own.is_none() {
        put_project(db, project, Some(current.effective))?;
        db.execute(
            "UPDATE project_account_settings SET revision = revision + 1 WHERE project_id = ?1",
            [project],
        )?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn limit_policy(
        &self,
        project: Option<&str>,
    ) -> Result<LimitPolicyView, StoreError> {
        read(&self.connection, project)
    }

    pub(crate) fn set_limit_policy(
        &mut self,
        project: Option<&str>,
        expected_revision: i64,
        policy: Option<LimitPolicy>,
    ) -> Result<LimitPolicyView, StoreError> {
        if policy.is_some_and(|policy| !(1..=100).contains(&policy.used_percent))
            || project.is_none() && policy.is_none()
        {
            return Err(StoreError::InvalidData("invalid subscription limit policy"));
        }
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let saved = read(&tx, project)?;
        if saved.revision != expected_revision {
            return Err(StoreError::AccountPlanConflict {
                revision: saved.revision,
            });
        }
        if saved.own == policy {
            return Ok(saved);
        }
        if let Some(project) = project {
            put_project(&tx, project, policy)?;
            tx.execute(
                "UPDATE project_account_settings SET revision = revision + 1 WHERE project_id = ?1",
                [project],
            )?;
        } else if let Some(policy) = policy {
            tx.execute(
                "UPDATE default_limit_policy SET revision = revision + 1,
                     used_percent = ?1, auto_move = ?2 WHERE singleton = 1",
                params![policy.used_percent, policy.moves()],
            )?;
            tx.execute(
                "UPDATE project_account_settings SET revision = revision + 1
                 WHERE NOT EXISTS (SELECT 1 FROM project_limit_policy AS policy
                      WHERE policy.project_id = project_account_settings.project_id
                      AND policy.used_percent IS NOT NULL)",
                [],
            )?;
        }
        let view = read(&tx, project)?;
        if view.effective.used_percent > saved.effective.used_percent {
            let at = now();
            for (project, account) in hold_keys(&tx, project, None)? {
                let limit = read(&tx, Some(&project))?;
                if limit.effective.used_percent <= saved.effective.used_percent
                    || view.default_revision != saved.default_revision && limit.own.is_some()
                {
                    continue;
                }
                if let Some(row) = self.account(&account)?
                    && let Some(reading) = &row.account.limits
                {
                    let proof_at = self.limit_evidence_at(&account, reading)?;
                    clear_relieved_stop(
                        &tx,
                        &project,
                        &account,
                        reading,
                        proof_at,
                        (at, self.account_reading_fresh_ms),
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(view)
    }

    pub(crate) fn threshold_stop(
        &self,
        project: &str,
        account: &str,
    ) -> Result<Option<ThresholdStop>, StoreError> {
        threshold_stop(&self.connection, project, account)
    }

    pub(crate) fn put_threshold_stop(
        &self,
        project: &str,
        account: &str,
        hold: &ThresholdStop,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO project_threshold_stops (project_id, account_id, stopped_at, stop, windows)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (project_id, account_id) DO UPDATE SET stopped_at = excluded.stopped_at,
                 stop = excluded.stop, windows = excluded.windows",
            params![project, account, hold.stopped_at, serde_json::to_string(&hold.stop)?,
                serde_json::to_string(&hold.windows)?],
        )?;
        Ok(())
    }
}

fn threshold_stop(
    db: &Connection,
    project: &str,
    account: &str,
) -> Result<Option<ThresholdStop>, StoreError> {
    let row = read_one(
        db,
        "SELECT stopped_at, stop, windows FROM project_threshold_stops
         WHERE project_id = ?1 AND account_id = ?2",
        params![project, account],
        |row| {
            Ok((
                row.get(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    row.map(|(stopped_at, stop, windows)| {
        Ok(ThresholdStop {
            stopped_at,
            stop: serde_json::from_str(&stop)?,
            windows: serde_json::from_str(&windows)?,
        })
    })
    .transpose()
}

fn hold_keys(
    db: &Connection,
    project: Option<&str>,
    account: Option<&str>,
) -> Result<Vec<(String, String)>, StoreError> {
    read_many(
        db,
        "SELECT project_id, account_id FROM project_threshold_stops
         WHERE (?1 IS NULL OR project_id = ?1) AND (?2 IS NULL OR account_id = ?2)",
        params![project, account],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

fn clear_relieved_stop(
    db: &Connection,
    project: &str,
    account: &str,
    reading: &AccountLimitReading,
    proof_at: Option<i64>,
    times: (i64, i64),
) -> Result<(), StoreError> {
    let Some(hold) = threshold_stop(db, project, account)? else {
        return Ok(());
    };
    let limit = read(db, Some(project))?.effective.used_percent;
    if threshold::relieved(&hold, reading, proof_at, limit, times) {
        db.execute(
            "DELETE FROM project_threshold_stops WHERE project_id = ?1 AND account_id = ?2",
            params![project, account],
        )?;
    }
    Ok(())
}

pub(super) fn clear_relieved_account_stops(
    db: &Connection,
    account: &str,
    reading: &AccountLimitReading,
    proof_at: Option<i64>,
    times: (i64, i64),
) -> Result<(), StoreError> {
    for (project, _) in hold_keys(db, None, Some(account))? {
        clear_relieved_stop(db, &project, account, reading, proof_at, times)?;
    }
    Ok(())
}

pub(super) fn clear_account_stops(db: &Connection, account: &str) -> Result<(), StoreError> {
    db.execute(
        "DELETE FROM project_threshold_stops WHERE account_id = ?1",
        [account],
    )?;
    Ok(())
}
