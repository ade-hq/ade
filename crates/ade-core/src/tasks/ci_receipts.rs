//! Exact-head CI evidence and selection for tasks.md 4.1 and 5.3.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    ops::Deref,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ci::{Gh, github_repo, origin_url},
    events::ConnectionId,
    git::{RepositoryIdentity, verify_identity},
    ipc::{Caller, Fault, error, internal},
    store::{Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::{
        common::ErrorCode,
        tasks::{
            EventWaitArgs, EventWaitResult, EventWaitResultMetItem, EventWaitResultMetItemCi,
            EventWaitResultMetItemCiState, EventWaitResultState, TaskCiChecks, TaskCiReceipt,
            TaskCiReceiptRefused as Refused, TaskCiReceiptRun, TaskCiReceiptRunner,
            TaskCiReceiptStatus as Status, TaskCiRequirement, TaskCiState as State, TaskPolicy,
            TaskSummary, TaskWaitFor, TaskWaitForAttempt, TaskWaitForChecks,
        },
    },
};

use super::TaskFault;

const OPEN_PERIOD: Duration = Duration::from_secs(60);
const FAILED_PERIOD: Duration = Duration::from_secs(300);
const FAILED_WINDOW: Duration = Duration::from_secs(24 * 3600);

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

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct CiEvidence {
    #[serde(flatten)]
    pub receipt: TaskCiReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<WorkflowReading>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct WorkflowReading {
    latest_attempt: u64,
    completed: bool,
}

impl Deref for CiEvidence {
    type Target = TaskCiReceipt;

    fn deref(&self) -> &Self::Target {
        &self.receipt
    }
}

fn commit(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// No receipt is changed until all pages and related GitHub answers have been read.
fn read(
    gh: &Gh<'_>,
    repository: &str,
    project_id: &str,
    head: &str,
    checks: &TaskCiChecks,
    at: i64,
    cached: &[CiEvidence],
) -> Result<Vec<CiEvidence>, ()> {
    let root = format!("repos/{repository}");
    let pages: Vec<Page> = gh.api(
        &format!("{root}/commits/{head}/check-runs?filter=all&per_page=100"),
        &["--paginate", "--slurp"],
    )?;
    if pages.is_empty() {
        return Err(());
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
            return Err(());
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
                    run.url == format!("https://github.com/{repository}/actions/runs/{}", run.id)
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
                run.evidence(repository, run_id, attempt)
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
) -> Result<&'a Run, ()> {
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

    fn evidence(&self, repository: &str, id: u64, attempt: u64) -> Option<TaskCiReceiptRun> {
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
            url: format!("https://github.com/{repository}/actions/runs/{id}"),
        })
    }
}

pub(super) fn includes(policy: &TaskCiChecks, name: &str) -> bool {
    match policy {
        TaskCiChecks::None => false,
        TaskCiChecks::All => true,
        TaskCiChecks::Required { required } => required.iter().any(|r| r.check == name),
    }
}

fn requirement<'a>(checks: &'a TaskCiChecks, check: &str) -> Option<&'a TaskCiRequirement> {
    match checks {
        TaskCiChecks::Required { required } => required.iter().find(|r| r.check == check),
        _ => None,
    }
}

fn eligible(checks: &TaskCiChecks, receipt: &TaskCiReceipt) -> bool {
    includes(checks, &receipt.check)
        && (matches!(checks, TaskCiChecks::All)
            || receipt
                .run
                .as_ref()
                .is_none_or(|run| run.event != "pull_request")
            || requirement(checks, &receipt.check)
                .and_then(|rule| rule.events.as_ref())
                .is_some_and(|events| events.iter().any(|event| event == "pull_request")))
}

fn refusal(
    receipt: &TaskCiReceipt,
    head: &str,
    rule: Option<&TaskCiRequirement>,
    allow_neutral: bool,
) -> Option<Refused> {
    if receipt.status != Status::Completed {
        return None;
    }
    if receipt.head != head
        || !match receipt.conclusion.as_deref() {
            Some("success") => true,
            Some("neutral" | "skipped") => allow_neutral,
            _ => false,
        }
    {
        return Some(Refused::Conclusion);
    }
    let actions = receipt.app.as_deref() == Some("github-actions");
    let requires_actions = rule.is_some_and(|rule| {
        rule.workflow.is_some()
            || rule.events.is_some()
            || rule.refs.is_some()
            || rule.runner.is_some()
    });
    if !actions {
        return requires_actions.then_some(Refused::App);
    }
    let Some(run) = &receipt.run else {
        return Some(Refused::Malformed);
    };
    if run.head != head {
        return Some(Refused::RunHead);
    }
    if requires_actions {
        let tail = format!("/actions/runs/{}", run.id);
        let origin = run
            .url
            .strip_prefix("https://github.com/")
            .and_then(|url| url.strip_suffix(&tail));
        if !origin.is_some_and(|repo| repo.eq_ignore_ascii_case(&run.repository)) {
            return Some(Refused::Repository);
        }
    }
    let rule = rule?;
    if rule
        .workflow
        .as_ref()
        .is_some_and(|workflow| workflow != &run.workflow)
    {
        return Some(Refused::Workflow);
    }
    if rule
        .events
        .as_ref()
        .is_some_and(|events| !events.contains(&run.event))
    {
        return Some(Refused::Event);
    }
    if rule.refs.as_ref().is_some_and(|refs| {
        !run.r#ref.as_ref().is_some_and(|branch| {
            refs.iter().any(|pattern| {
                pattern == branch
                    || pattern
                        .strip_suffix('*')
                        .filter(|prefix| prefix.ends_with('/'))
                        .is_some_and(|prefix| branch.starts_with(prefix))
            })
        })
    }) {
        return Some(Refused::Ref);
    }
    if let Some(expected) = &rule.runner {
        let matches = receipt.runner.as_ref().is_some_and(|runner| {
            let labels_match = expected.labels.as_ref().is_none_or(|labels| {
                labels.len() == runner.labels.len()
                    && labels.iter().all(|label| runner.labels.contains(label))
            });
            labels_match
                && (expected.hosted != Some(true)
                    || (runner.group.as_deref() == Some("GitHub Actions")
                        && runner
                            .name
                            .as_deref()
                            .and_then(|name| name.strip_prefix("GitHub Actions "))
                            .is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            })))
        });
        if !matches {
            return Some(Refused::Runner);
        }
    }
    None
}

pub(crate) struct CiResult {
    pub state: State,
    pub receipts: Vec<TaskCiReceipt>,
    failing_check: Option<u64>,
}

impl CiResult {
    fn without_receipts(state: State) -> Self {
        Self {
            state,
            receipts: Vec::new(),
            failing_check: None,
        }
    }

    pub(crate) fn final_receipt(&self) -> Option<&TaskCiReceipt> {
        match self.state {
            State::Passed => self
                .receipts
                .iter()
                .filter(|r| r.accepted)
                .max_by_key(|r| r.check_id),
            State::Failed => self.failing_check.map_or_else(
                || self.receipts.iter().max_by_key(|r| r.check_id),
                |id| self.receipts.iter().find(|r| r.check_id == id),
            ),
            _ => None,
        }
    }

    fn failed_since(&self) -> Option<i64> {
        if self.state != State::Failed {
            return None;
        }
        let receipt = self.final_receipt()?;
        chrono::DateTime::parse_from_rfc3339(&receipt.read_at)
            .ok()
            .map(|at| at.timestamp_millis())
    }
}

pub(crate) fn assess(head: &str, checks: &TaskCiChecks, rows: &[CiEvidence]) -> CiResult {
    assess_checks(head, checks, rows, None)
}

fn assess_checks(
    head: &str,
    checks: &TaskCiChecks,
    rows: &[CiEvidence],
    attempt: Option<&TaskWaitForAttempt>,
) -> CiResult {
    if matches!(checks, TaskCiChecks::None) {
        return CiResult::without_receipts(State::None);
    }
    let mut deciding = BTreeMap::new();
    for receipt in rows.iter().filter(|receipt| eligible(checks, receipt)) {
        deciding.entry(&receipt.check).or_insert(receipt);
    }
    let all = matches!(checks, TaskCiChecks::All);
    let mut failing_check = None::<u64>;
    let mut running = false;
    let mut success = false;
    let receipts = deciding
        .values()
        .map(|receipt| {
            let rule = requirement(checks, &receipt.check);
            if refusal(receipt, head, rule, all).is_some() {
                failing_check = Some(failing_check.unwrap_or(0).max(receipt.check_id));
            }
            running |= receipt.status != Status::Completed
                || (all
                    && receipt.run.is_some()
                    && !receipt.workflow.is_some_and(|run| {
                        run.completed
                            || attempt.is_some_and(|pinned| run.latest_attempt > pinned.attempt)
                    }));
            let mut receipt = receipt.receipt.clone();
            receipt.refused = refusal(&receipt, head, rule, false);
            receipt.accepted = receipt.status == Status::Completed && receipt.refused.is_none();
            receipt.superseded_by = None;
            success |= receipt.accepted;
            receipt
        })
        .collect::<Vec<_>>();
    let missing = receipts.is_empty()
        || match checks {
            TaskCiChecks::Required { required } => required
                .iter()
                .any(|rule| !deciding.contains_key(&rule.check)),
            _ => false,
        };
    let state = if failing_check.is_some() {
        State::Failed
    } else if missing {
        State::Missing
    } else if running {
        State::Running
    } else if !success {
        State::Failed
    } else {
        State::Passed
    };
    CiResult {
        state,
        receipts,
        failing_check,
    }
}

pub(crate) fn link_receipts(head: &str, checks: &TaskCiChecks, receipts: &mut [CiEvidence]) {
    receipts.sort_unstable_by_key(|r| Reverse(r.check_id));
    let mut newer = HashMap::new();
    for evidence in receipts {
        let receipt = &mut evidence.receipt;
        receipt.superseded_by = eligible(checks, receipt)
            .then(|| newer.insert(receipt.check.clone(), receipt.id.clone()))
            .flatten();
        receipt.refused = refusal(receipt, head, requirement(checks, &receipt.check), false);
        receipt.accepted = receipt.status == Status::Completed && receipt.refused.is_none();
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Target {
    project: String,
    head: String,
    scope: TaskWaitForChecks,
}

impl Target {
    fn new(project: &str, head: &str, scope: TaskWaitForChecks) -> Self {
        Self {
            project: project.into(),
            head: head.into(),
            scope,
        }
    }

    fn policy(&self, policy: TaskPolicy) -> TaskCiChecks {
        match self.scope {
            TaskWaitForChecks::Merge => policy.ci,
            TaskWaitForChecks::Handin => policy.handin.ci,
        }
    }
}

#[derive(Default)]
pub(crate) struct Reader {
    reads: Mutex<()>,
    observed: Mutex<HashMap<Target, Observation>>,
    waits: Mutex<Waits>,
    stopping: AtomicBool,
    updated: tokio::sync::Notify,
}

struct Observation {
    checks: TaskCiChecks,
    state: State,
    read: Instant,
    errors: u8,
    failed_since: Option<i64>,
    visible: Option<HashSet<u64>>,
    polled: bool,
}

impl Observation {
    fn summary(&self) -> State {
        if self.errors >= 3 {
            State::Unavailable
        } else {
            self.state
        }
    }

    fn due(&self, waiting: bool, at: i64, elapsed: Duration) -> bool {
        if !self.polled {
            return true;
        }
        if waiting || self.errors > 0 {
            return elapsed >= OPEN_PERIOD;
        }
        match self.state {
            State::Passed | State::None => false,
            State::Failed => self.failed_since.is_some_and(|failed| {
                at.saturating_sub(failed) < FAILED_WINDOW.as_millis() as i64
                    && elapsed >= FAILED_PERIOD
            }),
            _ => elapsed >= OPEN_PERIOD,
        }
    }
}

impl Reader {
    fn observe(
        &self,
        target: &Target,
        checks: &TaskCiChecks,
        read: Option<(State, HashSet<u64>)>,
        previous: &CiResult,
        background: bool,
    ) -> (State, bool) {
        let mut observed = self.observed.lock().expect("CI observations poisoned");
        let observation = observed
            .entry(target.clone())
            .or_insert_with(|| Observation {
                checks: checks.clone(),
                state: previous.state,
                read: Instant::now(),
                errors: 0,
                failed_since: previous.failed_since(),
                visible: None,
                polled: false,
            });
        let before = observation.summary();
        if &observation.checks != checks {
            observation.checks = checks.clone();
            observation.state = previous.state;
            observation.failed_since = previous.failed_since();
            observation.errors = 0;
            observation.visible = None;
        }
        observation.read = Instant::now();
        observation.polled = background;
        if let Some((state, visible)) = read {
            observation.state = state;
            observation.visible = Some(visible);
            observation.errors = 0;
            if state == State::Failed {
                observation.failed_since.get_or_insert_with(now);
            } else {
                observation.failed_since = None;
            }
        } else {
            observation.errors = observation.errors.saturating_add(1);
        }
        let after = observation.summary();
        (after, before != after)
    }

    pub(crate) fn task_state(
        &self,
        store: &Store,
        task: &mut TaskSummary,
    ) -> Result<(), StoreError> {
        if let Some(head) = &task.head
            && let Some(policy) = store.task_policy(&task.project_id)?
            && let Some(observed) = self
                .observed
                .lock()
                .expect("CI observations poisoned")
                .get(&Target::new(
                    &task.project_id,
                    head,
                    TaskWaitForChecks::Merge,
                ))
                .filter(|o| o.checks == policy.ci)
        {
            task.ci = observed.summary();
            store.settle_task_status(task)?;
        }
        Ok(())
    }
}

/// The shared hand-in and merge check. A failed fresh read always yields
/// Unavailable, even while the task's summary retains its last readable state.
pub(crate) fn read_fresh(
    service: &Service,
    project_id: &str,
    head: &str,
    scope: TaskWaitForChecks,
) -> CiResult {
    refresh(service, &Target::new(project_id, head, scope), false)
        .unwrap_or_else(|_| CiResult::without_receipts(State::Unavailable))
}

fn refresh(service: &Service, target: &Target, background: bool) -> Result<CiResult, ()> {
    let _serial = service.ci_receipts.reads.lock().expect("CI reads poisoned");
    let store = service.store_handle().ok_or(())?;
    let (project, checks, old) = {
        let store = store.lock().expect("store poisoned");
        let project = store
            .project(&target.project)
            .map_err(|_| ())?
            .filter(|p| p.removed_at.is_none())
            .ok_or(())?;
        let checks = target.policy(
            store
                .task_policy(&target.project)
                .map_err(|_| ())?
                .ok_or(())?,
        );
        if checks == TaskCiChecks::None {
            return Ok(CiResult::without_receipts(State::None));
        }
        let old = store
            .ci_evidence(&target.project, &target.head)
            .map_err(|_| ())?;
        (project, checks, old)
    };
    if !commit(&target.head) {
        return Err(());
    }
    service.ci.wait_for_read();
    let repository = service.with_git_context(&store, |context| {
        let turn = context.queue.enter(&project.common_dir).map_err(|_| ())?;
        if !matches!(
            verify_identity(context, &turn, &project),
            Ok(RepositoryIdentity::Unchanged)
        ) {
            return Err(());
        }
        origin_url(context.runner, project.canonical_path.as_path())?
            .as_deref()
            .and_then(github_repo)
            .map(str::to_owned)
            .ok_or(())
    });
    let at = now();
    let reading = repository.and_then(|repository| {
        let gh = Gh::connect(&service.platform).map_err(|_| ())?;
        let cached = if background { old.as_slice() } else { &[] };
        read(
            &gh,
            &repository,
            &target.project,
            &target.head,
            &checks,
            at,
            cached,
        )
    });
    let previous = assess(&target.head, &checks, &old);
    let before = service
        .ci_receipts
        .observed
        .lock()
        .expect("CI observations poisoned")
        .get(target)
        .filter(|o| o.checks == checks)
        .map_or(previous.state, Observation::summary);
    let mut store = store.lock().expect("store poisoned");
    let current = store.project(&target.project).map_err(|_| ())?.ok_or(())?;
    if current.removed_at.is_some()
        || current.canonical_path != project.canonical_path
        || current.common_dir_file_id != project.common_dir_file_id
        || current.file_id != project.file_id
        || store
            .task_policy(&target.project)
            .map_err(|_| ())?
            .map(|p| target.policy(p))
            .as_ref()
            != Some(&checks)
    {
        return Err(());
    }
    let publish = background && target.scope == TaskWaitForChecks::Merge;
    let result = match reading {
        Ok(mut receipts) => {
            let (result, events) = store
                .save_ci(
                    &target.project,
                    &target.head,
                    &checks,
                    &mut receipts,
                    at,
                    publish.then_some(before),
                )
                .map_err(|_| ())?;
            let visible = receipts.iter().map(|r| r.check_id).collect();
            service.ci_receipts.observe(
                target,
                &checks,
                Some((result.state, visible)),
                &previous,
                background,
            );
            for event in events {
                publish_ci_event(service, event);
            }
            result
        }
        Err(()) => {
            if background {
                let (state, changed) = service
                    .ci_receipts
                    .observe(target, &checks, None, &previous, background);
                if publish && changed {
                    for event in store
                        .ci_state_updates(&target.project, &target.head, state)
                        .map_err(|_| ())?
                    {
                        publish_ci_event(service, event);
                    }
                }
            }
            CiResult::without_receipts(State::Unavailable)
        }
    };
    service.ci_receipts.updated.notify_waiters();
    Ok(result)
}

/// Publish a CI event, keeping the status-only per-task comparison current.
fn publish_ci_event(service: &Service, event: crate::wire::events::SubscriptionData) {
    if let crate::wire::events::SubscriptionData::TaskUpdated(updated) = &event {
        crate::tasks::status::record_published(
            service,
            &updated.task.id,
            updated.task.status,
            updated.task.state,
        );
    }
    service.hub.publish(event, None);
}

fn poll(service: &Service) {
    let Ok(_active) = service.active_requests.try_read() else {
        return;
    };
    let Some(store) = service.store_handle() else {
        return;
    };
    let store = store.lock().expect("store poisoned");
    let Ok(open) = store.ci_open_heads() else {
        return;
    };
    let waits = service.ci_receipts.waits.lock().expect("CI waits poisoned");
    let mut targets: HashMap<_, _> = open
        .into_iter()
        .map(|(project, head)| {
            (
                Target {
                    project,
                    head,
                    scope: TaskWaitForChecks::Merge,
                },
                false,
            )
        })
        .collect();
    targets.extend(waits.targets.keys().cloned().map(|target| (target, true)));
    drop(waits);
    let mut observed = service
        .ci_receipts
        .observed
        .lock()
        .expect("CI observations poisoned");
    observed.retain(|target, observation| {
        targets.contains_key(target) || observation.read.elapsed() < FAILED_WINDOW
    });
    // Read the oldest eligible target first so a busy project cannot starve another.
    let at = now();
    let due = targets
        .into_iter()
        .filter_map(|(target, waiting)| {
            let policy = target.policy(store.task_policy(&target.project).ok()??);
            let read = observed.get(&target).filter(|o| o.checks == policy);
            (policy != TaskCiChecks::None
                && read.is_none_or(|o| o.due(waiting, at, o.read.elapsed())))
            .then_some((read.map(|o| o.read), target))
        })
        .min_by_key(|(at, _)| *at);
    drop(observed);
    drop(store);
    if let Some((_, target)) = due {
        let _ = refresh(service, &target, true);
    }
}

pub(crate) async fn poll_open_heads(service: std::sync::Weak<Service>) {
    let mut ticks = tokio::time::interval(crate::ci::REFRESH_INTERVAL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        let Some(core) = service.upgrade() else {
            return;
        };
        if tokio::task::spawn_blocking(move || poll(&core))
            .await
            .is_err()
        {
            return;
        }
    }
}

struct Condition {
    index: u64,
    target: Target,
    newer: Option<TaskCiReceipt>,
    attempt: Option<TaskWaitForAttempt>,
}

fn later_than(earlier: &TaskCiReceipt, candidate: &TaskCiReceipt) -> bool {
    match (&earlier.run, &candidate.run) {
        (Some(earlier), Some(candidate)) => {
            (candidate.id, candidate.attempt) > (earlier.id, earlier.attempt)
        }
        (None, _) => candidate.check_id > earlier.check_id,
        _ => false,
    }
}

fn attempt_checks(
    head: &str,
    checks: TaskCiChecks,
    receipts: &[CiEvidence],
    attempt: &TaskWaitForAttempt,
) -> TaskCiChecks {
    let TaskCiChecks::Required { required } = &checks else {
        return checks;
    };
    let receipts = receipts
        .iter()
        .filter(|r| r.head == head && eligible(&checks, r));
    let Some(run) = receipts
        .clone()
        .filter_map(|r| r.run.as_ref())
        .find(|run| run.id == attempt.run_id)
    else {
        return checks;
    };
    let required = required
        .iter()
        .filter(|rule| {
            let mut named = receipts
                .clone()
                .filter(|r| r.check == rule.check)
                .peekable();
            if let Some(workflow) = &rule.workflow {
                return workflow == &run.workflow
                    || named.any(|r| r.run.as_ref().is_some_and(|job| job.id == run.id));
            }
            // A name without evidence may still appear later in this workflow.
            named.peek().is_none()
                || named.any(|r| {
                    r.run
                        .as_ref()
                        .is_none_or(|job| job.id == run.id || job.workflow == run.workflow)
                })
        })
        .cloned()
        .collect();
    TaskCiChecks::Required { required }
}

fn exclude_stale_attempts(checks: &TaskCiChecks, receipts: &mut Vec<CiEvidence>) {
    let mut latest = HashMap::new();
    for evidence in receipts.iter().filter(|r| eligible(checks, r)) {
        if let Some(run) = &evidence.run {
            let attempt = evidence
                .workflow
                .map_or(run.attempt, |run| run.latest_attempt);
            latest
                .entry(run.id)
                .and_modify(|prior: &mut u64| *prior = (*prior).max(attempt))
                .or_insert(attempt);
        }
    }
    // Never fall back to another older receipt for a check whose deciding job
    // belongs to a superseded attempt.
    let mut names = HashSet::new();
    receipts.retain(|evidence| {
        eligible(checks, evidence)
            && names.insert(evidence.check.clone())
            && evidence
                .run
                .as_ref()
                .is_none_or(|run| latest[&run.id] == run.attempt)
    });
}

impl Condition {
    fn result(
        &self,
        store: &Store,
        reader: &Reader,
    ) -> Result<Option<EventWaitResultMetItem>, TaskFault> {
        let policy = store
            .task_policy(&self.target.project)
            .map_err(|_| internal())?
            .ok_or_else(internal)?;
        let mut checks = self.target.policy(policy);
        if checks == TaskCiChecks::None {
            return Err(ci_not_required());
        }
        let mut receipts = store
            .ci_evidence(&self.target.project, &self.target.head)
            .map_err(|_| internal())?;
        if let Some(attempt) = &self.attempt {
            checks = attempt_checks(&self.target.head, checks, &receipts, attempt);
            receipts.retain(|r| {
                r.run
                    .as_ref()
                    .is_some_and(|run| run.id == attempt.run_id && run.attempt == attempt.attempt)
            });
        } else if let Some(observed) = reader
            .observed
            .lock()
            .expect("CI observations poisoned")
            .get(&self.target)
            .filter(|o| o.checks == checks)
        {
            if !matches!(observed.summary(), State::Passed | State::Failed) {
                return Ok(None);
            }
            if let Some(visible) = &observed.visible {
                receipts.retain(|r| visible.contains(&r.check_id));
            }
        }
        if self.newer.is_some() && self.attempt.is_none() {
            exclude_stale_attempts(&checks, &mut receipts);
        }
        let result = assess_checks(&self.target.head, &checks, &receipts, self.attempt.as_ref());
        if let Some(newer) = &self.newer
            && !result.receipts.iter().any(|r| {
                r.check == newer.check && r.status == Status::Completed && later_than(newer, r)
            })
        {
            return Ok(None);
        }
        let state = match result.state {
            State::Passed => EventWaitResultMetItemCiState::Passed,
            State::Failed => EventWaitResultMetItemCiState::Failed,
            _ => return Ok(None),
        };
        Ok(Some(EventWaitResultMetItem {
            index: self.index,
            ci: Some(EventWaitResultMetItemCi {
                head: self.target.head.clone(),
                state,
                receipts: result.receipts,
            }),
            message: None,
        }))
    }
}

fn ci_not_required() -> TaskFault {
    error(
        ErrorCode::Conflict,
        "This project does not require CI for the selected check",
        false,
        json!({"reason": "ci_not_required"}),
    )
}

#[derive(Default)]
struct Waits {
    count: usize,
    targets: HashMap<Target, usize>,
}

pub(crate) struct CiWait {
    service: Arc<Service>,
    conditions: Vec<Condition>,
    deadline: tokio::time::Instant,
}

impl Drop for CiWait {
    fn drop(&mut self) {
        let mut waits = self
            .service
            .ci_receipts
            .waits
            .lock()
            .expect("CI waits poisoned");
        waits.count -= 1;
        for condition in &self.conditions {
            let target = &condition.target;
            if let Some(count) = waits.targets.get_mut(target) {
                *count -= 1;
                if *count == 0 {
                    waits.targets.remove(target);
                }
            }
        }
    }
}

pub(crate) fn prepare_wait(
    service: &Arc<Service>,
    caller: &Caller,
    args: &EventWaitArgs,
) -> Result<CiWait, TaskFault> {
    let store = service.store_handle().ok_or_else(internal)?;
    let mut conditions = Vec::with_capacity(args.r#for.len());
    for (index, condition) in args.r#for.iter().enumerate() {
        let TaskWaitFor::Ci {
            project_id,
            head,
            checks,
            newer_than,
            attempt,
        } = condition
        else {
            return Err(super::unsupported());
        };
        let source = super::policy::source(service, &store, caller, "event.wait", project_id)?;
        let mut store = store.lock().expect("store poisoned");
        let project = super::project(&store, caller, "event.wait", project_id)?;
        let (policy, initialize) = super::policy::load(&store, &project, source.as_ref())?;
        let target = Target::new(project_id, head, checks.unwrap_or(TaskWaitForChecks::Merge));
        if target.policy(policy.clone()) == TaskCiChecks::None {
            return Err(ci_not_required());
        }
        let newer = newer_than
            .as_ref()
            .map(|id| {
                store
                    .ci_history(project_id, head)
                    .map_err(|_| internal())?
                    .into_iter()
                    .find(|r| &r.id == id)
                    .ok_or_else(|| {
                        super::invalid(
                            &format!("/args/for/{index}/newer_than"),
                            "Choose a CI receipt of this project and commit",
                        )
                    })
            })
            .transpose()?;
        if initialize {
            store
                .put_task_policy(project_id, &policy)
                .map_err(|_| internal())?;
        }
        conditions.push(Condition {
            index: index as u64,
            target,
            newer,
            attempt: attempt.clone(),
        });
    }
    let mut waits = service.ci_receipts.waits.lock().expect("CI waits poisoned");
    if waits.count >= 256 {
        return Err(error(
            ErrorCode::Unavailable,
            "Too many open waits",
            true,
            json!({"dependency":"wait_slots"}),
        ));
    }
    waits.count += 1;
    for condition in &conditions {
        *waits.targets.entry(condition.target.clone()).or_default() += 1;
    }
    Ok(CiWait {
        service: service.clone(),
        conditions,
        deadline: tokio::time::Instant::now() + Duration::from_millis(args.wait_ms),
    })
}

impl Reader {
    pub(crate) fn stop(&self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Release);
        self.updated.notify_waiters();
    }
}

impl CiWait {
    pub(crate) async fn finish(
        self,
        connection: ConnectionId,
    ) -> Result<EventWaitResult, TaskFault> {
        let reader = &self.service.ci_receipts;
        let store = self.service.store_handle().ok_or_else(internal)?;
        loop {
            let updated = reader.updated.notified();
            tokio::pin!(updated);
            updated.as_mut().enable();
            if reader.stopping.load(std::sync::atomic::Ordering::Acquire)
                || !self.service.hub.is_open(connection)
            {
                return Err(Fault::ShuttingDown.into_error());
            }
            let met = {
                let store = store.lock().expect("store poisoned");
                self.conditions
                    .iter()
                    .filter_map(|condition| condition.result(&store, reader).transpose())
                    .collect::<Result<Vec<_>, _>>()?
            };
            let state = if !met.is_empty() {
                Some(EventWaitResultState::Met)
            } else if tokio::time::Instant::now() >= self.deadline {
                Some(EventWaitResultState::Timeout)
            } else {
                None
            };
            if let Some(state) = state {
                return Ok(EventWaitResult {
                    state,
                    met,
                    messages: Vec::new(),
                    now: timestamp(now()),
                });
            }
            tokio::select! {
                _ = updated => {}
                _ = tokio::time::sleep_until(self.deadline.min(tokio::time::Instant::now() + Duration::from_secs(1))) => {}
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
