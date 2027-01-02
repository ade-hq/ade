use super::{
    Caps, Hold, ResponseCharge, Store, StoreError, mark_unresolved, params,
    reader::{StopReason, current_caps, project_cap},
    reserve, settle_gateway_attempt,
};
use crate::{store::Millis, wire::accounts::AccountSpendCap};
use rusqlite::{Transaction, TransactionBehavior};

pub(crate) enum Rejected {
    Off,
    Replaced,
    Restored,
    Stopped,
    Limit,
    Held,
    TooSmall,
}

impl Store {
    pub(crate) fn gateway_may_count(
        &mut self,
        hold: &Hold<'_>,
        client: &str,
    ) -> Result<Option<Rejected>, StoreError> {
        let tx = self.connection.transaction()?;
        let rejection = terms(&tx, hold, client)?.err();
        tx.commit()?;
        Ok(rejection)
    }

    pub(crate) fn reserve_gateway(
        &mut self,
        hold: &Hold<'_>,
        client: &str,
    ) -> Result<Option<Rejected>, StoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (account, task_limit) = match terms(&tx, hold, client)? {
            Ok(terms) => terms,
            Err(rejection) => return Ok(Some(rejection)),
        };
        let project = hold
            .project_id
            .map(|project| project_cap(&tx, project, hold.account_id))
            .transpose()?
            .flatten();
        let task = task_limit
            .filter(|_| hold.task_id.is_some())
            .map(|amount_minor| AccountSpendCap {
                amount_minor,
                period: account.period,
                currency: account.currency.clone(),
            });
        let caps = Caps {
            account: &account,
            project: project.as_ref(),
            task: task.as_ref(),
        };
        if let Some(refused) = reserve(&tx, hold, &caps)? {
            return Ok(Some(match refused.reason {
                super::Block::Limit => Rejected::Limit,
                super::Block::Held => Rejected::Held,
                super::Block::TooSmall => Rejected::TooSmall,
            }));
        }
        // The closing generation's normal unfinished-response scan also sees
        // gateway attempts. Its transcript reader uses different line ids.
        tx.execute(
            "UPDATE spending_holds SET unfinished_id = line_id, unfinished_tokens = '{}'
             WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
            params![hold.line.terminal_id, hold.line.generation, hold.line.id],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// For an attempt that cannot have cost anything: it never reached the vendor, or the vendor
    /// refused it before any answer and bills no such refusal.
    pub(crate) fn release_unbilled_gateway(
        &mut self,
        line: super::Line<'_>,
    ) -> Result<(), StoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM spending_holds
             WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
            params![line.terminal_id, line.generation, line.id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn finish_gateway(
        &mut self,
        hold: &Hold<'_>,
        client: &str,
        amount: Option<u64>,
        outside_bound: bool,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut stopped = outside_bound;
        if let Some(amount_minor) = amount {
            let charge = ResponseCharge {
                client,
                session_id: hold.line.terminal_id,
                record_id: hold.line.id,
                amount_minor,
                at,
            };
            tx.execute(
                "INSERT INTO usage_records (client, session_id, record_id, counted_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                params![charge.client, charge.session_id, charge.record_id, at],
            )?;
            stopped |= settle_gateway_attempt(&tx, hold.line, &charge)?
                .is_some_and(|held| amount_minor > held);
        } else {
            mark_unresolved(&tx, hold.line, at)?;
        }
        if stopped {
            tx.execute(
                "UPDATE spending_holds SET price_bound_failed = 1
                 WHERE terminal_id = ?1 AND generation = ?2 AND line_id = ?3",
                params![hold.line.terminal_id, hold.line.generation, hold.line.id],
            )?;
        }
        tx.commit()?;
        Ok(stopped)
    }
}

type Terms = Result<(AccountSpendCap, Option<u64>), Rejected>;

fn terms(tx: &Transaction<'_>, hold: &Hold<'_>, client: &str) -> Result<Terms, StoreError> {
    let linked: bool = tx.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM accounts WHERE id = ?1 AND client = ?2 AND kind = 'api_key'
             AND key_binding IS NOT NULL AND removed_at IS NULL
             AND NOT EXISTS (
               SELECT 1 FROM generations WHERE terminal_id = ?3 AND n = ?4
                 AND json_extract(launch, '$.spending_profile') IS NOT NULL
                 AND json_extract(launch, '$.spending_gateway') IS NOT 1
             )
         )",
        params![
            hold.account_id,
            client,
            hold.line.terminal_id,
            hold.line.generation
        ],
        |row| row.get(0),
    )?;
    if !linked || hold.key_slot.is_none() {
        return Ok(Err(Rejected::Off));
    }
    let terms = match current_caps(tx, hold)? {
        Ok(terms) => terms,
        Err(reason) => {
            return Ok(Err(match reason {
                StopReason::Restored => Rejected::Restored,
                StopReason::Replaced => Rejected::Replaced,
                _ => Rejected::Off,
            }));
        }
    };
    let stopped: bool = tx.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM spending_holds h JOIN accounts a ON a.id = h.account_id
           WHERE a.client = ?1 AND h.model = ?2 AND h.price_bound_failed = 1
         )",
        params![client, hold.model],
        |row| row.get(0),
    )?;
    Ok(if stopped {
        Err(Rejected::Stopped)
    } else {
        Ok(terms)
    })
}
