use std::collections::HashSet;

use super::{TaskFault, conflict, invalid, record};
use crate::{
    ipc::{Caller, internal},
    store::{
        Millis, Store,
        tasks::{TaskJournalEntry, TaskMutation, TaskRecord},
    },
    supervisor::timestamp,
    wire::tasks::{
        TaskBoard, TaskBoardAssignee, TaskBoardPatch, TaskBoardStatus, TaskEventData,
        TaskEventKind, TaskRef, TaskUpdateArgs,
    },
};

const MAX_POSITION: u32 = 2_147_483_647;
const POSITION_STEP: u32 = 1024;

#[derive(Clone, Copy)]
pub(super) enum ExecutionMove {
    WorkStarted,
    Closed,
    Reopened,
}

impl ExecutionMove {
    fn destination(self) -> TaskBoardStatus {
        match self {
            Self::WorkStarted | Self::Reopened => TaskBoardStatus::InProgress,
            Self::Closed => TaskBoardStatus::Done,
        }
    }

    fn moves(self, board: &TaskBoard) -> bool {
        use TaskBoardStatus::{Backlog, Done, Todo};
        board.archived_at.is_none()
            && match self {
                Self::WorkStarted => matches!(board.status, Backlog | Todo),
                Self::Closed => board.status != Done,
                Self::Reopened => board.status == Done,
            }
    }

    fn event_matches(self, kind: TaskEventKind) -> bool {
        match self {
            Self::WorkStarted => kind == TaskEventKind::Dispatched,
            Self::Closed => matches!(kind, TaskEventKind::Closed | TaskEventKind::Merged),
            Self::Reopened => kind == TaskEventKind::Reopened,
        }
    }
}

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
        if let Some(id) = sprint {
            super::sprints::validate_membership(store, project, id)?;
        }
        board.sprint_id.clone_from(sprint);
        board.legacy_sprint_id = None;
    }
    if let Some(link) = &patch.pull_request_url {
        board.pull_request_url = link
            .as_deref()
            .map(|link| {
                url::Url::parse(link)
                    .ok()
                    .filter(|url| {
                        url.scheme() == "https"
                            && url.has_host()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.as_str().len() <= 2048
                    })
                    .map(|url| url.to_string())
                    .ok_or_else(|| invalid("/args/board/pull_request_url", "Use an HTTPS link"))
            })
            .transpose()?;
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
        && args.target.is_none()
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
        .task_board_positions(&task.summary.project_id, status, Some(id))
        .map_err(|_| internal())?;
    let index = match before {
        None => lane.len(),
        Some(before) => lane
            .iter()
            .position(|(id, _)| id == before)
            .ok_or_else(|| conflict("board_position_changed"))?,
    };
    let placement = ranks(lane, index, 1)?;
    patch.position = placement.inserted.into_iter().next();
    let mut changes = Vec::new();
    for (id, position) in placement.neighbors {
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

/// Append execution moves together so a merge of several tasks has one
/// placement plan. The task mutations, rank changes and receipt commit together.
pub(super) fn follow_execution<'a>(
    store: &Store,
    changes: impl IntoIterator<Item = (&'a mut TaskRecord, &'a mut TaskMutation)>,
    execution: ExecutionMove,
    at: Millis,
) -> Result<(), TaskFault> {
    let mut changes: Vec<_> = changes.into_iter().collect();
    let moving = changes
        .iter()
        .filter(|(task, _)| {
            task.summary
                .board
                .as_ref()
                .is_some_and(|board| execution.moves(board))
        })
        .count();
    if moving == 0 {
        return Ok(());
    }
    let status = execution.destination();
    let lane = store
        .task_board_positions(&changes[0].0.summary.project_id, status, None)
        .map_err(|_| internal())?;
    let end = lane.len();
    let placement = ranks(lane, end, moving)?;
    let mut inserted = placement.inserted.into_iter();
    let mut neighbors = placement.neighbors;
    for (task, mutation) in &mut changes {
        let Some(board) = &mut task.summary.board else {
            continue;
        };
        let fields = if execution.moves(board) {
            board.status = status;
            board.position = inserted.next().ok_or_else(internal)?;
            vec!["board.status".into(), "board.position".into()]
        } else if let Some(index) = neighbors.iter().position(|(id, _)| id == &task.summary.id) {
            board.position = neighbors.remove(index).1;
            vec!["board.position".into()]
        } else {
            continue;
        };
        let event = mutation
            .events
            .iter_mut()
            .find(|event| execution.event_matches(event.kind))
            .ok_or_else(internal)?;
        event.data.board = Some(board.clone());
        event
            .data
            .fields
            .get_or_insert_with(Vec::new)
            .extend(fields);
    }
    changes[0].1.board_ranks = neighbors
        .into_iter()
        .map(|(id, rank)| (id, rank, at))
        .collect();
    Ok(())
}

struct Placement {
    inserted: Vec<u32>,
    neighbors: Vec<(String, u32)>,
}

fn ranks(lane: Vec<(String, u32)>, index: usize, count: usize) -> Result<Placement, TaskFault> {
    debug_assert!(count > 0 && (count == 1 || index == lane.len()));
    let low = index.checked_sub(1).map_or(-1, |i| i64::from(lane[i].1));
    let high = lane
        .get(index)
        .map_or(i64::from(MAX_POSITION) + 1, |(_, rank)| i64::from(*rank));
    let count_i64 = i64::try_from(count).map_err(|_| internal())?;
    if high - low > count_i64 {
        let mut inserted = Vec::with_capacity(count);
        if index == lane.len() {
            let mut low = low;
            for remaining in (1..=count_i64).rev() {
                low = (low + i64::from(POSITION_STEP)).min(high - remaining);
                inserted.push(u32::try_from(low).map_err(|_| internal())?);
            }
        } else {
            inserted.push(u32::try_from(low + (high - low) / 2).map_err(|_| internal())?);
        }
        return Ok(Placement {
            inserted,
            neighbors: Vec::new(),
        });
    }
    let slots = u32::try_from(lane.len() + count).map_err(|_| internal())?;
    let stride = (MAX_POSITION / slots).min(POSITION_STEP);
    if stride == 0 {
        return Err(conflict("board_column_full"));
    }
    let rank = |i| u32::try_from(i).map(|i| i * stride).map_err(|_| internal());
    let inserted = (index..index + count).map(rank).collect::<Result<_, _>>()?;
    let mut neighbors = Vec::new();
    for (i, (id, previous)) in lane.into_iter().enumerate() {
        let position = rank(i + if i >= index { count } else { 0 })?;
        if position != previous {
            neighbors.push((id, position));
        }
    }
    Ok(Placement {
        inserted,
        neighbors,
    })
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

pub(super) fn activity(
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
