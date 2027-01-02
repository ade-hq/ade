use std::{ffi::OsString, path::Path};

use serde_json::json;
use uuid::Uuid;

use super::{TaskFault, caller_holder, chain, ci_receipts, denied, invalid, not_done, record};
use crate::{
    git::{GitOutput, run_git_read, task_worktree_status},
    ipc::{Caller, error, internal},
    store::{
        Millis, Store, WorktreeRecord,
        tasks::{TaskMutation, TaskRecord, TaskWrite},
    },
    strictness,
    supervisor::Service,
    wire::{common::ErrorCode, control::ControlSet, tasks::*},
};

#[derive(PartialEq, Eq)]
pub(crate) struct Checkout {
    pub(crate) tree: WorktreeRecord,
    pub(crate) policy: TaskPolicy,
    pub(crate) stacked_head: Option<String>,
}

pub(crate) struct ReadyCheckout {
    pub(crate) branch: String,
    report_untracked: Option<u64>,
}

impl Checkout {
    pub(crate) fn load(
        store: &Store,
        task: &TaskRecord,
        override_tree: Option<&str>,
    ) -> Result<Option<Self>, TaskFault> {
        let Some(id) = override_tree.or(task.summary.worktree_id.as_deref()) else {
            return Ok(None);
        };
        let Some(tree) = store
            .worktree(id)
            .map_err(crate::store::dispatch_journal::at!())?
            .filter(|tree| tree.project_id == task.summary.project_id)
        else {
            return Ok(None);
        };
        let policy = strictness::in_force(store, task)?.policy;
        let stacked_head = match &task.summary.stacked_on {
            Some(id) => store
                .task(&TaskRef::Id {
                    task_id: id.clone(),
                })
                .map_err(crate::store::dispatch_journal::at!())?
                .filter(|record| record.summary.state == TaskState::Open)
                .and_then(|record| record.summary.head),
            None => None,
        };
        Ok(Some(Self {
            tree,
            policy,
            stacked_head,
        }))
    }

    pub(crate) fn path(&self, service: &Service) -> Result<&Path, TaskFault> {
        let path = Path::new(&self.tree.path);
        let paths = service.platform.paths.as_ref();
        let canonical = paths.canonicalize(path).map_err(|_| git_unavailable())?;
        let file_id = paths.file_id(path).map_err(|_| git_unavailable())?;
        if self.tree.canonical_path.as_ref() != Some(&canonical)
            || self.tree.file_id.as_ref() != Some(&file_id)
        {
            return Err(git_unavailable());
        }
        Ok(path)
    }

    pub(crate) fn git(&self, service: &Service, args: &[&str]) -> Result<GitOutput, TaskFault> {
        let path = self.path(service)?;
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        run_git_read(&service.git, path, &args).map_err(|_| git_unavailable())
    }

    fn text(&self, service: &Service, args: &[&str]) -> Result<String, TaskFault> {
        self.git(service, args)?
            .checked()
            .map_err(|_| git_unavailable())
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| git_unavailable()))
            .map(|text| text.trim_end().to_owned())
    }

    pub(crate) fn tip(&self, service: &Service) -> Result<String, TaskFault> {
        self.text(service, &["rev-parse", "--verify", "HEAD^{commit}"])
    }

    pub(crate) fn branch(&self, service: &Service) -> Result<String, TaskFault> {
        self.text(service, &["symbolic-ref", "--quiet", "--short", "HEAD"])
    }

    fn target_ref(&self, service: &Service) -> Result<String, TaskFault> {
        let target = &self.policy.target;
        if let Some(remote) = &target.remote {
            let tracking = format!("refs/remotes/{remote}/{}", target.branch);
            let output = self.git(service, &["rev-parse", "--verify", &tracking])?;
            if output.exit_code() == Some(0) {
                return Ok(tracking);
            }
        }
        Ok(format!("refs/heads/{}", target.branch))
    }

    pub(crate) fn base(&self, service: &Service, head: &str) -> Result<String, TaskFault> {
        if let Some(stacked) = &self.stacked_head
            && self
                .git(service, &["merge-base", "--is-ancestor", stacked, head])?
                .exit_code()
                == Some(0)
        {
            return Ok(stacked.clone());
        }
        let target = self.target_ref(service)?;
        self.text(service, &["merge-base", head, &target])
    }

    pub(crate) fn ready(
        &self,
        service: &Service,
        expected: Option<&str>,
        has_report: bool,
        worker_handin: bool,
    ) -> Result<ReadyCheckout, TaskFault> {
        if expected.is_some() && self.tree.location == crate::wire::worktrees::Location::Main {
            return Err(task_worktree_required());
        }
        let actual = self.tip(service)?;
        if let Some(expected) = expected {
            check_tip(expected, &actual)?;
        } else if !has_report || self.base(service, &actual)? != actual {
            return Err(invalid(
                "/args/head",
                "Provide the commit for work that changed the branch",
            ));
        }
        let branch = self.branch(service)?;
        let (modified, untracked) = task_worktree_status(&service.git, Path::new(&self.tree.path))
            .map_err(|_| git_unavailable())?;
        let count = modified + if expected.is_some() { untracked } else { 0 };
        if count != 0 {
            return Err(error(
                TaskErrorCode::WorktreeDirty.into(),
                "The worktree has unsaved changes",
                false,
                json!({"count": count}),
            ));
        }
        if worker_handin && let Some(head) = expected {
            if self.policy.handin.pushed {
                let remote = self
                    .policy
                    .target
                    .remote
                    .as_deref()
                    .ok_or_else(|| chain::conflict("not_pushed"))?;
                let reference = format!("refs/heads/{branch}");
                let output = self.text(
                    service,
                    &[
                        "-c",
                        "protocol.ext.allow=never",
                        "ls-remote",
                        "--refs",
                        "--",
                        remote,
                        &reference,
                    ],
                )?;
                if !output
                    .lines()
                    .any(|line| line.split_once('\t') == Some((head, reference.as_str())))
                {
                    return Err(chain::conflict("not_pushed"));
                }
            }
            if self.policy.handin.ci != TaskCiChecks::None {
                handin_ci(service, &self.tree.project_id, head)?;
            }
        }
        Ok(ReadyCheckout {
            branch,
            report_untracked: expected.is_none().then_some(untracked),
        })
    }
}

fn handin_ci(service: &Service, project_id: &str, head: &str) -> Result<(), TaskFault> {
    let ci = ci_receipts::read_fresh(service, project_id, head, TaskWaitForChecks::Handin);
    match ci.state {
        TaskCiState::None | TaskCiState::Passed => Ok(()),
        TaskCiState::Unavailable => Err(error(
            ErrorCode::Unavailable,
            "GitHub could not provide the hand-in checks",
            true,
            json!({"dependency":"github"}),
        )),
        state => Err(error(
            ErrorCode::Conflict,
            "The required hand-in checks have not passed",
            false,
            json!({
                "reason":"handin_checks",
                "state":state,
                "refused":ci.final_receipt().and_then(|receipt| receipt.refused),
            }),
        )),
    }
}

pub(crate) fn git_unavailable() -> TaskFault {
    error(
        ErrorCode::Unavailable,
        "Git could not read the task checkout",
        true,
        json!({"dependency":"git"}),
    )
}

pub(crate) fn task_worktree_required() -> TaskFault {
    error(
        ErrorCode::Conflict,
        "A commit hand-in requires a task worktree. The project's main checkout cannot be used.",
        false,
        json!({"reason": "task_worktree_required"}),
    )
}

pub(crate) fn check_tip(expected: &str, actual: &str) -> Result<(), TaskFault> {
    if expected == actual {
        return Ok(());
    }
    Err(error(
        TaskErrorCode::StaleHead.into(),
        "The task head differs from the branch tip",
        false,
        json!({"expected": expected, "actual": actual}),
    ))
}

pub(crate) fn report_subject(
    store: &Store,
    task: &TaskRecord,
) -> Result<Option<TaskSubject>, TaskFault> {
    if let Some(id) = &task.summary.report_id {
        let (_, report) = store
            .task_report(id)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(internal)?;
        Ok(Some(TaskSubject::Report {
            report_id: id.clone(),
            sha256: report.report.sha256,
        }))
    } else {
        Err(error(
            TaskErrorCode::StaleHead.into(),
            "The task has no subject to review",
            false,
            json!({"expected":null,"actual":null}),
        ))
    }
}

pub(super) fn report_ref(text: &str) -> Result<TaskReportRef, TaskFault> {
    if text.len() > 256 * 1024 {
        return Err(invalid("/args/report", "Keep the report within 256 KiB"));
    }
    Ok(TaskReportRef {
        report_id: Uuid::now_v7().to_string(),
        bytes: text.len() as u64,
        sha256: crate::homes::hashing::sha256_hex(text.as_bytes()),
        kept: true,
    })
}

pub(crate) fn holder<'a>(
    caller: &Caller,
    task: &TaskRecord,
    list: &'a [TaskAssignment],
) -> Result<&'a TaskAssignment, TaskFault> {
    if matches!(caller.seat(), Some(ControlSet::Duty | ControlSet::Agent)) {
        return Err(denied(caller, "task.return", "not_in_set"));
    }
    record::require_open(task)?;
    let current = task
        .summary
        .holder
        .as_ref()
        .ok_or_else(|| chain::not_holder(task))?;
    if caller_holder(caller).is_some_and(|holder| holder != current.holder) {
        return Err(chain::not_holder(task));
    }
    list.iter()
        .find(|assignment| assignment.id == current.assignment_id)
        .ok_or_else(internal)
}

pub(crate) fn return_task(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    args: &TaskReturnArgs,
    checkout: Option<ReadyCheckout>,
    at: Millis,
) -> Result<(TaskMutation, String), TaskFault> {
    let list = chain::assignments(store, task)?;
    let assignment = holder(caller, task, &list)?;
    let report = args.report.as_deref().map(report_ref).transpose()?;
    if args.result == TaskReturnResult::Ready && assignment.purpose != TaskPurpose::Review {
        if args.head.is_none() && report.is_none() {
            return Err(invalid(
                "/args/report",
                "A ready return without a commit requires a report",
            ));
        }
        task.summary.head.clone_from(&args.head);
        task.summary.report_id = if args.head.is_none() {
            report.as_ref().map(|report| report.report_id.clone())
        } else {
            None
        };
        if let Some(checkout) = &checkout {
            task.summary.branch = Some(checkout.branch.clone());
        }
    } else if args.head.is_some() {
        return Err(invalid(
            "/args/head",
            "A commit is only offered by a ready hand-in",
        ));
    }
    let left_out = args.not_done.as_deref();
    if args.result == TaskReturnResult::Ready {
        not_done::settle(task, assignment, left_out, at);
    }
    let mut mutation = TaskMutation::default();
    if let Some((report, text)) = report.as_ref().zip(args.report.as_ref()) {
        mutation
            .writes
            .push(TaskWrite::Report(report.clone(), text.clone()));
    }
    let id = assignment.id.clone();
    let mut end = chain::end(TaskAssignmentEndReason::Returned, at);
    end.result = Some(args.result);
    end.summary = Some(args.summary.clone());
    end.report = report;
    end.head.clone_from(&args.head);
    mutation.writes.push(TaskWrite::End(id.clone(), end));
    chain::event(
        task,
        &mut mutation,
        TaskEventKind::Returned,
        record::actor(caller)?,
        at,
        TaskEventData {
            assignment_id: Some(id.clone()),
            head: args.head.clone(),
            ..Default::default()
        },
    );
    let result = match args.result {
        TaskReturnResult::Ready => "ready",
        TaskReturnResult::Blocked => "blocked",
        TaskReturnResult::Declined => "declined",
    };
    let mut text = format!(
        "{}{}: {}",
        not_done::lines(left_out),
        task.summary.key,
        args.summary
    );
    if let Some(count) = checkout.and_then(|checkout| checkout.report_untracked) {
        use std::fmt::Write as _;
        let _ = write!(text, "\nUntracked files in the worktree: {count}.");
    }
    chain::notice(
        &mut mutation,
        chain::dispatcher(&list, assignment),
        TaskNoticeEvent::HandIn,
        &id,
        Some(result),
        text,
    );
    let parent = assignment
        .parent_id
        .as_ref()
        .and_then(|id| list.iter().find(|assignment| &assignment.id == id));
    chain::project_holder(task, parent, chain::working(store, parent)?);
    Ok((mutation, id))
}

pub(crate) fn check_subject(
    task: &TaskRecord,
    subject: Option<&TaskSubject>,
) -> Result<(), TaskFault> {
    match subject {
        Some(TaskSubject::Commit { head, .. }) if task.summary.head.as_ref() != Some(head) => {
            Err(chain::conflict("changed"))
        }
        Some(TaskSubject::Report { report_id, .. })
            if task.summary.report_id.as_ref() != Some(report_id) =>
        {
            Err(chain::conflict("changed"))
        }
        _ => Ok(()),
    }
}
