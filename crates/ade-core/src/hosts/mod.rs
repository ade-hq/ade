//! Git host binding and capability checks for core operations.

use std::collections::HashSet;

use ade_platform::Platform;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};

use crate::{
    tasks::ci_receipts::{
        CiEvidence,
        standing::{CommitReading, RunReading},
    },
    wire::{
        tasks::TaskCiChecks,
        telemetry::{CiHeadline, CiJob, CiRun, CiStatus},
    },
};

mod github;

/// The newest runs of a branch that are listed whatever their workflow.
const LISTED_RUNS: usize = 5;
/// How long a run of an earlier commit still counts for the headline.
const HEADLINE_AGE: TimeDelta = TimeDelta::days(14);

#[cfg(test)]
pub(crate) use github::test_support;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HostKind(&'static str);

pub(crate) struct ProjectBinding {
    kind: HostKind,
    instance_base: String,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Stage A always reads the origin remote")
    )]
    remote: String,
    repository_id: String,
    account_ref: Option<String>,
    web_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    dead_code,
    reason = "Includes operations reserved for later host stages"
)]
pub(crate) enum Operation {
    ListRuns,
    ListJobs,
    ReadCommitChecks,
    WebLink,
    CreateRepository,
    ListChanges,
    CreateChange,
    MergeChange,
    ListIssues,
    CreateIssue,
}

#[derive(Clone, Copy)]
enum Capability {
    Supported,
    Unsupported,
    #[expect(
        dead_code,
        reason = "GitHub Stage A does not negotiate disabled features"
    )]
    Disabled,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostError {
    Unsupported(Operation),
    Disabled(Operation),
    ConnectionRequired,
    #[expect(
        dead_code,
        reason = "The current CLI transport provides no structured denial"
    )]
    InsufficientPermission,
    #[expect(
        dead_code,
        reason = "The current CLI transport provides no structured limit"
    )]
    RateLimited,
    Stale,
    ProviderUnavailable,
}

struct HostRun {
    id: Option<String>,
    /// Opaque: names of workflows change and repeat.
    workflow_id: String,
    /// A repeated run keeps this time, while its start moves.
    created_at: DateTime<Utc>,
    summary: CiRun,
}

pub(crate) struct CommitChecks<'a> {
    pub project_id: &'a str,
    pub head: &'a str,
    pub policy: &'a TaskCiChecks,
    pub at: i64,
    pub cached: &'a [CiEvidence],
}

/// Whose apps are asked about.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    /// The commit itself. A suite opened since then may still get its checks.
    Commit { young_since: i64 },
    /// The tip of the branch it goes to.
    Target,
}

trait HostAdapter: Send + Sync {
    fn kind(&self) -> HostKind;

    fn bind(&self, remote: &str, url: &str) -> Option<ProjectBinding>;

    fn capability(&self, binding: &ProjectBinding, operation: Operation) -> Capability;

    fn connect<'a>(
        &self,
        platform: &'a Platform,
        binding: &ProjectBinding,
    ) -> Result<Box<dyn HostSession + 'a>, HostError>;

    fn run_web_link(&self, _binding: &ProjectBinding, _id: &str) -> Result<String, HostError> {
        Err(HostError::Unsupported(Operation::WebLink))
    }

    /// The page of a check that is no job of a workflow run.
    fn check_web_link(&self, _binding: &ProjectBinding, _id: u64) -> Result<String, HostError> {
        Err(HostError::Unsupported(Operation::WebLink))
    }
}

trait HostSession {
    /// Newest first.
    fn list_runs(&self, binding: &ProjectBinding, branch: &str) -> Result<Vec<HostRun>, HostError>;

    fn list_jobs(&self, _binding: &ProjectBinding, _run_id: &str) -> Result<Vec<CiJob>, HostError> {
        Err(HostError::Unsupported(Operation::ListJobs))
    }

    fn read_commit_checks(
        &self,
        _binding: &ProjectBinding,
        _request: CommitChecks<'_>,
    ) -> Result<CommitReading, HostError> {
        Err(HostError::Unsupported(Operation::ReadCommitChecks))
    }

    /// The runs of a commit that are not finished or wait for a person.
    fn read_commit_runs(
        &self,
        _binding: &ProjectBinding,
        _head: &str,
        _waiting: &[u64],
    ) -> Result<Vec<RunReading>, HostError> {
        Err(HostError::Unsupported(Operation::ReadCommitChecks))
    }

    /// Whether anything reports on a commit whose list of checks is empty.
    fn reports(
        &self,
        _binding: &ProjectBinding,
        _sha: &str,
        _place: Place,
    ) -> Result<bool, HostError> {
        Err(HostError::Unsupported(Operation::ReadCommitChecks))
    }
}

pub(crate) struct Registry {
    adapters: Vec<Box<dyn HostAdapter>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            adapters: vec![Box::new(github::GitHub)],
        }
    }
}

impl Registry {
    pub(crate) fn bind(&self, remote: &str, url: Option<&str>) -> Option<ProjectBinding> {
        let url = url?;
        self.adapters.iter().find_map(|host| host.bind(remote, url))
    }

    fn require(
        &self,
        binding: &ProjectBinding,
        operation: Operation,
    ) -> Result<&dyn HostAdapter, HostError> {
        let host = self
            .adapters
            .iter()
            .find(|host| host.kind() == binding.kind)
            .ok_or(HostError::Unsupported(operation))?;
        match host.capability(binding, operation) {
            Capability::Supported => Ok(host.as_ref()),
            Capability::Unsupported => Err(HostError::Unsupported(operation)),
            Capability::Disabled => Err(HostError::Disabled(operation)),
        }
    }

    pub(crate) fn supports(&self, binding: Option<&ProjectBinding>, operation: Operation) -> bool {
        binding.is_some_and(|binding| self.require(binding, operation).is_ok())
    }

    pub(crate) fn overview(
        &self,
        platform: &Platform,
        binding: &ProjectBinding,
        branches: Vec<&str>,
    ) -> Result<Vec<CiRun>, HostError> {
        let host = self.require(binding, Operation::ListRuns)?;
        if branches.is_empty() {
            return Ok(Vec::new());
        }
        let read_jobs = self.supports(Some(binding), Operation::ListJobs);
        let session = host.connect(platform, binding)?;
        read_overview(session.as_ref(), binding, branches, read_jobs, Utc::now())
    }

    pub(crate) fn read_commit_checks(
        &self,
        platform: &Platform,
        binding: Option<&ProjectBinding>,
        request: CommitChecks<'_>,
    ) -> Result<CommitReading, HostError> {
        let operation = Operation::ReadCommitChecks;
        let binding = binding.ok_or(HostError::Unsupported(operation))?;
        self.require(binding, operation)?
            .connect(platform, binding)?
            .read_commit_checks(binding, request)
    }

    pub(crate) fn read_commit_runs(
        &self,
        platform: &Platform,
        binding: &ProjectBinding,
        head: &str,
        waiting: &[u64],
    ) -> Result<Vec<RunReading>, HostError> {
        self.require(binding, Operation::ReadCommitChecks)?
            .connect(platform, binding)?
            .read_commit_runs(binding, head, waiting)
    }

    pub(crate) fn reports(
        &self,
        platform: &Platform,
        binding: &ProjectBinding,
        sha: &str,
        place: Place,
    ) -> Result<bool, HostError> {
        self.require(binding, Operation::ReadCommitChecks)?
            .connect(platform, binding)?
            .reports(binding, sha, place)
    }

    pub(crate) fn check_web_link(
        &self,
        binding: &ProjectBinding,
        id: u64,
    ) -> Result<String, HostError> {
        self.require(binding, Operation::WebLink)?
            .check_web_link(binding, id)
    }
}

fn read_overview(
    session: &dyn HostSession,
    binding: &ProjectBinding,
    branches: Vec<&str>,
    read_jobs: bool,
    now: DateTime<Utc>,
) -> Result<Vec<CiRun>, HostError> {
    let mut runs = Vec::new();
    for branch in branches {
        let found = session.list_runs(binding, branch)?;
        // The first branch that has runs gives the headline, as its first run.
        runs.extend(branch_runs(found, runs.is_empty(), now));
    }
    if read_jobs
        && let Some(run) = runs.first_mut()
        && let Some(id) = &run.id
    {
        run.summary.jobs = session.list_jobs(binding, id).ok();
    }
    Ok(runs.into_iter().map(|run| run.summary).collect())
}

/// The runs of one branch to show: the latest of each workflow and the newest
/// few, newest first. With `headline`, the run in the worst state among the
/// latest ones comes first and is marked, so the caller reads that run's jobs.
fn branch_runs(mut runs: Vec<HostRun>, headline: bool, now: DateTime<Utc>) -> Vec<HostRun> {
    // One push starts several workflows in the same second, and their run numbers
    // are counted apart: the stable sort keeps the host's order, newest first.
    runs.sort_by_key(|run| std::cmp::Reverse(run.created_at));
    let newest = runs.iter().find(|run| !run.summary.manual).or(runs.first());
    let Some(head) = newest.map(|run| run.summary.head_sha.clone()) else {
        return runs;
    };
    let since = (now - HEADLINE_AGE).to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut workflows = HashSet::new();
    let mut latest = Vec::new();
    for (index, run) in runs.iter_mut().enumerate() {
        let summary = &mut run.summary;
        summary.old = summary.head_sha != head && summary.started_at < since;
        if !summary.manual && workflows.insert(run.workflow_id.clone()) {
            latest.push(index);
        }
    }
    if headline {
        let counted: Vec<_> = latest
            .iter()
            .copied()
            .filter(|&index| !runs[index].summary.old)
            .collect();
        // Without automatic runs the newest manual one stands for the branch.
        let worst = counted
            .iter()
            .copied()
            .min_by_key(|&index| severity(runs[index].summary.status))
            .unwrap_or(0);
        let status = runs[worst].summary.status;
        let same_state = counted
            .iter()
            .filter(|&&index| index != worst && runs[index].summary.status == status)
            .count() as u64;
        runs[worst].summary.headline = Some(CiHeadline { same_state });
    }
    let mut shown: Vec<_> = runs
        .into_iter()
        .enumerate()
        .filter(|(index, _)| *index < LISTED_RUNS || latest.contains(index))
        .map(|(_, run)| run)
        .collect();
    shown.sort_by(|a, b| {
        let (a, b) = (&a.summary, &b.summary);
        b.headline
            .is_some()
            .cmp(&a.headline.is_some())
            .then_with(|| b.started_at.cmp(&a.started_at))
    });
    shown
}

/// Worst first. A run cancelled by its time limit is reported as cancelled.
fn severity(status: CiStatus) -> u8 {
    match status {
        CiStatus::Failed => 0,
        CiStatus::Cancelled => 1,
        CiStatus::Running => 2,
        CiStatus::Queued => 3,
        CiStatus::Passed => 4,
        CiStatus::Skipped | CiStatus::Neutral | CiStatus::Unknown => 5,
    }
}

#[cfg(test)]
mod tests;
