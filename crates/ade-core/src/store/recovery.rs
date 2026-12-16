//! Unattended role recovery: the owner's policy, the drain intents of an
//! orderly stop, episodes and their append-only history (recovery.md).

use std::collections::HashMap;

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    Millis, Store, StoreError,
    entities::{
        enum_text, from_text, optional_enum_text, optional_text, read_many, read_one,
        sqlite_integer, to_json, unsigned,
    },
};
use crate::{
    supervisor::timestamp,
    wire::{
        agents::{
            AccountClient, RecoveryAuthority, RecoveryCause, RecoveryHistoryEntry,
            RecoveryHistoryKind, RecoveryLast, RecoveryOutcome, RecoverySource, RecoveryState,
            RoleRecovery,
        },
        tasks::{TaskActor, TaskNotice, TaskNoticeEvent},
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

    /// ADE itself runs this role's recovery.
    pub fn native(&self) -> bool {
        self.authority == RecoveryAuthority::Ade
    }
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

/// A core-authored PM notice about an episode's outcome (tasks.md, recovery notices).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryMail {
    pub id: String,
    pub project_id: String,
    pub to_role_id: String,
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

    /// Crash episodes with an admitted launch opened since `since`.
    pub(crate) fn crash_episodes_since(
        &self,
        role: &str,
        since: Millis,
    ) -> Result<u32, StoreError> {
        let count: i64 = self.connection.query_row(
            "SELECT count(*) FROM recovery_episodes
             WHERE role_id = ?1 AND cause = 'crash' AND attempts > 0 AND opened_at >= ?2",
            params![role, since],
            |row| row.get(0),
        )?;
        u32::try_from(count).map_err(|_| StoreError::InvalidData("crash episode count"))
    }

    /// Failed episodes whose owner notification was allocated and not yet delivered.
    pub(crate) fn undelivered_owner_notices(&self) -> Result<Vec<Episode>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM recovery_episodes
             WHERE state = 'failed' AND notice_id IS NOT NULL AND notified_at IS NULL",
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

    /// Before an orderly stop ends a running role generation.
    pub(crate) fn record_drain(
        &self,
        terminal: &str,
        generation: u64,
        at: Millis,
        at_limit: bool,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO recovery_drains (terminal_id, generation, recorded_at, at_limit)
             VALUES (?1, ?2, ?3, ?4)",
            params![terminal, sqlite_integer(generation)?, at, at_limit],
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

    pub(crate) fn recovery_history(
        &self,
        role: &str,
        after: u64,
        limit: u32,
    ) -> Result<(Vec<RecoveryHistoryEntry>, bool), StoreError> {
        let mut entries = read_many(
            &self.connection,
            "SELECT * FROM recovery_history WHERE role_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
            params![role, sqlite_integer(after)?, i64::from(limit) + 1],
            history_entry,
        )?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        Ok((entries, more))
    }

    /// The owner-visible state of a role's recovery; `None` without a saved policy.
    pub(crate) fn role_recovery_view(
        &self,
        role: &str,
    ) -> Result<Option<RoleRecovery>, StoreError> {
        let Some(policy) = self.recovery_policy(role)? else {
            return Ok(None);
        };
        let open = self.open_episode(role)?;
        let last = self.last_episode(role)?.and_then(|episode| {
            Some(RecoveryLast {
                outcome: episode.outcome()?,
                cause: episode.cause,
                reason: episode.reason.clone(),
                at: timestamp(episode.closed_at?),
            })
        });
        Ok(Some(RoleRecovery {
            on_reboot: policy.on_reboot,
            on_reset: policy.on_reset,
            on_crash: policy.on_crash,
            pm_role_id: policy.pm_role_id,
            authority: policy.authority,
            revision: policy.revision,
            state: match open.as_ref().map(|episode| episode.state) {
                Some(EpisodeState::Waiting) => RecoveryState::Waiting,
                Some(EpisodeState::Starting) => RecoveryState::Starting,
                Some(EpisodeState::Verifying) => RecoveryState::Verifying,
                Some(EpisodeState::Watching) => RecoveryState::Watching,
                _ => RecoveryState::Idle,
            },
            cause: open.as_ref().map(|episode| episode.cause),
            attempts: open.as_ref().map_or(0, |episode| episode.attempts),
            waiting: open
                .as_ref()
                .filter(|episode| episode.state == EpisodeState::Waiting)
                .and_then(|episode| episode.wait_reason.clone()),
            next_check_at: open
                .as_ref()
                .and_then(|episode| episode.due_at)
                .map(timestamp),
            deadline_at: open.as_ref().map(|episode| timestamp(episode.deadline_at)),
            last,
        }))
    }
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
             authority, revision, outside_client, outside_session, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (role_id) DO UPDATE SET on_reboot = excluded.on_reboot,
             on_reset = excluded.on_reset, on_crash = excluded.on_crash,
             armed_at = excluded.armed_at, pm_role_id = excluded.pm_role_id,
             authority = excluded.authority, revision = excluded.revision,
             outside_client = excluded.outside_client, outside_session = excluded.outside_session,
             updated_at = excluded.updated_at",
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
             opened_at, closed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
             ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
         ON CONFLICT (id) DO UPDATE SET current_generation = excluded.current_generation,
             state = excluded.state, attempts = excluded.attempts,
             session_client = excluded.session_client, session_id = excluded.session_id,
             account_id = excluded.account_id, wait_reason = excluded.wait_reason,
             wait_due_at = excluded.wait_due_at, wait_started_at = excluded.wait_started_at,
             probe = excluded.probe, due_at = excluded.due_at, op_id = excluded.op_id,
             target_generation = excluded.target_generation,
             confirmed_at = excluded.confirmed_at, reason = excluded.reason,
             mail_id = excluded.mail_id, notice_id = excluded.notice_id,
             notified_at = excluded.notified_at, closed_at = excluded.closed_at",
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
fn put_mail(connection: &Connection, mail: &RecoveryMail) -> Result<(), StoreError> {
    let notice = TaskNotice {
        queued_dispatch_id: None,
        error: None,
        subject: None,
        event: mail.event,
        n: None,
        assignment_id: None,
        receipt_id: None,
        result: None,
    };
    connection.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             to_role_id, to_session, kind, notice, text, sent_at, state)
         VALUES (?1, ?2, NULL, (SELECT id FROM installation WHERE singleton = 1), ?3, ?4, NULL,
             'notice', ?5, ?6, ?7, 'queued')",
        params![
            mail.id,
            mail.project_id,
            to_json(&TaskActor::Core)?,
            mail.to_role_id,
            to_json(&notice)?,
            mail.text,
            mail.at,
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
    let optional = |column: &str| -> Result<Option<u64>, StoreError> {
        row.get::<_, Option<i64>>(column)?.map(unsigned).transpose()
    };
    Ok(RecoveryHistoryEntry {
        seq: unsigned(row.get("seq")?)?,
        episode_id: row.get("episode_id")?,
        at: timestamp(row.get("at")?),
        kind: from_text(row, "kind")?,
        source: from_text(row, "source")?,
        cause: optional_text(row, "cause")?,
        from_generation: optional("from_generation")?,
        to_generation: optional("to_generation")?,
        account_id: row.get("account_id")?,
        reason: row.get("reason")?,
        due_at: row.get::<_, Option<i64>>("due_at")?.map(timestamp),
        op_id: row.get("op_id")?,
    })
}
