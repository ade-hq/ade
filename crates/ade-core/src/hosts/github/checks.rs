//! GitHub Checks and Actions provenance for task CI receipts.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use uuid::Uuid;

use crate::{
    supervisor::timestamp,
    tasks::ci_receipts::{CiEvidence, WorkflowReading, commit, includes},
    wire::tasks::{
        TaskCiChecks, TaskCiReceipt, TaskCiReceiptRun, TaskCiReceiptRunner,
        TaskCiReceiptStatus as Status,
    },
};

use super::{CommitChecks, Gh, GitHub, HostAdapter, HostError, ProjectBinding};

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
}

#[derive(Deserialize)]
struct App {
    slug: String,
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
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

/// No receipt is changed until all pages and related GitHub answers have been read.
pub(super) fn read(
    gh: &Gh<'_>,
    binding: &ProjectBinding,
    request: CommitChecks<'_>,
) -> Result<Vec<CiEvidence>, HostError> {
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
    let mut workflow_runs = HashMap::<u64, Run>::new();
    let cached: HashMap<_, _> = cached.iter().map(|r| (r.check_id, r)).collect();
    let mut receipts = BTreeMap::new();
    let read_at = timestamp(at);
    for check in pages.into_iter().flat_map(|page| page.check_runs) {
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
        slot.insert(CiEvidence { receipt, workflow });
    }
    // A fresh answer for a run also updates any cached jobs from that run.
    for evidence in receipts.values_mut() {
        if let Some(run) = &evidence.receipt.run
            && let Some(current) = workflow_runs.get(&run.id)
        {
            evidence.workflow = current.reading(run);
        }
    }
    Ok(receipts.into_values().rev().collect())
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
