use super::{
    super::{ci_receipts, coverage, independence, review_parts},
    Input, TaskFault, reviews,
};
use crate::{
    git::{MergeRead, task_worktree_status},
    ipc::internal,
    strictness::InForce,
    supervisor::{Service, now, timestamp},
    wire::tasks::*,
};

use super::{Checkout, Reviews, TaskRecord, git_unavailable};
use TaskMergeCheckItemName::*;
use TaskMergeCheckItemState::{Fail, NotRequired, Pass, Pending};

pub(super) struct Member {
    pub(super) task: TaskRecord,
    pub(super) judged: InForce,
    pub(super) journal: Reviews,
    pub(super) checkout: Option<Checkout>,
    pub(super) report: Option<TaskSubject>,
    pub(super) authors: Vec<TaskAssignment>,
    pub(super) event: Option<TaskEvent>,
    pub(super) review_text: Option<String>,
    pub(super) stacked: Option<String>,
    pub(super) approved_subject: Option<TaskSubject>,
}

pub(super) struct GitCheck<'a> {
    pub(super) repo: &'a MergeRead<'a>,
    pub(super) target: Option<&'a str>,
    pub(super) previous_target: Option<&'a str>,
}

pub(crate) struct Check {
    pub(crate) wire: TaskMergeCheck,
    pub(crate) moved: Vec<(String, String)>,
}

pub(super) struct CheckItem(pub(super) TaskMergeCheckItem);

impl CheckItem {
    fn new(
        name: TaskMergeCheckItemName,
        state: TaskMergeCheckItemState,
        reason: Option<&str>,
    ) -> Self {
        Self(TaskMergeCheckItem {
            name,
            state,
            reason: reason.map(str::to_owned),
            evidence: TaskMergeCheckItemEvidence {
                review_hold: None,
                receipt_ids: None,
                commits: None,
                detail: None,
            },
        })
    }

    fn pass(name: TaskMergeCheckItemName) -> Self {
        Self::new(name, Pass, None)
    }
    fn skip(name: TaskMergeCheckItemName) -> Self {
        Self::new(name, NotRequired, None)
    }
    pub(super) fn fail(name: TaskMergeCheckItemName, reason: &str) -> Self {
        Self::new(name, Fail, Some(reason))
    }
    fn reason(name: TaskMergeCheckItemName, reason: Option<&str>) -> Self {
        reason.map_or_else(|| Self::pass(name), |reason| Self::fail(name, reason))
    }
    fn reviewer(reason: Option<&str>, policy: TaskIndependence) -> Self {
        let mut item = Self::reason(ReviewIndependent, reason);
        if reason.is_some() {
            item.0.evidence.detail = Some(
                match policy {
                    TaskIndependence::Vendor => {
                        "The task needs a reviewer from a different maker than every author."
                    }
                    _ => "The task needs a reviewer who did not write it.",
                }
                .into(),
            );
        }
        item
    }
    pub(super) fn commits(mut self, commits: Vec<String>) -> Self {
        if !commits.is_empty() {
            self.0.evidence.commits = Some(commits);
        }
        self
    }
    fn receipts(mut self, receipts: Vec<String>) -> Self {
        if !receipts.is_empty() {
            self.0.evidence.receipt_ids = Some(receipts);
        }
        self
    }
    pub(super) fn passes(item: &TaskMergeCheckItem) -> bool {
        matches!(item.state, Pass | NotRequired)
    }
}

impl Input {
    pub(crate) fn check(&self, service: &Service) -> Result<Check, TaskFault> {
        // A report has no Git dependency.
        let Some(head) = self.integration_head() else {
            let input = &self.members[0];
            let report = input.report.clone().ok_or_else(internal)?;
            let member = input.check(service, None, report)?;
            return Ok(self.finished(
                vec![member],
                None,
                None,
                CheckItem::skip(BaseContained),
                CheckItem::skip(CiPassed),
            ));
        };
        let ci = self.fresh_ci(service, head);
        let repo = self.repository(service)?;
        let target = repo.target(&self.target).ok().flatten();
        self.check_with_target(
            service,
            GitCheck {
                repo: &repo,
                target: target.as_deref(),
                previous_target: None,
            },
            ci,
        )
    }

    pub(super) fn fresh_ci(&self, service: &Service, head: &str) -> CheckItem {
        ci_item(ci_receipts::read_for_merge(
            service,
            &self.project.id,
            head,
            &self.ci,
        ))
    }

    pub(super) fn check_with_target(
        &self,
        service: &Service,
        git: GitCheck<'_>,
        ci: CheckItem,
    ) -> Result<Check, TaskFault> {
        let repo = git.repo;
        let target = git.target.map(str::to_owned);
        let local_target = target
            .as_deref()
            .map(|tip| repo.resolve(tip))
            .transpose()
            .map_err(|_| git_unavailable())?
            .flatten();
        let compared_target = git.previous_target.or(local_target.as_deref());
        let mut members = Vec::with_capacity(self.members.len());
        let mut order = true;
        let mut previous = None::<(&str, &str)>;
        for input in &self.members {
            let id = input.task.summary.id.as_str();
            let head = input.task.summary.head.as_deref().ok_or_else(internal)?;
            let base = input.base(repo, compared_target, &self.target, head)?;
            let linked = input.task.summary.stacked_on.as_deref();
            order &= match previous {
                None => input.stacked.is_none(),
                Some((previous_id, previous_head)) => {
                    linked == Some(previous_id) && base == previous_head && base != head
                }
            };
            members.push(input.check(
                service,
                Some(repo),
                TaskSubject::Commit {
                    base,
                    head: head.into(),
                },
            )?);
            previous = Some((id, head));
        }
        let head = self.integration_head().ok_or_else(internal)?;
        let TaskSubject::Commit { base, head: first } = &members[0].0.subject else {
            return Err(internal());
        };
        let reason = match (compared_target, order) {
            (_, false) => Some("stack_order"),
            (None, _) => Some("target_unknown"),
            (Some(tip), _) if repo.is_ancestor(head, tip).map_err(|_| git_unavailable())? => {
                Some("nothing_to_merge")
            }
            (Some(tip), _) if tip != base || tip == first => Some("behind"),
            _ => None,
        };
        let evidence_tip = git.previous_target.or(target.as_deref());
        let mut base = CheckItem::reason(BaseContained, reason)
            .commits(evidence_tip.into_iter().map(str::to_owned).collect());
        if reason == Some("target_unknown") && self.target.remote.is_some() {
            base.0.evidence.detail = Some("Fetch the target branch and retry".into());
        }
        Ok(self.finished(members, Some(self.target.branch.clone()), target, base, ci))
    }

    fn finished(
        &self,
        checked: Vec<(TaskMergeMember, Option<String>)>,
        target: Option<String>,
        target_head: Option<String>,
        base: CheckItem,
        ci: CheckItem,
    ) -> Check {
        let mut moved = Vec::new();
        let members = checked
            .into_iter()
            .map(|(member, tip)| {
                if let Some(tip) = tip {
                    moved.push((member.task_id.clone(), tip));
                }
                member
            })
            .collect::<Vec<_>>();
        let items = vec![base.0, ci.0];
        let ready = items
            .iter()
            .chain(members.iter().flat_map(|member| &member.items))
            .all(CheckItem::passes);
        Check {
            wire: TaskMergeCheck {
                project_id: self.project.id.clone(),
                target,
                target_head,
                integration_head: self.integration_head().map(str::to_owned),
                ready,
                items,
                members,
                at: timestamp(now()),
            },
            moved,
        }
    }
}

impl Member {
    fn base(
        &self,
        repo: &MergeRead<'_>,
        target: Option<&str>,
        policy: &TaskTarget,
        head: &str,
    ) -> Result<String, TaskFault> {
        if let Some(stacked) = &self.stacked
            && repo
                .is_ancestor(stacked, head)
                .map_err(|_| git_unavailable())?
        {
            return Ok(stacked.clone());
        }
        if let Some(tip) = target
            && let Some(base) = repo.base(head, tip).map_err(|_| git_unavailable())?
            && base != head
        {
            return Ok(base);
        }
        // When the head is already on the target or its new tip is unfetched, the
        // review and local refs can still describe the offered change.
        if let Some(TaskSubject::Commit {
            base,
            head: approved,
        }) = &self.approved_subject
            && approved == head
        {
            return Ok(base.clone());
        }
        if let Some(review) = self.journal.latest(&self.task) {
            let subject = self
                .journal
                .verification(review)
                .map_or(&review.subject, |fix| &fix.subject);
            if let TaskSubject::Commit {
                base,
                head: reviewed,
            } = subject
                && reviewed == head
                && repo
                    .is_ancestor(base, head)
                    .map_err(|_| git_unavailable())?
            {
                return Ok(base.clone());
            }
        }
        let reference = policy.remote.as_ref().map_or_else(
            || format!("refs/heads/{}", policy.branch),
            |remote| format!("refs/remotes/{remote}/{}", policy.branch),
        );
        let local = repo.resolve(&reference).map_err(|_| git_unavailable())?;
        if let Some(local) = local
            && let Some(base) = repo.base(head, &local).map_err(|_| git_unavailable())?
            && base != head
        {
            return Ok(base);
        }
        if let Some(base) = self
            .checkout
            .as_ref()
            .and_then(|checkout| checkout.tree.base_commit.as_ref())
            && repo
                .is_ancestor(base, head)
                .map_err(|_| git_unavailable())?
        {
            return Ok(base.clone());
        }
        Ok(head.into())
    }

    fn check(
        &self,
        service: &Service,
        git: Option<&MergeRead<'_>>,
        subject: TaskSubject,
    ) -> Result<(TaskMergeMember, Option<String>), TaskFault> {
        let policy = &self.judged.policy;
        let (reviewed, independent, covered_by) =
            self.review_items(git, policy.independence, &subject)?;
        let review = self.journal.merge_review(&self.task, &subject);
        let open = self.journal.findings.iter().any(|finding| {
            finding.severity == TaskFindingSeverity::Blocking && finding.action.is_none()
        });
        let findings = CheckItem::reason(FindingsSettled, open.then_some("open"));
        let mut moved = None;
        let (tip, clean, files, attribution) = match (&subject, git) {
            (TaskSubject::Commit { base, head }, Some(repo)) => {
                let actual = self
                    .task
                    .summary
                    .branch
                    .as_ref()
                    .map(|branch| repo.resolve(&format!("refs/heads/{branch}")))
                    .transpose()
                    .map_err(|_| git_unavailable())?
                    .flatten();
                let reason = match actual.as_deref() {
                    None => Some("no_branch"),
                    Some(actual) if actual != head => {
                        moved = Some(actual.into());
                        Some("moved")
                    }
                    _ => None,
                };
                let tip =
                    CheckItem::reason(HeadIsTip, reason).commits(actual.into_iter().collect());
                let clean = self.worktree_item(service)?;
                let files = if !policy.require_files_named {
                    CheckItem::skip(FilesNamed)
                } else if let Some(slot) = self
                    .journal
                    .latest_slot(&self.task)
                    .filter(|slot| slot.split() && !slot.called_off)
                {
                    if let Some(parts) = slot.evidence(&self.journal) {
                        let unnamed = parts.iter().any(|(receipt, _)| {
                            receipt
                                .files
                                .as_ref()
                                .is_none_or(|files| files.unnamed_count > 0)
                        });
                        CheckItem::reason(FilesNamed, unnamed.then_some("unnamed")).receipts(
                            parts
                                .iter()
                                .map(|(receipt, _)| receipt.id.clone())
                                .collect(),
                        )
                    } else {
                        CheckItem::skip(FilesNamed)
                    }
                } else {
                    let current_text = self
                        .review_text
                        .as_ref()
                        .filter(|_| review == self.journal.latest(&self.task));
                    let files = if let Some(text) = current_text {
                        Some(coverage::report_files(
                            repo.runner,
                            repo.path,
                            base,
                            head,
                            text,
                        )?)
                    } else {
                        review.and_then(|review| review.files.clone())
                    };
                    let unnamed = files.as_ref().is_none_or(|files| files.unnamed_count > 0);
                    CheckItem::reason(FilesNamed, unnamed.then_some("unnamed"))
                        .receipts(review.iter().map(|review| review.id.clone()).collect())
                };
                let attribution = if !policy.refuse_attribution {
                    CheckItem::skip(NoAttribution)
                } else if let Some(commit) = repo
                    .attributed_commit(base, head)
                    .map_err(|_| git_unavailable())?
                {
                    CheckItem::fail(NoAttribution, "found").commits(vec![commit])
                } else {
                    CheckItem::pass(NoAttribution)
                };
                (tip, clean, files, attribution)
            }
            _ => (
                CheckItem::skip(HeadIsTip),
                CheckItem::skip(WorktreeClean),
                CheckItem::skip(FilesNamed),
                CheckItem::skip(NoAttribution),
            ),
        };
        let items = [
            tip,
            clean,
            reviewed,
            independent,
            findings,
            files,
            attribution,
        ]
        .into_iter()
        .map(|item| item.0)
        .collect();
        Ok((
            TaskMergeMember {
                task_id: self.task.summary.id.clone(),
                subject,
                items,
                covered_by,
                commits: Vec::new(),
                strictness: self.judged.step.clone(),
                close: None,
            },
            moved,
        ))
    }

    fn worktree_item(&self, service: &Service) -> Result<CheckItem, TaskFault> {
        let Some(checkout) = &self.checkout else {
            return Ok(CheckItem::skip(WorktreeClean));
        };
        if !std::path::Path::new(&checkout.tree.path)
            .try_exists()
            .map_err(|_| git_unavailable())?
        {
            return Ok(CheckItem::skip(WorktreeClean));
        }
        let (modified, untracked) = task_worktree_status(&service.git, checkout.path(service)?)
            .map_err(|_| git_unavailable())?;
        let mut item =
            CheckItem::reason(WorktreeClean, (modified + untracked > 0).then_some("dirty"));
        if modified + untracked > 0 {
            item.0.evidence.detail = Some(format!("{modified} modified, {untracked} untracked"));
        }
        Ok(item)
    }

    fn review_items(
        &self,
        git: Option<&MergeRead<'_>>,
        policy: TaskIndependence,
        subject: &TaskSubject,
    ) -> Result<(CheckItem, CheckItem, Vec<TaskMergeMemberCoveredByItem>), TaskFault> {
        if let Some(hold) = self.journal.review_hold(&self.task) {
            let mut approved = CheckItem::fail(ReviewApproved, reviews::hold_reason(&hold));
            approved.0.evidence.review_hold = Some(Box::new(reviews::explain_review_hold(
                hold,
                &self.journal,
                &self.task,
                subject,
                &self.judged.policy,
                &self.authors,
            )));
            return Ok((approved, CheckItem::skip(ReviewIndependent), Vec::new()));
        }
        if let Some(reason) = self.journal.called_off_refusal(&self.task, subject) {
            return Ok((
                CheckItem::fail(ReviewApproved, reason),
                CheckItem::skip(ReviewIndependent),
                Vec::new(),
            ));
        }
        if let Some(slot) = self
            .journal
            .latest_slot(&self.task)
            .filter(|slot| slot.split() && !slot.called_off)
        {
            let round = slot.outcome(&self.journal, subject, || {
                let TaskSubject::Commit { base, head } = subject else {
                    return Err(internal());
                };
                let repo = git.ok_or_else(git_unavailable)?;
                review_parts::manifest_at(repo.runner, repo.path, base, head)
            })?;
            let receipts: Vec<_> = round
                .parts
                .iter()
                .map(|part| part.receipt.id.clone())
                .collect();
            let authors = independence::Authors::new(&self.authors);
            let reason = round
                .parts
                .iter()
                .find_map(|part| independence::review_reason(policy, &authors, part.receipt));
            let approved =
                CheckItem::reason(ReviewApproved, round.reason).receipts(receipts.clone());
            let independent = if receipts.is_empty() {
                CheckItem::skip(ReviewIndependent)
            } else {
                CheckItem::reviewer(reason, policy).receipts(receipts)
            };
            let mut covered = Vec::new();
            if round.reason != Some("stale") {
                use TaskMergeMemberCoveredByItemHow::{Carried, Same};
                use TaskMergeMemberCoveredByItemKind::{FixVerification, Review};
                for part in &round.parts {
                    covered.push(TaskMergeMemberCoveredByItem {
                        receipt_id: part.receipt.id.clone(),
                        kind: Review,
                        how: if part.carried && part.verification.is_none() {
                            Carried
                        } else {
                            Same
                        },
                    });
                }
                covered.extend(
                    round
                        .parts
                        .into_iter()
                        .filter_map(|part| part.verification)
                        .map(|verification| TaskMergeMemberCoveredByItem {
                            receipt_id: verification.id.clone(),
                            kind: FixVerification,
                            how: Same,
                        }),
                );
            }
            return Ok((approved, independent, covered));
        }
        if policy == TaskIndependence::None {
            return Ok((
                CheckItem::skip(ReviewApproved),
                CheckItem::skip(ReviewIndependent),
                Vec::new(),
            ));
        }
        let Some(review) = self.journal.merge_review(&self.task, subject) else {
            return Ok((
                CheckItem::fail(ReviewApproved, "none"),
                CheckItem::skip(ReviewIndependent),
                Vec::new(),
            ));
        };
        let cover = |from, to| -> Result<_, TaskFault> {
            use coverage::Coverage::*;
            Ok(
                match coverage::coverage(git.map(|repo| (repo.runner, repo.path)), from, to)? {
                    Same => Some(TaskMergeMemberCoveredByItemHow::Same),
                    Carried => Some(TaskMergeMemberCoveredByItemHow::Carried),
                    Stale => None,
                },
            )
        };
        let checks = self
            .journal
            .verifications
            .iter()
            .filter(|fix| fix.review_id == review.id)
            .collect::<Vec<_>>();
        let mut sources = vec![(
            &review.id,
            TaskMergeMemberCoveredByItemKind::Review,
            &review.subject,
        )];
        sources.extend(checks.iter().map(|fix| {
            (
                &fix.id,
                TaskMergeMemberCoveredByItemKind::FixVerification,
                &fix.subject,
            )
        }));
        let last = sources.last().ok_or_else(internal)?;
        let how = cover(last.2, subject)?;
        let reason = if how.is_none() {
            Some("stale")
        } else if checks.is_empty() && review.verdict == TaskVerdict::Changes {
            Some("changes")
        } else {
            None
        };
        let approved = CheckItem::reason(ReviewApproved, reason)
            .receipts(sources.iter().map(|(id, _, _)| (*id).clone()).collect());
        let independent = CheckItem::reviewer(
            independence::review_reason(policy, &independence::Authors::new(&self.authors), review),
            policy,
        )
        .receipts(vec![review.id.clone()]);
        let mut covered_by = Vec::new();
        if let Some(how) = how {
            for (index, (id, kind, old)) in sources.iter().enumerate() {
                let how = if let Some(next) = checks.get(index) {
                    cover(old, &next.from)?.unwrap_or(TaskMergeMemberCoveredByItemHow::Same)
                } else {
                    how
                };
                covered_by.push(TaskMergeMemberCoveredByItem {
                    receipt_id: (*id).clone(),
                    kind: *kind,
                    how,
                });
            }
        }
        Ok((approved, independent, covered_by))
    }
}

fn ci_item(result: ci_receipts::CiResult) -> CheckItem {
    let item = match result.state {
        TaskCiState::None if result.no_checks => {
            CheckItem::new(CiPassed, NotRequired, Some("no_checks"))
        }
        TaskCiState::None => CheckItem::skip(CiPassed),
        TaskCiState::Passed => CheckItem::pass(CiPassed),
        TaskCiState::Missing => CheckItem::fail(CiPassed, "missing"),
        TaskCiState::Running => CheckItem::new(CiPassed, Pending, Some("running")),
        TaskCiState::Unavailable => CheckItem::new(CiPassed, Pending, Some("unavailable")),
        TaskCiState::Failed => {
            let reason = result
                .final_receipt()
                .and_then(|receipt| receipt.refused)
                .map(|refused| serde_json::to_value(refused).expect("CI reasons serialize"));
            CheckItem::fail(
                CiPassed,
                reason
                    .as_ref()
                    .and_then(|reason| reason.as_str())
                    .unwrap_or("conclusion"),
            )
        }
    };
    item.receipts(
        result
            .receipts
            .into_iter()
            .map(|receipt| receipt.id)
            .collect(),
    )
}
