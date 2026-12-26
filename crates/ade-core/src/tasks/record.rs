use std::collections::HashSet;

use serde_json::json;
use uuid::Uuid;

use super::{
    TaskFault, board, caller_holder, denied, invalid, is_solo, missing, project, require_planner,
};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        Episode, EpisodeState, Millis, Store,
        tasks::{TaskJournalEntry, TaskRecord, millis, step},
    },
    strictness::{self, Link, Steps},
    supervisor::timestamp,
    wire::{
        agents::{RecoveryAuthority, RecoveryState},
        common::ErrorCode,
        control::ControlSet,
        tasks::{
            TaskActor, TaskAssignment, TaskAssignmentState, TaskBoard, TaskCiState, TaskCreateArgs,
            TaskCurrentHolder, TaskDetail, TaskErrorCode, TaskEventData, TaskEventKind, TaskHolder,
            TaskPolicy, TaskPurpose, TaskRef, TaskResult, TaskState, TaskStatus, TaskStep,
            TaskSummary, TaskTarget, TaskUpdateArgs, TaskWorkerEndedReason,
        },
        terminals::State,
    },
};

const MAX_KEY_NUMBER: u64 = 9_999_999;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_WORDS: usize = 50;

pub(crate) fn find(
    store: &Store,
    caller: &Caller,
    op: &str,
    reference: &TaskRef,
) -> Result<TaskRecord, TaskFault> {
    let id = match reference {
        TaskRef::Key { project_id, key } => {
            project(store, caller, op, project_id)?;
            key
        }
        TaskRef::Id { task_id } => task_id,
    };
    let task = store
        .task(reference)
        .map_err(|_| internal())?
        .ok_or_else(|| missing(caller, op, "task", id))?;
    project(store, caller, op, &task.summary.project_id)?;
    Ok(task)
}

/// Whoever reads the task of an agent gets what its row says while adehq brings it back at a
/// reset: the time, and the account where that is another one than the stopped agent's
/// (recovery.md, "Limits and resets"), also where the record only says that the agent ended. The
/// stored record keeps what the stop itself said.
fn reads_as_the_row(store: &Store, assignment: &mut TaskAssignment) -> Result<(), TaskFault> {
    use TaskWorkerEndedReason as Reason;
    let TaskHolder::Role { role_id } = &assignment.holder else {
        return Ok(());
    };
    let open = assignment.state == TaskAssignmentState::Open;
    let Some(ended) = assignment.worker_ended.as_mut().filter(|ended| {
        open && matches!(
            ended.reason,
            Reason::AtLimit
                | Reason::GateStop
                | Reason::NoAccount
                | Reason::LimitReset
                | Reason::Exited
        )
    }) else {
        return Ok(());
    };
    let waiting = store
        .open_episode(role_id)
        .map_err(|_| internal())?
        .filter(|episode| episode.state == EpisodeState::Waiting);
    let now = crate::supervisor::now();
    let named = waiting
        .as_ref()
        .and_then(|episode| Some((episode, episode.names_reset(now)?)));
    let timed = named.is_some();
    if let Some((episode, next)) = named {
        let stopped = store
            .claude_account(&episode.terminal_id, episode.generation)
            .map_err(|_| internal())?;
        let same = stopped.is_some_and(|stopped| stopped.account_id == next.account_id);
        ended.until = Some(timestamp(next.at));
        ended.until_account_id = (!same).then(|| next.account_id.clone());
        ended.goes_on = Some(true);
        ended.wait_over = None;
        ended.try_failed = None;
    } else {
        // No row yet, no tab left, or a row without a time: a time that has passed does not stand
        // in for it. One that was waited out says so itself.
        let passed = |at: &str| millis(at).is_ok_and(|at| at <= now);
        if ended.goes_on == Some(true)
            && ended.wait_over != Some(true)
            && ended.until.as_deref().is_some_and(passed)
        {
            ended.until = None;
        }
    }
    // A limit's words promise nothing by themselves: whoever reads the task is told what the row
    // says.
    if ended.reason == Reason::AtLimit
        && ended.wait_over != Some(true)
        && ended.try_failed != Some(true)
        && let Some(episode) = &waiting
        && row_says_starts_again(store, episode, now)?
    {
        ended.starts_again = Some(true);
        // The wait has judged and its row names no time: one that the stop counted by itself,
        // such as the length of a window without a reset, is not promised beside the row.
        if !timed && episode.wait_reason.is_some() {
            ended.until = None;
        }
    }
    Ok(())
}

/// Whether the row of a stopped agent says at this moment that adehq starts it again: what the row
/// is made of, read as the window reads it (ui/src/core/comes-back.ts). The episode is a waiting one.
fn row_says_starts_again(store: &Store, episode: &Episode, now: Millis) -> Result<bool, TaskFault> {
    let Some(row) = store
        .role_recovery_view(&episode.role_id)
        .map_err(|_| internal())?
    else {
        return Ok(false);
    };
    let by_adehq = row.state == RecoveryState::Waiting && row.authority == RecoveryAuthority::Ade;
    let says = match row.waiting.as_deref() {
        // For these the row asks for a person.
        Some(reason) => !matches!(
            reason,
            "project_paused" | "invalid_pick_policy" | "session_open" | "sign_in" | "try_failed"
        ),
        // Without a reason or a time to come the row says that the start is under way.
        None => episode.due_at.is_some_and(|due| due > now),
    };
    let down = store
        .terminal(&episode.terminal_id)
        .map_err(|_| internal())?
        .is_some_and(|tab| matches!(tab.state, State::Exited | State::Lost));
    Ok(by_adehq && says && down)
}

pub(crate) fn detail(store: &Store, task: TaskRecord) -> Result<TaskDetail, TaskFault> {
    let policy = strictness::in_force(store, &task)?.policy;
    let checks = task
        .summary
        .head
        .as_deref()
        .map(|head| store.ci_history(&task.summary.project_id, head))
        .transpose()
        .map_err(|_| internal())?
        .unwrap_or_default();
    let merge = store.task_merge(&task).map_err(|_| internal())?;
    let mut assignments = store
        .task_assignments(&task.summary.id)
        .map_err(|_| internal())?;
    for assignment in &mut assignments {
        reads_as_the_row(store, assignment)?;
    }
    Ok(TaskDetail {
        max_review_rounds: task.max_review_rounds.unwrap_or(policy.max_review_rounds),
        assignments,
        queued_dispatches: store
            .task_dispatches(&task.summary.id)
            .map_err(|_| internal())?,
        summary: task.summary,
        body: task.body,
        words: task.words,
        created_by: task.created_by,
        close: task.close,
        earlier_closes: task.earlier_closes,
        reviews: Vec::new(),
        verifications: Vec::new(),
        findings: Vec::new(),
        same_maker: Vec::new(),
        checks,
        merge,
    })
}

pub(crate) struct CreatedTask {
    pub record: TaskRecord,
    pub next: u64,
    pub journal: TaskJournalEntry,
}

#[cfg(test)]
pub(crate) fn create(
    store: &Store,
    caller: &Caller,
    policy: &TaskPolicy,
    args: &TaskCreateArgs,
    at: Millis,
) -> Result<CreatedTask, TaskFault> {
    create_for(store, caller, policy, args, None, at)
}

/// `target`: what `target::named` made of the branch in the arguments.
pub(crate) fn create_for(
    store: &Store,
    caller: &Caller,
    policy: &TaskPolicy,
    args: &TaskCreateArgs,
    target: Option<TaskTarget>,
    at: Millis,
) -> Result<CreatedTask, TaskFault> {
    const OP: &str = "task.create";
    require_planner(caller, OP)?;
    if let Some(parent_id) = &args.parent_id {
        let parent = linked_task(
            store,
            caller,
            OP,
            &args.project_id,
            parent_id,
            "/args/parent_id",
        )?;
        require_open(&parent)?;
    }
    if let Some(stacked_on) = &args.stacked_on {
        linked_task(
            store,
            caller,
            OP,
            &args.project_id,
            stacked_on,
            "/args/stacked_on",
        )?;
    }
    let judged = Steps::over(store, &args.project_id, policy.clone())
        .and_then(|steps| {
            let own = Link {
                target: target.clone(),
                strictness: None,
            };
            steps.under(store, args.parent_id.as_deref(), own)
        })
        .map_err(|_| internal())?;
    validate_rounds(caller, OP, &judged.policy, args.max_review_rounds)?;
    validate_title(&args.title)?;
    let body = args.body.clone().unwrap_or_default();
    validate_body(&body)?;
    let (key, next) = allocate_key(store, policy, args)?;
    let by = actor(caller)?;
    let mut board = TaskBoard::default();
    if let Some(patch) = &args.board {
        board::apply(store, &args.project_id, &mut board, patch)?;
    }
    let holder = if is_solo(store, &args.project_id)? {
        None
    } else {
        initial_assignment(store, caller, &args.project_id, at)?
    };
    let status = if let Some(TaskHolder::Role { role_id }) =
        holder.as_ref().map(|current| &current.holder)
        && store
            .role(role_id)
            .map_err(|_| internal())?
            .is_some_and(|role| {
                matches!(
                    role.state,
                    crate::wire::agents::AdapterRoleState::Starting
                        | crate::wire::agents::AdapterRoleState::Running
                )
            }) {
        TaskStatus::Working
    } else {
        TaskStatus::Waiting
    };
    let journal = TaskJournalEntry {
        kind: TaskEventKind::Created,
        by: by.clone(),
        at,
        data: TaskEventData {
            assignment_id: holder.as_ref().map(|current| current.assignment_id.clone()),
            board: args.board.as_ref().map(|_| board.clone()),
            ..TaskEventData::default()
        },
    };
    let mut created = CreatedTask {
        record: TaskRecord {
            opened_at: at,
            summary: TaskSummary {
                id: Uuid::now_v7().to_string(),
                project_id: args.project_id.clone(),
                key,
                title: args.title.clone(),
                kind: args.kind,
                state: TaskState::Open,
                step: holder
                    .as_ref()
                    .map_or(TaskStep::Pm, |current| step(current.purpose)),
                status,
                board: Some(board),
                comment_count: Some(0),
                holder,
                parent_id: args.parent_id.clone(),
                worktree_id: None,
                branch: None,
                head: None,
                report_id: None,
                stacked_on: args.stacked_on.clone(),
                review: None,
                ci: TaskCiState::None,
                ci_reason: None,
                ci_standing: None,
                ci_told: None,
                outcome: None,
                not_done: None,
                target: None,
                strictness: None,
                created_at: timestamp(at),
                updated_at: timestamp(at),
            },
            body,
            words: args.words.clone().unwrap_or_default(),
            max_review_rounds: args.max_review_rounds,
            own_target: target,
            own_strictness: None,
            created_by: by,
            close: None,
            earlier_closes: Vec::new(),
        },
        next,
        journal,
    };
    judged.show(&mut created.record.summary);
    Ok(created)
}

fn initial_assignment(
    store: &Store,
    caller: &Caller,
    project_id: &str,
    at: Millis,
) -> Result<Option<TaskCurrentHolder>, TaskFault> {
    let assignment = match caller {
        Caller::Owner => store
            .task_planning_holder(project_id, at)
            .map_err(|_| internal())?,
        _ => caller_holder(caller).zip(match caller.seat() {
            Some(ControlSet::Pm) => Some(TaskPurpose::Plan),
            Some(ControlSet::Lead) => Some(TaskPurpose::Lead),
            _ => None,
        }),
    };
    Ok(assignment.map(|(holder, purpose)| TaskCurrentHolder {
        holder,
        purpose,
        assignment_id: Uuid::now_v7().to_string(),
    }))
}

fn allocate_key(
    store: &Store,
    policy: &TaskPolicy,
    args: &TaskCreateArgs,
) -> Result<(String, u64), TaskFault> {
    let next = store.task_next(&args.project_id).map_err(|_| internal())?;
    let number = if let Some(key) = &args.key {
        let number = key
            .split_once('-')
            .and_then(|(prefix, number)| (prefix == policy.prefix).then_some(number))
            .and_then(|number| number.parse::<u64>().ok())
            .filter(|number| (1..=MAX_KEY_NUMBER).contains(number))
            .ok_or_else(|| invalid("/args/key", "Use the project's prefix and a task number"))?;
        if store
            .task_key_exists(&args.project_id, key)
            .map_err(|_| internal())?
        {
            return Err(error(
                ErrorCode::AlreadyExists,
                "The task key is already in use",
                false,
                json!({"kind": "task", "id": key, "project_id": args.project_id}),
            ));
        }
        number
    } else {
        if next > MAX_KEY_NUMBER {
            return Err(error(
                ErrorCode::Conflict,
                "The project's task numbers are exhausted",
                false,
                json!({"reason": "task_number_exhausted"}),
            ));
        }
        next
    };
    Ok((format!("{}-{number}", policy.prefix), next.max(number + 1)))
}

pub(crate) fn update(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskUpdateArgs,
    at: Millis,
) -> Result<Option<TaskJournalEntry>, TaskFault> {
    update_for(store, caller, task, args, None, at)
}

/// `target`: what `target::named` made of the branch in the arguments.
pub(crate) fn update_for(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskUpdateArgs,
    target: Option<Option<TaskTarget>>,
    at: Millis,
) -> Result<Option<TaskJournalEntry>, TaskFault> {
    const OP: &str = "task.update";
    require_planner(caller, OP)?;
    let by = actor(caller)?;
    if let Some(holder) = caller_holder(caller)
        && !is_solo(store, &task.summary.project_id)?
        && !same_creator(&by, &task.created_by)
        && !store
            .task_has_planning_assignment(&task.summary.id, &holder)
            .map_err(|_| internal())?
    {
        return Err(error(
            TaskErrorCode::NotHolder.into(),
            "The caller does not hold a planning assignment for this task",
            false,
            json!({"holder": task.summary.holder.as_ref().map(|current| &current.holder)}),
        ));
    }
    if !board::placement_only(args) {
        require_open(task)?;
    }
    // What a role may not loosen: work that is under way, also in a part of this task.
    let held = if !matches!(caller, Caller::Owner)
        && (target.is_some() || args.kind.is_some() || args.parent_id.is_some())
        && store.given_out(&task.summary.id).map_err(|_| internal())?
    {
        Some(strictness::in_force(store, task)?)
    } else {
        None
    };
    let mut fields = Vec::new();
    let summary = &mut task.summary;
    let mut board_change = None;
    if let Some(patch) = &args.board {
        let current = summary.board.as_mut().ok_or_else(internal)?;
        let mut updated = current.clone();
        board::apply(store, &summary.project_id, &mut updated, patch)?;
        if *current != updated {
            if current.status != updated.status {
                fields.push("board.status".into());
            } else if current.position != updated.position {
                fields.push("board.position".into());
            }
            if current.sprint_id != updated.sprint_id {
                fields.push("board.sprint_id".into());
            }
            board_change = Some(updated.clone());
            replace(current, updated, "board", &mut fields);
        }
    }
    if let Some(parent) = &args.parent_id
        && parent != &summary.parent_id
    {
        let mut link = parent.clone();
        let mut seen = HashSet::from([summary.id.clone()]);
        while let Some(id) = link {
            if !seen.insert(id.clone()) {
                return Err(invalid(
                    "/args/parent_id",
                    "Task parents cannot be circular",
                ));
            }
            let candidate = linked_task(
                store,
                caller,
                OP,
                &summary.project_id,
                &id,
                "/args/parent_id",
            )?;
            if parent.as_ref() == Some(&id) {
                require_open(&candidate)?;
            }
            link = candidate.summary.parent_id;
        }
        replace(
            &mut summary.parent_id,
            parent.clone(),
            "parent_id",
            &mut fields,
        );
    }
    if let Some(title) = &args.title {
        validate_title(title)?;
        replace(&mut summary.title, title.clone(), "title", &mut fields);
    }
    if let Some(kind) = args.kind {
        replace(&mut summary.kind, kind, "kind", &mut fields);
    }
    if let Some(body) = &args.body {
        validate_body(body)?;
        replace(&mut task.body, body.clone(), "body", &mut fields);
    }
    if let Some(words) = &args.add_words {
        if task.words.len() + words.len() > MAX_WORDS {
            return Err(invalid(
                "/args/add_words",
                "A task can keep up to 50 quotes",
            ));
        }
        task.words.extend_from_slice(words);
        fields.push("words".into());
    }
    if let Some(worktree_id) = &args.worktree_id {
        let worktree = store
            .worktree(worktree_id)
            .map_err(|_| internal())?
            .filter(|worktree| worktree.project_id == summary.project_id)
            .ok_or_else(|| missing(caller, OP, "worktree", worktree_id))?;
        replace(
            &mut summary.worktree_id,
            Some(worktree.id),
            "worktree_id",
            &mut fields,
        );
        replace(&mut summary.branch, worktree.branch, "branch", &mut fields);
    }
    if let Some(head) = &args.head {
        replace(&mut summary.head, Some(head.clone()), "head", &mut fields);
        replace(&mut summary.report_id, None, "report_id", &mut fields);
    }
    if let Some(stacked_on) = &args.stacked_on {
        if let Some(id) = stacked_on {
            let mut link = Some(id.clone());
            while let Some(id) = link {
                if id == summary.id {
                    return Err(invalid(
                        "/args/stacked_on",
                        "Task stacks cannot be circular",
                    ));
                }
                link = linked_task(
                    store,
                    caller,
                    OP,
                    &summary.project_id,
                    &id,
                    "/args/stacked_on",
                )?
                .summary
                .stacked_on;
            }
        }
        replace(
            &mut summary.stacked_on,
            stacked_on.clone(),
            "stacked_on",
            &mut fields,
        );
    }
    if let Some(target) = target {
        replace(&mut task.own_target, target, "target", &mut fields);
    }
    if let Some(rounds) = args.max_review_rounds {
        let policy = strictness::in_force(store, task)?.policy;
        validate_rounds(caller, OP, &policy, Some(rounds))?;
        replace(
            &mut task.max_review_rounds,
            Some(rounds),
            "max_review_rounds",
            &mut fields,
        );
    }
    if fields.is_empty() {
        return Ok(None);
    }
    if let Some(held) = held
        && strictness::in_force(store, task)?.looser_than(&held)
    {
        return Err(denied(caller, OP, "owner_only"));
    }
    task.summary.updated_at = timestamp(at);
    strictness::show(store, task).map_err(|_| internal())?;
    Ok(Some(TaskJournalEntry {
        kind: TaskEventKind::Updated,
        by,
        at,
        data: TaskEventData {
            fields: Some(fields),
            board: board_change,
            ..TaskEventData::default()
        },
    }))
}

pub(crate) fn result(task: &TaskRecord, assignment_id: Option<String>) -> TaskResult {
    TaskResult {
        task: task.summary.clone(),
        queued_dispatch: None,
        assignment_id,
        receipt_id: None,
    }
}

fn replace<T: PartialEq>(field: &mut T, value: T, name: &str, fields: &mut Vec<String>) {
    if *field != value {
        *field = value;
        fields.push(name.into());
    }
}

pub(super) fn linked_task(
    store: &Store,
    caller: &Caller,
    op: &str,
    project_id: &str,
    id: &str,
    pointer: &str,
) -> Result<TaskRecord, TaskFault> {
    let task = store
        .task(&TaskRef::Id { task_id: id.into() })
        .map_err(|_| internal())?
        .ok_or_else(|| missing(caller, op, "task", id))?;
    if task.summary.project_id != project_id {
        return Err(if matches!(caller, Caller::Owner) {
            invalid(pointer, "Choose a task in the same project")
        } else {
            denied(caller, op, "outside_scope")
        });
    }
    Ok(task)
}

pub(crate) fn require_open(task: &TaskRecord) -> Result<(), TaskFault> {
    if task.summary.state == TaskState::Open {
        return Ok(());
    }
    let outcome = task.summary.outcome.ok_or_else(internal)?;
    Err(error(
        TaskErrorCode::TaskClosed.into(),
        "The task is closed",
        false,
        json!({"outcome": outcome}),
    ))
}

fn validate_rounds(
    caller: &Caller,
    op: &str,
    policy: &TaskPolicy,
    rounds: Option<u64>,
) -> Result<(), TaskFault> {
    if rounds.is_some_and(|rounds| rounds > policy.max_review_rounds)
        && !matches!(caller, Caller::Owner)
        && caller.seat() != Some(ControlSet::Pm)
    {
        return Err(denied(caller, op, "not_in_set"));
    }
    Ok(())
}

fn validate_title(title: &str) -> Result<(), TaskFault> {
    if title.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return Err(invalid(
            "/args/title",
            "Use a single line for the task title",
        ));
    }
    Ok(())
}

fn validate_body(body: &str) -> Result<(), TaskFault> {
    if body.len() > MAX_BODY_BYTES {
        return Err(invalid("/args/body", "Keep the task brief within 64 KiB"));
    }
    Ok(())
}

pub(crate) fn actor(caller: &Caller) -> Result<TaskActor, TaskFault> {
    match caller {
        Caller::Owner => Ok(TaskActor::Owner),
        Caller::Role {
            role_id,
            terminal_id,
            generation,
            ..
        } => Ok(TaskActor::Role {
            role_id: role_id.clone(),
            terminal_id: Some(terminal_id.clone()),
            generation: Some(*generation),
        }),
        Caller::Cli {
            session: Some(session),
            ..
        } => Ok(TaskActor::Cli {
            session: session.clone(),
        }),
        Caller::Cli { session: None, .. } => Err(internal()),
    }
}

fn same_creator(current: &TaskActor, creator: &TaskActor) -> bool {
    match (current, creator) {
        (
            TaskActor::Role {
                role_id: current, ..
            },
            TaskActor::Role {
                role_id: creator, ..
            },
        ) => current == creator,
        _ => current == creator,
    }
}
