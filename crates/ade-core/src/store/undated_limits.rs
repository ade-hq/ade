use rusqlite::params;

use super::{
    AccountRecord, Millis, Store, StoreError,
    entities::{optional_json, read_many, read_one, to_json, unsigned},
};
use crate::{
    accounts::{claude_usage, extra_usage::UndatedLimitWait as AccountWait, limits},
    claude::CarriedLimit,
    wire::agents::{AccountClient, AdapterState},
};

pub(crate) struct UndatedLimitWait {
    pub(crate) account: String,
    pub(crate) terminal: String,
    pub(crate) project: String,
    pub(crate) role: String,
    pub(crate) since: Millis,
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
        #[cfg(test)]
        {
            use crate::wire::accounts::parse_limit_timestamp;

            let row = self.account(&account.account_id)?;
            let reading = row.as_ref().and_then(|row| row.account.limits.as_ref());
            let known_reset =
                reading.and_then(|reading| limits::Policy::default().closed_until(reading));
            let read_at = reading.and_then(|reading| parse_limit_timestamp(&reading.read_at));
            let asked_at = self.limits_asked_at(&account.account_id)?;
            let marked_reset = self.recovery_mark(terminal, generation)?.resets_at;
            let since = limit.as_ref().map(|limit| limit.since);
            let carried_reset = limit.as_ref().and_then(|limit| limit.resets_at);
            let undated_limit = limit
                .as_ref()
                .is_some_and(|limit| limit.resets_at.is_none());
            eprintln!(
                "ADE996 standing terminal={terminal} generation={generation} at={} undated_limit={undated_limit} known_reset={known_reset:?} marked_reset={marked_reset:?} carried_reset={carried_reset:?} since={since:?} state_since={} read_at={read_at:?} asked_at={asked_at:?}",
                crate::supervisor::now(),
                state.binding.state_since,
            );
        }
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
                });
            }
        }
        waits.sort_by(|a, b| (a.since, &a.terminal).cmp(&(b.since, &b.terminal)));
        Ok(waits)
    }

    /// The first account claim also admits its single handoff notice.
    pub(crate) fn claim_undated_limit_read(
        &self,
        account: &str,
        at: Millis,
        next: Option<Millis>,
    ) -> Result<Option<bool>, StoreError> {
        let wait = self.undated_limit_handoff(account)?;
        if wait.as_ref().is_some_and(|wait| match (wait.due_at, next) {
            (None, None) => true,
            (Some(due), Some(_)) => due > at,
            _ => false,
        }) {
            return Ok(None);
        }
        self.connection.execute(
            "UPDATE accounts SET extra_charge_evidence =
                json_set(COALESCE(extra_charge_evidence, '{}'), '$.undated_limit_wait', json(?2))
             WHERE id = ?1",
            params![account, to_json(&AccountWait { due_at: next })?],
        )?;
        Ok(Some(wait.is_none()))
    }

    pub(crate) fn undated_limit_due(&self, account: &str) -> Result<Option<Millis>, StoreError> {
        Ok(self
            .undated_limit_handoff(account)?
            .and_then(|wait| wait.due_at))
    }

    pub(crate) fn undated_limit_handed_off(&self, account: &str) -> Result<bool, StoreError> {
        Ok(self.undated_limit_handoff(account)?.is_some())
    }

    fn undated_limit_handoff(&self, account: &str) -> Result<Option<AccountWait>, StoreError> {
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
