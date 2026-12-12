use std::collections::HashSet;

use serde_json::json;
use uuid::Uuid;

use super::{
    TaskFault, caller_holder, chain, ci_receipts,
    coverage::{self, Coverage},
    independence::{self, Authors, Pool},
    invalid, missing, record,
    returns::{self, Checkout},
};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        Millis, Store,
        tasks::{Reviews, TaskMutation, TaskRecord, TaskWrite, millis},
    },
    supervisor::{Service, timestamp},
    wire::{agents::AdapterRole, common::ErrorCode, tasks::*},
};

pub(crate) fn policy(store: &Store, task: &TaskRecord) -> Result<TaskPolicy, TaskFault> {
    store
        .task_policy(&task.summary.project_id)
        .map_err(|_| internal())?
        .ok_or_else(internal)
}

pub(crate) struct ReviewDispatch<'a> {
    pub(crate) to: &'a TaskHolder,
    pub(crate) role: Option<&'a AdapterRole>,
    pub(crate) same_maker: Option<&'a TaskSameMakerArgs>,
    pub(crate) pool: Option<&'a Pool>,
}

impl ReviewDispatch<'_> {
    fn vendors(&self) -> Vec<TaskVendor> {
        self.role
            .iter()
            .map(|role| super::vendors::vendor(role.client, role.model.as_deref()))
            .collect()
    }

    pub(crate) fn needs_pool(&self, policy: &TaskPolicy, assignments: &[TaskAssignment]) -> bool {
        self.same_maker
            .as_ref()
            .is_some_and(|args| !args.why.trim().is_empty())
            && Authors::new(assignments).reason(policy.independence, self.to, &self.vendors())
                == Some("same_vendor")
    }

    pub(crate) fn admit(
        &self,
        store: &Store,
        caller: &Caller,
        task: &TaskRecord,
        policy: &TaskPolicy,
        assignments: &[TaskAssignment],
        at: Millis,
    ) -> Result<(u64, Option<TaskSameMaker>), TaskFault> {
        let round = store
            .task_used_review_rounds(task)
            .map_err(|_| internal())?
            + 1;
        let max_rounds = task.max_review_rounds.unwrap_or(policy.max_review_rounds);
        if round > max_rounds {
            return Err(error(
                TaskErrorCode::RoundLimit.into(),
                "The task has used its review rounds",
                false,
                json!({"round":round, "max_rounds":max_rounds}),
            ));
        }
        let vendors = self.vendors();
        let authors = Authors::new(assignments);
        let Some(reason) = authors.reason(policy.independence, self.to, &vendors) else {
            if self.same_maker.is_some() {
                return Err(invalid(
                    "/args/same_maker",
                    "The reviewer meets the independence policy",
                ));
            }
            return Ok((round, None));
        };
        if reason == "same_vendor"
            && let Some(args) = self.same_maker
        {
            if args.why.trim().is_empty() {
                return Err(invalid(
                    "/args/same_maker/why",
                    "Give a reason for using the same maker",
                ));
            }
            let exception = self
                .pool
                .ok_or_else(|| chain::conflict("changed"))?
                .exception(store, caller, task, &authors, vendors, &args.why, at)?;
            return Ok((round, Some(exception)));
        }
        Err(independence::refusal(
            policy.independence,
            &vendors,
            &authors.vendors,
            &[],
        ))
    }
}

pub(crate) fn planning_holder(
    store: &Store,
    caller: &Caller,
    op: &str,
    task: &TaskRecord,
) -> Result<(), TaskFault> {
    chain::planner_in_chain(store, caller, op, task)?;
    record::require_open(task)?;
    if let Some(holder) = caller_holder(caller)
        && !task.summary.holder.as_ref().is_some_and(|current| {
            current.holder == holder
                && matches!(current.purpose, TaskPurpose::Plan | TaskPurpose::Lead)
        })
    {
        return Err(chain::not_holder(task));
    }
    Ok(())
}

pub(crate) fn submitting<'a>(
    caller: &Caller,
    task: &TaskRecord,
    assignments: &'a [TaskAssignment],
    of: &TaskSubjectRef,
) -> Result<(&'a TaskAssignment, &'a TaskSubject), TaskFault> {
    record::require_open(task)?;
    let assignment = task
        .summary
        .holder
        .as_ref()
        .and_then(|holder| {
            assignments
                .iter()
                .find(|item| item.id == holder.assignment_id)
        })
        .filter(|item| {
            item.purpose == TaskPurpose::Review
                && caller_holder(caller).as_ref() == Some(&item.holder)
        })
        .ok_or_else(|| chain::not_holder(task))?;
    let subject = assignment.subject.as_ref().ok_or_else(internal)?;
    check_ref(subject, of)?;
    Ok((assignment, subject))
}

fn check_ref(subject: &TaskSubject, of: &TaskSubjectRef) -> Result<(), TaskFault> {
    match (subject, of) {
        (TaskSubject::Commit { head, .. }, TaskSubjectRef::Commit { head: given }) => {
            returns::check_tip(given, head)
        }
        (TaskSubject::Report { report_id, .. }, TaskSubjectRef::Report { report_id: given })
            if report_id == given =>
        {
            Ok(())
        }
        (TaskSubject::Report { .. }, _) | (_, TaskSubjectRef::Report { .. }) => {
            Err(chain::conflict("other_report"))
        }
    }
}

pub(crate) fn offered(
    service: &Service,
    checkout: Option<&Checkout>,
    report: Option<TaskSubject>,
    head: Option<&str>,
) -> Result<TaskSubject, TaskFault> {
    if let Some(head) = head {
        let checkout = checkout.ok_or_else(returns::git_unavailable)?;
        Ok(TaskSubject::Commit {
            base: checkout.base(service, head)?,
            head: head.into(),
        })
    } else {
        report.ok_or_else(|| chain::conflict("other_report"))
    }
}

pub(crate) fn files(
    service: &Service,
    checkout: Option<&Checkout>,
    subject: &TaskSubject,
    report: &str,
) -> Result<Option<TaskReviewReceiptFiles>, TaskFault> {
    match subject {
        TaskSubject::Report { .. } => Ok(None),
        TaskSubject::Commit { base, head } => {
            let path = checkout
                .ok_or_else(returns::git_unavailable)?
                .path(service)?;
            coverage::report_files(&service.git, path, base, head, report).map(Some)
        }
    }
}

fn reported(
    reviews: &Reviews,
    args: &ReviewSubmitArgs,
    receipt: &str,
    round: u64,
) -> Result<Vec<(TaskFindingId, TaskFindingReportedItem)>, TaskFault> {
    let mut seen = HashSet::new();
    args.findings
        .iter()
        .enumerate()
        .map(|(index, finding)| {
            let id = if let Some(id) = &finding.id {
                if !reviews.findings.iter().any(|item| item.id == *id) || !seen.insert(id) {
                    return Err(invalid(
                        &format!("/args/findings/{index}/id"),
                        "Choose a distinct finding from an earlier review",
                    ));
                }
                id.clone()
            } else {
                format!("F{round}.{}", index + 1)
            };
            let severity = match finding.severity {
                ReviewSubmitArgsFindingsItemSeverity::Blocking => {
                    TaskFindingReportedItemSeverity::Blocking
                }
                ReviewSubmitArgsFindingsItemSeverity::Minor => {
                    TaskFindingReportedItemSeverity::Minor
                }
            };
            let trigger = match finding.trigger {
                ReviewSubmitArgsFindingsItemTrigger::Observed => {
                    TaskFindingReportedItemTrigger::Observed
                }
                ReviewSubmitArgsFindingsItemTrigger::Constructed => {
                    TaskFindingReportedItemTrigger::Constructed
                }
            };
            Ok((
                id,
                TaskFindingReportedItem {
                    receipt_id: receipt.into(),
                    severity,
                    trigger,
                    r#where: finding.r#where.clone(),
                    text: finding.text.clone(),
                },
            ))
        })
        .collect()
}

pub(crate) fn submit(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &ReviewSubmitArgs,
    assignments: &[TaskAssignment],
    (files, covers): (Option<TaskReviewReceiptFiles>, bool),
    at: Millis,
) -> Result<(TaskMutation, TaskResult), TaskFault> {
    let (assignment, subject) = submitting(caller, task, assignments, &args.of)?;
    let reviews = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    let policy = policy(store, task)?;
    let authors = Authors::new(assignments);
    let vendors = independence::makers(&assignment.generations);
    let reason = authors.reason(policy.independence, &assignment.holder, &vendors);
    if reason.is_some_and(|reason| reason != "same_vendor" || assignment.same_maker_id.is_none()) {
        return Err(independence::refusal(
            policy.independence,
            &vendors,
            &authors.vendors,
            &[],
        ));
    }
    let id = Uuid::now_v7().to_string();
    let round = reviews.receipts.last().map_or(1, |review| review.round + 1);
    let findings = reported(&reviews, args, &id, round)?;
    let blocking = findings
        .iter()
        .filter(|(_, entry)| entry.severity == TaskFindingReportedItemSeverity::Blocking)
        .count() as u64;
    if (blocking > 0) != (args.verdict == TaskVerdict::Changes) {
        return Err(invalid(
            "/args/verdict",
            "A changes verdict requires a blocking finding, and an approval requires none",
        ));
    }
    let report = returns::report_ref(&args.report)?;
    let by = record::actor(caller)?;
    let review = TaskReviewReceipt {
        id: id.clone(),
        task_id: task.summary.id.clone(),
        assignment_id: assignment.id.clone(),
        round,
        subject: subject.clone(),
        by: by.clone(),
        vendors,
        author_vendors: authors.vendors,
        same_maker_id: assignment.same_maker_id.clone(),
        verdict: args.verdict,
        blocking,
        minor: findings.len() as u64 - blocking,
        finding_ids: findings.iter().map(|(id, _)| id.clone()).collect(),
        files,
        report: report.clone(),
        at: timestamp(at),
    };
    let verdict = if review.verdict == TaskVerdict::Approve {
        "approve"
    } else {
        "changes"
    };
    let notice = format!(
        "{} review {}: {verdict} {}",
        task.summary.key,
        round,
        review.finding_ids.join(" ")
    );
    let mut mutation = TaskMutation::default();
    mutation
        .writes
        .push(TaskWrite::Report(report.clone(), args.report.clone()));
    let mut end = chain::end(TaskAssignmentEndReason::Reviewed, at);
    end.report = Some(report);
    mutation
        .writes
        .push(TaskWrite::End(assignment.id.clone(), end));
    mutation
        .writes
        .push(TaskWrite::Review(Box::new(review.clone()), findings));
    chain::event(
        task,
        &mut mutation,
        TaskEventKind::ReviewSubmitted,
        by,
        at,
        TaskEventData {
            assignment_id: Some(assignment.id.clone()),
            receipt_id: Some(id.clone()),
            ..Default::default()
        },
    );
    chain::notice(
        &mut mutation,
        chain::dispatcher(assignments, assignment),
        TaskNoticeEvent::Verdict,
        &assignment.id,
        Some(verdict),
        notice.trim_end().into(),
    );
    let parent = assignment
        .parent_id
        .as_ref()
        .and_then(|id| assignments.iter().find(|item| item.id == *id));
    chain::project_holder(task, parent, chain::working(store, parent)?);
    let rounds = store
        .task_used_review_rounds(task)
        .map_err(|_| internal())?
        + 1;
    set_summary(
        &mut task.summary,
        rounds,
        task.max_review_rounds.unwrap_or(policy.max_review_rounds),
        &review,
        covers,
        false,
    );
    let mut response = record::result(task, Some(assignment.id.clone()));
    response.receipt_id = Some(id);
    Ok((mutation, response))
}

pub(crate) fn resolve(
    store: &Store,
    service: &Service,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &ReviewResolveArgs,
    checkout: Option<&Checkout>,
    at: Millis,
) -> Result<TaskMutation, TaskFault> {
    let reviews = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    let finding = reviews
        .findings
        .iter()
        .find(|item| item.id == args.finding)
        .ok_or_else(|| missing(caller, "review.resolve", "finding", &args.finding))?;
    let action = match args.action {
        ReviewResolveArgsAction::Backlog => {
            if !store
                .task_key_exists(&task.summary.project_id, &args.r#ref)
                .map_err(|_| internal())?
            {
                return Err(invalid(
                    "/args/ref",
                    "Choose an existing task key in this project",
                ));
            }
            TaskFindingActionAction::Backlog
        }
        ReviewResolveArgsAction::Dropped => {
            if args.r#ref.trim().is_empty() {
                return Err(invalid(
                    "/args/ref",
                    "Give a reason for dropping the finding",
                ));
            }
            TaskFindingActionAction::Dropped
        }
        ReviewResolveArgsAction::Fixed => {
            let valid = if task.summary.report_id.is_some() {
                let last = finding.reported.last().ok_or_else(internal)?;
                let reviewed = reviews
                    .receipts
                    .iter()
                    .find(|item| item.id == last.receipt_id)
                    .ok_or_else(internal)?;
                chain::assignments(store, task)?.iter().any(|item| {
                    item.end.as_ref().is_some_and(|end| {
                        end.reason == TaskAssignmentEndReason::Returned
                            && end.result == Some(TaskReturnResult::Ready)
                            && end.head.is_none()
                            && end
                                .report
                                .as_ref()
                                .is_some_and(|report| report.report_id == args.r#ref)
                            && (end.at > reviewed.at
                                || (end.at == reviewed.at && args.r#ref > reviewed.id))
                    })
                })
            } else if let Some(checkout) = checkout
                && matches!(args.r#ref.len(), 40 | 64)
                && args.r#ref.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                let tip = checkout.tip(service)?;
                ancestor(checkout, service, &args.r#ref, &tip)?
            } else {
                false
            };
            if !valid {
                return Err(invalid(
                    "/args/ref",
                    "Choose a fix commit on the task branch or a report handed in after the finding",
                ));
            }
            TaskFindingActionAction::Fixed
        }
    };
    if finding
        .action
        .as_ref()
        .is_some_and(|current| current.action == action && current.r#ref == args.r#ref)
    {
        return Ok(TaskMutation::default());
    }
    let by = record::actor(caller)?;
    let mut mutation = TaskMutation::default();
    mutation.writes.push(TaskWrite::Resolve(
        args.finding.clone(),
        TaskFindingAction {
            action,
            r#ref: args.r#ref.clone(),
            by: by.clone(),
            at: timestamp(at),
        },
    ));
    chain::event(
        task,
        &mut mutation,
        TaskEventKind::FindingResolved,
        by,
        at,
        TaskEventData {
            finding: Some(args.finding.clone()),
            note: Some(args.r#ref.clone()),
            ..Default::default()
        },
    );
    Ok(mutation)
}

fn ancestor(
    checkout: &Checkout,
    service: &Service,
    older: &str,
    newer: &str,
) -> Result<bool, TaskFault> {
    Ok(checkout
        .git(service, &["merge-base", "--is-ancestor", older, newer])?
        .exit_code()
        == Some(0))
}

pub(crate) fn verify(
    store: &Store,
    service: &Service,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &ReviewVerifyFixArgs,
    checkout: Option<&Checkout>,
    at: Millis,
) -> Result<(TaskMutation, TaskResult), TaskFault> {
    let reviews = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    let review = reviews
        .latest(task)
        .filter(|review| review.id == args.review_id)
        .ok_or_else(|| {
            invalid(
                "/args/review_id",
                "Choose the latest review of this opening",
            )
        })?;
    let previous = reviews.verification(review);
    let from = previous.map_or(&review.subject, |verification| &verification.subject);
    let accepted = previous.is_some() || review.verdict == TaskVerdict::Approve;
    let cause = match args.cause {
        ReviewVerifyFixArgsCause::Findings => {
            if review.verdict != TaskVerdict::Changes
                || reviews.findings.iter().any(|item| {
                    item.severity == TaskFindingSeverity::Blocking && item.action.is_none()
                })
            {
                return Err(invalid(
                    "/args/cause",
                    "A changes verdict and settled blocking findings are required",
                ));
            }
            TaskFixVerificationCause::Findings
        }
        ReviewVerifyFixArgsCause::Ci if accepted && args.ci_receipt_id.is_some() => {
            TaskFixVerificationCause::Ci
        }
        ReviewVerifyFixArgsCause::Conflict if accepted && args.ci_receipt_id.is_none() => {
            TaskFixVerificationCause::Conflict
        }
        ReviewVerifyFixArgsCause::Ci if accepted => {
            return Err(invalid(
                "/args/ci_receipt_id",
                "Choose a failed required check",
            ));
        }
        _ => {
            return Err(invalid(
                "/args/cause",
                "This cause requires an accepted subject and matching evidence",
            ));
        }
    };
    let policy = policy(store, task)?;
    if let Some(id) = &args.ci_receipt_id {
        let receipt = store
            .task_ci_receipt(&task.summary.project_id, id)
            .map_err(|_| internal())?;
        let valid = if let (Some(receipt), TaskSubject::Commit { head, .. }, Some(checkout)) =
            (receipt, from, checkout)
        {
            receipt.status == TaskCiReceiptStatus::Completed
                && !receipt.accepted
                && ci_receipts::includes(&policy.ci, &receipt.check)
                && (receipt.head == *head
                    || (store
                        .task_stack_head(&task.summary.id, &receipt.head)
                        .map_err(|_| internal())?
                        && ancestor(checkout, service, head, &receipt.head)?))
        } else {
            false
        };
        if !valid {
            return Err(invalid(
                "/args/ci_receipt_id",
                "Choose a failed required check on the accepted head or its stack",
            ));
        }
    }
    let report_subject = if task.summary.report_id.is_some() {
        returns::report_subject(store, task)?
    } else {
        None
    };
    let subject = offered(
        service,
        checkout,
        report_subject,
        task.summary.head.as_deref(),
    )?;
    check_ref(&subject, &args.of)?;
    let (size, outside) = if matches!(subject, TaskSubject::Commit { .. }) {
        let checkout = checkout.ok_or_else(returns::git_unavailable)?;
        coverage::fix_diff(
            &service.git,
            checkout.path(service)?,
            &review.subject,
            from,
            &subject,
        )?
    } else {
        (None, Vec::new())
    };
    if cause == TaskFixVerificationCause::Conflict {
        let conflicted = if let (
            TaskSubject::Commit { base, head },
            TaskSubject::Commit { base: new_base, .. },
            Some(checkout),
        ) = (from, &subject, checkout)
        {
            base != new_base
                && crate::git::transplant_tree(
                    &service.git,
                    checkout.path(service)?,
                    base,
                    new_base,
                    head,
                )
                .map_err(|_| returns::git_unavailable())?
                    == crate::git::ProjectedTree::Conflict
        } else {
            false
        };
        if !conflicted {
            return Err(invalid(
                "/args/cause",
                "Git must report a conflict projecting the accepted change onto the new base",
            ));
        }
    }
    if !outside.is_empty()
        && args
            .why_bounded
            .as_ref()
            .is_none_or(|why| why.trim().is_empty())
    {
        return Err(invalid(
            "/args/why_bounded",
            "Explain why touching more files is a bounded fix",
        ));
    }
    let by = record::actor(caller)?;
    let id = Uuid::now_v7().to_string();
    let report = returns::report_ref(&args.report)?;
    let finding_ids = if cause == TaskFixVerificationCause::Findings {
        reviews
            .findings
            .iter()
            .filter(|item| item.severity == TaskFindingSeverity::Blocking)
            .map(|item| item.id.clone())
            .collect()
    } else {
        Vec::new()
    };
    let verification = TaskFixVerification {
        id: id.clone(),
        task_id: task.summary.id.clone(),
        review_id: review.id.clone(),
        cause,
        from: from.clone(),
        subject,
        finding_ids,
        ci_receipt_id: args.ci_receipt_id.clone(),
        size,
        outside,
        why_bounded: args.why_bounded.clone(),
        report: report.clone(),
        by: by.clone(),
        at: timestamp(at),
    };
    let mut mutation = TaskMutation::default();
    mutation
        .writes
        .push(TaskWrite::Report(report, args.report.clone()));
    mutation
        .writes
        .push(TaskWrite::Verify(Box::new(verification)));
    chain::event(
        task,
        &mut mutation,
        TaskEventKind::FixVerified,
        by,
        at,
        TaskEventData {
            receipt_id: Some(id.clone()),
            ..Default::default()
        },
    );
    let rounds = store
        .task_used_review_rounds(task)
        .map_err(|_| internal())?;
    set_summary(
        &mut task.summary,
        rounds,
        task.max_review_rounds.unwrap_or(policy.max_review_rounds),
        review,
        true,
        true,
    );
    let mut response = record::result(task, None);
    response.receipt_id = Some(id);
    Ok((mutation, response))
}

pub(crate) fn exception_review<'a>(
    task: &TaskRecord,
    reviews: &'a Reviews,
    authors: &Authors<'_>,
    policy: &TaskPolicy,
    args: &ReviewAllowSameMakerArgs,
) -> Result<&'a TaskReviewReceipt, TaskFault> {
    if args.why.trim().is_empty() {
        return Err(invalid(
            "/args/why",
            "Give a reason for using the same maker",
        ));
    }
    let review = reviews
        .latest(task)
        .filter(|review| review.id == args.review_id)
        .ok_or_else(|| {
            invalid(
                "/args/review_id",
                "Choose the latest review of this opening",
            )
        })?;
    if independence::review_reason(policy.independence, authors, review) != Some("same_vendor") {
        return Err(independence::refusal(
            policy.independence,
            &review.vendors,
            &authors.vendors,
            &[],
        ));
    }
    Ok(review)
}

pub(crate) fn allow_same_maker(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &ReviewAllowSameMakerArgs,
    assignments: &[TaskAssignment],
    pool: &Pool,
    at: Millis,
) -> Result<(TaskMutation, TaskResult), TaskFault> {
    let reviews = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    let policy = policy(store, task)?;
    let authors = Authors::new(assignments);
    let review = exception_review(task, &reviews, &authors, &policy, args)?;
    let allowed = pool.exception(
        store,
        caller,
        task,
        &authors,
        review.vendors.clone(),
        &args.why,
        at,
    )?;
    let id = allowed.id.clone();
    let mut mutation = TaskMutation::default();
    same_maker_event(task, &mut mutation, &allowed, &review.assignment_id, at);
    mutation.writes.push(TaskWrite::SameMaker(
        Box::new(allowed),
        Some(review.id.clone()),
    ));
    let mut response = record::result(task, None);
    response.receipt_id = Some(id);
    Ok((mutation, response))
}

pub(crate) fn same_maker_event(
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    allowed: &TaskSameMaker,
    assignment_id: &str,
    at: Millis,
) {
    chain::event(
        task,
        mutation,
        TaskEventKind::SameMakerAllowed,
        allowed.by.clone(),
        at,
        TaskEventData {
            receipt_id: Some(allowed.id.clone()),
            assignment_id: Some(assignment_id.into()),
            ..Default::default()
        },
    );
}

pub(crate) fn set_summary(
    summary: &mut TaskSummary,
    rounds_used: u64,
    max_rounds: u64,
    review: &TaskReviewReceipt,
    covers: bool,
    verified: bool,
) {
    let accepted_by = if covers && verified {
        Some(TaskReviewSummaryAcceptedBy::Lead)
    } else if covers && review.verdict == TaskVerdict::Approve {
        Some(TaskReviewSummaryAcceptedBy::Review)
    } else {
        None
    };
    if summary.state == TaskState::Open
        && summary
            .holder
            .as_ref()
            .is_none_or(|holder| matches!(holder.purpose, TaskPurpose::Plan | TaskPurpose::Lead))
    {
        summary.step = if accepted_by.is_some() {
            TaskStep::Merge
        } else {
            summary.holder.as_ref().map_or(TaskStep::Pm, |holder| {
                crate::store::tasks::step(holder.purpose)
            })
        };
    }
    summary.review = Some(TaskReviewSummary {
        rounds_used,
        max_rounds,
        accepted_by,
        covers,
        verdict: Some(match review.verdict {
            TaskVerdict::Approve => TaskReviewSummaryVerdict::Approve,
            TaskVerdict::Changes => TaskReviewSummaryVerdict::Changes,
        }),
    });
}

pub(crate) fn summarize(
    service: &Service,
    task: &mut TaskRecord,
    reviews: &Reviews,
    checkout: Option<&Checkout>,
    report: Option<TaskSubject>,
    policy: &TaskPolicy,
) {
    let Some(review) = reviews.latest(task) else {
        return;
    };
    let verification = reviews.verification(review);
    let evidence = verification.map_or(&review.subject, |verification| &verification.subject);
    let current = offered(service, checkout, report, task.summary.head.as_deref()).ok();
    let repo = checkout
        .and_then(|checkout| checkout.path(service).ok())
        .map(|path| (&service.git, path));
    let covers = current.as_ref().is_some_and(|current| {
        coverage::coverage(repo, evidence, current).is_ok_and(|value| value != Coverage::Stale)
    });
    let rounds = reviews
        .receipts
        .iter()
        .filter(|receipt| millis(&receipt.at).is_ok_and(|at| at >= task.opened_at))
        .count() as u64;
    set_summary(
        &mut task.summary,
        rounds,
        task.max_review_rounds.unwrap_or(policy.max_review_rounds),
        review,
        covers,
        verification.is_some(),
    );
}
