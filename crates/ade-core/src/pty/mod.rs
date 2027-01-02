//! Core-owned terminals and their connection-local attachments.

mod attachments;
pub(crate) use attachments::{
    Checkout as AttachmentCheckout, Draft as AttachmentDraft, Paste as AttachmentPaste,
    Target as AttachmentTarget,
};
mod account_key;
mod brought_back;
mod claude_ownership;
pub(crate) use brought_back::{ASKING_MS, LetterWay};
mod file;
pub(crate) use file::find_file;
mod hand_session;
#[cfg(test)]
pub(crate) use hand_session::profile_tests::{SyntheticPaths, synthetic_account};
mod input;
pub(crate) mod key_sign_in;
mod launch_state;
pub(crate) mod lifecycle;
mod line;
mod links;
mod mail_wake;

pub(crate) use lifecycle::client_prompts;
pub(crate) use lifecycle::roles::worktree_sandbox_availability;
pub(crate) use lifecycle::terminal_environment;
pub(crate) use lifecycle::{
    ANTIGRAVITY_PROOF, EXTRA_CHARGES_UNANSWERED, KEY_LOCKED, NO_RESUME_ACCOUNT, RecoveryAttempt,
    SESSION_OPEN, SIGN_IN_CHECK,
};
mod managed;
mod open_wait;
pub(crate) use lifecycle::window_close;
pub(crate) use lifecycle::{cleanup_handover, recovered_handover_failure};
mod output;
mod prompt_context;
mod question;
pub(crate) use question::AnswerWait;
mod read;
mod reflow;
mod rest;
mod return_stop;
mod screen;
mod standing;
mod tabs;
mod turn_processes;
mod unread;
pub(crate) use screen::{DEFAULT_HISTORY, MAX_HISTORY};
pub(crate) use unread::DispatchReadiness;
mod wait;
pub(crate) use wait::TerminalWait;
pub(crate) use wait::WaitSlot;

pub(crate) use lifecycle::GateScope;
pub(crate) use lifecycle::watch_dispatch_queue;
pub(crate) use lifecycle::{list_codex_task_starts, watch_codex_task_starts};

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ade_platform::{ProcessTree, PtyControl, PtySize, Signal as PlatformSignal};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

use crate::{
    agents::ReportOutcome,
    events::ConnectionId,
    homes::codex_process::{self, Admission, ProcessStamp, Recorded, Shape},
    ipc::{Fault, error, internal, not_found},
    lan::{Fence, Pass},
    store::{Change, GenerationRecord, Store, StoreError, TerminalRecord, UnitKind},
    supervisor::{Service, check_trees, now, survivor_evidence, terminal_view},
    wire::{
        agents::{
            AccountClient, AdapterNote, AdapterReportSource, AdapterRole, AdapterSession,
            AdapterSessionMode, AdapterState, AdapterVerification, ReportArgs,
        },
        common::{EndReason, Error, ErrorCode, Exit, ExitStatus, Principal, PrincipalKind, Size},
        control::ControlSet,
        envelope::Success,
        events::SubscriptionData,
        terminals::{
            AckArgs, AttachArgs, AttachResult, Background, DetachResult, HandedIn, InputArgs,
            ListArgs, ListResult, Mode, RenameArgs, ResizeArgs, ResizeResult, Signal, SignalArgs,
            SignalResult, State, Survivors, Terminal, TerminalResult, WaitReason,
        },
    },
};

use self::{
    input::Writer,
    output::{Electorate, Key, Mark, Ring, Streams},
};

type Failure = Error<ErrorCode>;
type Result<T> = std::result::Result<T, Failure>;
/// By terminal and generation, every tree that is not proved gone: the tab's, and that of its
/// private server.
type Kept = HashMap<(String, u64), Vec<Arc<dyn ProcessTree>>>;
pub(crate) type InputCompletion = tokio::sync::oneshot::Receiver<Result<u32>>;

/// A role whose hand-in ends its work: a worker or reviewer that does not stand by.
fn hands_in(role: &AdapterRole) -> bool {
    role.standing.is_none()
        && role
            .control
            .as_ref()
            .is_some_and(|control| matches!(control.set, ControlSet::Worker | ControlSet::Reviewer))
}

/// What the stopped tab of such a role says instead of looking like a failed one (tasks.md 2.8).
/// This judges the role and the exit, the store the rest.
fn handed_in(
    store: &Store,
    terminal: &Terminal,
    role: &str,
    ended_at: Option<i64>,
) -> std::result::Result<Option<HandedIn>, StoreError> {
    let Some(ended_at) = ended_at else {
        return Ok(None);
    };
    let failed = |exit: &Exit| match exit.reason {
        EndReason::SpawnFailed | EndReason::CoreCrash => true,
        EndReason::Exited => !matches!(
            exit.status,
            ExitStatus::Unknown
                | ExitStatus::UnixCode { code: 0 }
                | ExitStatus::WindowsCode { code: 0 }
        ),
        EndReason::Closed | EndReason::CoreStop | EndReason::Reboot => false,
    };
    if terminal.state != State::Exited
        || terminal.exit.as_ref().is_none_or(failed)
        || !store.role(role)?.as_ref().is_some_and(hands_in)
    {
        return Ok(None);
    }
    store.handed_in(role, &terminal.id, terminal.generation, ended_at)
}

enum ClaudeReport {
    Admitted,
    DisplayOnly,
    Rejected,
}

// Releases the in-flight check also on a missing status answer, a changed
// generation, or an early return before the store accepts the new binding.
struct CopyCheck(Arc<Running>);
impl Drop for CopyCheck {
    fn drop(&mut self) {
        self.0
            .ownership_dialog
            .lock()
            .expect("ownership dialog poisoned")
            .end_copy_check();
    }
}

struct OwnershipCopy {
    previous: String,
    login: String,
    path: std::path::PathBuf,
    delivery_unconfirmed: bool,
}

pub(crate) struct Manager {
    ring_bytes: usize,
    snapshot_lines: usize,
    grace: Duration,
    stopping: AtomicBool,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    survivors: Mutex<Kept>,
    role_operations: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    /// The agents that a person's press starts just now, with the operation of that press.
    presses: Arc<Mutex<HashMap<String, uuid::Uuid>>>,
    /// The threads of account moves that run (accounts.md 5.4).
    move_threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    gate_clock: Arc<lifecycle::GateClock>,
    pub(crate) wait_changed: Arc<tokio::sync::Notify>,
    wait_count: Arc<std::sync::atomic::AtomicUsize>,
    /// Lines of terminal history by project id, read from the store when it
    /// opens and on `settings.set` (core-ipc 24.2, ADE-193).
    histories: Mutex<HashMap<String, usize>>,
    standing: crate::agents::standing::Standings,
    unanswered: Mutex<HashMap<String, lifecycle::Unanswered>>,
    /// The agents of the queued tasks, as the first pass read each.
    seen_dispatches: Mutex<HashMap<String, lifecycle::First>>,
    codex_task_orders: Mutex<HashMap<String, lifecycle::roles::codex_task_start::Runtime>>,
    codex_hook_proof: crate::homes::codex_hooks::task_start::Cache,
    kept_off: Mutex<lifecycle::KeptOff>,
    questions: brought_back::Questions,
    codex_key_checks: key_sign_in::codex::Pending,
}

struct Session {
    id: String,
    ring: Arc<Ring>,
    streams: Mutex<Streams>,
    lifecycle: Mutex<()>,
    #[cfg(test)]
    exit_monitor_paused: AtomicBool,
    #[cfg(test)]
    before_adapter_store: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    running: Mutex<Option<Arc<Running>>>,
    threshold_permission: Mutex<Option<(u64, crate::accounts::gate::threshold::Permission)>>,
    /// The refusal belongs to the tab's generation, including its ordinary exit.
    key_route_refusals: Mutex<account_key::Refusals>,
    /// The account move that owns the tab (accounts.md 5.4).
    moving: Mutex<Option<String>>,
    /// A close asked the move to end at its next step.
    move_cancelled: AtomicBool,
    /// Stops of the role that wait until its turn ends.
    pending_stops: std::sync::atomic::AtomicUsize,
    /// How often somebody stopped or removed the role. A start that asks a client meanwhile compares.
    stops: std::sync::atomic::AtomicU64,
    /// Restarts that wait for the download of the dialogue's Claude Code.
    downloads: std::sync::atomic::AtomicUsize,
    /// The generation that ends to make room for the next one, while that one is not stored yet, and
    /// whether its agent was at rest.
    replaced: Mutex<Option<(u64, bool)>>,
    late_mail: Mutex<lifecycle::roles::late_mail::Attempt>,
    wait_changed: Arc<tokio::sync::Notify>,
}

/// The tab's agent has been, or is being, stopped for its successor. It ends with this value, when
/// the successor is stored or will not come.
struct Replacing(Arc<Session>, u64);

impl Drop for Replacing {
    fn drop(&mut self) {
        let mut replaced = self.0.replaced.lock().expect("PTY successor poisoned");
        if replaced.is_some_and(|(generation, _)| generation == self.1) {
            *replaced = None;
        }
    }
}

struct Running {
    opencode: Mutex<Option<crate::agents::opencode::monitor::Monitor>>,
    /// The private server of an OpenCode tab. It ends with the generation, whatever ends that.
    server: Mutex<Option<crate::agents::opencode::server::Lease>>,
    managed: Mutex<Option<crate::agents::managed::Runtime>>,
    /// A Codex role's tab: its N, recorded at launch or confirmed by a late hook (homes.md 3.3).
    codex_role: bool,
    codex_native: CodexNative,
    sign_in_account: Option<String>,
    owned_key: Option<account_key::Route>,
    generation: u64,
    tag: String,
    control: Box<dyn PtyControl>,
    writer: Arc<Writer>,
    tree: Arc<dyn ProcessTree>,
    resize: Mutex<()>,
    /// A resize timed out and the platform may still accept it.
    resize_unsettled: AtomicBool,
    agent: Option<crate::notifications::Agent>,
    claude_resume: bool,
    ownership_dialog: Mutex<claude_ownership::Ownership>,
    adapter_dirty: AtomicBool,
    /// The length of the dialogue file as the adapter tick last saw it.
    dialogue: Mutex<crate::dialogue::Watch>,
    hand_session: Option<hand_session::Monitor>,
    turn_end: Mutex<Option<CodexTurn>>,
    launch: Mutex<Option<launch_state::Launch>>,
    last_task_report: std::sync::atomic::AtomicI64,
    return_stop: Mutex<return_stop::Evidence>,
    turn_processes: turn_processes::TurnProcesses,
    open_wait: Mutex<open_wait::OpenWait>,
    mail_wake: mail_wake::MailWake,
    payer: brought_back::Payer,
    /// A limit or a project's share stops this generation once its turn ends (accounts.md 4.4).
    gate_pending: AtomicBool,
    /// The queue has found another account for automatic work that waits at the start bound for
    /// this agent. The next check of its gates takes the flag and may stop the agent at rest.
    start_bound_move: AtomicBool,
    returns: Mutex<lifecycle::Returns>,
    /// Stays set while the writer has taken the end out of the retry slot.
    end_started: AtomicBool,
    /// The end that the store has not taken yet.
    ending: Mutex<Option<lifecycle::Ending>>,
    told: Mutex<lifecycle::Told>,
    owed_reports: Mutex<OwedReports>,
}

/// Reports of the tab's agent that a held store refused, oldest first, each with the time it came.
/// The client sends none of them again.
struct OwedReports {
    reports: std::collections::VecDeque<ObservedReport>,

    again: std::time::Instant,
}

struct ObservedReport {
    report: ReportArgs,
    peer: Option<ProcessStamp>,
    at: i64,
    copy: Option<OwnershipCopy>,
    late_codex: Option<LateCodexObservation>,
}

#[derive(Default)]
struct CodexNative {
    poll: OnceLock<Recorded>,
    late_launch: OnceLock<LateCodexLaunch>,
    late: OnceLock<Recorded>,
}

struct LateCodexLaunch {
    root: ProcessStamp,
    shape: Shape,
    account_id: Option<String>,
    scoped_hooks: bool,
}

#[derive(Clone, Copy)]
struct LateCodexObservation {
    host: ProcessStamp,
    hooks_pending: bool,
}

impl CodexNative {
    fn get(&self) -> Option<&Recorded> {
        self.late.get().or_else(|| self.poll.get())
    }

    #[cfg(test)]
    fn set(&self, recorded: Recorded) -> std::result::Result<(), Recorded> {
        self.poll.set(recorded)
    }

    /// Collect process facts at receipt, before taking the lifecycle or store lock.
    fn observe_late(
        &self,
        service: &Service,
        peer: Option<ProcessStamp>,
        reported: Option<ProcessStamp>,
    ) -> Option<LateCodexObservation> {
        let host = peer?;
        if reported != Some(host) || self.get() != Some(&Recorded::LaunchShape) {
            return None;
        }
        let launch = self.late_launch.get()?;
        let processes = service.codex_processes();
        if !codex_process::matches_late_host(processes.as_ref(), launch.root, &launch.shape, host) {
            return None;
        }
        let hooks_pending = launch
            .account_id
            .as_deref()
            .is_some_and(|account| service.codex_trust_pending(account, launch.scoped_hooks));
        Some(LateCodexObservation {
            host,
            hooks_pending,
        })
    }
}

fn reported_codex_host(report: &ReportArgs) -> Option<ProcessStamp> {
    report.host.map(|host| ProcessStamp {
        pid: host.pid,
        start: host.start,
    })
}

impl Default for OwedReports {
    fn default() -> Self {
        Self {
            reports: Default::default(),
            again: std::time::Instant::now(),
        }
    }
}

/// An agent at work reports a few times a second, so this is a minute or more. Then the oldest goes.
const OWED_REPORTS: usize = 256;

impl Running {
    fn blocks_dialogue_switch(&self) -> bool {
        self.managed_busy() || (self.in_dialogue() && self.has_owed_observations())
    }

    fn has_owed_observations(&self) -> bool {
        !self
            .owed_reports
            .lock()
            .expect("PTY reports poisoned")
            .reports
            .is_empty()
            || self.told.lock().expect("PTY signals poisoned").pending()
    }

    fn owe_report(&self, service: &Service, report: ObservedReport) {
        let mut owed = self.owed_reports.lock().expect("PTY reports poisoned");
        if owed.reports.len() == OWED_REPORTS {
            owed.reports.pop_front();
            service.trace("adapter.report.owed_dropped");
        }
        owed.reports.push_back(report);
        owed.again = std::time::Instant::now() + lifecycle::REFUSED_PAUSE;
    }
}

struct CodexTurn {
    input: Option<i64>,
    at: i64,
    session: AdapterSession,
}

fn same_codex_binding(first: &AdapterSession, current: &AdapterSession) -> bool {
    // Rollout discovery can change resumability independently of identity.
    first.client == current.client
        && first.id == current.id
        && first.verification == current.verification
        && first.bound_at == current.bound_at
        && first.bound_by == current.bound_by
}

/// Attribute a legacy completion using the binding at intake. A pending
/// launch can report a turn without proving which session is attached.
fn codex_completion<'a>(
    report: &ReportArgs,
    adapter: &'a crate::claude::Generation,
) -> Option<&'a AdapterSession> {
    let thread = report
        .payload
        .get("thread-id")
        .and_then(serde_json::Value::as_str)
        .filter(|thread| !thread.is_empty())?;
    let binding = &adapter.binding;
    let session = &binding.session;
    let matches = match (session.verification, binding.session_mode) {
        (AdapterVerification::Verified, _)
        | (AdapterVerification::Pending, AdapterSessionMode::Resume) => {
            session.id.as_deref() == Some(thread)
        }
        (AdapterVerification::Pending, AdapterSessionMode::New) => session.id.is_none(),
        _ => false,
    };
    (binding.client == AccountClient::Codex && matches).then_some(session)
}

impl Running {
    fn ownership_waits(&self) -> bool {
        self.claude_resume
            && self
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned")
                .waiting()
    }

    /// Whether the tab runs a dialogue of adehq's own.
    fn in_dialogue(&self) -> bool {
        let runtime = self.managed.lock().expect("managed transport poisoned");
        runtime.is_some()
    }

    fn managed_busy(&self) -> bool {
        self.managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
            .is_some_and(crate::agents::managed::Runtime::busy)
    }

    /// Commit the writer stop and seal managed dispatch under the same transport lock.
    fn stop_for_mode_switch(&self, last_write: Option<i64>, model: Option<&str>) -> Result<bool> {
        if self.ownership_waits() || !self.writer.resting_since(last_write) {
            return Ok(false);
        }
        let mut managed = self.managed.lock().expect("managed transport poisoned");
        if let Some(runtime) = managed.as_mut() {
            runtime.tick(None, true).map_err(|_| rest::refused(false))?;
            if runtime.busy() {
                return Err(rest::refused(false));
            }
            if runtime
                .observed_model()
                .is_some_and(|seen| Some(seen) != model)
            {
                return Err(rest::refused(false));
            }
            if self.writer.stop_if_unchanged(last_write) {
                runtime.stop_for_mode_switch();
                return Ok(true);
            }
            return Ok(false);
        }
        Ok(self.writer.stop_if_unchanged(last_write))
    }

    /// Whether a message of the person waits in the dialogue or is with the client.
    fn written_to(&self) -> bool {
        self.managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
            .is_some_and(crate::agents::managed::Runtime::addressed)
    }

    /// A Codex `agent-turn-complete`: the turn ends after the tab's latest
    /// input so far.
    fn end_turn(&self, at: i64, session: &AdapterSession) {
        *self.turn_end.lock().expect("PTY turn poisoned") = Some(CodexTurn {
            input: self.writer.last_write(),
            at,
            session: session.clone(),
        });
    }

    fn turn_ended(&self, last_write: Option<i64>, session: &AdapterSession) -> bool {
        self.turn_end
            .lock()
            .expect("PTY turn poisoned")
            .as_ref()
            .is_some_and(|turn| {
                turn.input == last_write && same_codex_binding(&turn.session, session)
            })
    }

    // Terminal wait reads under the store lock that also guards invalidation
    // on a native binding change.
    fn turn_ended_at(&self, last_write: Option<i64>) -> Option<i64> {
        self.turn_end
            .lock()
            .expect("PTY turn poisoned")
            .as_ref()
            .filter(|turn| turn.input == last_write)
            .map(|turn| turn.at)
    }

    fn launch_evidence(
        &self,
        service: &Service,
        store: &mut Store,
        report: &ReportArgs,
        at: i64,
    ) -> std::result::Result<(), StoreError> {
        let managed = self.managed.lock().expect("managed transport poisoned");
        let evidence = match managed.as_ref() {
            Some(runtime) if report.event.as_deref() == Some("StopFailure") => {
                runtime.initial_turn_failed()
            }
            Some(runtime) => runtime.initial_delivery(),
            None => None,
        };
        let terminal = managed.is_none();
        drop(managed);
        let mut state = self.launch.lock().expect("PTY launch poisoned");
        let Some(launch) = state.as_mut() else {
            return Ok(());
        };
        let evidence = if terminal {
            launch.dispatch_evidence(report)
        } else {
            evidence
        };
        let changed = if let Some(taken) = evidence {
            launch.settle_dispatch(store, &report.terminal_id, taken, at)?
        } else {
            false
        };
        if launch.observe(report, at) {
            self.adapter_dirty.store(true, Ordering::Release);
        }
        drop(state);
        // Publishing mail reads the tab's launch again.
        if changed {
            crate::tasks::mail::flush(service, store);
        }
        Ok(())
    }

    fn settle_dispatch(
        &self,
        service: &Service,
        store: &mut Store,
        terminal: &str,
        taken: bool,
        at: i64,
    ) -> std::result::Result<(), StoreError> {
        let mut state = self.launch.lock().expect("PTY launch poisoned");
        let Some(launch) = state.as_mut() else {
            return Ok(());
        };
        let changed = launch.settle_dispatch(store, terminal, taken, at)?;
        drop(state);
        if changed {
            crate::tasks::mail::flush(service, store);
        }
        Ok(())
    }

    /// The dispatch decision and OpenCode's acceptance time for the launch display.
    fn first_message_delivery(&self) -> (Option<bool>, Option<i64>) {
        if let Some(runtime) = self
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
        {
            return (runtime.initial_delivery(), None);
        }
        let accepted = self
            .opencode
            .lock()
            .expect("OpenCode monitor poisoned")
            .as_ref()
            .and_then(crate::agents::opencode::monitor::Monitor::took_first);
        (accepted.map(|_| true), accepted)
    }
}

impl Session {
    fn stops(&self) -> u64 {
        self.stops.load(Ordering::Acquire)
    }

    /// The id of the move that owns the tab now.
    fn moving(&self) -> Option<String> {
        self.moving.lock().expect("PTY move poisoned").clone()
    }

    fn begin_move(&self, id: &str) {
        self.move_cancelled.store(false, Ordering::Release);
        *self.moving.lock().expect("PTY move poisoned") = Some(id.into());
    }

    fn end_move(&self) {
        *self.moving.lock().expect("PTY move poisoned") = None;
        self.move_cancelled.store(false, Ordering::Release);
        self.wait_changed.notify_waiters();
    }

    /// A request that would change the tab, or type into it, while a move owns
    /// it (accounts.md 5.4).
    fn refuse_moving(&self) -> Result<()> {
        if self.moving().is_some() {
            return Err(error(
                ErrorCode::Conflict,
                "The terminal is moving to another account",
                true,
                json!({"state": "moving"}),
            ));
        }
        Ok(())
    }

    /// Called under the lifecycle lock right before the stop. `None` when no agent runs, so that
    /// a window close does not bring back one that had been stopped before. The stop ends what the
    /// store knows of the agent's rest, so it is read here.
    fn replace_running(self: &Arc<Self>, store: &lifecycle::SharedStore) -> Option<Replacing> {
        let process = self.running()?;
        let generation = process.generation;
        let adapter = store
            .lock()
            .expect("store poisoned")
            .claude_generation(&self.id, generation);
        let last_write = process.writer.last_write();
        let rests = matches!(adapter, Ok(Some(adapter)) if process.at_rest(&adapter, last_write));
        *self.replaced.lock().expect("PTY successor poisoned") = Some((generation, rests));
        Some(Replacing(self.clone(), generation))
    }

    /// A close wins over a move: it ends at its next step (accounts.md 5.4).
    fn cancel_move(&self) {
        if self.moving().is_some() {
            self.move_cancelled.store(true, Ordering::Release);
        }
    }

    fn lock_streams(&self) -> std::sync::MutexGuard<'_, Streams> {
        self.streams.lock().expect("PTY streams poisoned")
    }

    fn running(&self) -> Option<Arc<Running>> {
        self.running
            .lock()
            .expect("PTY generation poisoned")
            .clone()
    }
}

impl Manager {
    pub(crate) fn terminals_on_owned_key(
        &self,
        account: &crate::store::AccountRecord,
    ) -> Vec<crate::wire::account_keys::KeyTerminal> {
        self.all()
            .into_iter()
            .filter_map(|session| {
                let running = session.running()?;
                running.owned_key.as_ref()?.is_for(account).then(|| {
                    crate::wire::account_keys::KeyTerminal {
                        terminal_id: session.id.clone(),
                        generation: running.generation,
                    }
                })
            })
            .collect()
    }

    pub(crate) fn account_key_for_peer(
        &self,
        service: &Arc<Service>,
        terminal_id: &str,
        generation: u64,
        pid: u32,
        started: u64,
    ) -> Option<ade_platform::SecretValue> {
        let session = self.get(terminal_id)?;
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let running = session
            .running()
            .filter(|running| running.generation == generation)?;
        let route = running.owned_key.as_ref()?;
        let same_process =
            || ade_platform::process_facts(pid).is_some_and(|facts| facts.start == started);
        if !same_process() {
            return None;
        }
        let inside = running.tree.contains(pid).unwrap_or_else(|| {
            running.tree.members().is_ok_and(|members| {
                members.processes.iter().any(|item| {
                    item.pid == pid && item.started.parse::<u64>().ok() == Some(started)
                })
            })
        });
        if !inside {
            return None;
        }
        let store = service.store_handle()?;
        let row = {
            let store = store.lock().expect("store poisoned");
            let terminal = store.terminal(terminal_id).ok().flatten()?;
            if terminal.state != State::Running || terminal.generation != generation {
                return None;
            }
            let binding = store
                .claude_account(terminal_id, generation)
                .ok()
                .flatten()?;
            store.account(&binding.account_id).ok().flatten()?
        };
        if !route.is_for(&row) || !same_process() {
            return None;
        }
        let key = match route.hand_out(service, || service.key_for_launch(&row).ok()) {
            Ok(key) => key?,
            Err(refusal) => {
                if let Some(refusal) = account_key::named_refusal(&refusal) {
                    session.publish_key_route_refusal(service, &store, generation, Some(refusal));
                }
                return None;
            }
        };
        {
            let mut store = store.lock().expect("store poisoned");
            let current = store.account(&row.account.id).ok().flatten()?;
            let slot = current.account.key.as_ref()?.slot;
            if slot != row.account.key.as_ref()?.slot
                || service.require_start_key(&current).is_err()
                || !same_process()
            {
                return None;
            }
            if let Some(mut adapter) = store
                .claude_generation(terminal_id, generation)
                .ok()
                .flatten()
                && adapter.uses_owned_key
                && adapter.owned_key_slot != slot
            {
                adapter.owned_key_slot = slot;
                if adapter.binding.client == AccountClient::Codex {
                    adapter.owned_key_handed_at = Some(crate::supervisor::now());
                }
                store.save_claude(terminal_id, &adapter).ok()?;
            }
        }
        session.publish_key_route_refusal(service, &store, generation, None);
        Some(key)
    }

    pub(crate) fn adapter_report(
        &self,
        service: &Arc<Service>,
        report: &ReportArgs,
        peer: Option<ProcessStamp>,
    ) -> ReportOutcome {
        if report.source == crate::wire::agents::AdapterReportSource::OpenCode2Server {
            return ReportOutcome::HookNotInstalled;
        }
        let at = now();
        let id = &report.terminal_id;
        let Some(store) = service.store_handle() else {
            return ReportOutcome::StoreUnavailable;
        };
        let session = self.get(id);
        if let Some(process) = session.as_ref().and_then(|session| session.running()) {
            process.note_first_turn(report);
        }
        // A report that comes before the launch-time poll of 3.3 has ended waits for it, outside
        // the tab's locks; the poll is bounded at 5 s.
        let late_codex = if report.source == AdapterReportSource::CodexHook
            && let Some(process) = session.as_ref().and_then(|session| session.running())
            && process.codex_role
        {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
            while process.codex_native.get().is_none() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if process.generation == report.generation
                && !process.end_started.load(Ordering::Acquire)
            {
                process
                    .codex_native
                    .observe_late(service, peer, reported_codex_host(report))
            } else {
                None
            }
        } else {
            None
        };
        let (copy, _copy_check) = session
            .as_ref()
            .and_then(|session| self.claude_copy_evidence(service, &store, session, report))
            .map_or((None, None), |(copy, check)| (Some(copy), Some(check)));
        let report = ObservedReport {
            report: report.clone(),
            peer,
            at,
            copy,
            late_codex,
        };
        let _lifecycle = session
            .as_ref()
            .map(|session| session.lifecycle.lock().expect("PTY lifecycle poisoned"));
        let running = session.as_ref().and_then(|session| session.running());
        if running.as_ref().is_some_and(|process| {
            process.generation == report.report.generation
                && process.ending.lock().expect("PTY end poisoned").is_some()
        }) {
            return ReportOutcome::Ended;
        }
        // A report before this one is still owed, and this one comes after it.
        if let (Some(session), Some(process)) = (&session, &running)
            && report.report.generation == process.generation
            && !self.write_owed_reports(service, &store, session, process, true)
        {
            process.owe_report(service, report);
            return ReportOutcome::StoreUnavailable;
        }
        match self.take_report(
            service,
            &store,
            (session.as_deref(), running.as_deref()),
            &report,
            false,
        ) {
            Ok(outcome) => outcome,
            Err(cause) => {
                if cause.busy()
                    && let Some(process) = &running
                {
                    process.owe_report(service, report);
                }
                ReportOutcome::StoreUnavailable
            }
        }
    }

    /// Writes the reports that a held store has refused, in their order. False while it still
    /// refuses one. The watch of the tab does not ask again at once; the next report does. The
    /// caller holds the tab's lifecycle.
    fn write_owed_reports(
        &self,
        service: &Arc<Service>,
        store: &Mutex<Store>,
        session: &Session,
        process: &Running,
        at_once: bool,
    ) -> bool {
        let mut owed = process.owed_reports.lock().expect("PTY reports poisoned");
        if !at_once && std::time::Instant::now() < owed.again {
            return owed.reports.is_empty();
        }
        while let Some(report) = owed.reports.front() {
            let taken =
                self.take_report(service, store, (Some(session), Some(process)), report, true);
            let outcome = match taken {
                Err(cause) if cause.busy() => {
                    owed.again = std::time::Instant::now() + lifecycle::REFUSED_PAUSE;
                    return false;
                }
                Err(_) => ReportOutcome::StoreUnavailable,
                Ok(outcome) => outcome,
            };
            service.record_adapter_report(Some(&report.report.terminal_id), outcome);
            owed.reports.pop_front();
        }
        true
    }

    /// Writes what the agent has reported before the core ends its tab: a report that comes after the
    /// end counts for nothing. False while a held store refuses one. The caller holds the tab's
    /// lifecycle.
    fn hear_out(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: &Running,
    ) -> bool {
        let service = service.self_weak.get().and_then(std::sync::Weak::upgrade);
        service
            .is_none_or(|service| self.write_owed_reports(&service, store, session, process, true))
    }

    /// One report of the tab's agent. One that is written late came at `owed`. The caller holds the
    /// tab's lifecycle.
    fn take_report(
        &self,
        service: &Arc<Service>,
        store: &Mutex<Store>,
        (session, running): (Option<&Session>, Option<&Running>),
        observed: &ObservedReport,
        replay: bool,
    ) -> std::result::Result<ReportOutcome, StoreError> {
        let ObservedReport {
            report,
            peer,
            at,
            copy,
            late_codex,
        } = observed;
        let at = *at;
        let fresh = running.is_none_or(|process| {
            !replay
                || process
                    .writer
                    .last_write()
                    .is_none_or(|written| written <= at)
        });
        let id = &report.terminal_id;
        let agent = running.and_then(|running| running.agent.as_ref());
        let mut gates = None;
        let mut notify_owner = true;
        let role_report = {
            let mut store = store.lock().expect("store poisoned");
            let Some(terminal) = store.terminal(id)? else {
                return Ok(ReportOutcome::UnknownTerminal);
            };
            if terminal.generation != report.generation {
                return Ok(ReportOutcome::ForeignGeneration);
            }
            if terminal.state != State::Running
                || running.is_none_or(|running| running.generation != report.generation)
            {
                return Ok(ReportOutcome::Ended);
            }
            let role_client = store.role_generation_client(id, report.generation)?;
            let client = role_client
                .unwrap_or_else(|| agent.and_then(crate::notifications::Agent::installed_client));
            match client {
                None => return Ok(ReportOutcome::HookNotInstalled),
                Some(client) if client != report.source.client() => {
                    return Ok(ReportOutcome::WrongClient);
                }
                Some(_) => {}
            }
            // homes.md 3.3: a `codex_hook` report counts only from the exact native Codex
            // process of the tab; a nested `codex` in its tool shell, or a wrapper shape, is
            // dropped and changes nothing.
            let mut promote = None;
            if report.source == AdapterReportSource::CodexHook {
                let recorded = running.and_then(|process| process.codex_native.get().copied());
                // A refused store write can replay the same observation. Promotion is valid
                // only while this generation is still running and the poll's miss still stands.
                if recorded == Some(Recorded::LaunchShape)
                    && running.is_some_and(|process| !process.end_started.load(Ordering::Acquire))
                {
                    promote = *late_codex;
                }
                let native = promote.map(|seen| Recorded::Native(seen.host)).or(recorded);
                if codex_process::admit_report(native, *peer, reported_codex_host(report))
                    != Admission::Admitted
                {
                    return Ok(ReportOutcome::Accepted);
                }
            }
            let mut codex =
                if role_client.is_some() && report.source.client() == AccountClient::Codex {
                    store.claude_generation(id, report.generation)?
                } else {
                    None
                };
            // The admitted native hook binds the session and shows approvals (homes.md 3.3).
            if report.source == AdapterReportSource::CodexHook
                && let Some(process) = running
                && let Some(state) = codex.as_mut()
            {
                if !state.profile.current() {
                    return Ok(ReportOutcome::Accepted);
                }
                let before = state.binding.session.clone();
                let observed = crate::agents::codex_binding::observe(state, report, at);
                if let Some(seen) = promote {
                    // The session observer can clear HooksPending while binding. Decide the
                    // note from account trust after it has handled the report.
                    state.binding.notes.retain(|note| {
                        !matches!(note, AdapterNote::LaunchShape | AdapterNote::HooksPending)
                    });
                    if seen.hooks_pending {
                        state.binding.notes.push(AdapterNote::HooksPending);
                    }
                }
                if observed || promote.is_some() {
                    if !state.profile.current() {
                        return Ok(ReportOutcome::Accepted);
                    }
                    store.save_claude(id, state)?;
                    if !same_codex_binding(&before, &state.binding.session) {
                        *process.turn_end.lock().expect("PTY turn poisoned") = None;
                        process.invalidate_codex_return_stop();
                    }
                    process.adapter_dirty.store(true, Ordering::Release);
                }
                if let Some(seen) = promote {
                    // The poll serializes timeout notes with this same store lock.
                    process
                        .codex_native
                        .late
                        .set(Recorded::Native(seen.host))
                        .expect("the lifecycle lock serializes late Codex qualification");
                }
            }
            let claude = if role_client.is_some()
                && matches!(
                    report.source.client(),
                    AccountClient::ClaudeCode
                        | AccountClient::QwenCode
                        | AccountClient::Antigravity
                )
                && let Some(process) = running
            {
                let came = (report, at, fresh);
                let seen = Self::observe_claude_report(
                    service,
                    &mut store,
                    process,
                    came,
                    &mut gates,
                    copy.as_ref(),
                );
                // The account's limits may be in the store although the agent's state is not. The
                // next try finds nothing new in them.
                match seen {
                    Ok(seen) => Some(seen),
                    Err(cause) => {
                        drop(store);
                        if let Some(scope) = gates {
                            self.check_gates(service, scope);
                        }
                        return Err(cause);
                    }
                }
            } else {
                None
            };
            // Reuse the completion report already used by the account gates. The store has it by now, so
            // what follows counts it once.
            if fresh && let Some(process) = running {
                process.last_task_report.fetch_max(at, Ordering::Release);
                if role_client.is_some() {
                    service.warnings.report(report, at);
                }
            }
            if role_client.is_some()
                && report.source == AdapterReportSource::CodexNotify
                && !report.truncated
                && report
                    .payload
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    == Some("agent-turn-complete")
                && let Some(process) = running
            {
                notify_owner = false;
                if fresh
                    && let Some(adapter) = &codex
                    && let Some(binding) = codex_completion(report, adapter)
                {
                    process.end_turn(at, binding);
                    if adapter.profile.current() {
                        process.launch_evidence(service, &mut store, report, at)?;
                        if binding.verification == AdapterVerification::Verified {
                            process.return_stop_report(report, adapter);
                        }
                    }
                    notify_owner = true;
                    gates = Some(GateScope::Turn(
                        id.clone(),
                        report.generation,
                        binding.clone(),
                    ));
                }
            }
            match claude {
                Some(ClaudeReport::DisplayOnly) => return Ok(ReportOutcome::Accepted),
                Some(ClaudeReport::Rejected) => return Ok(ReportOutcome::UnverifiedSession),
                Some(ClaudeReport::Admitted) | None => {}
            }
            role_client.is_some()
        };
        if role_report {
            self.wait_changed.notify_waiters();
        }
        if let Some(scope) = gates {
            self.check_gates(service, scope);
        }
        if fresh
            && notify_owner
            && let Some(agent) = agent
            && (role_report || agent.installed_client() == Some(report.source.client()))
            && let Some(session) = session
        {
            agent.report(service, report, session.ring.head());
        }
        Ok(ReportOutcome::Accepted)
    }

    pub(crate) fn compaction_context(
        &self,
        service: &Service,
        args: &crate::wire::control::CompactionContextArgs,
    ) -> Result<crate::wire::control::CompactionContextResult> {
        use crate::{
            claude::compaction,
            wire::control::{
                COMPACTION_OP, CompactionContextResult, CompactionEvent, CompactionStatus,
            },
        };
        let refused = || {
            error(
                ErrorCode::PermissionDenied,
                "The Claude compaction hook is unavailable",
                false,
                json!({"op": COMPACTION_OP, "reason": "outside_scope"}),
            )
        };
        let (event, fields) = match (args.event, args.trigger, args.source) {
            (CompactionEvent::PreCompact, Some(trigger), None) => (
                "PreCompact",
                json!({"trigger": trigger, "session_id": args.session_id}),
            ),
            (CompactionEvent::SessionStart, None, Some(source)) => (
                "SessionStart",
                json!({"source": source, "session_id": args.session_id}),
            ),
            _ => {
                return Err(error(
                    ErrorCode::InvalidArgument,
                    "Invalid Claude compaction event",
                    false,
                    json!({"pointer": "/args/event"}),
                ));
            }
        };
        let session = self.get(&args.terminal_id).ok_or_else(refused)?;
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session
            .running()
            .filter(|process| process.generation == args.generation)
            .ok_or_else(refused)?;
        let store = service.store_handle().ok_or_else(internal)?;
        let guard = store.lock().expect("store poisoned");
        let row = guard
            .terminal(&args.terminal_id)
            .map_err(|_| internal())?
            .filter(|row| row.state == State::Running && row.generation == args.generation)
            .ok_or_else(refused)?;
        let state = guard
            .claude_generation(&row.id, row.generation)
            .map_err(|_| internal())?
            .filter(|state| {
                state.compaction_hooks
                    && state.binding.client == AccountClient::ClaudeCode
                    && state.binding.session.verification == AdapterVerification::Verified
                    && state.binding.session.id.as_deref() == Some(args.session_id.as_str())
            })
            .ok_or_else(refused)?;
        let role = guard
            .role(&state.binding.role_id)
            .map_err(|_| internal())?
            .filter(|role| role.terminal_id.as_ref() == Some(&row.id))
            .ok_or_else(refused)?;
        let control = role
            .control
            .as_ref()
            .filter(|control| {
                control.idle_compaction && compaction::standing(control, role.standing.is_some())
            })
            .ok_or_else(refused)?;
        let report = ReportArgs {
            terminal_id: row.id.clone(),
            generation: row.generation,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: fields.to_string().len() as u64,
            payload: fields.as_object().expect("hook fields").clone(),
            truncated: false,
            host: None,
        };
        let at = now();
        let inputs = if args.event == CompactionEvent::SessionStart {
            let project = guard
                .project(&role.project_id)
                .map_err(|_| internal())?
                .filter(|project| project.removed_at.is_none())
                .ok_or_else(refused)?;
            let settings = guard
                .compaction_settings(&role.project_id)
                .map_err(|_| internal())?;
            let project_sources = guard
                .memory_sources(&role.project_id, None)
                .map_err(|_| internal())?;
            let role_sources = guard
                .memory_sources(&role.project_id, Some(&role.id))
                .map_err(|_| internal())?;
            Some((project, settings, project_sources, role_sources))
        } else {
            None
        };
        drop(guard);
        if !state.profile.current() {
            return Err(refused());
        }
        let result = if let Some((project, settings, shared, own)) = &inputs {
            let paths = service.platform.paths.as_ref();
            if paths
                .file_id(project.canonical_path.as_path())
                .ok()
                .as_ref()
                != Some(&project.file_id)
            {
                return Err(refused());
            }
            let result = compaction::reread(
                paths,
                &project.canonical_path,
                settings,
                control,
                (shared, own),
            );
            if !state.profile.current() {
                return Err(refused());
            }
            result
        } else {
            CompactionContextResult {
                status: CompactionStatus::Prepared,
                text: Some(compaction::KEEP.into()),
            }
        };

        let mut guard = store.lock().expect("store poisoned");
        if guard
            .terminal(&row.id)
            .map_err(|_| internal())?
            .is_none_or(|fresh| fresh.generation != row.generation || fresh.state != State::Running)
        {
            return Err(refused());
        }
        // Other reports can advance while the files are read. Apply the hook to
        // the latest adapter state only if it still has the admitted binding.
        let mut fresh = guard
            .claude_generation(&row.id, row.generation)
            .map_err(|_| internal())?
            .filter(|fresh| {
                fresh.compaction_hooks
                    && fresh.binding.client == AccountClient::ClaudeCode
                    && fresh.binding.role_id == role.id
                    && fresh.binding.session.id == state.binding.session.id
                    && fresh.binding.session.verification == AdapterVerification::Verified
                    && fresh.profile == state.profile
            })
            .ok_or_else(refused)?;
        let current_role = guard
            .role(&role.id)
            .map_err(|_| internal())?
            .ok_or_else(refused)?;
        let current_control = current_role.control.as_ref().ok_or_else(refused)?;
        if current_role.terminal_id.as_ref() != Some(&row.id)
            || !current_control.idle_compaction
            || !compaction::standing(current_control, current_role.standing.is_some())
            || current_control.set != control.set
            || current_control.restart_path != control.restart_path
            || current_control.corrections_path != control.corrections_path
        {
            return Err(refused());
        }
        if let Some((project, settings, shared, own)) = inputs
            && (guard
                .project(&role.project_id)
                .map_err(|_| internal())?
                .is_none_or(|current| {
                    current.removed_at.is_some()
                        || current.canonical_path != project.canonical_path
                        || current.file_id != project.file_id
                })
                || guard
                    .compaction_settings(&role.project_id)
                    .map_err(|_| internal())?
                    != settings
                || guard
                    .memory_sources(&role.project_id, None)
                    .map_err(|_| internal())?
                    != shared
                || guard
                    .memory_sources(&role.project_id, Some(&role.id))
                    .map_err(|_| internal())?
                    != own)
        {
            return Err(refused());
        }
        if !fresh.report_after_profile_check(&report, at, None) {
            return Err(refused());
        }
        if args.event == CompactionEvent::PreCompact {
            guard.save_claude(&row.id, &fresh).map_err(|_| internal())?;
            service.trace("compaction.keep.prepared");
            return Ok(result);
        }
        fresh.compaction_observed_at = Some(at);
        fresh.compaction_reread = Some(result.status.into());
        compaction::hook_answered(&mut fresh.compaction_half);
        guard.save_claude(&row.id, &fresh).map_err(|_| internal())?;
        process.adapter_dirty.store(true, Ordering::Release);
        service.trace(match result.status {
            CompactionStatus::Prepared => "compaction.reread.prepared",
            CompactionStatus::Partial => "compaction.reread.partial",
            CompactionStatus::Unavailable => "compaction.reread.unavailable",
        });
        Ok(result)
    }

    fn claude_copy_evidence(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        report: &ReportArgs,
    ) -> Option<(OwnershipCopy, CopyCheck)> {
        if report.truncated || report.source.client() != AccountClient::ClaudeCode {
            return None;
        }
        let reported = report.payload.get("session_id")?.as_str()?;
        let running = session
            .running()
            .filter(|running| running.generation == report.generation)?;
        let (login, delivery) = {
            let ownership = running
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned");
            (ownership.copy_login.clone()?, ownership.delivery.clone())
        };
        let (state, account, cwd) = {
            let store = store.lock().expect("store poisoned");
            let state = store
                .claude_generation(&session.id, report.generation)
                .ok()??;
            if state.binding.session.id.as_deref() == Some(reported) {
                return None;
            }
            let binding = store
                .claude_account(&session.id, report.generation)
                .ok()??;
            let account = store.account(&binding.account_id).ok()??;
            let row = store.terminal(&session.id).ok()??;
            (state, account, row.cwd_canonical)
        };
        let (path, organization) = state.ownership_copy(report)?;
        if !running
            .ownership_dialog
            .lock()
            .expect("ownership dialog poisoned")
            .begin_copy_check(&login)
        {
            return None;
        }
        let check = CopyCheck(running);
        let owner = service.claude_resume_owner(&account, cwd.as_path())?;
        if owner.login != login || owner.organization != organization {
            return None;
        }
        let delivery_unconfirmed = match delivery {
            claude_ownership::Delivery::None => false,
            claude_ownership::Delivery::Unknown => true,
            claude_ownership::Delivery::Exact(prompt) => {
                crate::claude::Generation::ownership_message_delivered(&path, &prompt) != Some(true)
            }
        };
        Some((
            OwnershipCopy {
                previous: state.binding.session.id?,
                login,
                path,
                delivery_unconfirmed,
            },
            check,
        ))
    }

    fn observe_claude_report(
        service: &Service,
        store: &mut Store,
        process: &Running,
        (report, at, fresh): (&ReportArgs, i64, bool),
        gates: &mut Option<GateScope>,
        copy: Option<&OwnershipCopy>,
    ) -> std::result::Result<ClaudeReport, StoreError> {
        let Some(mut state) = store.claude_generation(&report.terminal_id, report.generation)?
        else {
            return Ok(ClaudeReport::Rejected);
        };
        if !state.profile.current() {
            return Ok(ClaudeReport::DisplayOnly);
        }
        if state.binding.session.verification == AdapterVerification::Unverified {
            return Ok(ClaudeReport::Admitted);
        }
        let before = state.clone();
        if let Some(at) = process.writer.last_write() {
            state.input(at);
        }
        let copied = copy.is_some_and(|copy| {
            let ownership = process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned");
            let copied = ownership.copy_login.as_ref() == Some(&copy.login)
                && state.adopt_ownership_copy(&copy.previous, report, copy.path.clone(), at);
            if copied {
                if copy.delivery_unconfirmed {
                    state.mark_ownership_delivery_unconfirmed();
                } else {
                    state
                        .binding
                        .notes
                        .retain(|note| *note != AdapterNote::OwnershipDeliveryUnconfirmed);
                }
            }
            copied
        });
        if !copied
            && report
                .payload
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                != state.binding.session.id.as_deref()
            && process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned")
                .copy_login
                .is_some()
        {
            return Ok(ClaudeReport::DisplayOnly);
        }
        let next_qwen_prompt = state.binding.client == AccountClient::QwenCode
            && report.event.as_deref() == Some("UserPromptSubmit");
        let accepted = if copied && report.event.as_deref() == Some("SessionStart") {
            true
        } else if next_qwen_prompt {
            let good = service.qwen_success_before_report(
                store,
                &report.terminal_id,
                report.generation,
            )?;
            state.report_with_qwen_success(report, at, good)
        } else {
            state.report(report, at)
        };
        if accepted && !copied {
            state.observe_copy_turn(report);
        }
        // A replayed idle report cannot certify the input written after it arrived.
        if !fresh && state.binding.state == AdapterState::WaitingInput {
            state.binding.idle_confirmed_at = None;
            state.binding.state = AdapterState::Running;
        }
        if !state.profile.current() {
            return Ok(ClaudeReport::DisplayOnly);
        }
        open_wait::note_wait(service, store, &mut state, report)?;
        let verified = state.binding.session.verification == AdapterVerification::Verified;
        let vendor_sample =
            (accepted && verified && state.binding.client == AccountClient::ClaudeCode)
                .then(|| state.observe_vendor_turn(report, &before, at))
                .flatten();
        if accepted && verified {
            let new_prompt = state.last_prompt_submit != before.last_prompt_submit;
            key_sign_in::observe(store, process, &mut state, report, at, new_prompt)?;
        }
        let effects = state.take_timed_effects();
        // A long prompt cuts its report down to the name, and the line went out all the same. It is
        // said once the store has the report, or a refused one would say it twice. What was typed
        // after a late one is a line of its own.
        let line = || {
            if fresh && (accepted || report.truncated) {
                let stood = process.writer.line_stands();
                process.writer.line_report(report);
                if process.writer.line_stands() != stood {
                    process.adapter_dirty.store(true, Ordering::Release);
                }
            }
        };
        if before.binding.session.verification == AdapterVerification::Verified
            && (!verified || state.binding.session.id != before.binding.session.id)
        {
            let mut previous = before.clone();
            store.sync_claude_usage(&report.terminal_id, &mut previous, true)?;
            state.usage_ends = previous.usage_ends;
            // The drained batch moves the project's share (accounts.md 4.4).
            if let Some(binding) = store.claude_account(&report.terminal_id, report.generation)? {
                service.pty.usage_committed(&binding.account_id);
            }
            if previous
                .binding
                .notes
                .contains(&AdapterNote::UsageUnreadable)
                && !state.binding.notes.contains(&AdapterNote::UsageUnreadable)
            {
                state.binding.notes.push(AdapterNote::UsageUnreadable);
            }
        }
        if state != before && !state.profile.current() {
            line();
            return Ok(ClaudeReport::DisplayOnly);
        }
        // What the report says of the account is written before the agent's state. Each of these
        // writes can be repeated, and each is made for what the report changes in that state: a
        // report that a held store has refused halfway is taken again whole, and has to find the
        // state from before it.
        // Qwen Code's account evidence (adapters.md 6.4), for the verified binding's own account.
        if accepted && verified && state.profile.current() {
            for (effect, evidence_at) in effects {
                service.record_timed_qwen_effect(
                    store,
                    &report.terminal_id,
                    report.generation,
                    effect,
                    (evidence_at, at),
                )?;
            }
        }
        if accepted && verified && state.profile.current() {
            let sample = vendor_sample
                .as_ref()
                .map(|(sample, began_at)| (&sample.rates, (sample.at, Some(*began_at))))
                .or_else(|| {
                    if report.source != AdapterReportSource::ClaudeStatusline
                        || !state.saw_new_api_response(&before)
                    {
                        return None;
                    }
                    report
                        .payload
                        .get("rate_limits")?
                        .as_object()
                        .map(|rates| (rates, (at, None)))
                });
            if let Some((rates, time)) = sample
                && let Some(account) = service.record_claude_reported_limits(
                    store,
                    (&report.terminal_id, report.generation),
                    rates,
                    time,
                    &mut state.vendor_quota_confirmed_at,
                )?
            {
                *gates = Some(GateScope::Account(account));
            }
        }
        // A dialogue draws no status line, and its proof of a limit may be completed by a hook.
        // A terminal's limits come by its status line, above.
        if accepted
            && verified
            && state.profile.current()
            && process.in_dialogue()
            && state.binding.limit != before.binding.limit
            && let Some(account) = service.record_claude_refusal(
                store,
                &report.terminal_id,
                report.generation,
                state.stands_until(now()),
            )?
        {
            *gates = Some(GateScope::Account(account));
        }
        #[cfg(test)]
        tests_hook::passes("between the writes of a report", &report.terminal_id);
        if state != before {
            let copy_proved = copied
                && !state.ownership_delivery_unconfirmed()
                && matches!(
                    process
                        .ownership_dialog
                        .lock()
                        .expect("ownership dialog poisoned")
                        .delivery,
                    claude_ownership::Delivery::Exact(_)
                );
            if copy_proved {
                // A refused settlement must leave the previous binding available
                // for the report retry. The exact transcript already proves delivery.
                process.settle_dispatch(service, store, &report.terminal_id, true, at)?;
            }
            store.save_claude(&report.terminal_id, &state)?;
            if before.key_sign_in_refusal.as_ref().map(|reason| reason.at)
                != state.key_sign_in_refusal.as_ref().map(|reason| reason.at)
            {
                key_sign_in::changed(service, store, process, &state);
            }
            if copied {
                let mut ownership = process
                    .ownership_dialog
                    .lock()
                    .expect("ownership dialog poisoned");
                if copy_proved
                    && let Some(launch) =
                        process.launch.lock().expect("PTY launch poisoned").as_mut()
                {
                    launch.confirm_from(report.generation, "copied_transcript", at);
                }
                ownership.copy_login = None;
                ownership.delivery = claude_ownership::Delivery::None;
            }
            if state.binding != before.binding
                || state.context_used_percent != before.context_used_percent
                || state.observed_model != before.observed_model
                || state.turn.background() != before.turn.background()
            {
                process.adapter_dirty.store(true, Ordering::Release);
            }
        }
        if accepted && fresh && process.claude_resume {
            let mut ownership = process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned");
            match report.event.as_deref() {
                Some("UserPromptSubmit") => ownership.reported_prompt(
                    report
                        .payload
                        .get("prompt")
                        .and_then(serde_json::Value::as_str),
                ),
                Some("Stop") => ownership.finished_turn(),
                _ => {}
            }
        }
        line();
        // Antigravity never confirms idle, so its `Stop` is the moment to look (accounts.md 4.4).
        let ended = state.binding.client == AccountClient::Antigravity
            && before.turn.reported_end().is_none()
            && state.turn.reported_end().is_some();
        // Only a status line after it says that nothing but the open wait is left (tasks.md 3.3).
        let only_waits = state.binding.client == AccountClient::Antigravity
            && !before.turn.listens()
            && state.turn.listens();
        if fresh
            && gates.is_none()
            && (ended
                || only_waits
                || before.binding.idle_confirmed_at.is_none()
                    && state.binding.idle_confirmed_at.is_some())
        {
            *gates = Some(GateScope::Terminal(report.terminal_id.clone()));
        }
        // A cut-off Stop ends the turn but carries no proof of the brief.
        if fresh
            && !accepted
            && verified
            && state.profile.current()
            && report.truncated
            && report.event.as_deref() == Some("Stop")
            && state.turn.reported_end() == Some(at)
        {
            process.launch_evidence(service, store, report, at)?;
        }
        Ok(if accepted && verified && state.profile.current() {
            if fresh {
                if !state.ownership_delivery_unconfirmed() && !process.ownership_waits() {
                    process.launch_evidence(service, store, report, at)?;
                }
                process.return_stop_report(report, &state);
            }
            ClaudeReport::Admitted
        } else if accepted || report.truncated {
            ClaudeReport::DisplayOnly
        } else {
            ClaudeReport::Rejected
        })
    }

    pub(crate) fn opencode_endpoint(
        &self,
        store: &Store,
        account: &str,
    ) -> Option<crate::agents::opencode::server::Endpoint> {
        let sessions = self.sessions.lock().expect("PTY sessions poisoned");
        sessions.values().find_map(|session| {
            let process = session.running()?;
            let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
            let monitor = monitor.as_ref()?;
            let binding = store
                .claude_account(&session.id, process.generation)
                .ok()??;
            (binding.account_id == account).then(|| monitor.endpoint.clone())
        })
    }

    pub(crate) fn new(ring_bytes: usize, snapshot_lines: usize, grace: Duration) -> Self {
        Self {
            ring_bytes,
            snapshot_lines,
            grace,
            stopping: AtomicBool::new(false),
            sessions: Mutex::default(),
            survivors: Mutex::default(),
            role_operations: Mutex::default(),
            presses: Arc::default(),
            move_threads: Mutex::default(),
            gate_clock: Arc::default(),
            wait_changed: Arc::default(),
            wait_count: Arc::default(),
            histories: Mutex::default(),
            standing: Default::default(),
            unanswered: Mutex::default(),
            seen_dispatches: Mutex::default(),
            codex_task_orders: Mutex::default(),
            codex_hook_proof: Default::default(),
            kept_off: Mutex::default(),
            questions: Default::default(),
            codex_key_checks: Default::default(),
        }
    }

    /// Takes every project's terminal history from the store as it opens,
    /// removed projects included, before recovery restores a terminal
    /// (core-ipc 24.2).
    pub(crate) fn set_histories(&self, histories: Vec<(String, u32)>) {
        let histories: HashMap<_, _> = histories
            .into_iter()
            .map(|(project, lines)| (project, lines as usize))
            .collect();
        *self.histories.lock().expect("terminal histories poisoned") = histories;
    }

    /// A project's new terminal history, for the terminals whose emulator
    /// starts after it; a running terminal keeps its own (core-ipc 24.1).
    pub(crate) fn set_history(&self, project: &str, lines: u32) {
        self.histories
            .lock()
            .expect("terminal histories poisoned")
            .insert(project.to_owned(), lines as usize);
    }

    /// The terminal history of a terminal the core starts now (core-ipc 5.1).
    fn history(&self, project: Option<&str>) -> usize {
        project
            .and_then(|project| {
                self.histories
                    .lock()
                    .expect("terminal histories poisoned")
                    .get(project)
                    .copied()
            })
            .unwrap_or(DEFAULT_HISTORY)
    }

    pub(crate) fn live_role_view(
        &self,
        store: &Store,
        role: &mut crate::wire::agents::AdapterRole,
    ) {
        self.live_handover(role);
        let unread = if role.terminal_id.is_none() {
            store
                .role_queued_mail(&role.id)
                .map_or(0, |mail| mail.len() as u64)
        } else {
            0
        };
        role.unread_mail = unread > 0;
        role.unread_mail_count = (unread > 0).then_some(unread);
        let (Some(control), Some(id)) = (&mut role.control, &role.terminal_id) else {
            return;
        };
        let Ok(Some(row)) = store.terminal(id) else {
            return;
        };
        control.chosen_client = store.chosen_client(id).ok().flatten();
        let process = self
            .get(id)
            .and_then(|session| session.running())
            .filter(|process| row.state == State::Running && process.generation == row.generation);
        control.runs_after_hand_in = process
            .as_ref()
            .is_some_and(|process| process.runs_after_hand_in());
        control.launch = if let Some(process) = process {
            process
                .launch
                .lock()
                .expect("PTY launch poisoned")
                .as_ref()
                .map(|launch| launch.view(std::time::Instant::now()))
        } else {
            store
                .generation(id, row.generation)
                .ok()
                .flatten()
                .as_ref()
                .and_then(launch_state::exited)
        };
        if role.client == AccountClient::ClaudeCode
            && let Ok(Some(state)) = store.claude_generation(id, row.generation)
            && state.binding.session.verification == AdapterVerification::Verified
            && (state.context_used_percent.is_some() || state.compaction_observed_at.is_some())
        {
            control.compaction = Some(crate::wire::control::CompactionEvidence {
                context_used_percent: state.context_used_percent,
                observed_at: state
                    .compaction_observed_at
                    .map(crate::supervisor::timestamp),
                reread: state.compaction_reread,
            });
        }
    }

    fn live_handover(&self, role: &mut crate::wire::agents::AdapterRole) {
        use crate::wire::agents::{AdapterHandoverPhase, AdapterHandoverRunning};
        let (Some(view), Some(id)) = (&mut role.handover, &role.terminal_id) else {
            return;
        };
        let process = self.get(id).and_then(|session| session.running());
        view.running = match (
            view.running,
            process.as_ref().map(|process| process.generation),
        ) {
            // The row of a failed handover does not say whether it had stopped the agent.
            (stored, Some(n))
                if n == view.from.generation
                    && (stored == AdapterHandoverRunning::Outgoing
                        || view.phase == AdapterHandoverPhase::Failed) =>
            {
                AdapterHandoverRunning::Outgoing
            }
            (AdapterHandoverRunning::Incoming, Some(n)) if Some(n) == view.to.generation => {
                AdapterHandoverRunning::Incoming
            }
            _ => AdapterHandoverRunning::None,
        };
        view.input_held = view.running == AdapterHandoverRunning::Outgoing
            && process.is_some_and(|process| process.writer.handover_held());
    }

    fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .expect("PTY manager poisoned")
            .get(id)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn pause_exit_monitor(&self, id: &str) {
        let session = self.get(id).expect("terminal to monitor");
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        session.exit_monitor_paused.store(true, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn pause_before_adapter_store(
        &self,
        id: &str,
        pause: impl FnOnce() + Send + 'static,
    ) {
        let session = self.get(id).expect("terminal to monitor");
        *session.before_adapter_store.lock().unwrap() = Some(Box::new(pause));
    }

    fn session(&self, row: &TerminalRecord) -> Result<Arc<Session>> {
        let mut sessions = self.sessions.lock().expect("PTY manager poisoned");
        self.check_stopping()?;
        Ok(sessions
            .entry(row.id.clone())
            .or_insert_with(|| self.new_session(row))
            .clone())
    }

    /// Whether a move has the tab now.
    pub(crate) fn moves(&self, terminal: &str) -> bool {
        let sessions = self.sessions.lock().expect("PTY manager poisoned");
        (sessions.get(terminal)).is_some_and(|session| session.moving().is_some())
    }

    pub(crate) fn waits_for_ownership(&self, terminal: &str, generation: u64) -> bool {
        self.get(terminal)
            .and_then(|session| session.running())
            .is_some_and(|process| process.generation == generation && process.ownership_waits())
    }

    /// The same, or the core looks for an account for its stopped agent.
    pub(crate) fn on_its_way(&self, terminal: &str) -> bool {
        self.gate_moves(terminal) || self.moves(terminal)
    }

    fn new_session(&self, row: &TerminalRecord) -> Arc<Session> {
        // The project's terminal history when the emulator starts (core-ipc 5.1, 24.1).
        let history = self.history(row.project_id.as_deref());
        Arc::new(Session {
            id: row.id.clone(),
            ring: Ring::new(self.ring_bytes),
            streams: Mutex::new(Streams::new(row.size, row.generation, history)),
            lifecycle: Mutex::new(()),
            #[cfg(test)]
            exit_monitor_paused: AtomicBool::new(false),
            #[cfg(test)]
            before_adapter_store: Mutex::default(),
            running: Mutex::new(None),
            threshold_permission: Mutex::new(None),
            key_route_refusals: Mutex::default(),
            moving: Mutex::new(None),
            move_cancelled: AtomicBool::new(false),
            pending_stops: Default::default(),
            stops: Default::default(),
            downloads: Default::default(),
            replaced: Mutex::default(),
            late_mail: Mutex::default(),
            wait_changed: self.wait_changed.clone(),
        })
    }

    fn all(&self) -> Vec<Arc<Session>> {
        self.sessions
            .lock()
            .expect("PTY manager poisoned")
            .values()
            .cloned()
            .collect()
    }

    fn find_stream(&self, key: Key) -> Result<(Arc<Session>, Mode)> {
        for session in self.all() {
            let mode = session.lock_streams().mode(key);
            if let Some(mode) = mode {
                return Ok((session, mode));
            }
        }
        Err(stream_not_found(key.1))
    }

    pub(crate) fn check_stopping(&self) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) {
            Err(Fault::ShuttingDown.into_error())
        } else {
            Ok(())
        }
    }

    pub(crate) fn begin_stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.wait_changed.notify_waiters();
    }

    pub(crate) fn list(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        args: &ListArgs,
    ) -> Result<ListResult> {
        let store = store.lock().expect("store poisoned");
        if let Some(id) = &args.project_id
            && !store
                .project(id)
                .map_err(store_failure)?
                .is_some_and(|project| project.removed_at.is_none())
        {
            return Err(not_found("project", id));
        }
        let generations = store.generations(None).map_err(store_failure)?;
        let terminals = store
            .terminals(
                args.project_id.as_deref(),
                args.include_closed == Some(true),
            )
            .map_err(store_failure)?
            .into_iter()
            .map(|row| {
                self.view(service, &store, row, &generations)
                    .map_err(store_failure)
            })
            .collect::<Result<_>>()?;
        Ok(ListResult {
            terminals,
            past_sessions: None,
            adoption: None,
        })
    }

    pub(crate) fn view(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
        generations: &[GenerationRecord],
    ) -> std::result::Result<Terminal, StoreError> {
        self.view_with_session_end(service, store, row, generations, None)
    }

    fn view_with_session_end(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
        generations: &[GenerationRecord],
        session_end: Option<crate::store::SessionEndProof>,
    ) -> std::result::Result<Terminal, StoreError> {
        let mut terminal = terminal_view(row, generations)?;
        let mut adapter = store.claude_generation(&terminal.id, terminal.generation)?;
        let bindings = store.terminal_accounts(&terminal.id)?;
        if !bindings.is_empty() {
            terminal.accounts = Some(bindings);
        }
        let epoch = service.status_data().core.instance_id;
        if terminal.output_epoch != epoch {
            terminal.output_epoch = epoch;
            terminal.seq_head = 0;
        }
        if let Some(session) = self.get(&terminal.id) {
            terminal.dialogue_downloading = session.downloads.load(Ordering::Acquire) > 0;
            if matches!(terminal.state, State::Running | State::Exited) {
                terminal.key_route_refusal = session.key_route_refusal(terminal.generation);
            }
            if let Some(running) = session
                .running()
                .filter(|running| running.generation == terminal.generation)
            {
                if terminal.state == State::Running {
                    terminal.account_return_delay = running
                        .returns
                        .lock()
                        .expect("returns poisoned")
                        .delay
                        .as_ref()
                        .map(|(_, delay)| delay.clone());
                }
                if let Some(adapter) = &mut adapter {
                    if let Some(at) = running.writer.last_write() {
                        adapter.input(at);
                    }
                    if terminal.state == State::Running && running.ownership_waits() {
                        adapter.binding.state = AdapterState::WaitingApproval;
                        adapter.binding.idle_confirmed_at = None;
                        adapter.binding.notes.push(AdapterNote::OwnershipQuestion);
                    }
                    terminal.unsent_line = terminal.state == State::Running
                        && adapter.binding.client == AccountClient::ClaudeCode
                        && running.writer.line_stands();
                    terminal.deaf = terminal.state == State::Running && running.deaf(adapter);
                    terminal.gate_waits_until = running
                        .command_wait_until(adapter)
                        .filter(|_| terminal.state == State::Running)
                        .map(crate::supervisor::timestamp);
                } else if terminal.state == State::Running
                    && let Some(monitor) = &running.hand_session
                {
                    let observed = monitor
                        .current
                        .lock()
                        .expect("hand session snapshot poisoned")
                        .clone();
                    terminal.hand_session = observed
                        .map(|observation| observation.wire(store))
                        .transpose()?;
                }
            }
            let streams = session.lock_streams();
            terminal.attached = streams.count();
            terminal.seq_head = session.ring.head();
            terminal.title_program = streams.screen.title().map(str::to_owned);
            if let Some(title) = terminal
                .title_program
                .as_ref()
                .filter(|_| terminal.title_user.is_none())
            {
                terminal.title = title.clone();
            }
        }
        if crate::role_titles::alias(&terminal.title).is_some()
            && let Some(title) = store.legacy_tab_title(&terminal.id, &terminal.title)?
        {
            terminal.title = title;
        }
        if let Some(mut adapter) = adapter {
            terminal.return_stop_pending =
                matches!(terminal.state, State::Running | State::Starting)
                    && store
                        .return_stop(&terminal.id, terminal.generation)?
                        .is_some();
            let mut unread =
                crate::tasks::mail::role_unread(service, store, &adapter.binding.role_id)?;
            terminal.account_move_blocked = store
                .active_move_block(&terminal.id)?
                .map(|block| store.shown_move_block(block))
                .transpose()?;
            let account = (terminal.accounts.iter().flatten())
                .find(|account| account.client == adapter.binding.client)
                .filter(|_| {
                    terminal.state == State::Running
                        && adapter.binding.state != AdapterState::AtLimit
                });
            if let Some(account) = account {
                terminal.limit_move = store.limit_move(&terminal.id, &account.account_id, now())?;
            }
            terminal.key_sign_in_refusal =
                key_sign_in::shown(store, &terminal.id, &adapter, terminal.state)?;
            if terminal.key_sign_in_refusal.is_none() {
                (terminal.letters_held, terminal.payer_unanswered) =
                    self.letters_held(service, store, &terminal, unread.0 > 0)?;
            }
            let at = now();
            let reading = crate::agents::waits::read_with_mail(
                store,
                &crate::agents::waits::Tab {
                    id: &terminal.id,
                    project: terminal.project_id.as_deref(),
                    state: terminal.state,
                    generation: terminal.generation,
                    binding: &adapter.binding,
                    prompted: adapter.prompt_passed(),
                    asked: self.asked(&terminal.id, terminal.generation),
                },
                at,
                Some(&adapter),
            )?;
            terminal.waits = reading
                .filter(|reading| {
                    reading.wait.reason != WaitReason::Unread
                        // Only a person ends it where the payer keeps the letters from the agent.
                        || reading.wait.paid_elsewhere.is_some()
                        || matches!(
                            crate::tasks::mail::unread_recipient(
                                store,
                                &adapter,
                                &reading.queued,
                                at,
                            ),
                            Ok(crate::tasks::mail::UnreadRecipient::Owner)
                        )
                })
                .map(|reading| {
                    if crate::agents::waits::carries_mail(&adapter, &reading.queued) {
                        unread = crate::tasks::mail::unread_summary(&reading.queued);
                    }
                    reading.wait
                });
            let (unread, from_owner) = unread;
            terminal.unread_mail = unread > 0;
            terminal.unread_mail_count = (unread > 0).then_some(unread);
            terminal.unread_mail_from_owner = (unread > 0).then_some(from_owner);
            if matches!(terminal.state, State::Exited | State::Lost) && unread > 0 {
                terminal.mail_work_after = store
                    .mail_work_after(&adapter.binding.role_id)?
                    .map(crate::supervisor::timestamp);
                if terminal.mail_work_after.is_none()
                    && let Some((at, refusal)) =
                        self.stopped_for_mail(store, &terminal, generations, &adapter)?
                {
                    terminal.mail_work_after = Some(crate::supervisor::timestamp(at));
                    terminal.mail_resume_refusal = Some(refusal);
                }
            }
            // Mail held at an undated stop is visible on the tab before a handoff is due.
            let undated_dispatch = if unread > 0
                && terminal
                    .waits
                    .as_ref()
                    .is_none_or(|wait| wait.reason == WaitReason::Limit)
                && store.has_unread_dispatch(&adapter.binding.role_id)?
            {
                if let Some((account, limit)) =
                    store.undated_limit(&terminal.id, terminal.generation)?
                {
                    let manual = !store
                        .account(&account)?
                        .is_some_and(|row| row.reads_undated_limits());
                    Some((limit, manual))
                } else {
                    None
                }
            } else {
                None
            };
            let dated_dispatch = || {
                adapter
                    .carried()
                    .filter(|limit| {
                        adapter.pressed_with_held_dispatch
                            && limit.resets_at.is_some_and(|reset| reset > at)
                    })
                    .cloned()
                    .map(|limit| (limit, false))
            };
            if terminal.waits.as_ref().is_none_or(|wait| {
                wait.reason == WaitReason::Limit
                    && !wait
                        .id
                        .starts_with(crate::agents::waits::UNDATED_LIMIT_WAIT)
            }) && unread > 0
                && let Some((limit, manual)) = undated_dispatch.or_else(dated_dispatch)
            {
                let kind = if manual { "manual:" } else { "" };
                terminal.waits = Some(crate::wire::terminals::Waits {
                    id: format!("limit_dispatch:{kind}{}:{}", limit.generation, limit.since),
                    reason: WaitReason::Limit,
                    since: crate::supervisor::timestamp(limit.since),
                    obstacle: None,
                    paid_elsewhere: None,
                    by_room: false,
                });
            }
            // A letter for this agent waits for room that nobody can ask about.
            if (terminal.waits.as_ref()).is_none_or(|wait| wait.reason == WaitReason::Unread)
                && let Some((letter, since)) =
                    store.letter_left_to_a_person(&adapter.binding.role_id, terminal.generation)?
            {
                terminal.waits = Some(crate::wire::terminals::Waits {
                    id: format!("limit_letter:{letter}"),
                    reason: WaitReason::Limit,
                    since: crate::supervisor::timestamp(since),
                    obstacle: None,
                    paid_elsewhere: None,
                    by_room: false,
                });
            }
            if terminal.mail_resume_refusal.is_some() {
                terminal.waits = None;
            }
            // A role's account comes from this launch, even before its first move.
            terminal.accounts = store
                .claude_account(&terminal.id, terminal.generation)?
                .map(|binding| vec![binding]);
            terminal.read_waiting_mail = terminal.deaf
                && terminal.state == State::Running
                && terminal.waits.as_ref().is_some_and(|wait| {
                    wait.reason == WaitReason::Unread && wait.paid_elsewhere.is_none()
                })
                && !terminal.return_stop_pending
                && adapter.binding.state == AdapterState::WaitingInput
                && adapter.binding.session.id.is_some()
                && adapter.binding.session.verification == AdapterVerification::Verified
                && !open_wait::managed(&adapter)
                && terminal
                    .accounts
                    .iter()
                    .flatten()
                    .any(|held| held.client == adapter.binding.client)
                && lifecycle::roles::read_mail::terminal_client(adapter.binding.client);
            // Whatever waits for the person goes first. A letter does not, and another payer has a
            // line of its own: the tab's header keeps the agent's state beside them (waiting.md 2).
            let waits = &terminal.waits;
            terminal.background = adapter
                .turn
                .background()
                .filter(|_| {
                    terminal.state == State::Running
                        && adapter.binding.client == AccountClient::ClaudeCode
                        && adapter.binding.state == AdapterState::WaitingInput
                        && waits.as_ref().is_none_or(|wait| {
                            matches!(wait.reason, WaitReason::Unread | WaitReason::PayerChanged)
                        })
                })
                .map(|(kind, since)| Background {
                    kind,
                    since: crate::supervisor::timestamp(since),
                });
            let binding = &mut adapter.binding;
            let proved_end = (session_end
                == Some(crate::store::SessionEndProof::for_client(binding.client)))
            .then_some((terminal.id.as_str(), terminal.generation));
            if let Some(id) = &binding.session.id
                && binding.session.verification == AdapterVerification::Verified
                && let Some(lease) = store.claude_lease_after_end(
                    id,
                    &binding.role_id,
                    binding.client,
                    proved_end,
                )?
                && (!lease.active
                    || lease.terminal != terminal.id
                    || lease.generation != terminal.generation
                    // A list brings the generations of every tab.
                    || (generations.iter())
                        .rfind(|generation| generation.terminal_id == terminal.id)
                        .is_some_and(|generation| {
                            generation.ended_at.is_some()
                                && generation.survivors == Survivors::Possible
                        }))
            {
                binding.session.resumable = false;
                binding.notes.push(AdapterNote::LeaseHeld);
            }
            if adapter.ended_unreported {
                binding.notes.push(AdapterNote::EndedUnreported);
            }
            binding.usage = store.generation_usage(&terminal.id, Some(terminal.generation))?;
            // A stop receipt uses the just-ended generation before its end is saved.
            // A list brings the generations of every tab.
            let ended = generations
                .iter()
                .find(|generation| {
                    generation.terminal_id == terminal.id && generation.n == terminal.generation
                })
                .and_then(|generation| generation.ended_at);
            terminal.handed_in = handed_in(store, &terminal, &binding.role_id, ended)?;
            terminal.next_check_at =
                store.restore_next_check_at(&binding.role_id, &terminal.id, terminal.generation)?;
            terminal.restore_limit = store
                .restore_limit(&terminal.id, terminal.generation)?
                .map(|resets_at| crate::wire::terminals::RestoreLimit { resets_at });
            if terminal.stopped_at_limit_with(binding) {
                let account = terminal
                    .accounts
                    .as_deref()
                    .and_then(|accounts| accounts.first());
                terminal.limit_goes_on = crate::tasks::ended::limit_goes_on(
                    service,
                    store,
                    &binding.role_id,
                    &terminal.id,
                    terminal.account_move_blocked.as_ref(),
                    account.map(|account| account.account_id.as_str()),
                )?;
                // Only a person who has to start the agent needs to know it.
                if terminal.limit_goes_on == Some(false)
                    && let (Some(stop), Some(project), Some(account)) =
                        (&binding.gate_stop, &terminal.project_id, account)
                {
                    terminal.limit_room =
                        if stop.gate == crate::wire::accounts::LimitGateKind::StartBound {
                            lifecycle::managed_plan::room_at_start_bound(
                                service,
                                store,
                                ended,
                                &account.account_id,
                            )?
                        } else {
                            lifecycle::managed_plan::room_since_stop(
                                store,
                                project,
                                ((&terminal.id, terminal.generation), ended),
                                stop,
                                &account.account_id,
                            )?
                        };
                }
            }
            let model_change = adapter
                .session_model
                .as_ref()
                .zip(adapter.model_before.as_ref())
                .and_then(|(model, before)| model.change(before, adapter.binding.model.is_some()));
            // The client can change its session's model, and then the header says so.
            if let Some(model) = &adapter.session_model {
                model.show(&mut adapter.binding);
            }
            terminal.agent = Some(crate::wire::terminals::TerminalAgent {
                binding: adapter.binding,
                sandbox: Some(store.generation_sandbox(&terminal.id, terminal.generation)?),
                observed_model: adapter.observed_model,
                model_change,
                document_language_delivery: store
                    .document_language_at_launch(&terminal.id, terminal.generation)?
                    .map(|language| language.delivery),
            });
        }
        if terminal.state != State::Closed
            && let Some(agent) = &terminal.agent
        {
            let automatic = terminal.limit_goes_on == Some(true);
            terminal.refused_starts =
                store.visible_refusals(&agent.binding.role_id, automatic, now())?;
            terminal.sync_refused_start_wait();
        }
        Ok(terminal)
    }

    pub(crate) fn read_hand_dialogue(
        &self,
        args: &crate::wire::agents::DialogueReadArgs,
        generation: u64,
    ) -> Option<
        std::result::Result<crate::wire::agents::DialogueReadResult, crate::dialogue::ReadError>,
    > {
        use crate::wire::agents::{DialogueReadResult, DialogueUnavailable};
        let running = self.get(&args.terminal_id)?.running()?;
        let monitor = running
            .hand_session
            .as_ref()
            .filter(|_| running.generation == generation)?;
        let observation = monitor
            .current
            .lock()
            .expect("hand session snapshot poisoned")
            .clone()?;
        let unavailable = |reason| {
            Some(Ok(DialogueReadResult::unavailable(
                observation.client,
                reason,
            )))
        };
        if !observation.current() {
            return unavailable(DialogueUnavailable::FileUnreadable);
        }
        let Some(file) = observation.file.as_ref().filter(|file| file.readable()) else {
            return Some(Ok(DialogueReadResult::unavailable(
                observation.client,
                DialogueUnavailable::FileMissing,
            )));
        };
        let page = crate::dialogue::read_file(
            observation.client,
            &file.path,
            Some(file.id.clone()),
            generation,
            args,
            crate::dialogue::ReadOptions {
                nofollow: true,
                unwrap_pastes: true,
                ..Default::default()
            },
        );
        if !observation.current() {
            return unavailable(DialogueUnavailable::FileUnreadable);
        }
        Some(page)
    }

    pub(crate) fn attach(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        connection: ConnectionId,
        id: u32,
        args: &AttachArgs,
        principal: &Principal,
    ) -> Result<()> {
        let store = store.lock().expect("store poisoned");
        let row = terminal(&store, &args.terminal_id)?;
        ensure_open(&row)?;
        let session = self.session(&row)?;
        let stream = service
            .hub
            .allocate_stream(connection)
            .ok_or_else(|| stream_not_found(0))?;
        let mode = args.mode.unwrap_or(Mode::Control);
        let epoch = service.status_data().core.instance_id;
        let resume = args
            .resume
            .as_ref()
            .filter(|resume| resume.epoch == epoch)
            .map(|resume| resume.seq);
        let key = (connection, stream);
        let (mode_used, seq_head) = {
            let mut streams = session.lock_streams();
            let mode_used = streams.attach(
                &session.ring,
                key,
                mode,
                resume,
                u64::from(args.window_bytes.unwrap_or(1_048_576)),
                principal,
            );
            streams.succeed(&service.hub, key);
            // No pumper can enqueue stream frames before this response.
            let seq_head = session.ring.head();
            (mode_used, seq_head)
        };
        self.publish_updated(service, &store, row.clone())?;
        let mut streams = session.lock_streams();
        let size_owner = service
            .hub
            .has_size_owner(connection)
            .then(|| streams.is_owner(key));
        // The terminal's history, which the view keeps (core-ipc 4.5.4, 5.1, ADE-39).
        let history = streams.screen.history();
        let history_lines = u32::try_from(history).expect("terminal history fits in u32");
        service.hub.respond(connection, id, |ev| {
            Success::new(
                id,
                ev,
                AttachResult {
                    stream,
                    mode,
                    mode_used,
                    generation: row.generation,
                    state: row.state,
                    size: streams.size,
                    size_owner,
                    history_lines: Some(history_lines),
                    output_epoch: epoch,
                    seq_head,
                },
            )
        });
        streams.open(key);
        self.pump(service, &session, &mut streams);
        Ok(())
    }

    pub(crate) fn detach(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        key: Key,
    ) -> Result<DetachResult> {
        let session = {
            let store = store.lock().expect("store poisoned");
            let (session, _) = self.find_stream(key)?;
            if !session.lock_streams().detach(&service.hub, key) {
                return Err(stream_not_found(key.1));
            }
            // The owner's slot is never seen empty: the successor is chosen
            // before the store lock, which an attach needs, is let go.
            self.elect(service, &session);
            let row = terminal(&store, &session.id)?;
            self.publish_updated(service, &store, row)?;
            session
        };
        self.settle(service, store, &session);
        Ok(DetachResult { stream: key.1 })
    }

    pub(crate) fn disconnect(&self, service: &Service, connection: ConnectionId) {
        self.wait_changed.notify_waiters();
        let Some(store_handle) = service.store_handle() else {
            return;
        };
        let mut left = Vec::new();
        {
            let store = store_handle.lock().expect("store poisoned");
            for session in self.all() {
                if !session.lock_streams().disconnect(connection) {
                    continue;
                }
                self.elect(service, &session);
                if let Ok(row) = terminal(&store, &session.id) {
                    let _ = self.publish_updated(service, &store, row);
                }
                left.push(session);
            }
        }
        for session in left {
            self.settle(service, &store_handle, &session);
        }
    }

    /// Chooses who owns the size: the owner stays while its connection is open
    /// and its device is not fenced; otherwise the most recently active
    /// `control` attachment that is eligible takes over (core-ipc 4.5.6). This
    /// works between generations too, when no process runs.
    fn elect(&self, service: &Service, session: &Session) {
        let Electorate {
            epoch,
            owner,
            candidates,
        } = session.lock_streams().electorate();
        let eligible = |key: Key, principal: &Principal| {
            service.hub.is_open(key.0) && service.lan.fence.allows(principal)
        };
        if let Some(owner) = owner
            && candidates
                .iter()
                .any(|(key, principal)| *key == owner && eligible(*key, principal))
        {
            return;
        }
        let successor = candidates
            .iter()
            .find(|(key, principal)| Some(*key) != owner && eligible(*key, principal))
            .map(|(key, _)| *key);
        #[cfg(test)]
        tests_hook::before_install(&session.id);
        // A claim or a departure committed since the snapshot wins: the slot is
        // changed only if it is still as it was when the choice was made.
        let mut streams = session.lock_streams();
        match successor {
            Some(key) => {
                streams.set_owner_at(&service.hub, key, epoch);
            }
            None => streams.clear_owner_at(epoch),
        }
    }

    /// Applies the owner's wanted size to the running PTY, after the owner
    /// changed. Whoever owns the size when the lock is taken is judged then: a
    /// successor that left or became ineligible since the choice is replaced,
    /// the next one tried, a bounded number of times.
    fn settle(&self, service: &Service, store: &Mutex<Store>, session: &Arc<Session>) {
        let Some(process) = session.running() else {
            return;
        };
        let _terminal = process.resize.lock().expect("PTY resize poisoned");
        #[cfg(test)]
        tests_hook::before_settle(&session.id);
        let turns = session.lock_streams().count() + 1;
        let mut failed = None;
        for _ in 0..turns {
            self.elect(service, session);
            let owner = session.lock_streams().electorate().owner;
            if owner.is_some() && owner == failed {
                break;
            }
            match self.apply_owner(service, store, session, &process) {
                Ok(()) => return,
                Err(_) => failed = owner,
            }
        }
        service.trace("size_owner_resize_failed");
    }

    /// Applies the size the owner's view wants. The caller holds the terminal's
    /// `resize` lock, which orders every ownership change and every resize of
    /// one terminal (core-ipc 4.5.6). A size the PTY has changes nothing and
    /// sends no signal, unless an earlier resize is unsettled. The fence is
    /// passed for the owner's device around the platform call.
    fn apply_owner(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: &Running,
    ) -> Result<()> {
        let Some((size, principal)) = session.lock_streams().owner_wanted() else {
            return Ok(());
        };
        #[cfg(test)]
        tests_hook::after_owner_read(size);
        let held = process.control.size();
        let unsettled = process.resize_unsettled.load(Ordering::Acquire);
        if !needs_resize(
            (held.cols(), held.rows()),
            (size.cols, size.rows),
            unsettled,
        ) {
            return Ok(());
        }
        {
            let _pass = enter(&service.lan.fence, &principal)?;
            let mut streams = session.lock_streams();
            if streams.generation != process.generation {
                return Err(input::ended(0));
            }
            // A child can redraw on SIGWINCH before the resize call returns.
            // Keep the delivery boundary at the output already read before
            // changing the PTY. The reader can still append to the ring.
            self.render(service, session, &mut streams);
            let seq = streams.screen.scan();
            match process.control.resize(pty_size(size)?) {
                Ok(()) => {
                    process.resize_unsettled.store(false, Ordering::Release);
                    #[cfg(test)]
                    tests_hook::after_platform_resize(size, &session.ring);
                    if streams.size != size {
                        streams.mark(seq, Mark::Size(size));
                    }
                }
                Err(cause) => {
                    if matches!(cause, ade_platform::PlatformError::Timeout { .. }) {
                        // The platform may still accept it: a later claim must
                        // queue its own size even if the OS shows that size.
                        process.resize_unsettled.store(true, Ordering::Release);
                    }
                    return Err(platform_io(cause, "resize"));
                }
            }
        }
        self.apply_size(service, store, session, process.generation, size)
    }

    pub(crate) fn ack(&self, service: &Service, connection: ConnectionId, ack: &AckArgs) {
        let key = (connection, ack.stream);
        if let Ok((session, _)) = self.find_stream(key) {
            let mut streams = session.lock_streams();
            if !streams.ack(key, ack.snap, ack.seq) {
                service.trace("stream.ack_ignored");
            }
            self.pump(service, &session, &mut streams);
        }
    }

    pub(crate) fn input(
        &self,
        service: &Service,
        connection: ConnectionId,
        args: &InputArgs,
        fence: &Fence,
        principal: &Principal,
    ) -> Result<InputCompletion> {
        let data = STANDARD
            .decode(&args.data)
            .ok()
            .filter(|data| (1..=65_536).contains(&data.len()))
            .ok_or_else(|| invalid("/data"))?;
        let key = (connection, args.stream);
        // A move keeps ordinary input out. Only a person can answer the
        // ownership question in the current target generation.
        let (attached, _) = self.find_stream(key)?;
        let person = matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone);
        let menu_key = person && claude_ownership::menu_key(&data);
        if attached.moving().is_some()
            && !(menu_key
                && attached.running().is_some_and(|running| {
                    running.generation == args.expect_generation
                        && running
                            .ownership_dialog
                            .lock()
                            .expect("ownership dialog poisoned")
                            .has_menu()
                }))
        {
            attached.refuse_moving()?;
        }
        let (session, process) = self.control(key, args.expect_generation)?;
        if process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .is_some()
        {
            return Err(crate::agents::managed::conflict("managed_dialogue"));
        }
        // Only input the queue admits claims the size: capacity is reserved first.
        let reserved = process.writer.reserve_input(data.len())?;
        {
            // Typing claims the size, so the device in use wins; a failed resize
            // does not stop the input.
            let _terminal = process.resize.lock().expect("PTY resize poisoned");
            let moved = {
                let _pass = enter(fence, principal)?;
                session.lock_streams().touch(&service.hub, key)
            };
            if let (true, Some(store)) = (moved, service.store_handle())
                && self
                    .apply_owner(service, &store, &session, &process)
                    .is_err()
            {
                service.trace("size_owner_resize_failed");
            }
        }
        let quota = (matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
            && input::presses_enter(&data))
        .then(|| {
            let shared = service.store_handle()?;
            let store = shared.lock().expect("store poisoned");
            message_limit_question(service, &store, &session.id, process.generation)
        })
        .flatten();
        // A known question or idle boundary can exempt an Enter from the wake count. Order that
        // observation with admitting the bytes so a binding or question report cannot overtake it.
        let wake_store = (person
            && process.codex_role
            && data.iter().any(|byte| matches!(byte, b'\r' | b'0'..=b'9')))
        .then(|| service.store_handle())
        .flatten();
        let wake_store = wake_store
            .as_ref()
            .map(|store| store.lock().expect("store poisoned"));
        let wake = wake_store
            .as_ref()
            .and_then(|store| {
                store
                    .claude_generation(&session.id, process.generation)
                    .ok()
                    .flatten()
            })
            .map_or(input::WakeContext::Uncertain, |adapter| {
                process.codex_wake_context(&adapter)
            });
        let pass = enter(fence, principal)?;
        let stood = process.writer.line_stands();
        let (completion, activity) = if process.claude_resume {
            let mut streams = session.lock_streams();
            self.render(service, &session, &mut streams);
            if streams.generation != process.generation {
                return Err(input::ended(0));
            }
            let mut ownership = process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned");
            let answering = menu_key && ownership.has_menu();
            if !answering {
                session.refuse_moving()?;
                if !person && ownership.waiting() {
                    return Err(error(
                        ErrorCode::Conflict,
                        "Claude is waiting for the person to choose an account",
                        true,
                        json!({"reason": "permission"}),
                    ));
                }
            }
            let key = answering.then(|| data.clone());
            if !answering {
                ownership.input(&data);
            }
            let submitted = reserved.submit_with_activity(data)?;
            if let Some(key) = key {
                ownership.answered(&key);
            }
            submitted
        } else {
            reserved.submit_with_wake(data, None, wake)?
        };
        drop(wake_store);
        if process.writer.line_stands() != stood {
            process.adapter_dirty.store(true, Ordering::Release);
        }
        if activity && let Some(agent) = &process.agent {
            agent.input();
        }
        drop(pass);
        service.read_limits_after_message(quota);
        Ok(completion)
    }

    pub(crate) fn resize(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        connection: ConnectionId,
        args: &ResizeArgs,
        principal: &Principal,
    ) -> Result<ResizeResult> {
        let key = (connection, args.stream);
        let (session, process) = self.control(key, args.expect_generation)?;
        let size = Size {
            cols: args.cols,
            rows: args.rows,
        };
        pty_size(size)?;
        // One lock orders the ownership check and the platform resize, so a
        // request that waited here for another owner's resize is judged after it.
        let _terminal = process.resize.lock().expect("PTY resize poisoned");
        let owner = {
            let _pass = enter(&service.lan.fence, principal)?;
            session
                .lock_streams()
                .want(&service.hub, key, size, args.claim == Some(true))
        };
        if owner {
            self.apply_owner(service, store, &session, &process)?;
        }
        let current = session.lock_streams().size;
        Ok(ResizeResult { size: current })
    }

    fn apply_size(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        generation: u64,
        size: Size,
    ) -> Result<()> {
        let mut store = store.lock().expect("store poisoned");
        let mut row = terminal(&store, &session.id)?;
        if row.generation != generation || row.state != State::Running || row.size == size {
            return Ok(());
        }
        row.size = size;
        row.updated_at = now();
        store
            .apply(&[Change::PutTerminal(&row)])
            .map_err(store_failure)?;
        {
            let mut streams = session.lock_streams();
            if streams.size != size {
                // A platform resize that settled after its deadline is first
                // confirmed here. Synchronous resizes have already marked it.
                self.render(service, session, &mut streams);
                let seq = streams.screen.scan();
                streams.mark(seq, Mark::Size(size));
            }
            self.pump(service, session, &mut streams);
        }
        self.publish_updated(service, &store, row)
    }

    pub(crate) fn signal(
        &self,
        connection: ConnectionId,
        args: &SignalArgs,
        fence: &Fence,
        principal: &Principal,
    ) -> Result<SignalResult> {
        let (_, process) = self.control((connection, args.stream), args.expect_generation)?;
        let _pass = enter(fence, principal)?;
        match args.signal {
            Signal::Int => process.writer.interrupt(|| {
                process
                    .control
                    .interrupt_foreground()
                    .map_err(|error| platform_io(error, "signal"))
            })?,
            signal => process
                .tree
                .signal(match signal {
                    Signal::Term => PlatformSignal::Terminate,
                    Signal::Hup => PlatformSignal::Hangup,
                    Signal::Kill => PlatformSignal::Kill,
                    Signal::Int => unreachable!(),
                })
                .map_err(|error| platform_io(error, "signal"))?,
        }
        Ok(SignalResult {})
    }

    pub(crate) fn rename(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        args: &RenameArgs,
        principal: &Principal,
    ) -> Result<TerminalResult> {
        let mut store = store.lock().expect("store poisoned");
        let mut row = terminal(&store, &args.terminal_id)?;
        ensure_open(&row)?;
        row.title_user = args.title.clone();
        row.updated_at = now();
        {
            let _pass = enter(&service.lan.fence, principal)?;
            store
                .apply(&[Change::PutTerminal(&row)])
                .map_err(store_failure)?;
        }
        let terminal = self.load_view(service, &store, row)?;
        service.hub.publish(
            SubscriptionData::TerminalUpdated {
                terminal: terminal.clone(),
            },
            terminal.project_id.clone(),
        );
        Ok(TerminalResult { terminal })
    }

    fn control(&self, key: Key, expected: u64) -> Result<(Arc<Session>, Arc<Running>)> {
        let (session, mode) = self.find_stream(key)?;
        if mode != Mode::Control {
            return Err(error(
                ErrorCode::StreamViewOnly,
                "The attachment is view only",
                false,
                json!({"stream": key.1}),
            ));
        }
        let generation = session.lock_streams().generation;
        expect_generation(generation, Some(expected))?;
        let process = session
            .running()
            .filter(|process| process.generation == expected)
            .ok_or_else(|| input::ended(0))?;
        Ok((session, process))
    }

    pub(crate) fn load_view(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
    ) -> Result<Terminal> {
        let generations = store
            .generations(Some(&row.id))
            .map_err(crate::store::dispatch_journal::at!())?;
        self.view(service, store, row, &generations)
            .map_err(crate::store::dispatch_journal::at!())
    }

    fn stopped_limit_view(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
    ) -> Result<Option<Terminal>> {
        if row.closed_at.is_some() || !matches!(row.state, State::Exited | State::Lost) {
            return Ok(None);
        }
        let view = self.load_view(service, store, row.clone())?;
        Ok(view.stopped_at_limit().then_some(view))
    }

    pub(crate) fn publish_limit_answer_change(
        &self,
        service: &Service,
        store: &Store,
        terminal: &str,
    ) {
        let send = || -> Result<()> {
            if let Some(row) = store.terminal(terminal).map_err(store_failure)? {
                self.refresh_stopped_limit(service, store, &row)?;
            }
            Ok(())
        };
        if send().is_err() {
            service.trace("terminal.limit_answer_follow_failed");
        }
    }

    /// A limit read can publish the new answer before the recovery writer catches up.
    /// The recovery time travels in role.updated. Recheck task status even if the tab stayed the same.
    pub(crate) fn publish_recovery_wait(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
    ) -> Result<()> {
        let Some(view) = self.stopped_limit_view(service, store, &row)? else {
            return self.publish_updated(service, store, row);
        };
        service.hub.publish_if_limit_changed(view);
        crate::tasks::status::terminal_changed(service, store, &row);
        self.wait_changed.notify_waiters();
        Ok(())
    }

    fn refresh_stopped_limit(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
    ) -> Result<bool> {
        let Some(view) = self.stopped_limit_view(service, store, row)? else {
            return Ok(false);
        };
        if service.hub.publish_if_limit_changed(view) {
            crate::tasks::status::terminal_changed(service, store, row);
            self.wait_changed.notify_waiters();
        }
        Ok(true)
    }

    pub(crate) fn limit_tabs_for_account(
        &self,
        store: &Store,
        account: &str,
    ) -> std::result::Result<Vec<TerminalRecord>, StoreError> {
        let mut projects = HashMap::new();
        let mut tabs = Vec::new();
        for row in store.stopped_terminals(None)? {
            let in_plan = row.project_id.as_deref().is_some_and(|project| {
                *projects.entry(project.to_owned()).or_insert_with(|| {
                    crate::supervisor::duty::plan_accounts(store, project)
                        .iter()
                        .any(|id| id == account)
                })
            });
            if in_plan
                || store
                    .claude_account(&row.id, row.generation)?
                    .is_some_and(|binding| binding.account_id == account)
            {
                tabs.push(row);
            }
        }
        Ok(tabs)
    }

    pub(crate) fn follow_limit_account(&self, service: &Service, store: &Store, account: &str) {
        let publish_resolved = || -> std::result::Result<(), StoreError> {
            if store.undated_limit_handed_off(account)? {
                for (id, generation, _, _) in store.undated_limit_candidates(Some(account))? {
                    if store.undated_limit(&id, generation)?.is_none()
                        && let Some(row) = store.terminal(&id)?
                    {
                        let _ = self.publish_updated(service, store, row);
                    }
                }
            }
            Ok(())
        };
        if publish_resolved().is_err() {
            service.trace("recovery.undated_limit_publish_failed");
        }
        match self.limit_tabs_for_account(store, account) {
            Ok(tabs) => self.refresh_limit_tabs(service, store, &tabs),
            Err(_) => service.trace("account.limit_notice_follow_failed"),
        }
    }

    pub(crate) fn refresh_limit_tabs(
        &self,
        service: &Service,
        store: &Store,
        tabs: &[TerminalRecord],
    ) {
        for row in tabs {
            if self.refresh_stopped_limit(service, store, row).is_err() {
                service.trace("terminal.limit_answer_follow_failed");
            }
        }
    }

    pub(crate) fn publish_role_mail(&self, service: &Service, store: &Store, role: &str) {
        self.publish_role_change(service, store, role, false);
    }

    pub(crate) fn publish_refusal(&self, service: &Service, store: &Store, role: &str) {
        self.publish_role_change(service, store, role, true);
    }

    fn publish_role_change(&self, service: &Service, store: &Store, role: &str, refusal: bool) {
        let Ok(Some(mut role)) = store.role(role) else {
            return;
        };
        if let Some(terminal) = &role.terminal_id
            && let Ok(Some(row)) = store.terminal(terminal)
            && row.closed_at.is_none()
        {
            let _ = self.publish_updated(service, store, row);
            return;
        }
        // Preserve the old behavior for mail on a role with a closed tab.
        if role.terminal_id.is_some() && !refusal {
            return;
        }
        self.live_role_view(store, &mut role);
        let project = Some(role.project_id.clone());
        service
            .hub
            .publish(SubscriptionData::RoleUpdated { role }, project);
    }

    pub(crate) fn publish_updated(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
    ) -> Result<()> {
        let terminal = self.load_view(service, store, row.clone())?;
        self.publish_terminal_view(service, store, &row, terminal);
        Ok(())
    }

    fn publish_terminal_view(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        terminal: Terminal,
    ) {
        let project = terminal.project_id.clone();
        service
            .hub
            .publish(SubscriptionData::TerminalUpdated { terminal }, project);
        crate::tasks::status::terminal_changed(service, store, row);
        self.wait_changed.notify_waiters();
    }

    /// `handed_in` can come or go while a stopped tab stays as it is (tasks.md 2.8).
    pub(crate) fn publish_hand_in(&self, service: &Service, store: &Store, role: &str) {
        self.publish_hand_in_change(service, store, role, false);
    }

    /// A later stop changes only an existing hand-in. A recovery still waiting
    /// at a limit publishes the complete tab when its answer changes.
    pub(crate) fn publish_stopped_hand_in(&self, service: &Service, store: &Store, role: &str) {
        self.publish_hand_in_change(service, store, role, true);
    }

    fn publish_hand_in_change(&self, service: &Service, store: &Store, role: &str, stopped: bool) {
        let Ok(Some(role)) = store.role(role) else {
            return;
        };
        if !hands_in(&role) {
            return;
        }
        let row = (role.terminal_id)
            .and_then(|id| store.terminal(&id).ok().flatten())
            .filter(|row| row.state == State::Exited && row.closed_at.is_none());
        if let Some(row) = row
            && let Ok(terminal) = self.load_view(service, store, row.clone())
            && (!stopped || (terminal.handed_in.is_some() && terminal.limit_goes_on != Some(true)))
        {
            self.publish_terminal_view(service, store, &row, terminal);
        }
    }

    /// A letter in the queue of an agent began to wait, waits for something else, or is settled.
    pub(crate) fn letter_changed(
        &self,
        service: &Service,
        store: &Store,
        letter: &crate::wire::tasks::TaskQueuedDispatch,
    ) {
        use crate::wire::tasks::TaskDispatchQueueState::{Admitted, Queued};
        // The owner reads held work with role.list, including queued letters without errors.
        if store
            .person_stop(&letter.target_role_id)
            .ok()
            .flatten()
            .is_some()
            && let Ok(Some(mut role)) = store.role(&letter.target_role_id)
            && role.removed_at.is_none()
        {
            self.live_role_view(store, &mut role);
            let project = Some(role.project_id.clone());
            service
                .hub
                .publish(SubscriptionData::RoleUpdated { role }, project);
        }
        // Only one with a refusal shows in the tab, and an admitted one brings the tab itself.
        if letter.error.is_none() && matches!(letter.state, Queued | Admitted) {
            return;
        }
        let row = (store.role(&letter.target_role_id).ok().flatten())
            .and_then(|role| role.terminal_id)
            .and_then(|id| store.terminal(&id).ok().flatten());
        if let Some(row) = row {
            let _ = self.publish_updated(service, store, row);
        }
    }

    fn render(&self, service: &Service, session: &Session, streams: &mut Streams) {
        let before = streams.screen.scan();
        if streams.render(&session.ring) {
            service.trace("emulator_overrun");
        }
        let replies = streams.screen.take_replies();
        if let Some(process) = session.running() {
            if process.claude_resume
                && streams.generation == process.generation
                && before != streams.screen.scan()
            {
                let dialog = streams.screen.claude_ownership_dialog();
                let mut current = process
                    .ownership_dialog
                    .lock()
                    .expect("ownership dialog poisoned");
                if current.observe(dialog) {
                    process.adapter_dirty.store(true, Ordering::Release);
                }
            }
            for reply in replies {
                service.platform.trace.emit(
                    &process.tag,
                    None,
                    ade_platform::Stage::Core("query_seen"),
                );
                let _ = process.writer.answer(reply);
            }
        }
    }

    fn pump(&self, service: &Service, session: &Session, streams: &mut Streams) {
        self.render(service, session, streams);
        streams.pump(
            &service.hub,
            &session.ring,
            self.snapshot_lines,
            service.limits.max_snapshot_bytes as usize,
        );
    }

    pub(crate) fn recheck(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        keys: &[(String, u64)],
    ) -> std::result::Result<(), Error> {
        let pending = {
            let store = store.lock().expect("store poisoned");
            keys.iter()
                .map(|(id, n)| store.generation(id, *n))
                .collect::<std::result::Result<Vec<_>, _>>()
        }
        .map_err(|_| wire_failure(internal()))?;
        let boot = service.platform.processes.boot_id();
        let kind = *service.unit_kind.lock().expect("containment kind poisoned");
        let instance = service.status_data().core.instance_id;
        for mut row in pending
            .into_iter()
            .flatten()
            .filter(|row| row.survivors == Survivors::Possible)
        {
            let key = (row.terminal_id.clone(), row.n);
            let kept = self
                .survivors
                .lock()
                .expect("PTY survivors poisoned")
                .get(&key)
                .cloned();
            let ended = if boot.proves_reboot_since(&row.boot) {
                true
            } else if let Some(kept) = kept {
                kept.iter()
                    .all(|tree| tree.unit().is_ok_and(|unit| unit.proves_empty()))
            } else if row.core_instance == instance && row.tree.is_some() {
                false
            } else if row.tree.is_none()
                && row.unit_kind == UnitKind::Cgroup
                && kind == UnitKind::Cgroup
                && row.core_instance != instance
            {
                true
            } else {
                let trees = row.tree.as_slice();
                let evidence = check_trees(service.platform.processes.as_ref(), trees);
                survivor_evidence(&evidence, trees, Some(row.unit_kind)) == Survivors::None
            };
            if ended {
                service
                    .control_roles
                    .end(service, &row.terminal_id, row.n, true);
                row.survivors = Survivors::None;
                let mut store = store.lock().expect("store poisoned");
                store
                    .apply(&[Change::PutGeneration(&row)])
                    .map_err(|_| wire_failure(internal()))?;
                store.clean_claude_directory(
                    &service.platform.paths.dirs().state,
                    &row.terminal_id,
                    row.n,
                );
                self.survivors
                    .lock()
                    .expect("PTY survivors poisoned")
                    .remove(&key);
                if let Some(terminal) = store
                    .terminal(&row.terminal_id)
                    .map_err(|_| wire_failure(internal()))?
                    .filter(|terminal| terminal.state != State::Closed)
                {
                    self.publish_updated(service, &store, terminal)
                        .map_err(wire_failure)?;
                }
            }
        }
        Ok(())
    }
}

fn message_limit_question(
    service: &Service,
    store: &Store,
    terminal: &str,
    generation: u64,
) -> Option<(String, i64)> {
    let question = || -> std::result::Result<_, StoreError> {
        let Some((id, limit)) = store.undated_limit(terminal, generation)? else {
            return Ok(None);
        };
        Ok(store
            .account(&id)?
            .filter(|row| row.reads_undated_limits())
            .map(|_| (id, limit.since)))
    };
    question().unwrap_or_else(|_| {
        service.trace("recovery.message_limit_read_failed");
        None
    })
}

fn terminal(store: &Store, id: &str) -> Result<TerminalRecord> {
    store
        .terminal(id)
        .map_err(crate::store::dispatch_journal::at!())?
        .ok_or_else(|| not_found("terminal", id))
}

fn ensure_open(row: &TerminalRecord) -> Result<()> {
    if row.state == State::Closed {
        Err(error(
            ErrorCode::Conflict,
            "The terminal is closed",
            false,
            json!({"state": row.state}),
        ))
    } else {
        Ok(())
    }
}

fn expect_generation(current: u64, expected: Option<u64>) -> Result<()> {
    if expected.is_some_and(|expected| expected != current) {
        Err(error(
            ErrorCode::GenerationMismatch,
            "The terminal generation changed",
            false,
            json!({"current": current}),
        ))
    } else {
        Ok(())
    }
}

fn pty_size(size: Size) -> Result<PtySize> {
    PtySize::new(size.cols, size.rows, 0, 0).map_err(|_| invalid("/size"))
}

/// Whether the PTY needs a resize call for the size the owner wants. A size
/// the OS already holds needs none, unless an earlier resize is unsettled: that
/// one may still land, so the wanted size is queued behind it.
fn needs_resize(held: (u16, u16), wanted: (u16, u16), unsettled: bool) -> bool {
    held != wanted || unsettled
}

/// A paired device's effect passes the revocation fence (core IPC §4.7). Callers take it after
/// their other locks and hold it only while the effect takes place.
fn enter<'a>(fence: &'a Fence, principal: &Principal) -> Result<Pass<'a>> {
    fence
        .pass(principal)
        .map_err(|_| Fault::CapabilityRevoked.into_error())
}

fn platform_io(cause: ade_platform::PlatformError, what: &str) -> Failure {
    match cause {
        ade_platform::PlatformError::Timeout { after, .. } => error(
            ErrorCode::Timeout,
            "The terminal operation timed out",
            true,
            json!({"what": what, "after_ms": after.as_millis()}),
        ),
        ade_platform::PlatformError::Closed { .. } => input::ended(0),
        ade_platform::PlatformError::Unsupported { .. } => error(
            ErrorCode::Unsupported,
            "The platform cannot deliver the terminal operation",
            false,
            json!({"what": what}),
        ),
        _ if what == "signal" => error(
            ErrorCode::OsError,
            "The terminal signal failed",
            false,
            json!({"platform_code": cause.code(), "op": "terminal.signal"}),
        ),
        _ => error(
            ErrorCode::PtyIo,
            "The terminal operation failed",
            false,
            json!({"platform_code": cause.code()}),
        ),
    }
}

fn stream_not_found(stream: u32) -> Failure {
    error(
        ErrorCode::StreamNotFound,
        "The terminal attachment does not exist",
        false,
        json!({"stream": stream}),
    )
}

fn invalid(pointer: &str) -> Failure {
    error(
        ErrorCode::InvalidArgument,
        "Invalid terminal argument",
        false,
        json!({"at": pointer}),
    )
}

#[track_caller]
fn store_failure(error: StoreError) -> Failure {
    crate::store::dispatch_journal::internal(error)
}

pub(crate) fn wire_failure(failure: Failure) -> Error {
    let code = serde_json::to_value(failure.code).expect("error code serializes");
    Error {
        code: code.as_str().expect("error code is a string").into(),
        message: failure.message,
        retryable: failure.retryable,
        admitted: failure.admitted,
        details: failure.details,
    }
}

/// Lets a test hold a request at a chosen point, to order it against another
/// request or against a change of the world.
#[cfg(test)]
pub(crate) mod tests_hook {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Condvar, Mutex},
    };

    use ade_platform::ProcessTree;
    use serde_json::Value;

    use crate::{
        agents::opencode::{monitor::Monitor, server::Lease},
        wire::common::Size,
    };

    #[derive(Default)]
    pub(crate) struct Gate {
        state: Mutex<(bool, bool)>,
        changed: Condvar,
        arrival: tokio::sync::Notify,
    }

    impl Gate {
        /// Lets a test race the request's arrival against its reply.
        pub(crate) async fn arrived(&self) {
            self.arrival.notified().await;
        }

        /// Waits until a request parked at the gate.
        pub(crate) fn wait_parked(&self) {
            let mut state = self.state.lock().expect("gate poisoned");
            while !state.0 {
                state = self.changed.wait(state).expect("gate poisoned");
            }
        }

        /// Whether a request parks at the gate within `bound`.
        pub(crate) fn parks_within(&self, bound: std::time::Duration) -> bool {
            let state = self.state.lock().expect("gate poisoned");
            let waited = self
                .changed
                .wait_timeout_while(state, bound, |state| !state.0);
            waited.expect("gate poisoned").0.0
        }

        pub(crate) fn open(&self) {
            self.state.lock().expect("gate poisoned").1 = true;
            self.changed.notify_all();
        }

        pub(super) fn park(&self) {
            let mut state = self.state.lock().expect("gate poisoned");
            state.0 = true;
            self.changed.notify_all();
            self.arrival.notify_one();
            while !state.1 {
                state = self.changed.wait(state).expect("gate poisoned");
            }
        }
    }

    static RESIZE: Mutex<Option<(u16, Arc<Gate>)>> = Mutex::new(None);
    static REDRAW: Mutex<Option<(u16, u64)>> = Mutex::new(None);
    static SETTLE: Mutex<Option<(String, Arc<Gate>)>> = Mutex::new(None);
    static INSTALL: Mutex<Option<(String, Arc<Gate>)>> = Mutex::new(None);
    static STEPS: Mutex<Vec<(&str, String, Arc<Gate>)>> = Mutex::new(Vec::new());
    static LAUNCH: Mutex<Option<(String, Lease)>> = Mutex::new(None);
    static RECORD_START: Mutex<Option<(String, Lease)>> = Mutex::new(None);

    pub(crate) static SPENDING_BOOKING: Mutex<BTreeMap<String, Arc<Gate>>> =
        Mutex::new(BTreeMap::new());

    /// Holds one start, after its estimate finds room and before its booking starts.
    pub(crate) fn park_spending_start_of(project: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        SPENDING_BOOKING
            .lock()
            .expect("spending gate poisoned")
            .insert(project.to_owned(), gate.clone());
        gate
    }

    /// Gives the next spawned tab in this project a server before its start is recorded.
    pub(crate) fn give_server_before_record(project: &str, server: Lease) {
        *RECORD_START.lock().expect("record hook poisoned") = Some((project.to_owned(), server));
    }

    pub(super) fn server_for_record(project: Option<&str>) -> Option<Lease> {
        let mut slot = RECORD_START.lock().expect("record hook poisoned");
        match slot.as_ref() {
            Some((id, _)) if Some(id.as_str()) == project => slot.take().map(|(_, server)| server),
            _ => None,
        }
    }

    /// Gives a running tab the private server that only an OpenCode launch starts. Returns the
    /// tab's own processes.
    pub(crate) fn give_server(
        manager: &super::Manager,
        terminal: &str,
        server: Lease,
    ) -> Arc<dyn ProcessTree> {
        let process = running(manager, terminal);
        *process.server.lock().expect("OpenCode server poisoned") = Some(server);
        process.tree.clone()
    }

    /// What a look at an OpenCode server finds open. Only an OpenCode launch starts a monitor, so
    /// a running tab of another client gets one here.
    pub(crate) fn finds_open(
        manager: &super::Manager,
        terminal: &str,
        permissions: &[Value],
        forms: &[Value],
    ) {
        let process = running(manager, terminal);
        let mut monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        monitor
            .get_or_insert_with(Monitor::alone)
            .finds(permissions, forms);
    }

    /// The monitor of an OpenCode launch on a stand-in for its private server, for a running tab
    /// of another client.
    pub(crate) fn follow_server(
        manager: &super::Manager,
        terminal: &str,
        url: &str,
        cwd: std::path::PathBuf,
    ) {
        let monitor = Monitor::of_standin(url, cwd);
        let process = running(manager, terminal);
        *process.opencode.lock().expect("OpenCode monitor poisoned") = Some(monitor);
    }

    /// The processes of a running tab, to end them as its program itself would.
    pub(crate) fn tree(manager: &super::Manager, terminal: &str) -> Arc<dyn ProcessTree> {
        running(manager, terminal).tree.clone()
    }

    pub(crate) fn gate_pending(manager: &super::Manager, terminal: &str, generation: u64) -> bool {
        let process = running(manager, terminal);
        assert_eq!(process.generation, generation);
        process
            .gate_pending
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn running(manager: &super::Manager, terminal: &str) -> Arc<super::Running> {
        let session = manager.get(terminal).expect("the tab is there");
        session.running().expect("the tab runs")
    }

    /// Move the watcher's next try without changing which reports the real store refused.
    pub(crate) fn owed_report_retry_in(
        manager: &super::Manager,
        terminal: &str,
        delay: std::time::Duration,
    ) -> usize {
        let process = running(manager, terminal);
        let mut owed = process.owed_reports.lock().expect("PTY reports poisoned");
        owed.again = std::time::Instant::now() + delay;
        owed.reports.len()
    }

    /// The next role launch in this project fails after its private server started.
    pub(crate) fn fail_after_server(project: &str, server: Lease) {
        *LAUNCH.lock().expect("launch hook poisoned") = Some((project.to_owned(), server));
    }

    pub(super) fn started_server(project: Option<&str>) -> Option<Lease> {
        let mut slot = LAUNCH.lock().expect("launch hook poisoned");
        match slot.as_ref() {
            Some((id, _)) if Some(id.as_str()) == project => slot.take().map(|(_, server)| server),
            _ => None,
        }
    }

    /// Parks the first request that is about to apply a size of exactly `cols`
    /// columns, until `Gate::open`.
    pub(crate) fn park_resize_of(cols: u16) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *RESIZE.lock().expect("gate poisoned") = Some((cols, gate.clone()));
        gate
    }

    /// Parks the next report of this terminal's agent between its two writes, under the store's lock.
    pub(crate) fn park_report_of(terminal: &str) -> Arc<Gate> {
        park_at("between the writes of a report", terminal)
    }

    /// Parks whoever comes to this step next with this one, until `Gate::open`.
    pub(crate) fn park_at(step: &'static str, of: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        let mut steps = STEPS.lock().expect("gate poisoned");
        steps.push((step, of.to_owned(), gate.clone()));
        gate
    }

    pub(crate) fn passes(step: &str, of: &str) {
        let gate = {
            let mut steps = STEPS.lock().expect("gate poisoned");
            let at = steps.iter().position(|(at, id, _)| *at == step && id == of);
            at.map(|at| steps.swap_remove(at).2)
        };
        if let Some(gate) = gate {
            gate.park();
        }
    }

    pub(crate) fn wait_for_resize_redraw(cols: u16, seq: u64) {
        *REDRAW.lock().expect("redraw hook poisoned") = Some((cols, seq));
    }

    pub(super) fn after_platform_resize(size: Size, ring: &super::Ring) {
        let seq = {
            let mut redraw = REDRAW.lock().expect("redraw hook poisoned");
            match *redraw {
                Some((cols, _)) if cols == size.cols => redraw.take().map(|(_, seq)| seq),
                _ => None,
            }
        };
        if let Some(seq) = seq {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while ring.head() <= seq && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Parks the first handover of this terminal at the point where it holds
    /// the terminal's lock and has not yet judged who owns the size.
    pub(crate) fn park_handover_of(terminal: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *SETTLE.lock().expect("gate poisoned") = Some((terminal.to_owned(), gate.clone()));
        gate
    }

    /// Parks the first election of this terminal that has chosen a successor
    /// from its snapshot and not yet installed it.
    pub(crate) fn park_election_of(terminal: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *INSTALL.lock().expect("gate poisoned") = Some((terminal.to_owned(), gate.clone()));
        gate
    }

    pub(super) fn before_install(terminal: &str) {
        let gate = {
            let mut slot = INSTALL.lock().expect("gate poisoned");
            match slot.as_ref() {
                Some((id, _)) if id == terminal => slot.take().map(|(_, gate)| gate),
                _ => None,
            }
        };
        if let Some(gate) = gate {
            gate.park();
        }
    }

    pub(super) fn after_owner_read(size: Size) {
        let gate = {
            let mut slot = RESIZE.lock().expect("gate poisoned");
            match slot.as_ref() {
                Some((cols, _)) if *cols == size.cols => slot.take().map(|(_, gate)| gate),
                _ => None,
            }
        };
        if let Some(gate) = gate {
            gate.park();
        }
    }

    pub(super) fn before_settle(terminal: &str) {
        let gate = {
            let mut slot = SETTLE.lock().expect("gate poisoned");
            match slot.as_ref() {
                Some((id, _)) if id == terminal => slot.take().map(|(_, gate)| gate),
                _ => None,
            }
        };
        if let Some(gate) = gate {
            gate.park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_HISTORY, MAX_HISTORY, Manager, needs_resize, screen::Screen};

    #[test]
    fn a_size_the_os_holds_needs_no_resize_unless_an_earlier_one_is_unsettled() {
        assert!(!needs_resize((120, 40), (120, 40), false));
        assert!(needs_resize((120, 40), (44, 30), false));
        // The unsettled resize may still land: the owner's size is queued
        // behind it even when the OS shows that size.
        assert!(needs_resize((120, 40), (120, 40), true));
    }

    /// Prints more lines than `history` and the screen hold together, then
    /// checks that the emulator keeps `history` lines and that a snapshot of
    /// the default `snapshot_lines` restores exactly them (core-ipc 5.1, 5.2).
    fn reattach_restores_exactly(history: usize) {
        let snapshot_lines = crate::supervisor::default_snapshot_lines();
        let size = crate::wire::common::Size { cols: 40, rows: 8 };
        let rows = usize::from(size.rows);
        let printed: Vec<_> = (0..history + rows + 100)
            .map(|number| format!("row-{number:05}"))
            .collect();
        let output = printed.join("\r\n");
        let mut screen = Screen::new(size, history);
        screen.render(0, output.len() as u64, output.as_bytes(), size);

        let (_, held, _) = screen.plain_lines(usize::MAX);
        assert!(
            held.len() <= history + rows,
            "the core holds {} history rows, more than {history}",
            held.len() - rows
        );

        let limit = crate::ipc::default_limits().max_snapshot_bytes as usize;
        let replay = screen.snapshot(snapshot_lines, limit);
        let height = std::num::NonZeroU16::new(size.rows).unwrap();
        let width = std::num::NonZeroU16::new(size.cols).unwrap();
        let mut display = vt100::Parser::new(height, width, 2 * history);
        display.process(&replay);
        let mut restored = Vec::new();
        let mut offset = display.screen().scrollback_len();
        while offset > 0 {
            display.screen_mut().set_scrollback(offset);
            let count = offset.min(rows);
            restored.extend(display.screen().rows(0, width.get()).take(count));
            offset -= count;
        }
        display.screen_mut().set_scrollback(0);
        restored.extend(display.screen().rows(0, width.get()));
        assert_eq!(
            restored,
            printed[printed.len() - history - rows..],
            "a reattach must restore exactly the last {history} history rows and the screen"
        );
    }

    #[test]
    fn only_codex_own_record_says_that_its_question_about_hooks_is_open() {
        let size = crate::wire::common::Size { cols: 40, rows: 8 };
        let mut screen = Screen::new(size, DEFAULT_HISTORY);
        let mut head = 0;
        for (output, open) in [
            // The dialog's words on the screen prove nothing: an agent can print them.
            ("Hooks need review", None),
            (
                "\x1b]7501;state=blocked:app=codex:kind=permission:id=startup/trust\x1b\\",
                None,
            ),
            ("\x1b]7501;state=blocked:app=codex:kind=perm", None),
            ("ission:id=startup/hooks\x1b\\", Some(true)),
            ("\x1b]7501;state=clear:id=startup/trust\x1b\\", Some(true)),
            ("\x1b]7501;state=idle:app=codex\x1b\\", Some(true)),
            ("\x1b]7501;state=clear:id=startup/hooks\x1b\\", Some(false)),
        ] {
            head += output.len() as u64;
            screen.render(0, head, output.as_bytes(), size);
            assert_eq!(screen.codex_hook_review(), open, "{output:?}");
        }
        screen.new_generation(head, size);
        assert_eq!(screen.codex_hook_review(), None);
    }

    #[test]
    fn the_default_reattach_restores_exactly_the_history_the_core_keeps() {
        reattach_restores_exactly(DEFAULT_HISTORY);
    }

    #[test]
    fn a_projects_history_is_what_the_emulator_keeps_and_a_reattach_restores() {
        reattach_restores_exactly(2_500);
    }

    #[test]
    fn the_bound_of_the_history_is_kept_and_restored_whole() {
        reattach_restores_exactly(MAX_HISTORY);
    }

    #[test]
    fn a_terminal_takes_its_projects_history_and_one_without_it_the_default() {
        let manager = Manager::new(262_144, MAX_HISTORY, std::time::Duration::from_secs(1));
        assert_eq!(manager.history(Some("project")), DEFAULT_HISTORY);
        manager.set_histories(vec![("project".into(), 2_500), ("quiet".into(), 0)]);
        assert_eq!(manager.history(Some("project")), 2_500);
        assert_eq!(manager.history(Some("quiet")), 0);
        assert_eq!(manager.history(Some("other")), DEFAULT_HISTORY);
        assert_eq!(manager.history(None), DEFAULT_HISTORY);
        manager.set_history("project", MAX_HISTORY as u32);
        assert_eq!(manager.history(Some("project")), MAX_HISTORY);
    }
}
