//! Linux process launch, containment, reaping and crash recovery (contract 1.5).
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use super::cgroup::{self, Cgroup};
use super::pidfd::PidFd;
use crate::api::process::{KILL_WAIT, MEMBERS_BOUND, SUPERVISOR_BOUND};
use crate::unix::process::{self as unix, Mailbox, poll, poll_fd};
use crate::{
    BootId, CLOSE_EXTRA, Containment, ExactSurvivor, ExitStatus, KillOutcome, LaunchSpec, Members,
    NativeContext, PipedChild, PipedStdio, PlatformError, ProcessIdentity, ProcessSupervisor,
    ProcessTree, RecordedTree, Signal, Stage, StopReport, Survivors, Trace, UnitState, UserId,
};

const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
const JOIN_ERRNO_OFFSET: i32 = 4096;
const PROCESS_GROUP: u32 = 1 << 2;
const SAMPLE: Duration = Duration::from_millis(15);

#[derive(Default)]
struct Registry(Mutex<Vec<Weak<Tree>>>);

#[derive(Clone)]
pub(super) struct Host {
    boot: BootId,
    delegated: Option<PathBuf>,
    registry: Arc<Registry>,
    pub(super) trace: Arc<Trace>,
}

impl Host {
    pub(super) fn has_cgroup_containment(&self) -> bool {
        self.delegated.is_some()
    }

    pub(super) fn new(ctx: &NativeContext) -> Result<Self, PlatformError> {
        let boot = fs::read_to_string(BOOT_ID).map_err(|e| PlatformError::io("read boot id", e))?;
        let delegated = cgroup::delegated();
        // The core logs which mode it runs in (11.7, logging.md 3).
        let mode = if delegated.is_some() {
            "cgroup"
        } else {
            "session"
        };
        tracing::info!(mode, "terminal containment");
        Ok(Self {
            boot: BootId::parse(boot.trim()),
            delegated,
            registry: ctx.shared(),
            trace: ctx.trace.clone(),
        })
    }

    pub(super) fn spawn(
        &self,
        spec: &LaunchSpec,
        mut command: Command,
        tty: Option<u64>,
    ) -> Result<(Arc<Tree>, Child), PlatformError> {
        let (unit, join) = match &self.delegated {
            Some(path) => {
                let (unit, join) = Cgroup::create(path, &spec.tag)?;
                (Some(unit), Some(join))
            }
            None => (None, None),
        };
        unix::session(&mut command, tty.is_some(), move || {
            if let Some(join) = &join {
                // SAFETY: pre-opened cgroup.procs, with a read-only one-byte argument. Zero requests
                // migration of the writing child; the child has not exec'd application code yet.
                loop {
                    let written = unsafe { libc::write(join.as_raw_fd(), b"0".as_ptr().cast(), 1) };
                    if written == 1 {
                        break;
                    }
                    let errno = io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EIO);
                    if written == 0 || errno != libc::EINTR {
                        let errno = if written == 0 { libc::EIO } else { errno };
                        return Err(io::Error::from_raw_os_error(JOIN_ERRNO_OFFSET + errno));
                    }
                }
            }
            Ok(())
        })?;
        let mut child = command.spawn().map_err(|error| {
            match error
                .raw_os_error()
                .filter(|code| *code > JOIN_ERRNO_OFFSET)
            {
                Some(code) => {
                    cgroup::containment(io::Error::from_raw_os_error(code - JOIN_ERRNO_OFFSET))
                }
                None => unix::spawn_error(error),
            }
        })?;
        let pid = child.id();
        let root = (|| Ok::<_, io::Error>((PidFd::open(pid)?, ProcStat::read(pid)?)))();
        let (fd, stat) = match root {
            Ok(root) => root,
            Err(error) => {
                if let Some(unit) = &unit {
                    let _ = unit.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::io("identify new process", error));
            }
        };
        let containment = match &unit {
            Some(unit) => Containment::Cgroup {
                path: unit.record_path(),
            },
            None => Containment::Session { sid: pid, tty },
        };
        let tree = Arc::new(Tree {
            host: self.clone(),
            tag: spec.tag.clone(),
            identity: stat.identity(&self.boot),
            start: stat.start,
            fd,
            containment,
            unit,
            status: Mutex::new(None),
            exited: Condvar::new(),
        });
        let mut registry = self.registry.0.lock().unwrap();
        registry.retain(|entry| entry.strong_count() != 0);
        registry.push(Arc::downgrade(&tree));
        drop(registry);
        tree.emit(Stage::ProcessCreated);
        tree.emit(Stage::Contained);
        Ok((tree, child))
    }

    fn live_trees(&self) -> Vec<Arc<Tree>> {
        self.registry
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }
}

#[cfg(test)]
thread_local! {
    /// Process `stat` files read on this thread, so a test can bound one snapshot's reads (ADE-41).
    pub(super) static STAT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub(super) struct ProcStat {
    pub(super) pid: u32,
    pub(super) desktop_candidate: bool,
    parent: u32,
    group: u32,
    session: u32,
    pub(super) start: u64,
    pub(super) alive: bool,
    pub(super) cpu_ticks: u64,
    pub(super) rss_pages: u64,
}

impl ProcStat {
    fn read(pid: u32) -> io::Result<Self> {
        Self::read_at(Path::new("/proc"), pid)
    }

    pub(super) fn read_at(proc_root: &Path, pid: u32) -> io::Result<Self> {
        #[cfg(test)]
        STAT_READS.with(|reads| reads.set(reads.get() + 1));
        let bytes = fs::read(proc_root.join(pid.to_string()).join("stat"))?;
        Self::parse(pid, &bytes)
    }

    fn parse(pid: u32, bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(ErrorKind::InvalidData, "malformed /proc process stat");
        // comm can contain spaces, parentheses, newlines and non-UTF-8. The final ')' ends it.
        let end = bytes
            .iter()
            .rposition(|&byte| byte == b')')
            .ok_or_else(invalid)?;
        let desktop_candidate = bytes[..end]
            .iter()
            .position(|&byte| byte == b'(')
            .is_some_and(|open| {
                &bytes[open + 1..end] == crate::portable::names::DESKTOP_EXE.as_bytes()
            });
        let fields = std::str::from_utf8(&bytes[end + 1..]).map_err(|_| invalid())?;
        let mut fields = fields.split_ascii_whitespace();
        let state = fields.next().ok_or_else(invalid)?;
        let mut pid_field = || {
            fields
                .next()
                .and_then(|field| field.parse().ok())
                .ok_or_else(invalid)
        };
        let parent = pid_field()?;
        let group = pid_field()?;
        let session = pid_field()?;
        let mut number = |skip| {
            fields
                .nth(skip)
                .and_then(|field| field.parse().ok())
                .ok_or_else(invalid)
        };
        let user: u64 = number(7)?;
        let system = number(0)?;
        let start = number(6)?;
        let rss_pages: i64 = fields
            .nth(1)
            .and_then(|field| field.parse().ok())
            .ok_or_else(invalid)?;
        Ok(Self {
            pid,
            desktop_candidate,
            parent,
            group,
            session,
            start,
            alive: !matches!(state, "Z" | "X" | "x"),
            cpu_ticks: user.saturating_add(system),
            rss_pages: u64::try_from(rss_pages).unwrap_or_default(),
        })
    }

    fn identity(&self, boot: &BootId) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            started: self.start.to_string(),
            boot: boot.as_str().into(),
        }
    }
}

pub(crate) fn process_facts(pid: u32) -> Option<crate::ProcessFacts> {
    let stat = ProcStat::read(pid).ok()?;
    Some(crate::ProcessFacts {
        parent: stat.parent,
        start: stat.start,
    })
}

pub(crate) fn process_runs(pid: u32, start: u64) -> bool {
    ProcStat::read(pid).is_ok_and(|stat| stat.alive && stat.start == start)
}

pub(crate) fn process_program(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

pub(crate) fn process_children(pid: u32) -> Vec<u32> {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    let mut children: Vec<u32> = tasks
        .filter_map(Result::ok)
        .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|line| {
            line.split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect::<Vec<u32>>()
        })
        .collect();
    children.sort_unstable();
    children.dedup();
    children
}

/// A link that cannot be read is left out: the process ended meanwhile, or it hides its state as a
/// key agent does.
pub(crate) fn processes_in(dir: &Path) -> Option<Vec<crate::ProcessIn>> {
    // SAFETY: getuid has no preconditions.
    let own = unsafe { libc::getuid() };
    let mut found: Vec<_> = fs::read_dir("/proc")
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let home = entry.path();
            (entry.metadata().ok()?.uid() == own
                && fs::read_link(home.join("cwd")).ok()?.starts_with(dir))
            .then_some(())?;
            let name = fs::read(home.join("comm")).ok()?;
            Some(crate::ProcessIn {
                pid,
                name: String::from_utf8_lossy(&name).trim_end().to_owned(),
            })
        })
        .collect();
    found.sort_unstable_by_key(|process| process.pid);
    Some(found)
}

fn gone(error: &io::Error) -> bool {
    error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

fn client_home(file: fs::File, client: crate::ForegroundClient) -> Option<PathBuf> {
    let key = match client {
        crate::ForegroundClient::ClaudeCode => b"CLAUDE_CONFIG_DIR=".as_slice(),
        crate::ForegroundClient::Codex => b"CODEX_HOME=".as_slice(),
    };
    // procfs exposes NUL-delimited entries as one stream. Compare the allowed
    // name and skip every other entry without extracting its value.
    let mut env = BufReader::new(file);
    let mut byte = [0];
    loop {
        for &expected in key {
            env.read_exact(&mut byte).ok()?;
            match byte[0] {
                0 => break,
                byte if byte == expected => {
                    if expected == b'=' {
                        let mut value = Vec::new();
                        env.take(4097).read_until(0, &mut value).ok()?;
                        return (value.pop() == Some(0) && !value.is_empty())
                            .then(|| PathBuf::from(std::ffi::OsString::from_vec(value)));
                    }
                }
                _ => {
                    env.skip_until(0).ok()?;
                    break;
                }
            }
        }
    }
}

fn process_started_ms(ticks: u64) -> Option<i64> {
    static CLOCK: std::sync::OnceLock<(i64, i64)> = std::sync::OnceLock::new();
    let (boot_ms, hz) = CLOCK.get().copied().or_else(|| {
        let mut uptime = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes to the initialized timespec. CLOCK_BOOTTIME
        // and /proc/<pid>/stat start ticks both count time spent suspended.
        let (result, hz) = unsafe {
            (
                libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut uptime),
                libc::sysconf(libc::_SC_CLK_TCK),
            )
        };
        if result != 0 || hz <= 0 {
            return None;
        }
        let uptime_ms = i128::from(uptime.tv_sec) * 1000 + i128::from(uptime.tv_nsec) / 1_000_000;
        let boot_ms = chrono::Utc::now().timestamp_millis() - i64::try_from(uptime_ms).ok()?;
        Some(*CLOCK.get_or_init(|| (boot_ms, hz)))
    })?;
    Some(boot_ms + i64::try_from(i128::from(ticks) * 1000 / i128::from(hz)).ok()?)
}

fn client_exe(pid: u32, exe: &Path) -> Option<crate::ForegroundClient> {
    if let Some(client) = crate::unix::pty::foreground_client(exe) {
        return Some(client);
    }
    if !exe.file_name().is_some_and(|name| name == "node") {
        return None;
    }
    // Older npm Claude installs run cli.js under Node. Read its script
    // argument only, without treating arbitrary node invocations as clients.
    let file = fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
    let mut args = BufReader::new(file.take(8192));
    args.skip_until(0).ok()?;
    let mut script = Vec::new();
    args.read_until(0, &mut script).ok()?;
    if script.pop() != Some(0) {
        return None;
    }
    let script = PathBuf::from(std::ffi::OsString::from_vec(script));
    let script = fs::canonicalize(Path::new(&format!("/proc/{pid}/cwd")).join(script)).ok()?;
    script
        .ends_with("@anthropic-ai/claude-code/cli.js")
        .then_some(crate::ForegroundClient::ClaudeCode)
}

fn proc_snapshot(deadline: Instant) -> (HashMap<u32, ProcStat>, bool) {
    proc_snapshot_at(Path::new("/proc"), deadline)
}

pub(super) fn proc_snapshot_at(
    proc_root: &Path,
    deadline: Instant,
) -> (HashMap<u32, ProcStat>, bool) {
    let mut stats = HashMap::new();
    let Ok(entries) = fs::read_dir(proc_root) else {
        return (stats, false);
    };
    let mut complete = true;
    for entry in entries {
        if Instant::now() >= deadline {
            return (stats, false);
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        if let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        {
            match ProcStat::read_at(proc_root, pid) {
                Ok(stat) => {
                    stats.insert(pid, stat);
                }
                Err(error) if gone(&error) => {}
                Err(_) => complete = false,
            }
        }
    }
    (stats, complete)
}

/// Each process's children in one snapshot. A child counts only if its parent started no later,
/// so a reused parent pid adopts no older process. Built once and shared by every session walk of
/// the snapshot (ADE-41).
pub(super) struct Children(HashMap<u32, Vec<u32>>);

impl Children {
    pub(super) fn of(snapshot: &HashMap<u32, ProcStat>) -> Self {
        let mut children = HashMap::<u32, Vec<u32>>::new();
        for stat in snapshot.values() {
            if snapshot
                .get(&stat.parent)
                .is_some_and(|parent| parent.start <= stat.start)
            {
                children.entry(stat.parent).or_default().push(stat.pid);
            }
        }
        Self(children)
    }
}

pub(super) fn session_members<'a>(
    snapshot: &'a HashMap<u32, ProcStat>,
    children: &Children,
    sid: u32,
    start: u64,
    mut selected: HashSet<u32>,
    includes: impl Fn(u32) -> bool,
) -> impl Iterator<Item = &'a ProcStat> {
    let candidate = |stat: &ProcStat| stat.start >= start && includes(stat.pid);
    for stat in snapshot.values() {
        if stat.session == sid && candidate(stat) {
            selected.insert(stat.pid);
        }
    }
    let mut queue: Vec<_> = selected.iter().copied().collect();
    while let Some(pid) = queue.pop() {
        for child in children.0.get(&pid).into_iter().flatten() {
            if snapshot.get(child).is_some_and(candidate) && selected.insert(*child) {
                queue.push(*child);
            }
        }
    }
    snapshot
        .values()
        .filter(move |stat| stat.alive && selected.contains(&stat.pid))
}

fn signal_exact(identity: &ProcessIdentity, boot: &BootId, signal: i32) -> io::Result<KillOutcome> {
    let fd = match PidFd::open(identity.pid) {
        Ok(fd) => fd,
        Err(error) if gone(&error) => return Ok(KillOutcome::AlreadyGone),
        Err(error) => return Err(error),
    };
    match ProcStat::read(identity.pid) {
        Ok(stat) if stat.identity(boot) != *identity => return Ok(KillOutcome::NotSameProcess),
        Ok(stat) if stat.alive => {}
        Ok(_) => return Ok(KillOutcome::AlreadyGone),
        Err(error) if gone(&error) => return Ok(KillOutcome::AlreadyGone),
        Err(error) => return Err(error),
    }
    match fd.signal(signal, 0) {
        Ok(()) => Ok(KillOutcome::Killed),
        Err(error) if gone(&error) => Ok(KillOutcome::AlreadyGone),
        Err(error) => Err(error),
    }
}

pub(super) struct Tree {
    host: Host,
    pub(super) tag: String,
    pub(super) identity: ProcessIdentity,
    start: u64,
    fd: PidFd,
    containment: Containment,
    unit: Option<Cgroup>,
    status: Mutex<Option<ExitStatus>>,
    exited: Condvar,
}

impl Tree {
    pub(super) fn foreground_session(&self, group: u32) -> Option<crate::ForegroundSession> {
        let leader = ProcStat::read(group).ok()?;
        let in_job = |stat: &ProcStat| {
            stat.alive
                && stat.session == self.identity.pid
                && stat.group == group
                && stat.start >= self.start
        };
        if !in_job(&leader) {
            return None;
        }
        let exe = fs::read_link(format!("/proc/{group}/exe")).ok()?;
        let (stat, client) = if let Some(client) = client_exe(group, &exe) {
            (leader, client)
        } else if exe.file_name().is_some_and(|name| name == "node") {
            // The npm Codex launcher keeps its native child in the foreground group.
            let children =
                fs::read_to_string(format!("/proc/{group}/task/{group}/children")).ok()?;
            let mut clients = children
                .split_ascii_whitespace()
                .filter_map(|pid| ProcStat::read(pid.parse().ok()?).ok())
                .filter(|stat| in_job(stat) && stat.parent == group)
                .filter_map(|stat| {
                    let exe = fs::read_link(format!("/proc/{}/exe", stat.pid)).ok()?;
                    let client = crate::unix::pty::foreground_client(&exe)?;
                    Some((stat, client))
                });
            let child = clients.next()?;
            if clients.next().is_some() {
                return None;
            }
            child
        } else {
            return None;
        };
        let proc = PathBuf::from(format!("/proc/{}", stat.pid));
        let cwd = fs::read_link(proc.join("cwd")).ok()?;
        let home = fs::File::open(proc.join("environ"))
            .ok()
            .and_then(|file| client_home(file, client));
        let current = ProcStat::read(stat.pid).ok()?;
        (in_job(&current) && current.start == stat.start).then_some(crate::ForegroundSession {
            client,
            pid: stat.pid,
            started_ms: process_started_ms(stat.start)?,
            cwd,
            home,
        })
    }

    pub(super) fn emit(&self, stage: Stage) {
        self.host
            .trace
            .emit(&self.tag, Some(self.identity.pid), stage);
    }

    pub(super) fn cgroup_members(path: &Path, deadline: Instant) -> (Vec<ProcStat>, bool) {
        let (pids, mut complete) = cgroup::pids(path, deadline);
        let mut result = Vec::new();
        for pid in pids {
            if Instant::now() >= deadline {
                complete = false;
                break;
            }
            match ProcStat::read(pid) {
                Ok(stat) if stat.alive && cgroup::contains(path, pid) => result.push(stat),
                _ => complete = false,
            }
        }
        (result, complete)
    }

    fn snapshot(&self, deadline: Instant) -> (Vec<ProcStat>, bool) {
        if let Some(unit) = &self.unit {
            if matches!(cgroup::populated(unit.path()), Ok(false)) {
                return (vec![], true);
            }
            return Self::cgroup_members(unit.path(), deadline);
        }
        let (stats, _) = proc_snapshot(deadline);
        let sid = self.identity.pid;
        if stats.get(&sid).is_some_and(|stat| stat.start != self.start) {
            return (vec![], false);
        }
        (
            session_members(
                &stats,
                &Children::of(&stats),
                sid,
                self.start,
                HashSet::new(),
                |_| true,
            )
            .cloned()
            .collect(),
            false,
        )
    }

    fn members(&self) -> Members {
        let (mut stats, complete) = self.snapshot(Instant::now() + MEMBERS_BOUND);
        stats.sort_unstable_by_key(|stat| stat.pid);
        Members {
            processes: stats
                .iter()
                .map(|stat| stat.identity(&self.host.boot))
                .collect(),
            complete,
        }
    }

    fn unit(&self) -> Result<UnitState, PlatformError> {
        if let Some(unit) = &self.unit {
            if !cgroup::populated(unit.path())? {
                return Ok(UnitState::Empty);
            }
            let members = self.members();
            return Ok(if members.complete && !members.processes.is_empty() {
                UnitState::Live {
                    members: members.processes.len(),
                }
            } else {
                UnitState::Unknown {
                    reason: "incomplete cgroup membership",
                }
            });
        }
        let members = self.members().processes;
        Ok(if members.is_empty() {
            UnitState::NoneFound
        } else {
            UnitState::Found { members }
        })
    }

    fn cached(&self) -> Option<ExitStatus> {
        self.status.lock().unwrap().clone()
    }

    pub(super) fn try_status(&self) -> Option<ExitStatus> {
        self.cached()
    }

    fn wait(&self, timeout: Duration) -> Option<ExitStatus> {
        let state = self.status.lock().unwrap();
        self.exited
            .wait_timeout_while(state, timeout, |slot| slot.is_none())
            .unwrap()
            .0
            .clone()
    }

    /// Called only by the control thread, including while it is running a stop.
    pub(super) fn reap_ready(&self) {
        if self.cached().is_some() {
            return;
        }
        let result = match self.fd.exited() {
            Ok(false) => return,
            Ok(true) => self.fd.reap(),
            Err(error) => Err(error),
        };
        let status = result.unwrap_or(ExitStatus::Unknown);
        *self.status.lock().unwrap() = Some(status.clone());
        self.exited.notify_all();
        self.emit(Stage::Exit(status));
    }

    pub(super) fn wait_activity(&self, wake: RawFd, timeout: Option<Duration>) -> io::Result<()> {
        let pid = if self.cached().is_none() {
            self.fd.fd()
        } else {
            -1
        };
        let mut fds = [poll_fd(wake, libc::POLLIN), poll_fd(pid, libc::POLLIN)];
        poll(&mut fds, timeout)?;
        self.reap_ready();
        Ok(())
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        if let (Signal::Kill, Some(unit)) = (signal, &self.unit) {
            return unit.kill();
        }
        let (stats, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
        self.signal_members(signal, &stats)
    }

    pub(super) fn interrupt_group(&self, group: u32) -> Result<(), PlatformError> {
        let (members, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
        if let Some(leader) = members.iter().find(|stat| {
            stat.pid == group && stat.group == group && stat.session == self.identity.pid
        }) {
            let sent = PidFd::open(group).and_then(|fd| {
                let current = ProcStat::read(group)?;
                if current.start != leader.start || current.session != leader.session {
                    return Ok(false);
                }
                fd.signal(libc::SIGINT, PROCESS_GROUP).map(|()| true)
            });
            match sent {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) if gone(&error) || error.raw_os_error() == Some(libc::EINVAL) => {}
                Err(error) => return Err(PlatformError::io("interrupt foreground group", error)),
            }
        }
        let mut delivered = false;
        for stat in members
            .iter()
            .filter(|stat| stat.session == self.identity.pid && stat.group == group)
        {
            delivered |= signal_exact(
                &stat.identity(&self.host.boot),
                &self.host.boot,
                libc::SIGINT,
            )
            .map_err(|error| PlatformError::io("interrupt foreground process", error))?
                == KillOutcome::Killed;
        }
        if delivered {
            Ok(())
        } else {
            Err(PlatformError::unsupported("PTY foreground group"))
        }
    }

    fn signal_members(&self, signal: Signal, stats: &[ProcStat]) -> Result<(), PlatformError> {
        let number = unix::signal_number(signal);
        let root = self.identity.pid;
        // A pidfd group signal never applies to a new group that reused the numeric id. Kernels
        // without group support still get individual pidfd signals to the scan's live members.
        let group_sent = if stats
            .iter()
            .any(|stat| stat.pid == root && stat.start == self.start)
        {
            match self.fd.signal(number, PROCESS_GROUP) {
                Ok(()) => true,
                Err(error) if gone(&error) || error.raw_os_error() == Some(libc::EINVAL) => false,
                Err(error) => return Err(PlatformError::io("signal process group", error)),
            }
        } else {
            false
        };
        if !group_sent {
            match self.fd.signal(number, 0) {
                Ok(()) => {}
                Err(error) if gone(&error) => {}
                Err(error) => return Err(PlatformError::io("signal root process", error)),
            }
        }
        let mut first_error = None;
        for stat in stats
            .iter()
            .filter(|stat| stat.pid != root && (!group_sent || stat.group != root))
        {
            if let Err(error) =
                signal_exact(&stat.identity(&self.host.boot), &self.host.boot, number)
            {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), |error| {
            Err(PlatformError::io("signal member process", error))
        })
    }

    pub(super) fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        let begun = Instant::now();
        let (initial, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
        self.emit(Stage::Hangup);
        let first_result = if first == Signal::Kill {
            self.signal(first)
        } else {
            self.signal_members(first, &initial)
        };
        let mut forced = first == Signal::Kill;
        let mut unit = self.wait_for_unit(grace.saturating_sub(begun.elapsed()), &initial);
        if !Self::quiet(&unit) || self.cached().is_none() {
            forced = true;
            self.emit(Stage::Kill);
            if let Some(unit) = &self.unit {
                unit.kill()?;
            } else {
                let (mut current, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
                self.add_known_escapees(&mut current, &initial);
                self.signal_members(Signal::Kill, &current)?;
            }
            unit = self.wait_for_unit(KILL_WAIT, &initial);
        }
        // An error from the graceful signal still leaves useful evidence if all members are gone.
        if !Self::quiet(&unit) {
            first_result?;
            unit = UnitState::Unknown {
                reason: "process unit still live after stop",
            };
        }
        Ok(StopReport {
            root: self.cached().unwrap_or(ExitStatus::Unknown),
            forced,
            unit,
        })
    }

    fn add_known_escapees(&self, stats: &mut Vec<ProcStat>, initial: &[ProcStat]) {
        let live: HashSet<_> = stats.iter().map(|stat| stat.pid).collect();
        for old in initial
            .iter()
            .filter(|stat| stat.session != self.identity.pid && !live.contains(&stat.pid))
        {
            if let Ok(stat) = ProcStat::read(old.pid)
                && stat.start == old.start
                && stat.alive
            {
                stats.push(stat);
            }
        }
    }

    fn quiet(unit: &UnitState) -> bool {
        matches!(unit, UnitState::Empty | UnitState::NoneFound)
    }

    fn wait_for_unit(&self, timeout: Duration, initial: &[ProcStat]) -> UnitState {
        let start = Instant::now();
        loop {
            self.reap_ready();
            let unit = if let Some(unit) = &self.unit {
                match cgroup::populated(unit.path()) {
                    Ok(false) => UnitState::Empty,
                    _ => UnitState::Unknown {
                        reason: "cgroup still populated or unreadable",
                    },
                }
            } else {
                let (mut stats, _) = self.snapshot(Instant::now() + MEMBERS_BOUND);
                self.add_known_escapees(&mut stats, initial);
                if stats.is_empty() {
                    UnitState::NoneFound
                } else {
                    UnitState::Found {
                        members: stats
                            .iter()
                            .map(|stat| stat.identity(&self.host.boot))
                            .collect(),
                    }
                }
            };
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() || (self.cached().is_some() && Self::quiet(&unit)) {
                return unit;
            }
            if self.cached().is_some() {
                thread::sleep(left.min(SAMPLE));
            } else {
                let _ = self.wait_activity(-1, Some(left.min(SAMPLE)));
            }
        }
    }
}

/// The operation that owns stop for a tree. PTYs route it through the same close as PtyControl.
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
        cgroup::membership(self.tree.unit.as_ref()?.path(), pid)
    }
    fn members(&self) -> Result<Members, PlatformError> {
        Ok(self.tree.members())
    }
    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        self.tree.signal(signal)
    }
    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.cached())
    }
    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.wait(timeout))
    }
    fn unit(&self) -> Result<UnitState, PlatformError> {
        self.tree.unit()
    }
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        self.stop.stop(first, grace)
    }
    fn record(&self) -> Result<RecordedTree, PlatformError> {
        Ok(RecordedTree {
            tag: self.tree.tag.clone(),
            containment: self.tree.containment.clone(),
            root: self.tree.identity.clone(),
            members: self.tree.members().processes,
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
    pub(super) fn request(&self, f: impl FnOnce()) {
        let mut requested = self.requested.lock().unwrap();
        if !*requested {
            *requested = true;
            f();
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
        let report = self.report.lock().unwrap();
        let (result, _) = self
            .finished
            .wait_timeout_while(report, after, |slot| slot.is_none())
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
    commands: Mailbox<(Signal, Duration)>,
    status: Arc<StopStatus>,
}

impl PipeStop {
    fn request(&self, signal: Signal, grace: Duration) {
        self.status.request(|| {
            if self.commands.send((signal, grace)).is_err() {
                self.status.finish(Err(PlatformError::Closed {
                    what: "process control",
                }));
            }
        });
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
    Ok(Arc::new(Host::new(ctx)?))
}

fn stdio(enabled: bool) -> Stdio {
    if enabled {
        Stdio::piped()
    } else {
        Stdio::null()
    }
}

impl ProcessSupervisor for Host {
    fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
        cgroup::membership(&Cgroup::path_for_record(path)?, pid)
    }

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
            unix::mailbox().map_err(|e| PlatformError::io("create process mailbox", e))?;
        thread::Builder::new()
            .name("ade-process".into())
            .spawn(move || {
                host.trace.emit(&spec.tag, None, Stage::SpawnBegin);
                let (tree, mut child) = match host.spawn(&spec, command, None) {
                    Ok(spawned) => spawned,
                    Err(error) => {
                        let _ = tx.send(Err(error));
                        return;
                    }
                };
                let status = Arc::new(StopStatus::default());
                let child = PipedChild {
                    stdin: child.stdin.take().map(|pipe| Box::new(pipe) as _),
                    stdout: child.stdout.take().map(|pipe| Box::new(pipe) as _),
                    stderr: child.stderr.take().map(|pipe| Box::new(pipe) as _),
                    tree: Box::new(ProcessHandle {
                        tree: tree.clone(),
                        stop: Arc::new(PipeStop {
                            commands,
                            status: status.clone(),
                        }),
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
                        if let Err(error) = tree.wait_activity(inbox.fd(), None) {
                            status.finish(Err(PlatformError::io("poll process control", error)));
                            let _ = tree.stop(Signal::Kill, Duration::ZERO);
                            break;
                        }
                    }
                }
                // A root can outlast the stop bound. Continue owning its reap after the caller returns.
                if tree.cached().is_none() {
                    let _ = tree.wait_activity(-1, None);
                }
            })
            .map_err(|e| PlatformError::io("start process control thread", e))?;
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
        let deadline = Instant::now() + SUPERVISOR_BOUND;
        let trees = self.live_trees();
        let (stats, _) = if recorded
            .iter()
            .any(|record| matches!(record.containment, Containment::Session { .. }))
        {
            proc_snapshot(deadline)
        } else {
            (HashMap::new(), true)
        };
        let mut other_units = HashSet::new();
        for tree in &trees {
            if Instant::now() >= deadline {
                break;
            }
            if matches!(tree.containment, Containment::Session { .. }) {
                let (members, _) = tree.snapshot(deadline);
                other_units.extend(members.into_iter().map(|stat| (stat.pid, stat.start)));
            }
        }

        recorded
            .iter()
            .map(|record| {
                let mut answer = Survivors {
                    tag: record.tag.clone(),
                    exact: vec![],
                    related: vec![],
                    complete: false,
                };
                let live = trees.iter().find(|tree| {
                    tree.tag == record.tag
                        && tree.identity == record.root
                        && tree.containment == record.containment
                });
                let mut classify = |stat: &ProcStat, allow_related: bool| {
                    let identity = stat.identity(&self.boot);
                    if record.root == identity || record.members.contains(&identity) {
                        answer
                            .exact
                            .push(ExactSurvivor::new(identity, record.tag.clone()));
                    } else if allow_related {
                        answer.related.push(identity);
                    }
                };
                match &record.containment {
                    Containment::Session { sid, .. } => {
                        if let Some(tree) = live {
                            for stat in tree.snapshot(deadline).0 {
                                classify(&stat, true);
                            }
                        } else {
                            let root_start = record.root.started.parse::<u64>().ok();
                            for stat in stats.values().filter(|stat| stat.alive) {
                                if Instant::now() >= deadline {
                                    break;
                                }
                                classify(
                                    stat,
                                    stat.session == *sid
                                        && record.root.boot == self.boot.as_str()
                                        && root_start.is_some_and(|start| stat.start >= start)
                                        && !other_units.contains(&(stat.pid, stat.start)),
                                );
                            }
                        }
                    }
                    Containment::Cgroup { path } => {
                        if let Some(path) = Cgroup::path_for_record(path)
                            && Instant::now() < deadline
                        {
                            if !cgroup::populated(&path)? {
                                answer.complete = true;
                            } else {
                                let (members, complete) = Tree::cgroup_members(&path, deadline);
                                for stat in &members {
                                    classify(stat, true);
                                }
                                answer.complete = complete && !members.is_empty();
                            }
                        }
                    }
                    Containment::Job => {}
                }
                Ok(answer)
            })
            .collect()
    }

    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        signal_exact(survivor.identity(), &self.boot, libc::SIGKILL)
            .map_err(|e| PlatformError::io("signal recorded process", e))
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        ProcStat::read(std::process::id())
            .map(|stat| stat.identity(&self.boot))
            .map_err(|e| PlatformError::io("read current process", e))
    }

    fn boot_id(&self) -> BootId {
        self.boot.clone()
    }

    fn current_user(&self) -> UserId {
        // SAFETY: getuid has no preconditions.
        UserId::Uid(unsafe { libc::getuid() })
    }
}
