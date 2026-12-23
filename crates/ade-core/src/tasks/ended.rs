use super::{TaskFault, chain};
use crate::{
    agents::claude::Generation,
    ipc::{Caller, internal},
    store::{
        Change, Millis, Store, TerminalRecord,
        tasks::{TaskMutation, TaskWrite, millis},
    },
    supervisor::{Service, timestamp},
    wire::{
        agents::{AccountClient, AdapterLimitKind, AdapterRole, AdapterState},
        tasks::*,
    },
};

pub(crate) fn generation_changes(
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    cause: TaskEventDataCause,
) -> Result<chain::Changes, TaskFault> {
    let mut changes = Vec::new();
    for id in store.task_open_for_role(&role.id).map_err(|_| internal())? {
        let mut task = chain::find(store, &Caller::Owner, "agent.relaunch", &id)?;
        let mut mutation = TaskMutation::default();
        let assignments = chain::assignments(store, &task)?;
        for assignment in assignments.iter().filter(|assignment| {
            assignment.state == TaskAssignmentState::Open
                && matches!(&assignment.holder, TaskHolder::Role { role_id } if role_id == &role.id)
        }) {
            mutation.writes.push(TaskWrite::Generation(
                assignment.id.clone(),
                chain::generation(role, row, row.updated_at),
            ));
            chain::event(
                &mut task,
                &mut mutation,
                TaskEventKind::SessionChanged,
                TaskActor::Core,
                row.updated_at,
                TaskEventData {
                    assignment_id: Some(assignment.id.clone()),
                    cause: Some(cause),
                    ..Default::default()
                },
            );
        }
        changes.push((task, mutation));
    }
    Ok(changes)
}

#[derive(Clone, Copy)]
pub(crate) struct Activity {
    pub(crate) latest: Option<Millis>,
    pub(crate) confirmed_idle: bool,
    pub(crate) turn_report: bool,
    pub(crate) waiting: bool,
}

impl Activity {
    fn stopped(
        &self,
        adapter: &Generation,
        at: Millis,
        elapsed: Millis,
        quiet_ms: Millis,
    ) -> Option<TaskWorkerEnded> {
        use TaskWorkerEndedEvidence as Evidence;
        use TaskWorkerEndedReason as Reason;
        if self.waiting || adapter.binding.state == AdapterState::Ended {
            return None;
        }
        let (reason, evidence) = if adapter.binding.state == AdapterState::AtLimit
            && adapter
                .binding
                .limit
                .as_ref()
                .is_some_and(|limit| limit.kind == AdapterLimitKind::UsageLimit)
        {
            (Reason::AtLimit, Evidence::AdapterState)
        } else if elapsed < quiet_ms {
            return None;
        } else if adapter.binding.state == AdapterState::WaitingApproval {
            (Reason::NeedsApproval, Evidence::AdapterState)
        } else {
            let evidence = match adapter.binding.client {
                AccountClient::ClaudeCode if self.confirmed_idle => Evidence::ConfirmedIdle,
                AccountClient::Codex if self.turn_report => Evidence::TurnReport,
                AccountClient::QwenCode | AccountClient::Antigravity
                    if adapter.binding.state == AdapterState::WaitingInput =>
                {
                    Evidence::AdapterState
                }
                _ => Evidence::Quiet,
            };
            (Reason::TurnEnded, evidence)
        };
        Some(TaskWorkerEnded {
            reason,
            evidence,
            at: timestamp(at),
        })
    }
}

pub(crate) fn observe(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    adapter: &Generation,
    activity: &Activity,
    at: Millis,
) -> Result<(), TaskFault> {
    let ids = store
        .task_open_for_generation(terminal, adapter.generation)
        .map_err(|_| internal())?;
    for id in ids {
        let mut task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(current) = task.summary.holder.as_ref() else {
            continue;
        };
        let Some(assignment) = assignments
            .iter()
            .find(|a| a.id == current.assignment_id)
            .filter(|a| {
                a.generations.last().is_some_and(|g| {
                    g.terminal_id == terminal
                        && g.generation == adapter.generation
                        && g.ended_at.is_none()
                })
            })
        else {
            continue;
        };
        let started = assignment
            .generations
            .last()
            .and_then(|g| millis(&g.started_at).ok())
            .unwrap_or(at);
        let state_since = millis(&adapter.binding.state_since).unwrap_or(started);
        // Only this generation's waits interrupt its quiet interval.
        let (waiting, last_wait_end) = service.mail.waits.quiet_activity(
            &adapter.binding.role_id,
            terminal,
            adapter.generation,
        );
        let last = activity
            .latest
            .unwrap_or(started)
            .max(started)
            .max(state_since)
            .max(last_wait_end.unwrap_or(started));
        let activity = Activity {
            waiting: activity.waiting || waiting,
            ..*activity
        };
        let new_end = activity.stopped(
            adapter,
            at,
            at.saturating_sub(last),
            service.worker_ended_quiet_ms,
        );
        let mut mutation = TaskMutation::default();
        if let Some(previous) = &assignment.worker_ended {
            let recorded_at = millis(&previous.at).unwrap_or(at);
            let same_episode = if previous.reason == TaskWorkerEndedReason::AtLimit {
                adapter.binding.state == AdapterState::AtLimit && state_since <= recorded_at
            } else {
                last <= recorded_at
                    && !new_end
                        .as_ref()
                        .is_some_and(|ended| ended.reason == TaskWorkerEndedReason::AtLimit)
            };
            if same_episode {
                continue;
            }
            mutation
                .writes
                .push(TaskWrite::WorkerEnded(assignment.id.clone(), None));
        }
        if let Some(ended) = new_end {
            let result = match ended.reason {
                TaskWorkerEndedReason::Exited => "exited",
                TaskWorkerEndedReason::AtLimit => "at_limit",
                TaskWorkerEndedReason::NeedsApproval => "needs_approval",
                TaskWorkerEndedReason::TurnEnded => "turn_ended",
            };
            mutation
                .writes
                .push(TaskWrite::WorkerEnded(assignment.id.clone(), Some(ended)));
            chain::event(
                &mut task,
                &mut mutation,
                TaskEventKind::WorkerEnded,
                TaskActor::Core,
                at,
                TaskEventData {
                    assignment_id: Some(assignment.id.clone()),
                    ..Default::default()
                },
            );
            chain::notice(
                &mut mutation,
                chain::dispatcher(&assignments, assignment),
                TaskNoticeEvent::WorkerStopped,
                &assignment.id,
                Some(result),
                format!(
                    "{}: the worker stopped ({result}) without returning the task.",
                    task.summary.key
                ),
            );
        }
        if !mutation.writes.is_empty() {
            let since = store.task_max_event().map_err(|_| internal())?;
            store
                .apply(&[Change::MutateTask(&task, &mutation)])
                .map_err(|_| internal())?;
            super::publish(service, store, since);
        }
    }
    Ok(())
}
