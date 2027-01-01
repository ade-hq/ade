use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{TaskFault, invalid, returns};
use crate::{
    git::{self, ReviewManifest},
    ipc::{error, internal},
    store::{
        Store, StoreError,
        tasks::{Reviews, TaskRecord},
    },
    supervisor::Service,
    wire::tasks::{
        TaskAssignArgs, TaskErrorCode, TaskFixVerification, TaskIndependence, TaskReviewPart,
        TaskReviewPartSpec, TaskReviewProgress, TaskReviewReceipt, TaskReviewSummaryVerdict,
        TaskSubject, TaskSubjectRef, TaskVerdict,
    },
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Scope {
    spec: TaskReviewPartSpec,
    files: ReviewManifest,
}

impl Scope {
    fn read(spec: TaskReviewPartSpec, files: &ReviewManifest) -> Self {
        let files = files
            .iter()
            .filter(|(path, _)| includes(&spec, path))
            .map(|(path, change)| (path.clone(), change.clone()))
            .collect();
        Self { spec, files }
    }

    fn changed_path<'a>(&'a self, files: &'a ReviewManifest) -> Option<&'a str> {
        self.files
            .iter()
            .find(|(path, mode)| files.get(*path) != Some(*mode))
            .map(|(path, _)| path.as_str())
            .or_else(|| {
                files
                    .keys()
                    .find(|path| includes(&self.spec, path) && !self.files.contains_key(*path))
                    .map(String::as_str)
            })
    }

    fn holds(&self, files: &ReviewManifest) -> bool {
        self.changed_path(files).is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Carried {
    scope: Scope,
    receipt_id: String,
}

/// Admission evidence belongs to the assignment, including on resume and restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Slot {
    pub(crate) opening: i64,
    pub(crate) number: u64,
    pub(crate) subject: TaskSubject,
    pub(crate) independence: TaskIndependence,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) called_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<i64>,
    selected: Option<String>,
    plan: Vec<Scope>,
    carried: Vec<Carried>,
}

impl Slot {
    pub(crate) fn part(&self) -> Option<TaskReviewPart> {
        let selected = self.selected.as_ref()?;
        let (index, scope) = self
            .plan
            .iter()
            .enumerate()
            .find(|(_, scope)| &scope.spec.id == selected)?;
        Some(TaskReviewPart {
            id: scope.spec.id.clone(),
            scope: scope.spec.scope.clone(),
            paths: scope.spec.paths.clone(),
            position: index as u64 + 1,
            total: self.plan.len() as u64,
        })
    }

    pub(crate) fn selected_paths(&self) -> Option<impl Iterator<Item = String> + '_> {
        let scope = self
            .plan
            .iter()
            .find(|scope| Some(&scope.spec.id) == self.selected.as_ref())?;
        Some(scope.files.keys().cloned())
    }

    pub(crate) fn split(&self) -> bool {
        self.selected.is_some()
    }

    pub(crate) fn missing_parts(&self, journal: &Reviews) -> u64 {
        self.standing(journal).filter(Option::is_none).count() as u64
    }

    pub(crate) fn same_round(&self, other: &Slot) -> bool {
        self.opening == other.opening && self.number == other.number
    }

    pub(crate) fn covers(&self, files: &ReviewManifest, verified: &[&str]) -> bool {
        let scopes = self
            .plan
            .iter()
            .chain(self.carried.iter().map(|part| &part.scope));
        scopes
            .clone()
            .all(|scope| verified.contains(&scope.spec.id.as_str()) || scope.holds(files))
            && files
                .keys()
                .all(|path| scopes.clone().any(|scope| includes(&scope.spec, path)))
    }

    pub(crate) fn outcome<'a>(
        &self,
        journal: &'a Reviews,
        subject: &TaskSubject,
        manifest: impl FnOnce() -> Result<ReviewManifest, TaskFault>,
    ) -> Result<RoundOutcome<'a>, TaskFault> {
        let Some(parts) = self.evidence(journal) else {
            return Ok(RoundOutcome {
                reason: Some("parts_pending"),
                parts: Vec::new(),
            });
        };
        let parts = parts
            .into_iter()
            .map(|(receipt, carried)| {
                let verification = verification_for(journal, receipt, Some(subject));
                PartOutcome {
                    receipt,
                    verification,
                    carried: carried || self.subject != *subject,
                }
            })
            .collect::<Vec<_>>();
        let verified = parts
            .iter()
            .filter(|part| part.verification.is_some())
            .filter_map(|part| part.receipt.part.as_ref().map(|part| part.id.as_str()))
            .collect::<Vec<_>>();
        let covers = self.subject == *subject
            || match (&self.subject, subject) {
                (TaskSubject::Commit { .. }, TaskSubject::Commit { .. }) => {
                    self.covers(&manifest()?, &verified)
                }
                _ => false,
            };
        let reason = if !covers {
            Some("stale")
        } else if parts
            .iter()
            .any(|part| part.receipt.verdict == TaskVerdict::Changes && part.verification.is_none())
        {
            Some("changes")
        } else {
            None
        };
        Ok(RoundOutcome { reason, parts })
    }

    pub(crate) fn progress<'a>(
        &self,
        receipts: impl IntoIterator<Item = &'a TaskReviewReceipt>,
    ) -> Option<TaskReviewProgress> {
        self.split().then(|| TaskReviewProgress {
            round: self.number,
            declared: self.plan.len() as u64,
            can_continue: false,
            submitted: receipts
                .into_iter()
                .filter(|receipt| {
                    receipt.budget_round == Some(self.number)
                        && receipt.part.is_some()
                        && crate::store::tasks::millis(&receipt.at)
                            .is_ok_and(|at| at >= self.opening)
                })
                .count() as u64,
        })
    }

    pub(crate) fn has_free_part(&self, slots: &[(String, Self)], subject: &TaskSubject) -> bool {
        self.subject == *subject
            && self
                .plan
                .iter()
                .any(|scope| available(slots, self, &scope.spec.id))
    }

    pub(crate) fn evidence<'a>(
        &self,
        journal: &'a Reviews,
    ) -> Option<Vec<(&'a TaskReviewReceipt, bool)>> {
        let mut covered = self.standing(journal).collect::<Option<Vec<_>>>()?;
        covered.sort_by_key(|(receipt, _)| receipt.round);
        Some(covered)
    }

    pub(crate) fn summary_verdict(
        &self,
        journal: &Reviews,
        subject: Option<&TaskSubject>,
    ) -> Option<TaskReviewSummaryVerdict> {
        let mut pending = false;
        for evidence in self.standing(journal) {
            if let Some((receipt, _)) = evidence {
                if receipt.verdict == TaskVerdict::Changes
                    && verification_for(journal, receipt, subject).is_none()
                {
                    return Some(TaskReviewSummaryVerdict::Changes);
                }
            } else {
                pending = true;
            }
        }
        (!pending).then_some(TaskReviewSummaryVerdict::Approve)
    }

    fn standing<'a>(
        &self,
        journal: &'a Reviews,
    ) -> impl Iterator<Item = Option<(&'a TaskReviewReceipt, bool)>> {
        let declared = self.plan.iter().map(|scope| self.receipt(scope, journal));
        let carried = self
            .carried
            .iter()
            .filter(|carried| {
                !self
                    .plan
                    .iter()
                    .any(|scope| scope.spec.id == carried.scope.spec.id)
            })
            .map(|carried| {
                journal
                    .receipts
                    .iter()
                    .find(|receipt| receipt.id == carried.receipt_id)
                    .map(|receipt| (receipt, true))
            });
        declared.chain(carried)
    }
}

fn verification_for<'a>(
    journal: &'a Reviews,
    receipt: &TaskReviewReceipt,
    subject: Option<&TaskSubject>,
) -> Option<&'a TaskFixVerification> {
    journal
        .verification(receipt)
        .filter(|check| Some(&check.subject) == subject)
}

pub(crate) struct RoundOutcome<'a> {
    pub(crate) reason: Option<&'static str>,
    pub(crate) parts: Vec<PartOutcome<'a>>,
}

pub(crate) struct PartOutcome<'a> {
    pub(crate) receipt: &'a TaskReviewReceipt,
    pub(crate) verification: Option<&'a TaskFixVerification>,
    pub(crate) carried: bool,
}

fn includes(spec: &TaskReviewPartSpec, path: &str) -> bool {
    spec.paths.iter().any(|entry| {
        if entry.ends_with('/') {
            path.starts_with(entry)
        } else {
            path == entry
        }
    })
}

fn validate_plan(
    plan: &[TaskReviewPartSpec],
    selected: &str,
    commit: bool,
) -> Result<(), TaskFault> {
    const POINTER: &str = "/args/review_plan";
    if !(1..=4).contains(&plan.len()) {
        return Err(invalid(
            POINTER,
            "Declare between one and four review parts",
        ));
    }
    if !plan.iter().any(|part| part.id == selected) {
        return Err(invalid(
            "/args/review_part",
            "Choose a part declared in this round",
        ));
    }
    let mut ids = BTreeSet::new();
    let mut scopes = BTreeSet::new();
    for part in plan {
        if part.id.is_empty()
            || part.id.len() > 64
            || !part
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || part.scope.trim().is_empty()
            || part.scope.len() > 512
            || part.scope.contains(['\r', '\n'])
            || !ids.insert(&part.id)
            || !scopes.insert(part.scope.trim())
        {
            return Err(invalid(
                POINTER,
                "Give each review part a separate ID and one-line scope",
            ));
        }
        if commit == part.paths.is_empty()
            || part.paths.iter().any(|path| {
                path.contains(['\0', '\n', '\r'])
                    || path
                        .strip_suffix('/')
                        .unwrap_or(path)
                        .split('/')
                        .any(|segment| matches!(segment, "" | "." | ".."))
            })
        {
            return Err(invalid(
                POINTER,
                "Use repository-relative paths for a commit and no paths for a report",
            ));
        }
    }
    Ok(())
}

pub(crate) fn manifest(
    service: &Service,
    checkout: Option<&returns::Checkout>,
    subject: Option<&TaskSubject>,
) -> Result<ReviewManifest, TaskFault> {
    match subject {
        Some(TaskSubject::Commit { base, head }) => {
            let path = checkout
                .ok_or_else(returns::git_unavailable)?
                .path(service)?;
            manifest_at(&service.git, path, base, head)
        }
        _ => Ok(ReviewManifest::new()),
    }
}

pub(crate) fn manifest_at(
    git: &git::GitRunner,
    path: &std::path::Path,
    base: &str,
    head: &str,
) -> Result<ReviewManifest, TaskFault> {
    git::review_manifest(git, path, base, head).map_err(|_| returns::git_unavailable())
}

fn available(slots: &[(String, Slot)], current: &Slot, part: &str) -> bool {
    current.plan.iter().any(|scope| scope.spec.id == part)
        && !slots.iter().any(|(_, slot)| {
            slot.opening == current.opening
                && slot.number == current.number
                && slot.selected.as_deref() == Some(part)
        })
}

pub(crate) fn joins_round(
    store: &Store,
    task: &TaskRecord,
    subject: &TaskSubjectRef,
    selected: Option<&str>,
) -> Result<bool, StoreError> {
    let Some(selected) = selected else {
        return Ok(false);
    };
    let slots = store.task_review_slots(&task.summary.id, Some(task.opened_at), true)?;
    Ok(slots.last().is_some_and(|(_, slot)| {
        let same = match (&slot.subject, subject) {
            (TaskSubject::Commit { head, .. }, TaskSubjectRef::Commit { head: offered }) => {
                head == offered
            }
            (
                TaskSubject::Report { report_id, .. },
                TaskSubjectRef::Report { report_id: offered },
            ) => report_id == offered,
            _ => false,
        };
        same && available(&slots, slot, selected)
    }))
}

pub(crate) fn admit(
    store: &Store,
    task: &TaskRecord,
    args: &TaskAssignArgs,
    subject: &TaskSubject,
    files: Option<&ReviewManifest>,
    max_rounds: u64,
    independence: TaskIndependence,
) -> Result<Slot, TaskFault> {
    let slots = store
        .task_review_slots(&task.summary.id, Some(task.opened_at), true)
        .map_err(|_| internal())?;
    let latest = slots.last().map(|(_, slot)| slot);
    let same = latest.filter(|slot| !slot.called_off && slot.subject == *subject);
    if let (Some(current), Some(part)) = (same, args.review_part.as_deref())
        && available(&slots, current, part)
    {
        if args
            .review_plan
            .as_ref()
            .is_some_and(|plan| !plan.iter().eq(current.plan.iter().map(|scope| &scope.spec)))
        {
            return Err(invalid(
                "/args/review_plan",
                "This round's review plan has already been set",
            ));
        }
        return Ok(Slot {
            selected: Some(part.into()),
            independence,
            ..current.clone()
        });
    }

    if let (Some(current), Some(part)) = (same, args.review_part.as_deref())
        && args.review_plan.is_none()
        && !current.plan.iter().any(|scope| scope.spec.id == part)
    {
        return Err(invalid(
            "/args/review_part",
            "Choose a part declared in this round",
        ));
    }
    let spent = store
        .task_used_review_rounds(task)
        .map_err(|_| internal())?;
    let number = spent + 1;
    let grant = store
        .task_review_grant(task, spent, max_rounds)
        .map_err(|_| internal())?;
    if number > max_rounds && grant.is_none() {
        return Err(error(
            TaskErrorCode::RoundLimit.into(),
            "The task has used its review rounds",
            false,
            json!({"round":number,"max_rounds":max_rounds}),
        ));
    }

    let mut slot = Slot {
        opening: task.opened_at,
        number,
        subject: subject.clone(),
        independence,
        called_off: false,
        grant,
        selected: args.review_part.clone(),
        plan: Vec::new(),
        carried: Vec::new(),
    };
    let Some(part) = slot.selected.as_deref() else {
        if args.review_plan.is_some() {
            return Err(invalid(
                "/args/review_part",
                "Choose a part from the review plan",
            ));
        }
        return Ok(slot);
    };
    let definitions = if let Some(plan) = &args.review_plan {
        plan.clone()
    } else {
        let prior = store
            .task_review_slots(&task.summary.id, Some(task.opened_at), false)
            .map_err(|_| internal())?;
        let (_, prior) = prior
            .iter()
            .rev()
            .find(|(_, slot)| slot.subject == *subject && slot.split())
            .ok_or_else(|| {
                invalid(
                    "/args/review_plan",
                    "Declare the review parts for this version",
                )
            })?;
        prior.plan.iter().map(|scope| scope.spec.clone()).collect()
    };
    let commit = matches!(subject, TaskSubject::Commit { .. });
    validate_plan(&definitions, part, commit)?;
    let files = files.ok_or_else(internal)?;
    slot.plan = definitions
        .into_iter()
        .map(|spec| Scope::read(spec, files))
        .collect();

    let journal = store
        .task_reviews(&task.summary.id)
        .map_err(|_| internal())?;
    if let Some(previous) = journal
        .latest_slot(task)
        .filter(|previous| previous.split() && !previous.called_off)
    {
        let scopes = previous.plan.iter().chain(
            previous
                .carried
                .iter()
                .filter(|old| {
                    !previous
                        .plan
                        .iter()
                        .any(|scope| scope.spec.id == old.scope.spec.id)
                })
                .map(|old| &old.scope),
        );
        for scope in scopes {
            let next = slot.plan.iter().find(|next| next.spec.id == scope.spec.id);
            let changed = scope.changed_path(files);
            let approval = previous
                .receipt(scope, &journal)
                .map(|(receipt, _)| receipt)
                .filter(|receipt| receipt.verdict == TaskVerdict::Approve);
            if changed.is_none()
                && (commit || previous.subject == *subject)
                && let Some(receipt) = approval
                && next.is_none_or(|next| next == scope)
            {
                slot.carried.push(Carried {
                    scope: scope.clone(),
                    receipt_id: receipt.id.clone(),
                });
                continue;
            }
            if commit {
                let mut required_paths = changed.into_iter().chain(
                    scope.files.keys().map(String::as_str).chain(
                        files
                            .keys()
                            .filter(|path| includes(&scope.spec, path))
                            .map(String::as_str),
                    ),
                );
                let missing =
                    required_paths.find(|path| next.is_none_or(|part| !includes(&part.spec, path)));
                if let Some(path) = missing {
                    return Err(invalid(
                        "/args/review_plan",
                        &format!("Name review part {} for {path}", scope.spec.scope,),
                    ));
                }
            }
            // A report has no paths to miss: a part that no approval of this version carries
            // stays in the plan, or nobody would read it. Only its own words stand for it there:
            // other words under its id would be other material.
            if next.is_none_or(|next| !commit && next.spec != scope.spec) {
                return Err(invalid(
                    "/args/review_plan",
                    &format!("Name review part {}", scope.spec.scope),
                ));
            }
        }
    }
    if let Some(path) = files.keys().find(|path| {
        !slot
            .plan
            .iter()
            .chain(slot.carried.iter().map(|part| &part.scope))
            .any(|scope| includes(&scope.spec, path))
    }) {
        return Err(invalid(
            "/args/review_plan",
            &format!("Name a review part for {path}"),
        ));
    }
    Ok(slot)
}

impl Slot {
    fn receipt<'a>(
        &self,
        scope: &Scope,
        journal: &'a Reviews,
    ) -> Option<(&'a TaskReviewReceipt, bool)> {
        if let Some(receipt) = journal.receipts.iter().rev().find(|receipt| {
            receipt.budget_round == Some(self.number)
                && receipt
                    .part
                    .as_ref()
                    .is_some_and(|part| part.id == scope.spec.id)
                && receipt.subject == self.subject
                && crate::store::tasks::millis(&receipt.at).is_ok_and(|at| at >= self.opening)
        }) {
            return Some((receipt, false));
        }
        let carried = self.carried.iter().find(|part| part.scope == *scope)?;
        journal
            .receipts
            .iter()
            .find(|receipt| receipt.id == carried.receipt_id)
            .map(|receipt| (receipt, true))
    }
}
