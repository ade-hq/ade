//! Types one line into a role tab at rest and watches for the prompt report
//! that proves it (control.md 7.2, steps 3 and 4). The mail nudge uses it, and
//! `terminal.send` will.

use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::{
    claude::Generation,
    wire::agents::{AdapterReportSource, ReportArgs},
};

use super::{Manager, rest::Rest};

/// Between the line and its carriage return, so a client takes the two as
/// typing and Enter and not as one paste.
const BEFORE_RETURN: Duration = Duration::from_millis(300);

/// A typed line that waits for its proof.
pub(crate) struct Submission {
    terminal: String,
    generation: u64,
    marker: String,
    source: bool,
    confirmed: AtomicBool,
}

impl Submission {
    /// The generation reported a prompt that holds the marker.
    pub(crate) fn confirmed(&self) -> bool {
        self.confirmed.load(Ordering::Acquire)
    }

    /// Whether this generation reports prompts at all.
    pub(crate) fn has_source(&self) -> bool {
        self.source
    }
}

pub(super) type Submissions = std::sync::Mutex<Vec<Weak<Submission>>>;

impl Manager {
    /// Type `line` and a carriage return as one queued input item, only into a
    /// tab at rest and only when no input arrived since that was judged. Call it
    /// under the store lock that `adapter` was read under. `None`: nothing was
    /// typed.
    pub(crate) fn type_line(
        &self,
        terminal: &str,
        adapter: &Generation,
        line: &str,
        marker: String,
    ) -> Option<Arc<Submission>> {
        let process = self
            .get(terminal)?
            .running()
            .filter(|process| process.generation == adapter.generation)?;
        // Read before the judgement, so input that arrives during it refuses.
        let last_write = process.writer.last_write();
        if !matches!(self.role_rest(terminal, adapter), Rest::Ready { .. }) {
            return None;
        }
        let submission = Arc::new(Submission {
            terminal: terminal.into(),
            generation: adapter.generation,
            marker,
            source: adapter.reports_enabled(),
            confirmed: AtomicBool::new(false),
        });
        {
            let mut submissions = self.submissions.lock().expect("PTY submissions poisoned");
            submissions.retain(|held| held.strong_count() > 0);
            submissions.push(Arc::downgrade(&submission));
        }
        process
            .writer
            .type_if_unchanged(
                last_write,
                line.as_bytes().to_vec(),
                BEFORE_RETURN,
                b"\r".to_vec(),
            )
            .then_some(submission)
    }

    /// A verified report of a generation: its prompt may hold a marker.
    pub(super) fn observe_submission(&self, report: &ReportArgs) {
        if report.truncated
            || report.source != AdapterReportSource::ClaudeHook
            || report.event.as_deref() != Some("UserPromptSubmit")
        {
            return;
        }
        let Some(prompt) = report
            .payload
            .get("prompt")
            .and_then(|value| value.as_str())
        else {
            return;
        };
        for submission in self
            .submissions
            .lock()
            .expect("PTY submissions poisoned")
            .iter()
            .filter_map(Weak::upgrade)
        {
            if submission.terminal == report.terminal_id
                && submission.generation == report.generation
                && prompt.contains(&submission.marker)
            {
                submission.confirmed.store(true, Ordering::Release);
            }
        }
    }
}
