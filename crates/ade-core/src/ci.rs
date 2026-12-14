//! GitHub Actions summaries for the registered project's main checkout.
use std::{
    collections::{HashMap, VecDeque},
    ffi::OsStr,
    io::Read,
    path::Path,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use ade_platform::{Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, Signal};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    git::{GitContext, GitRunner, RepositoryIdentity, run_git_read, verify_identity},
    store::ProjectRecord,
    supervisor::Service,
    wire::{
        events::SubscriptionData,
        telemetry::{CiJob, CiRun, CiStatus, ProjectCi},
    },
};

const CACHE_TTL: Duration = Duration::from_secs(60);
pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

#[derive(Default)]
pub(crate) struct Cache {
    projects: Mutex<CacheState>,
    next_read: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct CacheState {
    projects: HashMap<String, CachedProject>,
    queue: VecDeque<String>,
    worker_running: bool,
}

#[derive(Default)]
struct CachedProject {
    result: Option<(Instant, ProjectCi)>,
    pending: bool,
}

impl Cache {
    fn request(&self, project_id: &str) -> (ProjectCi, bool) {
        let mut cache = self.projects.lock().expect("CI cache poisoned");
        let project = cache.projects.entry(project_id.to_owned()).or_default();
        let result = project
            .result
            .as_ref()
            .map_or(ProjectCi::Loading, |(_, result)| result.clone());
        if project.pending
            || project
                .result
                .as_ref()
                .is_some_and(|(at, _)| at.elapsed() < CACHE_TTL)
        {
            return (result, false);
        }
        project.pending = true;
        cache.queue.push_back(project_id.to_owned());
        let start_worker = !cache.worker_running;
        cache.worker_running = true;
        (result, start_worker)
    }

    fn next(&self) -> Option<(String, Duration)> {
        let mut cache = self.projects.lock().expect("CI cache poisoned");
        let Some(project) = cache.queue.pop_front() else {
            cache.worker_running = false;
            return None;
        };
        let wait = self
            .next_read
            .lock()
            .expect("CI read spacing poisoned")
            .map_or(Duration::ZERO, |at| {
                at.saturating_duration_since(Instant::now())
            });
        Some((project, wait))
    }

    /// Both readers share the same spacing between refreshes, including across projects.
    pub(crate) fn wait_for_read(&self) {
        let at = {
            let mut next = self.next_read.lock().expect("CI read spacing poisoned");
            let at = next.unwrap_or_else(Instant::now).max(Instant::now());
            *next = Some(at + REFRESH_INTERVAL);
            at
        };
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
    }

    fn complete(
        &self,
        project_id: String,
        result: Option<ProjectCi>,
        publish: impl FnOnce(SubscriptionData),
    ) {
        let mut cache = self.projects.lock().expect("CI cache poisoned");
        let Some(result) = result else {
            cache.projects.remove(&project_id);
            return;
        };
        let project = cache.projects.entry(project_id.clone()).or_default();
        let changed = project
            .result
            .as_ref()
            .is_none_or(|(_, last)| last != &result);
        project.pending = false;
        project.result = Some((Instant::now(), result.clone()));
        if changed {
            publish(SubscriptionData::ProjectCiUpdated {
                project_id,
                ci: result,
            });
        }
    }

    pub(crate) fn read(&self, service: &Arc<Service>, project_id: &str) -> ProjectCi {
        let (result, start_worker) = self.request(project_id);
        if start_worker {
            tokio::spawn(refresh_queue(service.clone()));
        }
        result
    }
}

async fn refresh_queue(service: Arc<Service>) {
    while let Some((project_id, wait)) = service.ci.next() {
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let worker = service.clone();
        let id = project_id.clone();
        if tokio::task::spawn_blocking(move || {
            worker.ci.wait_for_read();
            refresh_project(&worker, id);
        })
        .await
        .is_err()
        {
            service
                .ci
                .complete(project_id, Some(ProjectCi::Unavailable), |event| {
                    service.hub.publish(event, None);
                });
        }
    }
}

fn refresh_project(service: &Service, project_id: String) {
    let publish = |event| service.hub.publish(event, None);
    let Some((_active, store, project)) = (|| {
        let active = service.active_requests.try_read().ok()?;
        let store = service.store_handle()?;
        let project = store
            .lock()
            .expect("store poisoned")
            .project(&project_id)
            .ok()??;
        project
            .removed_at
            .is_none()
            .then_some((active, store, project))
    })() else {
        service.ci.complete(project_id, None, publish);
        return;
    };
    let status =
        service.with_git_context(&store, |context| read(&service.platform, context, &project));
    let store = store.lock().expect("store poisoned");
    let result = store
        .project(&project_id)
        .ok()
        .flatten()
        .filter(|current| current.removed_at.is_none())
        .map(|current| {
            if current.canonical_path == project.canonical_path
                && current.common_dir_file_id == project.common_dir_file_id
                && current.default_branch == project.default_branch
            {
                status
            } else {
                ProjectCi::Unavailable
            }
        });
    service.ci.complete(project_id, result, publish);
}

fn read(platform: &Platform, context: &GitContext<'_>, project: &ProjectRecord) -> ProjectCi {
    let Ok(turn) = context.queue.enter(&project.common_dir) else {
        return ProjectCi::Unavailable;
    };
    if !matches!(
        verify_identity(context, &turn, project),
        Ok(RepositoryIdentity::Unchanged)
    ) {
        return ProjectCi::Unavailable;
    }
    let path = project.canonical_path.as_path();
    let Ok(remote) = origin_url(context.runner, path) else {
        return ProjectCi::Unavailable;
    };
    let Some(repository) = remote.as_deref().and_then(github_repo) else {
        return ProjectCi::NotGithub;
    };
    let branch = git_value(
        context.runner,
        path,
        &["symbolic-ref", "--quiet", "HEAD"],
        1,
    );
    drop(turn);
    let Ok(branch) = branch else {
        return ProjectCi::Unavailable;
    };
    let branches = branches_to_query(project.default_branch.as_deref(), branch.as_deref());
    if branches.is_empty() {
        return ProjectCi::Ready { runs: Vec::new() };
    }
    let gh = match Gh::connect(platform) {
        Ok(gh) => gh,
        Err(status) => return status,
    };
    read_branches(&gh, repository, branches)
}

fn read_branches(gh: &Gh<'_>, repository: &str, branches: Vec<&str>) -> ProjectCi {
    let endpoint = format!("repos/{repository}/actions/runs");
    let mut runs = Vec::new();
    for branch in branches {
        let filter = format!("branch={branch}");
        let response = gh.read(&[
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
            "per_page=5",
        ]);
        let Some(latest) = response
            .as_deref()
            .and_then(|bytes| map_runs(bytes, branch).ok())
        else {
            return ProjectCi::Unavailable;
        };
        runs.extend(latest);
    }
    if let Some((Some(id), run)) = runs.first_mut() {
        run.jobs = read_jobs(gh, repository, *id);
    }
    ProjectCi::Ready {
        runs: runs.into_iter().map(|(_, run)| run).collect(),
    }
}

fn branches_to_query<'a>(default_branch: Option<&'a str>, head: Option<&'a str>) -> Vec<&'a str> {
    let checked_out = head
        .and_then(|head| head.strip_prefix("refs/heads/"))
        .filter(|branch| Some(*branch) != default_branch);
    default_branch.into_iter().chain(checked_out).collect()
}

fn git_value(
    git: &GitRunner,
    path: &Path,
    args: &[&str],
    missing: i64,
) -> Result<Option<String>, ()> {
    let args = args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>();
    let output = run_git_read(git, path, &args).map_err(|_| ())?;
    match output.exit_code() {
        Some(code) if code == missing => Ok(None),
        Some(0) => String::from_utf8(output.stdout)
            .map(|value| Some(value.trim_end_matches(['\r', '\n']).to_owned()))
            .map_err(|_| ()),
        _ => Err(()),
    }
}

pub(crate) fn origin_url(runner: &GitRunner, path: &Path) -> Result<Option<String>, ()> {
    git_value(runner, path, &["remote", "get-url", "origin"], 2)
}

pub(crate) fn github_repo(remote: &str) -> Option<&str> {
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
    pub(crate) fn connect(platform: &'a Platform) -> Result<Self, ProjectCi> {
        let mut env = platform
            .shells
            .base_environment(false)
            .map_err(|_| ProjectCi::Unavailable)?
            .env;
        let program = platform
            .shells
            .resolve_program(OsStr::new("gh"), &env)
            .map_err(|_| ProjectCi::ConnectGithub)?;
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
        .ok_or(ProjectCi::ConnectGithub)?;
        let token = token.trim();
        if token.is_empty() {
            return Err(ProjectCi::ConnectGithub);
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

    pub(crate) fn api<T: DeserializeOwned>(&self, endpoint: &str, flags: &[&str]) -> Result<T, ()> {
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
        .ok_or(())?;
        if bytes
            .windows(self.token.len())
            .any(|bytes| bytes == self.token.as_bytes())
        {
            return Err(());
        }
        serde_json::from_slice(&bytes).map_err(|_| ())
    }
}

fn gh(
    platform: &Platform,
    program: &Path,
    env: Environment,
    args: &[&str],
    limit: u64,
) -> Option<Vec<u8>> {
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
    run_number: u64,
    name: String,
    head_branch: Option<String>,
    head_sha: String,
    status: String,
    conclusion: Option<String>,
    created_at: String,
    run_started_at: Option<String>,
    updated_at: String,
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

fn map_runs(bytes: &[u8], branch: &str) -> Result<Vec<(Option<u64>, CiRun)>, serde_json::Error> {
    let response: Response = serde_json::from_slice(bytes)?;
    let mut runs: Vec<_> = response
        .workflow_runs
        .into_iter()
        .filter(|run| run.head_branch.as_deref() == Some(branch))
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
            Some((
                run.id,
                CiRun {
                    number: run.run_number,
                    workflow: run.name,
                    branch: branch.to_owned(),
                    head_sha: run.head_sha,
                    status,
                    started_at: started.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true),
                    duration_seconds,
                    jobs: None,
                },
            ))
        })
        .collect();
    runs.sort_by(|a, b| b.1.started_at.cmp(&a.1.started_at));
    runs.truncate(5);
    Ok(runs)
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

fn jobs_endpoint(repository: &str, run_id: u64) -> String {
    format!("repos/{repository}/actions/runs/{run_id}/jobs?filter=latest&per_page=100")
}

fn read_jobs(gh: &Gh<'_>, repository: &str, run_id: u64) -> Option<Vec<CiJob>> {
    let pages: Vec<JobsPage> = gh
        .api(
            &jobs_endpoint(repository, run_id),
            &["--paginate", "--slurp"],
        )
        .ok()?;
    let now = Utc::now().fixed_offset();
    Some(
        pages
            .into_iter()
            .flat_map(|page| page.jobs)
            .skip(1)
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
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_ci_overview_uses_the_same_branch_query_and_run_mapping() {
        use crate::tasks::ci_receipts::tests::{FakeGh, REPOSITORY};

        let fixture = FakeGh::new([(
            format!("repos/{REPOSITORY}/actions/runs"),
            include_str!("../tests/fixtures/ci_receipts/overview.json").into(),
        )]);
        let gh = Gh::connect(&fixture.platform).unwrap();
        let ProjectCi::Ready { runs } = read_branches(&gh, REPOSITORY, vec!["main"]) else {
            panic!("overview unavailable");
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].number, 9);
        assert_eq!(runs[0].branch, "main");
        assert_eq!(runs[0].status, CiStatus::Passed);
        assert_eq!(runs[0].duration_seconds, Some(120));
    }

    #[test]
    fn project_ci_pushes_only_changed_results_to_project_subscribers() {
        use crate::{
            events::Hub,
            ipc::default_limits,
            wire::{common::Topic, session::SubscribeArgs},
        };

        let cache = Cache::default();
        let project = "01a254bc-f780-7001-8001-5eed00000001";
        let other = "01a254bc-f780-7001-8001-5eed00000002";
        let hub = Hub::new(
            "01a254bc-f780-7000-8000-5eed00000000".into(),
            default_limits(),
        );
        let subscribe = |project_id: &str| {
            let (connection, _) = hub.attach();
            hub.subscribe(
                connection,
                1,
                SubscribeArgs {
                    topics: vec![Topic::Projects],
                    project_id: Some(project_id.into()),
                    cursor: None,
                    snapshot: None,
                },
                None,
            )
            .unwrap();
            hub.next(connection).expect("subscription response");
            connection
        };
        let matching = subscribe(project);
        let unrelated = subscribe(other);
        let publish = |event| hub.publish(event, None);
        let read_event = || {
            let output = hub.next(matching).expect("CI update");
            serde_json::from_str::<crate::wire::events::SubscriptionEvent>(output.text().unwrap())
                .unwrap()
                .event
        };

        assert_eq!(cache.request(project), (ProjectCi::Loading, true));
        assert_eq!(cache.request(project), (ProjectCi::Loading, false));
        assert_eq!(cache.next(), Some((project.into(), Duration::ZERO)));
        cache.complete(project.into(), Some(ProjectCi::NotGithub), publish);
        assert_eq!(
            read_event(),
            SubscriptionData::ProjectCiUpdated {
                project_id: project.into(),
                ci: ProjectCi::NotGithub,
            }
        );
        assert_eq!(cache.request(project), (ProjectCi::NotGithub, false));
        cache.complete(project.into(), Some(ProjectCi::NotGithub), publish);
        assert!(hub.next(matching).is_none());
        cache.complete(project.into(), Some(ProjectCi::Unavailable), publish);
        assert_eq!(
            read_event(),
            SubscriptionData::ProjectCiUpdated {
                project_id: project.into(),
                ci: ProjectCi::Unavailable,
            }
        );
        assert!(hub.next(unrelated).is_none());
    }

    #[test]
    fn ci_queries_project_default_first_and_deduplicates_the_checkout() {
        assert_eq!(
            branches_to_query(Some("master"), Some("refs/heads/feature/review")),
            ["master", "feature/review"]
        );
        assert_eq!(
            branches_to_query(Some("master"), Some("refs/heads/master")),
            ["master"]
        );
        assert_eq!(branches_to_query(Some("master"), None), ["master"]);
        assert_eq!(
            branches_to_query(None, Some("refs/heads/feature/review")),
            ["feature/review"]
        );
        assert!(branches_to_query(None, None).is_empty());
    }

    #[test]
    fn github_recording_maps_runs_for_main_and_the_current_branch() {
        let main = include_bytes!("../tests/fixtures/project-ci/main.json");
        let current = include_bytes!("../tests/fixtures/project-ci/current.json");

        let runs = map_runs(main, "main").unwrap();
        assert_eq!(runs[0].1.number, 42);
        assert_eq!(runs[0].1.status, CiStatus::Running);
        assert_eq!(runs[0].1.duration_seconds, None);
        assert_eq!(runs[1].1.number, 40);
        assert_eq!(runs[1].1.status, CiStatus::Passed);
        assert_eq!(runs[1].1.duration_seconds, Some(1470));
        assert!(map_runs(current, "main").unwrap().is_empty());
        let runs = map_runs(current, "team/ci-overview").unwrap();
        assert_eq!(runs[0].1.number, 41);
        assert_eq!(runs[1].1.status, CiStatus::Failed);
        assert_eq!(runs[1].1.started_at, "2026-03-02T09:51:23Z");
    }

    #[test]
    fn project_ci_reads_jobs_for_the_latest_run_across_pages() {
        use crate::tasks::ci_receipts::tests::{FakeGh, REPOSITORY};

        let fixture = FakeGh::new([
            (
                format!("repos/{REPOSITORY}/actions/runs"),
                include_str!("../tests/fixtures/project-ci/main.json").into(),
            ),
            (
                jobs_endpoint(REPOSITORY, 4200),
                include_str!("../tests/fixtures/project-ci/jobs.json").into(),
            ),
        ]);
        let gh = Gh::connect(&fixture.platform).unwrap();
        let ProjectCi::Ready { runs } = read_branches(&gh, REPOSITORY, vec!["main"]) else {
            panic!("overview unavailable");
        };
        let jobs = runs[0].jobs.as_ref().expect("jobs on the latest run");
        assert_eq!(jobs.len(), 4);
        assert_eq!(jobs[0].name, "Check");
        assert_eq!(jobs[0].status, CiStatus::Running);
        assert!(jobs[0].duration_seconds.is_some());
        assert_eq!(jobs[1].status, CiStatus::Failed);
        assert_eq!(jobs[1].duration_seconds, Some(259));
        assert_eq!(jobs[2].status, CiStatus::Skipped);
        assert_eq!(jobs[2].duration_seconds, None);
        assert_eq!(jobs[3].status, CiStatus::Passed);
        assert_eq!(jobs[3].duration_seconds, Some(30));
        assert!(runs[1..].iter().all(|run| run.jobs.is_none()));
    }
}
