use std::collections::{HashMap, HashSet};

use rusqlite::params;
use uuid::Uuid;

use super::{
    AccountRecord, Millis, Store, StoreError,
    entities::{optional_json, read_many, read_one, to_json, unsigned},
};
use crate::{
    accounts::{claude_usage, extra_usage::UndatedLimitWait as AccountWait, limits},
    agents::codex_binding::own_turn_ended_at,
    claude::CarriedLimit,
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AccountClient, AdapterState},
    },
};

pub(crate) const UNDATED_LIMIT_HANDOFF_MS: Millis = 30 * 60_000;

const DAY_MS: Millis = 24 * 60 * 60 * 1000;
const LONGEST_WINDOW_MS: Millis = 31 * DAY_MS;

/// How long a stop without a named reset counts, from the stop itself: the longest window that the
/// client's plans name. A client that names none gets a month.
const fn undated_stop_ms(client: AccountClient) -> Millis {
    match client {
        AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::Antigravity => 7 * DAY_MS,
        AccountClient::QwenCode | AccountClient::OpenCode2 => LONGEST_WINDOW_MS,
    }
}

pub(crate) struct UndatedLimitWait {
    pub(crate) account: String,
    pub(crate) terminal: String,
    pub(crate) project: String,
    pub(crate) role: String,
    pub(crate) since: Millis,
    pub(crate) generation: u64,
    pub(crate) restarted: bool,
}

/// The newest stop at a limit on an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NewestStop {
    /// What an answer has to follow. It moves once the client has exited, so it names no stop.
    pub(crate) since: Millis,
    terminal: Uuid,
    generation: u64,
    /// When adehq saw this limit. Another stop of the same generation gives another time.
    seen_at: Millis,
    /// When the turn ended that ran into it, as Codex recorded it.
    turn: Option<Millis>,
    pub(crate) resets_at: Option<Millis>,
}

impl NewestStop {
    pub(crate) fn is_of(self, terminal: &str) -> bool {
        Uuid::parse_str(terminal).is_ok_and(|terminal| terminal == self.terminal)
    }

    /// Whether this is the stop that was `shown`, whatever has become of its client since.
    pub(crate) fn same_as(self, shown: Self) -> bool {
        self.terminal == shown.terminal
            && self.generation == shown.generation
            && self.seen_at == shown.seen_at
            && self.resets_at == shown.resets_at
            && match (shown.turn, self.turn) {
                (Some(shown), Some(turn)) => shown == turn,
                // The record can be read only as the client exits.
                (None, Some(turn)) => turn <= shown.seen_at,
                (_, None) => true,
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
        if self.recovery_mark(terminal, generation)?.stop.as_deref() == Some("stopped") {
            return Ok(None);
        }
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

    /// The newest stop at a limit on the account that still stands, by whichever agent and with or
    /// without a named reset. Room asked for at `room_at` ends those of the generations that ended
    /// before it. A named reset ends its stop, and one without it counts for `undated_stop_ms`.
    pub(crate) fn newest_limit_stop(
        &self,
        account: &str,
        room_at: Option<Millis>,
        at: Millis,
    ) -> Result<Option<NewestStop>, StoreError> {
        let oldest = at - LONGEST_WINDOW_MS;
        let from = room_at.map_or(oldest, |room| room.max(oldest));
        let generations = read_many(
            &self.connection,
            "SELECT terminal_id, n FROM generations
             WHERE json_extract(launch, '$.account_id') = ?1
               AND json_type(launch, '$.adapter') = 'object'
               AND (ended_at IS NULL OR ended_at >= ?2)
             ORDER BY terminal_id, n DESC",
            params![account, from],
            |row| Ok((row.get::<_, String>(0)?, unsigned(row.get(1)?)?)),
        )?;
        let mut stops = Vec::new();
        let mut sessions = HashSet::new();
        // When a turn of the session last ended well on this account, in whichever tab.
        let mut went_well: HashMap<String, Millis> = HashMap::new();
        for (terminal, generation) in generations {
            let Some(state) = self.claude_generation(&terminal, generation)? else {
                continue;
            };
            let Some(session) = state.binding.session.id.clone() else {
                continue;
            };
            if let Some(done) = state.ended_well_at() {
                let last = went_well.entry(session.clone()).or_insert(done);
                *last = done.max(*last);
            }
            // A later generation of the same session in this tab says whether its stop still
            // stands. Another tab has only its own generations to say so.
            if !sessions.insert((terminal.clone(), session.clone())) {
                continue;
            }
            let limit = self
                .limit_before_press(
                    &terminal,
                    generation + 1,
                    &state.binding.session,
                    Some(account),
                )?
                .filter(|limit| limit.resets_at.is_none_or(|reset| reset > at));
            let Some(limit) = limit else {
                continue;
            };
            let stop = self.limit_stop(&terminal, &limit)?;
            #[cfg(test)]
            if crate::probe_1108::account(account) {
                crate::probe_1108::event(
                    "store.stop_candidate",
                    format_args!(
                        "account={account} room_at={room_at:?} scan_from={from} stop={stop:?}"
                    ),
                );
            }
            if limit.resets_at.or(stop.resets_at).is_none()
                && at - self.limit_began_at(&terminal, &stop)?
                    > undated_stop_ms(state.binding.client)
            {
                continue;
            }
            stops.push((session, stop));
        }
        let mut newest: Option<NewestStop> = None;
        for (session, stop) in stops {
            if went_well
                .get(&session)
                .is_some_and(|done| *done > stop.seen_at)
            {
                continue;
            }
            let since = newest.map_or(stop.since, |newest| newest.since.max(stop.since));
            let key = |stop: &NewestStop| (stop.seen_at, stop.terminal);
            let last = newest
                .filter(|newest| key(newest) > key(&stop))
                .unwrap_or(stop);
            newest = Some(NewestStop { since, ..last });
        }
        Ok(newest)
    }

    /// The generation that came to the limit says which stop it is, the same before and after its
    /// client has exited and in a session that was resumed at it.
    fn limit_stop(&self, terminal: &str, limit: &CarriedLimit) -> Result<NewestStop, StoreError> {
        let generation = limit.generation;
        let state = self
            .claude_generation(terminal, generation)?
            .ok_or(StoreError::InvalidData("limit of an unknown generation"))?;
        let stands = state.binding.state == AdapterState::AtLimit;
        let left = state.left_limit().filter(|left| left.since == limit.since);
        let (seen_at, resets_at) = if let Some(left) = left {
            let reset = match left.resets_at {
                None => self.reset_of_stop(terminal, &state, left.since)?,
                reset => reset,
            };
            (Some(left.since), reset)
        } else if stands {
            (
                parse_limit_timestamp(&state.binding.state_since),
                self.limit_at_end(terminal, &state)?.flatten(),
            )
        } else {
            (
                state.ended_at_limit_since,
                self.recovery_mark(terminal, generation)?.resets_at,
            )
        };
        Ok(NewestStop {
            since: limit.since,
            terminal: Uuid::parse_str(terminal)
                .map_err(|_| StoreError::InvalidData("terminal id"))?,
            generation,
            seen_at: seen_at.unwrap_or(limit.since),
            // The end of the turn after a stop that the agent has left says nothing of it.
            turn: (state.binding.client == AccountClient::Codex && left.is_none())
                .then(|| own_turn_ended_at(&state))
                .flatten(),
            resets_at,
        })
    }

    /// When the agent came to this limit. A person's Stop and the next start give a limit that still
    /// stands a new waiting time (`prepare_claude_launch`), and that makes the stop itself no younger.
    fn limit_began_at(&self, terminal: &str, stop: &NewestStop) -> Result<Millis, StoreError> {
        let mut began = stop.seen_at;
        let mut turn = stop.turn;
        let mut generation = stop.generation;
        while let Some(state) = self.claude_generation(terminal, generation)?
            && let Some(taken) = state
                .carried_limit
                .as_ref()
                .filter(|one| one.since == began)
        {
            generation = taken.generation.min(generation - 1);
            let Some(before) = self.claude_generation(terminal, generation)? else {
                break;
            };
            began = before.ended_at_limit_since.unwrap_or(began);
            turn = own_turn_ended_at(&before)
                .filter(|_| before.binding.client == AccountClient::Codex);
        }
        Ok(turn.map_or(began, |turn| turn.min(began)))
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
                    restarted: limit.by_person,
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
        at: Millis,
        first_handoff: bool,
    ) -> Result<Vec<&'wait UndatedLimitWait>, StoreError> {
        let Some(mut wait) = self.undated_limit_account_wait(account)? else {
            return Ok(Vec::new());
        };
        let mut untold = Vec::new();
        for stop in waiting {
            if stop.restarted {
                if at.saturating_sub(stop.since) < UNDATED_LIMIT_HANDOFF_MS {
                    continue;
                }
            } else if !first_handoff {
                continue;
            }
            let key = (stop.generation, stop.since);
            if wait.told.insert(stop.terminal.clone(), key) != Some(key) {
                untold.push(stop);
            }
        }
        if !untold.is_empty() {
            self.write_undated_limit_wait(account, &wait)?;
        }
        Ok(untold)
    }

    pub(crate) fn undated_stop_handed_off(
        &self,
        account: &str,
        terminal: &str,
        limit: &CarriedLimit,
    ) -> Result<bool, StoreError> {
        Ok(self
            .undated_limit_account_wait(account)?
            .is_some_and(|wait| {
                wait.handed_off
                    && (!limit.by_person
                        || wait.told.get(terminal) == Some(&(limit.generation, limit.since)))
            }))
    }

    pub(crate) fn clear_undated_handoff_if_idle(&self, account: &str) -> Result<(), StoreError> {
        if self.undated_limit_account_wait(account)?.is_none() {
            return Ok(());
        }
        for (terminal, generation, _, _) in self.undated_limit_candidates(Some(account))? {
            if self.undated_limit(&terminal, generation)?.is_some() {
                return Ok(());
            }
        }
        self.clear_undated_limit_account(account)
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
