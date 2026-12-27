//! CI summaries for the registered project's main checkout.
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{
    git::{GitContext, GitRunner, ReadGit, RepositoryIdentity, git, verify_identity},
    hosts::{HostError, Operation},
    store::ProjectRecord,
    supervisor::Service,
    wire::{events::SubscriptionData, telemetry::ProjectCi},
};

const CACHE_TTL: Duration = Duration::from_secs(60);
pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Cache {
    projects: Mutex<CacheState>,
    spacing: Mutex<ReadSpacing>,
}

/// The time between two CI reads of one core.
struct ReadSpacing {
    interval: Duration,
    next: Option<Instant>,
}

impl Default for ReadSpacing {
    fn default() -> Self {
        Self {
            interval: REFRESH_INTERVAL,
            next: None,
        }
    }
}

impl ReadSpacing {
    /// Takes the next turn: when the read may start.
    fn take(&mut self, now: Instant) -> Instant {
        let at = self.next.map_or(now, |next| next.max(now));
        self.next = Some(at + self.interval);
        at
    }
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
            .spacing
            .lock()
            .expect("CI read spacing poisoned")
            .next
            .map_or(Duration::ZERO, |at| {
                at.saturating_duration_since(Instant::now())
            });
        Some((project, wait))
    }

    /// Both readers share the same spacing between refreshes, including across projects.
    pub(crate) fn wait_for_read(&self) {
        let at = self
            .spacing
            .lock()
            .expect("CI read spacing poisoned")
            .take(Instant::now());
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
    }

    /// The cases that read CI many times from a fixture do not wait for GitHub's sake.
    #[cfg(test)]
    pub(crate) fn set_test_read_interval(&self, interval: Duration) {
        self.spacing
            .lock()
            .expect("CI read spacing poisoned")
            .interval = interval;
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
    let status = service.with_git_context(&store, |context| read(service, context, &project));
    let status = status.unwrap_or_else(|error| match error {
        HostError::Unsupported(Operation::ListRuns) => ProjectCi::NotGithub,
        HostError::ConnectionRequired => ProjectCi::ConnectGithub,
        _ => ProjectCi::Unavailable,
    });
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

fn read(
    service: &Service,
    context: &GitContext<'_>,
    project: &ProjectRecord,
) -> Result<ProjectCi, HostError> {
    let turn = context
        .queue
        .enter(&project.common_dir)
        .map_err(|_| HostError::ProviderUnavailable)?;
    match verify_identity(context, &turn, project) {
        Ok(RepositoryIdentity::Unchanged) => {}
        Ok(_) => return Err(HostError::Stale),
        Err(_) => return Err(HostError::ProviderUnavailable),
    }
    let path = project.canonical_path.as_path();
    let remote = origin_url(context.runner, path).map_err(|()| HostError::ProviderUnavailable)?;
    let binding = service
        .hosts
        .bind("origin", remote.as_deref())
        .ok_or(HostError::Unsupported(Operation::ListRuns))?;
    let branch = git_value(
        &|cwd, args| git(context.runner, cwd, args),
        path,
        &["symbolic-ref", "--quiet", "HEAD"],
        1,
    );
    drop(turn);
    let branch = branch.map_err(|()| HostError::ProviderUnavailable)?;
    let branches = branches_to_query(project.default_branch.as_deref(), branch.as_deref());
    service
        .hosts
        .overview(&service.platform, &binding, branches)
        .map(|runs| ProjectCi::Ready { runs })
}

fn branches_to_query<'a>(default_branch: Option<&'a str>, head: Option<&'a str>) -> Vec<&'a str> {
    let checked_out = head
        .and_then(|head| head.strip_prefix("refs/heads/"))
        .filter(|branch| Some(*branch) != default_branch);
    default_branch.into_iter().chain(checked_out).collect()
}

fn git_value(
    read: &ReadGit<'_>,
    path: &Path,
    args: &[&str],
    missing: i64,
) -> Result<Option<String>, ()> {
    let output = read(path, args).map_err(|_| ())?;
    match output.exit_code() {
        Some(code) if code == missing => Ok(None),
        Some(0) => String::from_utf8(output.stdout)
            .map(|value| Some(value.trim_end_matches(['\r', '\n']).to_owned()))
            .map_err(|_| ()),
        _ => Err(()),
    }
}

pub(crate) fn origin_url(runner: &GitRunner, path: &Path) -> Result<Option<String>, ()> {
    origin_url_with(path, &|cwd, args| git(runner, cwd, args))
}

pub(crate) fn origin_url_with(path: &Path, read: &ReadGit<'_>) -> Result<Option<String>, ()> {
    git_value(read, path, &["remote", "get-url", "origin"], 2)
}

#[cfg(test)]
use crate::{
    hosts::test_support::{Gh, jobs_endpoint, map_runs, read_branches},
    wire::telemetry::CiStatus,
};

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
    fn a_core_keeps_three_seconds_between_two_ci_reads() {
        let cache = Cache::default();
        let mut spacing = cache.spacing.lock().unwrap();
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(spacing.take(start), start);
        assert_eq!(spacing.take(start), after(3));
        assert_eq!(spacing.take(after(1)), after(6));
        assert_eq!(spacing.take(after(20)), after(20));
        assert_eq!(spacing.take(after(20)), after(23));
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
