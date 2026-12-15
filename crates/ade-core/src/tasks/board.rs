use std::collections::HashSet;

use super::{TaskFault, conflict, invalid, record};
use crate::{
    ipc::{Caller, internal},
    store::{
        Millis, Store,
        tasks::{TaskJournalEntry, TaskRecord},
    },
    supervisor::timestamp,
    wire::tasks::{TaskBoard, TaskBoardAssignee, TaskBoardPatch, TaskEventData, TaskEventKind},
};

pub(super) fn apply(
    store: &Store,
    project: &str,
    board: &mut TaskBoard,
    patch: &TaskBoardPatch,
) -> Result<(), TaskFault> {
    if let Some(assignees) = &patch.assignees {
        if assignees.iter().collect::<HashSet<_>>().len() != assignees.len() {
            return Err(invalid(
                "/args/board/assignees",
                "Choose distinct assignees",
            ));
        }
        for assignee in assignees {
            if let TaskBoardAssignee::Role { id } = assignee
                && store
                    .task_role_project(id)
                    .map_err(|_| internal())?
                    .as_deref()
                    != Some(project)
            {
                return Err(invalid(
                    "/args/board/assignees",
                    "Choose a role in this project",
                ));
            }
        }
        board.assignees.clone_from(assignees);
    }
    if let Some(labels) = &patch.labels {
        if labels.iter().collect::<HashSet<_>>().len() != labels.len()
            || labels.iter().any(|label| {
                label.trim() != label || label.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
            })
        {
            return Err(invalid(
                "/args/board/labels",
                "Use distinct single-line labels without surrounding whitespace",
            ));
        }
        board.labels.clone_from(labels);
    }
    if let Some(status) = patch.status {
        board.status = status;
    }
    if let Some(position) = patch.position {
        board.position = position;
    }
    if let Some(sprint) = &patch.sprint_id {
        board.sprint_id.clone_from(sprint);
    }
    Ok(())
}

pub(crate) fn comment(
    caller: &Caller,
    task: &mut TaskRecord,
    body: &str,
    at: Millis,
) -> Result<TaskJournalEntry, TaskFault> {
    if body.trim().is_empty() || body.len() > 16 * 1024 {
        return Err(invalid(
            "/args/body",
            "Provide a nonblank comment within 16 KiB",
        ));
    }
    activity(
        caller,
        task,
        at,
        TaskEventData {
            comment: Some(body.into()),
            ..TaskEventData::default()
        },
    )
}

pub(crate) fn archive(
    caller: &Caller,
    task: &mut TaskRecord,
    at: Millis,
) -> Result<TaskJournalEntry, TaskFault> {
    let board = task.summary.board.as_mut().ok_or_else(internal)?;
    if board.archived_at.is_some() {
        return Err(conflict("already_archived"));
    }
    board.archived_at = Some(timestamp(at));
    let data = TaskEventData {
        board: Some(board.clone()),
        fields: Some(vec!["board.archived_at".into()]),
        ..TaskEventData::default()
    };
    activity(caller, task, at, data)
}

fn activity(
    caller: &Caller,
    task: &mut TaskRecord,
    at: Millis,
    data: TaskEventData,
) -> Result<TaskJournalEntry, TaskFault> {
    let by = record::actor(caller)?;
    task.summary.updated_at = timestamp(at);
    Ok(TaskJournalEntry {
        kind: TaskEventKind::Updated,
        by,
        at,
        data,
    })
}
