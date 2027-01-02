use std::collections::HashMap;

use super::{append_event, holder_columns, integer, summary};
use crate::{
    store::{
        Store, StoreError,
        entities::{from_json, read_many, read_one, to_json},
        strictness::link,
        tasks::{HOLDER_COLUMNS, HOLDER_JOIN, TaskJournalEntry},
    },
    strictness::{Link, Steps, merge_checks},
    supervisor::timestamp,
    tasks::ci_receipts::{CiEvidence, CiResult, link_receipts, standing::Standing},
    wire::{
        events::SubscriptionData,
        tasks::{
            TaskActor, TaskCiChecks, TaskCiReceipt, TaskCiReceiptRun, TaskCiReceiptStatus,
            TaskCiStandingState, TaskCiState, TaskEventData, TaskEventKind, TaskHolder, TaskMail,
            TaskMailDelivery, TaskMailDeliveryReach, TaskMailDeliveryState, TaskMailKind,
            TaskMailOrigin, TaskMailUpdatedData, TaskMailbox, TaskNotice, TaskNoticeEvent,
            TaskNoticeRun, TaskSubjectRef, TaskSummary, TaskUpdatedData,
        },
    },
};
use rusqlite::{Connection, ToSql, params};
use uuid::Uuid;

/// Who a CI notice goes to.
struct Recipient {
    /// The task's lead or plan holder, who hears every final result.
    chain: bool,
    /// None for the PM, whose notice belongs to no assignment.
    assignment_id: Option<String>,
    holder: TaskHolder,
    active: bool,
}

/// The open tasks that offer a commit and ask for its checks, each with its PM.
type Offering = Vec<(TaskSummary, Option<String>)>;

impl Store {
    /// The commits that open tasks offer, in projects with a policy. Whether one has to pass checks
    /// depends on the steps of its tasks.
    pub(crate) fn ci_open_heads(&self) -> Result<Vec<(String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT t.project_id, t.head FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.state = 'open' AND t.head IS NOT NULL AND p.removed_at IS NULL
               AND p.task_policy IS NOT NULL
             ORDER BY t.project_id, t.head",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub(crate) fn ci_head_is_open(&self, project: &str, head: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.project_id = ?1 AND t.head = ?2 AND t.state = 'open'
               AND p.removed_at IS NULL AND p.task_policy IS NOT NULL)",
            params![project, head],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn ci_history(
        &self,
        project: &str,
        head: &str,
    ) -> Result<Vec<TaskCiReceipt>, StoreError> {
        Ok(self
            .ci_evidence(project, head)?
            .into_iter()
            .map(|r| r.receipt)
            .collect())
    }

    pub(crate) fn ci_evidence(
        &self,
        project: &str,
        head: &str,
    ) -> Result<Vec<CiEvidence>, StoreError> {
        history(&self.connection, project, head)
    }

    pub(crate) fn save_ci(
        &mut self,
        project: &str,
        head: &str,
        policy: &TaskCiChecks,
        receipts: &mut [CiEvidence],
        at: i64,
        publish: Option<TaskCiState>,
    ) -> Result<(CiResult, Vec<SubscriptionData>), StoreError> {
        let offering = match publish {
            Some(_) => self.ci_offering(project, head)?,
            None => Offering::new(),
        };
        let tx = self.connection.transaction()?;
        let existing = history(&tx, project, head)?;
        let mut existing: HashMap<_, _> = existing.into_iter().map(|r| (r.check_id, r)).collect();
        for receipt in receipts.iter_mut() {
            if let Some(previous) = existing.remove(&receipt.check_id) {
                receipt.receipt.id = previous.receipt.id;
            }
        }
        link_receipts(head, policy, receipts);
        // Newer receipts are inserted before an older row can reference them.
        for receipt in receipts.iter() {
            let run = receipt.run.as_ref();
            tx.execute(
                "INSERT INTO ci_receipts (id, project_id, head, check_name, check_id, run_id,
                                          attempt, data, accepted, final, superseded_by, read_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                    run_id = CASE WHEN final THEN run_id ELSE excluded.run_id END,
                    attempt = CASE WHEN final THEN attempt ELSE excluded.attempt END,
                    data = CASE WHEN NOT final THEN excluded.data
                        ELSE json_patch(data, (
                            SELECT json_group_object(key, json(value)) FROM json_each(excluded.data)
                            WHERE key IN ('workflow', 'times'))) END,
                    accepted = CASE WHEN final THEN accepted ELSE excluded.accepted END,
                    final = final OR excluded.final, superseded_by = excluded.superseded_by,
                    read_at = CASE WHEN final THEN read_at ELSE excluded.read_at END",
                params![
                    receipt.id,
                    project,
                    head,
                    receipt.check,
                    integer(receipt.check_id)?,
                    run.map(|r| integer(r.id)).transpose()?,
                    run.map(|r| integer(r.attempt)).transpose()?,
                    to_json(receipt)?,
                    receipt.accepted,
                    receipt.status == TaskCiReceiptStatus::Completed,
                    receipt.superseded_by,
                    at,
                ],
            )?;
        }
        let result = crate::tasks::ci_receipts::assess(head, policy, receipts);
        let events = publish
            .map(|previous| {
                let changed = previous != result.state;
                publishable_ci(&tx, project, head, &result, offering, at, changed)
            })
            .transpose()?
            .unwrap_or_default();
        tx.commit()?;
        Ok((result, events))
    }

    /// The project's last finished results of one check, the newest first.
    pub(crate) fn ci_check_history(
        &self,
        project: &str,
        check: &str,
    ) -> Result<Vec<CiEvidence>, StoreError> {
        read_many(
            &self.connection,
            "SELECT data FROM ci_receipts WHERE project_id = ?1 AND check_name = ?2 AND final
             ORDER BY check_id DESC LIMIT 5",
            params![project, check],
            |row| from_json(row, "data"),
        )
    }

    fn ci_offering(&self, project: &str, head: &str) -> Result<Offering, StoreError> {
        self.ci_tasks(project, head)?
            .into_iter()
            .map(|task| {
                let (_, pm) = self.ci_author_and_pm(project, &task.id)?;
                Ok((task, pm))
            })
            .collect()
    }

    /// The open tasks that offer the commit, without those whose step asks for no checks.
    fn ci_tasks(&self, project: &str, head: &str) -> Result<Vec<TaskSummary>, StoreError> {
        let mut tasks = open_tasks(&self.connection, project, head)?;
        if let Some(steps) = Steps::load(self, project)? {
            for (task, own) in &mut tasks {
                let judged = steps.task(self, task, std::mem::take(own))?;
                judged.show(task);
            }
            tasks.retain(|(task, _)| {
                task.strictness.is_none()
                    || merge_checks(steps.policy(), task) != TaskCiChecks::None
            });
        }
        Ok(tasks.into_iter().map(|(task, _)| task).collect())
    }

    fn ci_author_and_pm(
        &self,
        project: &str,
        task_id: &str,
    ) -> Result<(Option<String>, Option<String>), StoreError> {
        let author = author(&self.connection, task_id)?;
        let (role, _) = holder_columns(author.as_ref().map(|author| &author.holder));
        let pm = crate::supervisor::duty::pm_of(self, project, role)?;
        Ok((role.map(str::to_owned), pm))
    }

    /// The roles a notice of failed or stalled CI goes to, beside the lead or
    /// plan holder.
    pub(crate) fn ci_told(&self, project: &str, task_id: &str) -> Result<Vec<String>, StoreError> {
        let (author, pm) = self.ci_author_and_pm(project, task_id)?;
        let pm = pm.filter(|pm| author.as_ref() != Some(pm));
        Ok(author.into_iter().chain(pm).collect())
    }

    /// Tell of a stall those who hear of a failure. A notice newer than
    /// GitHub's last change says that it was told, also after a restart.
    pub(crate) fn stall_notices(
        &mut self,
        project: &str,
        head: &str,
        stall: &Standing,
        at: i64,
    ) -> Result<Vec<SubscriptionData>, StoreError> {
        let offering = self.ci_offering(project, head)?;
        let tx = self.connection.transaction()?;
        let receipt_id = history(&tx, project, head)?
            .into_iter()
            .find(|receipt| Some(receipt.check_id) == stall.check_id)
            .map(|receipt| receipt.receipt.id);
        let TaskNoticeRun { id, attempt } =
            stall.run.unwrap_or(TaskNoticeRun { id: 0, attempt: 0 });
        let check = &stall.view.check;
        let minutes = (at - stall.since) / 60_000;
        let (result, words) = match stall.view.state {
            TaskCiStandingState::NoChange => ("no_change", ": no change"),
            _ => ("not_started", " has not started"),
        };
        let text = format!(
            "CI check {check}{words} for {minutes} minutes. {}",
            stall.view.url
        );
        let mut updates = Vec::new();
        for (task, pm) in offering {
            for recipient in recipients(&tx, &task.id, pm.as_ref())? {
                let told = told(
                    &tx,
                    "SELECT EXISTS(SELECT 1 FROM messages m
                      WHERE m.task_id = ?1 AND m.kind = 'notice'
                        AND json_extract(m.notice, '$.event') = 'ci_stalled'
                        AND json_extract(m.notice, '$.subject.head') = ?5
                        AND coalesce(json_extract(m.notice, '$.run.id'), 0) = ?6
                        AND coalesce(json_extract(m.notice, '$.run.attempt'), 0) = ?7
                        AND (?6 != 0 OR json_extract(m.notice, '$.receipt_id') IS ?8)
                        AND m.sent_at > ?9",
                    &task.id,
                    &recipient,
                    params![
                        head,
                        integer(id)?,
                        integer(attempt)?,
                        receipt_id,
                        stall.since
                    ],
                )?;
                if told {
                    continue;
                }
                let notice = TaskNotice {
                    queued_dispatch_id: None,
                    error: None,
                    subject: Some(TaskSubjectRef::Commit { head: head.into() }),
                    message_id: None,
                    event: TaskNoticeEvent::CiStalled,
                    n: None,
                    assignment_id: recipient.assignment_id.clone(),
                    receipt_id: receipt_id.clone(),
                    result: Some(result.into()),
                    run: stall.run,
                };
                updates.push(put_notice(
                    &tx, project, &task.id, recipient, notice, &text, at,
                )?);
            }
        }
        tx.commit()?;
        Ok(updates)
    }

    pub(crate) fn ci_state_updates(
        &self,
        project: &str,
        head: &str,
        ci: TaskCiState,
    ) -> Result<Vec<SubscriptionData>, StoreError> {
        let mut updates = Vec::new();
        for mut task in self.ci_tasks(project, head)? {
            task.ci = ci;
            super::settle_ci_status(&self.connection, &mut task)?;
            updates.push(SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task,
                event: None,
            })));
        }
        Ok(updates)
    }

    /// By the step the task's summary shows.
    pub(crate) fn ci_task_state(
        &self,
        task: &TaskSummary,
        head: &str,
    ) -> Result<TaskCiState, StoreError> {
        let Some(policy) = self.task_policy(&task.project_id)? else {
            return Ok(TaskCiState::None);
        };
        let by_step = policy.ci == TaskCiChecks::None;
        let checks = merge_checks(&policy, task);
        if checks == TaskCiChecks::None {
            return Ok(TaskCiState::None);
        }
        let receipts = self.ci_evidence(&task.project_id, head)?;
        // Whether the origin has checks to read shows only its first answer, and for a closed task
        // it is not read again.
        if receipts.is_empty() && (by_step || self.closed_without_ci(task)?) {
            return Ok(TaskCiState::None);
        }
        Ok(crate::tasks::ci_receipts::assess(head, &checks, &receipts).state)
    }

    fn closed_without_ci(&self, task: &TaskSummary) -> Result<bool, StoreError> {
        let found = read_one(
            &self.connection,
            "SELECT 1 FROM tasks
             WHERE id = ?1 AND state = 'closed' AND json_extract(close, '$.gate.result') = 'none'",
            [&task.id],
            |_| Ok(()),
        )?;
        Ok(found.is_some())
    }
}

fn open_tasks(
    connection: &Connection,
    project: &str,
    head: &str,
) -> Result<Vec<(TaskSummary, Link)>, StoreError> {
    read_many(
        connection,
        &format!(
            "SELECT t.*, {HOLDER_COLUMNS} FROM tasks t {HOLDER_JOIN}
             WHERE t.project_id = ?1 AND t.head = ?2 AND t.state = 'open'"
        ),
        params![project, head],
        |row| Ok((summary(row, None)?, link(row)?)),
    )
}

fn publishable_ci(
    tx: &Connection,
    project: &str,
    head: &str,
    result: &CiResult,
    offering: Offering,
    at: i64,
    changed: bool,
) -> Result<Vec<SubscriptionData>, StoreError> {
    let final_receipt = result.final_receipt();
    let history = history(tx, project, head)?;
    let mut updates = Vec::new();
    for (mut task, pm) in offering {
        let mut last = None;
        for receipt in history
            .iter()
            .rev()
            .filter(|r| r.status == TaskCiReceiptStatus::Completed)
        {
            let event = read_one(
                tx,
                "SELECT * FROM task_events WHERE task_id = ?1 AND kind = 'ci_updated'
                       AND json_extract(data, '$.receipt_id') = ?2 LIMIT 1",
                params![task.id, receipt.id],
                super::event,
            )?;
            if event.is_none() {
                append_event(
                    tx,
                    &task.id,
                    &task.project_id,
                    &TaskJournalEntry {
                        kind: TaskEventKind::CiUpdated,
                        by: TaskActor::Core,
                        at,
                        data: TaskEventData {
                            receipt_id: Some(receipt.id.clone()),
                            head: Some(head.into()),
                            ..Default::default()
                        },
                    },
                )?;
                last = Some(receipt.id.as_str());
            }
        }
        if let Some(receipt) = final_receipt {
            let state = result.state;
            updates.extend(final_notices(
                tx,
                &task.id,
                receipt,
                &history,
                state,
                pm.as_ref(),
                at,
            )?);
        }
        if changed || last.is_some() {
            let event = last
                .map(|_| {
                    read_one(
                        tx,
                        "SELECT * FROM task_events WHERE task_id = ?1 ORDER BY n DESC LIMIT 1",
                        [&task.id],
                        super::event,
                    )
                })
                .transpose()?
                .flatten();
            task.ci = result.state;
            super::settle_ci_status(tx, &mut task)?;
            updates.push(SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task,
                event,
            })));
        }
    }
    Ok(updates)
}

fn history(
    connection: &Connection,
    project: &str,
    head: &str,
) -> Result<Vec<CiEvidence>, StoreError> {
    read_many(
        connection,
        "SELECT data, superseded_by FROM ci_receipts WHERE project_id = ?1 AND head = ?2
         ORDER BY check_id DESC",
        params![project, head],
        |row| {
            let mut receipt: CiEvidence = from_json(row, "data")?;
            receipt.receipt.superseded_by = row.get("superseded_by")?;
            Ok(receipt)
        },
    )
}

/// The role or session of one assignment, when it still exists.
fn assigned(
    connection: &Connection,
    task_id: &str,
    which: &str,
) -> Result<Option<Recipient>, StoreError> {
    read_one(
        connection,
        &format!(
            "SELECT a.id, a.role_id, a.session, EXISTS(SELECT 1 FROM terminals
                WHERE role_id = a.role_id AND state IN ('starting', 'running')) AS active
             FROM task_assignments a LEFT JOIN roles r ON r.id = a.role_id
             WHERE a.task_id = ?1 AND r.removed_at IS NULL AND {which} LIMIT 1"
        ),
        [task_id],
        |row| {
            Ok(Recipient {
                chain: false,
                assignment_id: row.get("id")?,
                holder: super::holder(row.get("role_id")?, row.get("session")?)?,
                active: row.get("active")?,
            })
        },
    )
}

/// The holder of the task's last work, whether or not it was returned.
fn author(connection: &Connection, task_id: &str) -> Result<Option<Recipient>, StoreError> {
    assigned(
        connection,
        task_id,
        "a.id = (SELECT max(id) FROM task_assignments WHERE task_id = ?1 AND purpose = 'work')",
    )
}

fn chain(connection: &Connection, task_id: &str) -> Result<Option<Recipient>, StoreError> {
    let holder = assigned(
        connection,
        task_id,
        "a.ended_at IS NULL AND a.purpose IN ('lead', 'plan')
         ORDER BY a.purpose = 'lead' DESC, a.id DESC",
    )?;
    Ok(holder.map(|holder| Recipient {
        chain: true,
        ..holder
    }))
}

/// Who hears of CI that needs somebody: the lead or plan holder, the author
/// and the PM. One that is two of these comes once.
fn recipients(
    connection: &Connection,
    task_id: &str,
    pm: Option<&String>,
) -> Result<Vec<Recipient>, StoreError> {
    let pm = pm
        .map(|pm| {
            Ok::<_, StoreError>(Recipient {
                chain: false,
                assignment_id: None,
                holder: TaskHolder::Role {
                    role_id: pm.clone(),
                },
                active: connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM terminals
                        WHERE role_id = ?1 AND state IN ('starting', 'running'))",
                    [pm],
                    |row| row.get(0),
                )?,
            })
        })
        .transpose()?;
    let mut recipients = Vec::<Recipient>::new();
    for next in [
        chain(connection, task_id)?,
        author(connection, task_id)?,
        pm,
    ]
    .into_iter()
    .flatten()
    {
        if recipients.iter().all(|known| known.holder != next.holder) {
            recipients.push(next);
        }
    }
    Ok(recipients)
}

/// Whether a notice reached this recipient. For the lead or plan holder one to
/// an earlier holder counts, so a new holder is not told of old results.
/// `sql` opens the EXISTS and reads `rest` from ?5 on.
fn told(
    tx: &Connection,
    sql: &str,
    task_id: &str,
    to: &Recipient,
    rest: &[&dyn ToSql],
) -> Result<bool, StoreError> {
    let (role, session) = holder_columns(Some(&to.holder));
    let mut values: Vec<&dyn ToSql> = vec![&task_id, &role, &session, &to.chain];
    values.extend_from_slice(rest);
    Ok(tx.query_row(
        &format!(
            "{sql}
               AND ((m.to_role_id IS ?2 AND m.to_session IS ?3)
                 OR (?4 AND json_extract(m.notice, '$.assignment_id') IN (
                     SELECT id FROM task_assignments
                     WHERE task_id = ?1 AND purpose IN ('lead', 'plan')))))"
        ),
        values.as_slice(),
        |row| row.get(0),
    )?)
}

/// Whether this workflow run is known to have more than one attempt on this
/// commit.
fn multiple_attempts(history: &[CiEvidence], run: &TaskCiReceiptRun) -> bool {
    run.attempt > 1
        || history.iter().any(|evidence| {
            evidence.run.as_ref().is_some_and(|other| {
                other.id == run.id
                    && (other.attempt > 1
                        || evidence
                            .workflow
                            .is_some_and(|workflow| workflow.latest_attempt > 1))
            })
        })
}

fn final_notice_text(
    receipt: &TaskCiReceipt,
    history: &[CiEvidence],
    state: TaskCiState,
) -> String {
    let multiple = receipt
        .run
        .as_ref()
        .is_some_and(|run| multiple_attempts(history, run));
    match (state, &receipt.run) {
        (TaskCiState::Passed, Some(run)) if multiple => {
            format!("CI passed (attempt {}). {}", run.attempt, run.url)
        }
        (TaskCiState::Passed, _) => String::from("CI passed."),
        (_, Some(run)) if multiple => {
            format!(
                "CI failed: {} (attempt {}). {}",
                receipt.check, run.attempt, run.url
            )
        }
        (_, Some(run)) => format!("CI failed: {}. {}", receipt.check, run.url),
        (_, None) => format!("CI failed: {}.", receipt.check),
    }
}

/// A pass goes to the lead or plan holder, a failure also to the author and
/// the PM, each once per attempt.
fn final_notices(
    tx: &Connection,
    task_id: &str,
    receipt: &TaskCiReceipt,
    history: &[CiEvidence],
    state: TaskCiState,
    pm: Option<&String>,
    at: i64,
) -> Result<Vec<SubscriptionData>, StoreError> {
    let text = final_notice_text(receipt, history, state);
    let (result, to) = if state == TaskCiState::Passed {
        let holder = chain(tx, task_id)?;
        ("passed", Vec::from_iter(holder))
    } else {
        ("failed", recipients(tx, task_id, pm)?)
    };
    let run = receipt.run.as_ref();
    let run_id = run.map(|run| integer(run.id)).transpose()?;
    let attempt = run.map(|run| integer(run.attempt)).transpose()?;
    let mut updates = Vec::new();
    for recipient in to {
        let told = told(
            tx,
            "SELECT EXISTS(SELECT 1 FROM messages m
              JOIN ci_receipts old ON old.id = json_extract(m.notice, '$.receipt_id')
              WHERE m.task_id = ?1 AND m.kind = 'notice'
                AND json_extract(m.notice, '$.event') = 'ci_final'
                AND (old.id = ?5 OR (old.run_id = ?6 AND old.attempt = ?7))",
            task_id,
            &recipient,
            params![receipt.id, run_id, attempt],
        )?;
        if told {
            continue;
        }
        let n: i64 = tx.query_row(
            "SELECT n FROM task_events WHERE task_id = ?1 AND kind = 'ci_updated'
               AND json_extract(data, '$.receipt_id') = ?2 LIMIT 1",
            params![task_id, receipt.id],
            |row| row.get(0),
        )?;
        let notice = TaskNotice {
            queued_dispatch_id: None,
            error: None,
            subject: Some(TaskSubjectRef::Commit {
                head: receipt.head.clone(),
            }),
            message_id: None,
            event: TaskNoticeEvent::CiFinal,
            n: Some(super::unsigned(n)?),
            assignment_id: recipient.assignment_id.clone(),
            receipt_id: Some(receipt.id.clone()),
            result: Some(result.into()),
            run: None,
        };
        let project = &receipt.project_id;
        updates.push(put_notice(
            tx, project, task_id, recipient, notice, &text, at,
        )?);
    }
    Ok(updates)
}

fn put_notice(
    tx: &Connection,
    project: &str,
    task_id: &str,
    to: Recipient,
    notice: TaskNotice,
    text: &str,
    at: i64,
) -> Result<SubscriptionData, StoreError> {
    let (role, session) = holder_columns(Some(&to.holder));
    let reach = if to.active || session.is_some() {
        TaskMailDeliveryReach::OnRead
    } else {
        TaskMailDeliveryReach::Stopped
    };
    let id = Uuid::now_v7().to_string();
    let from = TaskActor::Core;
    let installation_id: String = tx.query_row(
        "SELECT id FROM installation WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
                               to_role_id, to_session, kind, notice, text, sent_at, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'notice', ?8, ?9, ?10, 'queued')",
        params![
            id,
            project,
            task_id,
            installation_id,
            to_json(&from)?,
            role,
            session,
            to_json(&notice)?,
            text,
            at
        ],
    )?;
    let message = TaskMail {
        id,
        project_id: project.into(),
        task_id: Some(task_id.into()),
        origin: TaskMailOrigin { installation_id },
        from,
        owner_source: None,
        proposal_verdict: None,
        to: match to.holder {
            TaskHolder::Role { role_id } => TaskMailbox::Role { role_id },
            TaskHolder::Cli { session } => TaskMailbox::Cli { session },
        },
        kind: TaskMailKind::Notice,
        notice: Some(notice),
        text: text.into(),
        reply_to: None,
        sent_at: timestamp(at),
        raised: None,
        delivery: TaskMailDelivery {
            state: TaskMailDeliveryState::Queued,
            reach,
            deliveries: 0,
            delivered_at: None,
            acked_at: None,
            nudge: None,
            failed: None,
            kept: None,
        },
    };
    Ok(SubscriptionData::MailUpdated(Box::new(
        TaskMailUpdatedData { message },
    )))
}
