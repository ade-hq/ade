//! Whether a team's role in the terminal of a client that wakes its agent has its wait open
//! (docs/contracts/tasks.md 3.3): what its `Stop` is answered without one, the state after the wait
//! has ended, and the mark of a role that stands without one.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use super::{Manager, Running, Session, State, brought_back::keeps_letters, unread::Unwoken};
use crate::{
    agents::{
        antigravity,
        open_wait::{self, Wakes},
    },
    claude::Generation,
    store::{Store, StoreError},
    supervisor::{Service, now},
    wire::{
        accounts::MoveState,
        agents::{
            AccountClient, AdapterNote, AdapterReportSource, AdapterRole, AdapterState,
            AdapterVerification, PromptContextArgs, ReportArgs,
        },
    },
};

/// How long the client reports nothing and the tab puts out nothing before the role is deaf.
const QUIET_MS: i64 = 60_000;
/// How long a `Stop` that names no commands waits for a wait that the agent has just begun: its
/// process may still be on its way to the core. Within the hook's own second.
const ON_ITS_WAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct OpenWait {
    /// The turn in which the core has asked for the wait.
    asked: Option<String>,
    /// The agent counts as at work only because its wait has ended: that begins a turn, and the
    /// client does not report it.
    woken: bool,
    /// The message that begins the next turn says itself that the role needs a wait.
    told: bool,
    deaf: bool,
    /// Nothing wakes the agent for its mail.
    pub(super) unwoken: Unwoken,
}

impl OpenWait {
    /// `told`: the launch has a first message. It ends with the lines about the wait.
    pub(super) fn new(told: bool) -> Self {
        Self {
            told,
            ..Self::default()
        }
    }
}

/// A stop, a restart or a move of the role that waits until its turn ends.
pub(super) struct PendingStop<'a>(&'a AtomicUsize);

impl Session {
    #[must_use]
    pub(super) fn pending_stop(&self) -> PendingStop<'_> {
        self.pending_stops.fetch_add(1, Ordering::AcqRel);
        PendingStop(&self.pending_stops)
    }
}

impl Drop for PendingStop<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The client is known to stand in no turn.
fn stands(adapter: &Generation) -> bool {
    adapter.binding.session.verification == AdapterVerification::Verified
        && matches!(
            adapter.binding.state,
            AdapterState::WaitingInput | AdapterState::AtLimit
        )
}

/// The core wakes a dialogue itself.
pub(super) fn managed(adapter: &Generation) -> bool {
    let notes = &adapter.binding.notes;
    notes.contains(&AdapterNote::ManagedDialogue)
}

/// Whether the tab's role is one that `hears`. One that the core stops after its accepted return
/// has nothing left to hear.
pub(super) fn still_hears(
    store: &Store,
    adapter: &Generation,
    terminal: &str,
    hears: impl FnOnce(&AdapterRole) -> bool,
) -> bool {
    store
        .role(&adapter.binding.role_id)
        .ok()
        .flatten()
        .is_some_and(|role| {
            role.removed_at.is_none()
                && role.terminal_id.as_deref() == Some(terminal)
                && hears(&role)
        })
        && store
            .return_stop(terminal, adapter.generation)
            .is_ok_and(|stop| stop.is_none())
}

/// Notes the wait that a role keeps open where the client reports the end of a turn.
pub(super) fn note_wait(
    service: &Service,
    store: &Store,
    adapter: &mut Generation,
    report: &ReportArgs,
) -> Result<(), StoreError> {
    if open_wait::wakes(report.source.client()).is_none()
        || adapter.binding.session.verification != AdapterVerification::Verified
    {
        return Ok(());
    }
    match report.event.as_deref() {
        Some("Stop") => note_stop(service, store, adapter, report),
        Some("statusline") if report.source == AdapterReportSource::AntigravityHook => {
            note_idle_line(service, store, adapter, report)
        }
        _ => Ok(()),
    }
}

/// Antigravity's `Stop` says only that something goes on. That counts as work until a status line
/// shows the client idle. The first such line can come before the one that names a subagent, so each
/// of them is read anew.
fn note_idle_line(
    service: &Service,
    store: &Store,
    adapter: &mut Generation,
    report: &ReportArgs,
) -> Result<(), StoreError> {
    let Some(subagent) = antigravity::idle_beside_subagent(&report.payload) else {
        return Ok(());
    };
    // A long wait is several calls in a row, so between two of them the core has none open. Its end
    // begins a turn, which clears what the `Stop` has noted.
    let listens = !subagent
        && (adapter.turn.kept_wait
            || service.mail.waits.takes_mail_now(
                &adapter.binding.role_id,
                &report.terminal_id,
                report.generation,
            ))
        && store
            .role(&adapter.binding.role_id)?
            .is_some_and(|role| open_wait::keeps(&role, managed(adapter)));
    adapter.turn.unnamed_listens(listens);
    Ok(())
}

/// Notes at a `Stop` the wait that the core itself has open. The client's list names only the
/// exact command, so a wait that the agent wrapped in another one is not seen there. A wait that
/// the list does name is no work only for a role that keeps one open (tasks.md 2.4, point 4).
fn note_stop(
    service: &Service,
    store: &Store,
    adapter: &mut Generation,
    report: &ReportArgs,
) -> Result<(), StoreError> {
    if service.mail.waits.takes_mail_now(
        &adapter.binding.role_id,
        &report.terminal_id,
        report.generation,
    ) {
        adapter.turn.kept_wait = true;
    }
    if adapter.turn.listens()
        && !store
            .role(&adapter.binding.role_id)?
            .is_some_and(|role| open_wait::keeps(&role, managed(adapter)))
    {
        adapter.turn.count_waits();
    }
    Ok(())
}

impl Running {
    pub(super) fn deaf(&self, adapter: &Generation) -> bool {
        stands(adapter) && self.open_wait.lock().expect("open wait poisoned").deaf
    }
}

impl Manager {
    /// Give the delivery and a wait still on its way a chance to settle before counting mail.
    pub(crate) async fn stop_request_after_wait(
        service: &std::sync::Arc<Service>,
        args: PromptContextArgs,
        received: i64,
        look: bool,
        pending: Vec<tokio::sync::watch::Receiver<()>>,
    ) -> Option<String> {
        tokio::join!(service.mail.wait_for_delivery(pending), async {
            if look {
                service
                    .mail
                    .waits
                    .opens(&args.terminal_id, args.generation, ON_ITS_WAY)
                    .await;
            }
        });
        let service = service.clone();
        tokio::task::spawn_blocking(move || service.pty.stop_request_of(&service, &args, received))
            .await
            .ok()
            .flatten()
    }

    /// The words for a `Stop` that names no open wait. `None` lets the turn end.
    pub(crate) fn stop_request_of(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        received: i64,
    ) -> Option<String> {
        self.without_wait(service, args, |store, mut adapter, process, wakes| {
            if adapter.last_stop.is_some_and(|stop| stop >= received) {
                return None;
            }
            // Without the client's id nothing tells its turns apart, and then nobody is asked.
            let turn = if wakes.reports_begin {
                adapter.last_prompt_submit.unwrap_or_default().to_string()
            } else {
                args.prompt_id.clone()?
            };
            {
                let mut wait = process.open_wait.lock().ok()?;
                if wait.asked.as_ref() == Some(&turn) {
                    return None;
                }
                wait.asked = Some(turn);
            }
            let before = adapter.binding.clone();
            adapter.goes_on(now());
            if adapter.binding != before {
                store.save_claude(&args.terminal_id, &adapter).ok()?;
                process.adapter_dirty.store(true, Ordering::Release);
            }
            process.last_task_report.store(now(), Ordering::Release);
            let unread = crate::tasks::mail::role_unread(service, store, &adapter.binding.role_id);
            Some(open_wait::request(unread.unwrap_or_default().0, &wakes))
        })
    }

    /// The words for a role without an open wait at the begin of its turn, for a client with
    /// `in_texts`. `None` where the message that began the turn has said it.
    pub(crate) fn begin_request(
        &self,
        service: &Service,
        args: &PromptContextArgs,
    ) -> Option<String> {
        let process = self
            .get(&args.terminal_id)?
            .running()
            .filter(|process| process.generation == args.generation)?;
        if std::mem::take(&mut process.open_wait.lock().ok()?.told) {
            return None;
        }
        self.without_wait(service, args, |_, _, _, wakes| {
            wakes.in_texts.then(|| open_wait::BEGIN.into())
        })
    }

    /// What `say` gives for the verified session of a role that keeps a wait open, while the core
    /// knows none of it and is not about to end the agent or to move it away.
    fn without_wait<T>(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        say: impl FnOnce(&mut Store, Generation, &Running, Wakes) -> Option<T>,
    ) -> Option<T> {
        let session = self.get(&args.terminal_id)?;
        let _lifecycle = session.lifecycle.lock().ok()?;
        let process = session
            .running()
            .filter(|process| process.generation == args.generation)?;
        if self.about_to_stop(service, &session, &process) {
            return None;
        }
        let store = service.store_handle()?;
        let mut store = store.lock().ok()?;
        let row = store.terminal(&args.terminal_id).ok()??;
        if row.state != State::Running || row.generation != args.generation {
            return None;
        }
        // The move that brought this generation can wait for other launches of the project before it
        // is done. The agent stays all the same, and its turn may end meanwhile.
        if let Some(id) = session.moving() {
            let owner = store.account_move(&id).ok()??;
            let brought = matches!(owner.state, MoveState::Verifying | MoveState::Done);
            if !brought || owner.generation == row.generation {
                return None;
            }
        }
        let adapter = store.claude_generation(&row.id, row.generation).ok()??;
        if adapter.binding.session.verification != AdapterVerification::Verified
            || adapter.binding.session.id.as_deref() != Some(args.session_id.as_str())
            || !adapter.profile.current()
            || !self.keeps_wait(&store, &adapter, &row.id)
            || store
                .unfinished_handover(&adapter.binding.role_id)
                .ok()?
                .is_some()
            || service
                .mail
                .waits
                .takes_mail_now(&adapter.binding.role_id, &row.id, row.generation)
        {
            return None;
        }
        let role = store.role(&adapter.binding.role_id).ok()??;
        let wakes = open_wait::wakes(role.client)?;
        say(&mut store, adapter, &process, wakes)
    }

    /// The last line of what the wait of this generation brings, for a client with `in_texts`.
    pub(crate) fn wait_note(
        &self,
        service: &Service,
        terminal: &str,
        generation: u64,
        letters: usize,
    ) -> Option<String> {
        let process = self
            .get(terminal)?
            .running()
            .filter(|process| process.generation == generation)?;
        let store = service.store_handle()?;
        let adapter = store
            .lock()
            .ok()?
            .claude_generation(terminal, generation)
            .ok()??;
        if !open_wait::wakes(adapter.binding.client)?.in_texts {
            return None;
        }
        // Only the end of a wait beside an idle client begins a turn.
        if adapter.binding.state == AdapterState::WaitingInput {
            process.open_wait.lock().ok()?.told = true;
        }
        Some(open_wait::again(letters))
    }

    /// The core ends a wait of this generation with an answer. The client then begins a turn, and
    /// where it does not report that, the agent counts as at work from here to its next `Stop`.
    pub(crate) fn wait_ended(&self, service: &Service, terminal: &str, generation: u64) {
        let process = self.get(terminal).and_then(|session| session.running());
        let Some(process) = process.filter(|process| process.generation == generation) else {
            return;
        };
        let Some(store) = service.store_handle() else {
            return;
        };
        let mut store = store.lock().expect("store poisoned");
        let Ok(Some(mut adapter)) = store.claude_generation(terminal, generation) else {
            return;
        };
        if adapter.binding.state != AdapterState::WaitingInput
            || adapter.binding.session.verification != AdapterVerification::Verified
            || !adapter.profile.current()
            || open_wait::wakes(adapter.binding.client).is_none_or(|wakes| wakes.reports_begin)
            || !self.keeps_wait(&store, &adapter, terminal)
        {
            return;
        }
        let at = now();
        adapter.goes_on(at);
        if store.save_claude(terminal, &adapter).is_ok() {
            process.open_wait.lock().expect("open wait poisoned").woken = true;
            process.last_task_report.store(at, Ordering::Release);
            process.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// The core is about to stop, to end or to move this generation, also at a ceiling.
    pub(super) fn about_to_end(
        &self,
        service: &Service,
        session: &Session,
        process: &Running,
    ) -> bool {
        self.about_to_stop(service, session, process) || session.moving().is_some()
    }

    fn about_to_stop(&self, service: &Service, session: &Session, process: &Running) -> bool {
        self.other_stop_pending(service, session) || process.gate_pending.load(Ordering::Acquire)
    }

    pub(super) fn other_stop_pending(&self, service: &Service, session: &Session) -> bool {
        self.check_stopping().is_err()
            || service.window_close_pending()
            || session.pending_stops.load(Ordering::Acquire) != 0
    }

    fn keeps_wait(&self, store: &Store, adapter: &Generation, terminal: &str) -> bool {
        still_hears(store, adapter, terminal, |role| {
            open_wait::keeps(role, managed(adapter))
        })
    }

    /// Looks whether the role stands without its wait, and whether nothing wakes it for a letter,
    /// and says whether one of them has changed. The
    /// mark stays until a wait opens or a turn begins: a later report of an idle client, such as
    /// its reminder, ends neither. An agent that only the end of its wait put to work stands again
    /// after the same silence. The caller holds the tab's lifecycle lock.
    pub(crate) fn look_for_wait(
        &self,
        service: &Service,
        store: &mut Store,
        terminal: &str,
        adapter: &Generation,
        at: i64,
    ) -> bool {
        let Some(session) = self.get(terminal) else {
            return false;
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == adapter.generation)
        else {
            return false;
        };
        // No letter need come for another payer to be noticed.
        keeps_letters(service, store, terminal, &process, adapter);
        let (waits, role) = (&service.mail.waits, &adapter.binding.role_id);
        let mut wait = process.open_wait.lock().expect("open wait poisoned");
        let quiet = || {
            // `ade event wait` repeats a short wait, so its last end also has to be long ago.
            let (_, waited) = waits.quiet_activity(role, terminal, adapter.generation);
            let reported = process.last_task_report.load(Ordering::Acquire);
            let latest = session
                .ring
                .last_output()
                .max(waited)
                .max(Some(reported))
                .unwrap_or_default();
            at.saturating_sub(latest) >= QUIET_MS
        };
        wait.woken &= adapter.binding.state == AdapterState::Running;
        if wait.woken && quiet() {
            let mut adapter = adapter.clone();
            adapter.stands_again(at);
            if store.save_claude(terminal, &adapter).is_ok() {
                wait.woken = false;
                process.adapter_dirty.store(true, Ordering::Release);
            }
        }
        let deaf = stands(adapter)
            && !waits.takes_mail_now(role, terminal, adapter.generation)
            && (wait.deaf || quiet())
            && self.keeps_wait(store, adapter, terminal);
        let deafness = std::mem::replace(&mut wait.deaf, deaf) != deaf;
        let tab = (&*session, &*process, adapter);
        let changed = wait.unwoken.look(service, store, tab, deaf, at);
        let late_mail = deaf && wait.unwoken.idle().is_some();
        drop(wait);
        if late_mail
            || (adapter.binding.client == AccountClient::Codex
                && (adapter.binding.session.verification == AdapterVerification::Pending
                    || (adapter.binding.state == AdapterState::WaitingInput && stands(adapter))))
        {
            self.look_for_late_mail(service, store, &session, &process, adapter, at);
        }
        changed || deafness
    }
}

#[cfg(test)]
impl Manager {
    /// The look of the monitor at the time `at`.
    pub(crate) fn test_look_for_wait(&self, service: &Service, terminal: &str, at: i64) -> bool {
        let session = self.get(terminal).unwrap();
        let _fence = session.lifecycle.lock().unwrap();
        let generation = session.running().unwrap().generation;
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let adapter = store
            .claude_generation(terminal, generation)
            .unwrap()
            .unwrap();
        self.look_for_wait(service, &mut store, terminal, &adapter, at)
    }

    /// The same observation the monitor makes, with a test-controlled monotonic time.
    pub(crate) fn test_observe_mail_tab(
        &self,
        service: &std::sync::Arc<Service>,
        terminal: &str,
        time: std::time::Instant,
    ) {
        let session = self.get(terminal).unwrap();
        let _fence = session.lifecycle.lock().unwrap();
        let process = session.running().unwrap();
        let agent = process.agent.as_ref().unwrap();
        agent.observe(service, session.ring.head(), time);
    }

    /// Emulate a client clearing the visible line without submitting a prompt.
    pub(crate) fn test_clear_mail_draft(&self, terminal: &str) -> (u64, u64) {
        let session = self.get(terminal).unwrap();
        let _fence = session.lifecycle.lock().unwrap();
        let process = session.running().unwrap();
        process.writer.test_clear_mail_draft();
        let input = process.writer.owner_input();
        (input.position, input.submissions)
    }

    /// What is asked before the agent is stopped (control.md 7.1).
    pub(crate) fn test_work_since(&self, service: &Service, terminal: &str) -> Option<i64> {
        let process = self.get(terminal).unwrap().running().unwrap();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(terminal, process.generation);
        process.work_since(service, &adapter.unwrap().unwrap(), terminal)
    }

    pub(crate) fn test_pending_stops(&self, terminal: &str) -> usize {
        self.get(terminal)
            .unwrap()
            .pending_stops
            .load(Ordering::Acquire)
    }
}
