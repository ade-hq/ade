//! Status-only `task.updated` events (tasks.md 7.4).
//!
//! A change of a computed field (`status`, `ci`, the branch tip) is published
//! with a null journal row. Changes that come only from an agent's state are
//! coalesced to at most one event per second per task. Each task is compared
//! against the last status published for it; a deferred change is released by
//! its own one-shot timer, so it does not depend on another terminal's loop.

mod coalescer;
pub(crate) use coalescer::{Coalescer, Observed};

use std::time::Duration;

use crate::{
    store::{Store, TerminalRecord},
    supervisor::{Service, now},
    wire::{
        events::SubscriptionData,
        tasks::{TaskHolder, TaskRef, TaskState, TaskStatus, TaskSummary, TaskUpdatedData},
    },
};

/// The current summary with the observed CI overlay, as `task.list`/`task.get`
/// show it, so a status-only event agrees with the next read.
fn summary_now(service: &Service, store: &Store, task_id: &str) -> Option<TaskSummary> {
    let mut task = store
        .task(&TaskRef::Id {
            task_id: task_id.to_owned(),
        })
        .ok()??;
    service
        .ci_receipts
        .task_state(store, &mut task.summary)
        .ok()?;
    Some(task.summary)
}

fn publish_summary(service: &Service, summary: TaskSummary) {
    service.hub.publish(
        SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
            task: summary,
            event: None,
        })),
        None,
    );
}

fn agent_status(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Working | TaskStatus::Waiting)
}

fn set_last(service: &Service, task_id: &str, status: TaskStatus) {
    service
        .task_status_last
        .lock()
        .expect("task status last poisoned")
        .insert(task_id.to_owned(), status);
}

/// Drop the per-task coalescer state (the task closed, or its terminal went).
pub(crate) fn forget(service: &Service, task_id: &str) {
    service.task_status.remove(task_id);
    service
        .task_status_last
        .lock()
        .expect("task status last poisoned")
        .remove(task_id);
}

/// Record the status a `task.updated` just published on any path (journal, CI
/// or status-only), keeping the per-task comparison current; a close drops it.
pub(crate) fn record_published(
    service: &Service,
    task_id: &str,
    status: TaskStatus,
    state: TaskState,
) {
    if state == TaskState::Closed {
        forget(service, task_id);
    } else {
        set_last(service, task_id, status);
    }
}

/// Publish the task's current summary if it is still open and its status is
/// driven by the agent's state; otherwise drop its coalescer state.
fn release(service: &Service, store: &Store, task_id: &str) {
    let Some(summary) = summary_now(service, store, task_id) else {
        forget(service, task_id);
        return;
    };
    if summary.state != TaskState::Open || !agent_status(summary.status) {
        forget(service, task_id);
        return;
    }
    set_last(service, task_id, summary.status);
    publish_summary(service, summary);
}

/// The injectable-clock core. For each open task the terminal's role holds,
/// compare the current status with the last one published and emit or defer a
/// status-only event. Returns the `(task, due time)` pairs that need a one-shot
/// release timer.
pub(crate) fn terminal_changed_at(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    at: i64,
) -> Vec<(String, i64)> {
    let mut timers = Vec::new();
    let Ok(Some(role_id)) = store.role_id(&row.id) else {
        return timers;
    };
    let Ok(ids) = store.task_open_for_role(&role_id) else {
        return timers;
    };
    for id in ids {
        let Some(summary) = summary_now(service, store, &id) else {
            continue;
        };
        let held_here = summary.holder.as_ref().is_some_and(|current| {
            matches!(&current.holder, TaskHolder::Role { role_id: holder } if holder == &role_id)
        });
        if !held_here {
            continue;
        }
        if summary.state != TaskState::Open {
            forget(service, &id);
            continue;
        }
        let status = summary.status;
        let changed = {
            let mut last = service
                .task_status_last
                .lock()
                .expect("task status last poisoned");
            let changed = last.get(&id) != Some(&status);
            last.insert(id.clone(), status);
            changed
        };
        if !agent_status(status) || !changed {
            continue;
        }
        match service.task_status.observe(&id, at) {
            Observed::Emit => publish_summary(service, summary),
            Observed::DeferNew(due) => timers.push((id, due)),
            Observed::DeferExisting => {}
        }
    }
    timers
}

/// Called after a terminal's view is published (including its exit): emit the
/// coalesced status-only events and schedule a one-shot release for each
/// deferred change.
pub(crate) fn terminal_changed(service: &Service, store: &Store, row: &TerminalRecord) {
    for (id, due) in terminal_changed_at(service, store, row, now()) {
        spawn_release(service, id, due);
    }
}

/// Schedule the one-shot release of a deferred event at its due time.
fn spawn_release(service: &Service, task_id: String, due: i64) {
    let Some(weak) = service.self_weak.get().cloned() else {
        return;
    };
    let Some(handle) = service.runtime_handle.get().cloned() else {
        return;
    };
    let delay = Duration::from_millis(due.saturating_sub(now()).max(0) as u64);
    handle.spawn(async move {
        tokio::time::sleep(delay).await;
        let Some(service) = weak.upgrade() else {
            return;
        };
        let Some(store) = service.store_handle() else {
            return;
        };
        let store = store.lock().expect("store poisoned");
        if service.task_status.flush_one(&task_id, now()) {
            release(&service, &store, &task_id);
        }
    });
}

/// Release the deferred events whose second has passed (injectable clock).
/// Test-only: production releases each deferred event with its own one-shot
/// timer (`spawn_release`), not a batch flush.
#[cfg(test)]
pub(crate) fn flush_at(service: &Service, store: &Store, at: i64) {
    for id in service.task_status.flush(at) {
        release(service, store, &id);
    }
}

/// Drop the per-task state of the tasks a removed terminal's role holds.
pub(crate) fn terminal_removed(service: &Service, store: &Store, terminal_id: &str) {
    let Ok(Some(role_id)) = store.role_id(terminal_id) else {
        return;
    };
    let Ok(ids) = store.task_open_for_role(&role_id) else {
        return;
    };
    for id in ids {
        forget(service, &id);
    }
}

#[cfg(test)]
mod tests;
