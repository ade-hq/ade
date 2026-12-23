//! The core's look at the roles that stand at their limit (docs/contracts/recovery.md, a role
//! that stands at its limit). Every such role is looked at, whatever its recovery switches say.

use super::{Manager, Store, StoreError};
use crate::{
    agents::standing::Standing,
    supervisor::{Service, now},
    wire::{accounts::parse_limit_timestamp, agents::AdapterState, common::CoreState},
};

/// A running role whose client is in `at_limit`.
struct AtLimit {
    terminal: String,
    generation: u64,
    since: i64,
    account: String,
    /// A move, a handover or a turn of the dialogue has it now.
    busy: bool,
}

impl Manager {
    fn at_limit(&self, store: &Store) -> Result<Vec<AtLimit>, StoreError> {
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
                    || store.unfinished_handover(&binding.role_id)?.is_some()
                    || process.managed_busy();
                found.push(AtLimit {
                    terminal: session.id.clone(),
                    generation: process.generation,
                    since,
                    account: account.account_id,
                    busy,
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

    fn look_at_limit(
        &self,
        service: &Service,
        store: &super::lifecycle::SharedStore,
        role: &AtLimit,
    ) -> Result<(), StoreError> {
        let reading = {
            let store = store.lock().expect("store poisoned");
            store
                .account(&role.account)?
                .and_then(|account| account.account.limits)
        };
        let (read, proved, stands) = self.with_standing(role, |one| {
            let at = now();
            let before = one.proved();
            let read = one.look(reading.as_ref(), at);
            let stands = one.still_stands(role.busy, at);
            (read, !before && one.proved(), stands)
        });
        if proved {
            service.trace("recovery.limit_reset_proved");
        }
        if stands {
            service.trace("recovery.stands_after_reset");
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
}
