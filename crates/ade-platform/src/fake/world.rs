//! The fakes' simulated machine: processes, containment units, byte channels and terminals under
//! one lock and one condition variable. Programs run on their own threads and reach the machine
//! only through `ProcCtx`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::Environment;
use crate::api::ipc::UserId;
use crate::api::lifetime::InstanceRecord;
use crate::api::process::UnitState;
use crate::api::pty::{Settled, TerminalState};
use crate::types::{BootId, Containment, ExitStatus, ProcessIdentity, PtySize, Signal};

pub(crate) type UnitId = u64;
pub(crate) type ChanId = u64;

/// A program the fakes can run: gets its context and its argv[1..].
pub type FakeProgram = Arc<dyn Fn(ProcCtx, Vec<String>) + Send + Sync>;

/// Which containment the fakes model (1.5.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FakeContainment {
    /// Linux under systemd: complete, `Empty` provable.
    Cgroup,
    /// Linux without a user manager, and macOS: incomplete.
    Session,
    /// Windows: complete.
    Job,
}

pub(crate) struct World {
    state: Mutex<State>,
    changed: Condvar,
}

pub(crate) struct Proc {
    pub identity: ProcessIdentity,
    pub unit: UnitId,
    pub session: u32,
    pub pgrp: u32,
    pub parent: Option<u32>,
    pub alive: bool,
    pub status: Option<ExitStatus>,
    /// Signals the program catches; others take their default action at once.
    pub handled: bool,
    pub pending: VecDeque<Signal>,
    pub stdin: Option<ChanId>,
    pub stdout: Option<ChanId>,
    pub stderr: Option<ChanId>,
    pub terminal: Option<UnitId>,
    pub seen_resizes: u64,
}

pub(crate) struct Unit {
    pub containment: Containment,
    pub instance: u64,
    pub root: u32,
    /// A PTY unit's terminal has the same id as the unit.
    pub pty: bool,
}

#[derive(Default)]
pub(crate) struct Chan {
    pub buf: VecDeque<u8>,
    pub cap: usize,
    /// Every writer is gone: the reader sees end of file once `buf` is empty.
    pub write_closed: bool,
    /// The reader is gone: writers fail.
    pub read_closed: bool,
    /// Bytes ever written; positions for `Settled` ordering.
    pub total_in: u64,
}

pub(crate) enum ClosePhase {
    NotStarted,
    Running,
    Done(Result<crate::api::process::StopReport, String>),
}

pub(crate) struct ResizeReq {
    pub id: u64,
    pub size: PtySize,
    pub timed_out: bool,
    pub outcome: Option<bool>,
}

pub(crate) struct Term {
    pub input: ChanId,
    pub output: ChanId,
    pub isig: bool,
    pub size: PtySize,
    pub resizes_applied: u64,
    pub state: TerminalState,
    /// The child's pid once the OS part of the spawn has made it.
    pub created: Option<u32>,
    pub spawn_returned: bool,
    pub abandoned: bool,
    pub detached: bool,
    pub in_sink: bool,
    pub reader_done: bool,
    pub stop_reader: bool,
    pub reader_thread: Option<std::thread::ThreadId>,
    pub settled: VecDeque<(u64, Settled)>,
    pub delivered: u64,
    pub dropped_after_detach: u64,
    pub resize_reqs: Vec<ResizeReq>,
    pub resize_worker: bool,
    pub next_resize: u64,
    pub close: ClosePhase,
    pub closer_hung: bool,
    pub fg_pgrp: u32,
    pub input_fault: Option<usize>,
    /// Cancelled writes whose completion has not arrived: the reader does not end before them.
    pub pending_inputs: usize,
}

/// A bound fake endpoint: connections go to its listener through the channel.
pub(crate) struct Endpoint {
    pub instance: u64,
    /// Which bind made it, so a listener drops only its own endpoint.
    pub id: u64,
    /// The OS user of the serving process, which a client checks (2.4).
    pub user: UserId,
    pub sender: tokio::sync::mpsc::UnboundedSender<PendingConn>,
}

/// A connection waiting for `accept`.
pub(crate) struct PendingConn {
    pub stream: tokio::io::DuplexStream,
    pub user: UserId,
    pub pid: u32,
}

/// Machine-wide state the lifetime and IPC fakes share between platform instances.
#[derive(Default)]
pub(crate) struct CoreState {
    /// The instance holding the core lock, and the guard generation that holds it.
    pub lock: Option<(u64, u64)>,
    pub next_guard: u64,
    pub record: Option<InstanceRecord>,
    pub installed: bool,
    pub autostart: bool,
    /// Instances asked to stop.
    pub stop_requested: BTreeSet<u64>,
    /// Instances that stop by themselves when asked (cores `start()` made).
    pub auto_stop: BTreeSet<u64>,
}

pub(crate) struct State {
    pub next_pid: u32,
    /// Pids whose program thread has not finished. As on an OS, such a pid is not free for
    /// reuse: the thread still ends its process by pid when it returns.
    pub exiting: BTreeSet<u32>,
    pub next_started: u64,
    pub next_id: u64,
    pub boot: BootId,
    pub user: UserId,
    pub containment: FakeContainment,
    pub procs: BTreeMap<u32, Proc>,
    pub units: HashMap<UnitId, Unit>,
    pub chans: HashMap<ChanId, Chan>,
    pub terms: HashMap<UnitId, Term>,
    pub programs: HashMap<PathBuf, FakeProgram>,
    pub core: CoreState,
    /// Each platform instance's own core process.
    pub cores: HashMap<u64, u32>,
    /// Bound endpoints by address.
    pub endpoints: HashMap<String, Endpoint>,
    /// Calls the test released after making them hang.
    pub hang_released: bool,
}

pub(crate) fn signal_number(signal: Signal) -> i32 {
    match signal {
        Signal::Hangup => 1,
        Signal::Interrupt => 2,
        Signal::Kill => 9,
        Signal::Terminate => 15,
    }
}

pub(crate) fn signal_name(signal: Signal) -> &'static str {
    match signal {
        Signal::Hangup => "SIGHUP",
        Signal::Interrupt => "SIGINT",
        Signal::Kill => "SIGKILL",
        Signal::Terminate => "SIGTERM",
    }
}

pub(crate) fn killed_by(signal: Signal) -> ExitStatus {
    ExitStatus::UnixSignal {
        signal: signal_number(signal),
        name: Some(signal_name(signal).to_owned()),
        core_dumped: false,
    }
}

impl World {
    pub(crate) fn new(containment: FakeContainment) -> Arc<World> {
        Arc::new(World {
            state: Mutex::new(State {
                next_pid: 4000,
                exiting: BTreeSet::new(),
                next_started: 1_765_185_600_000_000,
                next_id: 1,
                boot: BootId::Known("6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9".into()),
                user: UserId::Uid(1000),
                containment,
                procs: BTreeMap::new(),
                units: HashMap::new(),
                chans: HashMap::new(),
                terms: HashMap::new(),
                programs: HashMap::new(),
                core: CoreState::default(),
                cores: HashMap::new(),
                endpoints: HashMap::new(),
                hang_released: false,
            }),
            changed: Condvar::new(),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn notify(&self) {
        self.changed.notify_all();
    }

    /// Waits until `done` holds or `deadline` passes; returns the guard and whether `done` held.
    pub(crate) fn wait_until<'a>(
        &'a self,
        mut guard: MutexGuard<'a, State>,
        deadline: Option<Instant>,
        mut done: impl FnMut(&mut State) -> bool,
    ) -> (MutexGuard<'a, State>, bool) {
        loop {
            if done(&mut guard) {
                return (guard, true);
            }
            let step = match deadline {
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return (guard, false);
                    }
                    (deadline - now).min(Duration::from_millis(50))
                }
                None => Duration::from_millis(50),
            };
            guard = self
                .changed
                .wait_timeout(guard, step)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}

impl State {
    pub(crate) fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(crate) fn new_chan(&mut self, cap: usize) -> ChanId {
        let id = self.next_id();
        self.chans.insert(
            id,
            Chan {
                cap,
                ..Chan::default()
            },
        );
        id
    }

    /// A new process record; `session` and `pgrp` default to the new pid.
    pub(crate) fn new_proc(
        &mut self,
        unit: UnitId,
        parent: Option<u32>,
        session: Option<u32>,
        pgrp: Option<u32>,
    ) -> u32 {
        let pid = self.next_pid;
        self.next_pid += 1;
        self.next_started += 1_000;
        let boot = match self.containment {
            FakeContainment::Job => BootId::Unknown.as_str().to_owned(),
            _ => self.boot.as_str().to_owned(),
        };
        let identity = ProcessIdentity {
            pid,
            started: self.next_started.to_string(),
            boot,
        };
        self.procs.insert(
            pid,
            Proc {
                identity,
                unit,
                session: session.unwrap_or(pid),
                pgrp: pgrp.unwrap_or(pid),
                parent,
                alive: true,
                status: None,
                handled: false,
                pending: VecDeque::new(),
                stdin: None,
                stdout: None,
                stderr: None,
                terminal: None,
                seen_resizes: 0,
            },
        );
        pid
    }

    /// A process whose pid is taken by force, for pid-reuse tests. None if that pid is alive.
    pub(crate) fn proc_with_pid(&mut self, pid: u32, unit: UnitId) -> Option<ProcessIdentity> {
        if self.procs.get(&pid).is_some_and(|p| p.alive) {
            return None;
        }
        let saved = self.next_pid;
        self.next_pid = pid;
        let new = self.new_proc(unit, None, None, None);
        self.next_pid = saved.max(pid + 1);
        Some(self.procs[&new].identity.clone())
    }

    pub(crate) fn new_unit(&mut self, instance: u64, tag: &str, pty: bool) -> UnitId {
        let id = self.next_id();
        let containment = match self.containment {
            FakeContainment::Cgroup => Containment::Cgroup {
                path: format!("user.slice/ade-core.service/term/{tag}~{id}"),
            },
            // The session id is the root's pid, filled in by `set_root`.
            FakeContainment::Session => Containment::Session {
                sid: 0,
                tty: pty.then_some(34_816 + id),
            },
            FakeContainment::Job => Containment::Job,
        };
        self.units.insert(
            id,
            Unit {
                containment,
                instance,
                root: 0,
                pty,
            },
        );
        id
    }

    pub(crate) fn set_root(&mut self, unit: UnitId, root: u32) {
        if let Some(u) = self.units.get_mut(&unit) {
            u.root = root;
            if let Containment::Session { sid, .. } = &mut u.containment {
                *sid = root;
            }
        }
    }

    pub(crate) fn complete(&self, unit: UnitId) -> bool {
        self.units
            .get(&unit)
            .is_some_and(|u| u.containment.proves_completeness())
    }

    /// Live members as the containment can see them (1.5.1): every process of a complete unit;
    /// in session mode, the root's session plus descendants through live parents.
    pub(crate) fn members(&self, unit: UnitId) -> Vec<u32> {
        let Some(u) = self.units.get(&unit) else {
            return Vec::new();
        };
        if u.containment.proves_completeness() {
            return self
                .procs
                .values()
                .filter(|p| p.alive && p.unit == unit)
                .map(|p| p.identity.pid)
                .collect();
        }
        let Some(root) = self.procs.get(&u.root) else {
            return Vec::new();
        };
        let root_started: u64 = root.identity.started.parse().unwrap_or(0);
        let boot = root.identity.boot.clone();
        let sid = root.session;
        let mut found: BTreeSet<u32> = self
            .procs
            .values()
            .filter(|p| {
                p.alive
                    && p.session == sid
                    && p.identity.boot == boot
                    && p.identity.started.parse::<u64>().unwrap_or(0) >= root_started
            })
            .map(|p| p.identity.pid)
            .collect();
        loop {
            let more: Vec<u32> = self
                .procs
                .values()
                .filter(|p| {
                    p.alive
                        && !found.contains(&p.identity.pid)
                        && p.parent.is_some_and(|parent| found.contains(&parent))
                })
                .map(|p| p.identity.pid)
                .collect();
            if more.is_empty() {
                break;
            }
            found.extend(more);
        }
        found.into_iter().collect()
    }

    pub(crate) fn unit_state(&self, unit: UnitId) -> UnitState {
        let members = self.members(unit);
        if self.complete(unit) {
            if members.is_empty() {
                UnitState::Empty
            } else {
                UnitState::Live {
                    members: members.len(),
                }
            }
        } else if members.is_empty() {
            UnitState::NoneFound
        } else {
            UnitState::Found {
                members: members
                    .iter()
                    .map(|pid| self.procs[pid].identity.clone())
                    .collect(),
            }
        }
    }

    pub(crate) fn root_status(&self, unit: UnitId) -> Option<ExitStatus> {
        let root = self.units.get(&unit)?.root;
        self.procs.get(&root).and_then(|p| p.status.clone())
    }

    pub(crate) fn root_alive(&self, unit: UnitId) -> bool {
        self.units
            .get(&unit)
            .and_then(|u| self.procs.get(&u.root))
            .is_some_and(|p| p.alive)
    }

    /// Ends a process with `status`, closing the channel ends it held.
    #[track_caller]
    pub(crate) fn end(&mut self, pid: u32, status: ExitStatus) {
        let Some(proc) = self.procs.get_mut(&pid) else {
            return;
        };
        if !proc.alive {
            return;
        }
        eprintln!(
            "ADE1133 boot={} end pid={pid} status={status:?} caller={}",
            proc.identity.boot,
            std::panic::Location::caller()
        );
        proc.alive = false;
        proc.status = Some(status);
        let (stdin, stdout, stderr) = (proc.stdin, proc.stdout, proc.stderr);
        for chan in [stdout, stderr].into_iter().flatten() {
            let held = self
                .procs
                .values()
                .any(|p| p.alive && (p.stdout == Some(chan) || p.stderr == Some(chan)));
            if !held && let Some(c) = self.chans.get_mut(&chan) {
                c.write_closed = true;
            }
        }
        if let Some(chan) = stdin {
            let held = self
                .procs
                .values()
                .any(|p| p.alive && p.stdin == Some(chan));
            if !held && let Some(c) = self.chans.get_mut(&chan) {
                c.read_closed = true;
            }
        }
        // Orphans are adopted by init: the parent link is gone (1.5.1, session mode).
        for p in self.procs.values_mut() {
            if p.parent == Some(pid) {
                p.parent = None;
            }
        }
    }

    /// Delivers `signal` to one process: caught signals queue for the program, the rest take their
    /// default action (end the process) at once. KILL is never caught.
    pub(crate) fn deliver(&mut self, pid: u32, signal: Signal) {
        let Some(proc) = self.procs.get_mut(&pid) else {
            return;
        };
        if !proc.alive {
            return;
        }
        eprintln!(
            "ADE1133 boot={} signal pid={pid} kind={signal:?} handled={}",
            proc.identity.boot, proc.handled
        );
        if proc.handled && signal != Signal::Kill {
            proc.pending.push_back(signal);
        } else {
            let status = self.signal_status(signal);
            self.end(pid, status);
        }
    }

    /// How a process that exits with `code` reads back on the modelled OS.
    pub(crate) fn exit_status(&self, code: u32) -> ExitStatus {
        match self.containment {
            FakeContainment::Job => ExitStatus::WindowsCode { code },
            _ => ExitStatus::UnixCode {
                code: (code & 0xff) as u8,
            },
        }
    }

    /// How a process ended by `signal` reads back: a Unix signal status, or on the Windows model
    /// the code 1 that `TerminateJobObject(job, 1)` leaves (1.6).
    pub(crate) fn signal_status(&self, signal: Signal) -> ExitStatus {
        match self.containment {
            FakeContainment::Job => ExitStatus::WindowsCode { code: 1 },
            _ => killed_by(signal),
        }
    }

    pub(crate) fn signal_members(&mut self, unit: UnitId, signal: Signal) -> usize {
        let members = self.members(unit);
        for pid in &members {
            self.deliver(*pid, signal);
        }
        members.len()
    }

    pub(crate) fn kill_unit(&mut self, unit: UnitId) {
        self.signal_members(unit, Signal::Kill);
    }

    /// The terminal's foreground group: the root's group while any member of it lives.
    pub(crate) fn foreground(&self, unit: UnitId) -> Vec<u32> {
        let Some(term) = self.terms.get(&unit) else {
            return Vec::new();
        };
        self.procs
            .values()
            .filter(|p| p.alive && p.pgrp == term.fg_pgrp && p.session == term.fg_pgrp)
            .map(|p| p.identity.pid)
            .collect()
    }

    pub(crate) fn alive_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        self.procs
            .get(&pid)
            .filter(|p| p.alive)
            .map(|p| p.identity.clone())
    }
}

/// Why a program's call into the machine failed: the process is gone.
#[derive(Debug)]
pub struct Gone;

/// What a program waits for.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Signal(Signal),
    Input(Vec<u8>),
    Eof,
    Resize(PtySize),
    Tick,
}

/// A fake process's view of the machine.
pub struct ProcCtx {
    pub(crate) world: Arc<World>,
    pub(crate) pid: u32,
    pub(crate) env: Environment,
}

impl ProcCtx {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn environment(&self) -> &Environment {
        &self.env
    }

    /// The name the real fixture writes for `signal` on the modelled OS: a Unix signal name, or
    /// the console event Windows delivers instead (1.6).
    pub fn signal_label(&self, signal: Signal) -> &'static str {
        if self.world.lock().containment == FakeContainment::Job {
            match signal {
                Signal::Interrupt => "CTRL_C",
                Signal::Hangup => "CTRL_CLOSE",
                Signal::Terminate => "CTRL_OTHER",
                Signal::Kill => "SIGKILL",
            }
        } else {
            signal_name(signal)
        }
    }

    /// From now on HUP, TERM and INT queue as events instead of ending the process.
    pub fn catch_signals(&self) {
        if let Some(p) = self.world.lock().procs.get_mut(&self.pid) {
            p.handled = true;
        }
    }

    /// Turns the terminal's ISIG on or off (`--raw`).
    pub fn set_isig(&self, on: bool) {
        let mut state = self.world.lock();
        let term = state.procs.get(&self.pid).and_then(|p| p.terminal);
        if let Some(term) = term.and_then(|t| state.terms.get_mut(&t)) {
            term.isig = on;
        }
    }

    pub fn terminal_size(&self) -> Option<PtySize> {
        let state = self.world.lock();
        let term = state.procs.get(&self.pid)?.terminal?;
        state.terms.get(&term).map(|t| t.size)
    }

    /// The next event: a caught signal first, then a resize, then input (when `reading`).
    pub fn next_event(&self, reading: bool, timeout: Duration) -> Result<Event, Gone> {
        let deadline = Instant::now() + timeout;
        let pid = self.pid;
        let mut event = None;
        let guard = self.world.lock();
        let (guard, _) = self.world.wait_until(guard, Some(deadline), |state| {
            let Some(proc) = state.procs.get_mut(&pid) else {
                return true;
            };
            if !proc.alive {
                return true;
            }
            if let Some(signal) = proc.pending.pop_front() {
                event = Some(Event::Signal(signal));
                return true;
            }
            let (stdin, terminal, seen) = (proc.stdin, proc.terminal, proc.seen_resizes);
            if let Some(term) = terminal.and_then(|t| state.terms.get(&t))
                && term.resizes_applied > seen
            {
                let size = term.size;
                let applied = term.resizes_applied;
                if let Some(proc) = state.procs.get_mut(&pid) {
                    proc.seen_resizes = applied;
                }
                event = Some(Event::Resize(size));
                return true;
            }
            if !reading {
                return false;
            }
            let closing = terminal.and_then(|t| state.terms.get(&t)).is_some_and(|t| {
                !matches!(
                    t.state,
                    TerminalState::Open | TerminalState::InputFaulted { .. }
                )
            });
            let Some(chan) = stdin.and_then(|c| state.chans.get_mut(&c)) else {
                event = Some(Event::Eof);
                return true;
            };
            if !chan.buf.is_empty() {
                let n = chan.buf.len().min(4096);
                event = Some(Event::Input(chan.buf.drain(..n).collect()));
                return true;
            }
            if chan.write_closed || closing {
                event = Some(Event::Eof);
                return true;
            }
            false
        });
        // Read while the guard is still held, then release it: locking again here would deadlock.
        let alive = guard.procs.get(&pid).is_some_and(|p| p.alive);
        drop(guard);
        self.world.notify();
        match event {
            Some(event) => Ok(event),
            None if alive => Ok(Event::Tick),
            None => Err(Gone),
        }
    }

    /// Writes all of `bytes` to stdout, waiting while the channel is full. Err once the process
    /// is gone or nobody reads any more.
    pub fn write_out(&self, mut bytes: &[u8]) -> Result<(), Gone> {
        let pid = self.pid;
        while !bytes.is_empty() {
            let mut failed = false;
            let mut wrote = 0;
            let guard = self.world.lock();
            let (_guard, _) = self.world.wait_until(guard, None, |state| {
                let Some(proc) = state.procs.get(&pid) else {
                    failed = true;
                    return true;
                };
                if !proc.alive {
                    failed = true;
                    return true;
                }
                let Some(chan) = proc.stdout.and_then(|c| state.chans.get_mut(&c)) else {
                    wrote = bytes.len();
                    return true;
                };
                if chan.read_closed {
                    failed = true;
                    return true;
                }
                let room = chan.cap.saturating_sub(chan.buf.len());
                if room == 0 {
                    return false;
                }
                wrote = room.min(bytes.len());
                chan.buf.extend(&bytes[..wrote]);
                chan.total_in += wrote as u64;
                true
            });
            self.world.notify();
            if failed {
                return Err(Gone);
            }
            bytes = &bytes[wrote..];
        }
        Ok(())
    }

    /// Starts a child in this process's unit running `program` with `args`; with `setsid` it gets
    /// a session and group of its own. Its stdio is the null device.
    pub fn spawn_child(
        &self,
        program: PathBuf,
        args: Vec<String>,
        setsid: bool,
    ) -> Result<u32, Gone> {
        let key = super::program::key(&program);
        let (child, run) = {
            let mut state = self.world.lock();
            let Some(parent) = state.procs.get(&self.pid).filter(|p| p.alive) else {
                return Err(Gone);
            };
            let (unit, session, pgrp) = (parent.unit, parent.session, parent.pgrp);
            let run = state.programs.get(&key).cloned();
            let child = if setsid {
                state.new_proc(unit, Some(self.pid), None, None)
            } else {
                state.new_proc(unit, Some(self.pid), Some(session), Some(pgrp))
            };
            (child, run)
        };
        let run = run.unwrap_or_else(super::program::fixture_program);
        super::program::start(self.world.clone(), child, run, args, self.env.clone());
        Ok(child)
    }

    pub fn exit(&self, code: u32) {
        let mut state = self.world.lock();
        let status = state.exit_status(code);
        state.end(self.pid, status);
        drop(state);
        self.world.notify();
    }

    pub fn die_by(&self, signal: Signal) {
        let mut state = self.world.lock();
        let status = state.signal_status(signal);
        state.end(self.pid, status);
        drop(state);
        self.world.notify();
    }

    /// Sleeps up to `duration`, waking early for a caught signal. Err once the process is gone.
    pub fn sleep(&self, duration: Duration) -> Result<Option<Signal>, Gone> {
        match self.next_event(false, duration)? {
            Event::Signal(signal) => Ok(Some(signal)),
            _ => Ok(None),
        }
    }
}
