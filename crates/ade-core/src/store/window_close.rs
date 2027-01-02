//! Preferences and the one-shot restore list for an explicit desktop stop.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::supervisor::duty::{DEADLINE_MS, PROBE_DELAYS_MS};
use crate::wire::{
    accounts::parse_limit_timestamp,
    agents::{AccountClient, AdapterLimit, AdapterSession, RecoveryCause, RecoveryHistoryKind},
    common::Uuid7,
    session::{CloseBehavior, RestoreEntry, RestoreOutcome, RestoreSummaryEntry},
    terminals::{State, Survivors},
};

use super::{
    Episode, EpisodeState, HistoryRow, RecoveryWrite, Store, StoreError, entities::sqlite_integer,
};

const WINDOW_RESTORE_WAIT: &str = "window_restore";

impl Episode {
    pub(crate) fn is_window_restore(&self) -> bool {
        self.wait_reason.as_deref() == Some(WINDOW_RESTORE_WAIT)
    }
}

/// The summary also keeps the exact launch context for a refused restore across core restarts.
/// Dismissing the summary only hides its lines.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedRestore {
    #[serde(flatten)]
    pub entry: RestoreEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RestoreRole>,
}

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
        let summary: Vec<_> = summary
            .iter()
            .cloned()
            .map(|entry| SavedRestore { entry, retry: None })
            .collect();
        self.save_restored(&summary, &[], None, crate::supervisor::now(), 0)
    }

    /// What has become of the agents so far. `by_another`: the tabs that wait for a reset which
    /// another agent's stop has named. They hold no evidence of their own, so the person's press
    /// asks as at any stop. `left`: the agents that the core has yet to bring back.
    pub(crate) fn save_restored(
        &self,
        summary: &[SavedRestore],
        by_another: &[Uuid7],
        left: Option<&RestoreList>,
        at: i64,
        min_interval: i64,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut prior = if self.restore_list()?.is_some() {
            self.saved_restore_summary(false)?.unwrap_or_default()
        } else {
            Vec::new()
        };
        for saved in summary {
            let entry = &saved.entry;
            if let Some(retry) = &saved.retry
                && let Some(episode) =
                    self.window_restore_episode(saved, retry, at, min_interval)?
            {
                let mut opened = HistoryRow::of(&episode, RecoveryHistoryKind::Opened, at);
                opened.reason = Some(WINDOW_RESTORE_WAIT.into());
                opened.due_at = episode.due_at;
                super::recovery::put(
                    &transaction,
                    &RecoveryWrite {
                        policy: None,
                        episode: Some(&episode),
                        history: &[opened],
                        mail: None,
                    },
                )?;
            }
            if let RestoreOutcome::WaitingLimit { resets_at } = &entry.outcome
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
        // A restarted core can finish a list whose other entries settled in the previous core.
        // When the caller still has the whole list, keep its original order.
        prior.retain(|old| {
            !summary
                .iter()
                .any(|new| new.entry.role_id == old.entry.role_id)
        });
        prior.extend_from_slice(summary);
        transaction.execute(
            "UPDATE window_close SET restore_list = ?2, restore_summary = ?1, summary_dismissed = 0 WHERE singleton = 1",
            params![
                (!prior.is_empty()).then(|| serde_json::to_string(&prior)).transpose()?,
                left.map(serde_json::to_string).transpose()?,
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn window_restore_episode(
        &self,
        saved: &SavedRestore,
        entry: &RestoreRole,
        at: i64,
        min_interval: i64,
    ) -> Result<Option<Episode>, StoreError> {
        let Some(account) = &entry.account_id else {
            return Ok(None);
        };
        let Some(session) = entry.session.id.as_ref().filter(|_| entry.can_resume) else {
            return Ok(None);
        };
        if self.open_episode(&entry.role_id)?.is_some()
            || self.episode_of(&entry.role_id, entry.generation)?.is_some()
            || self.person_stop(&entry.role_id)?.is_some()
            || self
                .return_stop(&entry.terminal_id, entry.generation)?
                .is_some()
            || self.terminal(&entry.terminal_id)?.is_none_or(|row| {
                row.generation != entry.generation
                    || row.closed_at.is_some()
                    || !matches!(row.state, State::Exited | State::Lost)
            })
        {
            return Ok(None);
        }
        let Some(revision) = self.window_restore_revision(&entry.role_id)? else {
            return Ok(None);
        };
        let Some(stopped) = self
            .generation(&entry.terminal_id, entry.generation)?
            .filter(|generation| generation.survivors == Survivors::None)
            .and_then(|generation| generation.ended_at)
        else {
            return Ok(None);
        };
        let reset = match &saved.entry.outcome {
            RestoreOutcome::WaitingLimit { resets_at } => {
                resets_at.as_deref().and_then(parse_limit_timestamp)
            }
            RestoreOutcome::LimitUnknown => None,
            _ => return Ok(None),
        };
        let deadline = stopped.saturating_add(DEADLINE_MS);
        let dated = reset.filter(|reset| *reset > at);
        let due = dated.unwrap_or_else(|| at.saturating_add(PROBE_DELAYS_MS[0].max(min_interval)));
        Ok(Some(Episode {
            id: uuid::Uuid::now_v7().to_string(),
            project_id: entry.project_id.clone(),
            role_id: entry.role_id.clone(),
            terminal_id: entry.terminal_id.clone(),
            generation: entry.generation,
            current_generation: entry.generation,
            cause: RecoveryCause::Reset,
            state: EpisodeState::Waiting,
            revision,
            attempts: 0,
            session: Some((entry.session.client, session.clone())),
            account_id: Some(account.clone()),
            wait_reason: Some(WINDOW_RESTORE_WAIT.into()),
            wait_due_at: reset,
            wait_started_at: Some(at),
            probe: u32::from(dated.is_none()),
            checked_at: Some(at),
            due_at: Some(due.min(deadline)),
            deadline_at: deadline,
            op_id: None,
            target_generation: None,
            confirmed_at: None,
            reason: None,
            mail_id: None,
            notice_id: None,
            notified_at: None,
            opened_at: at,
            closed_at: None,
        }))
    }

    pub(crate) fn window_restore_revision(&self, role: &str) -> Result<Option<u64>, StoreError> {
        Ok(match self.recovery_policy(role)? {
            None => Some(0),
            Some(policy) if policy.writes_after(RecoveryCause::Reset) => Some(policy.revision),
            Some(_) => None,
        })
    }

    fn window_retry_saved(&self, episode: &Episode) -> Result<Option<SavedRestore>, StoreError> {
        Ok(self
            .saved_restore_summary(false)?
            .unwrap_or_default()
            .into_iter()
            .find(|saved| {
                saved.retry.is_some()
                    && saved.entry.role_id == episode.role_id
                    && saved.entry.terminal_id == episode.terminal_id
                    && saved.entry.generation == episode.generation
            }))
    }

    pub(crate) fn window_retry_entry(
        &self,
        episode: &Episode,
    ) -> Result<Option<RestoreRole>, StoreError> {
        Ok(self
            .window_retry_saved(episode)?
            .and_then(|saved| saved.retry))
    }

    pub(crate) fn window_retry_notice(
        &self,
        episode: &Episode,
    ) -> Result<Option<RestoreEntry>, StoreError> {
        Ok(self.window_retry_saved(episode)?.map(|saved| saved.entry))
    }

    pub(crate) fn restore_next_check_at(
        &self,
        role: &str,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<String>, StoreError> {
        let check = self.open_episode(role)?.filter(|episode| {
            episode.is_window_restore()
                && episode.state == EpisodeState::Waiting
                && episode.terminal_id == terminal
                && episode.current_generation == generation
        });
        if check.is_some() && self.person_stop(role)?.is_some() {
            return Ok(None);
        }
        Ok(check
            .and_then(|episode| episode.due_at)
            .map(crate::supervisor::timestamp))
    }

    pub(crate) fn restore_summary(&self) -> Result<Option<Vec<RestoreSummaryEntry>>, StoreError> {
        self.saved_restore_summary(true)?
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|saved| {
                        let mut entry = saved.entry;
                        if let Some(retry) = saved.retry
                            && let Some(episode) =
                                self.episode_of(&entry.role_id, entry.generation)?
                            && episode.is_window_restore()
                            && matches!(
                                episode.state,
                                EpisodeState::Verifying
                                    | EpisodeState::Watching
                                    | EpisodeState::Recovered
                            )
                        {
                            entry.outcome = if retry.stopped == Some(StopState::AtRest) {
                                RestoreOutcome::Continued
                            } else {
                                RestoreOutcome::Interrupted
                            };
                        }
                        Ok(RestoreSummaryEntry {
                            next_check_at: self.restore_next_check_at(
                                &entry.role_id,
                                &entry.terminal_id,
                                entry.generation,
                            )?,
                            entry,
                        })
                    })
                    .collect()
            })
            .transpose()
    }

    fn saved_restore_summary(
        &self,
        visible: bool,
    ) -> Result<Option<Vec<SavedRestore>>, StoreError> {
        let summary = self.connection.query_row(
            "SELECT CASE WHEN NOT ?1 OR summary_dismissed = 0 THEN restore_summary END FROM window_close WHERE singleton = 1",
            [visible],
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
