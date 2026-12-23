//! The core's look at the roles that stand at their limit (docs/contracts/recovery.md, a role
//! that stands at its limit). Every such role is looked at, whatever its recovery switches say;
//! the switch decides only whether a dialogue gets the line.

use serde_json::json;
use uuid::Uuid;

use super::{
    Manager, Result, Running, Store, StoreError, lifecycle::SharedStore, store_failure,
    terminal as terminal_row,
};
use crate::{
    accounts::{gate, moves::metered_refusal},
    agents::{
        continuation::{self, leaves_standing},
        managed::{GoOn, conflict},
        standing::{Line, Outcome, Standing},
        waits::{Reset, limit_reset_id},
    },
    ipc::{error, not_found},
    notifications::Language,
    pick::Hold,
    store::{Change, HistoryRow, RecoveryWrite},
    supervisor::{Service, duty, now},
    wire::{
        accounts::{ResolveArgs, parse_limit_timestamp},
        agents::{
            AccountClient, AdapterState, AdapterVerification, RecoveryCause, RecoveryHistoryKind,
            RecoverySource,
        },
        common::{CoreState, ErrorCode},
    },
};

/// How long a restarted session may take to prove itself before its line is judged.
const PROOF_BOUND: i64 = 600_000;

/// A running role whose client is in `at_limit`.
struct AtLimit {
    terminal: String,
    generation: u64,
    since: i64,
    account: String,
    /// A move or a handover has it now.
    busy: bool,
    /// It writes in adehq's dialogue.
    dialogue: bool,
    submissions: u64,
}

fn put(store: &mut Store, row: HistoryRow) -> std::result::Result<(), StoreError> {
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: None,
        history: &[row],
        mail: None,
    })])
}

impl Manager {
    fn at_limit(&self, store: &Store) -> std::result::Result<Vec<AtLimit>, StoreError> {
        let mut found = Vec::new();
        for session in self.all() {
            let Some(process) = session.running() else {
                continue;
            };
            let Some(adapter) = store.claude_generation(&session.id, process.generation)? else {
                continue;
            };
            let binding = &adapter.binding;
            if binding.state == AdapterState::AtLimit
                && let Some(since) = parse_limit_timestamp(&binding.state_since)
                && let Some(account) = store.claude_account(&session.id, process.generation)?
            {
                let busy = session.moving().is_some()
                    || process.writer.handover_held()
                    || store.unfinished_handover(&binding.role_id)?.is_some();
                found.push(AtLimit {
                    terminal: session.id.clone(),
                    generation: process.generation,
                    since,
                    account: account.account_id,
                    busy,
                    dialogue: super::managed::writes_in_dialogue(&adapter),
                    submissions: process.writer.owner_input().submissions,
                });
            }
        }
        Ok(found)
    }

    /// One pass over the standing roles: called every second, and a pass that still waits for a
    /// vendor skips it.
    pub(crate) fn look_at_limits(&self, service: &Service) {
        let Ok(_turn) = self.standing.looking.try_lock() else {
            return;
        };
        if service.status_data().core.state != CoreState::Ready || self.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        self.follow_lines(service, &store);
        let found = self.at_limit(&store.lock().expect("store poisoned"));
        let Ok(found) = found else {
            service.trace("recovery.limit_look_failed");
            return;
        };
        self.standing
            .roles
            .lock()
            .expect("standing roles poisoned")
            .retain(|terminal, one| {
                found.iter().any(|role| {
                    role.terminal == *terminal
                        && role.generation == one.generation
                        && role.since == one.since
                })
            });
        for role in &found {
            if self.look_at_limit(service, &store, role).is_err() {
                service.trace("recovery.limit_look_failed");
            }
        }
        #[cfg(test)]
        self.standing
            .looks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn look_at_limit(&self, service: &Service, store: &SharedStore, role: &AtLimit) -> Result<()> {
        let (reading, held) = {
            let store = store.lock().expect("store poisoned");
            let reading = store
                .account(&role.account)
                .map_err(store_failure)?
                .and_then(|account| account.account.limits);
            let hold = Hold::on(&store, &role.account, now()).map_err(store_failure)?;
            (reading, hold.is_some())
        };
        let (read, proved, stands, undecided) = self.with_standing(role, |one| {
            let at = now();
            let before = one.proved();
            let read = one.look(reading.as_ref(), at);
            let stands = one.still_stands(role.busy, at);
            (read, !before && one.proved(), stands, one.undecided(held))
        });
        if proved {
            service.trace("recovery.limit_reset_proved");
        }
        if stands {
            service.trace("recovery.stands_after_reset");
        }
        if let Some(reset) = undecided {
            let outcome = if role.dialogue {
                self.tell(service, store, role, reset)?
            } else {
                // Nothing is typed into a terminal.
                Some(Outcome::Waits)
            };
            if outcome.is_some() {
                self.with_standing(role, |one| {
                    one.outcome = outcome;
                    one.submissions = role.submissions;
                });
                self.wait_changed(&role.terminal, role.generation);
            }
        }
        if read {
            // Without the lock: a vendor may take seconds, and the tab reads this state.
            let _ = service.read_limits_beside_session(&role.account);
            let interval = service.accounts.limits.min_interval_ms;
            self.with_standing(role, |one| one.asked(now(), interval));
        }
        Ok(())
    }

    fn with_standing<T>(&self, role: &AtLimit, act: impl FnOnce(&mut Standing) -> T) -> T {
        let mut roles = self.standing.roles.lock().expect("standing roles poisoned");
        act(roles
            .entry(role.terminal.clone())
            .or_insert_with(|| Standing::new(role.generation, role.since)))
    }

    /// Gives a dialogue that stands after the reset the line, where the person allowed that.
    /// `None` while something else has the dialogue, or its transport is not ready yet.
    fn tell(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AtLimit,
        (resets_at, stands_at): (i64, i64),
    ) -> Result<Option<Outcome>> {
        let offline = || conflict("managed_dialogue_offline");
        let session = self.get(&role.terminal).ok_or_else(offline)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session
            .running()
            .filter(|process| process.generation == role.generation)
            .ok_or_else(offline)?;
        // The store before the transport, as everywhere else.
        let mut guard = store.lock().expect("store poisoned");
        let adapter = guard
            .claude_generation(&role.terminal, role.generation)
            .map_err(store_failure)?
            .ok_or_else(offline)?;
        let binding = &adapter.binding;
        if binding.state != AdapterState::AtLimit
            || parse_limit_timestamp(&binding.state_since) != Some(role.since)
        {
            // A turn began after this pass had read the state.
            return Ok(None);
        }
        let project = guard
            .terminal(&role.terminal)
            .map_err(store_failure)?
            .and_then(|row| row.project_id)
            .ok_or_else(offline)?;
        let allowed = guard
            .recovery_policy(&binding.role_id)
            .map_err(store_failure)?
            .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset));
        let told = guard.told_reset(&binding.role_id).map_err(store_failure)?;
        let kept = if !allowed {
            Some("policy")
        } else if told.is_some_and(|told| told >= resets_at) {
            Some("already_sent")
        } else if binding.session.verification != AdapterVerification::Verified
            || service
                .refuses_line(
                    &guard,
                    ResolveArgs {
                        account_id: Some(role.account.clone()),
                        client: binding.client,
                        role_id: Some(binding.role_id.clone()),
                        project_id: Some(project.clone()),
                    },
                )
                .map_err(store_failure)?
        {
            Some("account")
        } else {
            None
        };
        let held = kept == Some("account")
            && Hold::on(&guard, &role.account, now())
                .map_err(store_failure)?
                .is_some();
        if kept == Some("account") && !held {
            let reading = guard
                .account(&role.account)
                .map_err(store_failure)?
                .and_then(|account| account.account.limits);
            if self.with_standing(role, |one| one.starts_over(reading.as_ref(), now())) {
                self.wait_changed(&role.terminal, role.generation);
                return Ok(None);
            }
        }
        let at = now();
        let row = |reason: &str, turn: Option<Uuid>| HistoryRow {
            role_id: binding.role_id.clone(),
            project_id: project.clone(),
            episode_id: None,
            at,
            kind: RecoveryHistoryKind::Continuation,
            source: RecoverySource::Core,
            cause: Some(RecoveryCause::Reset),
            from_generation: Some(role.generation),
            to_generation: Some(role.generation),
            account_id: Some(role.account.clone()),
            reason: Some(reason.into()),
            due_at: Some(resets_at),
            op_id: turn.map(|turn| turn.to_string()),
        };
        let turn = Uuid::now_v7();
        let sent = row("sent", Some(turn));
        let text = continuation::line(RecoveryCause::Reset, Language::chosen(service));
        let taken = process.writer.handover_held() || session.moving().is_some();
        let step = process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_mut()
            .ok_or_else(offline)?
            .go_on_with(turn, &text, (taken, false), kept, || {
                // Before the turn is saved: a core that stops in between leaves a row whose turn
                // the queue does not have, so the line was never sent.
                put(&mut guard, sent.clone()).map_err(store_failure)
            })?;
        let until = service.recovery.confirm_ms;
        let kept = match step {
            GoOn::Submitted | GoOn::Received => {
                self.standing.follow(Line {
                    terminal: role.terminal.clone(),
                    turn: Some(turn),
                    record: None,
                    sent,
                    until: at.saturating_add(until),
                });
                service.trace("recovery.standing_line");
                None
            }
            GoOn::Kept(reason) if leaves_standing(reason) => Some(reason),
            GoOn::Later if at.saturating_sub(stands_at) >= until => Some("not_ready"),
            // The person's message, a request or a turn has the dialogue.
            GoOn::Kept(_) | GoOn::Later => return Ok(None),
        };
        if let Some(reason) = kept.filter(|_| allowed) {
            put(&mut guard, row(reason, None)).map_err(store_failure)?;
        }
        Ok(Some(match kept {
            Some("account") if held => Outcome::Held,
            Some(_) => Outcome::Waits,
            None => Outcome::Told,
        }))
    }

    /// Writes down what became of each line on its way. A generation that ended leaves that to
    /// the next episode, which looks in the queue and the transcript.
    fn follow_lines(&self, service: &Service, store: &SharedStore) {
        let lines =
            std::mem::take(&mut *self.standing.lines.lock().expect("standing lines poisoned"));
        let mut on_the_way = Vec::new();
        for mut line in lines {
            let generation = line.sent.to_generation;
            let process = self
                .get(&line.terminal)
                .and_then(|session| session.running())
                .filter(|process| Some(process.generation) == generation);
            let Some(process) = process else {
                continue;
            };
            let at = now();
            let received = match line.turn {
                Some(turn) => process
                    .managed
                    .lock()
                    .expect("managed transport poisoned")
                    .as_ref()
                    .is_some_and(|runtime| runtime.received(turn)),
                None => restarted(service, store, &mut line, process.generation, at),
            };
            if !received && at < line.until {
                on_the_way.push(line);
                continue;
            }
            let row = HistoryRow {
                at,
                reason: Some(if received { "delivered" } else { "unconfirmed" }.into()),
                ..line.sent.clone()
            };
            if put(&mut store.lock().expect("store poisoned"), row).is_err() {
                service.trace("recovery.continuation_failed");
                on_the_way.push(line);
                continue;
            }
            service.trace("recovery.continuation");
            if !received
                && let Some(one) = self
                    .standing
                    .roles
                    .lock()
                    .expect("standing roles poisoned")
                    .get_mut(&line.terminal)
                    .filter(|one| Some(one.generation) == generation)
                    .filter(|one| one.outcome == Some(Outcome::Told))
            {
                one.outcome = Some(Outcome::Waits);
            }
            self.wait_changed(&line.terminal, process.generation);
            duty::publish_roles(service, store, [(line.sent.project_id, line.sent.role_id)]);
        }
        self.standing
            .lines
            .lock()
            .expect("standing lines poisoned")
            .extend(on_the_way);
    }
}

/// Whether the line of a restart is in the client's own record. Its wait begins with the proof of
/// the session: a client can stand at a question of its own before that.
fn restarted(
    service: &Service,
    store: &SharedStore,
    line: &mut Line,
    generation: u64,
    at: i64,
) -> bool {
    let adapter = store
        .lock()
        .expect("store poisoned")
        .claude_generation(&line.terminal, generation);
    let Ok(Some(adapter)) = adapter else {
        return false;
    };
    let session = &adapter.binding.session;
    if session.verification == AdapterVerification::Pending
        && at.saturating_sub(line.sent.at) < PROOF_BOUND
    {
        line.until = at.saturating_add(service.recovery.confirm_ms);
    }
    let Some(id) = &session.id else {
        return false;
    };
    if line.record.is_none() {
        line.record = continuation::record(&adapter, id);
    }
    line.record.as_ref().is_some_and(|path| {
        continuation::arrived(
            adapter.binding.client,
            path,
            RecoveryCause::Reset,
            line.sent.at,
        )
    })
}

impl Manager {
    /// Where the core is with the reset of the limit this generation stands at.
    pub(super) fn limit_reset(&self, terminal: &str, process: &Running) -> Option<Reset> {
        let (at, outcome, submissions) = {
            let roles = self.standing.roles.lock().expect("standing roles poisoned");
            let one = roles
                .get(terminal)
                .filter(|one| one.generation == process.generation)?;
            (one.resets_at()?, one.outcome, one.submissions)
        };
        Some(Reset {
            at,
            stands: matches!(outcome, Some(Outcome::Waits | Outcome::Held)),
            written: process.writer.owner_input().submissions > submissions,
        })
    }

    /// Everything that can refuse the restart, asked before the process is stopped: the wait still
    /// holds, and the account may start a turn. Returns the reset.
    pub(super) fn check_go_on(
        &self,
        service: &Service,
        store: &Store,
        (terminal, generation): (&str, u64),
        wait: &str,
        account: Option<&str>,
    ) -> Result<i64> {
        let over = || {
            error(
                ErrorCode::Conflict,
                "The agent no longer waits after its limit",
                false,
                json!({"reason": "wait_over"}),
            )
        };
        let adapter = store
            .claude_generation(terminal, generation)
            .map_err(store_failure)?
            .ok_or_else(over)?;
        let binding = &adapter.binding;
        if super::managed::writes_in_dialogue(&adapter)
            || !matches!(
                binding.client,
                AccountClient::ClaudeCode | AccountClient::Codex
            )
        {
            // A dialogue is written to, and another client cannot take the line.
            return Err(error(
                ErrorCode::Unsupported,
                "This agent cannot be restarted with a message",
                false,
                json!({"what": "agent.relaunch.go_on"}),
            ));
        }
        let since = parse_limit_timestamp(&binding.state_since).ok_or_else(over)?;
        let reset = self
            .asked(terminal, generation)
            .reset
            .filter(|reset| reset.stands && !reset.written)
            .filter(|_| binding.state == AdapterState::AtLimit)
            .filter(|_| wait == limit_reset_id(generation, since))
            .ok_or_else(over)?;
        if let Some(account) = account {
            gate::refuse_held(store, account)?;
            let record = store
                .account(account)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", account))?;
            service.require_account_home(&record)?;
            if let Some(refusal) = metered_refusal(&record) {
                return Err(refusal);
            }
            let project = terminal_row(store, terminal)?.project_id;
            if let Some(refusal) = gate::start_refusal(
                store,
                &record,
                project.as_deref(),
                now(),
                service.accounts.limits.fresh_ms,
            )
            .map_err(store_failure)?
            {
                return Err(refusal);
            }
        }
        Ok(reset.at)
    }
}

/// What the cases read and move instead of waiting for a clock.
#[cfg(test)]
impl Manager {
    pub(crate) fn limit_looks(&self) -> u64 {
        self.standing
            .looks
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn age_reset_proofs(&self, by: i64) {
        let mut roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles.values_mut().for_each(|one| one.age_proof(by));
    }
}
