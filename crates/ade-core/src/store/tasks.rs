//! Task journal queries and the changes used by operation admission.

mod ci;
mod mail;
pub(super) mod merge;
mod raised;
mod reviews;
pub(crate) use reviews::Reviews;

use rusqlite::{Connection, Row, params};
use uuid::Uuid;

use super::{
    Millis, Store, StoreError,
    entities::{
        enum_text, from_json, from_text, optional_json, read_many, read_one, to_json,
        to_optional_json,
    },
};
use crate::{
    supervisor::timestamp,
    wire::strictness::Strictness,
    wire::tasks::{
        TaskActor, TaskAssignment, TaskAssignmentEnd, TaskAssignmentState, TaskBoardStatus,
        TaskCiState, TaskClose, TaskContinues, TaskCurrentHolder, TaskEvent, TaskEventData,
        TaskEventKind, TaskEventsArgs, TaskEventsResult, TaskHolder, TaskListArgs,
        TaskListArgsState, TaskListResult, TaskMail, TaskMailDelivery, TaskMailDeliveryReach,
        TaskMailKind, TaskMailOrigin, TaskMailbox, TaskNotice, TaskNoticeEvent, TaskPolicy,
        TaskPurpose, TaskRef, TaskReportRef, TaskReportResult, TaskState, TaskStatus, TaskSummary,
        TaskTarget, TaskWords, TaskWorkerEnded,
    },
    wire::terminals::HandedIn,
};

pub(crate) mod dispatch_queue;
mod journal;
pub(crate) use journal::{Notice, TaskWrite, millis};
pub use journal::{PlainNotice, TaskMutation};
pub(super) use journal::{
    apply as apply_mutation, end_generation, move_mail, observe_head, observe_vendor,
    observe_worktree, put_plain_notice, remove_holders, stays_stopped, waits_no_more,
};
pub(crate) use mail::Inbox;
pub use mail::NewMail;
pub(super) use mail::{
    WATCH as MAIL_WATCH, acknowledge, clear_pending_document_mail, fail_removed_mail, insert_mail,
    repeat_notices,
};
pub(crate) use raised::Stuck;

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

const HOLDER_COLUMNS: &str = concat!(
    "a.id AS assignment_id, a.role_id AS holder_role, a.session AS holder_session, a.purpose, a.attempt,
     EXISTS(SELECT 1 FROM terminals tm JOIN roles r ON r.id = tm.role_id
         WHERE tm.role_id = a.role_id
         AND (tm.state = 'starting' OR (tm.state = 'running' AND r.state IN ('starting','running')))) AS holder_working,
     EXISTS(SELECT 1 FROM messages m WHERE m.task_id = t.id AND ",
    raised::open_question!(),
    "    AND ((m.to_role_id IS NULL AND m.to_session IS NULL) OR ",
    raised::raised_to_owner!(),
    ")) AS owner_waiting,
     (SELECT r.verdict = 'approve' AND (
          json_extract(r.subject, '$.head') = t.head OR
          json_extract(r.subject, '$.sha256') = (SELECT sha256 FROM task_reports WHERE id = t.report_id)
      ) FROM review_receipts r WHERE r.task_id = t.id AND r.at >= t.opened_at
      ORDER BY r.round DESC LIMIT 1) AS approved,
     (SELECT count(*) FROM task_events e WHERE e.task_id = t.id AND e.kind = 'updated'
         AND json_type(e.data, '$.comment') = 'text') AS comment_count"
);

#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub summary: TaskSummary,
    pub opened_at: Millis,
    pub body: String,
    pub words: Vec<TaskWords>,
    pub max_review_rounds: Option<u64>,
    /// Where this task itself says it is merged. None: the parent's, else the policy's.
    pub own_target: Option<TaskTarget>,
    /// The step given to this task itself (strictness.md 3).
    pub own_strictness: Option<Strictness>,
    pub created_by: TaskActor,
    pub close: Option<TaskClose>,
    pub earlier_closes: Vec<TaskClose>,
    /// Not stored yet: the store writes it with the operation's own change.
    pub succession: Option<Box<Succession>>,
}

/// The planning assignment an operation gives its caller on a task with no planner
/// (tasks.md 2.2). It is stored ahead of that operation's change, in the same transaction, so a
/// refused operation leaves nothing.
#[derive(Debug, Clone)]
pub struct Succession {
    pub assignment: TaskAssignment,
    /// The holder of the newest planning assignment the task had.
    pub from: TaskHolder,
}

#[derive(Debug)]
pub struct TaskJournalEntry {
    pub kind: TaskEventKind,
    pub by: TaskActor,
    pub at: Millis,
    pub data: TaskEventData,
}

/// The commits that tasks name for a folder (core-ipc.md 4.4.11).
#[derive(Debug)]
pub(crate) struct FolderHeads {
    /// What was handed in from the folder, with whether that task is open.
    pub handed_in: Vec<(String, bool)>,
    /// What the folder's open tasks are built on.
    pub below: Vec<String>,
}

impl Store {
    pub(crate) fn folder_heads(&self, worktree: &str) -> Result<FolderHeads, StoreError> {
        Ok(FolderHeads {
            // Tasks can name the main folder for years. Those of the last days matter.
            handed_in: read_many(
                &self.connection,
                "SELECT head, state = 'open' FROM tasks
                 WHERE worktree_id = ?1 AND head IS NOT NULL
                 ORDER BY updated_at DESC, id DESC LIMIT 32",
                [worktree],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?,
            below: read_many(
                &self.connection,
                "SELECT DISTINCT below.head FROM tasks t JOIN tasks below ON below.id = t.stacked_on
                 WHERE t.worktree_id = ?1 AND t.state = 'open' AND below.head IS NOT NULL",
                [worktree],
                |row| Ok(row.get(0)?),
            )?,
        })
    }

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

    pub(crate) fn task_planning_holder(
        &self,
        project_id: &str,
        at: Millis,
    ) -> Result<Option<(TaskHolder, TaskPurpose)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT id, session, plans FROM (
                SELECT id, NULL AS session, seat = 'pm' AS plans, created_at FROM roles
                WHERE project_id = ?1 AND removed_at IS NULL AND seat IN ('pm','lead')
                UNION ALL
                SELECT NULL AS id, name, seat = 'pm', created_at FROM control_sessions
                WHERE project_id = ?1 AND expires_at > ?2 AND seat IN ('pm','lead')
             ) ORDER BY plans DESC, id IS NULL, created_at, coalesce(id, session) LIMIT 1",
            params![project_id, at],
            |row| {
                let purpose = if row.get::<_, bool>("plans")? {
                    TaskPurpose::Plan
                } else {
                    TaskPurpose::Lead
                };
                Ok((holder(row.get("id")?, row.get("session")?)?, purpose))
            },
        )
    }

    pub(crate) fn task_notices(&self, task_id: &str, n: u64) -> Result<Vec<TaskMail>, StoreError> {
        read_many(
            &self.connection,
            &format!(
                "{} WHERE task_id = ?1 AND kind = 'notice'
                     AND json_extract(notice, '$.n') = ?2 ORDER BY id",
                mail::MAIL
            ),
            params![task_id, integer(n)?],
            mail::row,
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
                    succession: None,
                    summary: summary(row, outcome)?,
                    opened_at: row.get("opened_at")?,
                    body: row.get("body")?,
                    words: from_json(row, "words")?,
                    max_review_rounds: row
                        .get::<_, Option<i64>>("max_review_rounds")?
                        .map(unsigned)
                        .transpose()?,
                    own_target: optional_json(row, "target")?,
                    own_strictness: optional_json(row, "strictness")?,
                    created_by: from_json(row, "created_by")?,
                    close,
                    earlier_closes: from_json(row, "earlier_closes")?,
                })
            },
        )?;
        if let Some(task) = &mut task {
            crate::strictness::show(self, task)?;
            self.with_task_ci(&mut task.summary)?;
            if task.summary.state == TaskState::Open
                && task.summary.holder.as_ref().is_none_or(|holder| {
                    matches!(holder.purpose, TaskPurpose::Plan | TaskPurpose::Lead)
                })
                && self
                    .task_review_slots(&task.summary.id, Some(task.opened_at), true)?
                    .last()
                    .is_some_and(|(_, slot)| slot.split())
            {
                let journal = self.task_reviews(&task.summary.id)?;
                journal.project_review_hold(task);
                if journal.latest_slot(task).is_some_and(|slot| {
                    if slot.called_off {
                        let still_offered = match &slot.subject {
                            crate::wire::tasks::TaskSubject::Commit { head, .. } => {
                                task.summary.head.as_ref() == Some(head)
                            }
                            crate::wire::tasks::TaskSubject::Report { report_id, .. } => {
                                task.summary.report_id.as_ref() == Some(report_id)
                            }
                        };
                        !still_offered || journal.called_off_refusal(task, &slot.subject).is_some()
                    } else {
                        slot.split()
                            && slot.summary_verdict(&journal, Some(&slot.subject))
                                == Some(crate::wire::tasks::TaskReviewSummaryVerdict::Changes)
                    }
                }) {
                    task.summary.step = crate::wire::tasks::TaskStep::Review;
                }
            }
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
        let board = args.board.as_ref().map(to_json).transpose()?;
        let mut tasks = read_many(
            &self.connection,
            &format!(
                "SELECT t.id, t.project_id, t.key, t.title, t.kind, t.state, t.last_step,
                        t.parent_id, t.worktree_id, t.branch, t.head, t.report_id, t.stacked_on,
                        t.created_at, t.updated_at, t.board, t.not_done, t.target, t.strictness,
                        json_extract(t.close, '$.outcome') AS outcome,
                        {HOLDER_COLUMNS}
                 FROM tasks t {HOLDER_JOIN}
                 WHERE t.project_id = ?1 AND (?2 IS NULL OR t.state = ?2)
                   AND (?3 IS NULL OR t.parent_id = ?3) AND (?4 IS NULL OR t.id < ?4)
                   AND (?5 IS NULL OR a.role_id = ?5) AND (?6 IS NULL OR a.session = ?6)
                   AND (json_extract(?8, '$.status') IS NULL
                        OR json_extract(t.board, '$.status') = json_extract(?8, '$.status'))
                   AND (json_extract(?8, '$.sprint_id') IS NULL
                        OR json_extract(t.board, '$.sprint_id') = json_extract(?8, '$.sprint_id')
                        OR json_extract(t.board, '$.legacy_sprint_id') = json_extract(?8, '$.sprint_id'))
                   AND (json_extract(?8, '$.archived') IS NULL
                        OR (json_extract(t.board, '$.archived_at') IS NOT NULL) = json_extract(?8, '$.archived'))
                   AND (json_extract(?8, '$.label') IS NULL OR EXISTS (
                        SELECT 1 FROM json_each(t.board, '$.labels')
                        WHERE value = json_extract(?8, '$.label')))
                   AND (json_extract(?8, '$.assignee') IS NULL OR EXISTS (
                        SELECT 1 FROM json_each(t.board, '$.assignees')
                        WHERE json_extract(value, '$.kind') = json_extract(?8, '$.assignee.kind')
                          AND json_extract(value, '$.id') = json_extract(?8, '$.assignee.id')))
                   AND (?9 IS NOT TRUE OR (json_array_length(t.not_done, '$.items') > 0
                        AND json_extract(t.not_done, '$.seen_at') IS NULL))
                 ORDER BY t.id DESC LIMIT ?7"
            ),
            params![
                args.project_id,
                state,
                args.parent_id,
                args.before,
                role,
                session,
                integer(limit.saturating_add(1))?,
                board,
                args.not_done,
            ],
            |row| {
                let summary = summary(row, super::entities::optional_text(row, "outcome")?)?;
                Ok((summary, super::strictness::link(row)?))
            },
        )?;
        let next = if tasks.len() as u64 > limit {
            tasks.pop();
            tasks.last().map(|(task, _)| task.id.clone())
        } else {
            None
        };
        let steps = crate::strictness::Steps::load(self, &args.project_id)?;
        let tasks = tasks
            .into_iter()
            .map(|(mut task, own)| {
                if let Some(steps) = &steps {
                    let judged = steps.task(self, &task, own)?;
                    judged.show(&mut task);
                }
                self.with_task_ci(&mut task)?;
                Ok(task)
            })
            .collect::<Result<_, StoreError>>()?;
        Ok(TaskListResult { tasks, next })
    }

    pub(crate) fn task_board_positions(
        &self,
        project: &str,
        status: TaskBoardStatus,
        except: Option<&str>,
    ) -> Result<Vec<(String, u32)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, json_extract(board, '$.position') AS position FROM tasks
             WHERE project_id = ?1 AND json_extract(board, '$.status') = ?2
                 AND (?3 IS NULL OR id != ?3)
                 AND json_extract(board, '$.archived_at') IS NULL
             ORDER BY position, id",
            params![project, enum_text(status)?, except],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    fn with_task_ci(&self, summary: &mut TaskSummary) -> Result<(), StoreError> {
        if let Some(head) = &summary.head {
            summary.ci = self.ci_task_state(summary, head)?;
        }
        settle_ci_status(&self.connection, summary)?;
        Ok(())
    }

    /// Apply the `failed` rule of tasks.md 2.5 once the CI state is known.
    pub(crate) fn settle_task_status(&self, summary: &mut TaskSummary) -> Result<(), StoreError> {
        settle_ci_status(&self.connection, summary)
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

    /// The newest row of a new session of this assignment, however many rows came after it.
    pub(crate) fn last_session_change(
        &self,
        task_id: &str,
        assignment: &str,
    ) -> Result<Option<TaskEvent>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM task_events WHERE task_id = ?1 AND kind = 'session_changed'
                 AND json_extract(data, '$.assignment_id') = ?2
             ORDER BY n DESC LIMIT 1",
            [task_id, assignment],
            event,
        )
    }

    /// Whether the notice after a failed press (tasks.md 2.4) has told of this very stop, by its
    /// time. Other notices do not count: a stop can stand here that none has told of.
    pub(crate) fn told_after_a_press(
        &self,
        task_id: &str,
        assignment: &str,
        stop: &TaskWorkerEnded,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM task_events WHERE task_id = ?1 AND kind = 'worker_ended'
                 AND json_extract(data, '$.assignment_id') = ?2
                 AND json_extract(data, '$.cause') = 'move'
                 AND json_extract(data, '$.worker_ended.reason') = ?3
                 AND json_extract(data, '$.worker_ended.at') = ?4)",
            params![task_id, assignment, enum_text(stop.reason)?, stop.at],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn stop_move_refusal(
        &self,
        task: &str,
        assignment: &str,
        stop: &TaskWorkerEnded,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT json_extract(data, '$.move_refusal') FROM task_events
             WHERE task_id = ?1 AND kind = 'worker_ended'
                 AND json_extract(data, '$.assignment_id') = ?2
                 AND json_extract(data, '$.worker_ended.reason') = ?3
                 AND json_extract(data, '$.worker_ended.at') = ?4
                 AND json_extract(data, '$.move_refusal') IS NOT NULL
             ORDER BY n DESC LIMIT 1",
            params![task, assignment, enum_text(stop.reason)?, stop.at],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn told_same_stop(
        &self,
        task: &str,
        assignment: &str,
        stop: &TaskWorkerEnded,
        text: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM task_events e JOIN messages m
                 ON m.task_id = e.task_id AND json_extract(m.notice, '$.n') = e.n
             WHERE e.task_id = ?1 AND e.kind = 'worker_ended'
                 AND json_extract(e.data, '$.assignment_id') = ?2
                 AND json_extract(e.data, '$.worker_ended.reason') = ?3
                 AND json_extract(e.data, '$.worker_ended.at') = ?4 AND m.text = ?5)",
            params![task, assignment, enum_text(stop.reason)?, stop.at, text],
            |row| row.get(0),
        )?)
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
                let slot: Option<crate::tasks::review_parts::Slot> =
                    optional_json(row, "review_slot")?;
                Ok(TaskAssignment {
                    id,
                    budget_round: slot.as_ref().map(|slot| slot.number),
                    part: slot
                        .as_ref()
                        .and_then(crate::tasks::review_parts::Slot::part),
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
                    worker_warning: None,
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

    /// The task had a PM or a lead, each of them was a role that is removed, and nothing is open
    /// or queued on it. A session stays a holder under its name, and what the owner gave to a
    /// worker stays the owner's (tasks.md 2.2).
    pub(crate) fn task_has_no_planner(&self, task_id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_assignments
                    WHERE task_id = ?1 AND purpose IN ('plan', 'lead'))
                AND NOT EXISTS(SELECT 1 FROM task_assignments a
                    LEFT JOIN roles r ON r.id = a.role_id
                    WHERE a.task_id = ?1 AND (a.ended_at IS NULL
                        OR (a.purpose IN ('plan', 'lead') AND r.removed_at IS NULL)))
                AND NOT EXISTS(SELECT 1 FROM task_dispatch_queue
                    WHERE task_id = ?1 AND state = 'queued')",
            [task_id],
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
                           max_review_rounds, state, last_step, created_by, created_at, opened_at, updated_at, board,
                           target, strictness)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'open', ?11, ?12, ?13, ?13, ?13, ?14, ?15, ?16)",
        params![
            summary.id, summary.project_id, summary.key, summary.title, enum_text(summary.kind)?,
            task.body, to_json(&task.words)?, summary.parent_id, summary.stacked_on,
            task.max_review_rounds.map(integer).transpose()?,
            enum_text(summary.step)?, to_json(&task.created_by)?, entry.at,
            to_json(summary.board.as_ref().ok_or(StoreError::InvalidData("missing task board"))?)?,
            to_optional_json(task.own_target.as_ref())?,
            to_optional_json(task.own_strictness.as_ref())?,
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
        journal::attach_active_generation(connection, &assignment.assignment_id, role, entry.at)?;
    }
    let n = append_event(connection, &summary.id, &summary.project_id, entry)?;
    if let Some(assignment) = &summary.holder
        && let TaskActor::Owner = entry.by
    {
        let (role_id, session) = holder_columns(Some(&assignment.holder));
        let notice = TaskNotice {
            queued_dispatch_id: None,
            error: None,
            subject: None,
            message_id: None,
            event: TaskNoticeEvent::Dispatched,
            n: Some(n),
            assignment_id: Some(assignment.assignment_id.clone()),
            receipt_id: None,
            result: None,
            run: None,
        };
        connection.execute(
            "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
                                   to_role_id, to_session, kind, notice, text, sent_at, state)
             VALUES (?1, ?2, ?3, (SELECT id FROM installation WHERE singleton = 1), ?4,
                     ?5, ?6, 'notice', ?7, ?8, ?9, 'queued')",
            params![
                Uuid::now_v7().to_string(),
                summary.project_id,
                summary.id,
                to_json(&TaskActor::Core)?,
                role_id,
                session,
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
    journal::put_succession(connection, task)?;
    journal::write_record(connection, task)?;
    append_event(
        connection,
        &task.summary.id,
        &task.summary.project_id,
        entry,
    )?;
    Ok(())
}

fn append_event(
    connection: &Connection,
    task_id: &str,
    project_id: &str,
    entry: &TaskJournalEntry,
) -> Result<u64, StoreError> {
    let n = connection.query_row(
        "INSERT INTO task_events (task_id, project_id, kind, by_actor, at, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING n",
        params![
            task_id,
            project_id,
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
        (_, Some(TaskPurpose::Plan | TaskPurpose::Lead))
            if row.get::<_, Option<bool>>("approved")?.unwrap_or(false) =>
        {
            crate::wire::tasks::TaskStep::Merge
        }
        (_, Some(purpose)) => super::tasks::step(purpose),
        _ => crate::wire::tasks::TaskStep::Pm,
    };
    Ok(TaskSummary {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        key: row.get("key")?,
        title: row.get("title")?,
        kind: from_text(row, "kind")?,
        board: Some(from_json(row, "board")?),
        comment_count: Some(unsigned(row.get("comment_count")?)?),
        state,
        step,
        status: if state == TaskState::Closed {
            TaskStatus::Closed
        } else if row.get("owner_waiting")? {
            TaskStatus::Owner
        } else if current
            .as_ref()
            .is_some_and(|holder| holder.purpose == TaskPurpose::Work)
            && row
                .get::<_, Option<i64>>("attempt")?
                .is_some_and(|attempt| attempt > 1)
        {
            TaskStatus::Returned
        } else if row.get("holder_working")? {
            TaskStatus::Working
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
        ci_reason: None,
        ci_standing: None,
        ci_told: None,
        outcome,
        not_done: optional_json(row, "not_done")?,
        target: None,
        strictness: None,
        destination_checks: None,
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

/// The `failed` rule of tasks.md 2.5, applied after the CI state is known: a
/// required check of `head` failed while a `plan` or `lead` holder holds the
/// task. It sits below `closed` and `owner` and above `working`/`waiting`; a
/// `work` holder (the only one `returned` applies to) can never be `failed`.
/// When the CI state stops being `Failed`, the status returns to the holder's
/// working/waiting state.
fn settle_ci_status(connection: &Connection, summary: &mut TaskSummary) -> Result<(), StoreError> {
    let planning = summary
        .holder
        .as_ref()
        .is_some_and(|holder| matches!(holder.purpose, TaskPurpose::Plan | TaskPurpose::Lead));
    let failed = summary.state == TaskState::Open
        && planning
        && summary.ci == TaskCiState::Failed
        && matches!(
            summary.status,
            TaskStatus::Working | TaskStatus::Waiting | TaskStatus::Failed
        );
    if failed {
        summary.status = TaskStatus::Failed;
    } else if summary.status == TaskStatus::Failed {
        summary.status = if holder_working(connection, summary)? {
            TaskStatus::Working
        } else {
            TaskStatus::Waiting
        };
    }
    Ok(())
}

/// The holder's agent is starting or running, as HOLDER_COLUMNS computes it.
/// A session holder has no process ADE can see, so it is never working.
fn holder_working(connection: &Connection, summary: &TaskSummary) -> Result<bool, StoreError> {
    let Some(current) = &summary.holder else {
        return Ok(false);
    };
    let TaskHolder::Role { role_id } = &current.holder else {
        return Ok(false);
    };
    role_working(connection, role_id)
}

fn role_working(connection: &Connection, role_id: &str) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM terminals tm JOIN roles r ON r.id = tm.role_id
            WHERE tm.role_id = ?1
              AND (tm.state = 'starting' OR (tm.state = 'running' AND r.state IN ('starting','running'))))",
        [role_id],
        |row| row.get(0),
    )?)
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

impl Store {
    pub(crate) fn task_session_seat(
        &self,
        project: &str,
        session: &str,
        at: Millis,
    ) -> Result<Option<crate::wire::control::ControlSet>, StoreError> {
        read_one(
            &self.connection,
            "SELECT seat FROM control_sessions WHERE project_id = ?1 AND name = ?2 AND expires_at > ?3",
            params![project, session, at],
            |row| from_text(row, "seat"),
        )
    }

    pub(crate) fn task_busy_role(&self, role: &str) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT task_id FROM task_assignments WHERE role_id = ?1 AND ended_at IS NULL
                 AND purpose IN ('work','review')",
            [role],
            |row| Ok(row.get(0)?),
        )
    }

    /// Whether the role holds a task given for work or review, or has handed it in and can get it
    /// back: the newest assignment of its purpose on an open task, unless that was taken from it.
    pub(crate) fn task_in_hand(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM task_assignments a JOIN tasks t ON t.id = a.task_id
                 WHERE a.role_id = ?1 AND t.state = 'open' AND a.purpose IN ('work','review')
                   AND (a.ended_at IS NULL
                        OR json_extract(a.\"end\", '$.reason') IN ('returned','reviewed'))
                   AND NOT EXISTS (
                       SELECT 1 FROM task_assignments later
                       WHERE later.task_id = a.task_id AND later.purpose = a.purpose
                         AND (later.started_at, later.id) > (a.started_at, a.id)))",
            [role],
            |row| row.get(0),
        )?)
    }

    /// The state of every task the role worked on, including ended assignments.
    pub(crate) fn task_history_open(&self, role: &str) -> Result<Option<bool>, StoreError> {
        Ok(self.connection.query_row(
            "SELECT max(t.state = 'open') FROM task_assignments a JOIN tasks t ON t.id = a.task_id
             WHERE a.role_id = ?1 AND a.purpose IN ('work','review')",
            [role],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn task_open_children(&self, id: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id FROM tasks WHERE parent_id = ?1 AND state = 'open' ORDER BY id",
            [id],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_planning_ids(
        &self,
        project: &str,
        from: &TaskHolder,
    ) -> Result<Vec<String>, StoreError> {
        let (role, session) = holder_columns(Some(from));
        read_many(
            &self.connection,
            "SELECT DISTINCT t.id FROM tasks t JOIN task_assignments a ON a.task_id = t.id
             WHERE t.project_id = ?1 AND a.ended_at IS NULL AND a.purpose IN ('plan','lead')
               AND (a.role_id = ?2 OR a.session = ?3) ORDER BY t.id",
            params![project, role, session],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_unread_for(
        &self,
        project: &str,
        holder: &TaskHolder,
        ids: Option<&Vec<String>>,
    ) -> Result<u64, StoreError> {
        let (role, session) = holder_columns(Some(holder));
        unsigned(self.connection.query_row(
            &format!(
                "SELECT count(*) FROM messages m WHERE project_id = ?1
                 AND (to_role_id = ?2 OR to_session = ?3) AND state IN ('queued','delivered')
                 AND NOT ({})
                 AND (?4 IS NULL OR task_id IN (SELECT value FROM json_each(?4)))",
                mail::LAUNCH_NOTICE
            ),
            params![project, role, session, ids.map(to_json).transpose()?],
            |row| row.get::<_, i64>(0),
        )?)
    }

    /// Historical work and review participation, including closed tasks.
    pub fn tasks_worked_by(&self, role: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT task_id FROM task_assignments WHERE role_id = ?1
             AND purpose IN ('work','review') ORDER BY task_id",
            [role],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_max_event(&self) -> Result<u64, StoreError> {
        unsigned(self.connection.query_row(
            "SELECT coalesce(max(n), 0) FROM task_events",
            [],
            |row| row.get::<_, i64>(0),
        )?)
    }

    pub(crate) fn task_events_after(&self, n: u64) -> Result<Vec<TaskEvent>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM task_events WHERE n > ?1 ORDER BY n",
            [integer(n)?],
            event,
        )
    }

    pub(crate) fn task_open_for_role(&self, role: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.id FROM tasks t JOIN task_assignments a ON a.task_id = t.id
             WHERE a.role_id = ?1 AND a.ended_at IS NULL
             GROUP BY t.id ORDER BY max(a.purpose IN ('work','review')) DESC, t.id DESC",
            [role],
            |row| Ok(row.get(0)?),
        )
    }

    /// Open work and dispatches still awaiting the outcome of a removal stop.
    pub(crate) fn ended_with_work(&self) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT term.id FROM terminals term
             JOIN task_assignments a ON a.role_id = term.role_id
             JOIN generations g ON g.terminal_id = term.id AND g.n = term.generation
             WHERE term.closed_at IS NULL AND a.ended_at IS NULL AND a.purpose IN ('work','review')
               AND g.ended_at IS NOT NULL
             UNION
             SELECT term.id FROM terminals term
             JOIN task_dispatch_queue q ON q.target_role_id = term.role_id
             JOIN generations g ON g.terminal_id = term.id AND g.n = term.generation
             WHERE term.closed_at IS NULL AND g.ended_at IS NOT NULL
               AND q.state = 'queued' AND q.reason = 'author_running' AND q.idle_input = 0
               AND q.target_generation = term.generation
               AND json_extract(g.launch, '$.adapter.removed_from_plan') = 1",
            [],
            |row| Ok(row.get(0)?),
        )
    }

    /// Those of them whose work waits for the reset of a limit, with that reset.
    pub(crate) fn ended_at_limit(&self) -> Result<Vec<(String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT term.id, json_extract(a.worker_ended, '$.until') FROM terminals term
             JOIN task_assignments a ON a.role_id = term.role_id
             JOIN generations g ON g.terminal_id = term.id AND g.n = term.generation
             WHERE term.closed_at IS NULL AND a.ended_at IS NULL AND a.purpose IN ('work','review')
               AND g.ended_at IS NOT NULL
               AND json_extract(a.worker_ended, '$.reason') = 'at_limit'
               AND json_extract(a.worker_ended, '$.until') IS NOT NULL
               AND json_extract(a.worker_ended, '$.wait_over') IS NULL",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    /// The role's latest assignment, where it ended by the role's own return or verdict, this
    /// generation was its last, and no open assignment followed. A person's stop hides it only
    /// when recorded before this generation's exit (tasks.md 2.8, conditions 3 to 5).
    pub(crate) fn handed_in(
        &self,
        role: &str,
        terminal: &str,
        generation: u64,
        ended_at: Millis,
    ) -> Result<Option<HandedIn>, StoreError> {
        read_one(
            &self.connection,
            "SELECT a.purpose, a.attempt, a.\"end\" AS ending, r.round, r.verdict,
                 EXISTS (SELECT 1 FROM task_dispatch_queue
                     WHERE target_role_id = ?1 AND state = 'queued') AS queued,
                 EXISTS (SELECT 1 FROM role_person_stops WHERE role_id = ?1) AS person_stop
             FROM (SELECT * FROM task_assignments WHERE role_id = ?1
                   ORDER BY started_at DESC, id DESC LIMIT 1) a
             LEFT JOIN review_receipts r ON r.task_id = a.task_id AND r.assignment_id = a.id
             WHERE a.purpose IN ('work','review')
               AND json_extract(a.\"end\", '$.reason') IN ('returned','reviewed')
               AND (SELECT terminal_id = ?2 AND generation = ?3 FROM assignment_generations
                    WHERE assignment_id = a.id
                    ORDER BY started_at DESC, terminal_id DESC, generation DESC LIMIT 1)
               AND NOT EXISTS (SELECT 1 FROM task_assignments
                    WHERE role_id = ?1 AND ended_at IS NULL)
               AND NOT EXISTS (SELECT 1 FROM role_person_stops s
                    WHERE s.role_id = ?1 AND s.stopped_at <= ?4)",
            params![role, terminal, integer(generation)?, ended_at],
            |row| {
                let end: TaskAssignmentEnd = from_json(row, "ending")?;
                // Only a submitted review has a receipt, and it ends without a result.
                let verdict = (row.get::<_, Option<String>>("verdict")?)
                    .map(|_| from_text(row, "verdict"))
                    .transpose()?;
                let round = match row.get::<_, Option<i64>>("round")? {
                    Some(round) => round,
                    None => row.get("attempt")?,
                };
                Ok(HandedIn {
                    purpose: from_text(row, "purpose")?,
                    result: end.result,
                    verdict,
                    round: unsigned(round)?,
                    at: end.at,
                    dispatch_queued: row.get("queued")?,
                    person_stop: row.get("person_stop")?,
                })
            },
        )
    }

    pub(crate) fn task_open_for_generation(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Vec<String>, StoreError> {
        read_many(&self.connection,
            "SELECT a.task_id FROM terminals term JOIN task_assignments a ON a.role_id = term.role_id
             JOIN assignment_generations g ON g.assignment_id = a.id AND g.terminal_id = term.id
             WHERE term.id = ?1 AND g.generation = ?2 AND g.ended_at IS NULL AND a.ended_at IS NULL
               AND a.purpose IN ('work','review')",
            params![terminal, integer(generation)?], |row| Ok(row.get(0)?))
    }
}

pub(crate) struct CloseEvidence {
    pub(crate) reviews: Vec<(
        String,
        crate::wire::tasks::TaskVerdict,
        crate::wire::tasks::TaskSubject,
    )>,
    pub(crate) findings: Vec<Option<crate::wire::tasks::TaskFindingAction>>,
    pub(crate) verified: Option<crate::wire::tasks::TaskFixVerification>,
    pub(crate) checks: Vec<crate::wire::tasks::TaskCiReceipt>,
    pub(crate) regressions: u64,
}

impl Store {
    /// The round that a running review of the task will have (5.2).
    pub(crate) fn task_review_round(&self, task: &str) -> Result<u64, StoreError> {
        journal::review_round(&self.connection, task)
    }

    /// The rounds of this opening that are taken: answered, or given out and not answered yet.
    pub(crate) fn task_used_review_rounds(&self, task: &TaskRecord) -> Result<u64, StoreError> {
        self.task_review_rounds_in_opening(&task.summary.id, false)
    }

    /// The rounds of this opening that somebody answered, for a close. A round in which one part
    /// was answered is one, and a review that nobody answered is none.
    pub(crate) fn task_answered_review_rounds(&self, task: &TaskRecord) -> Result<u64, StoreError> {
        self.task_review_rounds_in_opening(&task.summary.id, true)
    }

    fn task_review_rounds_in_opening(&self, id: &str, answered: bool) -> Result<u64, StoreError> {
        unsigned(self.connection.query_row(
            "SELECT
               (SELECT count(DISTINCT json_extract(a.review_slot, '$.number'))
                FROM task_assignments a
                WHERE a.task_id = t.id AND json_extract(a.review_slot, '$.opening') = t.opened_at
                  AND ((NOT ?2 AND a.ended_at IS NULL) OR EXISTS
                       (SELECT 1 FROM review_receipts r WHERE r.assignment_id = a.id)))
               + (SELECT count(*) FROM review_receipts r WHERE r.task_id = t.id AND r.at >= t.opened_at
                  AND NOT EXISTS (SELECT 1 FROM task_assignments a
                                  WHERE a.id = r.assignment_id AND a.review_slot IS NOT NULL))
             FROM tasks t WHERE t.id = ?1",
            params![id, answered],
            |row| row.get::<_, i64>(0),
        )?)
    }

    pub(crate) fn task_close_evidence(
        &self,
        task: &TaskRecord,
        integration_head: Option<&str>,
    ) -> Result<CloseEvidence, StoreError> {
        let since = params![task.summary.id, task.opened_at];
        Ok(CloseEvidence {
            reviews: read_many(&self.connection,
                "SELECT id, verdict, subject FROM review_receipts
                 WHERE task_id = ?1 AND at >= ?2 ORDER BY round", since,
                |row| Ok((row.get(0)?, from_text(row, "verdict")?, from_json(row, "subject")?)))?,
            findings: read_many(&self.connection,
                "SELECT action FROM review_findings f WHERE f.task_id = ?1 AND EXISTS (
                    SELECT 1 FROM finding_reports fr JOIN review_receipts r ON r.id = fr.receipt_id
                    WHERE fr.task_id = f.task_id AND fr.finding_id = f.id AND fr.severity = 'blocking' AND r.at >= ?2
                 )", since, |row| optional_json(row, "action"))?,
            verified: read_one(&self.connection,
                "SELECT data FROM fix_verifications WHERE task_id = ?1 AND at >= ?2
                 ORDER BY at DESC, id DESC LIMIT 1", since, |row| from_json(row, "data"))?,
            checks: read_many(&self.connection,
                "SELECT data FROM ci_receipts WHERE project_id = ?1 AND read_at >= ?3
                 AND (head = ?4 OR head = ?5 OR head IN (
                    SELECT json_extract(data, '$.head') FROM task_events
                    WHERE task_id = ?2 AND at >= ?3 AND kind IN ('returned','updated')
                    UNION
                    SELECT json_extract(r.data, '$.integration_head')
                    FROM merge_receipts r JOIN merge_members m ON m.receipt_id = r.id
                    WHERE m.task_id = ?2 AND r.at >= ?3
                 )) ORDER BY read_at, id",
                params![task.summary.project_id, task.summary.id, task.opened_at, task.summary.head, integration_head],
                |row| from_json(row, "data"))?,
            regressions: unsigned(self.connection.query_row(
                "SELECT count(*) FROM task_events WHERE task_id = ?1 AND kind = 'regression'",
                [&task.summary.id], |row| row.get::<_, i64>(0))?)?,
        })
    }
}

impl Store {
    pub(crate) fn task_for_assignment(&self, id: &str) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT task_id FROM task_assignments WHERE id = ?1",
            [id],
            |row| Ok(row.get(0)?),
        )
    }
}

impl Store {
    /// Start-up (tasks.md 6.2). A session has no generation: only its lease
    /// returns what it has.
    pub(crate) fn recover_task_mail(&mut self) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        let ids = read_many(
            &transaction,
            "SELECT id FROM messages WHERE state = 'delivered'
                 AND delivered_terminal_id IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM generations g WHERE g.terminal_id = delivered_terminal_id
                   AND g.n = delivered_generation AND g.ended_at IS NULL
             ) ORDER BY id",
            [],
            |row| Ok(row.get::<_, String>(0)?),
        )?;
        mail::release(&transaction, &ids, crate::supervisor::now())?;
        transaction.execute(
            "UPDATE messages SET nudge = json_set(nudge, '$.result', 'unconfirmed')
             WHERE json_extract(nudge, '$.result') = 'pending'",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }
}
