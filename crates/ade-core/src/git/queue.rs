use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use ade_platform::CanonicalPath;
use serde_json::json;
use uuid::Uuid;

use super::{Error, error, internal};

/// The shared FIFO for Git work and terminal holder reservations (§4.4.7).
#[derive(Default)]
pub struct RepositoryQueue {
    waiting: Mutex<HashMap<CanonicalPath, VecDeque<Uuid>>>,
    advanced: Condvar,
}

/// The holder of a turn for one common directory (§4.4.7). Releases it on drop.
pub struct RepositoryTurn<'a> {
    queue: &'a RepositoryQueue,
    common_dir: CanonicalPath,
}

impl RepositoryQueue {
    #[cfg(test)]
    pub(super) fn queued(&self, common_dir: &CanonicalPath) -> usize {
        self.waiting
            .lock()
            .unwrap()
            .get(common_dir)
            .map_or(0, VecDeque::len)
    }

    /// Reserve a turn for the canonical common directory (§4.4.7).
    pub fn enter(&self, common_dir: &CanonicalPath) -> Result<RepositoryTurn<'_>, Error> {
        self.enter_with_timeout(common_dir, Duration::from_secs(60))
    }

    pub(super) fn enter_with_timeout(
        &self,
        common_dir: &CanonicalPath,
        timeout: Duration,
    ) -> Result<RepositoryTurn<'_>, Error> {
        let deadline = Instant::now() + timeout;
        let ticket = Uuid::now_v7();
        let mut waiting = self.waiting.lock().map_err(|_| internal())?;
        waiting
            .entry(common_dir.clone())
            .or_default()
            .push_back(ticket);
        loop {
            let line = waiting.get_mut(common_dir).ok_or_else(internal)?;
            if line.front() == Some(&ticket) {
                return Ok(RepositoryTurn {
                    queue: self,
                    common_dir: common_dir.clone(),
                });
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                line.retain(|queued| *queued != ticket);
                return Err(error(
                    "timeout",
                    "Repository queue timed out",
                    json!({
                        "what": "repo_queue",
                        "after_ms": timeout.as_millis() as u64,
                    }),
                ));
            }
            (waiting, _) = self
                .advanced
                .wait_timeout(waiting, remaining)
                .map_err(|_| internal())?;
        }
    }
}

impl RepositoryTurn<'_> {
    pub(super) fn matches(&self, queue: &RepositoryQueue, common_dir: &CanonicalPath) -> bool {
        std::ptr::eq(self.queue, queue) && self.common_dir == *common_dir
    }
}

impl Drop for RepositoryTurn<'_> {
    fn drop(&mut self) {
        let Ok(mut waiting) = self.queue.waiting.lock() else {
            return;
        };
        if let Some(line) = waiting.get_mut(&self.common_dir) {
            line.pop_front();
            if line.is_empty() {
                waiting.remove(&self.common_dir);
            }
        }
        self.queue.advanced.notify_all();
    }
}
