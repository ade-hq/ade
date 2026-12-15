use std::collections::HashSet;

use super::{TaskFault, conflict, invalid, record};
use crate::{
    ipc::{Caller, internal},
    store::{
        Millis, Store,
        tasks::{TaskJournalEntry, TaskRecord},
    },
    supervisor::timestamp,
    wire::tasks::{
        TaskBoard, TaskBoardAssignee, TaskBoardPatch, TaskEventData, TaskEventKind, TaskRef,
        TaskUpdateArgs,
    },
};

const MAX_POSITION: u32 = 2_147_483_647;
const POSITION_STEP: u32 = 1024;

pub(super) fn apply(
    store: &Store,
    project: &str,
    board: &mut TaskBoard,
    patch: &TaskBoardPatch,
) -> Result<(), TaskFault> {
    if let Some(assignees) = &patch.assignees {
        let identities = assignees
            .iter()
            .map(|assignee| match assignee {
                TaskBoardAssignee::Person { id, .. } => (false, id),
                TaskBoardAssignee::Role { id } => (true, id),
            })
            .collect::<HashSet<_>>();
        if identities.len() != assignees.len() {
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
    if let Some(link) = &patch.pull_request_url {
        if let Some(link) = link
            && !url::Url::parse(link).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
        {
            return Err(invalid("/args/board/pull_request_url", "Use an HTTPS link"));
        }
        board.pull_request_url.clone_from(link);
    }
    Ok(())
}

pub(super) fn placement_only(args: &TaskUpdateArgs) -> bool {
    args.board_before_id.is_some()
        && args.board.as_ref().is_some_and(|patch| {
            patch.assignees.is_none()
                && patch.labels.is_none()
                && patch.sprint_id.is_none()
                && patch.pull_request_url.is_none()
        })
        && args.parent_id.is_none()
        && args.title.is_none()
        && args.kind.is_none()
        && args.body.is_none()
        && args.head.is_none()
        && args.add_words.is_none()
        && args.worktree_id.is_none()
        && args.stacked_on.is_none()
        && args.max_review_rounds.is_none()
}

/// Resolve the requested slot while the store lock is held. Only a full gap
/// needs new ranks for the surrounding tasks, all in the move's transaction.
pub(crate) fn place(
    store: &Store,
    caller: &Caller,
    task: &TaskRecord,
    args: &mut TaskUpdateArgs,
    at: Millis,
) -> Result<Vec<(TaskRecord, TaskJournalEntry)>, TaskFault> {
    let Some(before) = &args.board_before_id else {
        return Ok(Vec::new());
    };
    let patch = args
        .board
        .as_mut()
        .filter(|patch| patch.position.is_none())
        .ok_or_else(|| invalid("/args/board", "Choose a column for this move"))?;
    let status = patch
        .status
        .ok_or_else(|| invalid("/args/board/status", "Choose a column for this move"))?;
    if task
        .summary
        .board
        .as_ref()
        .is_some_and(|board| board.archived_at.is_some())
    {
        return Err(conflict("task_archived"));
    }
    let id = &task.summary.id;
    let lane = store
        .task_board_positions(&task.summary.project_id, status, id)
        .map_err(|_| internal())?;
    let index = match before {
        None => lane.len(),
        Some(before) => lane
            .iter()
            .position(|(id, _)| id == before)
            .ok_or_else(|| conflict("board_position_changed"))?,
    };
    let low = index.checked_sub(1).map_or(-1, |i| i64::from(lane[i].1));
    let high = lane
        .get(index)
        .map_or(i64::from(MAX_POSITION) + 1, |(_, rank)| i64::from(*rank));
    if high - low > 1 {
        let rank = if index == lane.len() {
            (low + i64::from(POSITION_STEP)).min(high - 1)
        } else {
            low + (high - low) / 2
        };
        patch.position = Some(u32::try_from(rank).map_err(|_| internal())?);
        return Ok(Vec::new());
    }
    let slots = u32::try_from(lane.len() + 1).map_err(|_| internal())?;
    let stride = (MAX_POSITION / slots).min(POSITION_STEP);
    if stride == 0 {
        return Err(conflict("board_column_full"));
    }
    let rank = |i| u32::try_from(i).map(|i| i * stride).map_err(|_| internal());
    patch.position = Some(rank(index)?);
    let mut changes = Vec::new();
    for (i, (id, previous)) in lane.into_iter().enumerate() {
        let position = rank(i + usize::from(i >= index))?;
        if position == previous {
            continue;
        }
        let mut neighbor = store
            .task(&TaskRef::Id { task_id: id })
            .map_err(|_| internal())?
            .ok_or_else(internal)?;
        let board = neighbor.summary.board.as_mut().ok_or_else(internal)?;
        board.position = position;
        let data = TaskEventData {
            board: Some(board.clone()),
            fields: Some(vec!["board.position".into()]),
            ..TaskEventData::default()
        };
        let entry = activity(caller, &mut neighbor, at, data)?;
        changes.push((neighbor, entry));
    }
    Ok(changes)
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
    task.summary.comment_count = task.summary.comment_count.map(|count| count + 1);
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
