//! macOS session containment, process reaping and crash recovery (contract 1.5).
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::identity::{start_variables, unique_ids};
use super::kqueue::{self, ExitWatch};
use super::libproc::{self, ProcInfo, gone, positive_pid};
use crate::api::process::{KILL_WAIT, MEMBERS_BOUND, SUPERVISOR_BOUND};
use crate::unix::process::{self as unix, Mailbox, cvt, poll, poll_fd};
use crate::{
    BootId, CLOSE_EXTRA, Containment, Environment, ExactSurvivor, ExitStatus, KillOutcome,
    LaunchSpec, Members, NativeContext, PipedChild, PipedStdio, PlatformError, ProcessIdentity,
    ProcessSupervisor, ProcessTree, RecordedTree, Signal, Stage, StopReport, Survivors, Trace,
    UnitState, UserId,
};

const SAMPLE: Duration = Duration::from_millis(15);
/// How long a stop that found no member keeps checking before it settles for `NoneFound`, so a
/// zombie launchd has not reaped yet does not decide the answer (platform.md 1.5.1, Mac-3).
const EMPTY_PROOF_SETTLE: Duration = Duration::from_millis(200);
/// The variables the core starts each terminal with; a detached process that still carries both
/// values of a tree is that tree's helper (platform.md 1.5.1, Mac-3).
const TERMINAL_VARIABLES: [&str; 2] = ["ADE_TERMINAL_ID", "ADE_GENERATION"];
/// Full listings the proof of an empty session makes one after the other (platform.md 1.5.1,
/// step 3).
const SESSION_LISTINGS: usize = 2;

#[derive(Default)]
struct Registry(Mutex<Vec<Weak<Tree>>>);

#[derive(Clone)]
pub(super) struct Host {
    boot: BootId,
    registry: Arc<Registry>,
    pub(super) trace: Arc<Trace>,
}

impl Host {
    pub(super) fn new(ctx: &NativeContext) -> Self {
        Self {
            boot: libproc::boot_id(),
            registry: ctx.shared(),
            trace: ctx.trace.clone(),
        }
    }

    pub(super) fn spawn(
        &self,
        spec: &LaunchSpec,
        mut command: Command,
        tty: Option<u64>,
    ) -> Result<(Arc<Tree>, Pipes), PlatformError> {
        let watch =
            ExitWatch::new().map_err(|error| PlatformError::io("create process kqueue", error))?;
        unix::session(&mut command, tty.is_some(), || Ok(()))?;
        let mut child = command.spawn().map_err(unix::spawn_error)?;
        let pid = child.id();
        let info = ProcInfo::read(pid);
        let registration = watch.register(&child);
        let (info, watch) = match (info, registration) {
            (Ok(info), Ok(())) => (info, Some(watch)),
            (Ok(info), Err(error)) if gone(&error) => (info, None),
            (Err(error), _) | (_, Err(error)) => {
                // The unreaped pid still belongs to our child, which created its own group.
                let _ = kill_group(pid, libc::SIGKILL);
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::io("identify or watch child", error));
            }
        };
        let pipes = Pipes {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
        };
        let tree = Arc::new(Tree {
            boot: self.boot.clone(),
            trace: self.trace.clone(),
            tag: spec.tag.clone(),
            identity: info.identity(&self.boot),
            started: info.started,
            containment: Containment::Session { sid: pid, tty },
            tty,
            lineage: Mutex::new(Lineage::of_root(pid, info.started)),
            variables: terminal_variables(&spec.env),
            watch: Mutex::new(watch),
            child: Mutex::new(child),
            status: Mutex::new(None),
            exited: Condvar::new(),
        });
        {
            let mut registry = self.registry.0.lock().unwrap();
            registry.retain(|tree| tree.strong_count() != 0);
            registry.push(Arc::downgrade(&tree));
        }
        tree.emit(Stage::ProcessCreated);
        tree.emit(Stage::Contained);
        // Registration can race a fast exit. Check once before relying on kqueue.
        tree.reap(Some(Instant::now()));
        Ok((tree, pipes))
    }
}

pub(super) struct Pipes {
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
}

/// What any check of one tree has seen, kept for the proof of an empty session (platform.md 1.5.1).
#[derive(Clone)]
struct Lineage {
    /// Members by pid and start time.
    members: HashSet<(u32, u128)>,
    /// Process groups of those members.
    groups: HashSet<u32>,
    /// Sessions of those members.
    sessions: HashSet<u32>,
}

impl Lineage {
    /// The root leads its own session and group from `setsid` at spawn, so both ids are its pid.
    fn of_root(pid: u32, started: u128) -> Self {
        Self {
            members: HashSet::from([(pid, started)]),
            groups: HashSet::from([pid]),
            sessions: HashSet::from([pid]),
        }
    }

    fn remember(&mut self, members: &[ProcInfo]) {
        for info in members {
            self.members.insert((info.pid, info.started));
            if info.group != 0 {
                self.groups.insert(info.group);
            }
            if let Some(session) = session_of(info.pid) {
                self.sessions.insert(session);
            }
        }
    }
}

pub(super) struct Tree {
    boot: BootId,
    trace: Arc<Trace>,
    tag: String,
    identity: ProcessIdentity,
    started: u128,
    containment: Containment,
    tty: Option<u64>,
    lineage: Mutex<Lineage>,
    /// Both of `TERMINAL_VARIABLES` with their values, when the launch set them.
    variables: Option<Vec<(OsString, OsString)>>,
    /// `None` once the root is reaped, or when it ended before it could be registered: the core
    /// keeps an ended tree, and a kept tree holds no descriptor (platform.md 1.5.1).
    watch: Mutex<Option<ExitWatch>>,
    child: Mutex<Child>,
    status: Mutex<Option<ExitStatus>>,
    exited: Condvar,
}

impl Tree {
    pub(super) fn foreground_session(&self) -> Option<crate::ForegroundSession> {
        let foreground = || {
            let root = ProcInfo::read(self.identity.pid).ok()?;
            (root.alive
                && root.started == self.started
                && root.tty.is_some()
                && root.tty == self.tty
                && root.foreground != 0)
                .then_some(root.foreground)
        };
        let group = foreground()?;
        let in_job = |info: ProcInfo| {
            info.alive
                && info.started >= self.started
                && info.group == group
                && info.tty == self.tty
                && info.in_session(self.identity.pid)
        };
        let leader = ProcInfo::read(group).ok().filter(|&info| in_job(info))?;
        let exe = leader.executable()?;
        let (info, client) = if let Some(client) = crate::unix::pty::foreground_client(&exe) {
            (leader, client)
        } else if exe.file_name().is_some_and(|name| name == "node") {
            let (members, complete) = self.snapshot(Instant::now() + Duration::from_millis(25));
            if !complete {
                return None;
            }
            let mut children = members
                .into_iter()
                .filter(|&info| in_job(info) && info.parent == group)
                .filter_map(|info| {
                    Some((
                        info,
                        crate::unix::pty::foreground_client(&info.executable()?)?,
                    ))
                });
            let child = children.next()?;
            if children.next().is_some() {
                return None;
            }
            child
        } else {
            return None;
        };
        let cwd = info.cwd()?;
        let current = ProcInfo::read(info.pid).ok()?;
        (current.started == info.started && in_job(current) && foreground() == Some(group))
            .then_some(crate::ForegroundSession {
                client,
                pid: info.pid,
                started_ms: i64::try_from(info.started / 1000).ok()?,
                cwd,
                home: None,
            })
    }

    pub(super) fn emit(&self, stage: Stage) {
        self.trace.emit(&self.tag, Some(self.identity.pid), stage);
    }

    fn members_from(&self, stats: &[ProcInfo], deadline: Instant) -> (Vec<ProcInfo>, bool) {
        let root = self.identity.pid;
        if stats
            .iter()
            .any(|info| info.pid == root && info.started != self.started)
        {
            return (vec![], true);
        }
        let eligible = |info: &&ProcInfo| info.alive && info.started >= self.started;
        let mut members = Vec::new();
        let mut pids = HashSet::new();
        let mut groups = HashSet::new();
        for info in stats.iter().filter(eligible) {
            if Instant::now() >= deadline {
                return (members, false);
            }
            // A live session can retain job-control groups after the leader exits and
            // the controlling terminal goes away. getsid confirms those group candidates.
            if info.pid == root || info.in_session(root) {
                members.push(*info);
                pids.insert(info.pid);
                if info.group != 0 {
                    groups.insert(info.group);
                }
            }
        }
        loop {
            let previous = members.len();
            for info in stats.iter().filter(eligible) {
                if Instant::now() >= deadline {
                    return (members, false);
                }
                if (pids.contains(&info.parent) || groups.contains(&info.group))
                    && pids.insert(info.pid)
                {
                    members.push(*info);
                    if info.group != 0 {
                        groups.insert(info.group);
                    }
                }
            }
            if members.len() == previous {
                return (members, true);
            }
        }
    }

    fn snapshot(&self, deadline: Instant) -> (Vec<ProcInfo>, bool) {
        // Reserve part of the budget for matching a partial kernel snapshot.
        let stats = libproc::snapshot(
            Instant::now() + deadline.saturating_duration_since(Instant::now()) / 2,
        );
        let (mut members, finished) = self.members_from(&stats.processes, deadline);
        if !members.iter().any(|info| info.pid == self.identity.pid)
            && let Ok(root) = ProcInfo::read(self.identity.pid)
            && root.alive
            && root.started == self.started
        {
            members.push(root);
        }
        self.lineage
            .lock()
            .expect("tree lineage poisoned")
            .remember(&members);
        (members, finished && stats.finished)
    }

    /// Blocking, bounded by 1 s. Control 3.3: `pid` is inside when it, or one of its parents, is
    /// the root, a process of the root's session, or a process started with every one of
    /// `variables`, and every process on that line started no earlier than the root. A failed
    /// read of the variables finds nothing. `None`: `pid` is gone or a zombie, a parent was reused
    /// during the walk, or the walk passed its bound.
    fn contains(&self, pid: u32, variables: &[(&str, &str)]) -> Option<bool> {
        let root = self.identity.pid;
        let deadline = Instant::now() + MEMBERS_BOUND;
        let mut current = ProcInfo::read(pid).ok().filter(|info| info.alive)?;
        loop {
            if current.started < self.started {
                return Some(false);
            }
            if (current.pid == root && current.started == self.started)
                || current.in_session(root)
                || started_with(current.pid, variables)
            {
                return Some(true);
            }
            if current.parent <= 1 || Instant::now() >= deadline {
                return (current.parent <= 1).then_some(false);
            }
            let parent = ProcInfo::read(current.parent).ok()?;
            // A parent younger than its child holds a pid that its real parent gave up
            // during the walk.
            if parent.started > current.started {
                return None;
            }
            current = parent;
        }
    }

    /// `NoneFound` becomes `SessionEmpty` only by the proof of platform.md 1.5.1, finished by
    /// `deadline`. macOS never reports `Empty`: a process that left the session while no check saw
    /// it is outside the proof (platform.md 1.5.1, "The scope of `SessionEmpty`"). A detached
    /// helper that carries the tree's variables turns the answer into `Found`. The flag is true
    /// when the proof held, so a stop ends without signalling such a helper.
    fn unit_from(
        &self,
        members: Vec<ProcInfo>,
        finished: bool,
        deadline: Instant,
    ) -> (UnitState, bool) {
        let unit = self.found_from(members, finished);
        if !matches!(unit, UnitState::NoneFound) || !self.proves_session_empty(deadline) {
            return (unit, false);
        }
        let helpers = self.detached_helpers(deadline);
        if helpers.is_empty() {
            (UnitState::SessionEmpty, true)
        } else {
            (self.found_from(helpers, true), true)
        }
    }

    /// Processes of this user, started after the root, that carry both of the tree's variables
    /// (platform.md 1.5.1, "A detached helper"). Best effort: a read that fails or passes the
    /// deadline leaves that process out, because the variables never prove a unit empty.
    fn detached_helpers(&self, deadline: Instant) -> Vec<ProcInfo> {
        let Some(variables) = &self.variables else {
            return Vec::new();
        };
        let Ok(pids) = libproc::all_pids(deadline) else {
            return Vec::new();
        };
        // SAFETY: getuid has no preconditions and cannot fail.
        let user = unsafe { libc::getuid() };
        let own = std::process::id();
        let mut helpers = Vec::new();
        for pid in pids.into_iter().filter_map(|pid| u32::try_from(pid).ok()) {
            if Instant::now() >= deadline {
                break;
            }
            if pid == 0 || pid == own || pid == self.identity.pid {
                continue;
            }
            let Some(before) = unique_ids(pid) else {
                continue;
            };
            let Ok(info) = ProcInfo::read(pid) else {
                continue;
            };
            if !info.alive || info.uid != user || info.started < self.started {
                continue;
            }
            let carries = start_variables(pid).is_some_and(|found| {
                variables
                    .iter()
                    .all(|variable| found.iter().any(|entry| entry == variable))
            });
            // The same unique id after the read: the variables are this process's, not those of
            // a process that took its pid meanwhile.
            if carries && unique_ids(pid).is_some_and(|after| after.own == before.own) {
                helpers.push(info);
            }
        }
        helpers
    }

    /// The four steps of platform.md 1.5.1, in order. False when any step fails or passes the
    /// deadline: a wrong `SessionEmpty` would say the agent ended while it still runs.
    fn proves_session_empty(&self, deadline: Instant) -> bool {
        if self.try_status().is_none() {
            return false;
        }
        let lineage = self.lineage.lock().expect("tree lineage poisoned").clone();
        let gone = |&(pid, started): &(u32, u128)| {
            Instant::now() < deadline && matches!(read_matching(pid, started), Ok(None))
        };
        lineage.members.iter().all(gone)
            && (0..SESSION_LISTINGS).all(|_| sessions_empty(&lineage.sessions, deadline))
            && lineage
                .groups
                .iter()
                .all(|&group| Instant::now() < deadline && group_gone(group))
    }

    fn found_from(&self, members: Vec<ProcInfo>, finished: bool) -> UnitState {
        if !members.is_empty() {
            UnitState::Found {
                members: members
                    .into_iter()
                    .map(|info| info.identity(&self.boot))
                    .collect(),
            }
        } else if finished {
            UnitState::NoneFound
        } else {
            UnitState::Unknown {
                reason: "process snapshot did not finish",
            }
        }
    }

    pub(super) fn try_status(&self) -> Option<ExitStatus> {
        self.status.lock().unwrap().clone()
    }

    fn wait(&self, timeout: Duration) -> Option<ExitStatus> {
        self.exited
            .wait_timeout_while(self.status.lock().unwrap(), timeout, |status| {
                status.is_none()
            })
            .unwrap()
            .0
            .clone()
    }

    /// Only the thread that created the child calls this and wait_activity.
    fn reap(&self, deadline: Option<Instant>) {
        if self.try_status().is_some() {
            return;
        }
        let result = kqueue::wait_to_reap(&mut self.child.lock().unwrap(), deadline);
        let status = match result {
            Ok(Some(status)) => {
                if let Some(signal) = status.signal() {
                    ExitStatus::UnixSignal {
                        signal,
                        name: unix::signal_name(signal),
                        core_dumped: status.core_dumped(),
                    }
                } else {
                    status
                        .code()
                        .map_or(ExitStatus::Unknown, |code| ExitStatus::UnixCode {
                            code: code as u8,
                        })
                }
            }
            Ok(None) => return,
            Err(_) => ExitStatus::Unknown,
        };
        *self.status.lock().unwrap() = Some(status.clone());
        *self.watch.lock().unwrap() = None;
        self.exited.notify_all();
        self.emit(Stage::Exit(status));
    }

    pub(super) fn wait_activity(&self, wake: RawFd, timeout: Option<Duration>) -> io::Result<()> {
        if self.try_status().is_none() {
            let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
            let ended = match &*self.watch.lock().unwrap() {
                Some(watch) => watch.wait(wake, timeout)?,
                // Registration lost a race with an exit. Only this thread can reap the child.
                None => true,
            };
            if ended {
                self.reap(deadline);
            }
        } else if wake >= 0 {
            poll(&mut [poll_fd(wake, libc::POLLIN)], timeout)?;
        }
        Ok(())
    }

    pub(super) fn finish_reaping(&self) {
        self.reap(None);
    }

    pub(super) fn interrupt_foreground(&self) -> Result<(), PlatformError> {
        let missing = || PlatformError::unsupported("PTY foreground group");
        let root = match ProcInfo::read(self.identity.pid) {
            Ok(root) => root,
            Err(error) if gone(&error) => return Err(missing()),
            Err(error) => return Err(PlatformError::io("read PTY foreground group", error)),
        };
        if !root.alive
            || root.tty != self.tty
            || root.foreground == 0
            || root.started != self.started
            || positive_pid(root.foreground).is_err()
        {
            return Err(missing());
        }
        match kill_group(root.foreground, libc::SIGINT) {
            Ok(()) => Ok(()),
            Err(error) if gone(&error) => Err(missing()),
            Err(error) => Err(PlatformError::io("interrupt PTY foreground group", error)),
        }
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        let (members, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
        self.signal_members(signal, &members)
    }

    fn signal_members(&self, signal: Signal, members: &[ProcInfo]) -> Result<(), PlatformError> {
        let signal = unix::signal_number(signal);
        let mut sent_groups = HashSet::new();
        let mut first_error = None;
        for member in members {
            let current = match read_matching(member.pid, member.started) {
                Ok(Some(current)) => current,
                Ok(None) => continue,
                Err(error) => {
                    first_error.get_or_insert(error);
                    continue;
                }
            };
            // A group signal reaches concurrent forks in the same session. An escaped
            // member is signalled individually, since its new group belongs to that session.
            if current.group != 0 && current.in_session(self.identity.pid) {
                if sent_groups.contains(&current.group) {
                    continue;
                }
                match kill_group(current.group, signal) {
                    Ok(()) => {
                        sent_groups.insert(current.group);
                        continue;
                    }
                    Err(error) if gone(&error) => {}
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
            if let Err(error) = signal_exact(current.pid, current.started, signal) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), |error| {
            Err(PlatformError::io("signal process tree", error))
        })
    }

    fn snapshot_with_seen(
        &self,
        deadline: Instant,
        seen: &mut Vec<ProcInfo>,
    ) -> (Vec<ProcInfo>, bool) {
        let (mut members, finished) = self.snapshot(deadline);
        let mut live: HashSet<_> = members.iter().map(|info| info.pid).collect();
        for old in seen.iter() {
            if !live.contains(&old.pid)
                && Instant::now() < deadline
                && let Ok(Some(info)) = read_matching(old.pid, old.started)
            {
                members.push(info);
                live.insert(info.pid);
            }
        }
        let known: HashSet<_> = seen.iter().map(|info| (info.pid, info.started)).collect();
        seen.extend(
            members
                .iter()
                .filter(|info| !known.contains(&(info.pid, info.started)))
                .copied(),
        );
        (members, finished)
    }

    /// The unit, and whether the proof of platform.md 1.5.1 held for it.
    fn wait_for_unit(&self, timeout: Duration, seen: &mut Vec<ProcInfo>) -> (UnitState, bool) {
        let start = Instant::now();
        let mut settle_until = None;
        loop {
            let _ = self.wait_activity(-1, Some(Duration::ZERO));
            let left = timeout.saturating_sub(start.elapsed());
            let (unit, proved) = if left.is_zero() && settle_until.is_some() {
                // An earlier check after the reap found nothing; only the proof is missing.
                return (UnitState::NoneFound, false);
            } else if left.is_zero() {
                let unit = UnitState::Unknown {
                    reason: "process unit still live or unreadable at stop deadline",
                };
                (unit, false)
            } else {
                let deadline = Instant::now() + left.min(MEMBERS_BOUND);
                let (members, finished) = self.snapshot_with_seen(deadline, seen);
                self.unit_from(members, finished, deadline)
            };
            if self.try_status().is_some() && matches!(unit, UnitState::NoneFound) {
                settle_until.get_or_insert(Instant::now() + EMPTY_PROOF_SETTLE);
            }
            if proved
                || settle_until.is_some_and(|until| Instant::now() >= until)
                || timeout.saturating_sub(start.elapsed()).is_zero()
            {
                let unit = match unit {
                    // A check that could not finish does not undo an earlier one that found nothing.
                    UnitState::Unknown { .. } if settle_until.is_some() => UnitState::NoneFound,
                    unit => unit,
                };
                return (unit, proved);
            }
            let pause = timeout.saturating_sub(start.elapsed()).min(SAMPLE);
            if self.try_status().is_some() {
                thread::sleep(pause);
            } else {
                let _ = self.wait_activity(-1, Some(pause));
            }
        }
    }

    pub(super) fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        let begun = Instant::now();
        let (mut seen, _) = self.snapshot(begun + MEMBERS_BOUND);
        let forced = first == Signal::Kill;
        self.emit(if forced { Stage::Kill } else { Stage::Hangup });
        let first_result = self.signal_members(first, &seen);
        if !forced {
            let (unit, proved) =
                self.wait_for_unit(grace.saturating_sub(begun.elapsed()), &mut seen);
            // A detached helper found by its variables is reported, not signalled (1.5.1).
            if proved
                || matches!(
                    unit,
                    UnitState::NoneFound | UnitState::SessionEmpty | UnitState::Empty
                )
            {
                return Ok(StopReport {
                    root: self.try_status().unwrap_or(ExitStatus::Unknown),
                    forced: false,
                    unit,
                });
            }
            self.emit(Stage::Kill);
            let (members, _) = self.snapshot_with_seen(Instant::now() + MEMBERS_BOUND, &mut seen);
            self.signal_members(Signal::Kill, &members)?;
        } else {
            first_result?;
        }
        let (unit, _) = self.wait_for_unit(KILL_WAIT, &mut seen);
        Ok(StopReport {
            root: self.try_status().unwrap_or(ExitStatus::Unknown),
            forced: true,
            unit,
        })
    }
}

fn kill_group(group: u32, signal: i32) -> io::Result<()> {
    let group = positive_pid(group)?;
    // SAFETY: the caller has identified this group. A positive id addresses only that group.
    cvt(unsafe { libc::killpg(group, signal) }).map(drop)
}

/// The session of a live pid; `None` when it has ended or cannot be read.
fn session_of(pid: u32) -> Option<u32> {
    let pid = positive_pid(pid).ok()?;
    // SAFETY: getsid reads one process's session id and has no memory effects.
    let session = cvt(unsafe { libc::getsid(pid) }).ok()?;
    u32::try_from(session).ok()
}

/// Step 3 of platform.md 1.5.1: one full listing holds no process of these sessions. `getsid`
/// checks no permission, so other users' processes count. `ESRCH` means the pid has ended; any
/// other failure, a partial listing or the deadline proves nothing.
fn sessions_empty(sessions: &HashSet<u32>, deadline: Instant) -> bool {
    let Ok(pids) = libproc::all_pids(deadline) else {
        return false;
    };
    for pid in pids.into_iter().filter(|&pid| pid > 0) {
        if Instant::now() >= deadline {
            return false;
        }
        // SAFETY: getsid reads one process's session id and has no memory effects.
        match cvt(unsafe { libc::getsid(pid) }) {
            Ok(session) if u32::try_from(session).is_ok_and(|id| sessions.contains(&id)) => {
                return false;
            }
            Ok(_) => {}
            Err(error) if gone(&error) => {}
            Err(_) => return false,
        }
    }
    true
}

/// Step 4 of platform.md 1.5.1: only `ESRCH` proves that no such group exists. `EPERM` means it
/// still holds a zombie or a process this user may not signal.
fn group_gone(group: u32) -> bool {
    let Ok(group) = positive_pid(group) else {
        return false;
    };
    // SAFETY: signal 0 delivers nothing; a positive id addresses only that group.
    matches!(cvt(unsafe { libc::killpg(group, 0) }), Err(error) if gone(&error))
}

fn read_matching(pid: u32, started: u128) -> io::Result<Option<ProcInfo>> {
    match ProcInfo::read(pid) {
        Ok(info) if info.alive && info.started == started => Ok(Some(info)),
        Ok(_) => Ok(None),
        Err(error) if gone(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn signal_exact(pid: u32, started: u128, signal: i32) -> io::Result<KillOutcome> {
    let raw = positive_pid(pid)?;
    match ProcInfo::read(pid) {
        Ok(info) if info.started != started => return Ok(KillOutcome::NotSameProcess),
        Ok(info) if !info.alive => return Ok(KillOutcome::AlreadyGone),
        Ok(_) => {}
        Err(error) if gone(&error) => return Ok(KillOutcome::AlreadyGone),
        Err(error) => return Err(error),
    }
    // SAFETY: the immediately preceding read checked this positive pid's identity. Darwin
    // cannot make that check and the signal atomic (contract 12.1).
    match cvt(unsafe { libc::kill(raw, signal) }) {
        Ok(_) => Ok(KillOutcome::Killed),
        Err(error) if gone(&error) => Ok(KillOutcome::AlreadyGone),
        Err(error) => Err(error),
    }
}

pub(super) trait StopTree: Send + Sync {
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError>;
    fn drop_tree(&self);
}

pub(super) struct ProcessHandle {
    pub(super) tree: Arc<Tree>,
    pub(super) stop: Arc<dyn StopTree>,
}

impl ProcessTree for ProcessHandle {
    fn identity(&self) -> &ProcessIdentity {
        &self.tree.identity
    }

    fn containment(&self) -> &Containment {
        &self.tree.containment
    }

    fn contains(&self, pid: u32) -> Option<bool> {
        self.tree.contains(pid, &[])
    }

    fn contains_started_with(&self, pid: u32, variables: &[(&str, &str)]) -> Option<bool> {
        self.tree.contains(pid, variables)
    }

    fn members(&self) -> Result<Members, PlatformError> {
        let (mut members, _) = self.tree.snapshot(Instant::now() + MEMBERS_BOUND);
        members.sort_unstable_by_key(|info| info.pid);
        Ok(Members {
            processes: members
                .into_iter()
                .map(|info| info.identity(&self.tree.boot))
                .collect(),
            complete: false,
        })
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        self.tree.signal(signal)
    }

    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.try_status())
    }

    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.wait(timeout))
    }

    fn unit(&self) -> Result<UnitState, PlatformError> {
        let deadline = Instant::now() + MEMBERS_BOUND;
        let (members, finished) = self.tree.snapshot(deadline);
        Ok(self.tree.unit_from(members, finished, deadline).0)
    }

    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        self.stop.stop(first, grace)
    }

    fn record(&self) -> Result<RecordedTree, PlatformError> {
        Ok(RecordedTree {
            tag: self.tree.tag.clone(),
            root: self.tree.identity.clone(),
            containment: self.tree.containment.clone(),
            members: self.members()?.processes,
        })
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        self.stop.drop_tree();
    }
}

#[derive(Default)]
pub(super) struct StopStatus {
    requested: Mutex<bool>,
    report: Mutex<Option<Result<StopReport, String>>>,
    finished: Condvar,
}

impl StopStatus {
    pub(super) fn request(&self, send: impl FnOnce()) {
        let mut requested = self.requested.lock().unwrap();
        if !*requested {
            *requested = true;
            send();
        }
    }

    pub(super) fn finish(&self, report: Result<StopReport, PlatformError>) {
        *self.report.lock().unwrap() = Some(report.map_err(|error| error.to_string()));
        self.finished.notify_all();
    }

    pub(super) fn wait(
        &self,
        what: &'static str,
        after: Duration,
    ) -> Result<StopReport, PlatformError> {
        let (result, _) = self
            .finished
            .wait_timeout_while(self.report.lock().unwrap(), after, |slot| slot.is_none())
            .unwrap();
        match &*result {
            Some(Ok(report)) => Ok(report.clone()),
            Some(Err(reason)) => Err(PlatformError::Containment {
                reason: reason.clone(),
            }),
            None => Err(PlatformError::Timeout { what, after }),
        }
    }
}

struct PipeStop {
    tree: Arc<Tree>,
    /// Taken once: by the one stop, which sends its command through it, or by the child's thread
    /// when the root is reaped and no stop has come. So a tree the core keeps holds no descriptor
    /// and no thread (platform.md 1.5.1), and a stop asked for at that moment is not lost: if the
    /// stop took the mailbox, the thread waits for the command; if the thread took it, the stop
    /// does the work on a thread of its own.
    commands: Mutex<Option<Mailbox<(Signal, Duration)>>>,
    status: Arc<StopStatus>,
}

impl PipeStop {
    fn request(&self, signal: Signal, grace: Duration) {
        self.status.request(|| {
            let commands = self.commands.lock().unwrap().take();
            let asked = match commands {
                Some(commands) => {
                    commands
                        .send((signal, grace))
                        .map_err(|_| PlatformError::Closed {
                            what: "process control",
                        })
                }
                None if std::env::var_os("ADE_645_PROBE").is_some() => {
                    self.stop_after_the_reap(signal, grace)
                }
                // Probe: as before, a stop without the thread is refused.
                None => Err(PlatformError::Closed {
                    what: "process control",
                }),
            };
            if let Err(error) = asked {
                self.status.finish(Err(error));
            }
        });
    }

    /// Whether the child's thread may end. False: a stop has taken the mailbox, and its command
    /// is in the inbox or about to be.
    fn let_go(&self) -> bool {
        // Probe: a stop that has taken the mailbox is not seen.
        drop(self.commands.lock().unwrap().take());
        true
    }

    /// The stop of a tree whose root is reaped: what is left is to signal the members, which any
    /// thread may do. Only the reap belongs to the thread that made the child.
    fn stop_after_the_reap(&self, signal: Signal, grace: Duration) -> Result<(), PlatformError> {
        let tree = self.tree.clone();
        let status = self.status.clone();
        thread::Builder::new()
            .name("ade-process".into())
            .spawn(move || status.finish(tree.stop(signal, grace)))
            .map(drop)
            .map_err(|error| PlatformError::io("start process control thread", error))
    }
}

impl StopTree for PipeStop {
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        self.request(first, grace);
        self.status
            .wait("stop process tree", grace.saturating_add(CLOSE_EXTRA))
    }

    fn drop_tree(&self) {
        self.request(Signal::Kill, Duration::ZERO);
    }
}

pub(super) fn supervisor(
    ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn ProcessSupervisor>, PlatformError> {
    Ok(Arc::new(Host::new(ctx)))
}

fn stdio(enabled: bool) -> Stdio {
    if enabled {
        Stdio::piped()
    } else {
        Stdio::null()
    }
}

impl ProcessSupervisor for Host {
    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        pipes: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        let mut command = unix::command(spec)?;
        command
            .stdin(stdio(pipes.stdin))
            .stdout(stdio(pipes.stdout))
            .stderr(stdio(pipes.stderr));
        let host = self.clone();
        let spec = spec.clone();
        let (tx, rx) = mpsc::sync_channel(0);
        let (commands, inbox) =
            unix::mailbox().map_err(|error| PlatformError::io("create process mailbox", error))?;
        thread::Builder::new()
            .name("ade-process".into())
            .spawn(move || {
                host.trace.emit(&spec.tag, None, Stage::SpawnBegin);
                let (tree, pipes) = match host.spawn(&spec, command, None) {
                    Ok(spawned) => spawned,
                    Err(error) => {
                        let _ = tx.send(Err(error));
                        return;
                    }
                };
                let status = Arc::new(StopStatus::default());
                let stop = Arc::new(PipeStop {
                    tree: tree.clone(),
                    commands: Mutex::new(Some(commands)),
                    status: status.clone(),
                });
                // Weak: the thread must not keep the mailbox of a handle that is gone.
                let asked = Arc::downgrade(&stop);
                let child = PipedChild {
                    stdin: pipes.stdin.map(|pipe| Box::new(pipe) as _),
                    stdout: pipes.stdout.map(|pipe| Box::new(pipe) as _),
                    stderr: pipes.stderr.map(|pipe| Box::new(pipe) as _),
                    tree: Box::new(ProcessHandle {
                        tree: tree.clone(),
                        stop,
                    }),
                };
                if tx.send(Ok(child)).is_err() {
                    tree.emit(Stage::SpawnAbandoned);
                    let _ = tree.stop(Signal::Kill, Duration::ZERO);
                } else {
                    loop {
                        inbox.clear_wake();
                        match inbox.rx.try_recv() {
                            Ok((signal, grace)) => {
                                status.finish(tree.stop(signal, grace));
                                break;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                let _ = tree.stop(Signal::Kill, Duration::ZERO);
                                break;
                            }
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                        // Nothing is left to wait for but a stop, and nobody has asked for one.
                        // Probe: never set, so the thread stays as it did before.
                        if tree.try_status().is_some()
                            && std::env::var_os("ADE_645_PROBE").is_some()
                            && asked.upgrade().is_some_and(|stop| stop.let_go())
                        {
                            break;
                        }
                        if let Err(error) = tree.wait_activity(inbox.fd(), None) {
                            status
                                .finish(Err(PlatformError::io("wait for process control", error)));
                            let _ = tree.stop(Signal::Kill, Duration::ZERO);
                            break;
                        }
                    }
                }
                tree.finish_reaping();
            })
            .map_err(|error| PlatformError::io("start process control thread", error))?;
        rx.recv_timeout(SUPERVISOR_BOUND)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => PlatformError::Timeout {
                    what: "spawn piped process",
                    after: SUPERVISOR_BOUND,
                },
                mpsc::RecvTimeoutError::Disconnected => PlatformError::Closed {
                    what: "process control",
                },
            })?
    }

    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError> {
        if recorded.is_empty() {
            return Ok(vec![]);
        }
        let start = Instant::now();
        let deadline = start + SUPERVISOR_BOUND;
        let stats = libproc::snapshot(start + SUPERVISOR_BOUND / 2);
        let live: Vec<_> = self
            .registry
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let mut own = HashSet::new();
        let mut live_members = Vec::new();
        let mut own_scan_finished = stats.finished;
        for tree in &live {
            let (members, finished) = tree.members_from(&stats.processes, deadline);
            own_scan_finished &= finished;
            own.extend(members.iter().map(|info| (info.pid, info.started)));
            live_members.push((tree, members));
        }
        Ok(recorded.iter().map(|record| {
            let mut answer = Survivors {
                tag: record.tag.clone(),
                exact: vec![],
                related: vec![],
                complete: false,
            };
            if record.root.boot != self.boot.as_str() {
                return answer;
            }
            let live = live_members.iter().find(|(tree, _)| {
                tree.tag == record.tag && tree.identity == record.root && tree.containment == record.containment
            });
            let candidates = live.map_or(stats.processes.as_slice(), |(_, members)| members.as_slice());
            let exact: HashSet<_> = std::iter::once(&record.root)
                    .chain(&record.members)
                    .map(|identity| (identity.pid, identity.started.as_str(), identity.boot.as_str()))
                    .collect();
            let start_time: Option<u128> = record.root.started.parse().ok();
            for info in candidates.iter().filter(|info| info.alive) {
                if Instant::now() >= deadline {
                    break;
                }
                let identity = info.identity(&self.boot);
                if exact.contains(&(identity.pid, identity.started.as_str(), identity.boot.as_str())) {
                    answer.exact.push(ExactSurvivor::new(identity, record.tag.clone()));
                } else if live.is_some()
                    || (own_scan_finished
                        && !own.contains(&(info.pid, info.started))
                        && matches!(record.containment, Containment::Session { tty: Some(tty), .. } if info.tty == Some(tty))
                        && start_time.is_some_and(|start| info.started >= start))
                {
                    answer.related.push(identity);
                }
            }
            answer
        }).collect())
    }

    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        let identity = survivor.identity();
        if identity.boot != self.boot.as_str() {
            return Ok(KillOutcome::NotSameProcess);
        }
        let Ok(started) = identity.started.parse() else {
            return Ok(KillOutcome::NotSameProcess);
        };
        signal_exact(identity.pid, started, libc::SIGKILL)
            .map_err(|error| PlatformError::io("kill exact survivor", error))
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        ProcInfo::read(std::process::id())
            .map(|info| info.identity(&self.boot))
            .map_err(|error| PlatformError::io("read current process identity", error))
    }

    fn boot_id(&self) -> BootId {
        self.boot.clone()
    }

    fn current_user(&self) -> UserId {
        // SAFETY: getuid has no preconditions and cannot fail.
        UserId::Uid(unsafe { libc::getuid() })
    }
}

/// Control 3.3: whether `pid` was started with every one of `variables`. None asked, or a
/// failed read, is `false`: the variables only find a process of a tab.
fn started_with(pid: u32, variables: &[(&str, &str)]) -> bool {
    if variables.is_empty() {
        return false;
    }
    let Some(found) = start_variables(pid) else {
        return false;
    };
    variables.iter().all(|&(name, value)| {
        found
            .iter()
            .any(|(found_name, found_value)| found_name == name && found_value == value)
    })
}

/// Both of `TERMINAL_VARIABLES` with their values from the launch, or `None` when one is missing.
fn terminal_variables(environment: &Environment) -> Option<Vec<(OsString, OsString)>> {
    TERMINAL_VARIABLES
        .iter()
        .map(|&name| {
            let value = environment.get(OsStr::new(name))?;
            Some((OsString::from(name), value.to_os_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlatformConfig;
    use crate::unix::process::Inbox;

    const GRACE: Duration = Duration::from_secs(1);

    /// A piped child whose root has ended and left one member in its session, with both ends of
    /// its control. The test stands in for the child's thread, so it says which of the two comes
    /// first: the stop or the end of the thread.
    fn ended_root() -> (PipeStop, Inbox<(Signal, Duration)>, ProcInfo) {
        let host = Host::new(&crate::context(PlatformConfig::default(), None));
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "/bin/sleep 60 & exit 1".into()],
            cwd: "/".into(),
            env: Environment::new(),
            tag: "ended-root:1".into(),
            sandbox: None,
        };
        let mut command = unix::command(&spec).unwrap();
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (tree, _) = host.spawn(&spec, command, None).unwrap();
        tree.finish_reaping();
        let (members, _) = tree.snapshot(Instant::now() + MEMBERS_BOUND);
        let [left] = members[..] else {
            panic!("the root left {} members", members.len());
        };
        let (commands, inbox) = unix::mailbox().unwrap();
        let stop = PipeStop {
            tree,
            commands: Mutex::new(Some(commands)),
            status: Arc::default(),
        };
        (stop, inbox, left)
    }

    #[test]
    fn a_stop_asked_before_the_thread_ends_keeps_the_thread() {
        let (stop, inbox, _) = ended_root();
        stop.request(Signal::Terminate, GRACE);
        assert!(!stop.let_go(), "the thread has to stay for the command");
        assert_eq!(inbox.rx.try_recv(), Ok((Signal::Terminate, GRACE)));
        stop.tree.stop(Signal::Kill, Duration::ZERO).unwrap();
    }

    #[test]
    fn a_stop_asked_after_the_thread_has_ended_ends_the_members() {
        let (stop, inbox, left) = ended_root();
        assert!(stop.let_go(), "nobody has asked for a stop");
        drop(inbox);
        let report = stop.stop(Signal::Kill, Duration::ZERO).unwrap();
        assert!(
            matches!(report.root, ExitStatus::UnixCode { code: 1 }),
            "{report:?}"
        );
        assert!(
            read_matching(left.pid, left.started).unwrap().is_none(),
            "the member the root left still runs: {report:?}"
        );
    }
}
