//! Account moves and their departures (accounts.md 5.3, 5.4, section 7).

use std::collections::BTreeMap;

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Change, Completion, Millis, Store, StoreError,
    entities::{
        apply_changes, enum_text, from_json, from_text, optional_json, optional_text, read_many,
        read_one, sqlite_integer, to_json, to_optional_json, unsigned,
    },
    operations::write_progress,
};
use crate::{
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountBinding, AccountClient, AccountLimitMove, AccountMove, AccountMoveBlocked,
            AccountMoveEvidence, AccountMoveSkip, MoveLoss, MoveOutcome, MoveSkipReason, MoveState,
            MoveTrigger, ResolvedBy, SignInQuestion,
        },
        common::Error,
    },
};

/// A file a move copied into the target home (accounts.md 5.5). The path is
/// absolute; the length and the SHA-256 are the ones `verifying` checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MoveRecord {
    pub move_id: String,
    pub op_id: Option<Uuid>,
    pub terminal_id: String,
    /// The role id, or the terminal id for a tab without a role.
    pub role_key: String,
    /// The move's role exists (a role tab); a plain tab is its own role key.
    pub has_role: bool,
    pub generation: u64,
    pub client: AccountClient,
    pub from_account_id: String,
    pub to_account_id: String,
    pub trigger: MoveTrigger,
    pub evidence: Option<AccountMoveEvidence>,
    pub vendor_session_id: String,
    pub state: MoveState,
    pub outcome: Option<MoveOutcome>,
    pub lost: Vec<MoveLoss>,
    pub carried: Option<Vec<CarriedFile>>,
    pub failure: Option<Error>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub finished_at: Option<Millis>,
}

impl MoveRecord {
    /// The wire form; `role_id` is the role key of a role tab.
    pub fn view(&self) -> AccountMove {
        AccountMove {
            move_id: self.move_id.clone(),
            terminal_id: self.terminal_id.clone(),
            role_id: self.has_role.then(|| self.role_key.clone()),
            client: self.client,
            from_account_id: self.from_account_id.clone(),
            to_account_id: self.to_account_id.clone(),
            trigger: self.trigger,
            evidence: self.evidence.clone(),
            vendor_session_id: self.vendor_session_id.clone(),
            state: self.state,
            outcome: self.outcome,
            lost: self.lost.clone(),
            failure: self.failure.clone(),
            created_at: timestamp(self.created_at),
            updated_at: timestamp(self.updated_at),
        }
    }
}

/// A departure: the role left the account on a verified limit, and may not
/// return before `until` (accounts.md 5.3).
#[derive(Debug, Clone, Copy)]
pub struct Departure<'a> {
    pub role_key: &'a str,
    pub account_id: &'a str,
    /// `None`: until a later reading of the account shows room.
    pub until: Option<Millis>,
}

const MOVES: &str = "SELECT m.*, EXISTS (SELECT 1 FROM roles r WHERE r.id = m.role_key) AS has_role
                     FROM account_moves m";

/// A skip as the store keeps it, with what nobody else is told.
#[derive(Serialize, Deserialize)]
struct StoredSkip {
    #[serde(flatten)]
    skip: AccountMoveSkip,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asking: Option<SignInQuestion>,
}

fn stored_skips(skipped: &[AccountMoveSkip]) -> Result<String, StoreError> {
    let stored = skipped.iter().map(|skip| StoredSkip {
        asking: (skip.unanswered.as_ref()).and_then(|unanswered| unanswered.asking.clone()),
        skip: skip.clone(),
    });
    to_json(&stored.collect::<Vec<_>>())
}

fn read_skips(row: &Row<'_>) -> Result<Vec<AccountMoveSkip>, StoreError> {
    let stored: Vec<StoredSkip> = from_json(row, "skipped")?;
    let read = stored.into_iter().map(|StoredSkip { mut skip, asking }| {
        if let Some(unanswered) = &mut skip.unanswered {
            unanswered.asking = asking;
        }
        skip
    });
    Ok(read.collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MoveSkipBilling {
    Key(AccountClient),
    PossibleOverage,
    UncheckedOverage,
}

pub(crate) type MoveBilling = BTreeMap<String, MoveSkipBilling>;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MoveCoverage {
    NoSpare,
    Weighed,
    Unknown,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct MoveLetter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) coverage: Option<MoveCoverage>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) billing: MoveBilling,
}

// Persist the letter's facts beside the evidence. The skip list and IPC keep their own shapes.
#[derive(Serialize)]
struct WrittenEvidence<'a> {
    #[serde(flatten)]
    evidence: &'a AccountMoveEvidence,
    #[serde(flatten)]
    letter: &'a MoveLetter,
}

fn move_block(row: &Row<'_>) -> Result<AccountMoveBlocked, StoreError> {
    Ok(AccountMoveBlocked {
        block_id: row.get("block_id")?,
        terminal_id: row.get("terminal_id")?,
        role_id: Some(row.get("role_key")?),
        client: from_text(row, "client")?,
        from_account_id: row.get("from_account_id")?,
        evidence: from_json(row, "evidence")?,
        skipped: read_skips(row)?,
        created_at: timestamp(row.get("created_at")?),
    })
}

impl Store {
    #[cfg(test)]
    pub(crate) fn record_move_block(
        &self,
        block: &AccountMoveBlocked,
        role_key: &str,
        at: Millis,
    ) -> Result<(), StoreError> {
        self.record_move_block_with_letter(block, role_key, at, &MoveLetter::default())
    }

    pub(crate) fn record_move_block_with_letter(
        &self,
        block: &AccountMoveBlocked,
        role_key: &str,
        at: Millis,
        letter: &MoveLetter,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO account_move_blocks
             (block_id, terminal_id, role_key, client, from_account_id, evidence, skipped, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                block.block_id, block.terminal_id, role_key, enum_text(block.client)?,
                block.from_account_id,
                to_json(&WrittenEvidence { evidence: &block.evidence, letter })?,
                stored_skips(&block.skipped)?, at
            ],
        )?;
        Ok(())
    }

    pub fn account_move(&self, id: &str) -> Result<Option<MoveRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!("{MOVES} WHERE m.move_id = ?1"),
            [id],
            record,
        )
    }

    pub(crate) fn active_move_block(
        &self,
        terminal: &str,
    ) -> Result<Option<AccountMoveBlocked>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM account_move_blocks WHERE terminal_id = ?1 AND cleared_at IS NULL
             ORDER BY created_at DESC, block_id DESC LIMIT 1",
            [terminal],
            move_block,
        )
    }

    /// The decision the letter refers to, even if it is no longer the active wait.
    pub(crate) fn move_block_for_letter(
        &self,
        id: &str,
    ) -> Result<Option<(AccountMoveBlocked, MoveLetter)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM account_move_blocks WHERE block_id = ?1",
            [id],
            |row| Ok((move_block(row)?, from_json(row, "evidence")?)),
        )
    }

    /// The block as people and agents see it: an account that the project would not move the agent
    /// to now has no time of a next try (accounts.md 5.3). The stored block keeps that time, so
    /// automatic moves that are switched on again before it still bring the try.
    pub(crate) fn shown_move_block(
        &self,
        mut block: AccountMoveBlocked,
    ) -> Result<AccountMoveBlocked, StoreError> {
        let tried_again = |skip: &AccountMoveSkip| {
            skip.keeps_reserve() && skip.until.is_some()
                || skip.client_version.is_some()
                || skip.unread_since.is_some()
        };
        if !block.skipped.iter().any(tried_again) {
            return Ok(block);
        }
        let project = self
            .terminal(&block.terminal_id)?
            .and_then(|row| row.project_id);
        // A project that has been removed has no plan and moves nobody.
        let plan = project
            .and_then(|project| self.project_account_plan(&project).ok())
            .filter(|saved| {
                saved.mode == super::account_plan::AccountPlanMode::Managed && saved.plan.auto_move
            });
        for skip in &mut block.skipped {
            let goes_there = plan.as_ref().is_some_and(|saved| {
                crate::accounts::gate::managed::entry(&saved.plan, &skip.account_id).is_some()
            });
            if skip.keeps_reserve() && !goes_there {
                skip.until = None;
                skip.client_version = None;
                skip.unread_since = None;
            }
        }
        Ok(block)
    }

    /// The blocks that stand with an account skipped for this reason, for the passes that follow
    /// the holds and the overloaded models (waiting.md 2).
    pub(crate) fn move_blocks_naming(
        &self,
        reason: MoveSkipReason,
    ) -> Result<Vec<AccountMoveBlocked>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM account_move_blocks
             WHERE cleared_at IS NULL AND skipped LIKE '%\"' || ?1 || '\"%'",
            [enum_text(reason)?],
            move_block,
        )
    }

    pub(crate) fn update_move_block_skips(
        &self,
        block: &AccountMoveBlocked,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1",
            params![block.block_id, stored_skips(&block.skipped)?],
        )?;
        Ok(())
    }

    pub(crate) fn update_move_block_with_letter(
        &self,
        block: &AccountMoveBlocked,
        letter: &MoveLetter,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE account_move_blocks SET skipped = ?2, evidence = ?3 WHERE block_id = ?1",
            params![
                block.block_id,
                stored_skips(&block.skipped)?,
                to_json(&WrittenEvidence {
                    evidence: &block.evidence,
                    letter
                })?,
            ],
        )?;
        Ok(())
    }

    /// The agent that a block told of, and that kept running, needs no other account any more.
    pub(crate) fn clear_move_block(&self, terminal: &str, at: Millis) -> Result<bool, StoreError> {
        let cleared = self.connection.execute(
            "UPDATE account_move_blocks SET cleared_at = ?2
             WHERE terminal_id = ?1 AND cleared_at IS NULL",
            params![terminal, at],
        )?;
        Ok(cleared > 0)
    }

    /// Whether ADE moves a role of this project off a limited account by itself.
    pub(crate) fn moves_by_itself(&self, project: &str) -> Result<bool, StoreError> {
        let saved = self.project_account_plan(project)?;
        if saved.mode == super::account_plan::AccountPlanMode::Managed {
            return Ok(saved.plan.auto_move);
        }
        Ok(self.project_accounts(project)?.auto_move)
    }

    /// An automatic prompt move needs a saved pool. An enabled pool with no usable
    /// spare still classifies the stop and tells the dispatcher why nobody can take it.
    pub(crate) fn moves_from_limit_prompt(&self, project: &str) -> Result<bool, StoreError> {
        let saved = self.effective_account_plan(project)?;
        let plan = saved.plan;
        let managed = saved.source == super::account_plan::AccountPlanSource::Project;
        Ok(plan.auto_move
            && (!plan.allowed.is_empty()
                || managed && (plan.accounts.is_some() || !plan.overflow.is_empty())))
    }

    /// The move of a role that has not finished, if any: one per role.
    pub fn running_move(&self, role_key: &str) -> Result<Option<MoveRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!("{MOVES} WHERE m.role_key = ?1 AND m.finished_at IS NULL"),
            [role_key],
            record,
        )
    }

    pub fn running_moves(&self) -> Result<Vec<MoveRecord>, StoreError> {
        read_many(
            &self.connection,
            &format!("{MOVES} WHERE m.finished_at IS NULL ORDER BY m.created_at, m.move_id"),
            [],
            record,
        )
    }

    pub(crate) fn latest_account_move(
        &self,
        terminal: &str,
    ) -> Result<Option<MoveRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!(
                "{MOVES} WHERE m.terminal_id = ?1 AND m.finished_at IS NOT NULL
                ORDER BY m.created_at DESC, m.move_id DESC LIMIT 1"
            ),
            [terminal],
            record,
        )
    }

    /// The completed automatic move that started this very generation on its current account.
    pub(crate) fn moved_here(
        &self,
        terminal: &str,
        adapter: &crate::claude::Generation,
    ) -> Result<Option<MoveRecord>, StoreError> {
        let binding = &adapter.binding;
        let Some(source) = adapter.generation.checked_sub(1) else {
            return Ok(None);
        };
        let moved = read_one(
            &self.connection,
            &format!(
                "{MOVES} WHERE m.terminal_id = ?1 AND m.generation = ?2
                 AND m.finished_at IS NOT NULL ORDER BY m.created_at DESC, m.move_id DESC LIMIT 1"
            ),
            params![terminal, sqlite_integer(source)?],
            record,
        )?;
        let Some(moved) = moved.filter(|moved| {
            moved.has_role
                && moved.role_key == binding.role_id
                && moved.op_id.is_none()
                && moved.state == MoveState::Done
                && moved.outcome == Some(MoveOutcome::Moved)
                && moved.client == binding.client
                && binding.session.id.as_deref() == Some(moved.vendor_session_id.as_str())
        }) else {
            return Ok(None);
        };
        Ok(self
            .claude_account(terminal, adapter.generation)?
            .filter(|account| {
                account.client == moved.client && account.account_id == moved.to_account_id
            })
            .map(|_| moved))
    }

    pub(crate) fn removed_after_move(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<MoveRecord>, StoreError> {
        let Some(adapter) = self
            .claude_generation(terminal, generation)?
            .filter(|adapter| adapter.removed_from_plan)
        else {
            return Ok(None);
        };
        self.moved_here(terminal, &adapter)
    }

    /// The core's own last move away from a limit that has not reset at `at`, while the tab is on
    /// the `account` it went to.
    pub(crate) fn limit_move(
        &self,
        terminal: &str,
        account: &str,
        at: Millis,
    ) -> Result<Option<AccountLimitMove>, StoreError> {
        let Some(moved) = self.latest_account_move(terminal)?.filter(|moved| {
            moved.state == MoveState::Done
                && moved.trigger == MoveTrigger::LimitPrompt
                && moved.to_account_id == account
        }) else {
            return Ok(None);
        };
        let until = self.departure(&moved.role_key, &moved.from_account_id)?;
        Ok(until
            .flatten()
            .filter(|until| *until > at)
            .map(|until| AccountLimitMove {
                from_account_id: moved.from_account_id,
                resets_at: timestamp(until),
            }))
    }

    pub fn moves_of(&self, terminal: &str) -> Result<Vec<MoveRecord>, StoreError> {
        read_many(
            &self.connection,
            &format!("{MOVES} WHERE m.terminal_id = ?1 ORDER BY m.created_at, m.move_id"),
            [terminal],
            record,
        )
    }

    /// Whether the role left `account` on a limit whose window has not reset
    /// at `at` (accounts.md 5.3 check 2). A departure without an end holds
    /// until the account's reading shows room again, which the caller checks.
    pub fn departure(
        &self,
        role_key: &str,
        account: &str,
    ) -> Result<Option<Option<Millis>>, StoreError> {
        read_one(
            &self.connection,
            "SELECT until FROM account_departures WHERE role_key = ?1 AND account_id = ?2",
            [role_key, account],
            |row| Ok(row.get::<_, Option<i64>>("until")?),
        )
    }

    /// Every account the role has a departure from, held or not.
    pub fn departures(&self, role_key: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT account_id FROM account_departures WHERE role_key = ?1",
            [role_key],
            |row| Ok(row.get("account_id")?),
        )
    }

    /// When the role left `account`: the later of its last move from there and the end of its last
    /// generation on it, as after a recovery or a handover. `None` when neither is kept.
    pub fn left_at(&self, role_key: &str, account: &str) -> Result<Option<Millis>, StoreError> {
        let moved: Option<Millis> = self.connection.query_row(
            "SELECT MAX(finished_at) FROM account_moves
             WHERE role_key = ?1 AND from_account_id = ?2 AND outcome = 'moved'",
            [role_key, account],
            |row| row.get(0),
        )?;
        let ended: Option<Millis> = self.connection.query_row(
            "SELECT MAX(g.ended_at) FROM generations g JOIN terminals t ON t.id = g.terminal_id
             WHERE (t.role_id = ?1 OR t.id = ?1)
             AND json_extract(g.launch, '$.account_id') = ?2",
            [role_key, account],
            |row| row.get(0),
        )?;
        Ok(moved.max(ended))
    }

    /// The last generation of the terminal before `before` that ran on `account`.
    pub fn last_generation_on(
        &self,
        terminal_id: &str,
        account: &str,
        before: u64,
    ) -> Result<Option<u64>, StoreError> {
        let n: Option<i64> = self.connection.query_row(
            "SELECT MAX(n) FROM generations WHERE terminal_id = ?1 AND n < ?2
             AND json_extract(launch, '$.account_id') = ?3",
            params![terminal_id, sqlite_integer(before)?, account],
            |row| row.get(0),
        )?;
        n.map(unsigned).transpose()
    }

    /// Qwen Code: a successful subscription turn on `account` ends every departure from it that
    /// has no end, for any role (accounts.md 5.3 check 2). Returns how many it ended.
    pub fn clear_open_departures(&mut self, account: &str) -> Result<usize, StoreError> {
        Ok(self.connection.execute(
            "DELETE FROM account_departures WHERE account_id = ?1 AND until IS NULL",
            [account],
        )?)
    }

    pub fn clear_departure(&mut self, role_key: &str, account: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "DELETE FROM account_departures WHERE role_key = ?1 AND account_id = ?2",
            [role_key, account],
        )?;
        Ok(())
    }
}

fn record(row: &Row<'_>) -> Result<MoveRecord, StoreError> {
    Ok(MoveRecord {
        move_id: row.get("move_id")?,
        op_id: optional_uuid(row, "op_id")?,
        terminal_id: row.get("terminal_id")?,
        role_key: row.get("role_key")?,
        has_role: row.get("has_role")?,
        generation: unsigned(row.get("generation")?)?,
        client: from_text(row, "client")?,
        from_account_id: row.get("from_account_id")?,
        to_account_id: row.get("to_account_id")?,
        trigger: from_text(row, "trigger")?,
        evidence: optional_json(row, "evidence")?,
        vendor_session_id: row.get("vendor_session_id")?,
        state: from_text(row, "state")?,
        outcome: optional_text(row, "outcome")?,
        lost: from_json(row, "lost")?,
        carried: optional_json(row, "carried")?,
        failure: optional_json(row, "failure")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        finished_at: row.get("finished_at")?,
    })
}

fn optional_uuid(row: &Row<'_>, column: &str) -> Result<Option<Uuid>, StoreError> {
    row.get::<_, Option<String>>(column)?
        .map(|value| Uuid::parse_str(&value).map_err(|_| StoreError::InvalidData("operation id")))
        .transpose()
}

pub(super) fn put_move(connection: &Connection, record: &MoveRecord) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO account_moves
         (move_id, op_id, terminal_id, role_key, generation, client, from_account_id,
          to_account_id, trigger, evidence, vendor_session_id, state, outcome, lost, carried,
          failure, created_at, updated_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(move_id) DO UPDATE SET
          state = excluded.state, outcome = excluded.outcome, lost = excluded.lost,
          carried = excluded.carried, failure = excluded.failure,
          updated_at = excluded.updated_at, finished_at = excluded.finished_at",
        params![
            record.move_id,
            record.op_id.map(|id| id.to_string()),
            record.terminal_id,
            record.role_key,
            sqlite_integer(record.generation)?,
            enum_text(record.client)?,
            record.from_account_id,
            record.to_account_id,
            enum_text(record.trigger)?,
            to_optional_json(record.evidence.as_ref())?,
            record.vendor_session_id,
            enum_text(record.state)?,
            record.outcome.map(enum_text).transpose()?,
            to_json(&record.lost)?,
            to_optional_json(record.carried.as_ref())?,
            to_optional_json(record.failure.as_ref())?,
            record.created_at,
            record.updated_at,
            record.finished_at,
        ],
    )?;
    if record.state == MoveState::Done || record.outcome == Some(MoveOutcome::OldLost) {
        connection.execute(
            "UPDATE account_move_blocks SET cleared_at = ?2 WHERE role_key = ?1 AND cleared_at IS NULL",
            params![record.role_key, record.updated_at],
        )?;
    }
    Ok(())
}

pub(super) fn put_departure(
    connection: &Connection,
    departure: &Departure<'_>,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO account_departures (role_key, account_id, until) VALUES (?1, ?2, ?3)
         ON CONFLICT(role_key, account_id) DO UPDATE SET until = excluded.until",
        params![departure.role_key, departure.account_id, departure.until],
    )?;
    Ok(())
}

impl Store {
    /// Settle every move a crash left running: failed with `interrupted`, no
    /// outcome, and each tab that was moving `lost` with its old binding
    /// (accounts.md 5.4). Returns the settled moves for publication.
    pub fn interrupt_moves(&mut self, at: Millis) -> Result<Vec<MoveRecord>, StoreError> {
        let moves = self.running_moves()?;
        let mut settled = Vec::new();
        for mut moved in moves {
            let phase = enum_text(moved.state)?;
            moved.state = MoveState::Failed;
            moved.outcome = None;
            moved.failure = Some(Error {
                code: "interrupted".into(),
                message: "The core stopped during the move".into(),
                retryable: true,
                admitted: true,
                details: serde_json::json!({"phase": phase})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            });
            moved.updated_at = at;
            moved.finished_at = Some(at);
            let relaunch = if moved.trigger == MoveTrigger::Relaunch
                && let Some(id) = moved.op_id
            {
                self.operation_row(id)?
                    .filter(|operation| operation.finished.is_none())
            } else {
                None
            };
            let transaction = self.connection.transaction()?;
            apply_changes(&transaction, &[Change::PutMove(&moved)])?;
            if let Some(operation) = relaunch {
                let mut failure = moved.failure.clone().expect("interrupted move failure");
                failure
                    .details
                    .insert("move_id".into(), serde_json::json!(moved.move_id));
                write_progress(
                    &transaction,
                    operation.request.op_id,
                    &operation.progress,
                    Some(&Completion::Failed(failure)),
                    at,
                )?;
            }
            // The session never moved, and the target holds only a copy of its
            // history: pin the source as the role's account, so that a resume
            // runs there whatever the default or the project's preference is
            // by then (accounts.md 5.4).
            if moved.has_role {
                apply_changes(
                    &transaction,
                    &[Change::PutRoleAccount {
                        role: &moved.role_key,
                        binding: &AccountBinding {
                            account_id: moved.from_account_id.clone(),
                            client: moved.client,
                            resolved_by: ResolvedBy::Explicit,
                        },
                    }],
                )?;
            }
            // A tab whose old generation ended before the new one started is
            // `exited`; the interrupted move leaves it `lost`, as a crash would.
            transaction.execute(
                "UPDATE terminals SET state = 'lost', updated_at = ?2
                 WHERE id = ?1 AND state = 'exited'",
                params![moved.terminal_id, at],
            )?;
            transaction.commit()?;
            settled.push(moved);
        }
        Ok(settled)
    }
}
