use serde_json::json;
use uuid::Uuid;

use super::{TaskFault, board, caller_holder, chain, independence, invalid, record, reviews};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        Millis, Store,
        tasks::{
            CloseEvidence, Reviews, TaskJournalEntry, TaskMutation, TaskRecord, TaskWrite, millis,
        },
    },
    supervisor::timestamp,
    wire::tasks::*,
};

pub(crate) struct MergeEvidence {
    pub(crate) gate: Option<TaskCloseGate>,
    pub(crate) commits: Vec<String>,
    pub(crate) size: Option<TaskCloseSize>,
}

pub(crate) struct ReceiptClose<'a> {
    pub(crate) id: &'a str,
    pub(crate) commit: Option<&'a str>,
    pub(crate) integration_head: Option<&'a str>,
    pub(crate) accepted: Option<TaskCloseAccepted>,
}

/// Shared close path for a report acceptance, a manual close and merge.record.
pub(crate) fn close(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskCloseArgs,
    merge: Option<MergeEvidence>,
    at: Millis,
) -> Result<TaskMutation, TaskFault> {
    let mut mutation = close_with_receipt(store, caller, task, args, merge, None, at)?;
    board::follow_execution(
        store,
        [(task, &mut mutation)],
        board::ExecutionMove::Closed,
        at,
    )?;
    Ok(mutation)
}

/// What accepted the whole of the work at a close without a merge receipt: a whole review, or a
/// split in which every part stands, by the rule of the merge check. The approval or the
/// verification of one part accepts nothing. A split that was called off gives an older whole
/// approval back only for the same subject.
///
/// A split and a called-off split are asked about the report that is `offered` now, by its id and
/// digest, as the merge asks them: a report handed in again with the same text is another one. A
/// commit has none. No Git files are read here, so its round counts for its own head alone.
fn accepted_whole(
    task: &TaskRecord,
    journal: &Reviews,
    evidence: &CloseEvidence,
    offered: Option<&TaskSubject>,
    covers: impl Fn(&TaskSubject) -> bool,
) -> Option<TaskCloseAccepted> {
    let by_review = |receipt: &TaskReviewReceipt| TaskCloseAccepted {
        by: TaskCloseAcceptedBy::Review,
        receipt_id: receipt.id.clone(),
    };
    let by_lead = |verification: &TaskFixVerification| TaskCloseAccepted {
        by: TaskCloseAcceptedBy::Lead,
        receipt_id: verification.id.clone(),
    };
    match journal.latest_slot(task) {
        Some(slot) if slot.called_off => {
            let mut answered = journal
                .receipts
                .iter()
                .rev()
                .filter(|receipt| millis(&receipt.at).is_ok_and(|at| at >= task.opened_at));
            let subject = match offered {
                Some(report) => report,
                None => answered
                    .find(|receipt| covers(&receipt.subject))
                    .map(|receipt| &receipt.subject)?,
            };
            journal
                .merge_review(task, subject)
                .filter(|_| journal.called_off_refusal(task, subject).is_none())
                .map(by_review)
        }
        Some(slot) if slot.split() => {
            let subject = match offered {
                Some(report) => report,
                None if covers(&slot.subject) => &slot.subject,
                None => return None,
            };
            // A report has no file list, and a commit is asked about the round's own subject.
            let round = slot.outcome(journal, subject, || Err(internal())).ok()?;
            if round.reason.is_some() {
                return None;
            }
            let verified = round.parts.iter().find_map(|part| part.verification);
            verified
                .map(by_lead)
                .or_else(|| round.parts.last().map(|part| by_review(part.receipt)))
        }
        _ => {
            let last = evidence.reviews.last();
            let verified = evidence.verified.as_ref().filter(|verification| {
                last.is_some_and(|(id, _, _)| id == &verification.review_id)
                    && covers(&verification.subject)
            });
            verified.map(by_lead).or_else(|| {
                last.filter(|(_, verdict, subject)| {
                    *verdict == TaskVerdict::Approve && covers(subject)
                })
                .map(|(id, _, _)| TaskCloseAccepted {
                    by: TaskCloseAcceptedBy::Review,
                    receipt_id: id.clone(),
                })
            })
        }
    }
}

pub(crate) fn close_with_receipt(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskCloseArgs,
    merge: Option<MergeEvidence>,
    receipt: Option<ReceiptClose<'_>>,
    at: Millis,
) -> Result<TaskMutation, TaskFault> {
    const OP: &str = "task.close";
    chain::planner_in_chain(store, caller, OP, task)?;
    record::require_open(task)?;
    chain::succeed(store, caller, task, at)?;
    let children = store
        .task_open_children(&task.summary.id)
        .map_err(|_| internal())?;
    if !children.is_empty() {
        return Err(error(
            TaskErrorCode::TaskBusy.into(),
            "The task has open child tasks",
            false,
            json!({"task_ids": children}),
        ));
    }
    match (&args.superseded_by, args.outcome) {
        (Some(id), TaskOutcome::Superseded) if id != &task.summary.id => {
            record::linked_task(
                store,
                caller,
                OP,
                &task.summary.project_id,
                id,
                "/args/superseded_by",
            )?;
        }
        (None, TaskOutcome::Superseded) | (Some(_), _) => {
            return Err(invalid(
                "/args/superseded_by",
                "Name another task only for a superseded outcome",
            ));
        }
        _ => {}
    }
    let assignments = chain::assignments(store, task)?;
    let open = assignments
        .iter()
        .filter(|a| a.state == TaskAssignmentState::Open)
        .collect::<Vec<_>>();
    let caller_holder = caller_holder(caller);
    let own = open
        .iter()
        .rev()
        .find(|a| caller_holder.as_ref() == Some(&a.holder));
    let outstanding = if let Some(own) = own {
        chain::below(&assignments, &own.id)
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>()
    } else {
        open.iter()
            .filter(|a| matches!(a.purpose, TaskPurpose::Work | TaskPurpose::Review))
            .map(|a| a.id.clone())
            .collect()
    };
    let manual_merge = args.outcome == TaskOutcome::Merged && merge.is_none();
    let is_report = task.summary.head.is_none() && task.summary.report_id.is_some();
    let journal = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    if manual_merge
        && is_report
        && let Some(hold) = journal.review_hold(task)
    {
        return Err(reviews::hold_refusal(task, &hold));
    }
    if !outstanding.is_empty() && args.withdraw != Some(true) {
        return Err(error(
            TaskErrorCode::TaskBusy.into(),
            "The task has open assignments",
            false,
            json!({"assignment_ids": outstanding}),
        ));
    }
    if manual_merge && !is_report {
        return Err(chain::conflict("has_commit"));
    }
    let by = record::actor(caller)?;
    let mut mutation = TaskMutation::default();
    if !outstanding.is_empty() {
        chain::withdraw(
            task,
            &mut mutation,
            &assignments,
            &outstanding,
            TaskAssignmentEndReason::Withdrawn,
            &TaskJournalEntry {
                kind: TaskEventKind::Withdrawn,
                by: by.clone(),
                at,
                data: TaskEventData {
                    note: args.note.clone(),
                    ..Default::default()
                },
            },
            false,
        );
    }
    for assignment in open.iter().rev().filter(|a| !outstanding.contains(&a.id)) {
        mutation.writes.push(TaskWrite::End(
            assignment.id.clone(),
            chain::end(TaskAssignmentEndReason::Closed, at),
        ));
    }
    let evidence = store
        .task_close_evidence(
            task,
            receipt
                .as_ref()
                .and_then(|receipt| receipt.integration_head),
        )
        .map_err(|_| internal())?;
    let report_sha = task
        .summary
        .report_id
        .as_ref()
        .map(|id| {
            store
                .task_report(id)
                .map_err(|_| internal())?
                .map(|(_, report)| report.report.sha256)
                .ok_or_else(internal)
        })
        .transpose()?;
    let covers = |subject: &TaskSubject| match subject {
        TaskSubject::Commit { head, .. } => task.summary.head.as_ref() == Some(head),
        TaskSubject::Report { sha256, .. } => report_sha.as_ref() == Some(sha256),
    };
    let last_review = evidence.reviews.last();
    let mut accepted = if let Some(receipt) = &receipt {
        receipt.accepted.clone()
    } else {
        let offered = if is_report {
            super::returns::report_subject(store, task)?
        } else {
            None
        };
        accepted_whole(task, &journal, &evidence, offered.as_ref(), covers)
    };
    let policy = reviews::policy(store, task)?;
    let was_reviewed = assignments.iter().any(|a| a.purpose == TaskPurpose::Review);
    if manual_merge && is_report && was_reviewed {
        let subject = super::returns::report_subject(store, task)?.ok_or_else(internal)?;
        let called_off = journal
            .latest_slot(task)
            .is_some_and(|slot| slot.called_off);
        let called_off_refusal = journal.called_off_refusal(task, &subject);
        let authors = independence::Authors::new(&assignments);
        let round = journal
            .latest_slot(task)
            .filter(|slot| slot.split() && !slot.called_off)
            .map(|slot| slot.outcome(&journal, &subject, || Err(internal())))
            .transpose()?;
        let independence = if let Some(round) = &round {
            accepted = if round.reason.is_none() {
                if let Some(verification) = round.parts.iter().find_map(|part| part.verification) {
                    Some(TaskCloseAccepted {
                        by: TaskCloseAcceptedBy::Lead,
                        receipt_id: verification.id.clone(),
                    })
                } else {
                    round.parts.last().map(|part| TaskCloseAccepted {
                        by: TaskCloseAcceptedBy::Review,
                        receipt_id: part.receipt.id.clone(),
                    })
                }
            } else {
                None
            };
            round.parts.iter().find_map(|part| {
                independence::review_reason(policy.independence, &authors, part.receipt)
            })
        } else {
            let latest = journal.merge_review(task, &subject);
            if called_off {
                accepted = latest
                    .filter(|_| called_off_refusal.is_none())
                    .map(|review| TaskCloseAccepted {
                        by: TaskCloseAcceptedBy::Review,
                        receipt_id: review.id.clone(),
                    });
            } else if latest.is_none() {
                accepted = None;
            }
            latest.and_then(|review| {
                independence::review_reason(policy.independence, &authors, review)
            })
        };
        let mut items = Vec::new();
        if accepted.is_none()
            && (called_off || round.is_some() || policy.independence != TaskIndependence::None)
        {
            let reason = called_off_refusal
                .or_else(|| round.as_ref().and_then(|round| round.reason))
                .unwrap_or_else(|| match last_review {
                    None => "none",
                    Some((_, _, subject)) if !covers(subject) => "stale",
                    _ => "changes",
                });
            items.push(json!({"name":"review_approved","task_id":task.summary.id,"reason":reason}));
        }
        if let Some(reason) = independence {
            items.push(
                json!({"name":"review_independent","task_id":task.summary.id,"reason":reason}),
            );
        }
        if journal
            .findings
            .iter()
            .any(|item| item.severity == TaskFindingSeverity::Blocking && item.action.is_none())
        {
            items
                .push(json!({"name":"findings_settled","task_id":task.summary.id,"reason":"open"}));
        }
        if !items.is_empty() {
            return Err(error(
                TaskErrorCode::MergeRefused.into(),
                independence.map_or("The report has not passed its review", |_| {
                    independence::reviewer_needed(policy.independence)
                }),
                false,
                json!({"items":items}),
            ));
        }
    }
    let calculate_gate = |receipts: Vec<&TaskCiReceipt>| -> Option<TaskCloseGate> {
        let head = receipts.first()?.head.clone();
        let pass = match &policy.ci {
            TaskCiChecks::None => return None,
            TaskCiChecks::All => {
                if receipts
                    .iter()
                    .any(|receipt| receipt.status != TaskCiReceiptStatus::Completed)
                {
                    return None;
                }
                receipts.iter().all(|r| {
                    matches!(
                        r.conclusion.as_deref(),
                        Some("success" | "neutral" | "skipped")
                    )
                }) && receipts
                    .iter()
                    .any(|r| r.conclusion.as_deref() == Some("success"))
            }
            TaskCiChecks::Required { required } => {
                if !required
                    .iter()
                    .all(|rule| receipts.iter().any(|r| r.check == rule.check))
                {
                    return None;
                }
                required
                    .iter()
                    .all(|rule| receipts.iter().any(|r| r.check == rule.check && r.accepted))
            }
        };
        Some(TaskCloseGate {
            result: if pass {
                TaskCloseGateResult::Pass
            } else {
                TaskCloseGateResult::Fail
            },
            head: Some(head),
            receipt_ids: receipts.iter().map(|r| r.id.clone()).collect(),
        })
    };
    type ChecksByHead<'a> = std::collections::BTreeMap<&'a str, Vec<&'a TaskCiReceipt>>;
    let mut by_head = ChecksByHead::new();
    let mut first_attempts = ChecksByHead::new();
    let all_checks = policy.ci == TaskCiChecks::All;
    let mut first_gate = None;
    for receipt in &evidence.checks {
        if all_checks {
            let first = first_attempts.entry(&receipt.head).or_default();
            if let Some(previous) = first
                .iter_mut()
                .find(|previous| previous.check == receipt.check)
            {
                if receipt.check_id < previous.check_id {
                    *previous = receipt;
                }
            } else {
                first.push(receipt);
            }
        }
        if receipt.status != TaskCiReceiptStatus::Completed && !all_checks {
            continue;
        }
        let receipts = by_head.entry(&receipt.head).or_default();
        if let Some(previous) = receipts
            .iter_mut()
            .find(|previous| previous.check == receipt.check)
        {
            if !all_checks || receipt.check_id > previous.check_id {
                *previous = receipt;
            }
        } else {
            receipts.push(receipt);
        }
        if !all_checks
            && first_gate.is_none()
            && let Some(gate) = calculate_gate(receipts.clone())
        {
            first_gate = gate_to_first(gate.result);
        }
    }
    if all_checks {
        first_gate = first_attempts
            .into_values()
            .filter_map(|receipts| {
                let completed_at = receipts
                    .iter()
                    .map(|&receipt| receipt.read_at.as_str())
                    .max()?;
                let result = gate_to_first(calculate_gate(receipts)?.result)?;
                Some((completed_at, result))
            })
            .min_by_key(|(completed_at, _)| *completed_at)
            .map(|(_, result)| result);
    }
    let report = task.summary.report_id.is_some();
    let gate = if receipt.is_some() {
        merge.as_ref().and_then(|merge| merge.gate.clone())
    } else if report || policy.ci == TaskCiChecks::None {
        Some(TaskCloseGate {
            result: TaskCloseGateResult::None,
            head: None,
            receipt_ids: Vec::new(),
        })
    } else {
        merge
            .as_ref()
            .and_then(|merge| merge.gate.clone())
            .or_else(|| {
                task.summary
                    .head
                    .as_deref()
                    .and_then(|head| by_head.remove(head))
                    .and_then(calculate_gate)
            })
    };
    // A review that is withdrawn with this close was not answered, and is no round of it.
    let rounds = store
        .task_answered_review_rounds(task)
        .map_err(|_| internal())?;
    let reviews = (rounds > 0 || manual_merge).then_some(rounds);
    let serious = (!evidence.reviews.is_empty()).then_some(evidence.findings.len() as u64);
    let findings = serious.map(|_| {
        let mut fixed = 0;
        let mut backlog = 0;
        let mut dropped = 0;
        let mut open = 0;
        for action in &evidence.findings {
            match action.as_ref().map(|a| a.action) {
                Some(TaskFindingActionAction::Fixed) => fixed += 1,
                Some(TaskFindingActionAction::Backlog) => backlog += 1,
                Some(TaskFindingActionAction::Dropped) => dropped += 1,
                None => open += 1,
            }
        }
        TaskCloseFindings {
            fixed: Some(fixed),
            backlog: Some(backlog),
            dropped: Some(dropped),
            open: Some(open),
        }
    });
    let worker_ended_at = assignments
        .iter()
        .rev()
        .find(|a| {
            a.purpose == TaskPurpose::Work
                && millis(&a.started_at).is_ok_and(|at| at >= task.opened_at)
        })
        .and_then(|a| {
            a.end
                .as_ref()
                .map(|end| end.at.clone())
                .or_else(|| Some(timestamp(at)))
        });
    let mut record = TaskClose {
        outcome: args.outcome,
        gate,
        first_gate,
        reviews,
        verdict: last_review.map(|(_, verdict, _)| *verdict),
        accepted,
        serious,
        findings,
        rollback: (evidence.regressions != 0 || args.outcome == TaskOutcome::Merged)
            .then_some(evidence.regressions),
        commits: merge
            .as_ref()
            .map(|merge| merge.commits.clone())
            .or_else(|| report.then(Vec::new)),
        size: merge.and_then(|merge| merge.size),
        worker_ended_at,
        superseded_by: args.superseded_by.clone(),
        note: args.note.clone(),
        typed: Vec::new(),
        missing: Vec::new(),
        by: by.clone(),
        at: timestamp(at),
    };
    if let Some(typed) = &args.typed {
        fill_typed(&mut record, typed)?;
    }
    for (missing, field) in [
        (TaskCloseMissingItem::Gate, record.gate.is_none()),
        (TaskCloseMissingItem::FirstGate, record.first_gate.is_none()),
        (TaskCloseMissingItem::Reviews, record.reviews.is_none()),
        (TaskCloseMissingItem::Verdict, record.verdict.is_none()),
        (TaskCloseMissingItem::Accepted, record.accepted.is_none()),
        (TaskCloseMissingItem::Serious, record.serious.is_none()),
        (
            TaskCloseMissingItem::Findings,
            record.findings.as_ref().is_none_or(|f| f.open.is_none()),
        ),
        (TaskCloseMissingItem::Rollback, record.rollback.is_none()),
        (TaskCloseMissingItem::Commits, record.commits.is_none()),
        (TaskCloseMissingItem::Size, record.size.is_none()),
    ] {
        if field {
            record.missing.push(missing);
        }
    }
    task.close = Some(record);
    task.summary.state = TaskState::Closed;
    task.summary.status = TaskStatus::Closed;
    task.summary.holder = None;
    task.summary.outcome = Some(args.outcome);
    if args.outcome == TaskOutcome::Merged {
        task.summary.step = TaskStep::Merge;
    }
    let (kind, data) = match receipt {
        Some(receipt) => (
            TaskEventKind::Merged,
            TaskEventData {
                receipt_id: Some(receipt.id.into()),
                head: receipt.commit.map(str::to_owned),
                ..Default::default()
            },
        ),
        None => (
            TaskEventKind::Closed,
            TaskEventData {
                note: args.note.clone(),
                ..Default::default()
            },
        ),
    };
    chain::event(task, &mut mutation, kind, by, at, data);
    for assignment in open {
        chain::notice(
            &mut mutation,
            Some(assignment.holder.clone()),
            TaskNoticeEvent::Closed,
            &assignment.id,
            None,
            format!("{} was closed.", task.summary.key),
        );
    }
    super::dispatch_queue::withdraw(store, task, &mut mutation, at)?;
    Ok(mutation)
}

fn gate_to_first(result: TaskCloseGateResult) -> Option<TaskCloseFirstGate> {
    match result {
        TaskCloseGateResult::Pass => Some(TaskCloseFirstGate::Pass),
        TaskCloseGateResult::Fail => Some(TaskCloseFirstGate::Fail),
        TaskCloseGateResult::None => None,
    }
}

fn fill_typed(record: &mut TaskClose, typed: &TaskCloseArgsTyped) -> Result<(), TaskFault> {
    macro_rules! fill {
        ($field:ident, $name:ident, $value:expr) => {
            if let Some(value) = $value {
                if record.$field.is_some() {
                    return Err(invalid(
                        concat!("/args/typed/", stringify!($field)),
                        "The journal has evidence for this field",
                    ));
                }
                record.typed.push(TaskCloseTypedItem::$name);
                record.$field = Some(value);
            }
        };
    }
    fill!(
        gate,
        Gate,
        typed.gate.map(|gate| TaskCloseGate {
            result: match gate {
                TaskCloseArgsTypedGate::Pass => TaskCloseGateResult::Pass,
                TaskCloseArgsTypedGate::Fail => TaskCloseGateResult::Fail,
                TaskCloseArgsTypedGate::None => TaskCloseGateResult::None,
            },
            head: None,
            receipt_ids: Vec::new(),
        })
    );
    fill!(
        first_gate,
        FirstGate,
        typed.first_gate.map(|gate| match gate {
            TaskCloseArgsTypedFirstGate::Pass => TaskCloseFirstGate::Pass,
            TaskCloseArgsTypedFirstGate::Fail => TaskCloseFirstGate::Fail,
        })
    );
    fill!(reviews, Reviews, typed.reviews);
    fill!(verdict, Verdict, typed.verdict);
    fill!(serious, Serious, typed.serious);
    fill!(commits, Commits, typed.commits.clone());
    if let Some(dropped) = typed.dropped {
        if record.findings.is_some() {
            return Err(invalid(
                "/args/typed/dropped",
                "The journal has evidence for this field",
            ));
        }
        record.typed.push(TaskCloseTypedItem::Dropped);
        record.findings = Some(TaskCloseFindings {
            fixed: None,
            backlog: None,
            dropped: Some(dropped),
            open: None,
        });
    }
    if let Some(rollback) = typed.rollback {
        record.typed.push(TaskCloseTypedItem::Rollback);
        record.rollback = Some(rollback.max(record.rollback.unwrap_or_default()));
    }
    Ok(())
}

pub(crate) fn reopen(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskReopenArgs,
    at: Millis,
) -> Result<TaskMutation, TaskFault> {
    const OP: &str = "task.reopen";
    super::require_planner(caller, OP)?;
    let list = chain::assignments(store, task)?;
    let last_chain = list
        .iter()
        .rev()
        .filter(|a| {
            matches!(a.purpose, TaskPurpose::Plan | TaskPurpose::Lead)
                && a.end
                    .as_ref()
                    .is_some_and(|end| end.reason == TaskAssignmentEndReason::Closed)
        })
        .collect::<Vec<_>>();
    let taken = chain::may_succeed(store, caller, &task.summary.id)?;
    if let Some(holder) = caller_holder(caller)
        && !taken
        && !last_chain.iter().any(|assignment| {
            assignment.holder == holder
                && millis(&assignment.started_at).is_ok_and(|started| started >= task.opened_at)
        })
    {
        return Err(chain::not_holder(task));
    }
    let previous = task
        .close
        .take()
        .ok_or_else(|| chain::conflict("changed"))?;
    if args.regression == Some(true) && previous.outcome != TaskOutcome::Merged {
        return Err(invalid(
            "/args/regression",
            "A regression reopens merged work",
        ));
    }
    if task.earlier_closes.len() >= 20 {
        return Err(chain::conflict("reopen_limit"));
    }
    let mut receiver = None;
    for assignment in last_chain {
        match &assignment.holder {
            TaskHolder::Role { role_id }
                if store.role(role_id).map_err(|_| internal())?.is_none() =>
            {
                continue;
            }
            _ => {}
        }
        receiver = Some((assignment.holder.clone(), assignment.purpose));
        break;
    }
    if receiver.is_none() {
        receiver = caller_holder(caller).map(|holder| {
            let purpose = if caller.seat() == Some(crate::wire::control::ControlSet::Pm) {
                TaskPurpose::Plan
            } else {
                TaskPurpose::Lead
            };
            (holder, purpose)
        });
    }
    task.earlier_closes.push(previous);
    task.opened_at = at;
    task.summary.state = TaskState::Open;
    task.summary.outcome = None;
    let by = record::actor(caller)?;
    let mut mutation = TaskMutation::default();
    let assignment = receiver.map(|(holder, purpose)| TaskAssignment {
        budget_round: None,
        part: None,
        id: Uuid::now_v7().to_string(),
        task_id: task.summary.id.clone(),
        parent_id: None,
        holder,
        purpose,
        attempt: 1,
        by: by.clone(),
        note: None,
        subject: None,
        continues: None,
        same_maker_id: None,
        state: TaskAssignmentState::Open,
        end: None,
        worker_ended: None,
        worker_warning: None,
        generations: Vec::new(),
        started_at: timestamp(at),
    });
    chain::project_holder(
        task,
        assignment.as_ref(),
        chain::working(store, assignment.as_ref())?,
    );
    if taken {
        // Its planners are all removed roles, so the loop above gave the task to the caller.
        let taken = assignment.as_ref().ok_or_else(internal)?;
        let from = list
            .iter()
            .rev()
            .find(|a| matches!(a.purpose, TaskPurpose::Plan | TaskPurpose::Lead))
            .ok_or_else(internal)?;
        chain::event(
            task,
            &mut mutation,
            TaskEventKind::Reassigned,
            by.clone(),
            at,
            TaskEventData {
                assignment_id: Some(taken.id.clone()),
                from: Some(from.holder.clone()),
                to: Some(taken.holder.clone()),
                cause: Some(TaskEventDataCause::NoPlanner),
                ..Default::default()
            },
        );
    }
    chain::event(
        task,
        &mut mutation,
        TaskEventKind::Reopened,
        by.clone(),
        at,
        TaskEventData {
            note: Some(args.why.clone()),
            assignment_id: assignment.as_ref().map(|a| a.id.clone()),
            ..Default::default()
        },
    );
    if args.regression == Some(true) {
        chain::event(
            task,
            &mut mutation,
            TaskEventKind::Regression,
            by,
            at,
            TaskEventData {
                note: Some(args.why.clone()),
                ..Default::default()
            },
        );
    }
    if let Some(assignment) = assignment {
        mutation
            .writes
            .push(TaskWrite::Assign(Box::new(assignment)));
    }
    board::follow_execution(
        store,
        [(task, &mut mutation)],
        board::ExecutionMove::Reopened,
        at,
    )?;
    Ok(mutation)
}
