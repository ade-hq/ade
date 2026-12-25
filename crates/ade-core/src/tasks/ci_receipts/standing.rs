//! CI that stands still or waits for a person (tasks.md 5.3). Everything is
//! counted from the times GitHub gives, so a restart changes nothing.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::{CiEvidence, Reader, State, Status, Target, assess, deciding, unfinished};
use crate::{
    hosts::ProjectBinding,
    store::{Store, StoreError},
    strictness::merge_checks,
    supervisor::{Service, timestamp},
    wire::tasks::{
        TaskCiChecks, TaskCiReason, TaskCiRequirement, TaskCiStanding,
        TaskCiStandingState as Standstill, TaskNoticeRun, TaskState, TaskSummary,
        TaskWaitForChecks,
    },
};

/// The least time without a change after which CI counts as stalled.
const LEAST_MS: i64 = 60 * 60 * 1000;
/// How long a listing of the commit's runs is used again. A new stall always
/// asks for a fresh one before anybody is told.
const RUNS_MS: i64 = 10 * 60 * 1000;

/// The times of a finished check, kept in its receipt for the later ones.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct CheckTimes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    /// The longest check of the same run: what a later check of it waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_longest_ms: Option<i64>,
}

impl CheckTimes {
    pub(crate) fn took_ms(&self) -> Option<i64> {
        took(
            millis(self.started_at.as_deref()),
            millis(self.completed_at.as_deref()),
        )
    }
}

/// A time of GitHub's answer. A missing one stays missing.
pub(crate) fn millis(time: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(time?)
        .ok()
        .map(|at| at.timestamp_millis())
        .filter(|at| *at > 0)
}

pub(crate) fn took(started: Option<i64>, completed: Option<i64>) -> Option<i64> {
    Some(completed? - started?).filter(|took| *took >= 0)
}

/// What one reading of a commit says of its checks.
pub(crate) struct CommitReading {
    pub receipts: Vec<CiEvidence>,
    pub suites: Vec<Suite>,
}

/// The checks of one suite, those the policy does not name included. A
/// workflow run has one suite for all its attempts.
#[derive(Default)]
pub(crate) struct Suite {
    pub id: Option<u64>,
    pub checks: Vec<u64>,
    /// A check waits for a protection rule of its environment.
    pub waiting: bool,
    /// When a check last appeared, started or finished.
    pub changed: Option<i64>,
    pub longest_ms: Option<i64>,
}

/// A workflow run of the commit that is not finished or waits for a person.
#[derive(Clone)]
pub(crate) struct RunReading {
    pub id: u64,
    pub attempt: u64,
    pub suite: Option<u64>,
    pub workflow: String,
    pub event: String,
    pub started: Option<i64>,
    pub url: String,
    pub held: Option<Held>,
}

#[derive(Clone, Copy)]
pub(crate) enum Held {
    /// `can_approve` is GitHub's word on the signed-in user, when it gives one.
    Person { can_approve: Option<bool> },
    /// A timer or another app: nobody can be asked, and nothing hangs.
    Rule,
}

/// One attempt that stands still, or waits for a person.
#[derive(Clone, PartialEq)]
pub(crate) struct Standing {
    pub view: TaskCiStanding,
    pub since: i64,
    pub check_id: Option<u64>,
    pub run: Option<TaskNoticeRun>,
}

impl Standing {
    pub(crate) fn stalled(&self) -> bool {
        self.view.state != Standstill::Approval
    }
}

/// The last evaluation of a commit, with the runs it was made from.
pub(super) struct Seen {
    checks: TaskCiChecks,
    /// When the runs were asked for, also when GitHub did not answer.
    pub(super) asked: i64,
    answered: bool,
    /// The last answer.
    runs: Vec<RunReading>,
    found: Vec<Standing>,
}

type History<'a> = &'a dyn Fn(&str) -> Vec<CiEvidence>;

/// The larger of an hour and twice the longest of these checks in the
/// project's last results. A check that has not appeared waits for the others
/// of its run, so there the longest of the run counts.
fn limit(open: &[&CiEvidence], missing: &[&str], history: History<'_>) -> i64 {
    let own = open
        .iter()
        .flat_map(|receipt| history(&receipt.check))
        .filter_map(|earlier| earlier.times.as_ref()?.took_ms());
    let of_run = missing
        .iter()
        .flat_map(|check| history(check))
        .filter_map(|earlier| earlier.times.as_ref()?.run_longest_ms);
    let longest = own.chain(of_run).max().unwrap_or(0);
    LEAST_MS.max(longest.saturating_mul(2))
}

/// The newest unfinished run a missing check belongs to: by the workflow its
/// rule names, else by the one that produced it before in this project. A run
/// of an event the rule does not take can never give the check.
fn run_of(rule: &TaskCiRequirement, runs: &[RunReading], history: History<'_>) -> Option<u64> {
    let workflow = rule.workflow.clone().or_else(|| {
        history(&rule.check)
            .into_iter()
            .find_map(|earlier| Some(earlier.receipt.run?.workflow))
    })?;
    runs.iter()
        .filter(|run| run.workflow == workflow)
        .filter(|run| match &rule.events {
            Some(events) => events.contains(&run.event),
            None => run.event != "pull_request",
        })
        .map(|run| run.id)
        .max()
}

/// The checks of one attempt that are not finished.
struct Attempt<'a> {
    run: Option<&'a RunReading>,
    suite: Option<&'a Suite>,
    open: Vec<&'a CiEvidence>,
    missing: Vec<&'a str>,
}

impl Attempt<'_> {
    fn standing(
        &self,
        history: History<'_>,
        link: &dyn Fn(u64) -> Option<String>,
        at: i64,
    ) -> Option<Standing> {
        let of = |status: fn(Status) -> bool| {
            self.open
                .iter()
                .copied()
                .filter(move |receipt| status(receipt.status))
        };
        let first = |status: fn(Status) -> bool| of(status).min_by_key(|receipt| receipt.check_id);
        let started = first(|status| matches!(status, Status::Running | Status::Unknown));
        let (receipt, check, state) = if let Some(receipt) = started {
            (Some(receipt), receipt.check.as_str(), Standstill::NoChange)
        } else if let Some(receipt) = first(|status| status == Status::Queued) {
            (
                Some(receipt),
                receipt.check.as_str(),
                Standstill::NotStarted,
            )
        } else if let Some(check) = self.missing.first() {
            (None, *check, Standstill::NotStarted)
        } else {
            // With mode `all` a run can be open after its last check.
            let receipt = of(|status| status == Status::Completed).max_by_key(|r| r.check_id)?;
            (Some(receipt), receipt.check.as_str(), Standstill::NoChange)
        };
        let since = self
            .suite
            .and_then(|suite| suite.changed)
            .max(self.run.and_then(|run| run.started))?;
        let held = self
            .run
            .and_then(|run| run.held)
            .filter(|_| started.is_none());
        let (state, can_approve) = match held {
            Some(Held::Person { can_approve }) => (Standstill::Approval, can_approve),
            Some(Held::Rule) => return None,
            None if at - since > limit(&self.open, &self.missing, history) => (state, None),
            None => return None,
        };
        let check_id = receipt.map(|receipt| receipt.check_id);
        let url = match self.run {
            Some(run) => run.url.clone(),
            None => link(check_id?)?,
        };
        Some(Standing {
            view: TaskCiStanding {
                state,
                check: check.to_owned(),
                since: timestamp(since),
                url,
                can_approve,
            },
            since,
            check_id,
            run: self.run.map(|run| TaskNoticeRun {
                id: run.id,
                attempt: run.attempt,
            }),
        })
    }
}

pub(crate) fn evaluate(
    checks: &TaskCiChecks,
    reading: &CommitReading,
    runs: &[RunReading],
    history: History<'_>,
    link: &dyn Fn(u64) -> Option<String>,
    at: i64,
) -> Vec<Standing> {
    let all = matches!(checks, TaskCiChecks::All);
    let decided = deciding(checks, &reading.receipts);
    let open: Vec<_> = decided
        .values()
        .copied()
        .filter(|receipt| unfinished(receipt, all, None))
        .collect();
    let mut attempts = Vec::new();
    for run in runs {
        let suite = reading
            .suites
            .iter()
            .find(|suite| suite.id.is_some() && suite.id == run.suite);
        let belongs = |receipt: &CiEvidence| {
            suite.is_some_and(|suite| suite.checks.contains(&receipt.check_id))
                || receipt.run.as_ref().is_some_and(|job| job.id == run.id)
        };
        let missing = match checks {
            TaskCiChecks::Required { required } => required
                .iter()
                .filter(|rule| !decided.contains_key(rule.check.as_str()))
                .filter(|rule| run_of(rule, runs, history) == Some(run.id))
                .map(|rule| rule.check.as_str())
                .collect(),
            // No check stands for the run, so its workflow file does.
            TaskCiChecks::All if !reading.receipts.iter().any(belongs) => {
                vec![run.workflow.as_str()]
            }
            _ => Vec::new(),
        };
        attempts.push(Attempt {
            run: Some(run),
            suite,
            open: open.iter().copied().filter(|r| belongs(r)).collect(),
            missing,
        });
    }
    // The checks of another app have no workflow run.
    for suite in &reading.suites {
        attempts.push(Attempt {
            run: None,
            suite: Some(suite),
            open: open
                .iter()
                .copied()
                .filter(|receipt| receipt.app.as_deref() != Some("github-actions"))
                .filter(|receipt| suite.checks.contains(&receipt.check_id))
                .collect(),
            missing: Vec::new(),
        });
    }
    attempts
        .iter()
        .filter_map(|attempt| attempt.standing(history, link, at))
        .collect()
}

/// Whether the commit's runs have to be asked for: a check has not appeared,
/// or one is about to be called stalled.
fn asks_for_runs(
    checks: &TaskCiChecks,
    reading: &CommitReading,
    history: History<'_>,
    at: i64,
) -> bool {
    let decided = deciding(checks, &reading.receipts);
    let missing = match checks {
        TaskCiChecks::Required { required } => required
            .iter()
            .any(|rule| !decided.contains_key(rule.check.as_str())),
        _ => decided.is_empty(),
    };
    let all = matches!(checks, TaskCiChecks::All);
    missing
        || decided
            .values()
            .copied()
            .filter(|receipt| unfinished(receipt, all, None))
            .any(|receipt| {
                reading
                    .suites
                    .iter()
                    .find(|suite| suite.checks.contains(&receipt.check_id))
                    .and_then(|suite| suite.changed)
                    .is_none_or(|since| {
                        at - since > LEAST_MS && at - since > limit(&[receipt], &[], history)
                    })
            })
}

/// What stands still on the commit now. Without an answer about the runs
/// nothing new is found, and what was known stays while its checks do.
pub(super) fn read(
    service: &Service,
    store: &Mutex<Store>,
    binding: &ProjectBinding,
    target: &Target,
    checks: &TaskCiChecks,
    reading: &CommitReading,
    at: i64,
) -> Vec<Standing> {
    let history = |check: &str| {
        store
            .lock()
            .expect("store poisoned")
            .ci_check_history(&target.project, check)
            .unwrap_or_default()
    };
    let state = assess(&target.head, checks, &reading.receipts).state;
    if !matches!(state, State::Running | State::Missing)
        || !asks_for_runs(checks, reading, &history, at)
    {
        return Vec::new();
    }
    let link = |id| service.hosts.check_web_link(binding, id).ok();
    let known = service.ci_receipts.with_seen(target, checks, |seen| {
        Some((
            seen.asked,
            seen.answered,
            seen.runs.clone(),
            seen.found.clone(),
        ))
    });
    let (asked, answered, runs, told) = known.unwrap_or_default();
    let known = |runs: &[RunReading]| {
        evaluate(checks, reading, runs, &history, &link, at)
            .into_iter()
            .partition::<Vec<_>, _>(|standing| told.contains(standing))
    };
    if at - asked < RUNS_MS {
        let (found, new) = known(&runs);
        if new.is_empty() || !answered {
            return found;
        }
    }
    let waiting: Vec<_> = reading
        .suites
        .iter()
        .filter(|suite| suite.waiting)
        .filter_map(|suite| suite.id)
        .collect();
    let answer = service
        .hosts
        .read_commit_runs(&service.platform, binding, &target.head, &waiting);
    let answered = answer.is_ok();
    let runs = answer.unwrap_or(runs);
    let (mut found, new) = known(&runs);
    if answered {
        found.extend(new);
    }
    service
        .ci_receipts
        .standing
        .lock()
        .expect("CI standings poisoned")
        .insert(
            target.clone(),
            Seen {
                checks: checks.clone(),
                asked: at,
                answered,
                runs,
                // `stand` takes over what was found once the reading is saved.
                found: told,
            },
        );
    found
}

/// What a task shows when more than one attempt stands: first what the user
/// can end alone, then the oldest stall.
fn shown(found: &[Standing]) -> Option<&TaskCiStanding> {
    found
        .iter()
        .min_by_key(|standing| {
            let rank = match (standing.stalled(), standing.view.can_approve) {
                (false, Some(true)) => 0,
                (true, _) => 1,
                (false, _) => 2,
            };
            (rank, standing.since)
        })
        .map(|standing| &standing.view)
}

impl Reader {
    fn with_seen<T>(
        &self,
        target: &Target,
        checks: &TaskCiChecks,
        read: impl FnOnce(&Seen) -> Option<T>,
    ) -> Option<T> {
        self.standing
            .lock()
            .expect("CI standings poisoned")
            .get(target)
            .filter(|seen| &seen.checks == checks)
            .and_then(read)
    }

    /// Keep what was found, and say whether a task shows something else now.
    pub(super) fn stand(&self, target: &Target, checks: &TaskCiChecks, found: &[Standing]) -> bool {
        let mut standing = self.standing.lock().expect("CI standings poisoned");
        let Some(seen) = standing.get_mut(target) else {
            return false;
        };
        let before = shown(&seen.found).cloned();
        if &seen.checks == checks {
            seen.found = found.to_vec();
        } else {
            standing.remove(target);
        }
        before.as_ref() != shown(found)
    }

    /// Put on the task what stands still on its commit, who was told of failed
    /// or stalled CI, and why nothing is waited for although checks are asked
    /// for. Nobody is looked up for any other task.
    pub(crate) fn show_ci(&self, store: &Store, task: &mut TaskSummary) -> Result<(), StoreError> {
        task.ci_reason = None;
        task.ci_standing = None;
        task.ci_told = None;
        if task.state == TaskState::Open
            && let Some(head) = &task.head
            && let Some(policy) = store.task_policy(&task.project_id)?
        {
            let target = Target::new(&task.project_id, head, TaskWaitForChecks::Merge);
            let checks = merge_checks(&policy, task);
            if task.ci == State::None && checks == TaskCiChecks::All && self.has_no_checks(&target)
            {
                task.ci_reason = Some(TaskCiReason::NoChecks);
            }
            task.ci_standing = self.with_seen(&target, &checks, |seen| shown(&seen.found).cloned());
            let stalled = task
                .ci_standing
                .as_ref()
                .is_some_and(|standing| standing.state != Standstill::Approval);
            if stalled || task.ci == State::Failed {
                task.ci_told = Some(store.ci_told(&task.project_id, &task.id)?);
            }
        }
        Ok(())
    }
}
