//! What the turns of a generation left running in its tab (tasks.md 2.4, point 3), for a client
//! that does not say it: the tab's processes against those from before the first turn.

use std::{sync::OnceLock, time::Instant};

use ade_platform::ProcessIdentity;

use super::*;
use crate::agents::turn_end::{Left, OwnWork, holds_until};

/// A process that has just ended a turn's work, or a hook's own, is gone at the next look.
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 250 } else { 5_000 });

#[derive(Default)]
pub(super) struct TurnProcesses {
    /// Those from before the first turn. `None` inside when they could not be read in time.
    before: OnceLock<Option<Vec<ProcessIdentity>>>,
    next_look: Mutex<Option<Instant>>,
    command_wait: Mutex<CommandWait>,
}

/// The wait of a reached ceiling or share for a command of the agent's own (accounts.md 4.4).
#[derive(Default)]
struct CommandWait {
    /// The first check that a command held back. A later command does not start the hour again.
    began: Option<i64>,
    /// When the stop comes at the latest, while a command holds it back.
    until: Option<i64>,
}

impl CommandWait {
    /// When the stop comes for a command that has run since `since`; `None` once an hour is over.
    fn holds(&mut self, since: i64, at: i64) -> Option<i64> {
        let began = self.began.unwrap_or(at);
        let until = holds_until(since.min(began), at)?;
        self.began = Some(began);
        Some(until)
    }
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

    /// The same beside the wait for its mail that the role keeps open: that one is open all the time
    /// and is no work that a turn left.
    fn left_beside_mail(&self, service: &Service, terminal: &str) -> Left {
        let calls = service
            .mail
            .waits
            .listening_calls(terminal, self.generation);
        let waits = service
            .control_roles
            .peers(terminal, self.generation, &calls);
        self.left_by_turns(&waits)
    }

    pub(super) fn probe_left(&self, service: &Service, terminal: &str) -> OwnWork {
        self.left_beside_mail(service, terminal).own_work()
    }

    /// Since when work of the agent's own goes on after its turn (control.md 7.1). Where the client
    /// names none this looks at the tab now, since the last look can be older than the turn's end.
    pub(super) fn work_since(
        &self,
        service: &Service,
        adapter: &crate::claude::Generation,
        terminal: &str,
    ) -> Option<i64> {
        let turn = &adapter.turn;
        let left = || self.left_beside_mail(service, terminal).own_work();
        if turn.end.is_none() {
            // Codex reports a finished turn before its own record of the end is read.
            let ended = self.turn_ended_at(self.writer.last_write())?;
            return (left() == OwnWork::GoesOn).then_some(ended);
        }
        turn.work_since(if turn.asks_processes() {
            left()
        } else {
            OwnWork::Unknown
        })
    }

    fn command_wait(&self) -> std::sync::MutexGuard<'_, CommandWait> {
        let wait = self.turn_processes.command_wait.lock();
        wait.expect("command wait poisoned")
    }

    pub(super) fn command_holds(&self, since: i64, at: i64) -> Option<i64> {
        self.command_wait().holds(since, at)
    }

    /// No bound holds the agent any more: the next one gives a command its hour anew.
    pub(super) fn end_command_wait(&self) {
        self.show_command_wait(None);
        self.command_wait().began = None;
    }

    pub(super) fn show_command_wait(&self, until: Option<i64>) {
        if std::mem::replace(&mut self.command_wait().until, until) != until {
            self.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// When a ceiling or a share stops the agent at the latest, while it waits for the command. The
    /// turn that follows the command shows nothing.
    pub(super) fn command_wait_until(&self, adapter: &crate::claude::Generation) -> Option<i64> {
        let end = adapter.turn.end.as_ref()?;
        adapter.turn.work_since(end.processes)?;
        self.command_wait().until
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
        let left = self.left_beside_mail(service, terminal);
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

#[cfg(test)]
impl Manager {
    /// When a ceiling stops this tab at the latest, while it waits for a command.
    pub(crate) fn test_command_wait(&self, terminal: &str) -> Option<i64> {
        self.get(terminal)?.running()?.command_wait().until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    /// Event: the agent pushes, repairs what its checks found and pushes again, over and over.
    #[test]
    fn a_later_command_does_not_start_the_hour_of_a_ceiling_again() {
        let mut wait = CommandWait::default();
        // The first command ran for ten minutes when the ceiling came.
        assert_eq!(wait.holds(0, 10 * MINUTE), Some(60 * MINUTE));
        // The next ones have an hour of their own, and all of them the one from the first check.
        assert_eq!(wait.holds(50 * MINUTE, 51 * MINUTE), Some(70 * MINUTE));
        assert_eq!(wait.holds(65 * MINUTE, 66 * MINUTE), Some(70 * MINUTE));
        assert_eq!(wait.holds(69 * MINUTE, 70 * MINUTE), None);
    }

    /// Event: a development server has run since the morning.
    #[test]
    fn a_command_past_its_hour_neither_holds_a_ceiling_nor_starts_its_hour() {
        let mut wait = CommandWait::default();
        assert_eq!(wait.holds(0, 60 * MINUTE), None);
        assert_eq!(wait.holds(80 * MINUTE, 90 * MINUTE), Some(140 * MINUTE));
    }
}
