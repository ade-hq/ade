//! Authorization and persistence for the task journal (tasks.md 7.3).

pub(crate) mod board;
pub(crate) mod chain;
pub(crate) mod ci_receipts;
pub(crate) mod clock_claims;
pub(crate) mod close;
pub(crate) mod coverage;
pub(crate) mod dispatch_queue;
pub(crate) mod ended;
pub(crate) mod independence;
pub(crate) mod mail;
pub(crate) mod merge;
pub(crate) mod not_done;
pub(crate) mod policy;
mod raised;
mod raised_text;
pub(crate) mod record;
pub(crate) mod returns;
pub(crate) mod reviews;
pub(crate) mod sprints;
pub(crate) mod status;
pub(crate) mod stop_text;
pub(crate) mod target;
pub(crate) mod vendors;
pub(crate) mod wait;
mod warning_text;
pub(crate) mod warnings;
mod words;

use serde_json::json;

use crate::{
    ipc::{Caller, error, internal, not_found},
    store::{ProjectRecord, Store},
    wire::{
        agents::AdapterAgentMode,
        common::{Error, ErrorCode},
        control::ControlSet,
        tasks::TaskHolder,
    },
};

pub(crate) type TaskFault = Error<ErrorCode>;

pub(crate) fn unsupported() -> TaskFault {
    error(
        ErrorCode::Unsupported,
        "This task operation is unavailable",
        false,
        json!({"what": "tasks"}),
    )
}

pub(crate) fn conflict(reason: &str) -> TaskFault {
    chain::conflict(reason)
}

pub(crate) fn denied(caller: &Caller, op: &str, reason: &str) -> TaskFault {
    let mut details = json!({"op": op, "reason": reason});
    if let Some(seat) = caller.seat() {
        details["set"] = json!(seat);
    }
    error(
        ErrorCode::PermissionDenied,
        "The caller cannot access this task operation",
        false,
        details,
    )
}

pub(crate) fn missing(caller: &Caller, op: &str, kind: &str, id: &str) -> TaskFault {
    if matches!(caller, Caller::Owner) {
        not_found(kind, id)
    } else {
        denied(caller, op, "outside_scope")
    }
}

pub(crate) fn project(
    store: &Store,
    caller: &Caller,
    op: &str,
    id: &str,
) -> Result<ProjectRecord, TaskFault> {
    let allowed = match caller {
        Caller::Owner
        | Caller::Cli {
            project_id: None,
            seat: None,
            session: None,
        } => true,
        Caller::Role { role_id, .. } => {
            store
                .task_role_project(role_id)
                .map_err(|_| internal())?
                .as_deref()
                == Some(id)
        }
        Caller::Cli {
            project_id: Some(project_id),
            seat: Some(_),
            session: Some(_),
        } => project_id == id,
        Caller::Cli { .. } => false,
    };
    if !allowed {
        return Err(denied(caller, op, "outside_scope"));
    }
    let project = store
        .project(id)
        .map_err(|_| internal())?
        .filter(|project| project.removed_at.is_none())
        .ok_or_else(|| missing(caller, op, "project", id))?;
    if is_solo(store, id)?
        && (matches!(caller, Caller::Role { .. })
            || !matches!(
                op,
                "task.list"
                    | "task.get"
                    | "task.diff"
                    | "task.events"
                    | "task.create"
                    | "task.update"
                    | "task.comment"
                    | "task.archive"
                    | "task.not_done.seen"
                    | "strictness.get"
                    | "strictness.set"
                    | "sprint.list"
                    | "sprint.get"
                    | "sprint.create"
                    | "sprint.update"
                    | "sprint.start"
                    | "sprint.preview"
                    | "sprint.complete"
            ))
    {
        return Err(team_required());
    }
    Ok(project)
}

pub(crate) fn is_solo(store: &Store, project: &str) -> Result<bool, TaskFault> {
    Ok(store.agent_mode(project).map_err(|_| internal())? == Some(AdapterAgentMode::Single))
}

pub(crate) fn team_required() -> TaskFault {
    error(
        ErrorCode::Conflict,
        "This task operation requires a team project",
        false,
        json!({"reason": "single_agent_project"}),
    )
}

pub(crate) fn require_planner(caller: &Caller, op: &str) -> Result<(), TaskFault> {
    match caller {
        Caller::Owner => Ok(()),
        Caller::Cli { session: None, .. } => Err(denied(caller, op, "owner_only")),
        _ if matches!(caller.seat(), Some(ControlSet::Pm | ControlSet::Lead)) => Ok(()),
        _ => Err(denied(caller, op, "not_in_set")),
    }
}

pub(crate) fn caller_holder(caller: &Caller) -> Option<TaskHolder> {
    match caller {
        Caller::Owner => None,
        Caller::Role { role_id, .. } => Some(TaskHolder::Role {
            role_id: role_id.clone(),
        }),
        Caller::Cli { session, .. } => session.clone().map(|session| TaskHolder::Cli { session }),
    }
}

pub(crate) fn invalid(pointer: &str, message: &str) -> TaskFault {
    error(
        ErrorCode::InvalidArgument,
        message,
        false,
        json!({"pointer": pointer}),
    )
}

#[cfg(test)]
mod tests;

pub(crate) fn publish(service: &crate::supervisor::Service, store: &Store, after: u64) {
    publish_events(store, after, &|data| {
        if let crate::wire::events::SubscriptionData::TaskUpdated(updated) = &data {
            status::record_published(
                service,
                &updated.task.id,
                updated.task.status,
                updated.task.state,
            );
            // The tab says when only a person can start the agent for its letter.
            if let Some(letter) =
                (updated.event.as_ref()).and_then(|event| event.data.queued_dispatch.as_ref())
            {
                service.pty.letter_changed(service, store, letter);
            }
        }
        mail::publish(service, store, data);
    });
}

pub(crate) fn publish_events(
    store: &Store,
    after: u64,
    publish: &dyn Fn(crate::wire::events::SubscriptionData),
) {
    use crate::wire::{
        events::SubscriptionData,
        tasks::{TaskMailUpdatedData, TaskRef, TaskUpdatedData},
    };

    let Ok(events) = store.task_events_after(after) else {
        return;
    };
    for event in events {
        if let Ok(Some(task)) = store.task(&TaskRef::Id {
            task_id: event.task_id.clone(),
        }) {
            publish(SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task: task.summary,
                event: Some(event.clone()),
            })));
        }
        if let Ok(notices) = store.task_notices(&event.task_id, event.n) {
            for message in notices {
                publish(SubscriptionData::MailUpdated(Box::new(
                    TaskMailUpdatedData { message },
                )));
            }
        }
    }
}
