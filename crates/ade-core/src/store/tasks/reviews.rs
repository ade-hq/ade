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
    review_terms: BTreeMap<String, TaskIndependence>,
    pub(crate) rounds_used: u64,
    pub(crate) receipts: Vec<TaskReviewReceipt>,
    pub(crate) findings: Vec<TaskFinding>,
    pub(crate) verifications: Vec<TaskFixVerification>,
    pub(crate) same_maker: Vec<TaskSameMaker>,
}

impl Reviews {
    pub(crate) fn latest_slot(&self, task: &TaskRecord) -> Option<&Slot> {
        let receipt = self.latest(task)?;
        self.slot(receipt)
    }

    fn slot(&self, receipt: &TaskReviewReceipt) -> Option<&Slot> {
        self.slots
            .iter()
            .find(|(id, _)| id == &receipt.assignment_id)
            .map(|(_, slot)| slot)
    }

    pub(crate) fn review_hold(&self, task: &TaskRecord) -> Option<TaskReviewHold> {
        if task.summary.state != TaskState::Open {
            return None;
        }
        let reviewer = task
            .summary
            .holder
            .as_ref()
            .filter(|holder| holder.purpose == TaskPurpose::Review)
            .cloned();
        let split = self.slots.last().filter(|(id, slot)| {
            slot.opening == task.opened_at
                && slot.split()
                && !slot.called_off
                && reviewer
                    .as_ref()
                    .is_none_or(|holder| &holder.assignment_id == id)
        });
        let parts_left =
            split.map(|(_, slot)| slot.missing_parts(self).max(u64::from(reviewer.is_some())));
        if reviewer.is_none() && parts_left.is_none_or(|left| left == 0) {
            return None;
        }
        Some(TaskReviewHold {
            reviewer,
            split_assignment_id: split.map(|(id, _)| id.clone()),
            parts_left,
            previous_approval: None,
        })
    }

    pub(crate) fn project_review_hold(&self, task: &mut TaskRecord) {
        if self.review_hold(task).is_some()
            && task
                .summary
                .holder
                .as_ref()
                .is_none_or(|holder| holder.purpose != TaskPurpose::Work)
        {
            task.summary.step = TaskStep::Review;
        }
    }

    pub(crate) fn prior_whole_approval(
        &self,
        task: &TaskRecord,
        subject: &TaskSubject,
        before_round: u64,
    ) -> Option<&TaskReviewReceipt> {
        self.receipts
            .iter()
            .rev()
            .find(|receipt| {
                millis(&receipt.at).is_ok_and(|at| at >= task.opened_at)
                    && self
                        .slot(receipt)
                        .is_none_or(|slot| slot.number < before_round && !slot.called_off)
            })
            .filter(|receipt| {
                receipt.part.is_none()
                    && receipt.verdict == TaskVerdict::Approve
                    && receipt.subject == *subject
            })
    }

    pub(crate) fn merge_review(
        &self,
        task: &TaskRecord,
        subject: &TaskSubject,
    ) -> Option<&TaskReviewReceipt> {
        if let Some(slot) = self.latest_slot(task).filter(|slot| slot.called_off) {
            self.prior_whole_approval(task, subject, slot.number)
        } else {
            self.latest(task)
        }
    }

    pub(crate) fn called_off_refusal(
        &self,
        task: &TaskRecord,
        subject: &TaskSubject,
    ) -> Option<&'static str> {
        let slot = self.latest_slot(task).filter(|slot| slot.called_off)?;
        self.split_call_off_refusal(task, subject, slot)
    }

    pub(crate) fn split_call_off_refusal(
        &self,
        task: &TaskRecord,
        subject: &TaskSubject,
        slot: &Slot,
    ) -> Option<&'static str> {
        let previous = self.prior_whole_approval(task, subject, slot.number);
        let unresolved = self
            .receipts
            .iter()
            .rev()
            .take_while(|receipt| previous.is_none_or(|old| old.round < receipt.round))
            .any(|receipt| {
                self.slot(receipt).is_some_and(|round| {
                    round.opening == task.opened_at
                        && (round.called_off || round.same_round(slot))
                        && receipt.verdict == TaskVerdict::Changes
                        && self
                            .verification(receipt)
                            .is_none_or(|fix| fix.subject != *subject)
                })
            });
        if unresolved {
            Some("changes")
        } else {
            previous.is_none().then_some("none")
        }
    }

    pub(crate) fn latest_plan(&self, task: &TaskRecord) -> Option<&Slot> {
        self.slots
            .last()
            .filter(|(_, slot)| slot.opening == task.opened_at && !slot.called_off)
            .map(|(_, slot)| slot)
    }

    pub(crate) fn latest<'a>(&'a self, task: &TaskRecord) -> Option<&'a TaskReviewReceipt> {
        self.receipts
            .last()
            .filter(|receipt| millis(&receipt.at).is_ok_and(|at| at >= task.opened_at))
    }

    pub(crate) fn admitted_independence(
        &self,
        assignment_id: &str,
        current: TaskIndependence,
    ) -> TaskIndependence {
        self.slots
            .iter()
            .find(|(id, _)| id == assignment_id)
            .map(|(_, slot)| slot.independence)
            .or_else(|| self.review_terms.get(assignment_id).copied())
            .unwrap_or(current)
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
        occupied_only: bool,
    ) -> Result<Vec<(String, Slot)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT a.id, a.review_slot FROM task_assignments a
             WHERE a.task_id = ?1 AND a.review_slot IS NOT NULL
               AND (?2 IS NULL OR json_extract(a.review_slot, '$.opening') = ?2)
               AND (NOT ?3 OR a.ended_at IS NULL OR EXISTS
                    (SELECT 1 FROM review_receipts r WHERE r.assignment_id = a.id))
             ORDER BY json_extract(review_slot, '$.opening'),
                      json_extract(review_slot, '$.number'), started_at, id",
            params![id, opened_at, occupied_only],
            |row| Ok((row.get("id")?, from_json(row, "review_slot")?)),
        )
    }

    pub(crate) fn task_review_grant(
        &self,
        task: &TaskRecord,
        rounds_used: u64,
        max_rounds: u64,
    ) -> Result<Option<i64>, StoreError> {
        if rounds_used < max_rounds {
            return Ok(None);
        }
        read_one(
            &self.connection,
            "SELECT e.n FROM task_events e
             WHERE e.task_id = ?1 AND e.kind = 'updated'
               AND json_extract(e.data, '$.allow_review_round.opening') = ?2
               AND json_extract(e.data, '$.allow_review_round.rounds_used') = ?3
               AND json_extract(e.data, '$.allow_review_round.max_rounds') = ?4
               AND NOT EXISTS (SELECT 1 FROM task_assignments a
                 WHERE a.task_id = e.task_id AND json_extract(a.review_slot, '$.grant') = e.n
                   AND (a.ended_at IS NULL OR EXISTS
                        (SELECT 1 FROM review_receipts r WHERE r.assignment_id = a.id)))
             ORDER BY e.n DESC LIMIT 1",
            params![
                task.summary.id,
                timestamp(task.opened_at),
                integer(rounds_used)?,
                integer(max_rounds)?
            ],
            |row| row.get(0).map_err(StoreError::from),
        )
    }

    /// Whether the list has a review to show for the task, as its page does: an answer, or a
    /// review that is given out now and has none yet.
    pub(crate) fn task_has_reviews(&self, task_id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM review_receipts WHERE task_id = ?1)
                 OR EXISTS(SELECT 1 FROM task_assignments
                           WHERE task_id = ?1 AND purpose = 'review' AND ended_at IS NULL)",
            [task_id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn task_reviews(&self, task_id: &str) -> Result<Reviews, StoreError> {
        let slots = self.task_review_slots(task_id, None, true)?;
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
        use crate::wire::strictness::StrictnessReview;
        let terms = read_many(
            &self.connection,
            "SELECT id, json_extract(strictness, '$.values.review') AS review
             FROM task_assignments WHERE task_id = ?1 AND purpose = 'review'
               AND json_extract(strictness, '$.step') <> 'own'",
            [task_id],
            |row| {
                let review: StrictnessReview = from_text(row, "review")?;
                let independence = match review {
                    StrictnessReview::None => TaskIndependence::None,
                    StrictnessReview::Session => TaskIndependence::Role,
                    StrictnessReview::Vendor | StrictnessReview::Several => {
                        TaskIndependence::Vendor
                    }
                };
                Ok((row.get::<_, String>("id")?, independence))
            },
        )?;
        Ok(Reviews {
            slots,
            review_terms: terms.into_iter().collect(),
            rounds_used: self.task_review_rounds_in_opening(task_id, false)?,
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
