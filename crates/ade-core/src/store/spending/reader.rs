//! Apply the paid transcript reader's decisions inside its cursor transaction.

use std::{collections::BTreeMap, io};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    claude::UsageRecord,
    usage::holds::PricedResponses,
    wire::{accounts::AccountSpendCap, usage::UsageMicros},
};

use super::{
    Caps, Hold, Line, ResponseCharge, ResponseProgress, Store, StoreError, book_charge,
    fund_next_response, mark_unresolved, observe_response, unsigned,
};

// The adapter polls every 250 ms. Four polls let the client's final write
// or a brief file lock clear without holding the line indefinitely.
pub(in crate::store) const READ_GRACE_MS: i64 = 1_000;

pub(in crate::store) struct PaidReader {
    prices: PricedResponses,
    read_failures: BTreeMap<String, i64>,
}

pub(in crate::store) struct Quote {
    pub(in crate::store) cents: u64,
    pub(in crate::store) next: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::store) enum StopReason {
    Unread,
    Limit,
    Off,
    Restored,
    Replaced,
}

impl StopReason {
    fn code(self) -> &'static str {
        match self {
            Self::Unread => "spend_unread",
            Self::Limit => "spend_limit",
            Self::Off => "key_spending_off",
            Self::Restored => "key_spending_restored",
            Self::Replaced => "key_spending_replaced",
        }
    }
}

impl PaidReader {
    pub(in crate::store) fn read(
        connection: &Connection,
        terminal: &str,
        generation: i64,
    ) -> Result<Option<Self>, StoreError> {
        let saved = connection
            .query_row(
                // Gateway generations still record transcript usage, but their
                // requests settle in the gateway under a different record id.
                "SELECT CASE WHEN json_extract(launch, '$.spending_gateway') IS NOT 1
                             THEN json_extract(launch, '$.spending_profile') END,
                        json_extract(launch, '$.spending_read_failures')
                 FROM generations WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, generation],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        let Some((Some(profile), failures)) = saved else {
            return Ok(None);
        };
        Ok(Some(Self {
            prices: serde_json::from_str(&profile)?,
            read_failures: failures
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
        }))
    }

    pub(in crate::store) fn failed_open(
        &mut self,
        tx: &Transaction<'_>,
        line: Line<'_>,
        path: &str,
        kind: io::ErrorKind,
        at: i64,
    ) -> Result<bool, StoreError> {
        if kind == io::ErrorKind::NotFound {
            unread(tx, line, at)?;
            return Ok(true);
        }
        if let Some(first) = self.read_failures.get(path) {
            if at.saturating_sub(*first) >= READ_GRACE_MS {
                unread(tx, line, at)?;
                return Ok(true);
            }
        } else {
            self.read_failures.insert(path.into(), at);
            self.write_failures(tx, line)?;
        }
        Ok(false)
    }

    pub(in crate::store) fn had_open_failure(&self, path: &str) -> bool {
        self.read_failures.contains_key(path)
    }

    pub(in crate::store) fn clear_open_failure(
        &mut self,
        tx: &Transaction<'_>,
        line: Line<'_>,
        path: &str,
    ) -> Result<(), StoreError> {
        if self.read_failures.remove(path).is_some() {
            self.write_failures(tx, line)?;
        }
        Ok(())
    }

    fn write_failures(&self, tx: &Transaction<'_>, line: Line<'_>) -> Result<(), StoreError> {
        tx.execute(
            "UPDATE generations SET launch = json_set(launch, '$.spending_read_failures', json(?3))
             WHERE terminal_id = ?1 AND n = ?2",
            params![
                line.terminal_id,
                line.generation,
                serde_json::to_string(&self.read_failures)?
            ],
        )?;
        Ok(())
    }

    pub(in crate::store) fn quote(&self, record: &UsageRecord) -> Result<Quote, StoreError> {
        if let Some(price) = self.prices.models.get(&record.model) {
            return Ok(Quote {
                cents: price.charge_cents(&record.tokens)?,
                next: Some(price.hold_cents(true)?),
            });
        }
        let mut known = self.prices.models.values().flat_map(|price| {
            std::iter::once(&price.rates).chain(price.long.iter().map(|long| &long.rates))
        });
        let highest = known
            .next()
            .ok_or(StoreError::InvalidData("empty spending profile"))?;
        let upper = known.fold(highest.clone(), |upper, rates| UsageMicros {
            input: upper.input.max(rates.input),
            cache_write: upper.cache_write.max(rates.cache_write),
            cache_read: upper.cache_read.max(rates.cache_read),
            output: upper.output.max(rates.output),
        });
        Ok(Quote {
            cents: super::response_cents(&record.tokens, &upper)?,
            next: None,
        })
    }
}

/// No reservation is a named failure. An unresolved or already closed line
/// still pays for every complete record, and can never reserve another answer.
pub(in crate::store) fn record(
    tx: &Transaction<'_>,
    line: Line<'_>,
    record: &UsageRecord,
    charge: Option<&ResponseCharge<'_>>,
    next_amount: Option<u64>,
    observed_at: i64,
) -> Result<(), StoreError> {
    if let Some(charge) = charge {
        let already_booked = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM spending_charges
             WHERE client = ?1 AND session_id = ?2 AND record_id = ?3)",
            params![charge.client, charge.session_id, charge.record_id],
            |row| row.get::<_, bool>(0),
        )?;
        if already_booked {
            return book_charge(tx, line, charge);
        }
    }
    let complete = charge.is_some();
    let progress = observe_response(tx, line, &record.id, &record.tokens, complete, observed_at)?;
    if progress == ResponseProgress::NoHold {
        if let Some(charge) = charge {
            charge_without_hold(tx, line, charge)?;
        }
        stop(tx, line, StopReason::Unread)?;
        return Ok(());
    }
    if let Some(charge) = charge {
        book_charge(tx, line, charge)?;
    }
    match progress {
        ResponseProgress::Pending => {}
        ResponseProgress::Unresolved => stop(tx, line, StopReason::Unread)?,
        ResponseProgress::Closed | ResponseProgress::NoHold => {}
        ResponseProgress::Complete => {
            let amount =
                next_amount.ok_or(StoreError::InvalidData("spending renewal is missing"))?;
            if let Some(reason) = renew(tx, line, &record.model, amount, observed_at)? {
                stop(tx, line, reason)?;
            }
        }
    }
    Ok(())
}

fn charge_without_hold(
    tx: &Transaction<'_>,
    line: Line<'_>,
    charge: &ResponseCharge<'_>,
) -> Result<(), StoreError> {
    let task = task_at(tx, line, charge.at)?;
    let changed = tx.execute(
        "INSERT INTO spending_charges
         (client, session_id, record_id, account_id, project_id, task_id, amount_minor, charged_at)
         SELECT ?1, ?2, ?3, a.id, t.project_id, ?4, ?5, ?6
           FROM generations g JOIN terminals t ON t.id = g.terminal_id
           JOIN accounts a ON a.id = json_extract(g.launch, '$.account_id')
         WHERE g.terminal_id = ?7 AND g.n = ?8",
        params![
            charge.client,
            charge.session_id,
            charge.record_id,
            task,
            super::sqlite_integer(charge.amount_minor)?,
            charge.at,
            line.terminal_id,
            line.generation,
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::InvalidData(
            "paid generation has no account attribution",
        ));
    }
    Ok(())
}

fn task_at(tx: &Transaction<'_>, line: Line<'_>, at: i64) -> Result<Option<String>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT a.task_id FROM assignment_generations g
         JOIN task_assignments a ON a.id = g.assignment_id
         WHERE g.terminal_id = ?1 AND g.generation = ?2
           AND a.purpose IN ('work', 'review') AND g.started_at <= ?3
           AND (g.ended_at IS NULL OR g.ended_at > ?3)
           AND (a.ended_at IS NULL OR a.ended_at > ?3)
         ORDER BY g.started_at DESC, a.id DESC LIMIT 1",
            params![line.terminal_id, line.generation, at],
            |row| row.get(0),
        )
        .optional()?)
}

pub(in crate::store) fn unread(
    tx: &Transaction<'_>,
    line: Line<'_>,
    at: i64,
) -> Result<(), StoreError> {
    mark_unresolved(tx, line, at)?;
    stop(tx, line, StopReason::Unread)
}

/// Keep the first stopping condition while the final drain books requests that
/// had already left. This marker drives the process stop and names its line.
pub(in crate::store) fn stop(
    tx: &Transaction<'_>,
    line: Line<'_>,
    why: StopReason,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE generations SET launch = json_set(launch, '$.spending_stop',
            json_object('reason', ?3, 'line_id', ?4))
         WHERE terminal_id = ?1 AND n = ?2
           AND json_type(launch, '$.spending_stop') IS NULL",
        params![line.terminal_id, line.generation, why.code(), line.id],
    )?;
    Ok(())
}

impl Store {
    pub(in crate::store) fn end_paid_snapshots(
        &mut self,
        terminal: &str,
        generation: u64,
        at: i64,
        only_line: Option<&str>,
    ) -> Result<bool, StoreError> {
        let generation = super::sqlite_integer(generation)?;
        let line_id = self
            .connection
            .query_row(
                "SELECT line_id FROM spending_holds WHERE terminal_id = ?1 AND generation = ?2
             AND (?3 IS NULL OR line_id = ?3)
             AND unfinished_id IS NOT NULL AND unresolved_at IS NULL ORDER BY line_id LIMIT 1",
                params![terminal, generation, only_line],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(id) = line_id else {
            return Ok(false);
        };
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = super::end_unfinished_responses(&tx, terminal, generation, at, only_line)?;
        if changed {
            stop(
                &tx,
                Line {
                    terminal_id: terminal,
                    generation,
                    id: &id,
                },
                StopReason::Unread,
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn spending_stop_reason(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(launch, '$.spending_stop.reason') FROM generations
             WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, super::sqlite_integer(generation)?],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}

fn renew(
    tx: &Transaction<'_>,
    line: Line<'_>,
    model: &str,
    amount_minor: u64,
    at: i64,
) -> Result<Option<StopReason>, StoreError> {
    let (account_id, key_slot, project_id) = tx.query_row(
        "SELECT account_id, key_slot, project_id FROM spending_holds
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
        params![line.terminal_id, line.generation, line.id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    let task_id = task_at(tx, line, at)?;
    let next = Hold {
        line,
        account_id: &account_id,
        key_slot: key_slot.as_deref(),
        project_id: project_id.as_deref(),
        task_id: task_id.as_deref(),
        model,
        amount_minor,
        created_at: at,
    };
    let (account, task_minor) = match current_caps(tx, &next)? {
        Ok(caps) => caps,
        Err(reason) => {
            fund_next_response(tx, &next, None)?;
            return Ok(Some(reason));
        }
    };
    let project = next
        .project_id
        .map(|project| project_cap(tx, project, &account_id))
        .transpose()?
        .flatten();
    let task = task_minor
        .filter(|_| next.task_id.is_some())
        .map(|amount| AccountSpendCap {
            amount_minor: amount,
            period: account.period,
            currency: account.currency.clone(),
        });
    let funded = fund_next_response(
        tx,
        &next,
        Some(&Caps {
            account: &account,
            project: project.as_ref(),
            task: task.as_ref(),
        }),
    )?;
    Ok((!funded).then_some(StopReason::Limit))
}

type CurrentCaps = Result<(AccountSpendCap, Option<u64>), StopReason>;

pub(super) fn current_caps(
    tx: &Transaction<'_>,
    next: &Hold<'_>,
) -> Result<CurrentCaps, StoreError> {
    let row = tx
        .query_row(
            "SELECT a.removed_at IS NOT NULL, json_extract(a.key_binding, '$.slot'),
                    s.enabled, s.replaced, s.restored, s.key_slot,
                    s.limit_minor, s.period, s.task_limit_minor
             FROM accounts a LEFT JOIN account_spending s ON a.id = s.account_id
             WHERE a.id = ?1",
            [next.account_id],
            |row| {
                Ok((
                    row.get::<_, bool>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<bool>>(2)?,
                    row.get::<_, Option<bool>>(3)?,
                    row.get::<_, Option<bool>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                ))
            },
        )
        .optional()?;
    let Some((false, slot, on, replaced, restored, policy_slot, limit, period, task)) = row else {
        return Ok(Err(StopReason::Off));
    };
    if replaced == Some(true) {
        return Ok(Err(StopReason::Replaced));
    }
    if restored == Some(true) {
        return Ok(Err(StopReason::Restored));
    }
    let slot = slot.as_deref();
    if slot.is_none() && next.key_slot.is_some() {
        return Ok(Err(StopReason::Off));
    }
    if slot != next.key_slot {
        return Ok(Err(StopReason::Replaced));
    }
    let (Some(true), Some(limit), Some(period)) = (on, limit, period) else {
        return Ok(Err(StopReason::Off));
    };
    if policy_slot.as_deref() != slot {
        return Ok(Err(StopReason::Off));
    }
    let cap = AccountSpendCap {
        amount_minor: unsigned(limit)?,
        currency: "USD".into(),
        period: serde_json::from_value(serde_json::Value::String(period))?,
    };
    Ok(Ok((cap, task.map(unsigned).transpose()?)))
}

pub(super) fn project_cap(
    tx: &Transaction<'_>,
    project: &str,
    account: &str,
) -> Result<Option<AccountSpendCap>, StoreError> {
    let cap = tx
        .query_row(
            "SELECT spend_cap FROM project_accounts WHERE project_id = ?1 AND account_id = ?2",
            params![project, account],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    cap.map(|cap| serde_json::from_str(&cap).map_err(StoreError::from))
        .transpose()
}
