//! Apply the paid transcript reader's decisions inside its cursor transaction.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{claude::UsageRecord, usage::holds::PricedResponses, wire::accounts::AccountSpendCap};

use super::{
    Caps, Hold, Line, ResponseCharge, ResponseProgress, Store, StoreError, book_charge,
    fund_next_response, mark_unresolved, observe_response, unsigned,
};

pub(in crate::store) struct PaidReader {
    pub(in crate::store) prices: PricedResponses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::store) enum StopReason {
    Unread,
    Limit,
}

impl StopReason {
    fn code(self) -> &'static str {
        match self {
            Self::Unread => "spend_unread",
            Self::Limit => "spend_limit",
        }
    }
}

impl PaidReader {
    pub(in crate::store) fn read(
        connection: &Connection,
        terminal: &str,
        generation: i64,
    ) -> Result<Option<Self>, StoreError> {
        let profile = connection
            .query_row(
                "SELECT json_extract(launch, '$.spending_profile')
                 FROM generations WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, generation],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        profile
            .map(|profile| {
                Ok(Self {
                    prices: serde_json::from_str(&profile)?,
                })
            })
            .transpose()
    }

    pub(in crate::store) fn quote(
        &self,
        record: &UsageRecord,
    ) -> Result<Option<(u64, u64)>, StoreError> {
        let Some(price) = self.prices.models.get(&record.model) else {
            return Ok(None);
        };
        Ok(Some((
            price.charge_cents(&record.tokens)?,
            price.hold_cents(true)?,
        )))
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
            if !renew(tx, line, &record.model, amount, observed_at)? {
                stop(tx, line, StopReason::Limit)?;
            }
        }
    }
    Ok(())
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
) -> Result<bool, StoreError> {
    let (account_id, key_slot, project_id, task_id) = tx.query_row(
        "SELECT account_id, key_slot, project_id, task_id FROM spending_holds
         WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
        params![line.terminal_id, line.generation, line.id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        },
    )?;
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
    let Some((account, task_minor)) = current_caps(tx, &next)? else {
        return fund_next_response(tx, &next, None);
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
    fund_next_response(
        tx,
        &next,
        Some(&Caps {
            account: &account,
            project: project.as_ref(),
            task: task.as_ref(),
        }),
    )
}

fn current_caps(
    tx: &Transaction<'_>,
    next: &Hold<'_>,
) -> Result<Option<(AccountSpendCap, Option<u64>)>, StoreError> {
    let row = tx
        .query_row(
            "SELECT s.limit_minor, s.period, s.task_limit_minor FROM account_spending s
             JOIN accounts a ON a.id = s.account_id
             WHERE s.account_id = ?1 AND a.removed_at IS NULL AND s.enabled = 1
               AND s.key_slot IS ?2 AND json_extract(a.key_binding, '$.slot') IS ?2",
            params![next.account_id, next.key_slot],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    row.map(|(limit, period, task)| {
        let cap = AccountSpendCap {
            amount_minor: unsigned(limit)?,
            currency: "USD".into(),
            period: serde_json::from_value(serde_json::Value::String(period))?,
        };
        Ok((cap, task.map(unsigned).transpose()?))
    })
    .transpose()
}

fn project_cap(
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
