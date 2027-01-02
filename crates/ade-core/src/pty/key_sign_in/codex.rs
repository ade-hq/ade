//! One OpenAI catalogue check for an unanswered turn on a linked Codex key.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use uuid::Uuid;

use super::{Generation, KeySignInRefusal, Service, Store, StoreError, changed, held};
use crate::{
    agents::codex_binding::KeyTurn,
    supervisor::now,
    wire::{accounts::AccountClient, agents::AdapterVerification, terminals::State},
};

type Slot = (String, Uuid);

#[derive(Default)]
pub(in crate::pty) struct Pending(Mutex<HashMap<Slot, Vec<Check>>>);

pub(in crate::pty) struct Check {
    terminal: String,
    generation: u64,
    turn: Uuid,
    ended: i64,
    asked: i64,
    slot: Slot,
}

/// The generation's store row must be saved before scheduling the returned check.
pub(in crate::pty) fn observe(
    store: &Store,
    terminal: &str,
    adapter: &mut Generation,
    turn: KeyTurn,
) -> Result<Option<Check>, StoreError> {
    let Some(slot) = adapter.owned_key_slot else {
        return Ok(None);
    };
    if adapter.stopped_by_person || adapter.owned_key_handed_at.is_none_or(|at| at > turn.ended) {
        return Ok(None);
    }
    if turn.answered {
        if adapter
            .key_sign_in_refusal
            .as_ref()
            .is_none_or(|refusal| turn.started > refusal.at)
        {
            adapter.key_sign_in_refusal = None;
            adapter.owned_key_succeeded = true;
        }
        return Ok(None);
    }
    // The bound rollout reports its latest turn. A check of an earlier turn is no longer needed.
    if adapter.last_codex_key_check == Some((turn.id, slot)) || held(store, adapter) {
        return Ok(None);
    }
    let Some(binding) = store.claude_account(terminal, adapter.generation)? else {
        return Ok(None);
    };
    let asked = now();
    if binding.client != AccountClient::Codex
        || !slot_current(store, &binding.account_id, slot, turn.ended)?
    {
        return Ok(None);
    }
    adapter.last_codex_key_check = Some((turn.id, slot));
    Ok(Some(Check {
        terminal: terminal.into(),
        generation: adapter.generation,
        turn: turn.id,
        ended: turn.ended,
        asked,
        slot: (binding.account_id, slot),
    }))
}

fn slot_current(store: &Store, id: &str, slot: Uuid, proof_after: i64) -> Result<bool, StoreError> {
    Ok(store.account(id)?.is_some_and(|row| {
        row.account.client == AccountClient::Codex
            && row.account.key.as_ref().is_some_and(|key| {
                key.slot == Some(slot)
                    && !(key.check_accepted_at.is_some()
                        && key.check_requested_at.is_some_and(|at| at > proof_after))
            })
    }))
}

impl Check {
    fn current(&self, store: &Store) -> Result<Option<Generation>, StoreError> {
        if !slot_current(store, &self.slot.0, self.slot.1, self.asked)?
            || !store
                .terminal(&self.terminal)?
                .is_some_and(|tab| tab.state == State::Running && tab.generation == self.generation)
            || !store
                .claude_account(&self.terminal, self.generation)?
                .is_some_and(|binding| {
                    binding.client == AccountClient::Codex && binding.account_id == self.slot.0
                })
        {
            return Ok(None);
        }
        Ok(store
            .claude_generation(&self.terminal, self.generation)?
            .filter(|adapter| {
                adapter.uses_owned_key
                    && adapter.owned_key_slot == Some(self.slot.1)
                    && adapter.binding.session.verification == AdapterVerification::Verified
                    && adapter.profile.current()
                    && !adapter.stopped_by_person
                    && adapter.last_codex_key_check == Some((self.turn, self.slot.1))
                    && adapter
                        .turn
                        .end
                        .as_ref()
                        .is_some_and(|end| end.at == self.ended)
            }))
    }

    fn reject(self, service: &Service, store: &mut Store) -> Result<(), StoreError> {
        let Some(mut adapter) = self.current(store)? else {
            return Ok(());
        };
        let Some(process) = service
            .pty
            .get(&self.terminal)
            .and_then(|tab| tab.running())
            .filter(|process| process.generation == self.generation)
        else {
            return Ok(());
        };
        if held(store, &adapter) {
            return Ok(());
        }
        adapter.key_sign_in_refusal = Some(KeySignInRefusal {
            account_id: self.slot.0,
            at: self.asked,
            slot: Some(self.slot.1),
            retry_prompt: None,
        });
        adapter.owned_key_succeeded = false;
        store.save_claude(&self.terminal, &adapter)?;
        changed(service, store, &process, &adapter);
        Ok(())
    }
}

impl Pending {
    pub(in crate::pty) fn schedule(&self, service: &Arc<Service>, check: Check) {
        let slot = check.slot.clone();
        let mut pending = self.0.lock().expect("key checks poisoned");
        if let Some(others) = pending.get_mut(&slot) {
            others.push(check);
            return;
        }
        pending.insert(slot.clone(), vec![check]);
        drop(pending);
        let service = Arc::clone(service);
        tokio::task::spawn_blocking(move || service.pty.codex_key_checks.run(&service, slot));
    }

    fn run(&self, service: &Service, slot: Slot) {
        let Some(handle) = service.store_handle() else {
            self.0.lock().expect("key checks poisoned").remove(&slot);
            return;
        };
        let still_needed = || {
            let store = handle.lock().expect("store poisoned");
            let pending = self.0.lock().expect("key checks poisoned");
            pending.get(&slot).is_some_and(|checks| {
                checks
                    .iter()
                    .any(|check| check.current(&store).is_ok_and(|current| current.is_some()))
            })
        };
        // Spend no time in the store lock while a system key store or the vendor answers.
        let rejects = still_needed()
            && service
                .key_for_unattended_check(&slot.0, slot.1)
                .is_some_and(|key| still_needed() && service.openai_rejects_key(&key));
        let checks = self.0.lock().expect("key checks poisoned").remove(&slot);
        if rejects {
            let mut store = handle.lock().expect("store poisoned");
            for check in checks.into_iter().flatten() {
                if check.reject(service, &mut store).is_err() {
                    service.trace("key_sign_in.codex_check_failed");
                }
            }
        }
    }
}
