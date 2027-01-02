//! GitHub.com remote recognition, CLI connection and CI overview.

use std::{
    ffi::OsStr,
    fmt::Display,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use ade_platform::{Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, Signal};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    tasks::ci_receipts::standing::{CommitReading, RunReading},
    wire::telemetry::{CiJob, CiRun, CiStatus},
};

use super::{
    Capability, CommitChecks, HostAdapter, HostError, HostKind, HostRun, HostSession, Operation,
    Place, ProjectBinding,
};

mod checks;

const INSTANCE: &str = "https://github.com";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
/// Keeps the shape of GitHub's answer and only the fields of `WorkflowRun`.
const RUNS_FILTER: &str = "{workflow_runs: [.workflow_runs[] | {id, workflow_id, run_number, \
    name, event, head_branch, head_sha, status, conclusion, created_at, run_started_at, \
    updated_at, repository: {id: .repository.id}, head_repository: {id: .head_repository.id}}]}";

pub(super) struct GitHub;

impl GitHub {
    fn binding(self, remote: &str, repository: &str) -> ProjectBinding {
        ProjectBinding {
            kind: self.kind(),
            instance_base: INSTANCE.into(),
            remote: remote.into(),
            repository_id: repository.into(),
            account_ref: None,
            web_url: format!("{INSTANCE}/{repository}"),
        }
    }
}

impl HostAdapter for GitHub {
    fn kind(&self) -> HostKind {
        HostKind("github")
    }

    fn bind(&self, remote: &str, url: &str) -> Option<ProjectBinding> {
        Some(Self.binding(remote, github_repo(url)?))
    }

    fn capability(&self, _binding: &ProjectBinding, operation: Operation) -> Capability {
        match operation {
            Operation::ListRuns
            | Operation::ListJobs
            | Operation::ReadCommitChecks
            | Operation::WebLink => Capability::Supported,
            Operation::CreateRepository
            | Operation::ListChanges
            | Operation::CreateChange
            | Operation::MergeChange
            | Operation::ListIssues
            | Operation::CreateIssue => Capability::Unsupported,
        }
    }

    fn connect<'a>(
        &self,
        platform: &'a Platform,
        binding: &ProjectBinding,
    ) -> Result<Box<dyn HostSession + 'a>, HostError> {
        // The CLI account is scoped to github.com. Explicit accounts need a later connection flow.
        if binding.instance_base != INSTANCE {
            return Err(HostError::ProviderUnavailable);
        }
        if binding.account_ref.is_some() {
            return Err(HostError::ConnectionRequired);
        }
        Ok(Box::new(Gh::connect(platform)?))
    }

    fn run_web_link(&self, binding: &ProjectBinding, id: &str) -> Result<String, HostError> {
        Ok(format!("{}/actions/runs/{id}", binding.web_url))
    }

    fn check_web_link(&self, binding: &ProjectBinding, id: u64) -> Result<String, HostError> {
        Ok(format!("{}/runs/{id}", binding.web_url))
    }
}

impl HostSession for Gh<'_> {
    fn list_runs(&self, binding: &ProjectBinding, branch: &str) -> Result<Vec<HostRun>, HostError> {
        let endpoint = format!("repos/{}/actions/runs", binding.repository_id);
        let filter = format!("branch={branch}");
        let response = self
            .read(&[
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                &endpoint,
                "-H",
                "X-GitHub-Api-Version: 2022-11-28",
                "-f",
                &filter,
                "-F",
                "per_page=30",
                "--jq",
                RUNS_FILTER,
            ])
            .ok_or(HostError::ProviderUnavailable)?;
        map_runs(&response, branch).map_err(|_| HostError::ProviderUnavailable)
    }

    fn list_jobs(&self, binding: &ProjectBinding, run_id: &str) -> Result<Vec<CiJob>, HostError> {
        read_jobs(self, &binding.repository_id, run_id)
    }

    fn read_commit_checks(
        &self,
        binding: &ProjectBinding,
        request: CommitChecks<'_>,
    ) -> Result<CommitReading, HostError> {
        checks::read(self, binding, request)
    }

    fn read_commit_runs(
        &self,
        binding: &ProjectBinding,
        head: &str,
        waiting: &[u64],
    ) -> Result<Vec<RunReading>, HostError> {
        checks::read_runs(self, binding, head, waiting)
    }

    fn reports(
        &self,
        binding: &ProjectBinding,
        sha: &str,
        place: Place,
    ) -> Result<bool, HostError> {
        checks::reports(self, binding, sha, place)
    }
}

fn github_repo(remote: &str) -> Option<&str> {
    let path = if let Some((scheme, address)) = remote.split_once("://") {
        let (authority, path) = address.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let valid_host = host.eq_ignore_ascii_case("github.com")
            || (scheme == "ssh" && host.eq_ignore_ascii_case("ssh.github.com:443"));
        (matches!(scheme, "https" | "ssh" | "git" | "http") && valid_host).then_some(path)?
    } else {
        let (authority, path) = remote.split_once(':')?;
        authority
            .rsplit('@')
            .next()?
            .eq_ignore_ascii_case("github.com")
            .then_some(path)?
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    (valid(owner) && valid(name)).then_some(path)
}

pub(crate) struct Gh<'a> {
    platform: &'a Platform,
    program: PathBuf,
    env: Environment,
    token: String,
}

impl<'a> Gh<'a> {
    pub(crate) fn connect(platform: &'a Platform) -> Result<Self, HostError> {
        let mut env = platform
            .shells
            .base_environment(false)
            .map_err(|_| HostError::ProviderUnavailable)?
            .env;
        let program = platform
            .shells
            .resolve_program(OsStr::new("gh"), &env)
            .map_err(|_| HostError::ConnectionRequired)?;
        env.remove(OsStr::new("GH_DEBUG"));
        env.remove(OsStr::new("DEBUG"));
        env.remove(OsStr::new("GH_FORCE_TTY"));
        env.set("GH_PROMPT_DISABLED", "1");
        env.set("GH_NO_UPDATE_NOTIFIER", "1");
        env.set("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1");
        let token = gh(
            platform,
            &program,
            env.clone(),
            &["auth", "token", "--hostname", "github.com"],
            4096,
        )
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(HostError::ConnectionRequired)?;
        let token = token.trim();
        if token.is_empty() {
            return Err(HostError::ConnectionRequired);
        }
        env.set("GH_TOKEN", token);
        Ok(Self {
            platform,
            program,
            env,
            token: token.to_owned(),
        })
    }

    fn read(&self, args: &[&str]) -> Option<Vec<u8>> {
        gh(
            self.platform,
            &self.program,
            self.env.clone(),
            args,
            MAX_RESPONSE_BYTES,
        )
    }

    fn api<T: DeserializeOwned>(&self, endpoint: &str, flags: &[&str]) -> Result<T, HostError> {
        let mut args = vec![
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
        ];
        args.extend_from_slice(flags);
        args.push(endpoint);
        let bytes = gh(
            self.platform,
            &self.program,
            self.env.clone(),
            &args,
            8 * MAX_RESPONSE_BYTES,
        )
        .ok_or(HostError::ProviderUnavailable)?;
        if bytes
            .windows(self.token.len())
            .any(|bytes| bytes == self.token.as_bytes())
        {
            return Err(HostError::ProviderUnavailable);
        }
        serde_json::from_slice(&bytes).map_err(|_| HostError::ProviderUnavailable)
    }
}

fn gh(
    platform: &Platform,
    program: &Path,
    env: Environment,
    args: &[&str],
    limit: u64,
) -> Option<Vec<u8>> {
    let _spent = crate::meter::Spent::on(crate::meter::Part::GitHub);
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut child = platform
        .processes
        .spawn_piped(
            &LaunchSpec {
                program: program.to_owned(),
                args: args.iter().map(|arg| (*arg).into()).collect(),
                cwd: platform.paths.home().to_owned(),
                env,
                tag: format!("github:{}", uuid::Uuid::now_v7()),
                sandbox: None,
            },
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    let result = (|| {
        let stdout = child.stdout.take()?;
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("ade-gh-stdout".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let read = stdout.take(limit + 1).read_to_end(&mut bytes);
                let _ = send.send(
                    read.ok()
                        .filter(|size| *size as u64 <= limit)
                        .map(|_| bytes),
                );
            })
            .ok()?;
        let remaining = || deadline.saturating_duration_since(Instant::now());
        if !matches!(
            child.tree.wait(remaining()).ok()?,
            Some(ExitStatus::UnixCode { code: 0 } | ExitStatus::WindowsCode { code: 0 })
        ) {
            return None;
        }
        receive.recv_timeout(remaining()).ok()?
    })();
    if result.is_none() {
        let _ = child.tree.stop(Signal::Terminate, Duration::from_secs(1));
    }
    result
}

#[derive(Deserialize)]
struct Response {
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    id: Option<u64>,
    workflow_id: Option<u64>,
    run_number: u64,
    name: String,
    event: Option<String>,
    head_branch: Option<String>,
    head_sha: String,
    status: String,
    conclusion: Option<String>,
    created_at: String,
    run_started_at: Option<String>,
    updated_at: String,
    repository: Option<Repository>,
    head_repository: Option<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    id: Option<u64>,
}

impl WorkflowRun {
    /// GitHub's branch filter also returns pull requests from a fork's branch
    /// of the same name. A deleted fork has no head repository.
    fn is_from_fork(&self) -> bool {
        let id = |repository: &Option<Repository>| repository.as_ref()?.id;
        id(&self.repository).is_some_and(|own| id(&self.head_repository) != Some(own))
    }
}

fn ci_status(status: &str, conclusion: Option<&str>) -> CiStatus {
    match (status, conclusion) {
        ("in_progress", _) => CiStatus::Running,
        ("queued" | "requested" | "pending" | "waiting", _) => CiStatus::Queued,
        ("completed", Some("success")) => CiStatus::Passed,
        (
            "completed",
            Some("failure" | "timed_out" | "action_required" | "startup_failure" | "stale"),
        ) => CiStatus::Failed,
        ("completed", Some("skipped")) => CiStatus::Skipped,
        ("completed", Some("cancelled")) => CiStatus::Cancelled,
        ("completed", Some("neutral")) => CiStatus::Neutral,
        _ => CiStatus::Unknown,
    }
}

fn map_runs(bytes: &[u8], branch: &str) -> Result<Vec<HostRun>, serde_json::Error> {
    let response: Response = serde_json::from_slice(bytes)?;
    Ok(response
        .workflow_runs
        .into_iter()
        .filter(|run| run.head_branch.as_deref() == Some(branch) && !run.is_from_fork())
        .filter_map(|run| {
            let status = ci_status(&run.status, run.conclusion.as_deref());
            let started = DateTime::parse_from_rfc3339(
                run.run_started_at.as_deref().unwrap_or(&run.created_at),
            )
            .ok()?;
            let duration_seconds = if run.status == "completed" {
                DateTime::parse_from_rfc3339(&run.updated_at)
                    .ok()
                    .and_then(|updated| u64::try_from((updated - started).num_seconds()).ok())
            } else {
                None
            };
            Some(HostRun {
                id: run.id.map(|id| id.to_string()),
                workflow_id: run
                    .workflow_id
                    .map_or_else(|| run.name.clone(), |id| id.to_string()),
                created_at: DateTime::parse_from_rfc3339(&run.created_at).ok()?.to_utc(),
                summary: CiRun {
                    number: run.run_number,
                    workflow: run.name,
                    branch: branch.to_owned(),
                    head_sha: run.head_sha,
                    status,
                    started_at: started.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true),
                    duration_seconds,
                    manual: run.event.as_deref() == Some("workflow_dispatch"),
                    old: false,
                    headline: None,
                    jobs: None,
                },
            })
        })
        .collect())
}

#[derive(Deserialize)]
struct JobsPage {
    jobs: Vec<WorkflowJob>,
}

#[derive(Deserialize)]
struct WorkflowJob {
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
}

pub(crate) fn jobs_endpoint(repository: &str, run_id: impl Display) -> String {
    format!("repos/{repository}/actions/runs/{run_id}/jobs?filter=latest&per_page=100")
}

fn read_jobs(gh: &Gh<'_>, repository: &str, run_id: &str) -> Result<Vec<CiJob>, HostError> {
    let pages: Vec<JobsPage> = gh.api(
        &jobs_endpoint(repository, run_id),
        &["--paginate", "--slurp"],
    )?;
    let now = Utc::now().fixed_offset();
    Ok(pages
        .into_iter()
        .flat_map(|page| page.jobs)
        .map(|job| {
            let status = ci_status(&job.status, job.conclusion.as_deref());
            let timestamp = |value: Option<&str>| DateTime::parse_from_rfc3339(value?).ok();
            let started = timestamp(job.started_at.as_deref());
            let ended = match status {
                CiStatus::Running => Some(now),
                CiStatus::Queued | CiStatus::Skipped => None,
                _ => timestamp(job.completed_at.as_deref()),
            };
            CiJob {
                name: job.name,
                status,
                duration_seconds: ended
                    .zip(started)
                    .and_then(|(end, start)| u64::try_from((end - start).num_seconds()).ok()),
            }
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::{
        tasks::ci_receipts::CiEvidence,
        wire::{tasks::TaskCiChecks, telemetry::ProjectCi},
    };

    use super::*;

    pub(crate) use super::{Gh, jobs_endpoint};

    pub(crate) const RUNS_LIMIT: u64 = MAX_RESPONSE_BYTES;

    pub(crate) fn map_runs(
        bytes: &[u8],
        branch: &str,
    ) -> Result<Vec<(Option<String>, CiRun)>, serde_json::Error> {
        let runs = super::map_runs(bytes, branch)?;
        Ok(runs.into_iter().map(|run| (run.id, run.summary)).collect())
    }

    pub(crate) fn read_branches(gh: &Gh<'_>, repository: &str, branches: Vec<&str>) -> ProjectCi {
        read_branches_at(gh, repository, branches, Utc::now())
    }

    pub(crate) fn read_branches_at(
        gh: &Gh<'_>,
        repository: &str,
        branches: Vec<&str>,
        now: DateTime<Utc>,
    ) -> ProjectCi {
        let binding = GitHub.binding("origin", repository);
        super::super::read_overview(gh, &binding, branches, true, now)
            .map_or(ProjectCi::Unavailable, |runs| ProjectCi::Ready { runs })
    }

    pub(crate) fn read(
        gh: &Gh<'_>,
        repository: &str,
        project_id: &str,
        head: &str,
        policy: &TaskCiChecks,
        at: i64,
        cached: &[CiEvidence],
    ) -> Result<Vec<CiEvidence>, ()> {
        gh.read_commit_checks(
            &GitHub.binding("origin", repository),
            CommitChecks {
                project_id,
                head,
                policy,
                at,
                cached,
            },
        )
        .map(|reading| reading.receipts)
        .map_err(|_| ())
    }
}
