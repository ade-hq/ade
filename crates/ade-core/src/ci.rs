//! GitHub Actions summaries for the registered project's main checkout.
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::Read,
    path::Path,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

use ade_platform::{Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, Signal};
use chrono::{DateTime, SecondsFormat};
use serde::Deserialize;

use crate::{
    git::{GitContext, GitRunner, RepositoryIdentity, run_git_read, verify_identity},
    store::ProjectRecord,
    wire::telemetry::{CiRun, CiStatus, ProjectCi},
};

const CACHE_TTL: Duration = Duration::from_secs(60);
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

#[derive(Default)]
pub(crate) struct Cache(Mutex<CacheState>);

#[derive(Default)]
struct CacheState {
    values: HashMap<String, (Instant, ProjectCi)>,
    refreshing: bool,
    last_refresh: Option<Instant>,
}

impl Cache {
    pub(crate) fn read(&self, project: &str, refresh: impl FnOnce() -> ProjectCi) -> ProjectCi {
        {
            let mut cache = self.0.lock().expect("CI cache poisoned");
            cache.values.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if let Some((_, status)) = cache.values.get(project) {
                return status.clone();
            }
            if cache.refreshing
                || cache
                    .last_refresh
                    .is_some_and(|at| at.elapsed() < REFRESH_INTERVAL)
            {
                return ProjectCi::Loading;
            }
            cache.refreshing = true;
            cache.last_refresh = Some(Instant::now());
        }
        let status = refresh();
        let mut cache = self.0.lock().expect("CI cache poisoned");
        cache.refreshing = false;
        cache
            .values
            .insert(project.to_owned(), (Instant::now(), status.clone()));
        status
    }
}

pub(crate) fn read(
    platform: &Platform,
    context: &GitContext<'_>,
    project: &ProjectRecord,
) -> ProjectCi {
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
    let Ok(remote) = git_value(context.runner, path, &["remote", "get-url", "origin"], 2) else {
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
    let Ok(base) = platform.shells.base_environment(false) else {
        return ProjectCi::Unavailable;
    };
    let mut env = base.env;
    let Ok(program) = platform.shells.resolve_program(OsStr::new("gh"), &env) else {
        return ProjectCi::ConnectGithub;
    };
    env.remove(OsStr::new("GH_DEBUG"));
    env.remove(OsStr::new("DEBUG"));
    env.remove(OsStr::new("GH_FORCE_TTY"));
    env.set("GH_PROMPT_DISABLED", "1");
    env.set("GH_NO_UPDATE_NOTIFIER", "1");
    env.set("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1");

    let Some(token) = gh(
        platform,
        &program,
        env.clone(),
        &["auth", "token", "--hostname", "github.com"],
        4096,
    )
    .and_then(|bytes| String::from_utf8(bytes).ok()) else {
        return ProjectCi::ConnectGithub;
    };
    let token = token.trim();
    if token.is_empty() {
        return ProjectCi::ConnectGithub;
    }
    env.set("GH_TOKEN", token);

    let endpoint = format!("repos/{repository}/actions/runs");
    let mut runs = Vec::new();
    for branch in branches {
        let filter = format!("branch={branch}");
        let response = gh(
            platform,
            &program,
            env.clone(),
            &[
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
            ],
            MAX_RESPONSE_BYTES,
        );
        let Some(latest) = response
            .as_deref()
            .and_then(|bytes| map_runs(bytes, branch).ok())
        else {
            return ProjectCi::Unavailable;
        };
        runs.extend(latest);
    }
    ProjectCi::Ready { runs }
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

fn map_runs(bytes: &[u8], branch: &str) -> Result<Vec<CiRun>, serde_json::Error> {
    let response: Response = serde_json::from_slice(bytes)?;
    let mut runs: Vec<_> = response
        .workflow_runs
        .into_iter()
        .filter(|run| run.head_branch.as_deref() == Some(branch))
        .filter_map(|run| {
            let status = match (run.status.as_str(), run.conclusion.as_deref()) {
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
            };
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
            Some(CiRun {
                number: run.run_number,
                workflow: run.name,
                branch: branch.to_owned(),
                head_sha: run.head_sha,
                status,
                started_at: started.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true),
                duration_seconds,
            })
        })
        .collect();
    runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    runs.truncate(5);
    Ok(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(runs[0].number, 42);
        assert_eq!(runs[0].status, CiStatus::Running);
        assert_eq!(runs[0].duration_seconds, None);
        assert_eq!(runs[1].number, 40);
        assert_eq!(runs[1].status, CiStatus::Passed);
        assert_eq!(runs[1].duration_seconds, Some(1470));
        assert!(map_runs(current, "main").unwrap().is_empty());
        let runs = map_runs(current, "team/ci-overview").unwrap();
        assert_eq!(runs[0].number, 41);
        assert_eq!(runs[1].status, CiStatus::Failed);
        assert_eq!(runs[1].started_at, "2026-03-02T09:51:23Z");
    }
}
