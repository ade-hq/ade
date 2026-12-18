use std::collections::HashMap;

use super::{append_event, holder_columns, integer, summary};
use crate::{
    store::{
        Store, StoreError,
        entities::{from_json, read_many, read_one, to_json},
        tasks::{HOLDER_COLUMNS, HOLDER_JOIN, TaskJournalEntry},
    },
    supervisor::timestamp,
    tasks::ci_receipts::{CiEvidence, CiResult, link_receipts},
    wire::{
        events::SubscriptionData,
        tasks::{
            TaskActor, TaskCiChecks, TaskCiReceipt, TaskCiReceiptStatus, TaskCiState,
            TaskEventData, TaskEventKind, TaskMail, TaskMailDelivery, TaskMailDeliveryReach,
            TaskMailDeliveryState, TaskMailKind, TaskMailOrigin, TaskMailUpdatedData, TaskMailbox,
            TaskNotice, TaskNoticeEvent, TaskSubjectRef, TaskUpdatedData,
        },
    },
};
use rusqlite::{Connection, params};
use uuid::Uuid;

impl Store {
    pub(crate) fn ci_open_heads(&self) -> Result<Vec<(String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT t.project_id, t.head FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.state = 'open' AND t.head IS NOT NULL AND p.removed_at IS NULL
               AND json_extract(p.task_policy, '$.ci.mode') IN ('all','required')
             ORDER BY t.project_id, t.head",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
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
                    data = CASE
                        WHEN NOT final THEN excluded.data
                        WHEN json_type(excluded.data, '$.workflow') = 'object'
                            THEN json_set(data, '$.workflow', json_extract(excluded.data, '$.workflow'))
                        ELSE data END,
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
                publishable_ci(&tx, project, head, &result, at, previous != result.state)
            })
            .transpose()?
            .unwrap_or_default();
        tx.commit()?;
        Ok((result, events))
    }

    pub(crate) fn ci_state_updates(
        &self,
        project: &str,
        head: &str,
        ci: TaskCiState,
    ) -> Result<Vec<SubscriptionData>, StoreError> {
        let mut updates = Vec::new();
        for mut task in open_tasks(&self.connection, project, head)? {
            task.ci = ci;
            super::settle_ci_status(&self.connection, &mut task)?;
            updates.push(SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task,
                event: None,
            })));
        }
        Ok(updates)
    }

    pub(crate) fn ci_task_state(
        &self,
        project: &str,
        head: &str,
    ) -> Result<TaskCiState, StoreError> {
        let Some(policy) = self.task_policy(project)? else {
            return Ok(TaskCiState::None);
        };
        if policy.ci == TaskCiChecks::None {
            return Ok(TaskCiState::None);
        }
        let receipts = self.ci_evidence(project, head)?;
        Ok(crate::tasks::ci_receipts::assess(head, &policy.ci, &receipts).state)
    }
}

fn open_tasks(
    connection: &Connection,
    project: &str,
    head: &str,
) -> Result<Vec<crate::wire::tasks::TaskSummary>, StoreError> {
    read_many(
        connection,
        &format!(
            "SELECT t.*, {HOLDER_COLUMNS} FROM tasks t {HOLDER_JOIN}
             WHERE t.project_id = ?1 AND t.head = ?2 AND t.state = 'open'"
        ),
        params![project, head],
        |row| summary(row, None),
    )
}

fn publishable_ci(
    tx: &Connection,
    project: &str,
    head: &str,
    result: &CiResult,
    at: i64,
    changed: bool,
) -> Result<Vec<SubscriptionData>, StoreError> {
    let tasks = open_tasks(tx, project, head)?;
    let final_receipt = result.final_receipt();
    let history = history(tx, project, head)?;
    let mut updates = Vec::new();
    for mut task in tasks {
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
        if let Some(receipt) = final_receipt
            && let Some(message) = final_notice(tx, &task.id, head, receipt, result.state, at)?
        {
            updates.push(SubscriptionData::MailUpdated(Box::new(
                TaskMailUpdatedData { message },
            )));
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

fn final_notice(
    tx: &Connection,
    task_id: &str,
    head: &str,
    receipt: &TaskCiReceipt,
    state: TaskCiState,
    at: i64,
) -> Result<Option<TaskMail>, StoreError> {
    let seen: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages m
          JOIN ci_receipts old ON old.id = json_extract(m.notice, '$.receipt_id')
          WHERE m.task_id = ?1 AND m.kind = 'notice'
            AND json_extract(m.notice, '$.event') = 'ci_final'
            AND (old.id = ?2 OR (old.run_id = ?3 AND old.attempt = ?4)))",
        params![
            task_id,
            receipt.id,
            receipt
                .run
                .as_ref()
                .map(|run| integer(run.id))
                .transpose()?,
            receipt
                .run
                .as_ref()
                .map(|run| integer(run.attempt))
                .transpose()?,
        ],
        |row| row.get(0),
    )?;
    if seen {
        return Ok(None);
    }
    let Some((assignment_id, holder, active)) = read_one(
        tx,
        "SELECT a.id, a.role_id, a.session, EXISTS(SELECT 1 FROM terminals
            WHERE role_id = a.role_id AND state IN ('starting', 'running')) AS active
         FROM task_assignments a LEFT JOIN roles r ON r.id = a.role_id
         WHERE a.task_id = ?1 AND a.ended_at IS NULL AND a.purpose IN ('lead', 'plan')
           AND r.removed_at IS NULL
         ORDER BY a.purpose = 'lead' DESC, a.id DESC LIMIT 1",
        [task_id],
        |row| {
            Ok((
                row.get::<_, String>("id")?,
                super::holder(row.get("role_id")?, row.get("session")?)?,
                row.get::<_, bool>("active")?,
            ))
        },
    )?
    else {
        return Ok(None);
    };
    let (role, session) = holder_columns(Some(&holder));
    let reach = if active || session.is_some() {
        TaskMailDeliveryReach::OnRead
    } else {
        TaskMailDeliveryReach::Stopped
    };
    let n: i64 = tx.query_row(
        "SELECT n FROM task_events WHERE task_id = ?1 AND kind = 'ci_updated'
           AND json_extract(data, '$.receipt_id') = ?2 LIMIT 1",
        params![task_id, receipt.id],
        |row| row.get(0),
    )?;
    let id = Uuid::now_v7().to_string();
    let result = if state == TaskCiState::Passed {
        "passed"
    } else {
        "failed"
    };
    let notice = TaskNotice {
        queued_dispatch_id: None,
        error: None,
        subject: Some(TaskSubjectRef::Commit { head: head.into() }),
        event: TaskNoticeEvent::CiFinal,
        n: Some(super::unsigned(n)?),
        assignment_id: Some(assignment_id),
        receipt_id: Some(receipt.id.clone()),
        result: Some(result.into()),
    };
    let from = TaskActor::Core;
    let text = format!("CI {result}.");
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
            receipt.project_id,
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
    Ok(Some(TaskMail {
        id,
        project_id: receipt.project_id.clone(),
        task_id: Some(task_id.into()),
        origin: TaskMailOrigin { installation_id },
        from,
        owner_source: None,
        proposal_verdict: None,
        to: match holder {
            crate::wire::tasks::TaskHolder::Role { role_id } => TaskMailbox::Role { role_id },
            crate::wire::tasks::TaskHolder::Cli { session } => TaskMailbox::Cli { session },
        },
        kind: TaskMailKind::Notice,
        notice: Some(notice),
        text,
        reply_to: None,
        sent_at: timestamp(at),
        delivery: TaskMailDelivery {
            state: TaskMailDeliveryState::Queued,
            reach,
            deliveries: 0,
            delivered_at: None,
            acked_at: None,
            nudge: None,
            failed: None,
        },
    }))
}
