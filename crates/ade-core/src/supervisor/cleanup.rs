//! The folders of finished tasks, as the core looks after them by itself (core-ipc.md 4.4.9).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use chrono::DateTime;
use tokio::{
    sync::Notify,
    time::{MissedTickBehavior, interval, sleep},
};

use super::{Service, now};
use crate::{
    git,
    store::{DAY, Store},
    wire::{tasks::TaskSummary, worktrees::CleanupPass},
};

/// From `ready` to the first pass: the person's agents come back first.
const START: Duration = Duration::from_secs(600);
/// How often the core looks for projects that are due. It counts by the clock, so a computer that
/// was asleep catches up.
const LOOK: Duration = Duration::from_secs(60);
/// A project that could not be read, on a disk that is not there for example.
const TRY_AGAIN: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub(crate) struct Cleanup {
    waiting: Mutex<Waiting>,
    asked: Notify,
    #[cfg(test)]
    start: std::sync::OnceLock<Duration>,
}

/// The projects that wait for a pass, each with the moment from which it may have one.
#[derive(Default)]
struct Waiting(HashMap<String, Instant>);

impl Waiting {
    /// A task closed: the project does not wait for its next try.
    fn closed(&mut self, project: &str, now: Instant) {
        let at = self.0.entry(project.to_owned()).or_insert(now);
        *at = now.min(*at);
    }

    /// The last pass is a day old, or its try failed and a later one is set.
    fn due(&mut self, project: String, now: Instant) {
        self.0.entry(project).or_insert(now);
    }

    /// A close that came during the try still counts.
    fn failed(&mut self, project: String, now: Instant) {
        self.0.entry(project).or_insert(now + TRY_AGAIN);
    }

    fn next(&mut self, now: Instant) -> Option<String> {
        let (project, _) = self
            .0
            .iter()
            .filter(|(_, at)| **at <= now)
            .min_by_key(|(_, at)| **at)?;
        let project = project.clone();
        self.0.remove(&project);
        Some(project)
    }
}

impl Cleanup {
    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().expect("cleanup set poisoned")
    }

    fn start(&self) -> Duration {
        #[cfg(test)]
        if let Some(start) = self.start.get() {
            return *start;
        }
        START
    }

    /// Calls `pass` for one project after another until it says that none is left: with `true`,
    /// after the start and then every minute, it first looks for projects that are due, and with
    /// `false` it only takes those that a close put into the set.
    async fn schedule<F: Future<Output = bool>>(&self, mut pass: impl FnMut(bool) -> F) {
        sleep(self.start()).await;
        let mut minute = interval(LOOK);
        minute.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let mut look = tokio::select! {
                _ = minute.tick() => true,
                () = self.asked.notified() => false,
            };
            while pass(look).await {
                look = false;
            }
        }
    }
}

/// Runs from `ready` until the core stops. The one place that starts a pass, so there is never a
/// second one beside it.
pub(super) async fn run(service: Weak<Service>, cleanup: Arc<Cleanup>) {
    cleanup
        .schedule(|look| {
            let service = service.clone();
            // Git and the disk can take minutes.
            let pass = tokio::task::spawn_blocking(move || {
                service
                    .upgrade()
                    .is_some_and(|service| service.next_cleanup_pass(look))
            });
            async move { pass.await.unwrap_or(false) }
        })
        .await;
}

/// Whether a day has passed since the last pass. After a clock change it can lie in the future.
fn is_due(last: Option<&CleanupPass>, now: i64) -> bool {
    let at = last.and_then(|pass| DateTime::parse_from_rfc3339(&pass.at).ok());
    at.is_none_or(|at| {
        let at = at.timestamp_millis();
        at > now || now - at > DAY
    })
}

impl Service {
    /// The task is closed and its roles were put away, as far as that went. A pass writes the
    /// record of a folder that got none here.
    pub(crate) fn record_close(&self, store: &Mutex<Store>, task: &TaskSummary) {
        let Some(worktree) = &task.worktree_id else {
            return;
        };
        let written = self.with_git_context(store, |context| git::record_close(context, worktree));
        if written.is_err() {
            self.trace("worktree.close_record_failed");
        }
    }

    /// After a close, once its record is written. Any number of closes ask for one pass.
    pub(crate) fn ask_cleanup(&self, tasks: &[TaskSummary]) {
        let now = Instant::now();
        let mut waiting = self.cleanup.waiting();
        for task in tasks {
            waiting.closed(&task.project_id, now);
        }
        drop(waiting);
        self.cleanup.asked.notify_one();
    }

    /// False when no project waits, or when the core is stopping.
    fn next_cleanup_pass(&self, look: bool) -> bool {
        let stopping = || self.pty.check_stopping().is_err();
        let Some(store) = self.store_handle().filter(|_| !stopping()) else {
            return false;
        };
        if look {
            self.look_for_due_projects(&store);
        }
        let Some(project) = self.cleanup.waiting().next(Instant::now()) else {
            return false;
        };
        let settings = || self.cleanup_settings(&project);
        let watch = git::Watch {
            settings: &settings,
            stopping: &stopping,
        };
        let pass = self.with_git_context(&store, |context| {
            git::cleanup_pass(context, &project, &watch)
        });
        if pass.is_err() {
            self.trace("worktree.cleanup_pass_failed");
            // A folder that is away and a project taken out of the list give the same error. Only
            // the first has a next try.
            let row = store.lock().expect("store poisoned").project(&project);
            if !row.is_ok_and(|row| row.is_none_or(|row| row.removed_at.is_some())) {
                self.cleanup.waiting().failed(project, Instant::now());
            }
        }
        true
    }

    fn look_for_due_projects(&self, store: &Mutex<Store>) {
        let store = store.lock().expect("store poisoned");
        let projects = store.projects(false).unwrap_or_default();
        let due = projects.into_iter().filter(|project| {
            // One that cannot be read counts as none.
            let last = store.cleanup_pass(&project.id).ok().flatten();
            is_due(last.as_ref(), now())
        });
        let mut waiting = self.cleanup.waiting();
        for project in due {
            waiting.due(project.id, Instant::now());
        }
    }
}

#[cfg(test)]
impl Service {
    /// The first pass does not wait for its ten minutes.
    pub(crate) fn clean_up_from_the_start(&self) {
        self.cleanup.start.set(Duration::ZERO).expect("new service");
    }

    /// How long the project still waits for its next pass, when it is in the set.
    pub(crate) fn cleanup_waits(&self, project: &str) -> Option<Duration> {
        let waiting = self.cleanup.waiting();
        let at = waiting.0.get(project)?;
        Some(at.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests;
