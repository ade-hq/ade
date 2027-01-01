use std::collections::{BTreeSet, HashSet};

use serde_json::json;
use uuid::Uuid;

use super::{
    TaskFault, board, chain, close, invalid, record,
    returns::{self, Checkout, git_unavailable},
    reviews,
};
use crate::{
    git::{MergeRead, ProjectedTree, review_diff},
    ipc::{Caller, error, internal},
    store::{
        Millis, ProjectRecord, Store,
        tasks::{Reviews, TaskMutation, TaskRecord},
    },
    strictness::{self, Commits},
    supervisor::{Service, timestamp},
    wire::{common::ErrorCode, tasks::*},
};

mod check;
pub(crate) use check::Check;
use check::{CheckItem, GitCheck, Member};

pub(crate) struct Input {
    pub(crate) project: ProjectRecord,
    target: TaskTarget,
    ci: TaskCiChecks,
    members: Vec<Member>,
}

impl Input {
    pub(crate) fn load(
        store: &Store,
        caller: &Caller,
        op: &str,
        project_id: &str,
        ids: &[String],
        heads: Option<&[&str]>,
    ) -> Result<Self, TaskFault> {
        let project = super::project(store, caller, op, project_id)?;
        if ids.is_empty() || ids.len() > 10 || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            let pointer = if heads.is_some() {
                "/args/members"
            } else {
                "/args/task_ids"
            };
            return Err(invalid(
                pointer,
                "Choose one to ten distinct tasks in this project",
            ));
        }
        let mut members = Vec::with_capacity(ids.len());
        for (index, id) in ids.iter().enumerate() {
            let task = chain::find(store, caller, op, id)?;
            if task.summary.project_id != project_id {
                return Err(super::missing(caller, op, "task", id));
            }
            if let Some(heads) = heads {
                if let Err(refusal) = reviews::planning_holder(store, caller, op, &task) {
                    if op == "merge.approve"
                        && refusal.code == ErrorCode::NotHolder
                        && let Some(hold) = store
                            .task_reviews(id)
                            .map_err(|_| internal())?
                            .review_hold(&task)
                    {
                        return Err(reviews::hold_refusal(&task, &hold));
                    }
                    return Err(refusal);
                }
                require_head(heads[index], task.summary.head.as_deref())?;
            }
            let report = if task.summary.head.is_none() {
                returns::report_subject(store, &task)?
            } else {
                None
            };
            if task.summary.head.is_none() && (ids.len() != 1 || report.is_none()) {
                return Err(invalid(
                    "/args/task_ids",
                    "A report can only be checked on its own",
                ));
            }
            let journal = store.task_reviews(id).map_err(|_| internal())?;
            let review_text = journal
                .latest(&task)
                .and_then(|review| review.files.as_ref().map(|_| &review.report.report_id))
                .map(|id| store.task_report(id))
                .transpose()
                .map_err(|_| internal())?
                .flatten()
                .and_then(|(_, result)| result.text);
            let stacked = task
                .summary
                .stacked_on
                .as_ref()
                .map(|id| {
                    store.task(&TaskRef::Id {
                        task_id: id.clone(),
                    })
                })
                .transpose()
                .map_err(|_| internal())?
                .flatten()
                .filter(|task| task.summary.state == TaskState::Open)
                .and_then(|task| task.summary.head);
            let approved_subject = store
                .task_merge(&task)
                .map_err(|_| internal())?
                .and_then(|receipt| {
                    receipt
                        .members
                        .into_iter()
                        .find(|member| &member.task_id == id)
                })
                .map(|member| member.subject);
            members.push(Member {
                judged: strictness::in_force(store, &task)?,
                checkout: Checkout::load(store, &task, None)?,
                authors: chain::assignments(store, &task)?,
                event: store.latest_task_event(id).map_err(|_| internal())?,
                task,
                journal,
                report,
                review_text,
                stacked,
                approved_subject,
            });
        }
        let mut asked: Vec<_> = members
            .iter()
            .map(|member| member.judged.policy.ci.clone())
            .collect();
        let mut places: Vec<_> = members
            .iter()
            .map(|member| member.judged.policy.target.clone())
            .collect();
        let heads: BTreeSet<_> = members
            .iter()
            .filter_map(|member| member.task.summary.head.as_deref())
            .collect();
        for head in heads {
            // Tasks outside this merge can offer the same commit.
            let (checks, offered) = Commits::one(store, project_id, head)
                .and_then(|mut commits| {
                    let checks = commits.merge_checks(project_id, head)?;
                    Ok((checks, commits.targets(project_id, head)?))
                })
                .map_err(|_| internal())?;
            asked.extend(checks);
            places.extend(offered);
        }
        let mut targets = Vec::with_capacity(1);
        for place in places {
            if !targets.contains(&place) {
                targets.push(place);
            }
        }
        if targets.len() > 1 {
            return Err(error(
                ErrorCode::Conflict,
                "These tasks are merged into different branches",
                false,
                json!({"reason":"other_target", "targets":targets}),
            ));
        }
        Ok(Self {
            project,
            target: targets.remove(0),
            ci: strictness::strictest(asked),
            members,
        })
    }

    pub(crate) fn integration_head(&self) -> Option<&str> {
        self.members
            .last()
            .and_then(|member| member.task.summary.head.as_deref())
    }

    pub(crate) fn unchanged(&self, other: &Self) -> bool {
        self.project == other.project
            && self.target == other.target
            && self.ci == other.ci
            && self.members.iter().zip(&other.members).all(|(a, b)| {
                let mut summary = b.task.summary.clone();
                summary.ci = a.task.summary.ci;
                a.task.summary == summary
                    && a.judged == b.judged
                    && a.event == b.event
                    && a.checkout == b.checkout
                    && a.authors == b.authors
                    && a.stacked == b.stacked
                    && a.approved_subject == b.approved_subject
            })
    }

    fn repository<'a>(&'a self, service: &'a Service) -> Result<MergeRead<'a>, TaskFault> {
        let path = self.project.canonical_path.as_path();
        let paths = &service.platform.paths;
        if paths.file_id(path).ok().as_ref() != Some(&self.project.file_id)
            || paths
                .file_id(self.project.common_dir.as_path())
                .ok()
                .as_ref()
                != Some(&self.project.common_dir_file_id)
        {
            return Err(git_unavailable());
        }
        Ok(MergeRead {
            runner: &service.git,
            path,
        })
    }

    pub(crate) fn approve(
        &self,
        store: &Store,
        caller: &Caller,
        check: Check,
        at: Millis,
    ) -> Result<Write, TaskFault> {
        let check = check.wire;
        if !check.ready {
            let failures = |task_id: Option<String>, items: &[TaskMergeCheckItem]| {
                items
                    .iter()
                    .filter(|item| !CheckItem::passes(item))
                    .map(move |item| {
                        let mut row =
                            json!({"name":item.name, "task_id":task_id, "reason":item.reason});
                        if let Some(hold) = &item.evidence.review_hold {
                            row["review_hold"] = json!(hold);
                        }
                        row
                    })
                    .collect::<Vec<_>>()
            };
            let mut items = failures(None, &check.items);
            for member in &check.members {
                items.extend(failures(Some(member.task_id.clone()), &member.items));
            }
            let message = check.items[0]
                .evidence
                .detail
                .as_deref()
                .or_else(|| {
                    check
                        .members
                        .iter()
                        .flat_map(|member| &member.items)
                        .filter(|item| item.name == TaskMergeCheckItemName::ReviewIndependent)
                        .find_map(|item| item.evidence.detail.as_deref())
                })
                .unwrap_or("The merge check does not pass");
            return Err(error(
                TaskErrorCode::MergeRefused.into(),
                message,
                false,
                json!({"items":items}),
            ));
        }
        let by = record::actor(caller)?;
        let mut receipt = new_receipt(check);
        receipt.approved_by = Some(by.clone());
        receipt.approved_at = Some(timestamp(at));
        let tasks = self
            .members
            .iter()
            .zip(&receipt.members)
            .map(|(member, merged)| {
                let mut task = member.task.clone();
                chain::succeed(store, caller, &mut task, at)?;
                let mut mutation = TaskMutation::default();
                task.summary.step = TaskStep::Merge;
                for coverage in &merged.covered_by {
                    if coverage.how == TaskMergeMemberCoveredByItemHow::Carried {
                        chain::event(
                            &mut task,
                            &mut mutation,
                            TaskEventKind::ReviewCarried,
                            by.clone(),
                            at,
                            event_data(&coverage.receipt_id, task_head(&merged.subject)),
                        );
                    }
                }
                chain::event(
                    &mut task,
                    &mut mutation,
                    TaskEventKind::MergeApproved,
                    by.clone(),
                    at,
                    event_data(&receipt.id, task_head(&merged.subject)),
                );
                Ok((task, mutation))
            })
            .collect::<Result<_, TaskFault>>()?;
        Ok(Write { receipt, tasks })
    }

    pub(crate) fn proof(
        &self,
        service: &Service,
        args: &MergeRecordArgs,
        approval: Option<TaskMergeReceipt>,
    ) -> Result<Recorded, TaskFault> {
        use TaskMergeReceiptMethod::{Ff, Merge, Other, Squash};
        let repo = self.repository(service)?;
        let head = self.integration_head().ok_or_else(internal)?;
        let ci = approval.is_none().then(|| self.fresh_ci(service, head));
        if repo
            .resolve(&args.commit)
            .map_err(|_| git_unavailable())?
            .as_deref()
            != Some(&args.commit)
        {
            return Err(chain::conflict("commit_not_local"));
        }
        let target = self.policy_target(approval.as_ref())?;
        let target_tip = repo
            .target(&target)
            .map_err(|_| git_unavailable())?
            .ok_or_else(|| chain::conflict("not_on_target"))?;
        if args.commit != target_tip
            && !repo
                .is_ancestor(&args.commit, &target_tip)
                .map_err(|_| git_unavailable())?
        {
            return Err(chain::conflict("not_on_target"));
        }

        let parents = repo.parents(&args.commit).map_err(|_| git_unavailable())?;
        let parent = parents.first().map(String::as_str);
        let approved_base = approval
            .as_ref()
            .and_then(|receipt| receipt.target_before.as_deref());
        let before = if args.commit == head {
            match (target.remote.as_ref(), approved_base) {
                // A remote-tracking ref can lag the tip read at approval.
                (Some(_), Some(base)) => Some(base.to_owned()),
                _ => repo
                    .previous_target(&target, &args.commit)
                    .map_err(|_| git_unavailable())?
                    .or_else(|| approved_base.map(str::to_owned)),
            }
        } else {
            parent.map(str::to_owned)
        };
        let method = match parents.as_slice() {
            _ if args.commit == head => Ff,
            [first, second]
                if second == head
                    && matches!(
                        repo.merge_tree(first, second).map_err(|_| git_unavailable())?,
                        ProjectedTree::Clean(tree) if tree == repo.tree(&args.commit).map_err(|_| git_unavailable())?
                    ) =>
            {
                Merge
            }
            [first]
                if self.members.len() == 1
                    && approved_base.is_none_or(|base| first == base)
                    && repo.tree(&args.commit).map_err(|_| git_unavailable())?
                        == repo.tree(head).map_err(|_| git_unavailable())? =>
            {
                Squash
            }
            _ if args.accept_unverified == Some(true) => Other,
            _ => return Err(chain::conflict("not_this_head")),
        };
        if matches!(method, Ff | Merge) {
            for member in &self.members[..self.members.len() - 1] {
                let member_head = member.task.summary.head.as_deref().ok_or_else(internal)?;
                if !repo
                    .is_ancestor(member_head, head)
                    .map_err(|_| git_unavailable())?
                {
                    return Err(chain::conflict("not_this_head"));
                }
            }
        }
        let behind = approved_base
            .zip(before.as_deref())
            .is_some_and(|(approved, actual)| approved != actual);
        // Reconstruct the pre-merge check when the previous target is available.
        let mut receipt = match approval {
            Some(receipt) => receipt,
            None => {
                let check = self.check_with_target(
                    service,
                    GitCheck {
                        repo: &repo,
                        target: Some(target_tip.as_str()),
                        previous_target: before.as_deref(),
                    },
                    ci.ok_or_else(internal)?,
                )?;
                let mut receipt = new_receipt(check.wire);
                receipt.target_before = before.clone();
                receipt
            }
        };
        if behind {
            receipt.items[0] = CheckItem::fail(TaskMergeCheckItemName::BaseContained, "behind")
                .commits(before.into_iter().collect())
                .0;
        }
        let mut sizes = Vec::with_capacity(receipt.members.len());
        for member in &mut receipt.members {
            let TaskSubject::Commit { base, head } = &member.subject else {
                return Err(internal());
            };
            member.commits = if method == Squash {
                vec![args.commit.clone()]
            } else {
                let history = repo.commits(base, head).map_err(|_| git_unavailable())?;
                if method == Other
                    && !repo
                        .is_ancestor(head, &args.commit)
                        .map_err(|_| git_unavailable())?
                {
                    Vec::new()
                } else {
                    history
                }
            };
            let diff =
                review_diff(repo.runner, repo.path, base, head).map_err(|_| git_unavailable())?;
            sizes.push(TaskCloseSize {
                files: diff.paths.len() as u64,
                added: diff.added,
                deleted: diff.deleted,
            });
            if method == Other {
                let approved = &mut member.items[2];
                approved.state = TaskMergeCheckItemState::Fail;
                approved.reason = Some("other_content".into());
            }
        }
        receipt.state = TaskMergeReceiptState::Merged;
        receipt.method = Some(method);
        receipt.commit = Some(args.commit.clone());
        Ok(Recorded { receipt, sizes })
    }

    fn policy_target(&self, approval: Option<&TaskMergeReceipt>) -> Result<TaskTarget, TaskFault> {
        let mut target = self.target.clone();
        if let Some(receipt) = approval {
            let branch = receipt.target.as_deref().ok_or_else(internal)?;
            if target.branch != branch {
                return Err(chain::conflict("changed"));
            }
            target.branch = branch.into();
        }
        Ok(target)
    }

    pub(crate) fn record(
        &self,
        store: &Store,
        caller: &Caller,
        mut recorded: Recorded,
        at: Millis,
    ) -> Result<Write, TaskFault> {
        let by = record::actor(caller)?;
        let receipt = &mut recorded.receipt;
        receipt.recorded_by = Some(by.clone());
        receipt.merged_at = Some(timestamp(at));
        let ci = &receipt.items[1];
        let gate = match ci.state {
            TaskMergeCheckItemState::Pass => Some(TaskCloseGateResult::Pass),
            TaskMergeCheckItemState::Fail if ci.evidence.receipt_ids.is_some() => {
                Some(TaskCloseGateResult::Fail)
            }
            TaskMergeCheckItemState::NotRequired => Some(TaskCloseGateResult::None),
            _ => None,
        }
        .map(|result| TaskCloseGate {
            result,
            head: (result != TaskCloseGateResult::None)
                .then(|| receipt.integration_head.clone())
                .flatten(),
            receipt_ids: ci.evidence.receipt_ids.clone().unwrap_or_default(),
        });
        let mut tasks = Vec::with_capacity(self.members.len());
        for ((input, member), size) in self
            .members
            .iter()
            .zip(&mut receipt.members)
            .zip(recorded.sizes)
        {
            let mut task = input.task.clone();
            let accepted = member.items[2..4]
                .iter()
                .all(CheckItem::passes)
                .then(|| member.covered_by.last())
                .flatten()
                .map(|covered| TaskCloseAccepted {
                    by: match covered.kind {
                        TaskMergeMemberCoveredByItemKind::Review => TaskCloseAcceptedBy::Review,
                        TaskMergeMemberCoveredByItemKind::FixVerification => {
                            TaskCloseAcceptedBy::Lead
                        }
                    },
                    receipt_id: covered.receipt_id.clone(),
                });
            let args = TaskCloseArgs {
                task_id: member.task_id.clone(),
                outcome: TaskOutcome::Merged,
                superseded_by: None,
                note: None,
                withdraw: None,
                typed: None,
            };
            let mutation = close::close_with_receipt(
                store,
                caller,
                &mut task,
                &args,
                Some(close::MergeEvidence {
                    gate: gate.clone(),
                    commits: member.commits.clone(),
                    size: Some(size),
                }),
                Some(close::ReceiptClose {
                    id: &receipt.id,
                    commit: receipt.commit.as_deref(),
                    integration_head: receipt.integration_head.as_deref(),
                    accepted,
                }),
                at,
            )?;
            member.close = task.close.clone();
            reviews::summarize_closed(&mut task, &input.judged.policy);
            tasks.push((task, mutation));
        }
        board::follow_execution(
            store,
            tasks.iter_mut().map(|(task, mutation)| (task, mutation)),
            board::ExecutionMove::Closed,
            at,
        )?;
        Ok(Write {
            receipt: recorded.receipt,
            tasks,
        })
    }
}

pub(crate) struct Recorded {
    receipt: TaskMergeReceipt,
    sizes: Vec<TaskCloseSize>,
}

pub(crate) struct Write {
    pub(crate) receipt: TaskMergeReceipt,
    pub(crate) tasks: Vec<(TaskRecord, TaskMutation)>,
}

fn event_data(receipt: &str, head: Option<String>) -> TaskEventData {
    TaskEventData {
        receipt_id: Some(receipt.into()),
        head,
        ..Default::default()
    }
}

pub(crate) fn require_head(expected: &str, actual: Option<&str>) -> Result<(), TaskFault> {
    if actual == Some(expected) {
        return Ok(());
    }
    Err(error(
        TaskErrorCode::StaleHead.into(),
        "The task offers a different head",
        false,
        json!({"expected":expected, "actual":actual}),
    ))
}

fn task_head(subject: &TaskSubject) -> Option<String> {
    match subject {
        TaskSubject::Commit { head, .. } => Some(head.clone()),
        TaskSubject::Report { .. } => None,
    }
}

fn new_receipt(check: TaskMergeCheck) -> TaskMergeReceipt {
    TaskMergeReceipt {
        id: Uuid::now_v7().to_string(),
        project_id: check.project_id,
        state: TaskMergeReceiptState::Approved,
        target: check.target,
        target_before: check.target_head,
        integration_head: check.integration_head,
        items: check.items,
        members: check.members,
        approved_by: None,
        approved_at: None,
        method: None,
        commit: None,
        recorded_by: None,
        merged_at: None,
    }
}

#[cfg(test)]
mod step_tests;
