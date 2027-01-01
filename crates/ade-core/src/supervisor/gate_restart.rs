//! One post-startup decision for a generation that a limit gate stopped.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use super::{CoreState, Service, Store, StoreError, duty, now};
use crate::{
    notifications::Stopped,
    store::gate_continuations::{GateContinuationStop, GateKey},
    tasks::ended::after_stop,
    wire::{accounts::LimitGateKind, common::ErrorCode},
};

#[derive(Clone, Copy)]
pub(super) enum Work {
    Decide,
    /// A stop that the person has heard of, claimed at start-up: only the automatic move that the
    /// core's end cut short is tried once more.
    Retry,
    Finish {
        none_free: bool,
        told: bool,
    },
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
    let told = store.import_interrupted_gate_moves(now())?;
    let mut held = BTreeMap::new();
    for (terminal, generation) in store.pending_gate_continuations()? {
        if store.gate_notice_source(&terminal, generation)?.is_some() {
            let key = (terminal, generation);
            // Claimed here, so that no later core takes it for a stop that nobody has told.
            let work = if told.contains(&key) && store.claim_gate_continuation(&key.0, key.1)? {
                Work::Retry
            } else {
                Work::Decide
            };
            held.insert(key, work);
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
    for (key, work) in work {
        if !ready(service) {
            break;
        }
        if recover_one(service, &store, &key, work).is_err() {
            service.trace("recovery.gate_write_failed");
        }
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
    let (none_free, told) = match work {
        Work::Decide | Work::Retry => {
            let told = matches!(work, Work::Retry);
            let (claimed, eligible, mut none_free) = {
                let db = store.lock().expect("store poisoned");
                let (eligible, recorded) = match db.gate_notice_source(terminal, generation)? {
                    Some((role, _)) => {
                        // The closing core has chosen already: no second choice, block or letter.
                        let recorded = crate::tasks::ended::gate_no_account_recorded(
                            &db, &role.id, terminal, generation,
                        )? || db.gate_wait_recorded(terminal, generation)?;
                        (
                            !recorded && db.moves_from_limit_prompt(&role.project_id)?,
                            recorded,
                        )
                    }
                    None => (false, false),
                };
                if !ready(service) {
                    return Ok(());
                }
                let claimed = if told {
                    db.gate_continuation_claimed(terminal, generation)?
                } else {
                    db.claim_gate_continuation(terminal, generation)?
                };
                (claimed, eligible, recorded)
            };
            if claimed
                && eligible
                && let Err(cause) = service
                    .pty
                    .move_after_gate_restart(service, store, terminal, generation)
            {
                none_free = cause.code == ErrorCode::NoAccount;
                service.trace("recovery.gate_move_failed");
            }
            service
                .gate_restarts
                .lock()
                .expect("gate restart holds poisoned")
                .insert(key.clone(), Work::Finish { none_free, told });
            (none_free, told)
        }
        Work::Finish { none_free, told } => (none_free, told),
        Work::Drain => (false, false),
    };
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
        let notice = if role.is_some()
            && !told
            && db.gate_continuation_claimed(terminal, generation)?
            && let Some((role, stop)) = db.gate_notice_source(terminal, generation)?
            && let Some(project) = db.project(&role.project_id)?
        {
            let label = match db.claude_account(terminal, generation)? {
                Some(binding) => db
                    .account(&binding.account_id)?
                    .map(|row| row.account.label),
                None => None,
            };
            let cut_command = db
                .claude_generation(terminal, generation)?
                .is_some_and(|adapter| adapter.cut.command);
            let after = after_stop(service, &db, terminal, none_free)?;
            Some((project.name, role, stop, label, cut_command, after))
        } else {
            None
        };
        db.finish_gate_continuation(terminal, generation, true)?;
        // A retry of drain cleanup must see the continuation already settled.
        if let Some((project, role, stop, label, cut_command, after)) = notice {
            let label = label.as_deref();
            let why = match stop {
                GateContinuationStop::Limit(stop) => {
                    let percent = if matches!(
                        stop.gate,
                        LimitGateKind::ProjectThreshold | LimitGateKind::StartBound
                    ) {
                        stop.percent.unwrap_or(stop.limit_percent)
                    } else {
                        stop.limit_percent
                    };
                    Stopped::Gate(stop.gate, percent, label.unwrap_or_default())
                }
                GateContinuationStop::RemovedFromPlan => Stopped::Removed(label),
            };
            let with_command = cut_command.then_some(Stopped::WithCommand(&why));
            service.notifications.agent_stopped(
                service,
                (&project, &role.title),
                (terminal, &role.project_id),
                with_command.as_ref().unwrap_or(&why),
                &after,
            );
        }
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
