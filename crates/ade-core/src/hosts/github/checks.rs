//! GitHub Checks and Actions provenance for task CI receipts.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, de::IgnoredAny};
use uuid::Uuid;

use crate::{
    supervisor::timestamp,
    tasks::ci_receipts::{
        CiEvidence, WorkflowReading, commit, includes,
        standing::{CheckTimes, CommitReading, Held, RunReading, Suite, millis, took},
    },
    wire::tasks::{
        TaskCiChecks, TaskCiReceipt, TaskCiReceiptRun, TaskCiReceiptRunner,
        TaskCiReceiptStatus as Status,
    },
};

use super::{CommitChecks, Gh, GitHub, HostAdapter, HostError, Place, ProjectBinding};

#[derive(Deserialize)]
struct Page {
    check_runs: Vec<Check>,
}

#[derive(Deserialize)]
struct Check {
    id: u64,
    name: String,
    head_sha: String,
    status: String,
    conclusion: Option<String>,
    app: Option<App>,
    started_at: Option<String>,
    completed_at: Option<String>,
    check_suite: Option<CheckSuite>,
}

#[derive(Deserialize)]
struct CheckSuite {
    id: u64,
}

#[derive(Deserialize)]
struct App {
    slug: String,
}

#[derive(Deserialize)]
struct SuitePage {
    check_suites: Vec<AppSuite>,
}

/// What one app has on a commit, also before its first check.
#[derive(Deserialize)]
struct AppSuite {
    app: Option<App>,
    latest_check_runs_count: Option<u64>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Statuses {
    total_count: u64,
}

#[derive(Deserialize)]
struct Job {
    id: Option<u64>,
    run_id: Option<u64>,
    run_attempt: Option<u64>,
    head_sha: Option<String>,
    labels: Option<Vec<String>>,
    runner_group_name: Option<String>,
    runner_name: Option<String>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Run {
    id: Option<u64>,
    run_attempt: Option<u64>,
    status: Option<String>,
    head_sha: Option<String>,
    head_repository: Option<Repository>,
    path: Option<String>,
    event: Option<String>,
    head_branch: Option<String>,
    conclusion: Option<String>,
    check_suite_id: Option<u64>,
    created_at: Option<String>,
    run_started_at: Option<String>,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct PendingDeployment {
    reviewers: Option<Vec<IgnoredAny>>,
    current_user_can_approve: Option<bool>,
}

#[derive(Deserialize)]
struct RepositoryAccess {
    permissions: Option<Permissions>,
}

#[derive(Deserialize)]
struct Permissions {
    push: Option<bool>,
}

/// Keeps the shape of GitHub's answer and only the fields read here.
const COMMIT_RUNS_FILTER: &str = "{workflow_runs: [.workflow_runs[] | {id, run_attempt, status, \
    conclusion, head_sha, path, event, check_suite_id, created_at, run_started_at}]}";

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

/// No receipt is changed until all pages and related GitHub answers have been read.
pub(super) fn read(
    gh: &Gh<'_>,
    binding: &ProjectBinding,
    request: CommitChecks<'_>,
) -> Result<CommitReading, HostError> {
    let CommitChecks {
        project_id,
        head,
        policy: checks,
        at,
        cached,
    } = request;
    let root = format!("repos/{}", binding.repository_id);
    let pages: Vec<Page> = gh.api(
        &format!("{root}/commits/{head}/check-runs?filter=all&per_page=100"),
        &["--paginate", "--slurp"],
    )?;
    if pages.is_empty() {
        return Err(HostError::ProviderUnavailable);
    }
    let listed: Vec<Check> = pages.into_iter().flat_map(|page| page.check_runs).collect();
    let mut suites = suites(&listed);
    let mut workflow_runs = HashMap::<u64, Run>::new();
    let cached: HashMap<_, _> = cached.iter().map(|r| (r.check_id, r)).collect();
    let mut receipts = BTreeMap::new();
    let read_at = timestamp(at);
    for check in listed {
        if !includes(checks, &check.name) {
            continue;
        }
        if check.id == 0 || i64::try_from(check.id).is_err() || !commit(&check.head_sha) {
            return Err(HostError::ProviderUnavailable);
        }
        let std::collections::btree_map::Entry::Vacant(slot) = receipts.entry(check.id) else {
            continue;
        };
        let app = check.app.map(|app| app.slug);
        let cached_job = cached.get(&check.id).filter(|prior| {
            prior.status == Status::Completed
                && check.status == "completed"
                && prior.conclusion == check.conclusion
                && prior.app == app
                && prior.head == check.head_sha
                && prior.run.as_ref().is_some_and(|run| {
                    GitHub
                        .run_web_link(binding, &run.id.to_string())
                        .is_ok_and(|url| url == run.url)
                })
        });
        let (run, runner, workflow) = if let Some(prior) = cached_job {
            if matches!(checks, TaskCiChecks::All)
                && prior.workflow.is_none_or(|workflow| !workflow.completed)
                && let Some(run) = &prior.run
            {
                read_run(gh, &root, &mut workflow_runs, run.id)?;
            }
            (prior.run.clone(), prior.runner.clone(), prior.workflow)
        } else if app.as_deref() == Some("github-actions")
            && (!matches!(checks, TaskCiChecks::All) || check.status == "completed")
        {
            let job: Job = gh.api(&format!("{root}/actions/jobs/{}", check.id), &[])?;
            if let Some(suite) = suites.iter_mut().find(|s| s.checks.contains(&check.id)) {
                suite.changed = suite.changed.max(millis(job.created_at.as_deref()));
            }
            let (run_id, attempt) = match (job.id, job.run_id, job.run_attempt) {
                (Some(id), Some(run), Some(attempt))
                    if id == check.id
                        && sqlite_id(run)
                        && sqlite_id(attempt)
                        && job
                            .head_sha
                            .as_ref()
                            .is_none_or(|sha| sha == &check.head_sha) =>
                {
                    (run, attempt)
                }
                _ => (0, 0),
            };
            let run = if run_id == 0 {
                None
            } else {
                let run = read_run(gh, &root, &mut workflow_runs, run_id)?;
                run.evidence(binding, run_id, attempt)
            };
            let runner = job.labels.map(|labels| TaskCiReceiptRunner {
                labels,
                group: job.runner_group_name,
                name: job.runner_name,
            });
            (run, runner, None)
        } else {
            (None, None, None)
        };
        let receipt = TaskCiReceipt {
            id: Uuid::now_v7().to_string(),
            project_id: project_id.to_owned(),
            head: check.head_sha,
            check: check.name,
            check_id: check.id,
            app,
            status: match check.status.as_str() {
                "queued" | "requested" | "pending" | "waiting" => Status::Queued,
                "in_progress" => Status::Running,
                "completed" => Status::Completed,
                _ => Status::Unknown,
            },
            conclusion: check.conclusion,
            run,
            runner,
            accepted: false,
            refused: None,
            superseded_by: None,
            read_at: read_at.clone(),
        };
        let run_longest_ms = suites
            .iter()
            .find(|suite| suite.checks.contains(&receipt.check_id))
            .and_then(|suite| suite.longest_ms);
        let times = CheckTimes {
            started_at: check.started_at,
            completed_at: check.completed_at,
            run_longest_ms,
        };
        slot.insert(CiEvidence {
            receipt,
            workflow,
            times: times.took_ms().is_some().then_some(times),
        });
    }
    // A fresh answer for a run also updates any cached jobs from that run.
    for evidence in receipts.values_mut() {
        if let Some(run) = &evidence.receipt.run
            && let Some(current) = workflow_runs.get(&run.id)
        {
            evidence.workflow = current.reading(run);
        }
    }
    Ok(CommitReading {
        receipts: receipts.into_values().rev().collect(),
        suites,
    })
}

/// The check runs by suite. For a job that waits for a runner GitHub gives the
/// time the job was created as `started_at` too, so a time says that the check
/// changed and only its status says that a machine has taken it.
fn suites(listed: &[Check]) -> Vec<Suite> {
    let mut suites = Vec::<Suite>::new();
    for check in listed {
        let id = check.check_suite.as_ref().map(|suite| suite.id);
        let known = id.and_then(|id| suites.iter().position(|suite| suite.id == Some(id)));
        let index = known.unwrap_or(suites.len());
        if known.is_none() {
            suites.push(Suite {
                id,
                ..Suite::default()
            });
        }
        let suite = &mut suites[index];
        let started = millis(check.started_at.as_deref());
        let completed = millis(check.completed_at.as_deref());
        suite.checks.push(check.id);
        suite.waiting |= check.status == "waiting";
        suite.changed = suite.changed.max(started).max(completed);
        suite.longest_ms = suite.longest_ms.max(took(started, completed));
    }
    suites
}

/// Every app that may write checks gets a suite with each push, and most never use it. So an empty
/// one counts only on the commit itself while it is young, or when a workflow run has opened it. On
/// the target GitHub runs jobs of its own without a workflow file, which say nothing about the
/// commit.
pub(super) fn reports(
    gh: &Gh<'_>,
    binding: &ProjectBinding,
    sha: &str,
    place: Place,
) -> Result<bool, HostError> {
    let commit = format!("repos/{}/commits/{sha}", binding.repository_id);
    let pages: Vec<SuitePage> = gh.api(
        &format!("{commit}/check-suites?per_page=100"),
        &["--paginate", "--slurp"],
    )?;
    if pages.is_empty() {
        return Err(HostError::ProviderUnavailable);
    }
    let speaks = pages
        .iter()
        .flat_map(|page| &page.check_suites)
        .any(|suite| {
            let actions = suite
                .app
                .as_ref()
                .is_some_and(|app| app.slug == "github-actions");
            let checks = suite.latest_check_runs_count.is_none_or(|count| count > 0);
            match place {
                Place::Commit { young_since } => {
                    checks
                        || actions
                        || millis(suite.created_at.as_deref()).is_none_or(|at| at >= young_since)
                }
                Place::Target => checks && !actions,
            }
        });
    if speaks {
        return Ok(true);
    }
    // `state` is "pending" for a commit without any status too, so only the number says it.
    let statuses: Statuses = gh.api(&format!("{commit}/status?per_page=1"), &[])?;
    Ok(statuses.total_count > 0)
}

/// The commit's workflow runs that are not finished or that wait for a person.
/// `waiting` names the suites with a check that waits for an environment.
pub(super) fn read_runs(
    gh: &Gh<'_>,
    binding: &ProjectBinding,
    head: &str,
    waiting: &[u64],
) -> Result<Vec<RunReading>, HostError> {
    let root = format!("repos/{}", binding.repository_id);
    let listed: Runs = gh.api(
        &format!("{root}/actions/runs?head_sha={head}&per_page=100"),
        &["--jq", COMMIT_RUNS_FILTER],
    )?;
    // Asked once, and only when a first contribution is held.
    let mut can_run = None::<Option<bool>>;
    let mut runs = Vec::new();
    for run in listed.workflow_runs {
        let (Some(id), Some(workflow), Some(event)) = (run.id, run.path, run.event) else {
            continue;
        };
        if !sqlite_id(id) || run.head_sha.as_deref() != Some(head) {
            continue;
        }
        let status = run.status.as_deref();
        // A run of a first contribution is listed as completed, without a job.
        let contribution = status == Some("action_required")
            || run.conclusion.as_deref() == Some("action_required");
        let held = if contribution {
            let can_approve = *can_run.get_or_insert_with(|| {
                gh.api::<RepositoryAccess>(&root, &["--jq", "{permissions}"])
                    .ok()
                    .and_then(|repository| repository.permissions?.push)
            });
            Some(Held::Person { can_approve })
        } else if status == Some("completed") {
            continue;
        } else if status == Some("waiting")
            || run
                .check_suite_id
                .is_some_and(|suite| waiting.contains(&suite))
        {
            held_by_environment(gh, &root, id)?
        } else {
            None
        };
        runs.push(RunReading {
            id,
            attempt: run.run_attempt.unwrap_or(1),
            suite: run.check_suite_id,
            workflow,
            event,
            // A rerun moves its start and keeps the time it was created.
            started: millis(run.run_started_at.as_deref().or(run.created_at.as_deref())),
            url: GitHub.run_web_link(binding, &id.to_string())?,
            held,
        });
    }
    Ok(runs)
}

/// An environment without a reviewer waits for a timer or for another app.
fn held_by_environment(gh: &Gh<'_>, root: &str, run: u64) -> Result<Option<Held>, HostError> {
    let pending: Vec<PendingDeployment> = gh.api(
        &format!("{root}/actions/runs/{run}/pending_deployments"),
        &[],
    )?;
    let mut by_people = pending
        .iter()
        .filter(|item| {
            item.reviewers
                .as_ref()
                .is_some_and(|people| !people.is_empty())
        })
        .map(|item| item.current_user_can_approve)
        .peekable();
    Ok(if pending.is_empty() {
        None
    } else if by_people.peek().is_none() {
        Some(Held::Rule)
    } else {
        Some(Held::Person {
            can_approve: by_people.max().flatten(),
        })
    })
}

fn read_run<'a>(
    gh: &Gh<'_>,
    root: &str,
    runs: &'a mut HashMap<u64, Run>,
    id: u64,
) -> Result<&'a Run, HostError> {
    Ok(match runs.entry(id) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(gh.api(&format!("{root}/actions/runs/{id}"), &[])?)
        }
    })
}

fn sqlite_id(id: u64) -> bool {
    id > 0 && i64::try_from(id).is_ok()
}

impl Run {
    fn reading(&self, run: &TaskCiReceiptRun) -> Option<WorkflowReading> {
        let latest_attempt = self.run_attempt.unwrap_or(run.attempt);
        (self.id == Some(run.id)
            && self.head_sha.as_ref() == Some(&run.head)
            && latest_attempt >= run.attempt)
            .then_some(WorkflowReading {
                latest_attempt,
                completed: self.status.as_deref() == Some("completed"),
            })
    }

    fn evidence(
        &self,
        binding: &ProjectBinding,
        id: u64,
        attempt: u64,
    ) -> Option<TaskCiReceiptRun> {
        let head = self.head_sha.as_ref().filter(|sha| commit(sha))?;
        if self.id != Some(id) || self.run_attempt.is_some_and(|latest| latest < attempt) {
            return None;
        }
        Some(TaskCiReceiptRun {
            id,
            attempt,
            head: head.clone(),
            repository: self
                .head_repository
                .as_ref()
                .map_or_else(String::new, |repo| repo.full_name.clone()),
            workflow: self.path.clone()?,
            event: self.event.clone()?,
            r#ref: self.head_branch.clone(),
            // Canonical URL built from origin rather than a URL supplied in a response.
            url: GitHub.run_web_link(binding, &id.to_string()).ok()?,
        })
    }
}
