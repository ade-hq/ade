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

use crate::{
    ci::origin_url_with,
    git::{RepositoryIdentity, git, verify_identity_with},
    hosts::{CommitChecks, HostError, Operation},
    ipc::{Caller, error, internal},
    store::{Store, StoreError},
    strictness::{Commits, merge_checks},
    supervisor::{Service, now},
    wire::{
        common::ErrorCode,
        events::SubscriptionData,
        tasks::{
            EventWaitArgs, EventWaitResultMetItem, EventWaitResultMetItemCi,
            EventWaitResultMetItemCiState, TaskCiChecks, TaskCiReceipt,
            TaskCiReceiptRefused as Refused, TaskCiReceiptStatus as Status, TaskCiRequirement,
            TaskCiState as State, TaskPolicy, TaskSummary, TaskWaitFor, TaskWaitForAttempt,
            TaskWaitForChecks,
        },
    },
};

use super::TaskFault;

mod poll_git;
pub(crate) use poll_git::ClosingRead;
mod silent;
pub(crate) mod standing;

const OPEN_PERIOD: Duration = Duration::from_secs(60);
const FAILED_PERIOD: Duration = Duration::from_secs(300);
const FAILED_WINDOW: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct CiEvidence {
    #[serde(flatten)]
    pub receipt: TaskCiReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workflow: Option<WorkflowReading>,
    /// Absent in a receipt saved before the times were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) times: Option<standing::CheckTimes>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct WorkflowReading {
    pub latest_attempt: u64,
    pub completed: bool,
}

impl Deref for CiEvidence {
    type Target = TaskCiReceipt;

    fn deref(&self) -> &Self::Target {
        &self.receipt
    }
}

pub(crate) fn commit(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) fn includes(policy: &TaskCiChecks, name: &str) -> bool {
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
    /// Why the state is `none` although checks are asked for: the repository has none.
    pub no_checks: bool,
    pub receipts: Vec<TaskCiReceipt>,
    failing_check: Option<u64>,
}

impl CiResult {
    fn without_receipts(state: State) -> Self {
        Self {
            state,
            no_checks: false,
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

/// The newest eligible receipt of each check, by name.
fn deciding<'a>(
    checks: &TaskCiChecks,
    rows: &'a [CiEvidence],
) -> BTreeMap<&'a str, &'a CiEvidence> {
    let mut deciding = BTreeMap::new();
    for receipt in rows.iter().filter(|receipt| eligible(checks, receipt)) {
        deciding.entry(receipt.check.as_str()).or_insert(receipt);
    }
    deciding
}

/// A check that may still change. With mode `all` a finished job waits for the
/// other jobs of its workflow run.
fn unfinished(receipt: &CiEvidence, all: bool, attempt: Option<&TaskWaitForAttempt>) -> bool {
    receipt.status != Status::Completed
        || (all
            && receipt.run.is_some()
            && !receipt.workflow.is_some_and(|run| {
                run.completed || attempt.is_some_and(|pinned| run.latest_attempt > pinned.attempt)
            }))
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
    let deciding = deciding(checks, rows);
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
            running |= unfinished(receipt, all, attempt);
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
                .any(|rule| !deciding.contains_key(rule.check.as_str())),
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
        no_checks: false,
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

    /// None as long as the project has no policy. Whether a hand-in needs its checks, the step of
    /// its own task says before it asks, so here they are the policy's.
    fn checks(&self, commits: &mut Commits<'_>) -> Result<Option<TaskCiChecks>, StoreError> {
        match self.scope {
            TaskWaitForChecks::Merge => commits.merge_checks(&self.project, &self.head),
            TaskWaitForChecks::Handin => Ok(commits
                .policy(&self.project)?
                .map(|policy| policy.handin.ci.clone())),
        }
    }

    fn checks_now(&self, store: &Store) -> Result<Option<TaskCiChecks>, StoreError> {
        self.checks(&mut Commits::one(store, &self.project, &self.head)?)
    }

    /// Whether only a step can ask for the checks, since the project's policy asks for none.
    fn by_step(&self, policy: &TaskPolicy) -> bool {
        self.scope == TaskWaitForChecks::Merge && policy.ci == TaskCiChecks::None
    }
}

#[derive(Default)]
pub(crate) struct Reader {
    reads: Mutex<()>,
    poll_git: poll_git::InFlight,
    observed: Mutex<HashMap<Target, Observation>>,
    standing: Mutex<HashMap<Target, standing::Seen>>,
    silent: Mutex<silent::Memory>,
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
                .filter(|o| o.checks == merge_checks(&policy, task))
        {
            task.ci = observed.summary();
            store.settle_task_status(task)?;
        }
        self.show_ci(store, task)
    }

    /// By the last reading of the commit.
    fn has_no_checks(&self, target: &Target) -> bool {
        let silent = self.silent.lock().expect("CI memory poisoned");
        silent.has(target)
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

/// The same for the last commit of a merge, whose other members can ask for more than the tasks
/// that offer it.
pub(crate) fn read_for_merge(
    service: &Service,
    project_id: &str,
    head: &str,
    checks: &TaskCiChecks,
) -> CiResult {
    let target = Target::new(project_id, head, TaskWaitForChecks::Merge);
    refresh_checks(service, &target, false, Some(checks), None)
        .unwrap_or_else(|_| CiResult::without_receipts(State::Unavailable))
}

fn refresh(service: &Service, target: &Target, background: bool) -> Result<CiResult, ()> {
    refresh_checks(service, target, background, None, None)
}

/// What the core reads on its own.
#[cfg(test)]
pub(crate) fn read_in_background(service: &Service, project_id: &str, head: &str) -> CiResult {
    let target = Target::new(project_id, head, TaskWaitForChecks::Merge);
    refresh(service, &target, true).unwrap()
}

/// `asked`: what the caller already holds and compares again itself. Else the target's own.
fn refresh_checks(
    service: &Service,
    target: &Target,
    background: bool,
    asked: Option<&TaskCiChecks>,
    poll_reason: Option<poll_git::Reason>,
) -> Result<CiResult, ()> {
    let wanted = |store: &Store| match asked {
        Some(checks) => Ok(checks.clone()),
        None => target.checks_now(store).map_err(|_| ())?.ok_or(()),
    };
    let _serial = service.ci_receipts.reads.lock().expect("CI reads poisoned");
    let store = service.store_handle().ok_or(())?;
    let (project, checks, by_step, old) = {
        let store = store.lock().expect("store poisoned");
        let project = store
            .project(&target.project)
            .map_err(|_| ())?
            .filter(|p| p.removed_at.is_none())
            .ok_or(())?;
        let policy = store
            .task_policy(&target.project)
            .map_err(|_| ())?
            .ok_or(())?;
        let checks = wanted(&store)?;
        if checks == TaskCiChecks::None {
            return Ok(CiResult::without_receipts(State::None));
        }
        let by_step = target.by_step(&policy);
        let old = store
            .ci_evidence(&target.project, &target.head)
            .map_err(|_| ())?;
        (project, checks, by_step, old)
    };
    if !commit(&target.head) {
        return Err(());
    }
    service.ci.wait_for_read();
    let poll_read = poll_reason.map(|reason| poll_git::Read {
        service,
        store: &store,
        target,
        project: &project,
        reason,
    });
    let read = |cwd: &std::path::Path, args: &[&str]| match &poll_read {
        Some(poll_read) => poll_read.run(cwd, args),
        None => git(&service.git, cwd, args),
    };
    let binding = service.with_git_context(&store, |context| {
        let turn = context
            .queue
            .enter(&project.common_dir)
            .map_err(|_| HostError::ProviderUnavailable)?;
        match verify_identity_with(context, &turn, &project, &read) {
            Ok(RepositoryIdentity::Unchanged) => {}
            Ok(_) => return Err(HostError::Stale),
            Err(_) => return Err(HostError::ProviderUnavailable),
        }
        let remote = origin_url_with(project.canonical_path.as_path(), &read)
            .map_err(|()| HostError::ProviderUnavailable)?;
        Ok(service.hosts.bind("origin", remote.as_deref()))
    });
    let at = now();
    let publish = background && target.scope == TaskWaitForChecks::Merge;
    let mut no_checks = false;
    let reading = binding.and_then(|binding| {
        let operation = Operation::ReadCommitChecks;
        if by_step && !service.hosts.supports(binding.as_ref(), operation) {
            return Ok(None);
        }
        let reading = service.hosts.read_commit_checks(
            &service.platform,
            binding.as_ref(),
            CommitChecks {
                project_id: &target.project,
                head: &target.head,
                policy: &checks,
                at,
                cached: if background { &old } else { &[] },
            },
        )?;
        if checks == TaskCiChecks::All
            && reading.receipts.is_empty()
            && old.is_empty()
            && let Some(binding) = &binding
            && silent::expected(
                service,
                &store,
                &|args| read(project.canonical_path.as_path(), args),
                binding,
                target,
                at,
                background,
            ) == Ok(false)
        {
            no_checks = true;
            return Ok(None);
        }
        let standing = binding.filter(|_| publish).map(|binding| {
            standing::read(service, &store, &binding, target, &checks, &reading, at)
        });
        Ok(Some((reading.receipts, standing)))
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
        || poll_read
            .as_ref()
            .is_some_and(|read| !read.eligible(&store))
        || wanted(&store)? != checks
    {
        return Err(());
    }
    if reading.is_ok() {
        let silent = &service.ci_receipts.silent;
        let mut silent = silent.lock().expect("CI memory poisoned");
        silent.note(target, no_checks);
    }
    let result = match reading {
        Ok(Some((mut receipts, standing))) => {
            let (result, mut events) = store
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
            let shown = standing
                .as_ref()
                .is_some_and(|found| service.ci_receipts.stand(target, &checks, found));
            for stalled in standing.iter().flatten().filter(|found| found.stalled()) {
                let stall = store.stall_notices(&target.project, &target.head, stalled, at);
                events.extend(stall.map_err(|_| ())?);
            }
            // A new author or PM is told of the same result, and the task
            // names the roles that were told.
            let told = events
                .iter()
                .any(|event| matches!(event, SubscriptionData::MailUpdated(_)));
            let updated = events
                .iter()
                .any(|event| matches!(event, SubscriptionData::TaskUpdated(_)));
            if (shown || told) && !updated {
                let state = store.ci_state_updates(&target.project, &target.head, result.state);
                events.extend(state.map_err(|_| ())?);
            }
            for event in events {
                publish_ci_event(service, &store, event);
            }
            result
        }
        unread => {
            // Nothing to wait for: the repository has no checks, or a step asks for those of an
            // origin where adehq reads none (strictness.md 2).
            let nothing = unread.is_ok().then(|| (State::None, HashSet::new()));
            let state = if nothing.is_some() {
                State::None
            } else {
                State::Unavailable
            };
            if background || nothing.is_some() {
                let (state, changed) = service
                    .ci_receipts
                    .observe(target, &checks, nothing, &previous, background);
                if publish && changed {
                    for event in store
                        .ci_state_updates(&target.project, &target.head, state)
                        .map_err(|_| ())?
                    {
                        publish_ci_event(service, &store, event);
                    }
                }
            }
            CiResult {
                no_checks,
                ..CiResult::without_receipts(state)
            }
        }
    };
    service.ci_receipts.updated.notify_waiters();
    Ok(result)
}

/// Publish a CI event, keeping the status-only per-task comparison current.
fn publish_ci_event(service: &Service, store: &Store, event: SubscriptionData) {
    if let SubscriptionData::TaskUpdated(updated) = &event {
        crate::tasks::status::record_published(
            service,
            &updated.task.id,
            updated.task.status,
            updated.task.state,
        );
    }
    super::mail::publish(service, store, event);
}

fn poll(service: &Service) {
    let Ok(_active) = service.active_requests.try_read() else {
        return;
    };
    let Some(store) = service.store_handle() else {
        return;
    };
    let store = store.lock().expect("store poisoned");
    let (Ok(open), Ok(mut commits)) = (store.ci_open_heads(), Commits::all(&store)) else {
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
                (poll_git::Reason::OpenTask, false),
            )
        })
        .collect();
    for target in waits.targets.keys() {
        targets
            .entry(target.clone())
            .or_insert((poll_git::Reason::ExplicitWait, false))
            .1 = true;
    }
    drop(waits);
    let mut observed = service
        .ci_receipts
        .observed
        .lock()
        .expect("CI observations poisoned");
    observed.retain(|target, observation| {
        targets.contains_key(target) || observation.read.elapsed() < FAILED_WINDOW
    });
    service
        .ci_receipts
        .standing
        .lock()
        .expect("CI standings poisoned")
        .retain(|target, _| observed.contains_key(target));
    service
        .ci_receipts
        .silent
        .lock()
        .expect("CI memory poisoned")
        .retain(|target| observed.contains_key(target));
    // Read the oldest eligible target first so a busy project cannot starve another.
    let at = now();
    let due = targets
        .into_iter()
        .filter_map(|(target, (reason, waiting))| {
            let checks = target.checks(&mut commits).ok()??;
            let read = observed.get(&target).filter(|o| o.checks == checks);
            (checks != TaskCiChecks::None
                && read.is_none_or(|o| o.due(waiting, at, o.read.elapsed())))
            .then_some((read.map(|o| o.read), target, reason))
        })
        .min_by_key(|(at, _, _)| *at);
    drop(observed);
    drop(commits);
    drop(store);
    if let Some((_, target, reason)) = due {
        let _ = refresh_checks(service, &target, true, None, Some(reason));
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
        let mut checks = self
            .target
            .checks_now(store)
            .map_err(|_| internal())?
            .ok_or_else(internal)?;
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
            match observed.summary() {
                State::Passed | State::Failed => {}
                State::None if reader.has_no_checks(&self.target) => return Err(no_checks()),
                State::None => return Err(ci_not_required()),
                _ => return Ok(None),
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

fn no_checks() -> TaskFault {
    error(
        ErrorCode::Conflict,
        "This repository has no checks",
        false,
        json!({"reason": "no_checks"}),
    )
}

#[derive(Default)]
struct Waits {
    targets: HashMap<Target, usize>,
}

/// The `ci` conditions of one open wait. Their commits are read while it is open.
pub(crate) struct CiWait {
    service: Arc<Service>,
    conditions: Vec<Condition>,
}

impl Drop for CiWait {
    fn drop(&mut self) {
        let mut waits = self
            .service
            .ci_receipts
            .waits
            .lock()
            .expect("CI waits poisoned");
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

impl CiWait {
    /// The conditions that hold now.
    pub(crate) fn met(&self, store: &Store) -> Result<Vec<EventWaitResultMetItem>, TaskFault> {
        self.conditions
            .iter()
            .filter_map(|condition| {
                condition
                    .result(store, &self.service.ci_receipts)
                    .transpose()
            })
            .collect()
    }
}

pub(crate) fn prepare_wait(
    service: &Arc<Service>,
    caller: &Caller,
    args: &EventWaitArgs,
) -> Result<CiWait, TaskFault> {
    let store = service.store_handle().ok_or_else(internal)?;
    let mut conditions = Vec::new();
    for (index, condition) in args.r#for.iter().enumerate() {
        let TaskWaitFor::Ci {
            project_id,
            head,
            checks,
            newer_than,
            attempt,
        } = condition
        else {
            continue;
        };
        let source = super::policy::source(service, &store, caller, "event.wait", project_id)?;
        let mut store = store.lock().expect("store poisoned");
        let project = super::project(&store, caller, "event.wait", project_id)?;
        let (policy, initialize) = super::policy::load(&store, &project, source.as_ref())?;
        if initialize {
            store
                .put_task_policy(project_id, &policy)
                .map_err(|_| internal())?;
        }
        let target = Target::new(project_id, head, checks.unwrap_or(TaskWaitForChecks::Merge));
        let asked = target.checks_now(&store).map_err(|_| internal())?;
        if asked.is_none_or(|checks| checks == TaskCiChecks::None) {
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
        conditions.push(Condition {
            index: index as u64,
            target,
            newer,
            attempt: attempt.clone(),
        });
    }
    let mut waits = service.ci_receipts.waits.lock().expect("CI waits poisoned");
    for condition in &conditions {
        *waits.targets.entry(condition.target.clone()).or_default() += 1;
    }
    Ok(CiWait {
        service: service.clone(),
        conditions,
    })
}

impl Reader {
    pub(crate) fn closing_read<'a>(
        &self,
        tasks: impl Iterator<Item = &'a serde_json::Value>,
    ) -> Option<ClosingRead> {
        self.closing_read_observed(tasks, |_, _| {})
    }

    pub(crate) fn closing_read_observed<'a>(
        &self,
        mut tasks: impl Iterator<Item = &'a serde_json::Value>,
        observe: impl FnOnce(Option<(&str, &str)>, bool),
    ) -> Option<ClosingRead> {
        self.poll_git.closing(
            |project, head| {
                tasks.any(|task| {
                    task["project_id"].as_str() == Some(project)
                        && task["head"].as_str() == Some(head)
                })
            },
            observe,
        )
    }

    pub(crate) fn stop(&self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Release);
        self.updated.notify_waiters();
    }

    /// Signalled when a reading changed what a `ci` condition may say.
    pub(crate) fn updated(&self) -> &tokio::sync::Notify {
        &self.updated
    }
}

#[cfg(test)]
use crate::{
    hosts::test_support::{Gh, read},
    supervisor::timestamp,
};
#[cfg(test)]
use uuid::Uuid;

#[cfg(test)]
pub(crate) mod tests;
