//! The dispatcher keeps the task until a return-stop resume is admitted.
use uuid::Uuid;

use super::{TaskFault, chain, internal, record};
use crate::{
    ipc::{Caller, receipts::Receipt},
    store::{
        Millis, Store, TerminalRecord,
        tasks::{Notice, TaskMutation, TaskRecord, TaskWrite, dispatch_queue::QueuedDispatch},
    },
    supervisor::{now, timestamp},
    wire::{
        agents::AdapterRole,
        common::{AuthScheme, Principal, PrincipalKind},
        tasks::*,
    },
};

pub(crate) fn returning(
    store: &Store,
    role: Option<&AdapterRole>,
    purpose: TaskDispatchPurpose,
) -> Result<Option<TerminalRecord>, TaskFault> {
    let Some(role) = role else {
        return Ok(None);
    };
    let Some(id) = role.terminal_id.as_deref() else {
        return Ok(None);
    };
    let Some(row) = store.terminal(id).map_err(|_| internal())? else {
        return Ok(None);
    };
    if store
        .person_stop(&role.id)
        .map_err(|_| internal())?
        .is_some()
    {
        return Ok(Some(row));
    }
    if purpose == TaskDispatchPurpose::Lead {
        return Ok(None);
    }
    Ok(store
        .return_stop(id, row.generation)
        .map_err(|_| internal())?
        .map(|_| row))
}

pub(crate) fn new_dispatch(
    store: &Store,
    receipt: &Receipt,
    args: &TaskDispatchArgs,
    terminal: &TerminalRecord,
    dispatcher: TaskActor,
    attempt: u64,
    at: Millis,
) -> Result<QueuedDispatch, TaskFault> {
    let TaskHolder::Role { role_id } = &args.to else {
        return Err(internal());
    };
    let stopped = !matches!(
        terminal.state,
        crate::wire::terminals::State::Starting | crate::wire::terminals::State::Running
    ) && store
        .person_stop(role_id)
        .map_err(|_| internal())?
        .is_some();
    Ok(QueuedDispatch {
        view: TaskQueuedDispatch {
            op_id: receipt.request.op_id.to_string(),
            task_id: args.task_id.clone(),
            dispatcher,
            target_role_id: role_id.clone(),
            purpose: args.purpose,
            attempt,
            created_at: timestamp(at),
            superseded_at: None,
            state: TaskDispatchQueueState::Queued,
            reason: Some(if stopped {
                TaskDispatchQueueReason::StoppedByPerson
            } else {
                TaskDispatchQueueReason::AuthorRunning
            }),
            assignment_id: None,
            error: None,
        },
        target_generation: terminal.generation,
        principal: receipt.request.principal.clone(),
        args: args.clone(),
        approval_revision: Uuid::now_v7().to_string(),
        idle_input: None,
    })
}

pub(crate) fn added(
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    dispatch: QueuedDispatch,
    at: Millis,
) {
    chain::event(
        task,
        mutation,
        TaskEventKind::DispatchQueued,
        dispatch.view.dispatcher.clone(),
        at,
        TaskEventData {
            queued_dispatch: Some(dispatch.view.clone()),
            ..Default::default()
        },
    );
    if dispatch.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson)
        && let Some(notice) =
            person_stop_notice(&dispatch.view, &task.summary.key, mutation.events.len() - 1)
    {
        mutation.notices.push(notice);
    }
    mutation
        .writes
        .push(TaskWrite::QueueDispatch(Box::new(dispatch)));
}

pub(crate) fn person_stop_notice(
    dispatch: &TaskQueuedDispatch,
    key: &str,
    event_index: usize,
) -> Option<Notice> {
    stop_notice(
        dispatch,
        event_index,
        "stopped_by_person",
        format!(
            "{key} is waiting: a person stopped the agent. You can give the work to another agent."
        ),
    )
}

fn stop_notice(
    dispatch: &TaskQueuedDispatch,
    event_index: usize,
    result: &str,
    text: String,
) -> Option<Notice> {
    Some(Notice {
        to: Some(dispatcher_holder(&dispatch.dispatcher)?),
        text,
        event_index,
        data: TaskNotice {
            event: TaskNoticeEvent::WorkerStopped,
            queued_dispatch_id: Some(dispatch.op_id.clone()),
            error: None,
            subject: None,
            message_id: None,
            n: None,
            assignment_id: None,
            receipt_id: None,
            result: Some(result.into()),
            run: None,
        },
    })
}

/// The move has settled without a running agent. Persist the hold and tell its dispatcher
/// together. A second look finds no author_running entry to tell again.
pub(crate) fn hold_after_removal(
    service: &crate::supervisor::Service,
    store: &mut Store,
    terminal: &str,
    role: &str,
    generation: u64,
) -> Result<(), TaskFault> {
    let Some(mut entry) = store
        .dispatch_at_first_turn(role, generation)
        .map_err(|_| internal())?
    else {
        return Ok(());
    };
    let Some(moved) = store
        .removed_after_move(terminal, generation)
        .map_err(|_| internal())?
    else {
        return Ok(());
    };
    entry.view.reason = None;
    entry.view.error = Some(crate::ipc::error(
        crate::wire::common::ErrorCode::AccountUnusable,
        "The selected account cannot start",
        false,
        serde_json::json!({"account_id": moved.to_account_id, "reason": "outside_plan"}),
    ));
    let mut task = chain::find(store, &Caller::Owner, "task.dispatch", &entry.view.task_id)?;
    let mut mutation = TaskMutation::default();
    update(&mut task, &mut mutation, entry.view.clone(), now());
    if let Some(notice) = stop_notice(
        &entry.view,
        mutation.events.len() - 1,
        "account_removed",
        format!(
            "{} is waiting: the agent stopped because its account left the plan.",
            task.summary.key
        ),
    ) {
        mutation.notices.push(notice);
    }
    let since = store.task_max_event().map_err(|_| internal())?;
    store
        .apply(&[crate::store::Change::MutateTask(&task, &mutation)])
        .map_err(|_| internal())?;
    super::publish(service, store, since);
    Ok(())
}

pub(crate) fn update(
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    dispatch: TaskQueuedDispatch,
    at: Millis,
) {
    let queued = dispatch.state == TaskDispatchQueueState::Queued;
    chain::event(
        task,
        mutation,
        if queued {
            TaskEventKind::DispatchQueued
        } else {
            TaskEventKind::DispatchSettled
        },
        TaskActor::Core,
        at,
        TaskEventData {
            queued_dispatch: Some(dispatch.clone()),
            ..Default::default()
        },
    );
    if let Some(notice) = settlement_notice(&dispatch, &task.summary.key, mutation.events.len() - 1)
    {
        mutation.notices.push(notice);
    }
    mutation
        .writes
        .push(TaskWrite::UpdateDispatch(Box::new(dispatch)));
}

pub(crate) fn settlement_notice(
    dispatch: &TaskQueuedDispatch,
    key: &str,
    event_index: usize,
) -> Option<Notice> {
    let to = dispatcher_holder(&dispatch.dispatcher)?;
    let result = match dispatch.state {
        TaskDispatchQueueState::Admitted => "admitted",
        TaskDispatchQueueState::Refused => "refused",
        TaskDispatchQueueState::Withdrawn => "withdrawn",
        TaskDispatchQueueState::Superseded => "superseded",
        TaskDispatchQueueState::Queued => return None,
    };
    Some(Notice {
        to: Some(to),
        text: format!("{key} dispatch: {result}."),
        event_index,
        data: TaskNotice {
            event: TaskNoticeEvent::DispatchSettled,
            queued_dispatch_id: Some(dispatch.op_id.clone()),
            error: dispatch.error.clone(),
            subject: None,
            message_id: None,
            n: None,
            assignment_id: dispatch.assignment_id.clone(),
            receipt_id: None,
            result: Some(result.into()),
            run: None,
        },
    })
}

pub(crate) fn active(
    store: &Store,
    task: &TaskRecord,
) -> Result<Option<TaskQueuedDispatch>, TaskFault> {
    Ok(store
        .task_dispatches(&task.summary.id)
        .map_err(|_| internal())?
        .into_iter()
        .find(|dispatch| dispatch.state == TaskDispatchQueueState::Queued))
}

fn settle_active(
    store: &Store,
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    state: TaskDispatchQueueState,
    at: Millis,
) -> Result<(), TaskFault> {
    if let Some(mut dispatch) = active(store, task)? {
        dispatch.state = state;
        dispatch.reason = None;
        dispatch.error = None;
        dispatch.superseded_at =
            (state == TaskDispatchQueueState::Superseded).then(|| timestamp(at));
        update(task, mutation, dispatch, at);
    }
    Ok(())
}

pub(crate) fn supersede(
    store: &Store,
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    at: Millis,
) -> Result<(), TaskFault> {
    settle_active(
        store,
        task,
        mutation,
        TaskDispatchQueueState::Superseded,
        at,
    )
}

pub(crate) fn withdraw(
    store: &Store,
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    at: Millis,
) -> Result<(), TaskFault> {
    settle_active(store, task, mutation, TaskDispatchQueueState::Withdrawn, at)
}

pub(crate) fn dispatcher_holder(actor: &TaskActor) -> Option<TaskHolder> {
    match actor {
        TaskActor::Role { role_id, .. } => Some(TaskHolder::Role {
            role_id: role_id.clone(),
        }),
        TaskActor::Cli { session } => Some(TaskHolder::Cli {
            session: session.clone(),
        }),
        _ => None,
    }
}

pub(crate) fn reassign(
    store: &Store,
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    args: &TaskReassignArgs,
    at: Millis,
) -> Result<(), TaskFault> {
    let Some(view) = active(store, task)?
        .filter(|view| dispatcher_holder(&view.dispatcher).as_ref() == Some(&args.from))
    else {
        return Ok(());
    };
    let mut entry = store
        .queued_dispatch(&view.op_id)
        .map_err(|_| internal())?
        .ok_or_else(internal)?;
    let seat = chain::holder_seat(
        store,
        &Caller::Owner,
        "task.reassign",
        &args.project_id,
        &args.to,
        at,
    )?;
    let mut principal = Principal {
        kind: PrincipalKind::Cli,
        via: AuthScheme::CliApproval,
        role_id: None,
        project_id: Some(args.project_id.clone()),
        generation: None,
        device_id: None,
        set: Some(seat),
        session: None,
    };
    entry.view.dispatcher = match &args.to {
        TaskHolder::Role { role_id } => {
            let role = chain::role_receiver(
                store,
                &Caller::Owner,
                "task.reassign",
                &args.project_id,
                role_id,
            )?;
            let terminal = role
                .terminal_id
                .as_deref()
                .map(|id| store.terminal(id))
                .transpose()
                .map_err(|_| internal())?
                .flatten();
            let (terminal_id, generation) = terminal.map(|row| (row.id, row.generation)).unzip();
            principal.kind = PrincipalKind::Role;
            principal.via = AuthScheme::RoleCapability;
            principal.role_id = Some(role_id.clone());
            principal.generation = generation;
            TaskActor::Role {
                role_id: role_id.clone(),
                terminal_id,
                generation,
            }
        }
        TaskHolder::Cli { session } => {
            principal.session = Some(session.clone());
            TaskActor::Cli {
                session: session.clone(),
            }
        }
    };
    entry.principal = principal;
    entry.approval_revision = Uuid::now_v7().to_string();
    chain::event(
        task,
        mutation,
        TaskEventKind::DispatchQueued,
        TaskActor::Core,
        at,
        TaskEventData {
            queued_dispatch: Some(entry.view.clone()),
            ..Default::default()
        },
    );
    mutation
        .writes
        .push(TaskWrite::ReassignDispatch(Box::new(entry)));
    Ok(())
}

pub(crate) fn caller(
    store: &Store,
    dispatch: &QueuedDispatch,
    project: &str,
) -> Result<Caller, TaskFault> {
    let revoked = || crate::ipc::Fault::CapabilityRevoked.into_error();
    if !matches!(dispatch.view.dispatcher, TaskActor::Owner)
        && dispatch.principal.project_id.as_deref() != Some(project)
    {
        return Err(revoked());
    }
    let caller = match &dispatch.view.dispatcher {
        TaskActor::Owner => Caller::Owner,
        TaskActor::Role {
            role_id,
            terminal_id,
            generation,
        } => {
            if !store
                .role(role_id)
                .map_err(crate::store::dispatch_journal::at!())?
                .is_some_and(|role| role.removed_at.is_none() && role.project_id == project)
            {
                return Err(revoked());
            }
            let (terminal_id, generation) = match terminal_id.clone().zip(*generation) {
                Some(origin) => origin,
                None => store
                    .live_generation(role_id)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .ok_or_else(|| {
                        crate::ipc::error(
                            crate::wire::common::ErrorCode::NotReady,
                            "The reassigned dispatcher has not started yet",
                            true,
                            serde_json::json!({"role_id": role_id}),
                        )
                    })?,
            };
            let current = crate::ipc::control::grants::current_set(store, &dispatch.principal)?;
            Caller::Role {
                role_id: role_id.clone(),
                terminal_id,
                generation,
                seat: current.set.ok_or_else(revoked)?,
            }
        }
        TaskActor::Cli { session } => {
            let seat = store
                .task_session_seat(project, session, now())
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(revoked)?;
            Caller::Cli {
                project_id: Some(project.to_owned()),
                seat: Some(seat),
                session: Some(session.clone()),
            }
        }
        TaskActor::Core => return Err(revoked()),
    };
    super::require_planner(&caller, "task.dispatch")?;
    Ok(caller)
}

pub(crate) fn recall(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    mut view: TaskQueuedDispatch,
    why: &str,
) -> Result<(TaskMutation, TaskQueuedDispatch), TaskFault> {
    chain::planner_in_chain(store, caller, "task.recall", task)?;
    record::require_open(task)?;
    let holder = super::caller_holder(caller);
    if holder.is_some() && holder != dispatcher_holder(&view.dispatcher) {
        let list = chain::assignments(store, task)?;
        let current = task
            .summary
            .holder
            .as_ref()
            .ok_or_else(|| chain::not_holder(task))?;
        let above = list.iter().any(|assignment| {
            Some(&assignment.holder) == holder.as_ref()
                && assignment.state == TaskAssignmentState::Open
                && chain::below(&list, &assignment.id).contains(&current.assignment_id)
        });
        if !above {
            return Err(chain::not_holder(task));
        }
    }
    let mut mutation = TaskMutation::default();
    view.state = TaskDispatchQueueState::Withdrawn;
    view.reason = None;
    view.error = None;
    update(task, &mut mutation, view.clone(), now());
    mutation.events.last_mut().ok_or_else(internal)?.data.note = Some(why.to_owned());
    Ok((mutation, view))
}
