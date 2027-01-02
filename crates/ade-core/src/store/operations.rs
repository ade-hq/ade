//! Durable admission, replay, and retention (core IPC §2.8, §6.6).

use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use uuid::Variant;

use super::entities::{
    apply_changes, enum_text, from_json, from_text, optional_enum_text, optional_json,
    optional_text, read_many, read_one, to_json, to_optional_json,
};
use crate::lan::{Fence, Revoked};

use super::{
    Admission, Change, Completion, Millis, OperationLookup, OperationProgress, OperationRecord,
    OperationRequest, OperationTarget, Retention, Store, StoreError, Uuid,
};

pub(crate) const DAY: Millis = 86_400_000;
pub(super) const RECEIPT_LIFETIME: Millis = 30 * DAY;
pub(crate) const TERMINAL_LIFETIME: Millis = 90 * DAY;
/// A finished account move is kept this long (accounts.md 7).
const MOVE_LIFETIME: Millis = 90 * DAY;
pub(crate) const USAGE_LIFETIME: Millis = 400 * DAY;

impl Store {
    /// Admissions of a paired device's operations pass `fence` (core IPC §4.7).
    pub(crate) fn fence_admissions(&mut self, fence: Arc<Fence>) {
        self.fence = Some(fence);
    }

    /// Find an operation receipt without resolving the live target (§2.6,
    /// §2.8). The dispatcher authorizes against the stored scope.
    pub fn operation(&self, op_id: Uuid, now: Millis) -> Result<OperationLookup, StoreError> {
        lookup(&self.connection, op_id, now)
    }

    /// A receipt row whatever its age: its survivor evidence outlives its expiry (§4.4.8).
    pub fn operation_row(&self, op_id: Uuid) -> Result<Option<OperationRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM operations WHERE op_id = ?1",
            [op_id.to_string()],
            operation,
        )
    }

    /// List running operations and finished operations with possible
    /// survivors, even when a receipt has expired (§4.4.8, §4.6, §6.6).
    pub fn operations_for_recovery(&self) -> Result<Vec<OperationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM operations WHERE state = 'running' OR survivors <> 'none'
             ORDER BY created_at, op_id",
            [],
            operation,
        )
    }

    /// Admit a running operation and its initial entity changes, or return
    /// the existing receipt decision. Call after preconditions and before
    /// performing side effects (§2.8, §4.4.7, §4.5.3).
    pub fn admit(
        &mut self,
        request: &OperationRequest,
        progress: &OperationProgress,
        now: Millis,
        changes: &[Change<'_>],
    ) -> Result<Admission, StoreError> {
        self.admit_operation(request, progress, now, changes, None)
    }

    pub(crate) fn admit_operation(
        &mut self,
        request: &OperationRequest,
        progress: &OperationProgress,
        now: Millis,
        changes: &[Change<'_>],
        completion: Option<&Completion>,
    ) -> Result<Admission, StoreError> {
        // Held through the commit, so a revoke either waits for this admission or refuses it.
        let fence = self.fence.clone();
        let _pass = match fence.as_deref().map(|fence| fence.pass(&request.principal)) {
            Some(Err(Revoked)) => return Ok(Admission::Revoked),
            pass => pass,
        };
        // Unchecked, as `complete_operation`: the steps are read through this store meanwhile.
        let transaction =
            Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        match lookup(&transaction, request.op_id, now)? {
            OperationLookup::Found(receipt) => {
                return Ok(
                    if receipt.request.scope.requester != request.scope.requester
                        || (receipt.request.op == request.op
                            && receipt.request.args_hash == request.args_hash)
                    {
                        Admission::Replay(receipt)
                    } else {
                        Admission::Conflict
                    },
                );
            }
            OperationLookup::Expired => return Ok(Admission::Expired),
            OperationLookup::Future => return Ok(Admission::Future),
            OperationLookup::Missing => {}
        }
        let id = request.op_id.to_string();
        let held = self.codex_task_start(&id)?;
        if let Some(held) = held
            && (request.op != "agent.start"
                || request.args_hash != held.args_hash
                || request.principal != held.principal
                || !changes.iter().any(|change| {
                    matches!(
                        change, Change::RemoveCodexTaskStart(held_id) if *held_id == id.as_str()
                    )
                }))
        {
            return Ok(Admission::Conflict);
        }

        let target_kind = request.target.as_ref().map(|target| target.kind.as_str());
        let target_id = request.target.as_ref().map(|target| target.id.as_str());
        transaction.execute(
            "INSERT INTO operations (
                op_id, op, args_hash, target_kind, target_id, scope, principal, state,
                phase, plan, trees, unit_kind, survivors, core_instance, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
            params![
                request.op_id.to_string(),
                request.op,
                encode_hash(&request.args_hash),
                target_kind,
                target_id,
                to_json(&request.scope)?,
                to_json(&request.principal)?,
                progress.phase,
                to_optional_json(progress.plan.as_ref())?,
                to_json(&progress.trees)?,
                optional_enum_text(progress.unit_kind)?,
                enum_text(progress.survivors)?,
                request.core_instance,
                now,
            ],
        )?;
        self.apply_and_tell(changes)?;
        if let Some(completion) = completion {
            write_progress(&transaction, request.op_id, progress, Some(completion), now)?;
        }
        transaction.commit()?;
        Ok(Admission::Admitted)
    }

    /// Write phase or survivor evidence for a running operation. A completion
    /// commits the replayable outcome with its last durable entity effects
    /// (§2.8, §4.4.4, §4.4.5, §4.5, §4.6).
    pub fn update_operation(
        &mut self,
        op_id: Uuid,
        progress: &OperationProgress,
        completion: Option<&Completion>,
        now: Millis,
        changes: &[Change<'_>],
    ) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        write_progress(&transaction, op_id, progress, completion, now)?;
        apply_changes(&transaction, changes)?;
        transaction.commit()?;
        Ok(())
    }

    /// Build the replayable response from the entity changes before committing them.
    pub(crate) fn complete_operation<E>(
        &self,
        op_id: Uuid,
        progress: &OperationProgress,
        now: Millis,
        changes: &[Change<'_>],
        result: impl FnOnce(&Self) -> Result<crate::wire::JsonObject, E>,
    ) -> Result<crate::wire::JsonObject, E>
    where
        E: From<StoreError>,
    {
        // A Store is single-connection and its caller holds the mutex. Read methods on
        // this same connection see the transaction's writes before commit.
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(StoreError::from)?;
        apply_changes(&transaction, changes)?;
        let result = result(self)?;
        write_progress(
            &transaction,
            op_id,
            progress,
            Some(&Completion::Succeeded(result.clone())),
            now,
        )?;
        transaction.commit().map_err(StoreError::from)?;
        Ok(result)
    }

    /// Clear a proven-ended Git survivor flag and atomically reconcile its
    /// entity changes while preserving its receipt (§4.4.8, §4.5.10).
    /// Returns `OperationNotRunning` for a running receipt and `InvalidData`
    /// for an unknown ID. A finished receipt with a cleared flag is a no-op.
    pub fn clear_operation_survivors(
        &mut self,
        op_id: Uuid,
        changes: &[Change<'_>],
    ) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        let key = op_id.to_string();
        if transaction.execute(
            "UPDATE operations SET survivors = 'none'
             WHERE op_id = ?1 AND state <> 'running' AND survivors = 'possible'",
            [&key],
        )? != 0
        {
            apply_changes(&transaction, changes)?;
        } else {
            let running = transaction
                .query_row(
                    "SELECT state = 'running' FROM operations WHERE op_id = ?1",
                    [&key],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?;
            match running {
                Some(true) => return Err(StoreError::OperationNotRunning(op_id)),
                None => return Err(StoreError::InvalidData("operation receipt not found")),
                Some(false) => {}
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Delete expired receipts, closed terminal history and usage (§2.8, §6.6, §13.4).
    pub fn retain(&mut self, now: Millis) -> Result<Retention, StoreError> {
        let transaction = self.connection.transaction()?;
        let operations = transaction.execute(
            "DELETE FROM operations WHERE finished_at <= ?1 AND state <> 'running' AND survivors = 'none'",
            [now.saturating_sub(RECEIPT_LIFETIME)],
        )?;
        let terminals = transaction.execute(
            "DELETE FROM terminals WHERE state = 'closed' AND closed_at <= ?1 AND NOT EXISTS (
                SELECT 1 FROM generations WHERE terminal_id = terminals.id AND survivors <> 'none'
             )",
            [now.saturating_sub(TERMINAL_LIFETIME)],
        )?;
        transaction.execute(
            "DELETE FROM account_moves WHERE finished_at IS NOT NULL AND finished_at <= ?1",
            [now.saturating_sub(MOVE_LIFETIME)],
        )?;
        transaction.execute(
            "DELETE FROM account_move_blocks WHERE cleared_at <= ?1",
            [now.saturating_sub(MOVE_LIFETIME)],
        )?;
        super::pick::retain(&transaction, now.saturating_sub(TERMINAL_LIFETIME))?;
        super::handovers::retain(&transaction, now.saturating_sub(TERMINAL_LIFETIME))?;
        let usage_cutoff = now.saturating_sub(USAGE_LIFETIME);
        transaction.execute("DELETE FROM usage_buckets WHERE hour < ?1", [usage_cutoff])?;
        transaction.execute(
            "DELETE FROM usage_records WHERE counted_at < ?1",
            [usage_cutoff],
        )?;
        transaction.commit()?;
        Ok(Retention {
            operations,
            terminals,
        })
    }
}

pub(super) fn write_progress(
    connection: &Connection,
    op_id: Uuid,
    progress: &OperationProgress,
    completion: Option<&Completion>,
    now: Millis,
) -> Result<(), StoreError> {
    let (state, result, error) = match completion {
        None => ("running", None, None),
        Some(Completion::Succeeded(result)) => ("succeeded", Some(to_json(result)?), None),
        Some(Completion::Failed(error)) if error.admitted => {
            ("failed", None, Some(to_json(error)?))
        }
        Some(Completion::Failed(_)) => {
            return Err(StoreError::InvalidData(
                "an operation receipt must carry an admitted error",
            ));
        }
    };
    let updated = connection.execute(
        "UPDATE operations SET phase = ?2, plan = ?3, trees = ?4, unit_kind = ?5, survivors = ?6,
                state = ?7, result = ?8, error = ?9, updated_at = max(updated_at, ?10),
                finished_at = CASE WHEN ?7 <> 'running' THEN max(updated_at, ?10) END
             WHERE op_id = ?1 AND state = 'running'",
        params![
            op_id.to_string(),
            progress.phase,
            to_optional_json(progress.plan.as_ref())?,
            to_json(&progress.trees)?,
            optional_enum_text(progress.unit_kind)?,
            enum_text(progress.survivors)?,
            state,
            result,
            error,
            now,
        ],
    )?;
    if updated == 0 {
        return Err(StoreError::OperationNotRunning(op_id));
    }
    if let Some(Completion::Failed(error)) = completion {
        super::pick::follow_operation(connection, op_id, error, now)?;
    }
    Ok(())
}

fn lookup(
    connection: &Connection,
    op_id: Uuid,
    now: Millis,
) -> Result<OperationLookup, StoreError> {
    let timestamp = uuid7_time(op_id)?;
    if let Some(receipt) = read_one(
        connection,
        "SELECT * FROM operations WHERE op_id = ?1",
        [op_id.to_string()],
        operation,
    )? {
        return Ok(
            if receipt
                .finished
                .as_ref()
                .is_some_and(|(at, _)| *at <= now.saturating_sub(RECEIPT_LIFETIME))
            {
                OperationLookup::Expired
            } else {
                OperationLookup::Found(Box::new(receipt))
            },
        );
    }
    Ok(if timestamp < now.saturating_sub(28 * DAY) {
        OperationLookup::Expired
    } else if timestamp > now.saturating_add(DAY) {
        OperationLookup::Future
    } else {
        OperationLookup::Missing
    })
}

pub(super) fn operation(row: &Row<'_>) -> Result<OperationRecord, StoreError> {
    let target = match (row.get("target_kind")?, row.get("target_id")?) {
        (None, None) => None,
        (Some(kind), Some(id)) => Some(OperationTarget { kind, id }),
        _ => return Err(StoreError::InvalidData("incomplete operation target")),
    };
    let finished = match row.get_ref("state")?.as_str().unwrap_or_default() {
        "running" => None,
        "succeeded" => Some((
            row.get("finished_at")?,
            Completion::Succeeded(from_json(row, "result")?),
        )),
        "failed" => Some((
            row.get("finished_at")?,
            Completion::Failed(from_json(row, "error")?),
        )),
        _ => return Err(StoreError::InvalidData("unknown operation state")),
    };
    Ok(OperationRecord {
        request: OperationRequest {
            op_id: parse_uuid(&row.get::<_, String>("op_id")?)?,
            op: row.get("op")?,
            args_hash: decode_hash(&row.get::<_, String>("args_hash")?)?,
            target,
            scope: from_json(row, "scope")?,
            principal: from_json(row, "principal")?,
            core_instance: row.get("core_instance")?,
        },
        progress: OperationProgress {
            phase: row.get("phase")?,
            plan: optional_json(row, "plan")?,
            trees: optional_json(row, "trees")?.unwrap_or_default(),
            unit_kind: optional_text(row, "unit_kind")?,
            survivors: from_text(row, "survivors")?,
        },
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        finished,
    })
}

pub(super) fn parse_uuid(value: &str) -> Result<Uuid, StoreError> {
    Uuid::parse_str(value).map_err(|_| StoreError::InvalidOperationId)
}

fn uuid7_time(id: Uuid) -> Result<Millis, StoreError> {
    if id.get_variant() != Variant::RFC4122 || id.get_version_num() != 7 {
        return Err(StoreError::InvalidOperationId);
    }
    Ok((id.as_u128() >> 80) as Millis)
}

fn encode_hash(hash: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(64);
    for byte in hash {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn decode_hash(text: &str) -> Result<[u8; 32], StoreError> {
    const ERROR: StoreError = StoreError::InvalidData("invalid stored argument hash");
    if text.len() != 64 || !text.is_ascii() {
        return Err(ERROR);
    }
    let mut hash = [0; 32];
    for (index, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).map_err(|_| ERROR)?;
    }
    Ok(hash)
}
