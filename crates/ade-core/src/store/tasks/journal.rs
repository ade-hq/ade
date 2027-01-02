use rusqlite::{Connection, params};
use uuid::Uuid;

use super::*;
use crate::{
    tasks::stop_text::{StopText, reason_name, subject_ref},
    wire::tasks::*,
};

#[derive(Debug)]
pub(crate) enum TaskWrite {
    ReviewSlot(String, Box<crate::tasks::review_parts::Slot>),
    Assign(Box<TaskAssignment>),
    /// The step an assignment was given out under (strictness.md 8).
    Strictness(String, Box<crate::wire::strictness::StrictnessInForce>),
    QueueDispatch(Box<super::dispatch_queue::QueuedDispatch>),
    DispatchLaunchReceipt(String, String, bool),
    DocumentLanguageFirstTask(String, u64),
    UpdateDispatch(Box<TaskQueuedDispatch>),
    ReassignDispatch(Box<super::dispatch_queue::QueuedDispatch>),
    ReturnStop(String, u64, u64, u64),
    End(String, TaskAssignmentEnd),
    Generation(String, TaskGeneration),
    Reassign(String, TaskHolder, Millis),
    Report(TaskReportRef, String),
    WorkerEnded(String, Option<TaskWorkerEnded>),
    Review(
        Box<TaskReviewReceipt>,
        Vec<(TaskFindingId, TaskFindingReportedItem)>,
    ),
    Resolve(TaskFindingId, TaskFindingAction),
    Verify(Box<TaskFixVerification>),
    SameMaker(Box<TaskSameMaker>, Option<String>),
}

#[derive(Debug, Default)]
pub struct TaskMutation {
    pub(crate) writes: Vec<TaskWrite>,
    pub(crate) events: Vec<TaskJournalEntry>,
    pub(crate) notices: Vec<Notice>,
    pub(crate) board_ranks: Vec<(String, u32, Millis)>,
    /// The recorded explanation for a WorkerEnded event whose move found no account.
    pub(crate) move_refusal: Option<String>,
}

#[derive(Debug)]
pub(crate) struct Notice {
    pub(crate) to: Option<TaskHolder>,
    pub(crate) text: String,
    pub(crate) data: TaskNotice,
    pub(crate) event_index: usize,
}

/// A notice of something that has no journal row of its own: somebody else answered a question
/// (tasks.md 3.6), or the person started a worker again (2.4).
#[derive(Debug)]
pub struct PlainNotice {
    pub(crate) project_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) at: Millis,
    pub(crate) notice: Notice,
}

pub(in crate::store) fn put_plain_notice(
    connection: &Connection,
    plain: &PlainNotice,
) -> Result<(), StoreError> {
    insert_notice(
        connection,
        &plain.project_id,
        plain.task_id.as_deref(),
        plain.at,
        None,
        &plain.notice,
    )
}

pub(in crate::store) fn apply(
    connection: &Connection,
    task: &TaskRecord,
    mutation: &TaskMutation,
) -> Result<(), StoreError> {
    put_succession(connection, task)?;
    put_mutation(connection, task, mutation)
}

/// Ahead of any change of a task that its caller has just taken over.
pub(in crate::store) fn put_succession(
    connection: &Connection,
    task: &TaskRecord,
) -> Result<(), StoreError> {
    let Some(succession) = &task.succession else {
        return Ok(());
    };
    let mut mutation = TaskMutation::default();
    crate::tasks::chain::succession_rows(&mut mutation, succession)?;
    put_mutation(connection, task, &mutation)
}

fn put_mutation(
    connection: &Connection,
    task: &TaskRecord,
    mutation: &TaskMutation,
) -> Result<(), StoreError> {
    let mut launch_notice = None;
    for write in &mutation.writes {
        match write {
            TaskWrite::ReturnStop(terminal, generation, owner_input, observation) => {
                connection.execute(
                    "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![terminal, integer(*generation)?, integer(*owner_input)?, integer(*observation)?],
                )?;
            }
            TaskWrite::DispatchLaunchReceipt(dispatch, receipt, owns_brief) => {
                connection.execute("UPDATE task_dispatch_queue SET launch_op_id = ?2 WHERE op_id = ?1 AND state = 'admitted'", params![dispatch, receipt])?;
                if *owns_brief {
                    launch_notice = Some(dispatch);
                }
            }
            TaskWrite::DocumentLanguageFirstTask(terminal, generation) => {
                connection.execute(
                    "UPDATE generations
                     SET launch = json_remove(
                         json_set(launch, '$.document_language.delivery', 'first_task'),
                         '$.document_language.snapshot'
                     )
                     WHERE terminal_id = ?1 AND n = ?2
                       AND json_extract(launch, '$.document_language.delivery') = 'pending'",
                    params![terminal, integer(*generation)?],
                )?;
            }
            TaskWrite::QueueDispatch(dispatch) => {
                super::dispatch_queue::insert(connection, dispatch)?
            }
            TaskWrite::UpdateDispatch(dispatch) => {
                super::dispatch_queue::update(connection, dispatch)?
            }
            TaskWrite::ReassignDispatch(dispatch) => {
                super::dispatch_queue::reassign(connection, dispatch)?
            }
            TaskWrite::Assign(assignment) => {
                let (role, session) = holder_columns(Some(&assignment.holder));
                let continues = assignment.continues.as_ref();
                let at = millis(&assignment.started_at)?;
                connection.execute(
                    "INSERT INTO task_assignments (id, task_id, parent_id, role_id, session,
                         purpose, attempt, by_actor, note, subject, continues_id, cause, started_at, same_maker_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        assignment.id,
                        assignment.task_id,
                        assignment.parent_id,
                        role,
                        session,
                        enum_text(assignment.purpose)?,
                        integer(assignment.attempt)?,
                        to_json(&assignment.by)?,
                        assignment.note,
                        assignment.subject.as_ref().map(to_json).transpose()?,
                        continues.map(|c| &c.assignment_id),
                        continues.map(|c| enum_text(c.cause)).transpose()?,
                        at,
                        assignment.same_maker_id,
                    ],
                )?;
                attach_active_generation(connection, &assignment.id, role, at)?;
            }
            TaskWrite::ReviewSlot(id, slot) => {
                connection.execute(
                    "UPDATE task_assignments SET review_slot = ?2 WHERE id = ?1",
                    params![id, to_json(slot.as_ref())?],
                )?;
            }
            TaskWrite::Strictness(id, step) => {
                connection.execute(
                    "UPDATE task_assignments SET strictness = ?2 WHERE id = ?1",
                    params![id, to_json(step)?],
                )?;
            }
            TaskWrite::End(id, end) => finish_assignment(connection, id, end)?,
            TaskWrite::Generation(id, generation) => {
                let at = millis(&generation.started_at)?;
                connection.execute(
                    "UPDATE assignment_generations SET ended_at = ?2
                     WHERE assignment_id = ?1 AND ended_at IS NULL
                       AND (terminal_id <> ?3 OR generation <> ?4)",
                    params![
                        id,
                        at,
                        generation.terminal_id,
                        integer(generation.generation)?
                    ],
                )?;
                connection.execute(
                    "INSERT OR IGNORE INTO assignment_generations (assignment_id, terminal_id,
                         generation, client, model, vendors, started_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        id,
                        generation.terminal_id,
                        integer(generation.generation)?,
                        enum_text(generation.client)?,
                        generation.model,
                        to_json(&generation.vendors)?,
                        at
                    ],
                )?;
                // A session that is resumed at its limit has not begun anew: the same stop stands,
                // with its time, and nobody hears of it again (tasks.md 2.4). A person's stop stands
                // until the new process runs: a start that fails has not ended it.
                connection.execute(
                    "UPDATE task_assignments SET worker_ended = NULL
                     WHERE id = ?1
                         AND ifnull(json_extract(worker_ended, '$.reason'), '') <> 'stopped_by_person'
                         AND NOT (
                         ifnull(json_extract(worker_ended, '$.reason'), '')
                             IN ('at_limit', 'limit_reset')
                         AND EXISTS (
                             SELECT 1 FROM generations WHERE terminal_id = ?2 AND n = ?3
                                 AND json_type(launch, '$.adapter.carried_limit') = 'object'
                         ))",
                    params![id, generation.terminal_id, integer(generation.generation)?],
                )?;
            }
            TaskWrite::Reassign(id, to, at) => {
                let (role, session) = holder_columns(Some(to));
                connection.execute(
                    "UPDATE task_assignments SET role_id = ?2, session = ?3 WHERE id = ?1",
                    params![id, role, session],
                )?;
                connection.execute(
                    "UPDATE assignment_generations SET ended_at = ?2
                     WHERE assignment_id = ?1 AND ended_at IS NULL",
                    params![id, at],
                )?;
                attach_active_generation(connection, id, role, *at)?;
            }
            TaskWrite::Report(report, body) => {
                connection.execute(
                    "INSERT INTO task_reports (id, task_id, sha256, bytes, text) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![report.report_id, task.summary.id, report.sha256, integer(report.bytes)?, body],
                )?;
            }
            TaskWrite::Review(review, findings) => {
                super::reviews::put_review(connection, review, findings)?
            }
            TaskWrite::Resolve(id, action) => {
                connection.execute(
                    "UPDATE review_findings SET action = ?3 WHERE task_id = ?1 AND id = ?2",
                    params![task.summary.id, id, to_json(action)?],
                )?;
            }
            TaskWrite::Verify(verification) => {
                super::reviews::put_verification(connection, verification)?
            }
            TaskWrite::SameMaker(record, review_id) => {
                super::reviews::put_same_maker(connection, record, review_id.as_deref())?;
            }
            TaskWrite::WorkerEnded(id, ended) => {
                connection.execute(
                    "UPDATE task_assignments SET worker_ended = ?2 WHERE id = ?1",
                    params![id, ended.as_ref().map(to_json).transpose()?],
                )?;
            }
        }
    }
    write_record(connection, task)?;
    for (id, rank, at) in &mutation.board_ranks {
        write_board_rank(connection, id, &task.summary.project_id, *rank, *at)?;
    }
    for (index, entry) in mutation.events.iter().enumerate() {
        let sequence = append_event(
            connection,
            &task.summary.id,
            &task.summary.project_id,
            entry,
        )?;
        if entry.kind == TaskEventKind::WorkerEnded
            && let Some(refusal) = &mutation.move_refusal
        {
            // Keep the decision with this stop, including stops with no move block. It is
            // private to the journal and is not part of the task IPC.
            connection.execute(
                "UPDATE task_events SET data = json_set(data, '$.move_refusal', ?2) WHERE n = ?1",
                params![integer(sequence)?, refusal],
            )?;
        }
        for notice in mutation
            .notices
            .iter()
            .filter(|notice| notice.event_index == index)
        {
            put_notice(
                connection,
                &task.summary.project_id,
                &task.summary.id,
                entry.at,
                Some(sequence),
                notice,
            )?;
        }
    }
    if let Some(dispatch) = launch_notice {
        super::mail::reserve_launch_notice(connection, dispatch)?;
    }
    Ok(())
}

fn write_board_rank(
    connection: &Connection,
    id: &str,
    project: &str,
    position: u32,
    at: Millis,
) -> Result<(), StoreError> {
    let board: TaskBoard = read_one(
        connection,
        "UPDATE tasks SET board = json_set(board, '$.position', ?3),
             updated_at = max(updated_at, ?4)
         WHERE id = ?1 AND project_id = ?2 RETURNING board",
        params![id, project, position, at],
        |row| from_json(row, "board"),
    )?
    .ok_or(StoreError::InvalidData("missing board placement neighbor"))?;
    append_event(
        connection,
        id,
        project,
        &TaskJournalEntry {
            kind: TaskEventKind::Updated,
            by: TaskActor::Core,
            at,
            data: TaskEventData {
                board: Some(board),
                fields: Some(vec!["board.position".into()]),
                ..Default::default()
            },
        },
    )?;
    Ok(())
}

pub(super) fn attach_active_generation(
    connection: &Connection,
    assignment: &str,
    role: Option<&str>,
    at: Millis,
) -> Result<(), StoreError> {
    let Some(role) = role else {
        return Ok(());
    };
    let active = read_one(
        connection,
        "SELECT t.id, t.generation, r.client, r.model FROM terminals t
         JOIN roles r ON r.id = t.role_id WHERE r.id = ?1 AND r.removed_at IS NULL
           AND t.closed_at IS NULL AND t.state IN ('starting', 'running')",
        [role],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                from_text(row, "client")?,
                row.get::<_, Option<String>>("model")?,
            ))
        },
    )?;
    if let Some((terminal, generation, client, model)) = active {
        let vendor = crate::tasks::vendors::vendor(client, model.as_deref());
        connection.execute(
            "INSERT INTO assignment_generations (assignment_id, terminal_id, generation,
                 client, model, vendors, started_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (assignment_id, terminal_id, generation) DO UPDATE SET ended_at = NULL",
            params![
                assignment,
                terminal,
                generation,
                enum_text(client)?,
                model,
                to_json(&[vendor])?,
                at
            ],
        )?;
    }
    Ok(())
}

pub(super) fn write_record(connection: &Connection, task: &TaskRecord) -> Result<(), StoreError> {
    let summary = &task.summary;
    let at = millis(&summary.updated_at)?;
    connection.execute(
        "UPDATE tasks SET title = ?2, kind = ?3, body = ?4, words = ?5, worktree_id = ?6,
             branch = ?7, stacked_on = ?8, max_review_rounds = ?9, updated_at = ?10,
             head = ?11, report_id = ?12, state = ?13, last_step = ?14, close = ?15,
             earlier_closes = ?16, opened_at = ?17, closed_at = ?18, parent_id = ?19, board = ?20,
             not_done = ?21, target = ?22, strictness = ?23
         WHERE id = ?1",
        params![
            summary.id,
            summary.title,
            enum_text(summary.kind)?,
            task.body,
            to_json(&task.words)?,
            summary.worktree_id,
            summary.branch,
            summary.stacked_on,
            task.max_review_rounds.map(integer).transpose()?,
            at,
            summary.head,
            summary.report_id,
            enum_text(summary.state)?,
            enum_text(summary.step)?,
            task.close.as_ref().map(to_json).transpose()?,
            to_json(&task.earlier_closes)?,
            task.opened_at,
            task.close
                .as_ref()
                .map(|close| millis(&close.at))
                .transpose()?,
            summary.parent_id,
            to_json(
                summary
                    .board
                    .as_ref()
                    .ok_or(StoreError::InvalidData("missing task board"))?
            )?,
            summary.not_done.as_ref().map(to_json).transpose()?,
            task.own_target.as_ref().map(to_json).transpose()?,
            task.own_strictness.as_ref().map(to_json).transpose()?,
        ],
    )?;
    Ok(())
}

pub(super) fn finish_assignment(
    connection: &Connection,
    id: &str,
    end: &TaskAssignmentEnd,
) -> Result<(), StoreError> {
    let at = millis(&end.at)?;
    connection.execute(
        "UPDATE task_assignments SET end = ?2, ended_at = ?3, worker_ended = NULL WHERE id = ?1 AND ended_at IS NULL",
        params![id, to_json(end)?, at],
    )?;
    connection.execute(
        "UPDATE assignment_generations SET ended_at = ?2 WHERE assignment_id = ?1 AND ended_at IS NULL",
        params![id, at],
    )?;
    Ok(())
}

pub(super) fn put_notice(
    connection: &Connection,
    project: &str,
    task: &str,
    at: Millis,
    sequence: Option<u64>,
    notice: &Notice,
) -> Result<(), StoreError> {
    insert_notice(connection, project, Some(task), at, sequence, notice)
}

fn insert_notice(
    connection: &Connection,
    project: &str,
    task: Option<&str>,
    at: Millis,
    sequence: Option<u64>,
    notice: &Notice,
) -> Result<(), StoreError> {
    let Some(recipient) = &notice.to else {
        return Ok(());
    };
    let (role, session) = holder_columns(Some(recipient));
    let mut data = notice.data.clone();
    data.n = sequence;
    connection.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             to_role_id, to_session, kind, notice, text, sent_at, state)
         VALUES (?1, ?2, ?3, (SELECT id FROM installation WHERE singleton = 1), ?4, ?5, ?6, 'notice', ?7, ?8, ?9, 'queued')",
        params![Uuid::now_v7().to_string(), project, task, to_json(&TaskActor::Core)?,
            role, session, to_json(&data)?, notice.text, at],
    )?;
    Ok(())
}

pub(crate) fn millis(timestamp: &str) -> Result<Millis, StoreError> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .map(|at| at.timestamp_millis())
        .map_err(|_| StoreError::InvalidData("invalid task timestamp"))
}

pub(in crate::store) fn move_mail(
    connection: &Connection,
    args: &TaskReassignArgs,
) -> Result<(), StoreError> {
    let (from_role, from_session) = holder_columns(Some(&args.from));
    let (role, session) = holder_columns(Some(&args.to));
    let ids = args.task_ids.as_ref().map(to_json).transpose()?;
    connection.execute(
        &format!(
            "UPDATE messages AS m SET to_role_id = ?4, to_session = ?5, state = 'queued',
                 delivered_at = NULL, delivered_terminal_id = NULL, delivered_generation = NULL
             WHERE project_id = ?1 AND (to_role_id = ?2 OR to_session = ?3)
               AND state IN ('queued','delivered') AND NOT ({})
               AND json_extract(notice, '$.event') IS NOT 'strictness_changed'
               AND (?6 IS NULL OR task_id IN (SELECT value FROM json_each(?6)))",
            super::mail::LAUNCH_NOTICE
        ),
        params![args.project_id, from_role, from_session, role, session, ids],
    )?;
    // The open questions of the workers under these tasks go along when they were read, too: the
    // new holder is the one who was asked now, and nobody has told it of them (tasks.md 3.6).
    connection.execute(
        "UPDATE messages SET to_role_id = ?4, to_session = ?5, state = 'queued', deliveries = 0,
             delivered_at = NULL, delivered_terminal_id = NULL, delivered_generation = NULL,
             acked_at = NULL, failed = NULL, nudge = NULL
         WHERE project_id = ?1 AND (to_role_id = ?2 OR to_session = ?3)
             AND state IN ('acked','failed') AND kind = 'question' AND answered_at IS NULL
             AND (?6 IS NULL OR task_id IN (SELECT value FROM json_each(?6)))
             AND EXISTS (SELECT 1 FROM task_assignments a WHERE a.task_id = messages.task_id
                 AND a.role_id = messages.from_role_id AND a.ended_at IS NULL
                 AND a.purpose IN ('work','review') AND a.started_at <= messages.sent_at)",
        params![args.project_id, from_role, from_session, role, session, ids],
    )?;
    Ok(())
}

pub(in crate::store) fn observe_head(
    connection: &Connection,
    task: &str,
    tip: &str,
    at: Millis,
) -> Result<(), StoreError> {
    let should_record: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks t WHERE t.id = ?1 AND t.state = 'open'
         AND t.head IS NOT NULL AND t.head <> ?2 AND ?2 IS NOT (
            SELECT json_extract(data, '$.head') FROM task_events
            WHERE task_id = ?1 AND kind = 'head_changed' ORDER BY n DESC LIMIT 1
         ))",
        params![task, tip],
        |row| row.get(0),
    )?;
    if should_record {
        connection.execute(
            "INSERT INTO task_events (task_id, project_id, kind, by_actor, at, data)
             SELECT id, project_id, 'head_changed', ?2, ?3, json_object('head', ?4)
             FROM tasks WHERE id = ?1",
            params![task, to_json(&TaskActor::Core)?, at, tip],
        )?;
    }
    Ok(())
}

pub(in crate::store) fn observe_worktree(
    connection: &Connection,
    row: &crate::store::WorktreeRecord,
) -> Result<(), StoreError> {
    if let Some(tip) = &row.head {
        let ids = read_many(
            connection,
            "SELECT id FROM tasks WHERE worktree_id = ?1 AND state = 'open' AND head IS NOT NULL",
            [&row.id],
            |row| Ok(row.get::<_, String>(0)?),
        )?;
        for id in ids {
            observe_head(connection, &id, tip, row.updated_at)?;
        }
    }
    Ok(())
}

pub(in crate::store) fn remove_holders(
    connection: &Connection,
    project: Option<&str>,
    role: Option<&str>,
    by: Option<&TaskHolder>,
    by_person: bool,
    at: Millis,
) -> Result<(), StoreError> {
    use crate::wire::tasks::TaskAssignmentEndReason;
    super::dispatch_queue::withdraw_removed(connection, project, role, at)?;
    let rows = read_many(
        connection,
        "SELECT a.id, a.task_id, t.project_id, t.key, a.purpose, r.key AS role
         FROM task_assignments a JOIN tasks t ON t.id = a.task_id
         LEFT JOIN roles r ON r.id = a.role_id WHERE a.ended_at IS NULL
           AND ((?1 IS NOT NULL AND t.project_id = ?1) OR a.role_id = ?2)
         ORDER BY a.started_at, a.id",
        params![project, role],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                from_text::<TaskPurpose>(row, "purpose")?,
                row.get::<_, Option<String>>("role")?,
            ))
        },
    )?;
    let mut holder_notices = Vec::new();
    let mut dispatcher_notices = Vec::new();
    for (id, task, project, key, purpose, removed) in rows {
        let chain = read_many(
            connection,
            "WITH RECURSIVE chain(id, depth) AS (
                SELECT id, 0 FROM task_assignments WHERE id = ?1 AND ended_at IS NULL
                UNION ALL SELECT a.id, depth + 1 FROM task_assignments a
                   JOIN chain ON a.parent_id = chain.id WHERE a.ended_at IS NULL
             )
             SELECT a.id, a.role_id, a.session, a.by_actor, p.role_id AS parent_role,
                    p.session AS parent_session, chain.depth
             FROM chain JOIN task_assignments a ON a.id = chain.id
             LEFT JOIN task_assignments p ON p.id = a.parent_id ORDER BY chain.depth DESC",
            [&id],
            |row| {
                let parent_role: Option<String> = row.get("parent_role")?;
                let parent_session: Option<String> = row.get("parent_session")?;
                let dispatcher = match (parent_role, parent_session, from_json(row, "by_actor")?) {
                    (Some(role_id), _, _) | (None, None, TaskActor::Role { role_id, .. }) => {
                        Some(TaskHolder::Role { role_id })
                    }
                    (_, Some(session), _) | (None, None, TaskActor::Cli { session }) => {
                        Some(TaskHolder::Cli { session })
                    }
                    _ => None,
                };
                Ok((
                    row.get::<_, String>("id")?,
                    holder(row.get("role_id")?, row.get("session")?)?,
                    dispatcher,
                    row.get::<_, i64>("depth")?,
                ))
            },
        )?;
        for (assignment, receiver, dispatcher, depth) in chain {
            let (reason, result) = if depth == 0 || role.is_none() {
                (TaskAssignmentEndReason::RoleRemoved, "role_removed")
            } else {
                (TaskAssignmentEndReason::Withdrawn, "withdrawn")
            };
            finish_assignment(
                connection,
                &assignment,
                &crate::tasks::chain::end(reason, at),
            )?;
            let n = assignment_event(
                connection,
                &task,
                &project,
                at,
                "withdrawn",
                &assignment,
                None,
            )?;
            let notice = |recipient, text| Notice {
                to: Some(recipient),
                text,
                event_index: 0,
                data: TaskNotice {
                    event: TaskNoticeEvent::Withdrawn,
                    queued_dispatch_id: None,
                    error: None,
                    n: None,
                    subject: None,
                    message_id: None,
                    assignment_id: Some(assignment.clone()),
                    receipt_id: None,
                    result: Some(result.into()),
                    run: None,
                },
            };
            let plain = format!("{key}: {result}");
            let told = match &removed {
                Some(removed) if by_person && depth == 0 => {
                    let work = if purpose == TaskPurpose::Review {
                        "review"
                    } else {
                        "work"
                    };
                    format!(
                        "{key}: the {work} by {removed} ended. The person removed it.\n\
                         Look: ade task show {key}"
                    )
                }
                _ => plain.clone(),
            };
            holder_notices.push((project.clone(), task.clone(), n, notice(receiver, plain)));
            if let Some(dispatcher) = dispatcher {
                dispatcher_notices.push((
                    project.clone(),
                    task.clone(),
                    n,
                    notice(dispatcher, told),
                ));
            }
        }
    }
    let mut seen = Vec::new();
    for (project, task, n, notice) in holder_notices.into_iter().chain(dispatcher_notices) {
        if notice.to.as_ref() != by && !seen.contains(&notice.to) {
            put_notice(connection, &project, &task, at, Some(n), &notice)?;
            seen.push(notice.to);
        }
    }
    Ok(())
}

fn assignment_event(
    connection: &Connection,
    task: &str,
    project: &str,
    at: Millis,
    kind: &str,
    assignment: &str,
    worker_ended: Option<&TaskWorkerEnded>,
) -> Result<u64, StoreError> {
    connection.execute(
        "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
        params![task, at],
    )?;
    unsigned(connection.query_row(
        "INSERT INTO task_events (task_id, project_id, kind, by_actor, at, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING n",
        params![
            task,
            project,
            kind,
            to_json(&TaskActor::Core)?,
            at,
            to_json(&TaskEventData {
                assignment_id: Some(assignment.into()),
                worker_ended: worker_ended.cloned(),
                ..Default::default()
            })?
        ],
        |row| row.get::<_, i64>(0),
    )?)
}

/// The round of the review that is given out or runs now.
pub(in crate::store) fn review_round(
    connection: &Connection,
    task: &str,
) -> Result<u64, StoreError> {
    unsigned(connection.query_row(
        "SELECT coalesce(max(round), 0) + 1 FROM review_receipts WHERE task_id = ?1",
        [task],
        |row| row.get::<_, i64>(0),
    )?)
}

/// An open assignment whose generation ends.
struct EndedWork {
    id: String,
    task: String,
    project: String,
    key: String,
    purpose: TaskPurpose,
    subject: Option<TaskSubject>,
    review_slot: Option<crate::tasks::review_parts::Slot>,
    prior: Option<TaskWorkerEnded>,
    role: Option<String>,
    dispatcher: Option<TaskHolder>,
}

fn ended_work(row: &Row<'_>) -> Result<EndedWork, StoreError> {
    let by: TaskActor = from_json(row, "by_actor")?;
    Ok(EndedWork {
        id: row.get("id")?,
        task: row.get("task_id")?,
        project: row.get("project_id")?,
        key: row.get("key")?,
        purpose: from_text(row, "purpose")?,
        subject: optional_json(row, "subject")?,
        review_slot: optional_json(row, "review_slot")?,
        prior: optional_json(row, "worker_ended")?,
        role: row.get("role")?,
        dispatcher: holder(row.get("parent_role")?, row.get("parent_session")?)
            .ok()
            .or_else(|| crate::tasks::chain::actor_holder(&by)),
    })
}

pub(in crate::store) fn end_generation(
    connection: &Connection,
    generation: &crate::store::GenerationRecord,
    after: crate::store::AfterExit,
) -> Result<(), StoreError> {
    use crate::store::{AfterExit, EndReason};
    let Some(at) = generation.ended_at else {
        return Ok(());
    };
    let number = integer(generation.n)?;
    let start_failed: Option<String> = read_one(connection,
        "SELECT json_extract(o.scope, '$.task') FROM generations g JOIN operations o ON o.op_id = g.op_id
         WHERE g.terminal_id = ?1 AND g.n = ?2 AND g.state = 'spawning'
             AND o.op IN ('agent.start', 'task.dispatch') AND json_extract(o.scope, '$.task') IS NOT NULL",
        params![generation.terminal_id, number], |row| Ok(row.get(0)?))?;
    let rows = read_many(
        connection,
        "SELECT a.id, a.task_id, t.project_id, t.key, a.purpose, a.subject, a.review_slot, a.by_actor, a.worker_ended,
                r.key AS role, p.role_id AS parent_role, p.session AS parent_session
         FROM assignment_generations g JOIN task_assignments a ON a.id = g.assignment_id
         JOIN tasks t ON t.id = a.task_id LEFT JOIN task_assignments p ON p.id = a.parent_id
         LEFT JOIN roles r ON r.id = a.role_id
         WHERE g.terminal_id = ?1 AND g.generation = ?2 AND g.ended_at IS NULL AND a.ended_at IS NULL",
        params![generation.terminal_id, number],
        ended_work,
    )?;
    connection.execute(
        "UPDATE assignment_generations SET ended_at = ?3
         WHERE terminal_id = ?1 AND generation = ?2 AND ended_at IS NULL",
        params![generation.terminal_id, number, at],
    )?;
    let launch_notice = if start_failed.is_some() {
        super::mail::launch_notice_id(connection, &generation.terminal_id, number)?
    } else {
        None
    };
    super::mail::release_generation(connection, &generation.terminal_id, number, at)?;
    for work in rows {
        let mut notice = TaskNotice {
            event: TaskNoticeEvent::Withdrawn,
            queued_dispatch_id: None,
            error: None,
            n: None,
            subject: None,
            message_id: None,
            assignment_id: Some(work.id.clone()),
            receipt_id: None,
            result: Some("start_failed".into()),
            run: None,
        };
        let (kind, text, ended) = if start_failed.as_ref() == Some(&work.task) {
            if let Some(id) = &launch_notice {
                super::mail::close_failed_launch(connection, id, &work.id)?;
            }
            finish_assignment(
                connection,
                &work.id,
                &crate::tasks::chain::end(TaskAssignmentEndReason::StartFailed, at),
            )?;
            ("withdrawn", format!("{}: start_failed", work.key), None)
        } else if matches!(work.purpose, TaskPurpose::Work | TaskPurpose::Review)
            && after != AfterExit::MoveTells
            && matches!(
                generation.end_reason,
                Some(EndReason::Exited | EndReason::CoreCrash | EndReason::Reboot)
            )
            && !work
                .prior
                .as_ref()
                .is_some_and(|ended| ended.reason == TaskWorkerEndedReason::Exited)
        {
            let ended = exited(at, after != AfterExit::Stays);
            connection.execute(
                "UPDATE task_assignments SET worker_ended = ?2 WHERE id = ?1",
                params![work.id, to_json(&ended)?],
            )?;
            // The recovery that made this attempt still decides about the same stop.
            if after == AfterExit::SameStop {
                continue;
            }
            let review = if work.purpose == TaskPurpose::Review {
                notice.subject = work.subject.as_ref().map(subject_ref);
                let (round, part) = match &work.review_slot {
                    Some(slot) => (slot.number, slot.part()),
                    None => (review_round(connection, &work.task)?, None),
                };
                Some((round, work.subject.as_ref(), part))
            } else {
                None
            };
            let text = StopText {
                key: &work.key,
                role: work.role.as_deref().unwrap_or("the worker"),
                ended: &ended,
                since: at,
                overloaded: false,
                move_refusal: None,
                review,
                failed_start: None,
                with_core: None,
            }
            .text();
            notice.event = TaskNoticeEvent::WorkerStopped;
            notice.result = Some(reason_name(ended.reason));
            ("worker_ended", text, Some(ended))
        } else {
            continue;
        };
        let n = assignment_event(
            connection,
            &work.task,
            &work.project,
            at,
            kind,
            &work.id,
            ended.as_ref(),
        )?;
        put_notice(
            connection,
            &work.project,
            &work.task,
            at,
            Some(n),
            &Notice {
                to: work.dispatcher,
                text,
                event_index: 0,
                data: notice,
            },
        )?;
    }
    Ok(())
}

fn exited(at: Millis, goes_on: bool) -> TaskWorkerEnded {
    TaskWorkerEnded {
        reason: TaskWorkerEndedReason::Exited,
        evidence: TaskWorkerEndedEvidence::ProcessExit,
        at: timestamp(at),
        since: None,
        wait: None,
        until: None,
        gate: None,
        goes_on: goes_on.then_some(true),
        wait_over: None,
        try_failed: None,
        at_limit: None,
        error: None,
        unanswered: None,
    }
}

/// Recovery gave up on this role: nothing says any more that its agent goes on. Its last attempt
/// can have cleared the record of the stop, so an ended one gets it again. The notice of the
/// failed recovery tells it, and no second one (tasks.md 2.4).
pub(in crate::store) fn stays_stopped(
    connection: &Connection,
    role: &str,
    at: Millis,
) -> Result<(), StoreError> {
    waits_no_more(connection, role)?;
    connection.execute(
        "UPDATE task_assignments SET worker_ended = ?2
         WHERE role_id = ?1 AND ended_at IS NULL AND purpose IN ('work', 'review')
             AND worker_ended IS NULL AND NOT EXISTS (
                 SELECT 1 FROM assignment_generations g
                 WHERE g.assignment_id = task_assignments.id AND g.ended_at IS NULL
             )",
        params![role, to_json(&exited(at, false))?],
    )?;
    Ok(())
}

/// The recovery of this role is over: nothing says any more that its agent goes on, nor when an
/// account was to take it. A limit and a bound keep their reset (tasks.md 2.4).
pub(in crate::store) fn waits_no_more(
    connection: &Connection,
    role: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE task_assignments SET worker_ended =
             CASE json_extract(worker_ended, '$.reason')
                 WHEN 'no_account' THEN json_remove(worker_ended, '$.goes_on', '$.until')
                 ELSE json_remove(worker_ended, '$.goes_on') END
         WHERE role_id = ?1 AND ended_at IS NULL AND purpose IN ('work', 'review')
             AND worker_ended IS NOT NULL",
        [role],
    )?;
    Ok(())
}

pub(in crate::store) fn observe_vendor(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    client: crate::wire::agents::AccountClient,
    model: &str,
) -> Result<(), StoreError> {
    use crate::wire::tasks::TaskVendor;
    let vendor = crate::tasks::vendors::vendor(client, Some(model));
    if vendor == TaskVendor::Unknown {
        return Ok(());
    }
    let number = integer(generation)?;
    let local: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM generations WHERE terminal_id = ?1 AND n = ?2 AND json_type(launch, '$.local') = 'object')",
        params![terminal,number], |row| row.get(0))?;
    if local {
        return Ok(());
    }
    let rows = read_many(
        connection,
        "SELECT assignment_id, vendors FROM assignment_generations
         WHERE terminal_id = ?1 AND generation = ?2 AND ended_at IS NULL",
        params![terminal, number],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                from_json::<Vec<TaskVendor>>(row, "vendors")?,
            ))
        },
    )?;
    for (assignment, mut vendors) in rows {
        if !vendors.contains(&vendor) {
            vendors.retain(|maker| *maker != TaskVendor::Unknown);
            vendors.push(vendor);
            connection.execute(
                "UPDATE assignment_generations SET vendors = ?4 WHERE assignment_id = ?1 AND terminal_id = ?2 AND generation = ?3",
                params![assignment, terminal, number, to_json(&vendors)?],
            )?;
        }
    }
    Ok(())
}
