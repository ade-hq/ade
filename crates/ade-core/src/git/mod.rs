//! Supervised Git and the worktree registry (core-ipc.md §4.4).

mod branch_steps;
mod changes;
mod cleanup;
mod commits;
mod create;
mod holders;
mod merge;
mod operation;
mod porcelain;
pub(crate) mod project_branches;
mod queue;
mod recovery;
mod registry;
mod remove;
mod review;
mod runner;
mod task_diff;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use ade_platform::{CanonicalPath, FileId, PlatformError};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::store::{Store, StoreError};
use crate::wire::common::{Error, Timestamp};
use crate::wire::events::SubscriptionData;
use crate::wire::worktrees::Lock;

pub(crate) use branch_steps::forget_gone;
pub(crate) use changes::worktree_changes;
pub(crate) use cleanup::{Watch, cleanup_pass, cleanup_plan_with, record_close};
pub use cleanup::{cleanup_log, cleanup_plan, pin_worktree};
pub(crate) use commits::worktree_commits;
pub use create::create_worktree;
pub(crate) use create::create_worktree_with_approval;
pub use holders::project_holders;
pub(crate) use merge::{MergeRead, fetched_ref, has_workflow, resolve};
pub(crate) use operation::CREATE_PROJECT_OPERATION;
pub use porcelain::read_git_worktrees;
pub use queue::{RepositoryQueue, RepositoryTurn};
pub use recovery::{recover_worktrees_at_startup, settle_git_step};
pub(crate) use registry::{
    follow_main_folders, is_recorded_repository, listed_path, verify_identity_with,
};
pub use registry::{
    list_worktrees, probe_registration, read_worktrees, reconcile_project, verify_identity,
};
pub use remove::remove_worktree;
pub(crate) use remove::remove_worktree_with_approval;
pub(crate) use review::{
    ProjectedTree, ReviewManifest, commit_tree, review_diff, review_manifest, transplant_tree,
};
pub(crate) use runner::{
    CommandResult, ComparisonReads, IsolatedReads, read_isolated, redact_url_userinfo,
    run_git_read_bounded, sandbox_git,
};
pub use runner::{GitOutput, GitRunner, refresh_git, run_git_read};
pub(crate) use task_diff::Comparison;

/// One record from Git's NUL-delimited worktree list (§4.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PorcelainWorktree {
    pub path: Vec<u8>,
    pub bare: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub locked: Option<Lock>,
    pub prunable: Option<String>,
}

/// The repository shape found by the registration probe (§4.3 step 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationProbe {
    NoRepository,
    Bare,
    LinkedWorktree {
        toplevel: CanonicalPath,
    },
    Ok {
        toplevel: CanonicalPath,
        git_dir: CanonicalPath,
        common_dir: CanonicalPath,
    },
}

/// Ask the PTY manager to recheck its survivor flags (§4.5.10).
pub type RecheckGenerations<'a> = dyn Fn(&[(String, u64)]) -> Result<(), Error> + Send + Sync + 'a;

/// Core services used by the worktree handlers (§4.4). The publisher is called
/// after the relevant store transaction commits.
pub struct GitContext<'a> {
    pub runner: &'a GitRunner,
    pub store: &'a Mutex<Store>,
    pub queue: &'a RepositoryQueue,
    pub projects_root: &'a CanonicalPath,
    pub publish: &'a (dyn Fn(SubscriptionData) + Send + Sync),
    pub core_instance: &'a str,
    pub recheck_generations: &'a RecheckGenerations<'a>,
}

/// The registered paths matched. Different file IDs require re-verification
/// during reconciliation and cause a refusal before removal (§4.1, §4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryIdentity {
    Unchanged,
    ChangedFileIds {
        worktree: FileId,
        common_dir: FileId,
    },
}

impl GitContext<'_> {
    fn store(&self) -> Result<MutexGuard<'_, Store>, Error> {
        self.store.lock().map_err(|_| internal())
    }
}

pub(crate) type ReadGit<'a> = dyn Fn(&Path, &[&str]) -> Result<GitOutput, Error> + 'a;

pub(crate) fn git(runner: &GitRunner, cwd: &Path, args: &[&str]) -> Result<GitOutput, Error> {
    let args = args
        .iter()
        .map(std::ffi::OsString::from)
        .collect::<Vec<_>>();
    run_git_read(runner, cwd, &args)
}

fn error(code: &str, message: &str, details: Value) -> Error {
    Error {
        code: code.into(),
        message: message.into(),
        retryable: matches!(
            code,
            "timeout" | "op_in_progress" | "interrupted" | "unavailable"
        ),
        admitted: false,
        details: details.as_object().cloned().unwrap_or_default(),
    }
}

fn internal() -> Error {
    error(
        "internal",
        "Git service failed",
        json!({"incident": Uuid::now_v7().to_string()}),
    )
}

fn store_error(_: StoreError) -> Error {
    error(
        "store_unavailable",
        "The registry is unavailable",
        json!({"state": "unavailable"}),
    )
}

fn platform_error(failure: PlatformError) -> Error {
    match failure {
        PlatformError::PathTooLong { len, max } => error(
            "path_too_long",
            "Path is too long",
            json!({"len": len, "max": max}),
        ),
        PlatformError::UnsupportedPath { reason } => error(
            "path_unsupported",
            "Path is unsupported",
            json!({"reason": reason.wire_reason()}),
        ),
        other => error(
            "os_error",
            "Git path operation failed",
            json!({
                "platform_code": other.code(), "op": "git",
            }),
        ),
    }
}

fn now() -> i64 {
    Utc::now().timestamp_millis()
}

fn timestamp(millis: i64) -> Timestamp {
    DateTime::from_timestamp_millis(millis)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn task_worktree_status(runner: &GitRunner, path: &Path) -> Result<(u64, u64), Error> {
    let status = porcelain::status(
        runner,
        path,
        &["--untracked-files=all", "--", ".", ":(top,exclude).adehq"],
    )?;
    Ok((status.modified, status.untracked.len() as u64))
}
