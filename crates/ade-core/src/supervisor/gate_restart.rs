//! One post-startup decision for a generation that a limit gate stopped.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use super::{CoreState, Service, Store, StoreError, duty, now};
use crate::store::gate_continuations::GateKey;

#[derive(Clone, Copy)]
pub(super) enum Work {
    Decide,
    Finish,
    Drain,
}

pub(super) type Holds = Mutex<BTreeMap<GateKey, Work>>;

impl Service {
    pub(crate) fn defer_gate_move(&self, terminal: &str, generation: u64) {
        self.gate_restarts
            .lock()
            .expect("gate restart holds poisoned")
            .entry((terminal.to_owned(), generation))
            .or_insert(Work::Decide);
    }

    #[cfg(test)]
    pub(crate) fn test_tick_gate_restarts(self: &Arc<Self>) {
        tick(self);
    }

    pub(super) fn gate_restart_covers(&self, terminal: &str) -> bool {
        self.gate_restarts
            .lock()
            .expect("gate restart holds poisoned")
            .keys()
            .any(|key| key.0 == terminal)
    }

    pub(crate) fn gate_restart_held(&self, terminal: &str, generation: u64) -> bool {
        self.gate_restarts
            .lock()
            .expect("gate restart holds poisoned")
            .contains_key(&(terminal.to_owned(), generation))
    }
}

pub(super) fn prepare(service: &Service, store: &Store) -> Result<bool, StoreError> {
    store.import_interrupted_gate_moves(now())?;
    let mut held = BTreeMap::new();
    for (terminal, generation) in store.pending_gate_continuations()? {
        if automatic(store, &terminal, generation)? {
            held.insert((terminal, generation), Work::Decide);
        } else {
            store.finish_gate_continuation(&terminal, generation, false)?;
        }
    }
    let deferred = !held.is_empty();
    *service
        .gate_restarts
        .lock()
        .expect("gate restart holds poisoned") = held;
    Ok(deferred)
}

fn automatic(store: &Store, terminal: &str, generation: u64) -> Result<bool, StoreError> {
    match store.gate_continuation_source(terminal, generation)? {
        Some((role, _)) => store.moves_from_limit_prompt(&role.project_id),
        None => Ok(false),
    }
}

pub(super) fn tell_other_stops(
    service: &Service,
    store: &mut Store,
    reconciled: bool,
) -> Result<(), StoreError> {
    let drains = store.drains()?;
    let mut pending = BTreeMap::new();
    for terminal in store.ended_with_work()? {
        let Some(row) = store.terminal(&terminal)? else {
            continue;
        };
        let generation = row.generation;
        if service.gate_restart_held(&terminal, generation) {
            continue;
        }
        if crate::tasks::ended::tell_untold(service, store, &terminal).is_err() {
            service.trace("tasks.own_stop_failed");
            pending.insert((terminal, generation), Work::Drain);
        }
    }
    if reconciled {
        for (terminal, generation) in drains.into_keys() {
            let key = (terminal, generation);
            if !service.gate_restart_held(&key.0, key.1)
                && !pending.contains_key(&key)
                && store.clear_gate_recovery_drain(&key.0, key.1).is_err()
            {
                pending.insert(key, Work::Drain);
            }
        }
    }
    service
        .gate_restarts
        .lock()
        .expect("gate restart holds poisoned")
        .extend(pending);
    Ok(())
}

/// The blocking startup worker owns the claim and the later notice for each key. A failed write
/// before the claim retries the claim. After it, only notice and drain settlement can be retried.
pub(super) fn tick(service: &Arc<Service>) {
    if !ready(service) {
        return;
    }
    let Some(store) = service.store_handle() else {
        return;
    };
    let work = service
        .gate_restarts
        .lock()
        .expect("gate restart holds poisoned")
        .clone();
    if !work.is_empty() {
        eprintln!(
            "ADE1167 gate tick enters refs={}",
            Arc::strong_count(&store)
        );
    }
    let active = !work.is_empty();
    for (key, work) in work {
        if !ready(service) {
            break;
        }
        if recover_one(service, &store, &key, work).is_err() {
            service.trace("recovery.gate_write_failed");
        }
    }
    if active {
        drop(store);
        eprintln!("ADE1167 gate tick released");
    }
}

fn ready(service: &Service) -> bool {
    service.status_data().core.state == CoreState::Ready
        && !service.restore_pending()
        && !service.window_close_pending()
        && service.pty.check_stopping().is_ok()
}

fn recover_one(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    key: &GateKey,
    work: Work,
) -> Result<(), StoreError> {
    let (terminal, generation) = (&key.0, key.1);
    if matches!(work, Work::Decide) {
        let (claimed, eligible) = {
            let db = store.lock().expect("store poisoned");
            let eligible = automatic(&db, terminal, generation)?;
            if !ready(service) {
                return Ok(());
            }
            (db.claim_gate_continuation(terminal, generation)?, eligible)
        };
        service
            .gate_restarts
            .lock()
            .expect("gate restart holds poisoned")
            .insert(key.clone(), Work::Finish);
        if claimed
            && eligible
            && service
                .pty
                .move_after_gate_restart(service, store, terminal, generation)
                .is_err()
        {
            service.trace("recovery.gate_move_failed");
        }
    }
    let mut db = store.lock().expect("store poisoned");
    if !ready(service) {
        return Ok(());
    }
    let role = duty::current_gate_restart_role(&db, key)?;
    // A person's move can take the stop before the claim or while the choice is under way.
    // The move can still fail without a successor. Keep the notice for the next pass.
    if let Some(role) = &role
        && (db.running_move(role)?.is_some() || db.unfinished_handover(role)?.is_some())
    {
        return Ok(());
    }
    let roles = duty::settle_gate_restart(service, &mut db, key)?;
    let row = if role.is_some() {
        crate::tasks::ended::tell_untold(service, &mut db, terminal)?;
        db.terminal(terminal)?
    } else {
        None
    };
    if !matches!(work, Work::Drain) {
        db.finish_gate_continuation(terminal, generation, true)?;
    }
    db.clear_gate_recovery_drain(terminal, generation)?;
    service
        .gate_restarts
        .lock()
        .expect("gate restart holds poisoned")
        .remove(key);
    if let Some(row) = row
        && service
            .pty
            .publish_recovery_wait(service, &db, row)
            .is_err()
    {
        service.trace("terminal.limit_answer_follow_failed");
    }
    drop(db);
    duty::publish_roles(service, store, roles);
    service.recovery.ended();
    Ok(())
}
