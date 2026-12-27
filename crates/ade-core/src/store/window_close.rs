//! Preferences and the one-shot restore list for an explicit desktop stop.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::wire::{
    agents::{AccountClient, AdapterLimit, AdapterSession},
    common::Uuid7,
    session::{CloseBehavior, RestoreEntry, RestoreOutcome},
};

use super::{Store, StoreError, entities::sqlite_integer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopState {
    AtRest,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreRole {
    pub role_id: Uuid7,
    pub project_id: Uuid7,
    pub title: String,
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub client: AccountClient,
    pub session: AdapterSession,
    pub can_resume: bool,
    pub account_id: Option<Uuid7>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub worktree_id: Option<Uuid7>,
    pub cwd: String,
    pub limit: Option<AdapterLimit>,
    pub stopped: Option<StopState>,
    #[serde(default)]
    pub escape_sent: bool,
    pub problem: Option<String>,
    /// Left over from an earlier opening: its client has not said yet who pays.
    #[serde(default)]
    pub waits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreList {
    /// The core already stores each tab's position. This list preserves the stop-time order.
    pub tabs: Vec<Uuid7>,
    pub roles: Vec<RestoreRole>,
    /// A crash during preparation does not opt in to automatic restore.
    pub committed: bool,
}

/// The list as it is stored while these agents wait.
fn still_waiting(roles: Vec<RestoreRole>) -> Result<Option<String>, StoreError> {
    let list = RestoreList {
        tabs: Vec::new(),
        roles,
        committed: true,
    };
    let stored = (!list.roles.is_empty()).then(|| serde_json::to_string(&list));
    Ok(stored.transpose()?)
}

impl Store {
    pub(crate) fn close_behavior(&self) -> Result<CloseBehavior, StoreError> {
        let behavior = self.connection.query_row(
            "SELECT behavior FROM window_close WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )?;
        match behavior.as_str() {
            "keep" => Ok(CloseBehavior::Keep),
            "stop" => Ok(CloseBehavior::Stop),
            "ask" => Ok(CloseBehavior::Ask),
            _ => Err(StoreError::InvalidData("unknown window close behavior")),
        }
    }

    pub(crate) fn set_close_behavior(&self, behavior: CloseBehavior) -> Result<(), StoreError> {
        let value = match behavior {
            CloseBehavior::Keep => "keep",
            CloseBehavior::Stop => "stop",
            CloseBehavior::Ask => "ask",
        };
        self.connection.execute(
            "UPDATE window_close SET behavior = ?1 WHERE singleton = 1",
            [value],
        )?;
        Ok(())
    }

    pub(crate) fn save_restore_list(&self, list: &RestoreList) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE window_close SET restore_list = ?1 WHERE singleton = 1",
            [serde_json::to_string(list)?],
        )?;
        Ok(())
    }

    pub(crate) fn restore_list(&self) -> Result<Option<RestoreList>, StoreError> {
        let list = self.connection.query_row(
            "SELECT restore_list FROM window_close WHERE singleton = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )?;
        list.as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Into::into)
    }

    /// `waiting`: the agents whose client has to say first who pays. They stay on the list.
    pub(crate) fn finish_restore(
        &self,
        summary: &[RestoreEntry],
        waiting: Vec<RestoreRole>,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        for entry in summary {
            self.keep_restore_limit(entry)?;
        }
        transaction.execute(
            "UPDATE window_close SET restore_list = ?1, restore_summary = ?2, summary_dismissed = 0 WHERE singleton = 1",
            params![
                still_waiting(waiting)?,
                (!summary.is_empty()).then(|| serde_json::to_string(summary)).transpose()?,
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Takes one agent off the list of those that wait, and puts its line in the place of the one that
    /// said so. After a summary that the person has dismissed a new one begins.
    pub(crate) fn settle_restore(
        &self,
        settled: &RestoreRole,
        line: Option<&RestoreEntry>,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut waiting = self
            .restore_list()?
            .map_or_else(Vec::new, |list| list.roles);
        waiting.retain(|role| {
            role.terminal_id != settled.terminal_id || role.generation != settled.generation
        });
        transaction.execute(
            "UPDATE window_close SET restore_list = ?1 WHERE singleton = 1",
            [still_waiting(waiting)?],
        )?;
        let shown = self.restore_summary()?;
        if let Some(line) = line {
            self.keep_restore_limit(line)?;
        }
        if line.is_some() || shown.is_some() {
            let mut summary = shown.unwrap_or_default();
            let place = summary
                .iter()
                .position(|one| one.terminal_id == settled.terminal_id);
            match (place, line) {
                (Some(place), Some(line)) => summary[place] = line.clone(),
                (Some(place), None) => {
                    summary.remove(place);
                }
                (None, Some(line)) => summary.push(line.clone()),
                (None, None) => {}
            }
            self.save_restore_summary(&summary)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Says of the agents that still wait that their clients are silent. Whether a line has changed.
    pub(crate) fn tell_silent_payers(&self) -> Result<bool, StoreError> {
        let Some(mut summary) = self.restore_summary()? else {
            return Ok(false);
        };
        let mut told = false;
        for line in &mut summary {
            if line.outcome == RestoreOutcome::CheckingPayer {
                line.outcome = RestoreOutcome::PayerSilent;
                told = true;
            }
        }
        if told {
            self.save_restore_summary(&summary)?;
        }
        Ok(told)
    }

    fn save_restore_summary(&self, summary: &[RestoreEntry]) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE window_close SET restore_summary = ?1, summary_dismissed = 0 WHERE singleton = 1",
            [(!summary.is_empty()).then(|| serde_json::to_string(summary)).transpose()?],
        )?;
        Ok(())
    }

    fn keep_restore_limit(&self, entry: &RestoreEntry) -> Result<(), StoreError> {
        if let RestoreOutcome::WaitingLimit { resets_at } = &entry.outcome {
            self.connection.execute(
                "INSERT INTO window_restore_limits (terminal_id, generation, resets_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (terminal_id) DO UPDATE SET generation = excluded.generation, resets_at = excluded.resets_at",
                params![entry.terminal_id, sqlite_integer(entry.generation)?, resets_at],
            )?;
        }
        Ok(())
    }

    pub(crate) fn restore_summary(&self) -> Result<Option<Vec<RestoreEntry>>, StoreError> {
        let summary = self.connection.query_row(
            "SELECT CASE WHEN summary_dismissed = 0 THEN restore_summary END FROM window_close WHERE singleton = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )?;
        summary
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Into::into)
    }

    pub(crate) fn restore_limit(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<Option<String>>, StoreError> {
        Ok(self.connection.query_row(
            "SELECT resets_at FROM window_restore_limits WHERE terminal_id = ?1 AND generation = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn dismiss_restore_summary(&self) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE window_close SET summary_dismissed = 1 WHERE singleton = 1",
            [],
        )?;
        Ok(())
    }
}
