//! Task journal queries and the changes used by operation admission.

mod ci;

use rusqlite::{Connection, Row, params};
use uuid::Uuid;

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_json, from_text, optional_json, read_many, read_one, to_json},
};
use crate::{
    supervisor::timestamp,
    wire::tasks::{
        TaskActor, TaskAssignment, TaskAssignmentState, TaskCiState, TaskClose, TaskContinues,
        TaskCurrentHolder, TaskEvent, TaskEventData, TaskEventKind, TaskEventsArgs,
        TaskEventsResult, TaskHolder, TaskListArgs, TaskListArgsState, TaskListResult, TaskMail,
        TaskMailDelivery, TaskMailDeliveryReach, TaskMailDeliveryState, TaskMailKind,
        TaskMailOrigin, TaskMailbox, TaskNotice, TaskNoticeEvent, TaskPolicy, TaskPurpose, TaskRef,
        TaskReportRef, TaskReportResult, TaskState, TaskStatus, TaskSummary, TaskWords,
    },
};

const PAGE_LIMIT: u64 = 100;

const HOLDER_JOIN: &str = "
    LEFT JOIN task_assignments a ON a.id = (
        SELECT candidate.id FROM task_assignments candidate
        WHERE candidate.task_id = t.id AND candidate.ended_at IS NULL
          AND NOT EXISTS (
              SELECT 1 FROM task_assignments child
              WHERE child.parent_id = candidate.id AND child.ended_at IS NULL
          )
        ORDER BY candidate.id DESC LIMIT 1
    )";

const HOLDER_COLUMNS: &str =
    "a.id AS assignment_id, a.role_id AS holder_role, a.session AS holder_session, a.purpose";

#[derive(Debug)]
pub struct TaskRecord {
    pub summary: TaskSummary,
    pub body: String,
    pub words: Vec<TaskWords>,
    pub max_review_rounds: Option<u64>,
    pub created_by: TaskActor,
    pub close: Option<TaskClose>,
    pub earlier_closes: Vec<TaskClose>,
}

#[derive(Debug)]
pub struct TaskJournalEntry {
    pub kind: TaskEventKind,
    pub by: TaskActor,
    pub at: Millis,
    pub data: TaskEventData,
}

impl Store {
    pub(crate) fn task_policy(&self, project_id: &str) -> Result<Option<TaskPolicy>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT task_policy FROM projects WHERE id = ?1",
            [project_id],
            |row| optional_json(row, "task_policy"),
        )?
        .flatten())
    }

    pub(crate) fn put_task_policy(
        &mut self,
        project_id: &str,
        policy: &TaskPolicy,
    ) -> Result<(), StoreError> {
        put_policy(&self.connection, project_id, policy)
    }

    pub(crate) fn task_next(&self, project_id: &str) -> Result<u64, StoreError> {
        let next = self.connection.query_row(
            "SELECT task_next FROM projects WHERE id = ?1",
            [project_id],
            |row| row.get::<_, i64>(0),
        )?;
        unsigned(next)
    }

    pub(crate) fn task_key_exists(&self, project_id: &str, key: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE project_id = ?1 AND key = ?2)",
            params![project_id, key],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn task_role_project(&self, role_id: &str) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT project_id FROM roles WHERE id = ?1 AND removed_at IS NULL",
            [role_id],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_planning_role(
        &self,
        project_id: &str,
    ) -> Result<Option<(String, TaskPurpose)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT id, seat = 'pm' AS plans FROM roles
             WHERE project_id = ?1 AND removed_at IS NULL AND seat IN ('pm', 'lead')
             ORDER BY plans DESC, created_at, id LIMIT 1",
            [project_id],
            |row| {
                let purpose = if row.get::<_, bool>("plans")? {
                    TaskPurpose::Plan
                } else {
                    TaskPurpose::Lead
                };
                Ok((row.get("id")?, purpose))
            },
        )
    }

    pub(crate) fn task_initial_notice(
        &self,
        task_id: &str,
    ) -> Result<Option<TaskMail>, StoreError> {
        read_one(
            &self.connection,
            "SELECT m.*, EXISTS(SELECT 1 FROM terminals
                WHERE role_id = m.to_role_id AND state IN ('starting', 'running')) AS active
             FROM messages m WHERE m.task_id = ?1 AND m.kind = 'notice'
             ORDER BY m.id LIMIT 1",
            [task_id],
            |row| {
                Ok(TaskMail {
                    id: row.get("id")?,
                    project_id: row.get("project_id")?,
                    task_id: row.get("task_id")?,
                    origin: TaskMailOrigin {
                        installation_id: row.get("origin_installation_id")?,
                    },
                    from: from_json(row, "from_actor")?,
                    to: TaskMailbox::Role {
                        role_id: row.get("to_role_id")?,
                    },
                    kind: TaskMailKind::Notice,
                    notice: Some(from_json(row, "notice")?),
                    text: row.get("text")?,
                    reply_to: None,
                    sent_at: timestamp(row.get("sent_at")?),
                    delivery: TaskMailDelivery {
                        state: TaskMailDeliveryState::Queued,
                        reach: if row.get::<_, bool>("active")? {
                            TaskMailDeliveryReach::OnRead
                        } else {
                            TaskMailDeliveryReach::Stopped
                        },
                        deliveries: 0,
                        delivered_at: None,
                        acked_at: None,
                        nudge: None,
                        failed: None,
                    },
                })
            },
        )
    }

    pub(crate) fn task(&self, reference: &TaskRef) -> Result<Option<TaskRecord>, StoreError> {
        let (id, project_id, key) = match reference {
            TaskRef::Id { task_id } => (Some(task_id), None, None),
            TaskRef::Key { project_id, key } => (None, Some(project_id), Some(key)),
        };
        let mut task = read_one(
            &self.connection,
            &format!(
                "SELECT t.*, {HOLDER_COLUMNS} FROM tasks t {HOLDER_JOIN}
                 WHERE t.id = ?1 OR (t.project_id = ?2 AND t.key = ?3)"
            ),
            params![id, project_id, key],
            |row| {
                let close: Option<TaskClose> = optional_json(row, "close")?;
                let outcome = close.as_ref().map(|close| close.outcome);
                Ok(TaskRecord {
                    summary: summary(row, outcome)?,
                    body: row.get("body")?,
                    words: from_json(row, "words")?,
                    max_review_rounds: row
                        .get::<_, Option<i64>>("max_review_rounds")?
                        .map(unsigned)
                        .transpose()?,
                    created_by: from_json(row, "created_by")?,
                    close,
                    earlier_closes: from_json(row, "earlier_closes")?,
                })
            },
        )?;
        if let Some(task) = &mut task {
            self.with_task_ci(&mut task.summary)?;
        }
        Ok(task)
    }

    pub(crate) fn task_list(&self, args: &TaskListArgs) -> Result<TaskListResult, StoreError> {
        let state = match args.state {
            None | Some(TaskListArgsState::Open) => Some("open"),
            Some(TaskListArgsState::Closed) => Some("closed"),
            Some(TaskListArgsState::All) => None,
        };
        let (role, session) = holder_columns(args.holder.as_ref());
        let limit = args.limit.unwrap_or(PAGE_LIMIT);
        let mut tasks = read_many(
            &self.connection,
            &format!(
                "SELECT t.id, t.project_id, t.key, t.title, t.kind, t.state, t.last_step,
                        t.parent_id, t.worktree_id, t.branch, t.head, t.report_id, t.stacked_on,
                        t.created_at, t.updated_at, json_extract(t.close, '$.outcome') AS outcome,
                        {HOLDER_COLUMNS}
                 FROM tasks t {HOLDER_JOIN}
                 WHERE t.project_id = ?1 AND (?2 IS NULL OR t.state = ?2)
                   AND (?3 IS NULL OR t.parent_id = ?3) AND (?4 IS NULL OR t.id < ?4)
                   AND (?5 IS NULL OR a.role_id = ?5) AND (?6 IS NULL OR a.session = ?6)
                 ORDER BY t.id DESC LIMIT ?7"
            ),
            params![
                args.project_id,
                state,
                args.parent_id,
                args.before,
                role,
                session,
                integer(limit.saturating_add(1))?
            ],
            |row| summary(row, super::entities::optional_text(row, "outcome")?),
        )?;
        let next = if tasks.len() as u64 > limit {
            tasks.pop();
            tasks.last().map(|task| task.id.clone())
        } else {
            None
        };
        for task in &mut tasks {
            self.with_task_ci(task)?;
        }
        Ok(TaskListResult { tasks, next })
    }

    fn with_task_ci(&self, summary: &mut TaskSummary) -> Result<(), StoreError> {
        if let Some(head) = &summary.head {
            summary.ci = self.ci_task_state(&summary.project_id, head)?;
        }
        Ok(())
    }

    pub(crate) fn task_events(
        &self,
        args: &TaskEventsArgs,
    ) -> Result<TaskEventsResult, StoreError> {
        let limit = args.limit.unwrap_or(PAGE_LIMIT);
        let before = args.before_n.and_then(|n| i64::try_from(n).ok());
        let mut events = read_many(
            &self.connection,
            "SELECT * FROM task_events WHERE task_id = ?1 AND (?2 IS NULL OR n < ?2)
             ORDER BY n DESC LIMIT ?3",
            params![args.task_id, before, integer(limit.saturating_add(1))?],
            event,
        )?;
        let next = if events.len() as u64 > limit {
            events.pop();
            events.last().map(|event| event.n)
        } else {
            None
        };
        Ok(TaskEventsResult { events, next })
    }

    pub(crate) fn latest_task_event(&self, task_id: &str) -> Result<Option<TaskEvent>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM task_events WHERE task_id = ?1 ORDER BY n DESC LIMIT 1",
            [task_id],
            event,
        )
    }

    pub(crate) fn task_report(
        &self,
        report_id: &str,
    ) -> Result<Option<(String, TaskReportResult)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT r.*, t.project_id FROM task_reports r JOIN tasks t ON t.id = r.task_id
             WHERE r.id = ?1",
            [report_id],
            |row| {
                let text: Option<String> = row.get("text")?;
                let report = TaskReportRef {
                    report_id: row.get("id")?,
                    bytes: unsigned(row.get("bytes")?)?,
                    sha256: row.get("sha256")?,
                    kept: text.is_some(),
                };
                Ok((row.get("project_id")?, TaskReportResult { report, text }))
            },
        )
    }

    pub(crate) fn task_assignments(
        &self,
        task_id: &str,
    ) -> Result<Vec<TaskAssignment>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM task_assignments WHERE task_id = ?1 ORDER BY started_at, id",
            [task_id],
            |row| {
                let id: String = row.get("id")?;
                let holder = holder(row.get("role_id")?, row.get("session")?)?;
                let end = optional_json(row, "end")?;
                let continues = row
                    .get::<_, Option<String>>("continues_id")?
                    .map(|assignment_id| {
                        Ok::<_, StoreError>(TaskContinues {
                            assignment_id,
                            cause: from_text(row, "cause")?,
                        })
                    })
                    .transpose()?;
                let generations = read_many(
                    &self.connection,
                    "SELECT * FROM assignment_generations WHERE assignment_id = ?1
                     ORDER BY started_at, terminal_id, generation",
                    [&id],
                    |row| {
                        Ok(crate::wire::tasks::TaskGeneration {
                            terminal_id: row.get("terminal_id")?,
                            generation: unsigned(row.get("generation")?)?,
                            client: from_text(row, "client")?,
                            model: row.get("model")?,
                            vendors: from_json(row, "vendors")?,
                            started_at: timestamp(row.get("started_at")?),
                            ended_at: row.get::<_, Option<Millis>>("ended_at")?.map(timestamp),
                        })
                    },
                )?;
                Ok(TaskAssignment {
                    id,
                    task_id: task_id.into(),
                    parent_id: row.get("parent_id")?,
                    holder,
                    purpose: from_text(row, "purpose")?,
                    attempt: unsigned(row.get("attempt")?)?,
                    by: from_json(row, "by_actor")?,
                    note: row.get("note")?,
                    subject: optional_json(row, "subject")?,
                    continues,
                    same_maker_id: row.get("same_maker_id")?,
                    state: if row.get::<_, Option<Millis>>("ended_at")?.is_some() {
                        TaskAssignmentState::Ended
                    } else {
                        TaskAssignmentState::Open
                    },
                    end,
                    worker_ended: optional_json(row, "worker_ended")?,
                    generations,
                    started_at: timestamp(row.get("started_at")?),
                })
            },
        )
    }

    pub(crate) fn task_grant_targets(
        &self,
        project: &str,
        holder: &TaskHolder,
    ) -> Result<Vec<(String, TaskPurpose)>, StoreError> {
        let (role, session) = holder_columns(Some(holder));
        read_many(
            &self.connection,
            "SELECT a.task_id, a.purpose FROM task_assignments a
             JOIN tasks t ON t.id = a.task_id
             WHERE t.project_id = ?1 AND (a.role_id = ?2 OR a.session = ?3)
               AND a.ended_at IS NULL ORDER BY a.task_id, a.purpose",
            params![project, role, session],
            |row| Ok((row.get(0)?, from_text(row, "purpose")?)),
        )
    }

    pub(crate) fn task_id_for_assignment(
        &self,
        assignment: &str,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT task_id FROM task_assignments WHERE id = ?1",
            [assignment],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_mail_project(&self, message: &str) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT project_id FROM messages WHERE id = ?1",
            [message],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_mail_is_for(
        &self,
        message: &str,
        project: &str,
        holder: &TaskHolder,
    ) -> Result<bool, StoreError> {
        let (role, session) = holder_columns(Some(holder));
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1 AND project_id = ?2
                AND (to_role_id = ?3 OR to_session = ?4))",
            params![message, project, role, session],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn merge_receipt_task_ids(
        &self,
        project: &str,
        receipt: &str,
    ) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT m.task_id FROM merge_members m JOIN merge_receipts r ON r.id = m.receipt_id
             WHERE r.id = ?1 AND r.project_id = ?2 ORDER BY m.position",
            params![receipt, project],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_has_planning_assignment(
        &self,
        task_id: &str,
        holder: &TaskHolder,
    ) -> Result<bool, StoreError> {
        let (role, session) = holder_columns(Some(holder));
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_assignments WHERE task_id = ?1
                AND (role_id = ?2 OR session = ?3)
                AND ended_at IS NULL AND purpose IN ('plan', 'lead'))",
            params![task_id, role, session],
            |row| row.get(0),
        )?)
    }
}

pub(super) fn put_policy(
    connection: &Connection,
    project_id: &str,
    policy: &TaskPolicy,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE projects SET task_policy = ?2 WHERE id = ?1",
        params![project_id, to_json(policy)?],
    )?;
    Ok(())
}

pub(super) fn insert(
    connection: &Connection,
    task: &TaskRecord,
    next: u64,
    entry: &TaskJournalEntry,
) -> Result<(), StoreError> {
    let summary = &task.summary;
    connection.execute(
        "INSERT INTO tasks (id, project_id, key, title, kind, body, words, parent_id, stacked_on,
                           max_review_rounds, state, last_step, created_by, created_at, opened_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'open', ?11, ?12, ?13, ?13, ?13)",
        params![
            summary.id, summary.project_id, summary.key, summary.title, enum_text(summary.kind)?,
            task.body, to_json(&task.words)?, summary.parent_id, summary.stacked_on,
            task.max_review_rounds.map(integer).transpose()?,
            enum_text(summary.step)?, to_json(&task.created_by)?, entry.at,
        ],
    )?;
    connection.execute(
        "UPDATE projects SET task_next = ?2 WHERE id = ?1",
        params![summary.project_id, integer(next)?],
    )?;
    if let Some(assignment) = &summary.holder {
        let (role, session) = holder_columns(Some(&assignment.holder));
        connection.execute(
            "INSERT INTO task_assignments (id, task_id, role_id, session, purpose, attempt, by_actor, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7)",
            params![assignment.assignment_id, summary.id, role, session,
                enum_text(assignment.purpose)?, to_json(&entry.by)?, entry.at],
        )?;
    }
    let n = append_event(connection, summary, entry)?;
    if let Some(assignment) = &summary.holder
        && let TaskActor::Owner = entry.by
        && let TaskHolder::Role { role_id } = &assignment.holder
    {
        let notice = TaskNotice {
            subject: None,
            event: TaskNoticeEvent::Dispatched,
            n: Some(n),
            assignment_id: Some(assignment.assignment_id.clone()),
            receipt_id: None,
            result: None,
        };
        connection.execute(
            "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
                                   to_role_id, kind, notice, text, sent_at, state)
             VALUES (?1, ?2, ?3, (SELECT id FROM installation WHERE singleton = 1), ?4,
                     ?5, 'notice', ?6, ?7, ?8, 'queued')",
            params![
                Uuid::now_v7().to_string(),
                summary.project_id,
                summary.id,
                to_json(&TaskActor::Core)?,
                role_id,
                to_json(&notice)?,
                format!(
                    "Assigned {}: {}. Read with ade task show {}.",
                    summary.key, summary.title, summary.key
                ),
                entry.at,
            ],
        )?;
    }
    Ok(())
}

pub(super) fn update(
    connection: &Connection,
    task: &TaskRecord,
    entry: &TaskJournalEntry,
) -> Result<(), StoreError> {
    let summary = &task.summary;
    connection.execute(
        "UPDATE tasks SET title = ?2, kind = ?3, body = ?4, words = ?5, worktree_id = ?6,
            branch = ?7, stacked_on = ?8, max_review_rounds = ?9, updated_at = ?10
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
            entry.at
        ],
    )?;
    append_event(connection, summary, entry)?;
    Ok(())
}

fn append_event(
    connection: &Connection,
    summary: &TaskSummary,
    entry: &TaskJournalEntry,
) -> Result<u64, StoreError> {
    let n = connection.query_row(
        "INSERT INTO task_events (task_id, project_id, kind, by_actor, at, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING n",
        params![
            summary.id,
            summary.project_id,
            enum_text(entry.kind)?,
            to_json(&entry.by)?,
            entry.at,
            to_json(&entry.data)?
        ],
        |row| row.get(0),
    )?;
    unsigned(n)
}

fn holder(role: Option<String>, session: Option<String>) -> Result<TaskHolder, StoreError> {
    match (role, session) {
        (Some(role_id), None) => Ok(TaskHolder::Role { role_id }),
        (None, Some(session)) => Ok(TaskHolder::Cli { session }),
        _ => Err(StoreError::InvalidData("invalid task holder")),
    }
}

fn holder_columns(holder: Option<&TaskHolder>) -> (Option<&str>, Option<&str>) {
    match holder {
        Some(TaskHolder::Role { role_id }) => (Some(role_id), None),
        Some(TaskHolder::Cli { session }) => (None, Some(session)),
        None => (None, None),
    }
}

fn integer(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::InvalidData("task integer exceeds SQLite range"))
}

fn unsigned(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::InvalidData("task integer must be nonnegative"))
}

fn summary(
    row: &Row<'_>,
    outcome: Option<crate::wire::tasks::TaskOutcome>,
) -> Result<TaskSummary, StoreError> {
    let state = from_text(row, "state")?;
    let current = row
        .get::<_, Option<String>>("assignment_id")?
        .map(|assignment_id| {
            Ok::<_, StoreError>(TaskCurrentHolder {
                assignment_id,
                holder: holder(row.get("holder_role")?, row.get("holder_session")?)?,
                purpose: from_text(row, "purpose")?,
            })
        })
        .transpose()?;
    let step = match (state, current.as_ref().map(|current| current.purpose)) {
        (TaskState::Closed, _) => from_text(row, "last_step")?,
        (_, Some(purpose)) => super::tasks::step(purpose),
        _ => crate::wire::tasks::TaskStep::Pm,
    };
    Ok(TaskSummary {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        key: row.get("key")?,
        title: row.get("title")?,
        kind: from_text(row, "kind")?,
        state,
        step,
        status: if state == TaskState::Closed {
            TaskStatus::Closed
        } else {
            TaskStatus::Waiting
        },
        holder: current,
        parent_id: row.get("parent_id")?,
        worktree_id: row.get("worktree_id")?,
        branch: row.get("branch")?,
        head: row.get("head")?,
        report_id: row.get("report_id")?,
        stacked_on: row.get("stacked_on")?,
        review: None,
        ci: TaskCiState::None,
        outcome,
        created_at: timestamp(row.get("created_at")?),
        updated_at: timestamp(row.get("updated_at")?),
    })
}

pub(crate) fn step(purpose: TaskPurpose) -> crate::wire::tasks::TaskStep {
    use crate::wire::tasks::TaskStep;
    match purpose {
        TaskPurpose::Plan => TaskStep::Pm,
        TaskPurpose::Lead => TaskStep::Lead,
        TaskPurpose::Work => TaskStep::Worker,
        TaskPurpose::Review => TaskStep::Review,
    }
}

fn event(row: &Row<'_>) -> Result<TaskEvent, StoreError> {
    Ok(TaskEvent {
        n: unsigned(row.get("n")?)?,
        task_id: row.get("task_id")?,
        project_id: row.get("project_id")?,
        kind: from_text(row, "kind")?,
        by: from_json(row, "by_actor")?,
        at: timestamp(row.get("at")?),
        data: from_json(row, "data")?,
    })
}
