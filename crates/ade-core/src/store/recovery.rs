//! Unattended role recovery: the owner's policy, the drain intents of an
//! orderly stop, episodes and their append-only history (recovery.md).

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    Millis, Store, StoreError,
    entities::{
        enum_text, from_text, optional_enum_text, optional_text, read_many, read_one,
        sqlite_integer, to_json, unsigned,
    },
};
use crate::{
    supervisor::{recovery_reason::RecoveryLaunch, timestamp},
    wire::{
        agents::{
            AccountClient, RecoveryAuthority, RecoveryCause, RecoveryHistoryEntry,
            RecoveryHistoryKind, RecoveryLast, RecoveryOutcome, RecoverySource, RecoveryState,
            RoleRecovery,
        },
        tasks::{TaskActor, TaskHolder, TaskNotice, TaskNoticeEvent},
    },
};

/// The owner's saved policy of one role. A role without one has every switch
/// off and no recovery authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryPolicy {
    pub role_id: String,
    pub on_reboot: bool,
    pub on_reset: bool,
    pub on_crash: bool,
    pub armed_at: Millis,
    pub pm_role_id: Option<String>,
    pub authority: RecoveryAuthority,
    pub revision: u64,
    /// The assigned duty role while the authority is `duty`.
    pub duty_role_id: Option<String>,
    pub outside: Option<(AccountClient, String)>,
    pub updated_at: Millis,
}

impl RecoveryPolicy {
    pub fn new(role_id: &str, at: Millis) -> Self {
        Self {
            role_id: role_id.into(),
            on_reboot: false,
            on_reset: false,
            on_crash: false,
            armed_at: at,
            pm_role_id: None,
            authority: RecoveryAuthority::None,
            revision: 0,
            duty_role_id: None,
            outside: None,
            updated_at: at,
        }
    }

    pub fn switch(&self, cause: RecoveryCause) -> bool {
        match cause {
            RecoveryCause::Reboot => self.on_reboot,
            RecoveryCause::Reset => self.on_reset,
            RecoveryCause::Crash => self.on_crash,
        }
    }

    /// Whether adehq itself may write to the role after a stop of this cause.
    pub(crate) fn writes_after(&self, cause: RecoveryCause) -> bool {
        self.authority == RecoveryAuthority::Ade && self.switch(cause)
    }

    /// Who may ask for this role's recovery: ADE's own writer, the assigned
    /// integrated duty, or nobody. Episodes open only under one of the first two.
    pub fn writer(&self) -> Option<RecoverySource> {
        match self.authority {
            RecoveryAuthority::Ade => Some(RecoverySource::Core),
            RecoveryAuthority::Duty => Some(RecoverySource::Duty),
            RecoveryAuthority::None | RecoveryAuthority::Outside => None,
        }
    }
}

/// What a generation's own end recorded for recovery (recovery.md, qualifying stops).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryMark {
    /// An explicit stop, removal or reap admitted for this generation.
    pub stop: Option<String>,
    /// The adapter held a verified limit when the generation ended.
    pub at_limit: bool,
    pub resets_at: Option<Millis>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeState {
    Waiting,
    Starting,
    Verifying,
    Watching,
    Recovered,
    Failed,
    Cancelled,
}

impl EpisodeState {
    pub fn is_open(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Starting | Self::Verifying | Self::Watching
        )
    }
}

/// One recovery episode, keyed by role and the generation whose qualifying end
/// opened it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub id: String,
    pub project_id: String,
    pub role_id: String,
    pub terminal_id: String,
    pub generation: u64,
    pub current_generation: u64,
    pub cause: RecoveryCause,
    pub state: EpisodeState,
    pub revision: u64,
    pub attempts: u32,
    pub session: Option<(AccountClient, String)>,
    pub account_id: Option<String>,
    pub wait_reason: Option<String>,
    pub wait_due_at: Option<Millis>,
    pub wait_started_at: Option<Millis>,
    pub probe: u32,
    /// The newest reading or edit of its account that the wait has seen. A later one wakes it.
    pub checked_at: Option<Millis>,
    pub due_at: Option<Millis>,
    pub deadline_at: Millis,
    pub op_id: Option<String>,
    pub target_generation: Option<u64>,
    pub confirmed_at: Option<Millis>,
    pub reason: Option<String>,
    pub mail_id: Option<String>,
    pub notice_id: Option<String>,
    pub notified_at: Option<Millis>,
    pub opened_at: Millis,
    pub closed_at: Option<Millis>,
}

impl Episode {
    pub fn outcome(&self) -> Option<RecoveryOutcome> {
        match self.state {
            EpisodeState::Recovered => Some(RecoveryOutcome::Recovered),
            EpisodeState::Failed => Some(RecoveryOutcome::Failed),
            EpisodeState::Cancelled => Some(RecoveryOutcome::Cancelled),
            _ => None,
        }
    }

    pub(crate) fn finish_charge_wait(&mut self, at: Millis) {
        if self.wait_reason.as_deref() != Some(crate::pty::EXTRA_CHARGES_UNANSWERED) {
            return;
        }
        if let Some(started) = self.wait_started_at.take() {
            let elapsed = at.saturating_sub(started.max(self.opened_at)).max(0);
            self.deadline_at = self.deadline_at.saturating_add(elapsed);
        }
        self.probe = 0;
    }
}

/// One history row. The store numbers it within its role when it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub role_id: String,
    pub project_id: String,
    pub episode_id: Option<String>,
    pub at: Millis,
    pub kind: RecoveryHistoryKind,
    pub source: RecoverySource,
    pub cause: Option<RecoveryCause>,
    pub from_generation: Option<u64>,
    pub to_generation: Option<u64>,
    pub account_id: Option<String>,
    pub reason: Option<String>,
    pub due_at: Option<Millis>,
    pub op_id: Option<String>,
}

impl HistoryRow {
    pub fn of(episode: &Episode, kind: RecoveryHistoryKind, at: Millis) -> Self {
        Self {
            role_id: episode.role_id.clone(),
            project_id: episode.project_id.clone(),
            episode_id: Some(episode.id.clone()),
            at,
            kind,
            source: RecoverySource::Core,
            cause: Some(episode.cause),
            from_generation: Some(episode.current_generation),
            to_generation: episode.target_generation,
            account_id: episode.account_id.clone(),
            reason: None,
            due_at: None,
            op_id: None,
        }
    }
}

/// The waits that end only when a person acts.
fn ends_by_a_person(reason: &str) -> bool {
    matches!(
        reason,
        "project_paused" | "invalid_pick_policy" | "session_open" | "sign_in"
    )
}

impl RoleRecovery {
    /// Whether adehq itself starts this agent, which does not run, so that nobody is asked to: the
    /// same answer as in the agent's tab (`adehqReturns` in ui/src/core/comes-back.ts).
    pub(crate) fn adehq_starts(&self) -> bool {
        match self.state {
            RecoveryState::Starting | RecoveryState::Verifying => {
                self.authority != RecoveryAuthority::Outside
            }
            RecoveryState::Waiting => {
                self.authority == RecoveryAuthority::Ade
                    && !self
                        .waiting
                        .as_deref()
                        .is_some_and(|reason| ends_by_a_person(reason) || reason == "try_failed")
            }
            _ => false,
        }
    }
}

impl Episode {
    /// A person has to act before any start: its wait ends only then, or it gave up on that.
    pub(crate) fn waits_for_a_person(&self) -> bool {
        let reason = match self.state {
            EpisodeState::Waiting => &self.wait_reason,
            EpisodeState::Failed => &self.reason,
            _ => return false,
        };
        reason.as_deref().is_some_and(ends_by_a_person)
    }

    /// Its wait is said before the word of a failed try: a person has to act first, or a hold
    /// lasts.
    pub(crate) fn says_its_own_wait(&self) -> bool {
        self.waits_for_a_person()
            || self.state == EpisodeState::Waiting
                && matches!(
                    self.wait_reason.as_deref(),
                    Some(
                        "account_held"
                            | "claude_copy_approval"
                            | crate::pty::EXTRA_CHARGES_UNANSWERED
                    )
                )
    }
}

/// That the one try by time failed and a person has to start the agent.
#[derive(Debug, Clone, Copy)]
pub struct TryFailed {
    /// No agent got the letter, so the person hears it from the list of what waits for them.
    pub unheard: bool,
    pub at: Millis,
}

/// A core-authored PM notice about an episode's outcome (tasks.md, recovery notices).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryMail {
    pub id: String,
    pub project_id: String,
    pub to: TaskHolder,
    pub event: TaskNoticeEvent,
    pub text: String,
    pub at: Millis,
}

/// Recovery rows written together in one transaction, with the entity changes
/// beside them in the same `Change` list.
#[derive(Debug, Clone, Copy)]
pub struct RecoveryWrite<'a> {
    pub policy: Option<&'a RecoveryPolicy>,
    pub episode: Option<&'a Episode>,
    pub history: &'a [HistoryRow],
    pub mail: Option<&'a RecoveryMail>,
}

impl Store {
    pub(crate) fn recovery_policy(&self, role: &str) -> Result<Option<RecoveryPolicy>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM role_recovery WHERE role_id = ?1",
            [role],
            policy,
        )
    }

    /// Every policy whose role is live.
    pub(crate) fn recovery_policies(&self) -> Result<Vec<RecoveryPolicy>, StoreError> {
        read_many(
            &self.connection,
            "SELECT p.* FROM role_recovery p JOIN roles r ON r.id = p.role_id
             WHERE r.removed_at IS NULL ORDER BY p.role_id",
            [],
            policy,
        )
    }

    /// An outside launcher owns this vendor session: ADE launches none of it.
    pub(crate) fn outside_recovery(
        &self,
        client: AccountClient,
        session: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_recovery
             WHERE authority = 'outside' AND outside_client = ?1 AND outside_session = ?2)",
            params![enum_text(client)?, session],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn open_episode(&self, role: &str) -> Result<Option<Episode>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM recovery_episodes WHERE role_id = ?1 AND closed_at IS NULL",
            [role],
            episode,
        )
    }

    pub(crate) fn open_episodes(&self) -> Result<Vec<Episode>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM recovery_episodes WHERE closed_at IS NULL ORDER BY opened_at, id",
            [],
            episode,
        )
    }

    /// Live roles whose current recovery policy still waits for an answer on this account.
    /// With no account filter, the first row of each account is its oldest live waiter.
    pub(crate) fn extra_charge_waiters(
        &self,
        account: Option<&str>,
    ) -> Result<Vec<Episode>, StoreError> {
        read_many(
            &self.connection,
            "SELECT e.* FROM recovery_episodes e
             JOIN roles r ON r.id = e.role_id AND r.removed_at IS NULL
             JOIN projects p ON p.id = e.project_id AND p.removed_at IS NULL
             JOIN role_recovery policy ON policy.role_id = e.role_id
             WHERE e.closed_at IS NULL AND e.state = 'waiting' AND e.wait_reason = ?2
               AND e.account_id IS NOT NULL AND (?1 IS NULL OR e.account_id = ?1)
               AND policy.revision = e.revision AND policy.authority IN ('ade', 'duty')
               AND CASE e.cause
                     WHEN 'reboot' THEN policy.on_reboot
                     WHEN 'reset' THEN policy.on_reset
                     WHEN 'crash' THEN policy.on_crash
                   END = 1
             ORDER BY e.opened_at, e.id",
            params![account, crate::pty::EXTRA_CHARGES_UNANSWERED],
            episode,
        )
    }

    pub(crate) fn episode_of(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<Option<Episode>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM recovery_episodes WHERE role_id = ?1 AND generation = ?2",
            params![role, sqlite_integer(generation)?],
            episode,
        )
    }

    /// The newest closed episode, for the role's last outcome.
    pub(crate) fn last_episode(&self, role: &str) -> Result<Option<Episode>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM recovery_episodes WHERE role_id = ?1 AND closed_at IS NOT NULL
             ORDER BY closed_at DESC, id DESC LIMIT 1",
            [role],
            episode,
        )
    }

    /// Crash episodes other than `except` with a launch admitted since `since`:
    /// the rolling budget counts admissions when they happen, not when the
    /// episode opened (recovery.md, attempts).
    pub(crate) fn crash_admissions_since(
        &self,
        role: &str,
        since: Millis,
        except: Option<&str>,
    ) -> Result<u32, StoreError> {
        let count: i64 = self.connection.query_row(
            "SELECT count(DISTINCT h.episode_id) FROM recovery_history h
             JOIN recovery_episodes e ON e.id = h.episode_id
             WHERE h.role_id = ?1 AND h.kind = 'attempt' AND h.at >= ?2 AND e.cause = 'crash'
               AND (?3 IS NULL OR e.id <> ?3)",
            params![role, since, except],
            |row| row.get(0),
        )?;
        u32::try_from(count).map_err(|_| StoreError::InvalidData("crash episode count"))
    }

    /// An explicit stop, removal or reap admitted for this generation: no end
    /// of it qualifies, whatever came first.
    pub(crate) fn mark_stop(
        &self,
        terminal: &str,
        generation: u64,
        reason: &str,
        at: Millis,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO recovery_marks (terminal_id, generation, stop_reason, recorded_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (terminal_id, generation) DO UPDATE
             SET stop_reason = COALESCE(recovery_marks.stop_reason, excluded.stop_reason)",
            params![terminal, sqlite_integer(generation)?, reason, at],
        )?;
        Ok(())
    }

    pub(crate) fn recovery_mark(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<RecoveryMark, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT stop_reason, at_limit, CASE WHEN at_limit THEN resets_at END FROM recovery_marks
             WHERE terminal_id = ?1 AND generation = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| {
                Ok(RecoveryMark {
                    stop: row.get(0)?,
                    at_limit: row.get(1)?,
                    resets_at: row.get(2)?,
                })
            },
        )?
        .unwrap_or_default())
    }

    /// Keep the date of this live stop while its full reading can still be seen. `at_limit`
    /// remains false until the generation ends, and a later stop has a different `since`.
    pub(crate) fn remember_live_limit_reset(
        &self,
        terminal: &str,
        generation: u64,
        since: Millis,
        reset: Millis,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO recovery_marks (terminal_id, generation, resets_at, recorded_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (terminal_id, generation) DO UPDATE
             SET resets_at = excluded.resets_at, recorded_at = excluded.recorded_at
             WHERE NOT recovery_marks.at_limit AND (recovery_marks.resets_at IS NOT excluded.resets_at
                 OR recovery_marks.recorded_at <> excluded.recorded_at)",
            params![terminal, sqlite_integer(generation)?, reset, since],
        )?;
        Ok(())
    }

    pub(super) fn live_limit_reset(
        &self,
        terminal: &str,
        generation: u64,
        since: Millis,
    ) -> Result<Option<Millis>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT resets_at FROM recovery_marks
             WHERE terminal_id = ?1 AND generation = ?2 AND recorded_at = ?3 AND NOT at_limit",
            params![terminal, sqlite_integer(generation)?, since],
            |row| row.get(0).map_err(StoreError::from),
        )?
        .flatten())
    }

    /// Closed episodes whose owner notification was allocated and not yet delivered.
    pub(crate) fn undelivered_owner_notices(&self) -> Result<Vec<Episode>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM recovery_episodes
             WHERE state IN ('failed', 'recovered') AND notice_id IS NOT NULL AND notified_at IS NULL",
            [],
            episode,
        )
    }

    pub(crate) fn mark_owner_notified(&self, id: &str, at: Millis) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE recovery_episodes SET notified_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        Ok(())
    }

    /// The drained generations, with whether each sat at its limit.
    pub(crate) fn drains(&self) -> Result<HashMap<(String, u64), bool>, StoreError> {
        read_many(
            &self.connection,
            "SELECT terminal_id, generation, at_limit FROM recovery_drains",
            [],
            |row| Ok(((row.get(0)?, unsigned(row.get(1)?)?), row.get(2)?)),
        )
        .map(|rows| rows.into_iter().collect())
    }

    /// The next start consumed them.
    pub(crate) fn clear_drains(&self) -> Result<(), StoreError> {
        self.connection.execute("DELETE FROM recovery_drains", [])?;
        Ok(())
    }

    /// The newest decision about the line that tells a recovered generation to go on: when and
    /// which reason (recovery.md, going on with the work).
    pub(crate) fn continuation(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<Option<(Millis, String)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT at, reason FROM recovery_history
             WHERE role_id = ?1 AND kind = 'continuation' AND to_generation = ?2
             ORDER BY seq DESC LIMIT 1",
            params![role, sqlite_integer(generation)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    /// The last launch of an episode that carried the line: its generation, when, and whether
    /// the line is known to have arrived.
    pub(crate) fn carried_line(
        &self,
        role: &str,
        episode: &str,
    ) -> Result<Option<(u64, Millis, bool)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT s.to_generation, s.at, EXISTS (SELECT 1 FROM recovery_history d
                 WHERE d.role_id = s.role_id AND d.episode_id = s.episode_id
                   AND d.to_generation = s.to_generation AND d.seq > s.seq
                   AND d.kind = 'continuation' AND d.reason = 'delivered')
             FROM recovery_history s
             WHERE s.role_id = ?1 AND s.episode_id = ?2
               AND s.kind = 'continuation' AND s.reason = 'sent'
             ORDER BY s.seq DESC LIMIT 1",
            params![role, episode],
            |row| Ok((unsigned(row.get(0)?)?, row.get(1)?, row.get(2)?)),
        )
    }

    /// The reset for which a standing role was last given the line (recovery.md, a role that
    /// stands at its limit). Its rows belong to no episode, and a line for room alone has no
    /// reset.
    pub(crate) fn told_reset(&self, role: &str) -> Result<Option<Millis>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT due_at FROM recovery_history
             WHERE role_id = ?1 AND episode_id IS NULL
               AND kind = 'continuation' AND reason = 'sent' AND due_at IS NOT NULL
             ORDER BY seq DESC LIMIT 1",
            params![role],
            |row| Ok(row.get(0)?),
        )?
        .flatten())
    }

    /// When the core last made this standing role go on because room alone had ended its limit,
    /// and in which generation.
    pub(crate) fn went_on_for_room(&self, role: &str) -> Result<Option<(Millis, u64)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT at, to_generation FROM recovery_history
             WHERE role_id = ?1 AND episode_id IS NULL
               AND kind = 'continuation' AND reason = 'sent' AND cause = 'reset'
               AND source = 'core' AND due_at IS NULL
             ORDER BY seq DESC LIMIT 1",
            params![role],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?)),
        )
    }

    /// The launch recorded for the generation whose recovery is being confirmed.
    pub(crate) fn recovery_launch_reason(
        &self,
        episode: &Episode,
    ) -> Result<Option<String>, StoreError> {
        let Some(target) = episode.target_generation else {
            return Ok(None);
        };
        Ok(read_one(
            &self.connection,
            "SELECT reason FROM recovery_history
             WHERE role_id = ?1 AND episode_id = ?2 AND kind = 'attempt' AND to_generation = ?3
             ORDER BY seq DESC LIMIT 1",
            params![episode.role_id, episode.id, sqlite_integer(target)?],
            |row| Ok(row.get(0)?),
        )?
        .flatten())
    }

    /// The launches that an episode has made.
    pub(crate) fn launches_of(&self, episode: &str) -> Result<u32, StoreError> {
        let count: i64 = self.connection.query_row(
            "SELECT count(*) FROM recovery_history WHERE episode_id = ?1 AND kind = 'attempt'",
            [episode],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Whether the role was already told to go on after the reset at `reset`, by a restart of a
    /// standing role or by an episode.
    pub(crate) fn restarted_after(&self, role: &str, reset: Millis) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM recovery_history
             WHERE role_id = ?1 AND kind = 'continuation' AND reason = 'sent' AND cause = 'reset'
               AND at >= ?2)",
            params![role, reset],
            |row| row.get(0),
        )?)
    }

    /// Whether this episode has waited for a sign-in, when the record of its stop had no time.
    pub(crate) fn waited_for_sign_in(&self, role: &str, episode: &str) -> Result<bool, StoreError> {
        let waited = read_one(
            &self.connection,
            "SELECT seq FROM recovery_history
             WHERE role_id = ?1 AND episode_id = ?2 AND kind = 'waiting' AND reason = 'sign_in'
             LIMIT 1",
            params![role, episode],
            |row| Ok(row.get::<_, i64>(0)?),
        )?;
        Ok(waited.is_some())
    }

    /// The accounts that the history of this episode names, each with its reason.
    pub(crate) fn told_in_episode(
        &self,
        episode: &Episode,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut rows = self.connection.prepare(
            "SELECT DISTINCT account_id, reason FROM recovery_history
             WHERE role_id = ?1 AND episode_id = ?2 AND kind = 'waiting'
               AND account_id IS NOT NULL AND reason IS NOT NULL",
        )?;
        let rows = rows.query_map(params![episode.role_id, episode.id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When the core last restarted this role because it stood after a limit reset. A line in a
    /// dialogue starts no generation.
    fn last_restart(&self, role: &str) -> Result<Option<Millis>, StoreError> {
        read_one(
            &self.connection,
            "SELECT at FROM recovery_history
             WHERE role_id = ?1 AND episode_id IS NULL AND from_generation <> to_generation
               AND kind = 'continuation' AND reason = 'sent' AND source = 'core'
             ORDER BY seq DESC LIMIT 1",
            params![role],
            |row| Ok(row.get(0)?),
        )
    }

    /// Whether the core itself restarted a standing role into this generation.
    pub(crate) fn restarted_by_core(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM recovery_history
             WHERE role_id = ?1 AND to_generation = ?2 AND episode_id IS NULL
               AND kind = 'continuation' AND reason = 'sent' AND source = 'core')",
            params![role, sqlite_integer(generation)?],
            |row| row.get(0),
        )?)
    }

    /// Such a line when the core stopped before it wrote down what became of it, for a generation
    /// in `from..=to`: its generation, when, and its turn id.
    pub(crate) fn undecided_line(
        &self,
        role: &str,
        (from, to): (u64, u64),
    ) -> Result<Option<(u64, Millis, Option<String>)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT s.to_generation, s.at, s.op_id FROM recovery_history s
             WHERE s.role_id = ?1 AND s.episode_id IS NULL
               AND s.kind = 'continuation' AND s.reason = 'sent'
               AND s.to_generation BETWEEN ?2 AND ?3
               AND NOT EXISTS (SELECT 1 FROM recovery_history d
                   WHERE d.role_id = s.role_id AND d.op_id = s.op_id
                     AND d.kind = 'continuation' AND d.seq > s.seq)
             ORDER BY s.seq DESC LIMIT 1",
            params![role, sqlite_integer(from)?, sqlite_integer(to)?],
            |row| Ok((unsigned(row.get(0)?)?, row.get(1)?, row.get(2)?)),
        )
    }

    /// What was last said of the one try by time at this generation, unless a wait for a new reset
    /// has been stored since (recovery.md, "Limits and resets"). The time of a hold, or of a model's
    /// capacity, is not one. It stands in the history, so a restart of the core and the end of the
    /// recovery keep it.
    pub(crate) fn try_failed(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<Option<TryFailed>, StoreError> {
        let found = self
            .connection
            .query_row(
                "SELECT reason, at FROM recovery_history WHERE role_id = ?1
                     AND (reason IN ('try_failed', 'try_failed_unheard') AND from_generation = ?2
                         OR kind = 'waiting' AND reason IN ('limit', 'gate') AND due_at IS NOT NULL)
                 ORDER BY seq DESC LIMIT 1",
                params![role, sqlite_integer(generation)?],
                |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        Ok(found.and_then(|(reason, at)| {
            let unheard = match reason.as_deref()? {
                "try_failed" => false,
                "try_failed_unheard" => true,
                _ => return None,
            };
            Some(TryFailed { unheard, at })
        }))
    }

    pub(crate) fn recovery_history(
        &self,
        role: &str,
        after: u64,
        limit: u32,
    ) -> Result<(Vec<RecoveryHistoryEntry>, bool), StoreError> {
        let mut entries = read_many(
            &self.connection,
            "SELECT h.*, e.reason AS launch_reason FROM recovery_history h
             LEFT JOIN recovery_episodes e ON e.id = h.episode_id
               AND h.kind = 'recovered' AND e.state = 'recovered'
             WHERE h.role_id = ?1 AND h.seq > ?2 ORDER BY h.seq LIMIT ?3",
            params![role, sqlite_integer(after)?, i64::from(limit) + 1],
            history_entry,
        )?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        Ok((entries, more))
    }

    /// Why a recovery waits, as it is said (recovery.md, "What the interface shows"). Once the one
    /// try by time has failed, adehq promises no start: the reason is the mark's, unless a person
    /// has to act before any start, which says more. The episode keeps its own reason.
    fn shown_wait(&self, episode: &Episode) -> Result<Option<String>, StoreError> {
        if episode.is_window_restore() && episode.state == EpisodeState::Waiting {
            return Ok(Some(
                if episode
                    .wait_due_at
                    .is_some_and(|reset| reset > crate::supervisor::now())
                {
                    "limit"
                } else {
                    "reading"
                }
                .into(),
            ));
        }
        let Some(reason) = episode
            .wait_reason
            .as_deref()
            .filter(|_| episode.state == EpisodeState::Waiting)
        else {
            return Ok(None);
        };
        let failed = !episode.says_its_own_wait()
            && self
                .try_failed(&episode.role_id, episode.current_generation)?
                .is_some();
        Ok(Some(if failed { "try_failed" } else { reason }.into()))
    }

    /// The owner-visible state of a role's recovery; `None` without a saved policy.
    pub(crate) fn role_recovery_view(
        &self,
        role: &str,
    ) -> Result<Option<RoleRecovery>, StoreError> {
        let Some(policy) = self.recovery_policy(role)? else {
            return Ok(None);
        };
        let mut open = self.open_episode(role)?;
        if open.as_ref().is_some_and(Episode::is_window_restore)
            && self.person_stop(role)?.is_some()
        {
            open = None;
        }
        let last = self.last_episode(role)?.and_then(|episode| {
            let successor_charges =
                crate::wire::agents::RecoverySuccessorCharges::from_stored_reason(
                    episode.reason.as_deref(),
                );
            let launch = RecoveryLaunch::from_stored_reason(episode.reason.as_deref());
            let fresh_session = launch.and_then(RecoveryLaunch::fresh_session);
            let replacement_generation = launch
                .filter(|launch| !matches!(launch, RecoveryLaunch::Resume))
                .and(episode.target_generation);
            Some(RecoveryLast {
                outcome: episode.outcome()?,
                cause: episode.cause,
                reason: if successor_charges.is_some() {
                    Some(crate::wire::agents::RecoverySuccessorCharges::display_reason().into())
                } else if matches!(
                    launch,
                    Some(RecoveryLaunch::Resume | RecoveryLaunch::Fresh(_))
                ) {
                    None
                } else {
                    episode.reason
                },
                successor_charges,
                fresh_session,
                replacement_generation,
                at: timestamp(episode.closed_at?),
            })
        });
        let waiting = open
            .as_ref()
            .map(|episode| self.shown_wait(episode))
            .transpose()?
            .flatten();
        let mut other_reset = None;
        if waiting.as_deref() == Some("limit")
            && let Some(episode) = open.as_ref()
            && episode.state == EpisodeState::Waiting
            && let (Some(account), Some(reset)) = (&episode.account_id, episode.wait_due_at)
            && let Some(own) =
                self.claude_account(&episode.terminal_id, episode.current_generation)?
            && own.account_id != *account
        {
            other_reset = Some((account, reset));
        }
        // A check cannot start the role until the person acts.
        let needs_account = matches!(waiting.as_deref(), Some("sign_in" | "claude_copy_approval"));
        let timeless = needs_account || waiting.as_deref() == Some("try_failed");
        Ok(Some(RoleRecovery {
            on_reboot: policy.on_reboot,
            on_reset: policy.on_reset,
            on_crash: policy.on_crash,
            pm_role_id: policy.pm_role_id,
            authority: policy.authority,
            revision: policy.revision,
            duty_role_id: policy.duty_role_id,
            state: match open.as_ref().map(|episode| episode.state) {
                Some(EpisodeState::Waiting) => RecoveryState::Waiting,
                Some(EpisodeState::Starting) => RecoveryState::Starting,
                Some(EpisodeState::Verifying) => RecoveryState::Verifying,
                Some(EpisodeState::Watching) => RecoveryState::Watching,
                _ => RecoveryState::Idle,
            },
            cause: open.as_ref().map(|episode| episode.cause),
            attempts: open.as_ref().map_or(0, |episode| episode.attempts),
            waiting,
            next_check_at: open
                .as_ref()
                .filter(|_| !timeless)
                .and_then(|episode| episode.due_at)
                .map(timestamp),
            deadline_at: open
                .as_ref()
                .filter(|episode| {
                    episode.wait_reason.as_deref() != Some(crate::pty::EXTRA_CHARGES_UNANSWERED)
                })
                .map(|episode| timestamp(episode.deadline_at)),
            last,
            restarted_at: self.last_restart(role)?.map(timestamp),
            waiting_account_id: open
                .as_ref()
                .filter(|_| needs_account)
                .and_then(|episode| episode.account_id.clone()),
            waiting_reset_account_id: other_reset.map(|(account, _)| account.clone()),
            waiting_reset_at: other_reset.map(|(_, reset)| timestamp(reset)),
        }))
    }
}

/// The verified vendor limit a generation held when it ended, with its reset
/// when the vendor named one (recovery.md, qualifying stops).
pub(crate) fn held_limit(adapter: &crate::claude::Generation) -> Option<Option<Millis>> {
    let binding = &adapter.binding;
    (binding.state == crate::wire::agents::AdapterState::AtLimit || binding.limit.is_some()).then(
        || {
            binding
                .limit
                .as_ref()
                .and_then(|limit| limit.resets_at.as_deref())
                .and_then(crate::wire::accounts::parse_limit_timestamp)
        },
    )
}

/// Save the orderly drain in the same transaction as the generation's end.
pub(super) fn put_drain(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    at: Millis,
    at_limit: bool,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO recovery_drains (terminal_id, generation, recorded_at, at_limit)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (terminal_id, generation) DO NOTHING",
        params![terminal, sqlite_integer(generation)?, at, at_limit],
    )?;
    Ok(())
}

pub(super) fn put_limit_mark(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    resets_at: Option<Millis>,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO recovery_marks (terminal_id, generation, at_limit, resets_at, recorded_at)
         VALUES (?1, ?2, 1, ?3, ?4)
         ON CONFLICT (terminal_id, generation) DO UPDATE
         SET at_limit = 1, resets_at = excluded.resets_at",
        params![terminal, sqlite_integer(generation)?, resets_at, at],
    )?;
    Ok(())
}

pub(super) fn put(connection: &Connection, write: &RecoveryWrite<'_>) -> Result<(), StoreError> {
    if let Some(policy) = write.policy {
        put_policy(connection, policy)?;
    }
    if let Some(episode) = write.episode {
        put_episode(connection, episode)?;
    }
    for row in write.history {
        append_history(connection, row)?;
    }
    if let Some(mail) = write.mail {
        put_mail(connection, mail)?;
    }
    Ok(())
}

fn put_policy(connection: &Connection, policy: &RecoveryPolicy) -> Result<(), StoreError> {
    let (client, session) = match &policy.outside {
        Some((client, session)) => (Some(enum_text(client)?), Some(session.as_str())),
        None => (None, None),
    };
    connection.execute(
        "INSERT INTO role_recovery (role_id, on_reboot, on_reset, on_crash, armed_at, pm_role_id,
             authority, revision, outside_client, outside_session, updated_at, duty_role_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT (role_id) DO UPDATE SET on_reboot = excluded.on_reboot,
             on_reset = excluded.on_reset, on_crash = excluded.on_crash,
             armed_at = excluded.armed_at, pm_role_id = excluded.pm_role_id,
             authority = excluded.authority, revision = excluded.revision,
             outside_client = excluded.outside_client, outside_session = excluded.outside_session,
             updated_at = excluded.updated_at, duty_role_id = excluded.duty_role_id",
        params![
            policy.role_id,
            policy.on_reboot,
            policy.on_reset,
            policy.on_crash,
            policy.armed_at,
            policy.pm_role_id,
            enum_text(policy.authority)?,
            sqlite_integer(policy.revision)?,
            client,
            session,
            policy.updated_at,
            policy.duty_role_id,
        ],
    )?;
    Ok(())
}

fn put_episode(connection: &Connection, episode: &Episode) -> Result<(), StoreError> {
    let optional = |value: Option<u64>| value.map(sqlite_integer).transpose();
    let (client, session) = match &episode.session {
        Some((client, session)) => (Some(enum_text(client)?), Some(session.as_str())),
        None => (None, None),
    };
    connection.execute(
        "INSERT INTO recovery_episodes (id, project_id, role_id, terminal_id, generation,
             current_generation, cause, state, revision, attempts, session_client, session_id,
             account_id, wait_reason, wait_due_at, wait_started_at, probe, due_at, deadline_at,
             op_id, target_generation, confirmed_at, reason, mail_id, notice_id, notified_at,
             opened_at, closed_at, checked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
             ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)
         ON CONFLICT (id) DO UPDATE SET current_generation = excluded.current_generation,
             state = excluded.state, attempts = excluded.attempts,
             session_client = excluded.session_client, session_id = excluded.session_id,
             account_id = excluded.account_id, wait_reason = excluded.wait_reason,
             wait_due_at = excluded.wait_due_at, wait_started_at = excluded.wait_started_at,
             probe = excluded.probe, due_at = excluded.due_at, op_id = excluded.op_id,
             deadline_at = excluded.deadline_at,
             target_generation = excluded.target_generation,
             confirmed_at = excluded.confirmed_at, reason = excluded.reason,
             mail_id = excluded.mail_id, notice_id = excluded.notice_id,
             notified_at = excluded.notified_at, closed_at = excluded.closed_at,
             checked_at = excluded.checked_at",
        params![
            episode.id,
            episode.project_id,
            episode.role_id,
            episode.terminal_id,
            sqlite_integer(episode.generation)?,
            sqlite_integer(episode.current_generation)?,
            enum_text(episode.cause)?,
            enum_text(episode.state)?,
            sqlite_integer(episode.revision)?,
            episode.attempts,
            client,
            session,
            episode.account_id,
            episode.wait_reason,
            episode.wait_due_at,
            episode.wait_started_at,
            episode.probe,
            episode.due_at,
            episode.deadline_at,
            episode.op_id,
            optional(episode.target_generation)?,
            episode.confirmed_at,
            episode.reason,
            episode.mail_id,
            episode.notice_id,
            episode.notified_at,
            episode.opened_at,
            episode.closed_at,
            episode.checked_at,
        ],
    )?;
    Ok(())
}

fn append_history(connection: &Connection, row: &HistoryRow) -> Result<(), StoreError> {
    let optional = |value: Option<u64>| value.map(sqlite_integer).transpose();
    connection.execute(
        "INSERT INTO recovery_history (role_id, seq, project_id, episode_id, at, kind, source,
             cause, from_generation, to_generation, account_id, reason, due_at, op_id)
         VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM recovery_history WHERE role_id = ?1),
             ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            row.role_id,
            row.project_id,
            row.episode_id,
            row.at,
            enum_text(row.kind)?,
            enum_text(row.source)?,
            optional_enum_text(row.cause)?,
            optional(row.from_generation)?,
            optional(row.to_generation)?,
            row.account_id,
            row.reason,
            row.due_at,
            row.op_id,
        ],
    )?;
    Ok(())
}

/// A notice outside the task journal: no task, journal number, assignment or receipt.
pub(super) fn put_mail(connection: &Connection, mail: &RecoveryMail) -> Result<(), StoreError> {
    let notice = TaskNotice {
        queued_dispatch_id: None,
        error: None,
        subject: None,
        message_id: None,
        event: mail.event,
        n: None,
        assignment_id: None,
        receipt_id: None,
        result: None,
        run: None,
    };
    let (role, session) = match &mail.to {
        TaskHolder::Role { role_id } => (Some(role_id), None),
        TaskHolder::Cli { session } => (None, Some(session)),
    };
    connection.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             to_role_id, to_session, kind, notice, text, sent_at, state)
         VALUES (?1, ?2, NULL, (SELECT id FROM installation WHERE singleton = 1), ?3, ?4, ?8,
             'notice', ?5, ?6, ?7, 'queued')",
        params![
            mail.id,
            mail.project_id,
            to_json(&TaskActor::Core)?,
            role,
            to_json(&notice)?,
            mail.text,
            mail.at,
            session,
        ],
    )?;
    Ok(())
}

fn policy(row: &Row<'_>) -> Result<RecoveryPolicy, StoreError> {
    let client: Option<AccountClient> = optional_text(row, "outside_client")?;
    let session: Option<String> = row.get("outside_session")?;
    Ok(RecoveryPolicy {
        role_id: row.get("role_id")?,
        on_reboot: row.get("on_reboot")?,
        on_reset: row.get("on_reset")?,
        on_crash: row.get("on_crash")?,
        armed_at: row.get("armed_at")?,
        pm_role_id: row.get("pm_role_id")?,
        authority: from_text(row, "authority")?,
        revision: unsigned(row.get("revision")?)?,
        duty_role_id: row.get("duty_role_id")?,
        outside: client.zip(session),
        updated_at: row.get("updated_at")?,
    })
}

fn episode(row: &Row<'_>) -> Result<Episode, StoreError> {
    let optional = |column: &str| -> Result<Option<u64>, StoreError> {
        row.get::<_, Option<i64>>(column)?.map(unsigned).transpose()
    };
    let client: Option<AccountClient> = optional_text(row, "session_client")?;
    let session: Option<String> = row.get("session_id")?;
    Ok(Episode {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        role_id: row.get("role_id")?,
        terminal_id: row.get("terminal_id")?,
        generation: unsigned(row.get("generation")?)?,
        current_generation: unsigned(row.get("current_generation")?)?,
        cause: from_text(row, "cause")?,
        state: from_text(row, "state")?,
        revision: unsigned(row.get("revision")?)?,
        attempts: row.get("attempts")?,
        session: client.zip(session),
        account_id: row.get("account_id")?,
        wait_reason: row.get("wait_reason")?,
        wait_due_at: row.get("wait_due_at")?,
        wait_started_at: row.get("wait_started_at")?,
        probe: row.get("probe")?,
        checked_at: row.get("checked_at")?,
        due_at: row.get("due_at")?,
        deadline_at: row.get("deadline_at")?,
        op_id: row.get("op_id")?,
        target_generation: optional("target_generation")?,
        confirmed_at: row.get("confirmed_at")?,
        reason: row.get("reason")?,
        mail_id: row.get("mail_id")?,
        notice_id: row.get("notice_id")?,
        notified_at: row.get("notified_at")?,
        opened_at: row.get("opened_at")?,
        closed_at: row.get("closed_at")?,
    })
}

fn history_entry(row: &Row<'_>) -> Result<RecoveryHistoryEntry, StoreError> {
    let launch_reason: Option<String> = row.get("launch_reason")?;
    let fresh_session = RecoveryLaunch::from_stored_reason(launch_reason.as_deref())
        .and_then(RecoveryLaunch::fresh_session);
    let optional = |column: &str| -> Result<Option<u64>, StoreError> {
        row.get::<_, Option<i64>>(column)?.map(unsigned).transpose()
    };
    let kind = from_text(row, "kind")?;
    let mut reason: Option<String> = row.get("reason")?;
    if kind == RecoveryHistoryKind::Attempt
        && RecoveryLaunch::from_stored_reason(reason.as_deref()).is_some()
    {
        reason = None;
    }
    Ok(RecoveryHistoryEntry {
        seq: unsigned(row.get("seq")?)?,
        episode_id: row.get("episode_id")?,
        at: timestamp(row.get("at")?),
        kind,
        source: from_text(row, "source")?,
        cause: optional_text(row, "cause")?,
        from_generation: optional("from_generation")?,
        to_generation: optional("to_generation")?,
        account_id: row.get("account_id")?,
        reason,
        fresh_session,
        due_at: row.get::<_, Option<i64>>("due_at")?.map(timestamp),
        op_id: row.get("op_id")?,
    })
}
