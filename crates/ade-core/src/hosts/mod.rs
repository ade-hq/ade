//! Git host binding and capability checks for core operations.

use ade_platform::Platform;

use crate::{
    tasks::ci_receipts::CiEvidence,
    wire::{
        tasks::TaskCiChecks,
        telemetry::{CiJob, CiRun},
    },
};

mod github;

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
    summary: CiRun,
}

pub(crate) struct CommitChecks<'a> {
    pub project_id: &'a str,
    pub head: &'a str,
    pub policy: &'a TaskCiChecks,
    pub at: i64,
    pub cached: &'a [CiEvidence],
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
}

trait HostSession {
    fn list_runs(&self, binding: &ProjectBinding, branch: &str) -> Result<Vec<HostRun>, HostError>;

    fn list_jobs(&self, _binding: &ProjectBinding, _run_id: &str) -> Result<Vec<CiJob>, HostError> {
        Err(HostError::Unsupported(Operation::ListJobs))
    }

    fn read_commit_checks(
        &self,
        _binding: &ProjectBinding,
        _request: CommitChecks<'_>,
    ) -> Result<Vec<CiEvidence>, HostError> {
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
        read_overview(session.as_ref(), binding, branches, read_jobs)
    }

    pub(crate) fn read_commit_checks(
        &self,
        platform: &Platform,
        binding: Option<&ProjectBinding>,
        request: CommitChecks<'_>,
    ) -> Result<Vec<CiEvidence>, HostError> {
        let operation = Operation::ReadCommitChecks;
        let binding = binding.ok_or(HostError::Unsupported(operation))?;
        self.require(binding, operation)?
            .connect(platform, binding)?
            .read_commit_checks(binding, request)
    }
}

fn read_overview(
    session: &dyn HostSession,
    binding: &ProjectBinding,
    branches: Vec<&str>,
    read_jobs: bool,
) -> Result<Vec<CiRun>, HostError> {
    let mut runs = Vec::new();
    for branch in branches {
        runs.extend(session.list_runs(binding, branch)?);
    }
    if read_jobs
        && let Some(run) = runs.first_mut()
        && let Some(id) = &run.id
    {
        run.summary.jobs = session.list_jobs(binding, id).ok();
    }
    Ok(runs.into_iter().map(|run| run.summary).collect())
}

#[cfg(test)]
mod tests;
