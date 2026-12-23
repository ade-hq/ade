//! The core's look at the roles that stand at their limit (docs/contracts/recovery.md, a role
//! that stands at its limit). Every such role is looked at, whatever its recovery switches say;
//! the switch decides only whether a dialogue gets the line.

use uuid::Uuid;

use super::{Manager, Result, Store, StoreError, lifecycle::SharedStore, store_failure};
use crate::{
    agents::{
        continuation::{self, leaves_standing},
        managed::{GoOn, conflict},
        standing::{Line, Outcome, Standing},
    },
    notifications::Language,
    store::{Change, HistoryRow, RecoveryWrite},
    supervisor::{Service, duty, now},
    wire::{
        accounts::{ResolveArgs, parse_limit_timestamp},
        agents::{
            AdapterState, AdapterVerification, RecoveryAuthority, RecoveryCause,
            RecoveryHistoryKind, RecoverySource,
        },
        common::CoreState,
    },
};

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
    }

    fn look_at_limit(&self, service: &Service, store: &SharedStore, role: &AtLimit) -> Result<()> {
        let reading = {
            let store = store.lock().expect("store poisoned");
            store
                .account(&role.account)
                .map_err(store_failure)?
                .and_then(|account| account.account.limits)
        };
        let (read, proved, stands, undecided) = self.with_standing(role, |one| {
            let at = now();
            let before = one.proved();
            let read = one.look(reading.as_ref(), at);
            let stands = one.still_stands(role.busy, at);
            (read, !before && one.proved(), stands, one.undecided())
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
                self.with_standing(role, |one| one.outcome = outcome);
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
            .is_some_and(|policy| {
                policy.authority == RecoveryAuthority::Ade && policy.switch(RecoveryCause::Reset)
            });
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
        let held = process.writer.handover_held() || session.moving().is_some();
        let step = process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_mut()
            .ok_or_else(offline)?
            .go_on_with(turn, &text, (held, false), kept, || {
                // Before the turn is saved: a core that stops in between leaves a row whose turn
                // the queue does not have, so the line was never sent.
                put(&mut guard, sent.clone()).map_err(store_failure)
            })?;
        let until = service.recovery.confirm_ms;
        let kept = match step {
            GoOn::Submitted | GoOn::Received => {
                self.standing
                    .lines
                    .lock()
                    .expect("standing lines poisoned")
                    .push(Line {
                        terminal: role.terminal.clone(),
                        turn,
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
        Ok(Some(if kept.is_some() {
            Outcome::Waits
        } else {
            Outcome::Told
        }))
    }

    /// Writes down what became of each line on its way. A generation that ended leaves that to
    /// the next episode, which looks in the queue and the transcript.
    fn follow_lines(&self, service: &Service, store: &SharedStore) {
        let lines =
            std::mem::take(&mut *self.standing.lines.lock().expect("standing lines poisoned"));
        let mut on_the_way = Vec::new();
        for line in lines {
            let generation = line.sent.to_generation;
            let process = self
                .get(&line.terminal)
                .and_then(|session| session.running())
                .filter(|process| Some(process.generation) == generation);
            let Some(process) = process else {
                continue;
            };
            let received = process
                .managed
                .lock()
                .expect("managed transport poisoned")
                .as_ref()
                .is_some_and(|runtime| runtime.received(line.turn));
            let at = now();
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
