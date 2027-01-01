//! Spending policies, reservations and upper-priced charges (accounts.md 4.6).

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::{
    DAY, Millis, Store, StoreError,
    entities::{enum_text, from_text, sqlite_integer, unsigned},
};
use crate::wire::{
    accounts::{AccountSpendCap, AccountSpending, SpendPeriod},
    agents::AdapterTokens,
    usage::UsageMicros,
};

pub(crate) mod gateway;
pub(super) mod reader;

pub(super) fn install_key_spending(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v53.sql"))?;
    Ok(())
}

/// A restored store cannot prove spending since its backup. Keep any saved
/// limit as a proposal and require fresh consent. Retrying the offline marker
/// after a committed reset does not advance the same row's revision again.
pub(super) fn disable_after_restore(
    connection: &mut Connection,
    at: Millis,
) -> Result<(), StoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE account_spending SET enabled = 0, restored = 1, replaced = 0, revision = revision + 1
         WHERE restored = 0 OR replaced = 1",
        [],
    )?;
    tx.execute(
        "INSERT INTO account_spending (account_id, revision, enabled, restored, key_slot)
         SELECT id, 1, 0, 1, json_extract(key_binding, '$.slot') FROM accounts
         WHERE removed_at IS NULL AND client IN ('claude_code', 'codex')
           AND kind IN ('api_key', 'prepaid')
         ON CONFLICT (account_id) DO NOTHING",
        [],
    )?;
    // The sessions in the restored snapshot no longer own live reservations.
    // The offline installation time starts the uncertain spend's period.
    tx.execute(
        "UPDATE spending_holds SET unresolved_at = ?1 WHERE unresolved_at IS NULL",
        [at],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn read_policy(row: &Row<'_>) -> Result<Option<AccountSpending>, StoreError> {
    let Some(revision) = row.get::<_, Option<i64>>("spending_revision")? else {
        return Ok(None);
    };
    let limit = match row.get::<_, Option<i64>>("spending_limit")? {
        Some(amount) => Some(AccountSpendCap {
            amount_minor: unsigned(amount)?,
            currency: "USD".into(),
            period: from_text(row, "spending_period")?,
        }),
        None => None,
    };
    Ok(Some(AccountSpending {
        revision: unsigned(revision)?,
        on: row.get("spending_on")?,
        restored: row.get("spending_restored")?,
        replaced: row.get("spending_replaced")?,
        limit,
        task_limit_minor: row
            .get::<_, Option<i64>>("spending_task_limit")?
            .map(unsigned)
            .transpose()?,
        spent: None,
        held: None,
    }))
}

pub(super) fn put_policy(
    connection: &Connection,
    account_id: &str,
    terms: &AccountSpending,
    key_slot: Option<uuid::Uuid>,
    consent: Option<(&str, Millis)>,
) -> Result<(), StoreError> {
    let limit = terms.limit.as_ref();
    let revision = sqlite_integer(terms.revision)?;
    let saved = connection.execute(
        "INSERT INTO account_spending (account_id, revision, enabled, restored, replaced, key_slot,
             limit_minor, period, task_limit_minor, consent_actor, consent_at, consent_revision)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                coalesce(?10, CASE WHEN s.key_slot IS ?6 THEN s.consent_actor END),
                coalesce(?11, CASE WHEN s.key_slot IS ?6 THEN s.consent_at END),
                coalesce(?12, CASE WHEN s.key_slot IS ?6 THEN s.consent_revision END)
           FROM accounts a LEFT JOIN account_spending s ON s.account_id = a.id
           WHERE a.id = ?1 AND a.removed_at IS NULL AND coalesce(s.revision, 0) = ?2 - 1
             AND json_extract(a.key_binding, '$.slot') IS ?6
         ON CONFLICT (account_id) DO UPDATE SET revision = excluded.revision,
             enabled = excluded.enabled, restored = excluded.restored,
             replaced = excluded.replaced, key_slot = excluded.key_slot,
             limit_minor = excluded.limit_minor, period = excluded.period,
             task_limit_minor = excluded.task_limit_minor,
             consent_actor = excluded.consent_actor, consent_at = excluded.consent_at,
             consent_revision = excluded.consent_revision
         WHERE account_spending.revision = excluded.revision - 1",
        params![
            account_id,
            revision,
            terms.on,
            terms.restored,
            terms.replaced,
            key_slot.map(|slot| slot.to_string()),
            limit
                .map(|limit| sqlite_integer(limit.amount_minor))
                .transpose()?,
            limit.map(|limit| enum_text(limit.period)).transpose()?,
            terms.task_limit_minor.map(sqlite_integer).transpose()?,
            consent.map(|(actor, _)| actor),
            consent.map(|(_, at)| at),
            consent.map(|_| revision),
        ],
    )?;
    if saved != 1 {
        return Err(StoreError::InvalidData("spending revision changed"));
    }
    Ok(())
}

impl Store {
    pub(crate) fn spending_slot_matches(
        &self,
        account_id: &str,
        key_slot: Option<uuid::Uuid>,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM account_spending WHERE account_id = ?1 AND key_slot IS ?2
             )",
            params![account_id, key_slot.map(|slot| slot.to_string())],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn include_spending_totals(
        &self,
        account_id: &str,
        spending: &mut AccountSpending,
        at: Millis,
    ) -> Result<(), StoreError> {
        if let Some(cap) = &spending.limit {
            let counted = totals(
                &self.connection,
                account_id,
                Scope::Account,
                &cap.period,
                at,
            )?;
            spending.spent = Some(counted.spent);
            spending.held = Some(counted.held);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Line<'a> {
    pub(crate) terminal_id: &'a str,
    pub(crate) generation: i64,
    pub(crate) id: &'a str,
}

#[derive(Debug)]
pub(crate) struct Hold<'a> {
    pub(crate) line: Line<'a>,
    pub(crate) account_id: &'a str,
    pub(crate) key_slot: Option<&'a str>,
    pub(crate) project_id: Option<&'a str>,
    pub(crate) task_id: Option<&'a str>,
    pub(crate) model: &'a str,
    pub(crate) amount_minor: u64,
    pub(crate) created_at: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope<'a> {
    Account,
    Project(&'a str),
    Task(&'a str),
}

pub(crate) struct Caps<'a> {
    pub(crate) account: &'a AccountSpendCap,
    pub(crate) project: Option<&'a AccountSpendCap>,
    pub(crate) task: Option<&'a AccountSpendCap>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) spent: u64,
    pub(crate) held: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    TooSmall,
    Held,
    Limit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refusal<'a> {
    pub(crate) scope: Scope<'a>,
    pub(crate) reason: Block,
    pub(crate) limit: u64,
    pub(crate) needed: u64,
    pub(crate) totals: Totals,
}

pub(crate) fn period_start(period: &SpendPeriod, at: Millis) -> Millis {
    let days = match period {
        SpendPeriod::Day => 1,
        SpendPeriod::Week => 7,
        SpendPeriod::Month => 30,
    };
    at.saturating_sub(days * DAY)
}

/// Unreadable answers count as spent from when the money could last have
/// been spent. A live line keeps its reservation even as time passes, since
/// it can still send a request.
pub(crate) fn totals(
    connection: &Connection,
    account_id: &str,
    scope: Scope<'_>,
    period: &SpendPeriod,
    at: Millis,
) -> Result<Totals, StoreError> {
    let (project, task) = match scope {
        Scope::Account => (None, None),
        Scope::Project(id) => (Some(id), None),
        Scope::Task(id) => (None, Some(id)),
    };
    let start = period_start(period, at);
    let charged: i64 = connection.query_row(
        "SELECT COALESCE(SUM(amount_minor), 0) FROM spending_charges
         WHERE account_id = ?1 AND charged_at > ?2
         AND (?3 IS NULL OR project_id = ?3) AND (?4 IS NULL OR task_id = ?4)",
        params![account_id, start, project, task],
        |row| row.get(0),
    )?;
    let (unresolved, held): (i64, i64) = connection.query_row(
        "SELECT COALESCE(SUM(CASE WHEN unresolved_at > ?2
                             THEN amount_minor ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN unresolved_at IS NULL THEN amount_minor ELSE 0 END), 0)
         FROM spending_holds
         WHERE account_id = ?1 AND released_at IS NULL
         AND (?3 IS NULL OR project_id = ?3) AND (?4 IS NULL OR task_id = ?4)",
        params![account_id, start, project, task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let spent = charged
        .checked_add(unresolved)
        .ok_or(StoreError::InvalidData(
            "spending total exceeds SQLite integer",
        ))?;
    Ok(Totals {
        spent: unsigned(spent)?,
        held: unsigned(held)?,
    })
}

fn check<'a>(
    connection: &Connection,
    hold: &Hold<'_>,
    scope: Scope<'a>,
    cap: &AccountSpendCap,
) -> Result<Option<Refusal<'a>>, StoreError> {
    if cap.currency != "USD" || cap.amount_minor == 0 {
        return Err(StoreError::InvalidData("invalid spending cap"));
    }
    let totals = totals(
        connection,
        hold.account_id,
        scope,
        &cap.period,
        hold.created_at,
    )?;
    let limit = cap.amount_minor;
    let needed = hold.amount_minor;
    let unspent = limit.saturating_sub(totals.spent);
    let reason = if needed > limit {
        Block::TooSmall
    } else if needed > unspent {
        Block::Limit
    } else if needed > unspent.saturating_sub(totals.held) {
        Block::Held
    } else {
        return Ok(None);
    };
    Ok(Some(Refusal {
        scope,
        reason,
        limit,
        needed,
        totals,
    }))
}

fn check_caps<'a>(
    connection: &Connection,
    hold: &'a Hold<'_>,
    caps: &Caps<'_>,
) -> Result<Option<Refusal<'a>>, StoreError> {
    if hold.amount_minor == 0 {
        return Err(StoreError::InvalidData("empty spending reservation"));
    }
    if let Some(refused) = check(connection, hold, Scope::Account, caps.account)? {
        return Ok(Some(refused));
    }
    if let Some(cap) = caps.project {
        let project = hold
            .project_id
            .ok_or(StoreError::InvalidData("missing spending project"))?;
        if let Some(refused) = check(connection, hold, Scope::Project(project), cap)? {
            return Ok(Some(refused));
        }
    }
    if let Some(cap) = caps.task {
        let task = hold
            .task_id
            .ok_or(StoreError::InvalidData("missing spending task"))?;
        return check(connection, hold, Scope::Task(task), cap);
    }
    Ok(None)
}

/// The caller opens the write transaction before checking the room, and
/// commits the reservation alongside generation admission.
pub(crate) fn reserve<'a>(
    tx: &Transaction<'_>,
    hold: &'a Hold<'_>,
    caps: &Caps<'_>,
) -> Result<Option<Refusal<'a>>, StoreError> {
    if hold.amount_minor == 0 {
        return Err(StoreError::InvalidData("empty spending reservation"));
    }
    if let Some(refused) = check_caps(tx, hold, caps)? {
        return Ok(Some(refused));
    }
    tx.execute(
        "INSERT INTO spending_holds
         (terminal_id, generation, line_id, account_id, key_slot, project_id, task_id, model,
          amount_minor, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            hold.line.terminal_id,
            hold.line.generation,
            hold.line.id,
            hold.account_id,
            hold.key_slot,
            hold.project_id,
            hold.task_id,
            hold.model,
            sqlite_integer(hold.amount_minor)?,
            hold.created_at,
        ],
    )?;
    Ok(None)
}

#[derive(Debug)]
pub(crate) struct ResponseCharge<'a> {
    pub(crate) client: &'a str,
    pub(crate) session_id: &'a str,
    pub(crate) record_id: &'a str,
    pub(crate) amount_minor: u64,
    pub(crate) at: Millis,
}

/// The first charge uses the reservation's attribution. A later count for the
/// same response can raise that charge even after its original hold is gone.
/// The caller settles the hold and advances the cursor in this transaction.
pub(crate) fn book_charge(
    tx: &Transaction<'_>,
    line: Line<'_>,
    charge: &ResponseCharge<'_>,
) -> Result<(), StoreError> {
    let amount = sqlite_integer(charge.amount_minor)?;
    let existing = tx.execute(
        "UPDATE spending_charges SET amount_minor = MAX(amount_minor, ?4)
         WHERE client = ?1 AND session_id = ?2 AND record_id = ?3",
        params![charge.client, charge.session_id, charge.record_id, amount],
    )?;
    if existing != 0 {
        return Ok(());
    }
    let inserted = tx.execute(
        "INSERT INTO spending_charges
         (client, session_id, record_id, account_id, project_id, task_id, amount_minor, charged_at)
         SELECT ?1, ?2, ?3, account_id, project_id, task_id, ?4, ?5
         FROM spending_holds
         WHERE terminal_id = ?6 AND generation = ?7 AND line_id = ?8",
        params![
            charge.client,
            charge.session_id,
            charge.record_id,
            amount,
            charge.at,
            line.terminal_id,
            line.generation,
            line.id,
        ],
    )?;
    if inserted == 0 {
        return Err(StoreError::InvalidData(
            "spending charge has no reservation",
        ));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ResponseProgress {
    NoHold,
    Pending,
    Complete,
    Unresolved,
    Closed,
}

/// The transcript reader advances the cursor in the same transaction.
/// Each conversation line has its own unfinished response, including helpers.
pub(crate) fn observe_response(
    tx: &Transaction<'_>,
    line: Line<'_>,
    record_id: &str,
    tokens: &AdapterTokens,
    complete: bool,
    at: Millis,
) -> Result<ResponseProgress, StoreError> {
    let bound_line = params![line.terminal_id, line.generation, line.id];
    let existing = tx
        .query_row(
            "SELECT unfinished_id, unresolved_at IS NOT NULL, amount_minor = 0
             FROM spending_holds WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
            bound_line,
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((unfinished, unresolved, closed)) = existing else {
        return Ok(ResponseProgress::NoHold);
    };
    if unresolved {
        return Ok(ResponseProgress::Unresolved);
    }
    if closed {
        return Ok(ResponseProgress::Closed);
    }
    if unfinished.as_deref().is_some_and(|id| id != record_id) {
        mark_unresolved(tx, line, at)?;
        return Ok(ResponseProgress::Unresolved);
    }
    if complete {
        if unfinished.is_some() {
            tx.execute(
                "UPDATE spending_holds SET unfinished_id = NULL, unfinished_tokens = NULL
                 WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
                bound_line,
            )?;
        }
        return Ok(ResponseProgress::Complete);
    }
    tx.execute(
        "UPDATE spending_holds SET unfinished_id = ?4, unfinished_tokens = ?5
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
        params![
            line.terminal_id,
            line.generation,
            line.id,
            record_id,
            serde_json::to_string(tokens)?,
        ],
    )?;
    Ok(ResponseProgress::Pending)
}

/// Close one upstream attempt once final usage is available. The usage row,
/// the charge and the release belong to the same caller-owned write.
fn settle_gateway_attempt(
    tx: &Transaction<'_>,
    line: Line<'_>,
    charge: &ResponseCharge<'_>,
) -> Result<Option<u64>, StoreError> {
    let identity = params![line.terminal_id, line.generation, line.id];
    let held: i64 = tx
        .query_row(
            "SELECT amount_minor FROM spending_holds
             WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
            identity,
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::InvalidData(
            "gateway attempt has no reservation",
        ))?;
    if held == 0 {
        return Ok(None);
    }
    book_charge(tx, line, charge)?;
    tx.execute(
        "UPDATE spending_holds
         SET amount_minor = 0, unfinished_id = NULL, unfinished_tokens = NULL
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
        identity,
    )?;
    Ok(Some(unsigned(held)?))
}

/// The old amount has been accounted for. Keep its attribution even if
/// renewal fails, so requests already on their way can still be charged.
pub(crate) fn fund_next_response(
    tx: &Transaction<'_>,
    next: &Hold<'_>,
    caps: Option<&Caps<'_>>,
) -> Result<bool, StoreError> {
    let line = next.line;
    let bound_line = params![line.terminal_id, line.generation, line.id];
    let released = tx.execute(
        "UPDATE spending_holds SET amount_minor = 0
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3
           AND amount_minor > 0 AND unresolved_at IS NULL AND unfinished_id IS NULL",
        bound_line,
    )?;
    let Some(caps) = caps.filter(|_| released == 1) else {
        return Ok(false);
    };
    if check_caps(tx, next, caps)?.is_some() {
        return Ok(false);
    }
    if next.amount_minor == 0 {
        return Err(StoreError::InvalidData("empty spending reservation"));
    }
    tx.execute(
        "UPDATE spending_holds SET amount_minor = ?4, task_id = ?5
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
        params![
            line.terminal_id,
            line.generation,
            line.id,
            sqlite_integer(next.amount_minor)?,
            next.task_id,
        ],
    )?;
    Ok(true)
}

/// A turn or generation has ended without a complete count. Retain the
/// affected reservations as spending from the end, including after a restart.
pub(crate) fn end_unfinished_responses(
    tx: &Transaction<'_>,
    terminal_id: &str,
    generation: i64,
    at: Millis,
    only_line: Option<&str>,
) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE spending_holds SET unresolved_at = MAX(created_at, ?3)
         WHERE terminal_id = ?1 AND generation = ?2 AND (?4 IS NULL OR line_id = ?4)
           AND unfinished_id IS NOT NULL AND unresolved_at IS NULL",
        params![terminal_id, generation, at, only_line],
    )?;
    Ok(changed != 0)
}

pub(crate) fn mark_unresolved(
    tx: &Transaction<'_>,
    line: Line<'_>,
    at: Millis,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE spending_holds SET unresolved_at = MAX(created_at, ?4)
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3
         AND unresolved_at IS NULL",
        params![line.terminal_id, line.generation, line.id, at],
    )?;
    Ok(())
}

/// The owner operation supplies its authenticated actor and records the release
/// alongside its receipt. Retain the row for later reconciliation.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the owner's release operation is not wired yet")
)]
pub(crate) fn release_unresolved(
    tx: &Transaction<'_>,
    line: Line<'_>,
    owner: &str,
    at: Millis,
) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE spending_holds SET released_by = ?4, released_at = ?5
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3
         AND unresolved_at IS NOT NULL AND released_at IS NULL",
        params![line.terminal_id, line.generation, line.id, owner, at],
    )?;
    Ok(changed == 1)
}

/// The price is in microdollars per million tokens. Round up once for the
/// response after summing its token categories. Reasoning is part of output.
pub(crate) fn response_cents(
    tokens: &AdapterTokens,
    upper: &UsageMicros,
) -> Result<u64, StoreError> {
    response_cents_with_cache_writes(tokens, upper, 0, upper.cache_write)
}

/// The regular cache-write rate in `rates` covers the longer lifetime.
pub(crate) fn response_cents_with_cache_writes(
    tokens: &AdapterTokens,
    rates: &UsageMicros,
    short_writes: u64,
    short_write_rate: u64,
) -> Result<u64, StoreError> {
    let long_writes =
        tokens
            .cache_write_tokens
            .checked_sub(short_writes)
            .ok_or(StoreError::InvalidData(
                "short cache writes exceed total writes",
            ))?;
    const CENT_NUMERATOR: u128 = 10_000_000_000;
    let terms = [
        (tokens.input_tokens, rates.input),
        (short_writes, short_write_rate),
        (long_writes, rates.cache_write),
        (tokens.cache_read_tokens, rates.cache_read),
        (tokens.output_tokens, rates.output),
    ];
    let numerator = terms
        .into_iter()
        .try_fold(0_u128, |sum, (count, price)| {
            sum.checked_add(u128::from(count) * u128::from(price))
        })
        .ok_or(StoreError::InvalidData(
            "spending price exceeds integer range",
        ))?;
    u64::try_from(numerator.div_ceil(CENT_NUMERATOR))
        .map_err(|_| StoreError::InvalidData("spending price exceeds integer range"))
}

#[cfg(test)]
mod tests;
