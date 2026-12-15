//! Sprint lifecycle and completion planning under the store lock.

use chrono::NaiveDate;
use serde_json::json;
use uuid::Uuid;

use super::{TaskFault, board, conflict, invalid, missing, record};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        Change, Millis, Store,
        tasks::{TaskJournalEntry, TaskRecord},
    },
    supervisor::{Service, timestamp},
    wire::{
        common::ErrorCode,
        events::SubscriptionData,
        sprints::*,
        tasks::{TaskBoardStatus, TaskEventData, TaskRef},
    },
};

pub(crate) fn find(
    store: &Store,
    caller: &Caller,
    op: &str,
    project: &str,
    id: &str,
) -> Result<Sprint, TaskFault> {
    store
        .sprint(project, id)
        .map_err(|_| internal())?
        .ok_or_else(|| missing(caller, op, "sprint", id))
}

pub(super) fn validate_membership(store: &Store, project: &str, id: &str) -> Result<(), TaskFault> {
    let sprint = store
        .sprint(project, id)
        .map_err(|_| internal())?
        .ok_or_else(|| invalid("/args/board/sprint_id", "Choose a sprint in this project"))?;
    if sprint.state == SprintState::Completed {
        return Err(conflict("sprint_completed"));
    }
    Ok(())
}

pub(crate) fn create(args: &SprintCreateArgs) -> Result<Sprint, TaskFault> {
    let mut details = args.details.clone();
    validate_details(&mut details, "/args")?;
    Ok(Sprint {
        id: Uuid::now_v7().to_string(),
        project_id: args.project_id.clone(),
        state: SprintState::Planned,
        details,
        outcome: None,
    })
}

pub(crate) fn update(sprint: &mut Sprint, patch: &SprintPatch) -> Result<(), TaskFault> {
    if sprint.state == SprintState::Completed {
        return Err(conflict("sprint_completed"));
    }
    for (name, value) in [
        (&mut sprint.details.name, &patch.name),
        (&mut sprint.details.start_date, &patch.start_date),
        (&mut sprint.details.end_date, &patch.end_date),
        (&mut sprint.details.goal, &patch.goal),
    ] {
        if let Some(value) = value {
            name.clone_from(value);
        }
    }
    validate_details(&mut sprint.details, "/args/patch")
}

fn validate_details(details: &mut SprintDetails, pointer: &str) -> Result<(), TaskFault> {
    let name = details.name.trim();
    if name.is_empty()
        || name.chars().count() > 120
        || name.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    {
        return Err(invalid(
            &format!("{pointer}/name"),
            "Use a single-line sprint name of up to 120 characters",
        ));
    }
    details.name = name.to_owned();
    if details.goal.chars().count() > 4096 {
        return Err(invalid(
            &format!("{pointer}/goal"),
            "Use up to 4,096 characters for the sprint goal",
        ));
    }
    let date = |field: &str, value: &str| {
        NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()
            .filter(|date| {
                date.format("%Y-%m-%d").to_string() == value && !value.starts_with("0000")
            })
            .ok_or_else(|| {
                invalid(
                    &format!("{pointer}/{field}"),
                    "Use a calendar date in YYYY-MM-DD form",
                )
            })
    };
    let start = date("start_date", &details.start_date)?;
    let end = date("end_date", &details.end_date)?;
    if end < start {
        return Err(invalid(
            &format!("{pointer}/end_date"),
            "End the sprint on or after its start date",
        ));
    }
    Ok(())
}

pub(crate) fn start(store: &Store, sprint: &mut Sprint) -> Result<(), TaskFault> {
    if sprint.state != SprintState::Planned {
        return Err(conflict("sprint_not_planned"));
    }
    if store
        .active_sprint(&sprint.project_id)
        .map_err(|_| internal())?
    {
        return Err(conflict("sprint_already_active"));
    }
    sprint.state = SprintState::Active;
    Ok(())
}

pub(crate) struct Rollover {
    pub sprint: Sprint,
    pub preview: SprintPreview,
    outcome: SprintOutcome,
}

pub(crate) struct CompletedSprint {
    pub sprint: Sprint,
    pub moves: Vec<(TaskRecord, TaskJournalEntry)>,
}

pub(crate) fn rollover(
    store: &Store,
    caller: &Caller,
    op: &str,
    args: &SprintPreviewArgs,
) -> Result<Rollover, TaskFault> {
    let sprint = find(store, caller, op, &args.project_id, &args.sprint_id)?;
    if sprint.state != SprintState::Active {
        return Err(conflict("sprint_not_active"));
    }
    if let Some(destination) = &args.destination_id {
        let planned = store
            .sprint(&args.project_id, destination)
            .map_err(|_| internal())?
            .is_some_and(|sprint| sprint.state == SprintState::Planned);
        if !planned {
            return Err(invalid(
                "/args/destination_id",
                "Choose a planned sprint in this project or the backlog",
            ));
        }
    }
    let scope = store
        .sprint_scope(&args.project_id, &sprint.id)
        .map_err(|_| internal())?;
    let mut tasks = Vec::new();
    let mut staying = Vec::new();
    let outcomes = scope
        .into_iter()
        .map(|member| {
            let outcome = if member.task.status == TaskBoardStatus::Done {
                staying.push(SprintStayingTask {
                    task: member.task.clone(),
                    reason: SprintStayReason::Done,
                });
                SprintTaskOutcome::Done
            } else if member.archived {
                staying.push(SprintStayingTask {
                    task: member.task.clone(),
                    reason: SprintStayReason::Archived,
                });
                SprintTaskOutcome::Archived
            } else {
                tasks.push(member.task.clone());
                SprintTaskOutcome::Moved {
                    destination_id: args.destination_id.clone(),
                }
            };
            SprintOutcomeTask {
                task: member.task,
                outcome: Some(outcome),
            }
        })
        .collect();
    let ids: Vec<_> = tasks.iter().map(|task| task.task_id.as_str()).collect();
    let input =
        serde_json::to_vec(&(&sprint.id, &args.destination_id, ids)).map_err(|_| internal())?;
    let token = crate::homes::hashing::sha256_hex(&input);
    Ok(Rollover {
        preview: SprintPreview {
            sprint_id: sprint.id.clone(),
            destination_id: args.destination_id.clone(),
            tasks,
            staying,
            preview_token: token,
        },
        sprint,
        outcome: SprintOutcome {
            destination_id: args.destination_id.clone(),
            tasks: outcomes,
        },
    })
}

impl Rollover {
    pub(crate) fn complete(
        self,
        store: &Store,
        caller: &Caller,
        token: &str,
        at: Millis,
    ) -> Result<CompletedSprint, TaskFault> {
        let Self {
            mut sprint,
            preview,
            outcome,
        } = self;
        if token != preview.preview_token {
            return Err(error(
                ErrorCode::Conflict,
                "The tasks to move have changed. Check the new preview.",
                false,
                json!({"reason":"sprint_preview_changed", "preview":preview}),
            ));
        }
        let moves = preview
            .tasks
            .into_iter()
            .map(|row| {
                let mut task = store
                    .task(&TaskRef::Id {
                        task_id: row.task_id,
                    })
                    .map_err(|_| internal())?
                    .ok_or_else(internal)?;
                let board = task.summary.board.as_mut().ok_or_else(internal)?;
                board.sprint_id.clone_from(&preview.destination_id);
                let data = TaskEventData {
                    board: Some(board.clone()),
                    fields: Some(vec!["board.sprint_id".into()]),
                    ..TaskEventData::default()
                };
                let entry = board::activity(caller, &mut task, at, data)?;
                Ok((task, entry))
            })
            .collect::<Result<Vec<_>, TaskFault>>()?;
        sprint.state = SprintState::Completed;
        sprint.outcome = Some(outcome);
        Ok(CompletedSprint { sprint, moves })
    }
}

pub(crate) fn event(
    caller: &Caller,
    sprint: &Sprint,
    action: SprintAction,
    at: Millis,
) -> Result<SprintEvent, TaskFault> {
    Ok(SprintEvent {
        action,
        by: record::actor(caller)?,
        at: timestamp(at),
        details: sprint.details.clone(),
    })
}

/// A task-board write affects one project's sprint membership, even when
/// completion updates many task records in the same transaction.
pub(crate) fn publish_changes(service: &Service, changes: &[Change<'_>]) {
    let mut membership_project = None;
    for change in changes {
        match change {
            Change::PutSprint(sprint, event) => service.hub.publish(
                SubscriptionData::SprintChanged {
                    project_id: sprint.project_id.clone(),
                    sprint_id: sprint.id.clone(),
                    action: event.action,
                },
                None,
            ),
            Change::InsertTask(task, ..)
                if task
                    .summary
                    .board
                    .as_ref()
                    .is_some_and(|board| board.sprint_id.is_some()) =>
            {
                membership_project = Some(&task.summary.project_id);
            }
            Change::UpdateTask(task, entry)
                if entry.data.fields.as_ref().is_some_and(|fields| {
                    fields.iter().any(|field| field == "board.sprint_id")
                }) =>
            {
                membership_project = Some(&task.summary.project_id);
            }
            _ => {}
        }
    }
    if let Some(project_id) = membership_project {
        service.hub.publish(
            SubscriptionData::SprintMembershipChanged {
                project_id: project_id.clone(),
            },
            None,
        );
    }
}
