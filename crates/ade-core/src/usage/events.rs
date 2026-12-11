//! `usage.changed` (usage.md 5.6): the commits of a project's usage, coalesced.
//!
//! A commit at time t publishes at once when the project had no event in the
//! `usage_event_ms` before t. Otherwise it is held, and every commit held for
//! the project goes out as one event at the previous event's time plus
//! `usage_event_ms`. A project's events are thus at least that far apart.
//!
//! A held batch belongs to its slot, whether or not the flusher has run by then: a commit that
//! comes after the slot's time first sends the held batch, and is judged on its own against that
//! publication. The spacing is measured from the time an event is actually published, so a late
//! flusher never lets two events of a project out together or closer than the interval. A commit
//! never publishes more than one event. Events are delivered in the order the coalescer decided
//! them: the caller holds [`Coalescer::ordered`] from the decision to the publish.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use crate::{store::UsageCommit, supervisor::timestamp, wire::usage::UsageChangedData};

/// The longest the flusher sleeps before it looks again.
const NAP: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
struct Project {
    last_event_at: Option<i64>,
    held: Option<Held>,
}

#[derive(Debug)]
struct Held {
    first_hour: i64,
    last_hour: i64,
    accounts: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    projects: HashMap<String, Project>,
    running: bool,
}

pub(crate) struct Coalescer {
    interval_ms: AtomicI64,
    state: Mutex<State>,
    /// Held from a decision to its publish, so events leave in the order they were decided.
    delivery: Mutex<()>,
    wake: Condvar,
}

/// What a commit led to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Commit {
    /// Publish this event now: the commit's own, or the held batch whose slot had come.
    pub(crate) publish: Option<UsageChangedData>,
    /// Something is held for the project's next slot.
    pub(crate) held: bool,
}

fn event(project: &str, held: Held) -> UsageChangedData {
    UsageChangedData {
        project_id: project.to_owned(),
        first_hour: timestamp(held.first_hour),
        last_hour: timestamp(held.last_hour),
        account_ids: held.accounts.into_iter().collect(),
    }
}

impl Default for Coalescer {
    fn default() -> Self {
        Self::new(10_000)
    }
}

impl Coalescer {
    pub(crate) fn new(interval_ms: i64) -> Self {
        Self {
            interval_ms: AtomicI64::new(interval_ms),
            state: Mutex::default(),
            delivery: Mutex::new(()),
            wake: Condvar::new(),
        }
    }

    pub(crate) fn set_interval(&self, interval_ms: i64) {
        self.interval_ms.store(interval_ms, Ordering::Relaxed);
    }

    fn interval(&self) -> i64 {
        self.interval_ms.load(Ordering::Relaxed)
    }

    /// The order of delivery: hold it from calling [`Self::commit`] or [`Self::take_due`] until
    /// the events they return are published.
    pub(crate) fn ordered(&self) -> MutexGuard<'_, ()> {
        self.delivery.lock().expect("usage delivery poisoned")
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("usage events poisoned")
    }

    /// A commit of the project's usage at `now`.
    pub(crate) fn commit(&self, commit: &UsageCommit, now: i64) -> Commit {
        let interval = self.interval();
        let mut state = self.lock();
        let project = state.projects.entry(commit.project_id.clone()).or_default();
        let incoming = Held {
            first_hour: commit.first_hour,
            last_hour: commit.last_hour,
            accounts: commit.account_id.iter().cloned().collect(),
        };
        let mut publish = None;
        // The slot of a held batch has come: the batch goes out now, not merged with this
        // commit, and the next slot is an interval after this publication.
        if let Some(last) = project.last_event_at
            && project.held.is_some()
            && last + interval <= now
        {
            let held = project.held.take().expect("checked above");
            project.last_event_at = Some(now);
            publish = Some(event(&commit.project_id, held));
        }
        if let Some(held) = &mut project.held {
            held.first_hour = held.first_hour.min(incoming.first_hour);
            held.last_hour = held.last_hour.max(incoming.last_hour);
            held.accounts.extend(incoming.accounts);
            return Commit {
                publish,
                held: true,
            };
        }
        if publish.is_none()
            && project
                .last_event_at
                .is_none_or(|last| now.saturating_sub(last) >= interval)
        {
            project.last_event_at = Some(now);
            publish = Some(event(&commit.project_id, incoming));
            return Commit {
                publish,
                held: false,
            };
        }
        project.held = Some(incoming);
        drop(state);
        self.wake.notify_all();
        Commit {
            publish,
            held: true,
        }
    }

    /// The held events whose slot has come at `now`. Each takes `now`, the time it is published,
    /// as the project's last event, so the next slot is a whole interval after it.
    pub(crate) fn take_due(&self, now: i64) -> Vec<UsageChangedData> {
        let interval = self.interval();
        let mut state = self.lock();
        let mut due = Vec::new();
        for (id, project) in &mut state.projects {
            let Some(last) = project.last_event_at else {
                continue;
            };
            if project.held.is_some() && last + interval <= now {
                let held = project.held.take().expect("checked above");
                project.last_event_at = Some(now);
                due.push(event(id, held));
            }
        }
        due.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        due
    }

    /// The time of the earliest slot with something held.
    #[cfg(test)]
    pub(crate) fn next_due(&self) -> Option<i64> {
        let interval = self.interval();
        self.lock()
            .projects
            .values()
            .filter(|project| project.held.is_some())
            .filter_map(|project| project.last_event_at.map(|last| last + interval))
            .min()
    }

    /// Claim the flusher thread; false when one is running.
    pub(crate) fn claim_flusher(&self) -> bool {
        let mut state = self.lock();
        !std::mem::replace(&mut state.running, true)
    }

    pub(crate) fn release_flusher_after_failure(&self) {
        self.lock().running = false;
    }

    /// Sleep until a slot is due, a commit is held or a nap ends. `None`: nothing is held.
    pub(crate) fn wait(&self, now: impl Fn() -> i64) -> Option<()> {
        let interval = self.interval();
        let mut state = self.lock();
        let next = state
            .projects
            .values()
            .filter(|project| project.held.is_some())
            .filter_map(|project| project.last_event_at.map(|last| last + interval))
            .min();
        let Some(next) = next else {
            // Released under the lock that saw nothing held, so a commit that holds next starts a new flusher.
            state.running = false;
            return None;
        };
        let wait = u64::try_from(next - now()).unwrap_or(0);
        if wait > 0 {
            let _ = self
                .wake
                .wait_timeout(state, Duration::from_millis(wait).min(NAP));
        }
        Some(())
    }
}

#[cfg(test)]
mod tests;
