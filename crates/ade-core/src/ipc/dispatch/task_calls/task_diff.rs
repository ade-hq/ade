//! A read never holds the journal mutex while waiting for a repository or Git.
use std::sync::Mutex;

use super::{Caller, Fault, Service, Store, TaskFault, chain, internal, returns, tasks};
use crate::{
    git::{Comparison, ComparisonReads, MergeRead, RepositoryTurn},
    store::ProjectRecord,
    tasks::returns::{Checkout, git_unavailable},
    wire::{
        projects::ProjectState,
        tasks::{DIFF_OP, TaskDiffArgs, TaskDiffResult},
        worktrees::{Location, State},
    },
};

// Repository turns serialize each project. Also bound competing reads across
// projects and connections before waiting for a repository turn.
const MAX_READS: usize = 4;
static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_READS);

/// `worktree.changes` and `worktree.commits` run the same Git processes on the same disk.
pub(in crate::ipc::dispatch) fn reading_permit()
-> Result<tokio::sync::SemaphorePermit<'static>, TaskFault> {
    READS
        .try_acquire()
        .map_err(|_| Fault::TooManyRequests(MAX_READS as u64).into_error())
}

#[derive(PartialEq, Eq)]
pub(super) struct Input {
    project: ProjectRecord,
    task_id: String,
    event: Option<u64>,
    checkout: Checkout,
    stacked_on: Option<String>,
    branch: String,
    head: String,
}

impl Input {
    pub(super) fn load(
        store: &Store,
        caller: &Caller,
        args: &TaskDiffArgs,
    ) -> Result<Self, TaskFault> {
        let project = tasks::project(store, caller, DIFF_OP, &args.project_id)?;
        let task = chain::find(store, caller, DIFF_OP, &args.task_id)?;
        if task.summary.project_id != project.id {
            return Err(tasks::denied(caller, DIFF_OP, "outside_scope"));
        }
        let head = task
            .summary
            .head
            .as_ref()
            .ok_or_else(|| chain::conflict("other_report"))?;
        returns::check_tip(&args.head, head)?;
        if let Some(parent) = &task.summary.stacked_on {
            let stacked = chain::find(store, caller, DIFF_OP, parent)?;
            if stacked.summary.project_id != project.id || parent == &task.summary.id {
                return Err(chain::conflict("changed"));
            }
        }
        let checkout = Checkout::load(store, &task, None)?.ok_or_else(git_unavailable)?;
        let branch = task.summary.branch.ok_or_else(git_unavailable)?;
        if project.state != ProjectState::Ok
            || checkout.tree.state != State::Ready
            || checkout.tree.location == Location::Main
            || checkout.tree.branch.as_ref() != Some(&branch)
        {
            return Err(chain::conflict("other_worktree"));
        }
        Ok(Self {
            project,
            event: store
                .latest_task_event(&task.summary.id)
                .map_err(|_| internal())?
                .map(|event| event.n),
            task_id: task.summary.id,
            checkout,
            stacked_on: task.summary.stacked_on,
            branch,
            head: head.clone(),
        })
    }

    pub(super) fn reserve<'a>(
        &self,
        service: &'a Service,
    ) -> Result<(tokio::sync::SemaphorePermit<'static>, RepositoryTurn<'a>), TaskFault> {
        let permit = reading_permit()?;
        let turn = service
            .repositories
            .enter(&self.project.common_dir)
            .map_err(|_| git_unavailable())?;
        Ok((permit, turn))
    }

    pub(super) fn verify(&self, service: &Service, base: &str) -> Result<(), TaskFault> {
        let _reads = ComparisonReads::enter();
        let comparison = self.observe(service, base)?;
        if self.checkout.stacked_head.as_deref() != Some(base) {
            // The regular comparison displays one merge base. An anchored
            // write requires a unique one when the target supplies the base.
            let repo = MergeRead {
                runner: &service.git,
                path: self.checkout.path(service)?,
            };
            let target = &self.checkout.policy.target;
            let resolve = |name: &str| repo.resolve(name).map_err(|_| git_unavailable());
            let tracking = match &target.remote {
                Some(remote) => resolve(&format!("refs/remotes/{remote}/{}", target.branch))?,
                None => None,
            };
            let tip = match tracking {
                Some(tip) => tip,
                None => resolve(&format!("refs/heads/{}", target.branch))?
                    .ok_or_else(git_unavailable)?,
            };
            let output = self
                .checkout
                .git(service, &["merge-base", "--all", &comparison.head, &tip])?
                .checked()
                .map_err(|_| git_unavailable())?;
            if !output
                .split(|byte| byte.is_ascii_whitespace())
                .filter(|part| !part.is_empty())
                .eq([base.as_bytes()])
            {
                return Err(chain::conflict("changed"));
            }
        }
        if comparison != self.observe(service, base)? {
            return Err(chain::conflict("changed"));
        }
        Ok(())
    }

    fn observe(&self, service: &Service, base: &str) -> Result<Comparison, TaskFault> {
        self.checkout.path(service)?;
        let comparison = Comparison::observe(
            &service.git,
            &self.project,
            &self.checkout.tree,
            &self.branch,
            &self.checkout.policy.target,
            self.checkout.stacked_head.as_deref(),
        )
        .map_err(|_| git_unavailable())?;
        returns::check_tip(&self.head, &comparison.head)?;
        if comparison.base != base {
            return Err(chain::conflict("changed"));
        }
        Ok(comparison)
    }
}

pub(super) fn read(
    service: &Service,
    shared: &Mutex<Store>,
    caller: &Caller,
    args: &TaskDiffArgs,
) -> Result<TaskDiffResult, TaskFault> {
    let load = || Input::load(&shared.lock().expect("store poisoned"), caller, args);
    let input = load()?;
    let (_permit, _turn) = input.reserve(service)?;
    if input != load()? {
        return Err(chain::conflict("changed"));
    }
    let reads = ComparisonReads::enter();
    let comparison = input.observe(service, &args.base)?;
    let (files, truncated) = comparison
        .files(&reads, &service.git, &input.project)
        .map_err(|_| git_unavailable())?;
    if comparison != input.observe(service, &args.base)? || input != load()? {
        return Err(chain::conflict("changed"));
    }
    Ok(TaskDiffResult {
        task_id: input.task_id,
        project_id: input.project.id,
        base: comparison.base,
        head: comparison.head,
        files,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        ipc::{Features, grants, owner_principal},
        wire::{
            common::{AuthScheme, Principal, PrincipalKind},
            tasks::DIFF_OP,
        },
    };

    #[test]
    fn phone_grant_requires_negotiation_and_preserves_mail_restrictions() {
        let phone = Principal {
            kind: PrincipalKind::Phone,
            ..owner_principal(AuthScheme::PhoneSession)
        };
        let operations = |tasks, task_diff| {
            let features = Features {
                agents: true,
                tasks,
                task_diff,
                ..Features::default()
            };
            grants(&phone, features)
                .into_iter()
                .flat_map(|grant| grant.ops)
                .collect::<Vec<_>>()
        };
        assert!(!operations(true, false).iter().any(|op| op == DIFF_OP));
        assert!(!operations(false, true).iter().any(|op| op == DIFF_OP));
        let mut negotiated = operations(true, true);
        assert_eq!(negotiated.iter().filter(|op| *op == DIFF_OP).count(), 1);
        negotiated.retain(|op| op != DIFF_OP);
        assert_eq!(negotiated, operations(true, false));
        assert!(!negotiated.iter().any(|op| op == "mail.inbox"));
    }
}
