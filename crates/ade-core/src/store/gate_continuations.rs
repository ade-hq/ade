use rusqlite::{Connection, params};

use super::{
    EndReason, Millis, Store, StoreError,
    account_plan::AccountPlanMode,
    entities::{read_many, sqlite_integer, unsigned},
};
use crate::wire::{
    accounts::{AccountGateStop, LimitGateKind, MoveTrigger},
    agents::AdapterRole,
    terminals::{State, Survivors},
};

pub(crate) type GateKey = (String, u64);

pub(crate) enum GateContinuationStop {
    Limit(AccountGateStop),
    RemovedFromPlan,
}

pub(crate) fn recoverable(kind: LimitGateKind) -> bool {
    matches!(
        kind,
        LimitGateKind::ProjectThreshold | LimitGateKind::VendorLimit | LimitGateKind::StartBound
    )
}

pub(super) fn record(
    connection: &Connection,
    terminal: &str,
    generation: u64,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO gate_continuations (terminal_id, generation, state)
         VALUES (?1, ?2, 'pending') ON CONFLICT DO NOTHING",
        params![terminal, sqlite_integer(generation)?],
    )?;
    Ok(())
}

pub(super) fn settle(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    state: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE gate_continuations SET state = 'settled'
         WHERE terminal_id = ?1 AND generation = ?2 AND state = ?3",
        params![terminal, sqlite_integer(generation)?, state],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn pending_gate_continuations(&self) -> Result<Vec<GateKey>, StoreError> {
        read_many(
            &self.connection,
            "SELECT terminal_id, generation FROM gate_continuations
             WHERE state = 'pending' ORDER BY terminal_id, generation",
            [],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?)),
        )
    }

    /// A v47 receipt is evidence only if admission followed this generation's completed gate stop.
    /// Returns the stops whose automatic move the core's end cut short and that have no
    /// continuation. Nothing is written for them here: a close before the claim leaves nothing, and
    /// the next start proves them again.
    pub(crate) fn import_interrupted_gate_moves(
        &self,
        at: Millis,
    ) -> Result<Vec<GateKey>, StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        let candidates: Vec<GateKey> = read_many(
            &self.connection,
            "SELECT DISTINCT m.terminal_id, m.generation
             FROM account_moves m
             JOIN terminals t ON t.id = m.terminal_id AND t.generation = m.generation
             LEFT JOIN gate_continuations c ON c.terminal_id = m.terminal_id
                                           AND c.generation = m.generation
             WHERE c.terminal_id IS NULL AND m.op_id IS NULL AND m.trigger = 'relaunch'
               AND m.state = 'failed' AND json_extract(m.failure, '$.code') = 'interrupted'",
            [],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?)),
        )?;
        let mut imported = Vec::new();
        for (terminal, generation) in candidates {
            let Some((role, GateContinuationStop::Limit(stop))) =
                self.gate_continuation_source(&terminal, generation)?
            else {
                continue;
            };
            let Some(ended) = self
                .generation(&terminal, generation)?
                .and_then(|row| row.ended_at)
            else {
                continue;
            };
            let Some(source) = self.claude_account(&terminal, generation)? else {
                continue;
            };
            let session = self
                .claude_generation(&terminal, generation)?
                .and_then(|adapter| adapter.binding.session.id);
            let proved = self.latest_account_move(&terminal)?.is_some_and(|moved| {
                moved.op_id.is_none()
                    && moved.trigger == MoveTrigger::Relaunch
                    && moved.generation == generation
                    && moved.role_key == role.id
                    && moved.from_account_id == source.account_id
                    && moved.client == source.client
                    && session.as_deref() == Some(moved.vendor_session_id.as_str())
                    && moved.outcome.is_none()
                    && moved.created_at >= ended
                    && moved.failure.as_ref().is_some_and(|failure| {
                        failure.code == "interrupted"
                            && failure
                                .details
                                .get("phase")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|phase| {
                                    matches!(
                                        phase,
                                        "preparing" | "starting" | "verifying" | "rolling_back"
                                    )
                                })
                    })
                    && match stop.gate {
                        LimitGateKind::ProjectThreshold => {
                            moved
                                .evidence
                                .as_ref()
                                .and_then(|evidence| evidence.gate_stop.as_ref())
                                == Some(&stop)
                        }
                        // Before the operation receipt expires, NULL proves there was no
                        // operation. An older vendor receipt could have lost that reference.
                        // A move from the start bound keeps no evidence either.
                        LimitGateKind::VendorLimit | LimitGateKind::StartBound => {
                            moved.evidence.is_none()
                                && moved.finished_at.is_some_and(|finished| {
                                    finished
                                        > at.saturating_sub(super::operations::RECEIPT_LIFETIME)
                                })
                        }
                        _ => false,
                    }
            });
            if proved {
                imported.push((terminal, generation));
            }
        }
        // The previous core already used these decisions, even if it closed during the choice.
        self.connection.execute(
            "UPDATE gate_continuations SET state = 'settled' WHERE state = 'claimed'",
            [],
        )?;
        transaction.commit()?;
        Ok(imported)
    }

    pub(crate) fn claim_gate_continuation(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "UPDATE gate_continuations SET state = 'claimed'
             WHERE terminal_id = ?1 AND generation = ?2 AND state = 'pending'",
            params![terminal, sqlite_integer(generation)?],
        )? == 1)
    }

    /// The claim of a stop that `import_interrupted_gate_moves` returned: its first row.
    pub(crate) fn claim_gate_retry(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "INSERT INTO gate_continuations (terminal_id, generation, state)
             VALUES (?1, ?2, 'claimed') ON CONFLICT DO NOTHING",
            params![terminal, sqlite_integer(generation)?],
        )? == 1)
    }

    pub(crate) fn gate_continuation_claimed(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM gate_continuations
             WHERE terminal_id = ?1 AND generation = ?2 AND state = 'claimed')",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn finish_gate_continuation(
        &self,
        terminal: &str,
        generation: u64,
        claimed: bool,
    ) -> Result<(), StoreError> {
        settle(
            &self.connection,
            terminal,
            generation,
            if claimed { "claimed" } else { "pending" },
        )
    }

    /// The block of a live gate wait is committed before it is published. The continuation of
    /// the stop stays pending: it is settled by the core that tells the person.
    pub(crate) fn finish_gate_wait(
        &self,
        write: impl FnOnce(&Self) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        write(self)?;
        transaction.commit()?;
        Ok(())
    }

    /// Whether the choice after this gate stop ended in a wait that is already written: the
    /// closing core can record it before it can tell the person.
    pub(crate) fn gate_wait_recorded(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        let Some(ended) = self
            .generation(terminal, generation)?
            .and_then(|row| row.ended_at)
        else {
            return Ok(false);
        };
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM account_move_blocks
             WHERE terminal_id = ?1 AND cleared_at IS NULL AND created_at >= ?2)",
            params![terminal, ended],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn gate_continuation_source(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<(AdapterRole, GateContinuationStop)>, StoreError> {
        let Some((role, stop)) = self.gate_notice_source(terminal, generation)? else {
            return Ok(None);
        };
        if matches!(stop, GateContinuationStop::RemovedFromPlan)
            && !self.moves_from_limit_prompt(&role.project_id)?
        {
            return Ok(None);
        }
        Ok(Some((role, stop)))
    }

    /// Identify the stopped role, guarding against later person intervention and a return to plan.
    pub(crate) fn gate_notice_source(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<(AdapterRole, GateContinuationStop)>, StoreError> {
        let Some(tab) = self.terminal(terminal)?.filter(|tab| {
            tab.generation == generation
                && tab.closed_at.is_none()
                && matches!(tab.state, State::Exited | State::Lost)
        }) else {
            return Ok(None);
        };
        let Some(role) = self
            .role_id(&tab.id)?
            .map(|id| self.role(&id))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        if role.local.is_some()
            || role.terminal_id.as_deref() != Some(terminal)
            || self
                .project(&role.project_id)?
                .is_none_or(|project| project.removed_at.is_some())
            || self.person_stop(&role.id)?.is_some()
            || self.recovery_mark(terminal, generation)?.stop.is_some()
            || self.return_stop(terminal, generation)?.is_some()
        {
            return Ok(None);
        }
        let Some(ended_at) = self.generation(terminal, generation)?.and_then(|row| {
            (row.end_reason == Some(EndReason::Closed) && row.survivors == Survivors::None)
                .then_some(row.ended_at)
                .flatten()
        }) else {
            return Ok(None);
        };
        let manual: bool = self.connection.query_row(
            "SELECT EXISTS (
               SELECT 1 FROM account_moves WHERE terminal_id = ?1 AND generation = ?2
                 AND created_at >= ?3 AND (op_id IS NOT NULL OR trigger = 'manual')
               UNION ALL
               SELECT 1 FROM role_handovers WHERE terminal_id = ?1 AND from_generation = ?2
                 AND created_at >= ?3 AND op_id <> id
             )",
            params![terminal, sqlite_integer(generation)?, ended_at],
            |row| row.get(0),
        )?;
        if manual {
            return Ok(None);
        }
        let Some(adapter) = self
            .claude_generation(terminal, generation)?
            .filter(|adapter| !adapter.stopped_by_person)
        else {
            return Ok(None);
        };
        if let Some(stop) = adapter.binding.gate_stop {
            return Ok(recoverable(stop.gate).then_some((role, GateContinuationStop::Limit(stop))));
        }
        if !adapter.removed_from_plan {
            return Ok(None);
        }
        let Some(source) = self.claude_account(terminal, generation)? else {
            return Ok(None);
        };
        // Check the stopped generation's own account against the current managed plan.
        // A limit on an account that is back in the plan cannot continue a removal stop.
        let saved = self.project_account_plan_in_snapshot(&role.project_id)?;
        Ok((saved.mode == AccountPlanMode::Managed
            && self.outside_plan(&saved.plan, &role.id, &source.account_id)?)
        .then_some((role, GateContinuationStop::RemovedFromPlan)))
    }

    pub(crate) fn clear_gate_recovery_drain(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "DELETE FROM recovery_drains WHERE terminal_id = ?1 AND generation = ?2",
            params![terminal, sqlite_integer(generation)?],
        )?;
        Ok(())
    }
}
