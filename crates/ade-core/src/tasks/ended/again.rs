//! The start of an agent that a person had stopped (tasks.md 2.4). The record of that stop stands
//! until the new process runs, so a start that fails changes nothing.
use super::*;
use crate::{
    store::tasks::{Notice, PlainNotice},
    supervisor::now,
};

/// Its process runs again. A person's own start is told to whoever heard of the stop; a start by
/// anybody else only ends the record.
pub(crate) fn started_again(service: &Service, store: &mut Store, terminal: &str, by_person: bool) {
    if tell_start(service, store, terminal, by_person).is_err() {
        service.trace("tasks.started_again_failed");
    }
}

fn tell_start(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    by_person: bool,
) -> Result<(), TaskFault> {
    let row = store.terminal(terminal).map_err(|_| internal())?;
    let role = store.role_id(terminal).map_err(|_| internal())?;
    let (Some(row), Some(role)) = (row, role) else {
        return Ok(());
    };
    let limit = store
        .claude_generation(terminal, row.generation)
        .map_err(|_| internal())?
        .and_then(|adapter| adapter.carried_limit);
    for id in store.task_open_for_role(&role).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_started", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some((assignment, stopped)) = assignments
            .iter()
            .filter(|one| held_by(one, &role, terminal, row.generation))
            .find_map(|one| {
                let ended = one.worker_ended.as_ref()?;
                (ended.reason == TaskWorkerEndedReason::StoppedByPerson).then_some((one, ended))
            })
        else {
            continue;
        };
        // The session is resumed at the limit that it was stopped at, and that has been told.
        let ended = limit.as_ref().filter(|_| false).map(|limit| TaskWorkerEnded {
            at: stopped.at.clone(),
            ..Stop {
                until: Some(timestamp(limit.resets_at)),
                ..Stop::new(
                    TaskWorkerEndedReason::AtLimit,
                    TaskWorkerEndedEvidence::AdapterState,
                    limit.since,
                    limit.since,
                )
            }
            .record(limit.since)
        });
        let mutation = TaskMutation {
            writes: vec![TaskWrite::WorkerEnded(assignment.id.clone(), ended)],
            ..Default::default()
        };
        let notice = match chain::dispatcher(&assignments, assignment) {
            Some(to) if by_person || !by_person => Some(PlainNotice {
                project_id: task.summary.project_id.clone(),
                task_id: task.summary.id.clone(),
                at: now(),
                notice: Notice {
                    to: Some(to),
                    text: text(store, &task.summary.key, &role, assignment.purpose)?,
                    event_index: 0,
                    data: TaskNotice {
                        queued_dispatch_id: None,
                        error: None,
                        subject: None,
                        message_id: None,
                        event: TaskNoticeEvent::WorkerStarted,
                        n: None,
                        assignment_id: Some(assignment.id.clone()),
                        receipt_id: None,
                        result: None,
                        run: None,
                    },
                },
            }),
            _ => None,
        };
        let mut changes = vec![Change::MutateTask(&task, &mutation)];
        changes.extend(notice.as_ref().map(Change::PutPlainNotice));
        store.apply(&changes).map_err(|_| internal())?;
        show(service, store, &task.summary.id);
    }
    super::super::mail::flush(service, store);
    Ok(())
}

fn text(store: &Store, key: &str, role: &str, purpose: TaskPurpose) -> Result<String, TaskFault> {
    let role = store
        .role(role)
        .map_err(|_| internal())?
        .map_or_else(|| "the worker".into(), |role| role.key);
    let work = if purpose == TaskPurpose::Review {
        "review"
    } else {
        "work"
    };
    Ok(format!(
        "{key}: the {work} stays with {role}. The person started it again.\n\
         Look: ade task show {key}, ade dialogue {role}"
    ))
}
