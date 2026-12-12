//! Status-only `task.updated` events (tasks.md 7.4).
//!
//! A change of a computed field (`status`, `ci`, the branch tip) is published
//! with a null journal row. Changes that come only from an agent's state are
//! coalesced to at most one event per second per task by [`Coalescer`].

mod coalescer;
pub(crate) use coalescer::Coalescer;

use crate::{
    store::{Store, TerminalRecord},
    supervisor::{Service, now},
    wire::{
        events::SubscriptionData,
        tasks::{TaskHolder, TaskRef, TaskState, TaskStatus, TaskUpdatedData},
    },
};

/// Publish the current summary of a task as a status-only event (null journal
/// row). Closed or vanished tasks drop their coalescer entry instead.
fn emit(service: &Service, store: &Store, task_id: &str) {
    let Ok(Some(task)) = store.task(&TaskRef::Id {
        task_id: task_id.to_owned(),
    }) else {
        service.task_status.remove(task_id);
        return;
    };
    let summary = task.summary;
    if summary.state != TaskState::Open
        || !matches!(summary.status, TaskStatus::Working | TaskStatus::Waiting)
    {
        service.task_status.remove(task_id);
        return;
    }
    service.hub.publish(
        SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
            task: summary,
            event: None,
        })),
        None,
    );
}

/// Emit the deferred events whose second has passed. Driven periodically so a
/// trailing change is not lost when the agent stops changing state.
pub(crate) fn flush(service: &Service, store: &Store) {
    let at = now();
    for id in service.task_status.flush(at) {
        emit(service, store, &id);
    }
}

/// Called after a terminal's view is published. When the holder's working state
/// flipped, emit a coalesced status-only event for each open task the terminal's
/// role holds whose status is driven by the agent's state.
pub(crate) fn terminal_changed(service: &Service, store: &Store, row: &TerminalRecord) {
    let Ok(Some(role_id)) = store.role_id(&row.id) else {
        return;
    };
    let Ok(ids) = store.task_open_for_role(&role_id) else {
        return;
    };
    if ids.is_empty() {
        return;
    }
    let working = store.holder_role_working(&role_id).unwrap_or(false);
    if !service.task_status.working_changed(&row.id, working) {
        return;
    }
    let at = now();
    for id in ids {
        let Ok(Some(task)) = store.task(&TaskRef::Id {
            task_id: id.clone(),
        }) else {
            continue;
        };
        let summary = task.summary;
        let held_here = summary.holder.as_ref().is_some_and(|current| {
            matches!(&current.holder, TaskHolder::Role { role_id: holder_role } if holder_role == &role_id)
        });
        if summary.state != TaskState::Open
            || !held_here
            || !matches!(summary.status, TaskStatus::Working | TaskStatus::Waiting)
        {
            continue;
        }
        if service.task_status.observe(&id, at) {
            emit(service, store, &id);
        }
    }
    flush(service, store);
}

#[cfg(test)]
mod tests;
