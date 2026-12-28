//! Handovers of a role to another client, model, account or session (handover.md 4.6, core-ipc 16.4).
//!
//! A row keeps the request's target and modes, never the owner's text: the request record has a
//! flag that there was a note and no field for its words.

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    Millis, Store, StoreError,
    entities::{
        enum_text, from_json, from_text, optional_json, read_many, read_one, sqlite_integer,
        to_json, to_optional_json, unsigned,
    },
};
use crate::{
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterHandover, AdapterHandoverFailure, AdapterHandoverFrom,
        AdapterHandoverKind, AdapterHandoverNote, AdapterHandoverNoteMode, AdapterHandoverPart,
        AdapterHandoverPhase, AdapterHandoverRequest, AdapterHandoverRunning, AdapterHandoverTo,
    },
};

/// The default of `note_timeout_ms` (handover.md 4.1).
pub const DEFAULT_NOTE_TIMEOUT_MS: u32 = 300_000;

/// One end of a handover as the request fixed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverSide {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<crate::wire::agents::LocalDestination>,
    pub client: AccountClient,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_id: Option<String>,
    /// The outgoing side's vendor session; absent on the incoming side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// The `request` column: the target and the modes, and whether the owner wrote a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverRequestRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox: Option<crate::wire::agents::SandboxPreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox_saved: Option<crate::wire::agents::SandboxPreference>,
    /// The request's patch, put over the role's saved profile when the successor starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<crate::wire::agents::RoleProfileInput>,
    pub from: HandoverSide,
    pub to: HandoverSide,
    pub note: AdapterHandoverNoteMode,
    pub note_timeout_ms: u32,
    pub confirm: bool,
    pub owner_note_set: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit_account: bool,
    /// Where the target's account comes from in a project with a plan. Absent: the request names
    /// it, or the project has no plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_from: Option<HandoverAccount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cut_limit: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) undated_cut: Option<crate::accounts::extra_usage::UndatedStop>,
    /// The handover took over an already-ended process at an undated stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) undated_cut_from_ended: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cut_rollback_settled: bool,
    /// The exact generation brought back without a prompt after the failed handover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cut_restored_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cut_reset_attempted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cut_reset_notified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HandoverAccount {
    /// The person chose it for the role earlier.
    Choice,
    Plan,
    /// The plan's, and the person's earlier choice goes.
    BackToPlan,
}

impl HandoverRequestRecord {
    pub(crate) fn cut_generation(&self, from: u64) -> u64 {
        self.undated_cut.map_or(from, |stop| stop.generation)
    }

    pub(crate) fn cut_turn(&self) -> bool {
        self.cut_limit.is_some() || self.undated_cut.is_some()
    }

    /// Keep what the request fixed. `confirm` is the request's own value or, when it gave none,
    /// the one the `handover_confirm` setting gives for this target. The owner's words are not
    /// copied: they go to the pack and the handover's state folder only (handover.md 2.2).
    pub fn new(
        from: HandoverSide,
        to: HandoverSide,
        request: &AdapterHandoverRequest,
        confirm: bool,
    ) -> Self {
        Self {
            from,
            to,
            note: request.note.unwrap_or(AdapterHandoverNoteMode::Request),
            note_timeout_ms: request.note_timeout_ms.unwrap_or(DEFAULT_NOTE_TIMEOUT_MS),
            confirm: request.confirm.unwrap_or(confirm),
            owner_note_set: request.owner_note.is_some(),
            explicit_account: false,
            account_from: None,
            cut_limit: None,
            undated_cut: None,
            undated_cut_from_ended: false,
            cut_rollback_settled: false,
            cut_restored_generation: None,
            cut_reset_attempted: false,
            cut_reset_notified: false,
            sandbox: None,
            sandbox_saved: None,
            profile: None,
        }
    }
}

/// A `role_handovers` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverRecord {
    pub id: String,
    pub role_id: String,
    pub terminal_id: String,
    /// The `agent.relaunch` that runs it.
    pub op_id: String,
    /// The `agent.handover_confirm` admitted last for it.
    pub confirm_op_id: Option<String>,
    pub kind: AdapterHandoverKind,
    pub from_generation: u64,
    pub to_generation: Option<u64>,
    pub phase: AdapterHandoverPhase,
    pub phase_started_at: Millis,
    pub deadline_at: Option<Millis>,
    pub request: HandoverRequestRecord,
    pub note: AdapterHandoverNote,
    pub parts: Vec<AdapterHandoverPart>,
    pub pack_dir: String,
    pub pack_sha256: Option<String>,
    pub pack_bytes: Option<u64>,
    pub pack_kept: bool,
    pub failure: Option<AdapterHandoverFailure>,
    pub created_at: Millis,
    pub ended_at: Option<Millis>,
}

impl HandoverRecord {
    /// A handover that has not ended, the one the unique index allows per role.
    pub fn unfinished(&self) -> bool {
        !matches!(
            self.phase,
            AdapterHandoverPhase::Done
                | AdapterHandoverPhase::Failed
                | AdapterHandoverPhase::Cancelled
        )
    }

    /// What runs, as far as the stored row says. The live value comes from the tab (handover.md
    /// 4.4); a view built from the store alone answers for a core that has not looked: the
    /// outgoing agent until the stop, the outgoing agent after a `not_idle` failure, the incoming
    /// agent after `done`, and nothing otherwise.
    pub fn stored_running(&self) -> AdapterHandoverRunning {
        match self.phase {
            AdapterHandoverPhase::WaitingIdle
            | AdapterHandoverPhase::RequestingNote
            | AdapterHandoverPhase::Stopping => AdapterHandoverRunning::Outgoing,
            AdapterHandoverPhase::Done => AdapterHandoverRunning::Incoming,
            AdapterHandoverPhase::Failed
                if self
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "not_idle") =>
            {
                AdapterHandoverRunning::Outgoing
            }
            _ => AdapterHandoverRunning::None,
        }
    }

    /// The wire form. `input_held` and `running` come from the generation's writer and the tab.
    pub fn view(&self, input_held: bool, running: AdapterHandoverRunning) -> AdapterHandover {
        AdapterHandover {
            id: self.id.clone(),
            kind: self.kind,
            phase: self.phase,
            phase_started_at: timestamp(self.phase_started_at),
            deadline_at: self.deadline_at.map(timestamp),
            input_held,
            confirm: self.request.confirm,
            from: AdapterHandoverFrom {
                local: self.request.from.local.clone(),
                generation: self.from_generation,
                client: self.request.from.client,
                model: self.request.from.model.clone(),
                effort: self.request.from.effort.clone(),
                account_id: self.request.from.account_id.clone(),
                session_id: self.request.from.session_id.clone(),
            },
            to: AdapterHandoverTo {
                local: self.request.to.local.clone(),
                generation: self.to_generation,
                client: self.request.to.client,
                model: self.request.to.model.clone(),
                effort: self.request.to.effort.clone(),
                account_id: self.request.to.account_id.clone(),
                profile: self.request.profile,
            },
            note: self.note.clone(),
            parts: self.parts.clone(),
            pack_sha256: self.pack_sha256.clone(),
            pack_bytes: self.pack_bytes,
            pack_kept: self.pack_kept,
            failure: self.failure.clone(),
            running,
            created_at: timestamp(self.created_at),
            ended_at: self.ended_at.map(timestamp),
        }
    }

    /// The view a reader of the store gets: no hold, and what the row says runs.
    pub fn stored_view(&self) -> AdapterHandover {
        self.view(false, self.stored_running())
    }
}

const HANDOVERS: &str = "SELECT * FROM role_handovers";

impl Store {
    pub fn handover(&self, id: &str) -> Result<Option<HandoverRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!("{HANDOVERS} WHERE id = ?1"),
            [id],
            record,
        )
    }

    /// The role's newest handover, finished or not.
    pub fn latest_handover(&self, role_id: &str) -> Result<Option<HandoverRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!("{HANDOVERS} WHERE role_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 1"),
            [role_id],
            record,
        )
    }

    /// The handover of a role that has not ended, if any: the unique index allows one.
    pub fn unfinished_handover(&self, role_id: &str) -> Result<Option<HandoverRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!(
                "{HANDOVERS} WHERE role_id = ?1
                 AND phase NOT IN ('done','failed','cancelled')"
            ),
            [role_id],
            record,
        )
    }

    /// Every handover that has not ended, oldest first: what start-up settles (core-ipc 16.4).
    pub fn unfinished_handovers(&self) -> Result<Vec<HandoverRecord>, StoreError> {
        read_many(
            &self.connection,
            &format!(
                "{HANDOVERS} WHERE phase NOT IN ('done','failed','cancelled')
                 ORDER BY created_at, id"
            ),
            [],
            record,
        )
    }

    pub(crate) fn all_handovers(&self) -> Result<Vec<HandoverRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM role_handovers ORDER BY created_at, id",
            [],
            record,
        )
    }

    pub(crate) fn handover_terminals(
        &self,
    ) -> Result<std::collections::HashSet<String>, StoreError> {
        let rows = read_many(
            &self.connection,
            "SELECT terminal_id FROM role_handovers WHERE phase NOT IN ('done', 'failed', 'cancelled')",
            [],
            |row| Ok(row.get(0)?),
        )?;
        Ok(rows.into_iter().collect())
    }

    /// A role's handovers, oldest first.
    pub fn handovers_of(&self, role_id: &str) -> Result<Vec<HandoverRecord>, StoreError> {
        read_many(
            &self.connection,
            &format!("{HANDOVERS} WHERE role_id = ?1 ORDER BY created_at, id"),
            [role_id],
            record,
        )
    }
}

fn record(row: &Row<'_>) -> Result<HandoverRecord, StoreError> {
    Ok(HandoverRecord {
        id: row.get("id")?,
        role_id: row.get("role_id")?,
        terminal_id: row.get("terminal_id")?,
        op_id: row.get("op_id")?,
        confirm_op_id: row.get("confirm_op_id")?,
        kind: from_text(row, "kind")?,
        from_generation: unsigned(row.get("from_generation")?)?,
        to_generation: row
            .get::<_, Option<i64>>("to_generation")?
            .map(unsigned)
            .transpose()?,
        phase: from_text(row, "phase")?,
        phase_started_at: row.get("phase_started_at")?,
        deadline_at: row.get("deadline_at")?,
        request: from_json(row, "request")?,
        note: from_json(row, "note")?,
        parts: from_json(row, "parts")?,
        pack_dir: row.get("pack_dir")?,
        pack_sha256: row.get("pack_sha256")?,
        pack_bytes: row
            .get::<_, Option<i64>>("pack_bytes")?
            .map(unsigned)
            .transpose()?,
        pack_kept: row.get("pack_kept")?,
        failure: optional_json(row, "failure")?,
        created_at: row.get("created_at")?,
        ended_at: row.get("ended_at")?,
    })
}

/// Insert a handover or update what changes during one: the confirmation's `op_id`, the incoming
/// generation, the phase and its bounds, the note, the parts, the digest, the kept flag, the
/// failure and the end. The request also carries the cut turn's recovery state. The role, the tab,
/// the relaunch's `op_id`, the kind, the outgoing generation, the pack's folder and the creation
/// time never change.
pub(super) fn put_handover(
    connection: &Connection,
    record: &HandoverRecord,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO role_handovers
         (id, role_id, terminal_id, op_id, confirm_op_id, kind, from_generation, to_generation,
          phase, phase_started_at, deadline_at, request, note, parts, pack_dir, pack_sha256,
          pack_bytes, pack_kept, failure, created_at, ended_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21)
         ON CONFLICT(id) DO UPDATE SET request = excluded.request,
          confirm_op_id = excluded.confirm_op_id, to_generation = excluded.to_generation,
          phase = excluded.phase, phase_started_at = excluded.phase_started_at,
          deadline_at = excluded.deadline_at, note = excluded.note, parts = excluded.parts,
          pack_sha256 = excluded.pack_sha256, pack_bytes = excluded.pack_bytes,
          pack_kept = excluded.pack_kept, failure = excluded.failure, ended_at = excluded.ended_at",
        params![
            record.id,
            record.role_id,
            record.terminal_id,
            record.op_id,
            record.confirm_op_id,
            enum_text(record.kind)?,
            sqlite_integer(record.from_generation)?,
            record.to_generation.map(sqlite_integer).transpose()?,
            enum_text(record.phase)?,
            record.phase_started_at,
            record.deadline_at,
            to_json(&record.request)?,
            to_json(&record.note)?,
            to_json(&record.parts)?,
            record.pack_dir,
            record.pack_sha256,
            record.pack_bytes.map(sqlite_integer).transpose()?,
            record.pack_kept,
            to_optional_json(record.failure.as_ref())?,
            record.created_at,
            record.ended_at,
        ],
    )?;
    Ok(())
}

/// Delete the handovers of roles that were removed `lifetime` ago and whose handover has ended
/// (core-ipc 16.4, retention).
pub(super) fn retain(connection: &Connection, removed_before: Millis) -> Result<usize, StoreError> {
    Ok(connection.execute(
        "DELETE FROM role_handovers
         WHERE phase IN ('done','failed','cancelled')
           AND role_id IN (SELECT id FROM roles WHERE removed_at IS NOT NULL AND removed_at <= ?1)",
        [removed_before],
    )?)
}
