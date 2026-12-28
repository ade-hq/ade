use rusqlite::params;

use super::{
    AccountRecord, Millis, Store, StoreError,
    entities::{optional_json, read_many, read_one, to_json, unsigned},
};
use crate::{
    accounts::{
        claude_usage,
        extra_usage::{UndatedLimitWait as AccountWait, UndatedMove, UndatedStop},
        limits,
    },
    claude::CarriedLimit,
    wire::agents::{AccountClient, AdapterState, RecoveryCause},
};

pub(crate) const UNDATED_LIMIT_HANDOFF_MS: Millis = 30 * 60_000;

#[derive(Clone)]
pub(crate) struct UndatedLimitWait {
    pub(crate) account: String,
    pub(crate) terminal: String,
    pub(crate) project: String,
    pub(crate) role: String,
    pub(crate) since: Millis,
    pub(crate) generation: u64,
}

impl UndatedLimitWait {
    pub(crate) fn stop(&self) -> UndatedStop {
        UndatedStop {
            generation: self.generation,
            since: self.since,
        }
    }
}

impl AccountRecord {
    /// Unknown billing keeps the hold. Accounts known to pay by use do not.
    pub(crate) fn keeps_undated_limit(&self) -> bool {
        !self.account.has_no_plan()
    }

    pub(crate) fn reads_undated_limits(&self) -> bool {
        let client = self.account.client;
        self.keeps_undated_limit()
            && client.definition().capabilities.limit_probe.is_some()
            && (client != AccountClient::ClaudeCode
                || !claude_usage::not_asked(self)
                    && limits::claude_probe_unavailable(self).is_none())
    }
}

impl Store {
    pub(crate) fn limit_reset_recovery_on(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self
            .recovery_policy(role)?
            .is_some_and(|policy| policy.switch(RecoveryCause::Reset)))
    }

    /// Only an ended Claude generation whose own turn was cut needs this consent.
    pub(crate) fn ended_undated_cut_with_recovery_off(
        &self,
        terminal: &str,
        generation: u64,
        since: Millis,
        role: &str,
    ) -> Result<bool, StoreError> {
        Ok(!self.limit_reset_recovery_on(role)?
            && self
                .claude_generation(terminal, generation)?
                .is_some_and(|source| source.ended_at_undated_cut == Some(since)))
    }

    pub(crate) fn undated_limit(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<(String, CarriedLimit)>, StoreError> {
        let Some(state) = self
            .claude_generation(terminal, generation)?
            .filter(|state| {
                state.binding.session.id.is_some()
                    && (state.binding.state == AdapterState::AtLimit
                        || state.ended_in == Some(AdapterState::AtLimit)
                        || (!matches!(
                            state.binding.state,
                            AdapterState::Running | AdapterState::WaitingApproval
                        ) && state.unfinished_undated_carry().is_some()))
            })
        else {
            return Ok(None);
        };
        let Some(account) = self.claude_account(terminal, generation)? else {
            return Ok(None);
        };
        let limit = self.limit_left_by_session(
            terminal,
            generation + 1,
            &state.binding.session,
            Some(&account.account_id),
        )?;
        Ok(limit
            .filter(|limit| limit.resets_at.is_none())
            .map(|limit| (account.account_id, limit)))
    }

    pub(crate) fn undated_limit_candidates(
        &self,
        account: Option<&str>,
    ) -> Result<Vec<(String, u64, String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.id, t.generation, t.project_id, r.id
             FROM terminals t
             JOIN roles r ON r.id = t.role_id
             JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.closed_at IS NULL AND t.project_id IS NOT NULL AND r.removed_at IS NULL
               AND json_type(g.launch, '$.account_id') = 'text'
               AND (?1 IS NULL OR json_extract(g.launch, '$.account_id') = ?1)
               AND (json_extract(g.launch, '$.adapter.binding.state') = 'at_limit'
                    OR json_extract(g.launch, '$.adapter.ended_in') = 'at_limit'
                    OR (json_extract(g.launch, '$.adapter.binding.state') NOT IN ('running', 'waiting_approval')
                        AND json_type(g.launch, '$.adapter.carried_limit') = 'object'
                        AND json_type(g.launch, '$.adapter.carried_limit.resets_at') = 'null'))",
            [account],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    unsigned(row.get(1)?)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
    }

    /// The terminal's current generation can still stand at its own limit or carry an earlier one.
    pub(crate) fn undated_limit_waits(&self) -> Result<Vec<UndatedLimitWait>, StoreError> {
        let mut waits = Vec::new();
        for (terminal, generation, project, role) in self.undated_limit_candidates(None)? {
            if let Some((account, limit)) = self.undated_limit(&terminal, generation)? {
                waits.push(UndatedLimitWait {
                    account,
                    terminal,
                    project,
                    role,
                    since: limit.since,
                    generation: limit.generation,
                });
            }
        }
        waits.sort_by(|a, b| (a.since, &a.terminal).cmp(&(b.since, &b.terminal)));
        Ok(waits)
    }

    /// Claim the ordinary notice before the account handoff can count this stop.
    pub(crate) fn claim_immediate_undated_notice(
        &self,
        account: &str,
        terminal: &str,
        limit: &CarriedLimit,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let mut wait = self
            .undated_limit_account_wait(account)?
            .unwrap_or_default();
        let stop = (limit.generation, limit.since);
        if wait.told.get(terminal) == Some(&stop) {
            return Ok(false);
        }
        wait.told.insert(terminal.to_owned(), stop);
        // Another agent on the same account joins the notice the person already got in
        // this handoff interval. It still has its own row and is covered at handoff.
        let send = !wait.immediate_notice.as_ref().is_some_and(|(first, sent)| {
            first != terminal && *sent <= at && at - sent < UNDATED_LIMIT_HANDOFF_MS
        });
        if send {
            wait.immediate_notice = Some((terminal.to_owned(), at));
        }
        self.write_undated_limit_wait(account, &wait)?;
        Ok(send)
    }

    /// Claim the latest due early slot, even if an earlier slot passed during shutdown.
    pub(crate) fn claim_early_undated_read(
        &self,
        account: &str,
        stop: Millis,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let Some(slot) = [15, 5, 1, 0]
            .into_iter()
            .map(|minutes| stop.saturating_add(minutes * 60_000))
            .find(|due| *due <= at)
        else {
            return Ok(false);
        };
        let mut wait = self
            .undated_limit_account_wait(account)?
            .unwrap_or_default();
        if wait.early_through.is_some_and(|claimed| claimed >= slot) {
            return Ok(false);
        }
        wait.early_through = Some(slot);
        self.write_undated_limit_wait(account, &wait)?;
        Ok(true)
    }

    pub(crate) fn claim_undated_move(
        &self,
        stop: &UndatedLimitWait,
        at: Millis,
        reader_cooling: bool,
    ) -> Result<Option<(UndatedMove, bool)>, StoreError> {
        let mut wait = self
            .undated_limit_account_wait(&stop.account)?
            .unwrap_or_default();
        let prior = wait
            .moves
            .get(&stop.terminal)
            .filter(|one| one.stop == stop.stop());
        #[cfg(test)]
        if std::env::var_os("ADE_1061_TRACE").is_some() {
            eprintln!(
                "undated move claim generation={} since={} at={at} prior_due={:?} reader_cooling={reader_cooling}",
                stop.generation,
                stop.since,
                prior.map(|one| (one.next_at, one.by_target_reset))
            );
        }
        if prior.is_some_and(|one| one.next_at > at || (one.by_target_reset && reader_cooling)) {
            return Ok(None);
        }
        let attempt = UndatedMove {
            stop: stop.stop(),
            next_at: at.saturating_add(UNDATED_LIMIT_HANDOFF_MS),
            by_target_reset: false,
            billing: prior.map(|one| one.billing.clone()).unwrap_or_default(),
        };
        let by_target_reset = prior.is_some_and(|one| one.by_target_reset);
        wait.moves.insert(stop.terminal.clone(), attempt.clone());
        self.write_undated_limit_wait(&stop.account, &wait)?;
        Ok(Some((attempt, by_target_reset)))
    }

    pub(crate) fn settle_undated_move(
        &self,
        stop: &UndatedLimitWait,
        claim: &UndatedMove,
        next: UndatedMove,
    ) -> Result<(), StoreError> {
        if let Some(mut wait) = self.undated_limit_account_wait(&stop.account)?
            && wait.moves.get(&stop.terminal) == Some(claim)
        {
            wait.moves.insert(stop.terminal.clone(), next);
            self.write_undated_limit_wait(&stop.account, &wait)?;
        }
        Ok(())
    }

    /// The first account claim also admits its single handoff notice.
    pub(crate) fn claim_undated_limit_read(
        &self,
        account: &str,
        at: Millis,
        next: Option<Millis>,
    ) -> Result<Option<bool>, StoreError> {
        let mut wait = self
            .undated_limit_account_wait(account)?
            .unwrap_or_default();
        if wait.handed_off
            && match (wait.due_at, next) {
                (None, None) => true,
                (Some(due), Some(_)) => due > at,
                _ => false,
            }
        {
            return Ok(None);
        }
        let notify = !wait.handed_off;
        wait.due_at = next;
        wait.handed_off = true;
        self.write_undated_limit_wait(account, &wait)?;
        Ok(Some(notify))
    }

    /// Record the stops the account notice covers, and return those not already told.
    pub(crate) fn undated_handoff_recipients<'wait>(
        &self,
        account: &str,
        waiting: &'wait [UndatedLimitWait],
    ) -> Result<Vec<&'wait UndatedLimitWait>, StoreError> {
        let Some(mut wait) = self.undated_limit_account_wait(account)? else {
            return Ok(Vec::new());
        };
        let mut untold = Vec::new();
        for stop in waiting {
            let key = (stop.generation, stop.since);
            if wait.told.insert(stop.terminal.clone(), key) != Some(key) {
                untold.push(stop);
            }
        }
        self.write_undated_limit_wait(account, &wait)?;
        Ok(untold)
    }

    fn write_undated_limit_wait(
        &self,
        account: &str,
        wait: &AccountWait,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE accounts SET extra_charge_evidence =
                json_set(COALESCE(extra_charge_evidence, '{}'), '$.undated_limit_wait', json(?2))
             WHERE id = ?1",
            params![account, to_json(wait)?],
        )?;
        Ok(())
    }

    pub(crate) fn undated_limit_due(&self, account: &str) -> Result<Option<Millis>, StoreError> {
        Ok(self
            .undated_limit_account_wait(account)?
            .and_then(|wait| wait.due_at))
    }

    pub(crate) fn undated_limit_handed_off(&self, account: &str) -> Result<bool, StoreError> {
        Ok(self
            .undated_limit_account_wait(account)?
            .is_some_and(|wait| wait.handed_off))
    }

    fn undated_limit_account_wait(&self, account: &str) -> Result<Option<AccountWait>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT json_extract(extra_charge_evidence, '$.undated_limit_wait') AS wait
             FROM accounts WHERE id = ?1",
            [account],
            |row| optional_json(row, "wait"),
        )?
        .flatten())
    }

    pub(crate) fn undated_limit_accounts(&self) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id FROM accounts WHERE json_type(extra_charge_evidence, '$.undated_limit_wait') = 'object'",
            [],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn clear_undated_limit_account(&self, account: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE accounts SET extra_charge_evidence = json_remove(extra_charge_evidence, '$.undated_limit_wait') WHERE id = ?1",
            [account],
        )?;
        Ok(())
    }
}
