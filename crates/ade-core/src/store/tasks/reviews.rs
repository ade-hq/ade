use super::*;
use crate::{tasks::review_parts::Slot, wire::tasks::*};
use std::collections::BTreeMap;

pub(super) fn put_review(
    connection: &Connection,
    review: &TaskReviewReceipt,
    findings: &[(TaskFindingId, TaskFindingReportedItem)],
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO review_receipts (id, task_id, assignment_id, round, subject, by_actor,
             vendors, author_vendors, same_maker_id, verdict, files, report_id, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            review.id,
            review.task_id,
            review.assignment_id,
            integer(review.round)?,
            to_json(&review.subject)?,
            to_json(&review.by)?,
            to_json(&review.vendors)?,
            to_json(&review.author_vendors)?,
            review.same_maker_id,
            enum_text(review.verdict)?,
            review.files.as_ref().map(to_json).transpose()?,
            review.report.report_id,
            millis(&review.at)?,
        ],
    )?;
    for (id, finding) in findings {
        connection.execute(
            "INSERT INTO review_findings (task_id, id, action) VALUES (?1, ?2, NULL)
             ON CONFLICT (task_id, id) DO UPDATE SET action = NULL",
            params![review.task_id, id],
        )?;
        connection.execute(
            "INSERT INTO finding_reports (task_id, finding_id, receipt_id, severity, observed, place, text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                review.task_id, id, review.id, enum_text(finding.severity)?,
                finding.trigger == TaskFindingReportedItemTrigger::Observed, finding.r#where, finding.text
            ],
        )?;
    }
    Ok(())
}

pub(super) fn put_verification(
    connection: &Connection,
    verification: &TaskFixVerification,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO fix_verifications (id, task_id, review_id, data, report_id, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            verification.id,
            verification.task_id,
            verification.review_id,
            to_json(verification)?,
            verification.report.report_id,
            millis(&verification.at)?
        ],
    )?;
    Ok(())
}

pub(super) fn put_same_maker(
    connection: &Connection,
    record: &TaskSameMaker,
    review_id: Option<&str>,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO review_same_maker (id, task_id, data, at) VALUES (?1, ?2, ?3, ?4)",
        params![
            record.id,
            record.task_id,
            to_json(record)?,
            millis(&record.at)?
        ],
    )?;
    if let Some(review_id) = review_id {
        connection.execute(
            "UPDATE review_receipts SET same_maker_id = ?2 WHERE id = ?1",
            params![review_id, record.id],
        )?;
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Reviews {
    pub(crate) slots: Vec<(String, Slot)>,
    pub(crate) receipts: Vec<TaskReviewReceipt>,
    pub(crate) findings: Vec<TaskFinding>,
    pub(crate) verifications: Vec<TaskFixVerification>,
    pub(crate) same_maker: Vec<TaskSameMaker>,
}

impl Reviews {
    pub(crate) fn latest_slot(&self, task: &TaskRecord) -> Option<&Slot> {
        self.slots
            .iter()
            .rev()
            .find(|(_, slot)| slot.opening == task.opened_at)
            .map(|(_, slot)| slot)
    }

    pub(crate) fn rounds_used(&self, task: &TaskRecord) -> u64 {
        let explicit = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.opening == task.opened_at)
            .map(|(_, slot)| slot.number)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let legacy = self
            .receipts
            .iter()
            .filter(|receipt| {
                receipt.budget_round.is_none()
                    && millis(&receipt.at).is_ok_and(|at| at >= task.opened_at)
            })
            .count();
        (explicit + legacy) as u64
    }

    pub(crate) fn latest<'a>(&'a self, task: &TaskRecord) -> Option<&'a TaskReviewReceipt> {
        let slot = self.latest_slot(task);
        self.receipts.last().filter(|receipt| {
            millis(&receipt.at).is_ok_and(|at| at >= task.opened_at)
                && slot.is_none_or(|slot| receipt.budget_round == Some(slot.number))
        })
    }

    pub(crate) fn verification(&self, review: &TaskReviewReceipt) -> Option<&TaskFixVerification> {
        self.verifications
            .iter()
            .rev()
            .find(|item| item.review_id == review.id)
    }
}

impl Store {
    pub(crate) fn task_review_slots(
        &self,
        id: &str,
        opened_at: Option<Millis>,
    ) -> Result<Vec<(String, Slot)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, review_slot FROM task_assignments
             WHERE task_id = ?1 AND review_slot IS NOT NULL
               AND (?2 IS NULL OR json_extract(review_slot, '$.opening') = ?2)
             ORDER BY json_extract(review_slot, '$.opening'),
                      json_extract(review_slot, '$.number'), started_at, id",
            params![id, opened_at],
            |row| Ok((row.get("id")?, from_json(row, "review_slot")?)),
        )
    }

    pub(crate) fn task_has_reviews(&self, task_id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM review_receipts WHERE task_id = ?1)",
            [task_id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn task_reviews(&self, task_id: &str) -> Result<Reviews, StoreError> {
        let slots = self.task_review_slots(task_id, None)?;
        let receipts = read_many(
            &self.connection,
            "SELECT r.*, p.sha256, p.bytes, p.text IS NOT NULL AS kept FROM review_receipts r
             JOIN task_reports p ON p.id = r.report_id WHERE r.task_id = ?1 ORDER BY r.round",
            [task_id],
            |row| {
                let assignment_id: String = row.get("assignment_id")?;
                let slot = slots
                    .iter()
                    .find(|(id, _)| *id == assignment_id)
                    .map(|(_, slot)| slot);
                Ok(TaskReviewReceipt {
                    id: row.get("id")?,
                    task_id: task_id.into(),
                    assignment_id,
                    budget_round: slot.map(|slot| slot.number),
                    part: slot.and_then(Slot::part),
                    round: unsigned(row.get("round")?)?,
                    subject: from_json(row, "subject")?,
                    by: from_json(row, "by_actor")?,
                    vendors: from_json(row, "vendors")?,
                    author_vendors: from_json(row, "author_vendors")?,
                    same_maker_id: row.get("same_maker_id")?,
                    verdict: from_text(row, "verdict")?,
                    blocking: 0,
                    minor: 0,
                    finding_ids: Vec::new(),
                    files: optional_json(row, "files")?,
                    report: TaskReportRef {
                        report_id: row.get("report_id")?,
                        bytes: unsigned(row.get("bytes")?)?,
                        sha256: row.get("sha256")?,
                        kept: row.get("kept")?,
                    },
                    at: timestamp(row.get("at")?),
                })
            },
        )?;
        let mut by_id: BTreeMap<_, _> = receipts
            .into_iter()
            .map(|receipt| (receipt.id.clone(), receipt))
            .collect();
        let findings = read_many(
            &self.connection,
            "SELECT f.id, f.action, fr.* FROM review_findings f JOIN finding_reports fr
                 ON fr.task_id = f.task_id AND fr.finding_id = f.id
             JOIN review_receipts r ON r.id = fr.receipt_id WHERE f.task_id = ?1
             ORDER BY r.round, CAST(substr(f.id, 2, instr(f.id, '.') - 2) AS INTEGER),
                 CAST(substr(f.id, instr(f.id, '.') + 1) AS INTEGER)",
            [task_id],
            |row| {
                Ok((
                    row.get::<_, String>("id")?,
                    optional_json::<TaskFindingAction>(row, "action")?,
                    TaskFindingReportedItem {
                        receipt_id: row.get("receipt_id")?,
                        severity: from_text(row, "severity")?,
                        trigger: if row.get("observed")? {
                            TaskFindingReportedItemTrigger::Observed
                        } else {
                            TaskFindingReportedItemTrigger::Constructed
                        },
                        r#where: row.get("place")?,
                        text: row.get("text")?,
                    },
                ))
            },
        )?;
        let mut result: BTreeMap<_, TaskFinding> = BTreeMap::new();
        for (id, action, entry) in findings {
            let severity = match entry.severity {
                TaskFindingReportedItemSeverity::Blocking => TaskFindingSeverity::Blocking,
                TaskFindingReportedItemSeverity::Minor => TaskFindingSeverity::Minor,
            };
            if let Some(receipt) = by_id.get_mut(&entry.receipt_id) {
                match severity {
                    TaskFindingSeverity::Blocking => receipt.blocking += 1,
                    TaskFindingSeverity::Minor => receipt.minor += 1,
                }
                receipt.finding_ids.push(id.clone());
            }
            let finding = result.entry(id.clone()).or_insert(TaskFinding {
                id,
                severity,
                reported: Vec::new(),
                action,
            });
            finding.severity = severity;
            finding.reported.push(entry);
        }
        let mut receipts: Vec<_> = by_id.into_values().collect();
        receipts.sort_by_key(|receipt| receipt.round);
        Ok(Reviews {
            slots,
            receipts,
            findings: result.into_values().collect(),
            verifications: read_many(
                &self.connection,
                "SELECT v.data, p.text IS NOT NULL AS kept FROM fix_verifications v
                 JOIN task_reports p ON p.id = v.report_id WHERE v.task_id = ?1 ORDER BY v.at, v.id",
                [task_id],
                |row| {
                    let mut value: TaskFixVerification = from_json(row, "data")?;
                    value.report.kept = row.get("kept")?;
                    Ok(value)
                },
            )?,
            same_maker: read_many(
                &self.connection,
                "SELECT data FROM review_same_maker WHERE task_id = ?1 ORDER BY at, id",
                [task_id], |row| from_json(row, "data"),
            )?,
        })
    }
}

impl Store {
    pub(crate) fn task_ci_receipt(
        &self,
        project: &str,
        id: &str,
    ) -> Result<Option<TaskCiReceipt>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM ci_receipts WHERE project_id = ?1 AND id = ?2",
            params![project, id],
            |row| from_json(row, "data"),
        )
    }

    pub(crate) fn task_offered_heads(
        &self,
        task_id: &str,
        since: Millis,
    ) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT json_extract(data, '$.head') AS head FROM task_events
             WHERE task_id = ?1 AND at >= ?2 AND kind IN ('returned','updated')
             AND json_extract(data, '$.head') IS NOT NULL ORDER BY head",
            params![task_id, since],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn task_stack_head(&self, task_id: &str, head: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "WITH RECURSIVE stack(id, head) AS (
                 SELECT id, head FROM tasks WHERE stacked_on = ?1
                 UNION SELECT t.id, t.head FROM tasks t JOIN stack ON t.stacked_on = stack.id
             )
             SELECT EXISTS(SELECT 1 FROM stack WHERE head = ?2
                 UNION ALL
                 SELECT 1 FROM stack JOIN task_events e ON e.task_id = stack.id
                 WHERE e.kind IN ('returned','updated') AND json_extract(e.data,'$.head') = ?2)",
            params![task_id, head],
            |row| row.get(0),
        )?)
    }
}
