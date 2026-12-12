//! The rate limit behind status-only `task.updated` events (tasks.md 7.4).
//!
//! Pure decision logic with an explicit clock, so a test can drive time. A
//! change emits at once (the leading edge); further changes within the next
//! second are coalesced into one deferred event. The caller releases a deferred
//! event with [`Coalescer::flush_one`] at the due time returned by
//! [`Observed::DeferNew`] (its own one-shot timer), or with [`Coalescer::flush`].
//! At most one event per second per task.

use std::collections::HashMap;
use std::sync::Mutex;

/// One second, in the milliseconds the clock uses.
pub const COALESCE_MS: i64 = 1_000;

#[derive(Default)]
pub struct Coalescer {
    entries: Mutex<HashMap<String, Entry>>,
}

#[derive(Clone, Copy)]
struct Entry {
    last_emit: i64,
    pending: bool,
    /// A one-shot release is already scheduled for this task.
    timer: bool,
}

/// What a change notification decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    /// Emit now (the leading edge, or a change after the second passed).
    Emit,
    /// Deferred; schedule a one-shot release at this time (milliseconds).
    DeferNew(i64),
    /// Deferred; a one-shot release is already scheduled.
    DeferExisting,
}

impl Coalescer {
    /// A status change arrived for the task.
    pub fn observe(&self, task_id: &str, at: i64) -> Observed {
        let mut entries = self.entries.lock().expect("task status coalescer poisoned");
        match entries.get_mut(task_id) {
            Some(entry) if at.saturating_sub(entry.last_emit) < COALESCE_MS => {
                entry.pending = true;
                if entry.timer {
                    Observed::DeferExisting
                } else {
                    entry.timer = true;
                    Observed::DeferNew(entry.last_emit + COALESCE_MS)
                }
            }
            Some(entry) => {
                entry.last_emit = at;
                entry.pending = false;
                entry.timer = false;
                Observed::Emit
            }
            None => {
                entries.insert(
                    task_id.to_owned(),
                    Entry {
                        last_emit: at,
                        pending: false,
                        timer: false,
                    },
                );
                Observed::Emit
            }
        }
    }

    /// Release one task's deferred event if it is due. Returns whether it
    /// emitted. Called by the task's one-shot timer at the due time.
    pub fn flush_one(&self, task_id: &str, at: i64) -> bool {
        let mut entries = self.entries.lock().expect("task status coalescer poisoned");
        let Some(entry) = entries.get_mut(task_id) else {
            return false;
        };
        entry.timer = false;
        if entry.pending && at.saturating_sub(entry.last_emit) >= COALESCE_MS {
            entry.last_emit = at;
            entry.pending = false;
            true
        } else {
            false
        }
    }

    /// The tasks whose deferred event is now due; each is marked emitted.
    /// Test-only batch release; production uses one-shot timers (`flush_one`).
    #[cfg(test)]
    pub fn flush(&self, at: i64) -> Vec<String> {
        let mut entries = self.entries.lock().expect("task status coalescer poisoned");
        let mut due = Vec::new();
        for (id, entry) in entries.iter_mut() {
            if entry.pending && at.saturating_sub(entry.last_emit) >= COALESCE_MS {
                entry.last_emit = at;
                entry.pending = false;
                entry.timer = false;
                due.push(id.clone());
            }
        }
        due
    }

    pub fn remove(&self, task_id: &str) {
        self.entries
            .lock()
            .expect("task status coalescer poisoned")
            .remove(task_id);
    }
}
