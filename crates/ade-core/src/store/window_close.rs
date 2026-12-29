//! Preferences and the one-shot restore list for an explicit desktop stop.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::wire::{
    agents::{AccountClient, AdapterLimit, AdapterSession},
    common::Uuid7,
    session::{CloseBehavior, RestoreEntry},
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreList {
    /// The core already stores each tab's position. This list preserves the stop-time order.
    pub tabs: Vec<Uuid7>,
    pub roles: Vec<RestoreRole>,
    /// A crash during preparation does not opt in to automatic restore.
    pub committed: bool,
    /// The exact hold written by a prepared close without restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_stop_operation: Option<String>,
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

    pub(crate) fn cancel_close_without_restore(
        &mut self,
        operation: &str,
        roles_left_open: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        for role in roles_left_open {
            super::person_stop::clear(&tx, role, operation)?;
        }
        tx.execute(
            "UPDATE window_close SET restore_list = NULL WHERE singleton = 1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn finish_restore(&self, summary: &[RestoreEntry]) -> Result<(), StoreError> {
        self.save_restored(summary, &[], None)
    }

    /// What has become of the agents so far. `by_another`: the tabs that wait for a reset which
    /// another agent's stop has named. They hold no evidence of their own, so the person's press
    /// asks as at any stop. `left`: the agents that the core has yet to bring back.
    pub(crate) fn save_restored(
        &self,
        summary: &[RestoreEntry],
        by_another: &[Uuid7],
        left: Option<&RestoreList>,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        for entry in summary {
            if let crate::wire::session::RestoreOutcome::WaitingLimit { resets_at } = &entry.outcome
                && !by_another.contains(&entry.terminal_id)
            {
                transaction.execute(
                    "INSERT INTO window_restore_limits (terminal_id, generation, resets_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT (terminal_id) DO UPDATE SET generation = excluded.generation, resets_at = excluded.resets_at",
                    params![entry.terminal_id, sqlite_integer(entry.generation)?, resets_at],
                )?;
            }
        }
        transaction.execute(
            "UPDATE window_close SET restore_list = ?2, restore_summary = ?1, summary_dismissed = 0 WHERE singleton = 1",
            params![
                (!summary.is_empty()).then(|| serde_json::to_string(summary)).transpose()?,
                left.map(serde_json::to_string).transpose()?,
            ],
        )?;
        transaction.commit()?;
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
