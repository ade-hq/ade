//! The rate limit behind status-only `task.updated` events (tasks.md 7.4).
//!
//! Pure decision logic with an explicit clock, so a test can drive time. A
//! change emits at once (the leading edge); further changes within the next
//! second are coalesced into one deferred event that [`Coalescer::flush`]
//! releases once the second has passed. At most one event per second per task.

use std::collections::HashMap;
use std::sync::Mutex;

/// One second, in the milliseconds the clock uses.
pub const COALESCE_MS: i64 = 1_000;

#[derive(Default)]
pub struct Coalescer {
    entries: Mutex<HashMap<String, Entry>>,
    /// The holder's last working state per terminal, to notify only when the
    /// agent's state actually changed and not on a title or attach publish.
    working: Mutex<HashMap<String, bool>>,
}

#[derive(Clone, Copy)]
struct Entry {
    last_emit: i64,
    pending: bool,
}

impl Coalescer {
    /// A status change arrived. Returns true when the event emits now (the
    /// leading edge); otherwise it is deferred until [`Self::flush`] is due.
    pub fn observe(&self, task_id: &str, at: i64) -> bool {
        let mut entries = self.entries.lock().expect("task status coalescer poisoned");
        match entries.get_mut(task_id) {
            Some(entry) if at.saturating_sub(entry.last_emit) < COALESCE_MS => {
                entry.pending = true;
                false
            }
            Some(entry) => {
                entry.last_emit = at;
                entry.pending = false;
                true
            }
            None => {
                entries.insert(
                    task_id.to_owned(),
                    Entry {
                        last_emit: at,
                        pending: false,
                    },
                );
                true
            }
        }
    }

    /// The tasks whose deferred event is now due; each is marked emitted.
    pub fn flush(&self, at: i64) -> Vec<String> {
        let mut entries = self.entries.lock().expect("task status coalescer poisoned");
        let mut due = Vec::new();
        for (id, entry) in entries.iter_mut() {
            if entry.pending && at.saturating_sub(entry.last_emit) >= COALESCE_MS {
                entry.last_emit = at;
                entry.pending = false;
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

    /// True when the terminal's holder working state flipped since last seen.
    pub fn working_changed(&self, terminal_id: &str, working: bool) -> bool {
        let mut states = self.working.lock().expect("task status coalescer poisoned");
        match states.get(terminal_id) {
            Some(&last) if last == working => false,
            _ => {
                states.insert(terminal_id.to_owned(), working);
                true
            }
        }
    }
}
