//! Where one request spent its time, for the log line of a merge check (logging.md 3.4).
//!
//! A merge check runs on the thread that answers its request: it waits for its turn to read CI,
//! starts `gh` and Git and waits for each of them there. So the figures are kept for that thread,
//! and a request that is not measured adds nothing.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

thread_local! {
    static PARTS: Cell<Option<Parts>> = const { Cell::new(None) };
}

/// What a part of a request is spent on.
#[derive(Clone, Copy)]
pub(crate) enum Part {
    /// The wait for the turn to read CI: one reader at a time, and the time between two reads.
    CiTurn,
    /// One `gh` process.
    GitHub,
    /// One Git process.
    Git,
}

/// The time and the number of processes of a measured request so far.
#[derive(Clone, Copy, Default)]
pub(crate) struct Parts {
    pub(crate) ci_turn: Duration,
    pub(crate) github: Duration,
    pub(crate) github_calls: u32,
    pub(crate) git: Duration,
    pub(crate) git_calls: u32,
}

/// Measures this thread from its start to its end. A meter inside another one measures for itself
/// and gives the thread back as it found it.
pub(crate) struct Meter {
    before: Option<Parts>,
}

impl Meter {
    pub(crate) fn start() -> Self {
        Self {
            before: PARTS.replace(Some(Parts::default())),
        }
    }

    pub(crate) fn parts(&self) -> Parts {
        PARTS.get().unwrap_or_default()
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        PARTS.set(self.before);
    }
}

/// Counts the time from its start to its end as `part`, when this thread is measured.
pub(crate) struct Spent {
    part: Part,
    since: Instant,
}

impl Spent {
    pub(crate) fn on(part: Part) -> Self {
        Self {
            part,
            since: Instant::now(),
        }
    }
}

impl Drop for Spent {
    fn drop(&mut self) {
        let Some(mut parts) = PARTS.get() else {
            return;
        };
        let spent = self.since.elapsed();
        match self.part {
            Part::CiTurn => parts.ci_turn += spent,
            Part::GitHub => {
                parts.github += spent;
                parts.github_calls += 1;
            }
            Part::Git => {
                parts.git += spent;
                parts.git_calls += 1;
            }
        }
        PARTS.set(Some(parts));
    }
}
