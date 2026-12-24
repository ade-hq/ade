//! What the turns of a generation left running in its tab (tasks.md 2.4, point 3), for a client
//! that does not say it: the tab's processes against those from before the first turn.

use std::{sync::OnceLock, time::Instant};

use ade_platform::ProcessIdentity;

use super::*;
use crate::agents::turn_end::Left;

/// A process that has just ended a turn's work, or a hook's own, is gone at the next look.
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 250 } else { 5_000 });

#[derive(Default)]
pub(super) struct TurnProcesses {
    /// Those from before the first turn. `None` inside when they could not be read in time.
    before: OnceLock<Option<Vec<ProcessIdentity>>>,
    next_look: Mutex<Option<Instant>>,
}

/// Whether the client sends this report before the first request of a turn (`Some(true)`), only
/// once a turn runs (`Some(false)`), or at any time.
fn begins_turn(report: &ReportArgs) -> Option<bool> {
    use AdapterReportSource::{AntigravityHook, ClaudeHook, CodexHook, CodexNotify, QwenHook};
    match (report.source, report.event.as_deref()?) {
        (ClaudeHook | QwenHook, "UserPromptSubmit")
        // Codex and Antigravity start their session with the first message.
        | (AntigravityHook, "SessionStart" | "PreInvocation")
        | (CodexHook, "SessionStart") => Some(true),
        (ClaudeHook | QwenHook, "SessionStart" | "SessionEnd" | "Notification")
        | (AntigravityHook, "statusline") => None,
        (ClaudeHook | QwenHook | AntigravityHook | CodexHook | CodexNotify, _) => Some(false),
        _ => None,
    }
}

impl Running {
    /// Called for each report as it comes, before anything waits for a lock: the client runs its
    /// first tool only after an answer of the model.
    pub(super) fn note_first_turn(&self, report: &ReportArgs) {
        if self.turn_processes.before.get().is_some()
            || report.generation != self.generation
            || self.agent.as_ref().map(|agent| agent.client()) != Some(report.source.client())
        {
            return;
        }
        // Codex's report of a finished turn has no event name.
        let begins = if report.source == AdapterReportSource::CodexNotify {
            Some(false)
        } else {
            begins_turn(report)
        };
        let Some(begins) = begins else {
            return;
        };
        self.turn_processes.before.get_or_init(|| {
            // A list that is not whole still has the client itself; an empty one saw nothing.
            let members = begins.then(|| self.tree.members().ok()).flatten()?;
            (members.complete || !members.processes.is_empty()).then_some(members.processes)
        });
    }

    /// What the turns left running, beside the processes in `waits` and the shells above them.
    pub(super) fn left_by_turns(&self, waits: &[u32]) -> Left {
        let Some(Some(before)) = self.turn_processes.before.get() else {
            return Left::Unread;
        };
        let Ok(now) = self.tree.members() else {
            return Left::Unread;
        };
        if now.processes.is_empty() && !now.complete {
            return Left::Unread;
        }
        let mut left = now.processes;
        left.retain(|one| !before.contains(one));
        for wait in waits {
            let mut above = Some(*wait);
            while let Some(at) = above.and_then(|pid| left.iter().position(|one| one.pid == pid)) {
                above = self.tree.parent(left.swap_remove(at).pid);
            }
        }
        match (left.is_empty(), now.complete) {
            (false, _) => Left::Work,
            (true, true) => Left::Nothing,
            (true, false) => Left::NoneSeen,
        }
    }

    /// Whether the client says that it stands idle: Claude Code by its notification, Codex by its
    /// report of a finished turn.
    pub(super) fn reported_idle(&self, adapter: &crate::claude::Generation) -> (bool, bool) {
        let last_input = self.writer.last_write();
        let session = &adapter.binding.session;
        (
            adapter.confirmed_idle(last_input),
            session.verification == AdapterVerification::Verified
                && self.turn_ended(last_input, session),
        )
    }

    /// Looks at the processes after a turn whose client does not say whether work goes on. The
    /// caller holds the tab's lifecycle lock, so no report changes the turn meanwhile.
    pub(super) fn look_at_processes(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        terminal: &str,
    ) -> std::result::Result<(), StoreError> {
        let time = Instant::now();
        {
            let mut next = self
                .turn_processes
                .next_look
                .lock()
                .expect("turn processes poisoned");
            if next.is_some_and(|next| time < next) {
                return Ok(());
            }
            *next = Some(time + LOOK_EVERY);
        }
        let read = |store: &Store| store.claude_generation(terminal, self.generation);
        let note = |left| {
            service.warnings.looked(terminal, self.generation, left);
        };
        let Some(adapter) = read(&store.lock().expect("store poisoned"))? else {
            return Ok(());
        };
        let (idle, reported) = self.reported_idle(&adapter);
        // An end without the client's own report of it is not kept with the turn.
        let asked = adapter.turn.asks_processes()
            || adapter.turn.end.is_none()
                && match adapter.binding.client {
                    AccountClient::ClaudeCode => idle,
                    AccountClient::Codex => reported,
                    _ => false,
                };
        if !asked {
            note(None);
            return Ok(());
        }
        // The role's wait for its mail is open all the time and is no work that a turn left.
        let calls = service
            .mail
            .waits
            .listening_calls(terminal, self.generation);
        let waits = service
            .control_roles
            .peers(terminal, self.generation, &calls);
        let left = self.left_by_turns(&waits);
        // Nothing tells when a turn of OpenCode begins, so its end stands by itself (tasks.md 2.4).
        note((adapter.binding.client != AccountClient::OpenCode2).then_some(left));
        let left = left.own_work();
        let mut store = store.lock().expect("store poisoned");
        if let Some(mut adapter) = read(&store)?
            && let Some(end) = &mut adapter.turn.end
            && end.processes != left
        {
            end.processes = left;
            store.save_claude(terminal, &adapter)?;
        }
        Ok(())
    }
}
