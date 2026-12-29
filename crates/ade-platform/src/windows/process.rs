//! Windows process trees and survivors (contract 1.5): one job per tree, a waiter thread per root
//! that owns the process handle, and identity by pid plus creation time.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::OwnedHandle;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, INFINITE,
    OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject,
};

use super::job::Job;
use super::pipes::{anonymous, null_device};
use super::security::{self, Sid};
use super::spawn::{self, ChildStdio, Started};
use super::win::{check, is_code, owned, raw, signaled};
use crate::api::process::{KILL_WAIT, MEMBERS_BOUND, SUPERVISOR_BOUND};
use crate::{
    BootId, Containment, ExactSurvivor, ExitStatus, KillOutcome, LaunchSpec, Members,
    NativeContext, PipedChild, PipedStdio, PlatformError, ProcessFacts, ProcessIdentity,
    ProcessSupervisor, ProcessTree, RecordedTree, Signal, Stage, StopReport, Survivors, Trace,
    UnitState, UserId,
};

const POLL: Duration = Duration::from_millis(10);
const MEMBER_ACCESS: PROCESS_ACCESS_RIGHTS =
    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;

pub(crate) fn supervisor(
    ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn ProcessSupervisor>, PlatformError> {
    Ok(Arc::new(WinSupervisor {
        host: Host::new(ctx)?,
    }))
}

/// The trees this platform instance started and still holds (1.5.2).
#[derive(Default)]
struct Registry(Mutex<Vec<Weak<Tree>>>);

/// What the PTY and the supervisor share: the trace, the registry and the user.
#[derive(Clone)]
pub(super) struct Host {
    pub(super) trace: Arc<Trace>,
    registry: Arc<Registry>,
    pub(super) user: Sid,
    user_text: String,
}

impl Host {
    pub(super) fn new(ctx: &NativeContext) -> Result<Host, PlatformError> {
        let user =
            security::current_user().map_err(|e| PlatformError::io("read the user SID", e))?;
        let user_text = user
            .to_text()
            .map_err(|e| PlatformError::io("format the user SID", e))?;
        Ok(Host {
            trace: ctx.trace.clone(),
            registry: ctx.shared(),
            user,
            user_text,
        })
    }

    /// Adopts a started child: reads its identity, starts its waiter, registers the tree. On
    /// failure the job is killed, so nothing of the child outlives the error.
    pub(super) fn adopt(
        &self,
        spec: &LaunchSpec,
        job: Job,
        started: Started,
    ) -> Result<Arc<Tree>, PlatformError> {
        let created = match creation_time(raw(&started.process)) {
            Ok(created) => created,
            Err(error) => {
                let _ = job.terminate(1);
                return Err(PlatformError::io("read the child's creation time", error));
            }
        };
        let identity = identity(started.pid, created);
        let exit = Arc::new(Exit::default());
        let tree = Arc::new(Tree {
            tag: spec.tag.clone(),
            identity,
            containment: Containment::Job,
            job,
            trace: self.trace.clone(),
            exit: exit.clone(),
        });
        tree.emit(Stage::ProcessCreated);
        tree.emit(Stage::Contained);
        let process = started.process;
        let trace = self.trace.clone();
        let (tag, pid) = (spec.tag.clone(), started.pid);
        let waiter = thread::Builder::new()
            .name("ade-process-waiter".into())
            .spawn(move || {
                // SAFETY: the waiter owns the process handle until the process has ended.
                let status = unsafe {
                    WaitForSingleObject(raw(&process), INFINITE);
                    let mut code = 0u32;
                    if GetExitCodeProcess(raw(&process), &mut code) != 0 {
                        ExitStatus::WindowsCode { code }
                    } else {
                        ExitStatus::Unknown
                    }
                };
                // Release our reference before publishing exit so it cannot delay job accounting.
                drop(process);
                trace.emit(&tag, Some(pid), Stage::Exit(status.clone()));
                exit.record(status);
            });
        if let Err(error) = waiter {
            let _ = tree.job.terminate(1);
            return Err(PlatformError::io("start the process waiter", error));
        }
        let mut registry = self.registry.0.lock().unwrap_or_else(|p| p.into_inner());
        registry.retain(|tree| tree.strong_count() != 0);
        registry.push(Arc::downgrade(&tree));
        Ok(tree)
    }

    fn live_trees(&self) -> Vec<Arc<Tree>> {
        self.registry
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }
}

/// The root's status, recorded once by its waiter.
#[derive(Default)]
struct Exit {
    status: Mutex<Option<ExitStatus>>,
    changed: Condvar,
}

impl Exit {
    fn record(&self, status: ExitStatus) {
        let mut slot = self.status.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = Some(status);
        }
        self.changed.notify_all();
    }
}

pub(super) struct Tree {
    pub(super) tag: String,
    pub(super) identity: ProcessIdentity,
    containment: Containment,
    pub(super) job: Job,
    trace: Arc<Trace>,
    exit: Arc<Exit>,
}

/// One stop's observations, kept across the grace and kill phases.
#[derive(Default)]
struct StopMembers {
    // A held handle pins its PID. None needs another lookup even after the PID leaves the list.
    processes: HashMap<u32, Option<OwnedHandle>>,
}

impl StopMembers {
    fn poll(&mut self, job: &Job, deadline: Instant) -> bool {
        let complete = if let Ok((pids, complete)) = job.pids(deadline) {
            for pid in pids {
                self.processes.entry(pid).or_default();
            }
            complete
        } else {
            false
        };
        self.processes.retain(|&pid, process| {
            if process.is_none() && Instant::now() <= deadline {
                match open_job_member(job.raw(), pid) {
                    Ok(Some(member)) => *process = Some(member),
                    Ok(None) => return false,
                    Err(_) => return true,
                }
            }
            process.as_ref().is_none_or(|process| {
                // SAFETY: the entry owns the process handle through the zero-timeout wait.
                let result = unsafe { WaitForSingleObject(raw(process), 0) };
                result != WAIT_OBJECT_0
            })
        });
        complete
    }
}

impl Tree {
    pub(super) fn emit(&self, stage: Stage) {
        self.trace.emit(&self.tag, Some(self.identity.pid), stage);
    }

    pub(super) fn status(&self) -> Option<ExitStatus> {
        self.exit
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(super) fn wait(&self, timeout: Duration) -> Option<ExitStatus> {
        let slot = self.exit.status.lock().unwrap_or_else(|p| p.into_inner());
        let (slot, _) = self
            .exit
            .changed
            .wait_timeout_while(slot, timeout, |slot| slot.is_none())
            .unwrap_or_else(|p| p.into_inner());
        slot.clone()
    }

    /// `TerminateJobObject(job, 1)` (1.6).
    pub(super) fn kill(&self) -> Result<(), PlatformError> {
        self.emit(Stage::Kill);
        self.job
            .terminate(1)
            .map_err(|e| PlatformError::io("terminate the job", e))
    }

    /// Proves the root, accounting and every observed member have settled within this phase.
    fn settle(&self, deadline: Instant, members: &mut StopMembers) -> bool {
        loop {
            // Read the count before collecting again, so accepting zero includes a list
            // sampled after that count.
            let empty = matches!(self.job.active(), Ok(0));
            let complete = members.poll(&self.job, deadline);
            if empty && complete && members.processes.is_empty() && self.status().is_some() {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(POLL.min(remaining));
        }
    }

    pub(super) fn members(&self) -> Members {
        let deadline = Instant::now() + MEMBERS_BOUND;
        let (pids, whole) = match self.job.pids(deadline) {
            Ok(found) => found,
            Err(_) => {
                return Members {
                    processes: Vec::new(),
                    complete: false,
                };
            }
        };
        let mut complete = whole;
        let mut processes = Vec::with_capacity(pids.len());
        for pid in pids {
            match member_identity(self.job.raw(), pid) {
                Ok(Some(identity)) => processes.push(identity),
                Ok(None) => {}
                Err(_) => complete = false,
            }
            if Instant::now() >= deadline {
                complete = false;
                break;
            }
        }
        Members {
            processes,
            complete,
        }
    }

    /// The job's state (1.5.1): Empty only when `ActiveProcesses` reads 0. A process that has
    /// just ended can still count, and still be listed, for a moment; within the bound that is
    /// waited out, so only a live member makes the unit Live. A console program that ADE gives no
    /// console of its own (a piped child, started with `CREATE_NO_WINDOW`) gets a console host,
    /// which Windows starts in the same job and which ends a moment after its last client. Live
    /// console hosts alone are waited for in the same way. After the root exits, a member whose
    /// image cannot be queried can also be in teardown. Poll within the same bound and count
    /// every member that is still live if the job has not emptied by then.
    pub(super) fn unit(&self) -> UnitState {
        let deadline = Instant::now() + MEMBERS_BOUND;
        loop {
            match self.job.active() {
                Ok(0) => return UnitState::Empty,
                Ok(_) => {}
                Err(_) => {
                    return UnitState::Unknown {
                        reason: "the job's accounting could not be read",
                    };
                }
            }
            let Ok((pids, _)) = self.job.pids(deadline) else {
                return UnitState::Unknown {
                    reason: "the job's process list could not be read",
                };
            };
            let mut live = 0;
            let mut other_live = false;
            let mut unreadable = false;
            let root_exited = self.status().is_some();
            for pid in pids {
                match open_member(self.job.raw(), pid) {
                    Ok(Some(process)) => {
                        let host = matches_console_host_image(raw(&process));
                        if signaled(raw(&process)) {
                            continue;
                        }
                        live += 1;
                        other_live |= match host {
                            Some(is_host) => !is_host,
                            None => !root_exited,
                        };
                    }
                    Ok(None) => {}
                    Err(_) => unreadable = true,
                }
            }
            if other_live {
                return UnitState::Live { members: live };
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if live != 0 {
                    return UnitState::Live { members: live };
                }
                return UnitState::Unknown {
                    reason: if unreadable {
                        "a member of the job could not be opened"
                    } else {
                        "the job still counts processes that have ended"
                    },
                };
            }
            thread::sleep(POLL.min(remaining));
        }
    }

    /// The shared job stop for piped children and PTYs. A PTY starts its console closer first.
    pub(super) fn stop_job(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        let mut members = StopMembers::default();
        let grace_deadline = Instant::now() + grace;
        // Zero grace still makes one immediate check, so an already settled tree needs no kill.
        let graceful = self.settle(grace_deadline, &mut members)
            && (grace.is_zero() || Instant::now() <= grace_deadline);
        let forced = !graceful;
        let settled = if forced {
            let deadline = Instant::now() + KILL_WAIT;
            // TerminateJobObject can remove members from the list before their handles signal.
            let pre_kill_list_complete = members.poll(&self.job, deadline);
            self.kill()?;
            self.settle(deadline, &mut members)
                && pre_kill_list_complete
                && Instant::now() <= deadline
        } else {
            true
        };
        // Drop remaining references before the standalone unit check. It can still diagnose
        // live members, but its accounting-only Empty cannot override the stop proof.
        drop(members);
        let unit = if settled {
            UnitState::Empty
        } else {
            match self.unit() {
                UnitState::Empty => UnitState::Unknown {
                    reason: "the stop could not prove every job member had exited",
                },
                unit => unit,
            }
        };
        Ok(StopReport {
            root: self.status().unwrap_or(ExitStatus::Unknown),
            forced,
            unit,
        })
    }

    pub(super) fn record(&self) -> RecordedTree {
        RecordedTree {
            tag: self.tag.clone(),
            containment: self.containment.clone(),
            root: self.identity.clone(),
            members: self.members().processes,
        }
    }
}

/// How a tree stops: a piped tree directly, a PTY tree through its close sequence (1.4.3).
pub(super) trait StopTree: Send + Sync {
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError>;
    /// Wire HUP (1.6): a PTY tree queues its close; a piped tree has no hangup.
    fn hangup(&self) -> Result<(), PlatformError>;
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

    fn members(&self) -> Result<Members, PlatformError> {
        Ok(self.tree.members())
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        match signal {
            Signal::Kill => self.tree.kill(),
            Signal::Hangup => self.stop.hangup(),
            Signal::Interrupt | Signal::Terminate => Err(PlatformError::unsupported(
                "INT and TERM for a Windows process tree (1.6)",
            )),
        }
    }

    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.status())
    }

    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError> {
        Ok(self.tree.wait(timeout))
    }

    fn unit(&self) -> Result<UnitState, PlatformError> {
        Ok(self.tree.unit())
    }

    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        self.stop.stop(first, grace)
    }

    fn record(&self) -> Result<RecordedTree, PlatformError> {
        Ok(self.tree.record())
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        self.stop.drop_tree();
    }
}

/// A piped tree's stop: run once, then answered from the first report (idempotent).
struct PipedStop {
    tree: Arc<Tree>,
    done: Mutex<Option<StopReport>>,
}

impl StopTree for PipedStop {
    fn stop(&self, _first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        let mut done = self.done.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(report) = &*done {
            return Ok(report.clone());
        }
        let report = self.tree.stop_job(grace)?;
        *done = Some(report.clone());
        Ok(report)
    }

    fn hangup(&self) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(
            "HUP for a piped Windows process tree (1.6)",
        ))
    }

    fn drop_tree(&self) {
        if self.tree.status().is_none() || !matches!(self.tree.job.active(), Ok(0)) {
            let _ = self.tree.kill();
        }
    }
}

/// The stop of a PTY tree, shared by `close`, `stop` and drop (1.4.3).
#[derive(Default)]
pub(super) struct StopStatus {
    requested: Mutex<bool>,
    report: Mutex<Option<Result<StopReport, String>>>,
    finished: Condvar,
}

impl StopStatus {
    /// Runs `start` for the first request only.
    pub(super) fn request(&self, start: impl FnOnce()) {
        let mut requested = self.requested.lock().unwrap_or_else(|p| p.into_inner());
        if !*requested {
            *requested = true;
            start();
        }
    }

    pub(super) fn finish(&self, report: Result<StopReport, PlatformError>) {
        *self.report.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(report.map_err(|error| error.to_string()));
        self.finished.notify_all();
    }

    pub(super) fn wait(
        &self,
        what: &'static str,
        after: Duration,
    ) -> Result<StopReport, PlatformError> {
        let report = self.report.lock().unwrap_or_else(|p| p.into_inner());
        let (report, _) = self
            .finished
            .wait_timeout_while(report, after, |slot| slot.is_none())
            .unwrap_or_else(|p| p.into_inner());
        match &*report {
            Some(Ok(report)) => Ok(report.clone()),
            Some(Err(reason)) => Err(PlatformError::Containment {
                reason: reason.clone(),
            }),
            None => Err(PlatformError::Timeout { what, after }),
        }
    }
}

struct WinSupervisor {
    host: Host,
}

/// One standard stream of a piped child: the child's end, and ADE's when the stream is piped.
fn stream(piped: bool, child_reads: bool) -> io::Result<(OwnedHandle, Option<OwnedHandle>)> {
    if !piped {
        return Ok((null_device()?, None));
    }
    let (read, write) = anonymous()?;
    Ok(if child_reads {
        (read, Some(write))
    } else {
        (write, Some(read))
    })
}

impl ProcessSupervisor for WinSupervisor {
    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        spec.check()?;
        self.host.trace.emit(&spec.tag, None, Stage::SpawnBegin);
        let pipe_error = |e| PlatformError::io("create the child's pipes", e);
        let (child_in, ade_in) = stream(stdio.stdin, true).map_err(pipe_error)?;
        let (child_out, ade_out) = stream(stdio.stdout, false).map_err(pipe_error)?;
        let (child_err, ade_err) = stream(stdio.stderr, false).map_err(pipe_error)?;
        let job = Job::new().map_err(|e| PlatformError::Containment {
            reason: format!("create the job: {e}"),
        })?;
        let started = spawn::create(
            spec,
            &job,
            ChildStdio::Pipes([raw(&child_in), raw(&child_out), raw(&child_err)]),
        )?;
        drop((child_in, child_out, child_err));
        let tree = self.host.adopt(spec, job, started)?;
        let reader = |handle: Option<OwnedHandle>| {
            handle.map(|handle| Box::new(File::from(handle)) as Box<dyn Read + Send>)
        };
        Ok(PipedChild {
            stdin: ade_in.map(|handle| Box::new(File::from(handle)) as Box<dyn Write + Send>),
            stdout: reader(ade_out),
            stderr: reader(ade_err),
            tree: Box::new(ProcessHandle {
                tree: tree.clone(),
                stop: Arc::new(PipedStop {
                    tree,
                    done: Mutex::new(None),
                }),
            }),
        })
    }

    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError> {
        let deadline = Instant::now() + SUPERVISOR_BOUND;
        let live = self.host.live_trees();
        Ok(recorded
            .iter()
            .map(
                |record| match live.iter().find(|tree| tree.identity == record.root) {
                    Some(tree) => from_live_tree(tree, record, deadline),
                    None => from_record(record),
                },
            )
            .collect())
    }

    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        let identity = survivor.identity();
        let Ok(started) = identity.started.parse::<u64>() else {
            return Ok(KillOutcome::NotSameProcess);
        };
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let process = match open_process(identity.pid, access) {
            Ok(Some(process)) => process,
            Ok(None) => return Ok(KillOutcome::AlreadyGone),
            // A pid ADE may not open is another account's process now, not the recorded one.
            Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => {
                return Ok(KillOutcome::NotSameProcess);
            }
            Err(error) => return Err(PlatformError::io("open the survivor", error)),
        };
        if signaled(raw(&process)) {
            return Ok(KillOutcome::AlreadyGone);
        }
        let created = creation_time(raw(&process))
            .map_err(|e| PlatformError::io("read the survivor's creation time", e))?;
        if created != started {
            return Ok(KillOutcome::NotSameProcess);
        }
        // SAFETY: the handle refers to the process just checked, so a reused pid is never hit.
        if let Err(error) = check(unsafe { TerminateProcess(raw(&process), 1) }) {
            if signaled(raw(&process)) {
                return Ok(KillOutcome::AlreadyGone);
            }
            return Err(PlatformError::io("terminate the survivor", error));
        }
        Ok(KillOutcome::Killed)
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        // SAFETY: the pseudo handle of this process needs no closing.
        let created = creation_time(unsafe { GetCurrentProcess() })
            .map_err(|e| PlatformError::io("read this process's creation time", e))?;
        // SAFETY: no arguments.
        Ok(identity(unsafe { GetCurrentProcessId() }, created))
    }

    fn boot_id(&self) -> BootId {
        BootId::Unknown
    }

    fn current_user(&self) -> UserId {
        UserId::Sid(self.host.user_text.clone())
    }
}

/// A tree this instance still holds: answered from its job (1.5.2).
fn from_live_tree(tree: &Tree, record: &RecordedTree, deadline: Instant) -> Survivors {
    let mut answer = Survivors {
        tag: record.tag.clone(),
        exact: Vec::new(),
        related: Vec::new(),
        complete: false,
    };
    let Ok(active) = tree.job.active() else {
        return answer;
    };
    if active == 0 {
        answer.complete = true;
        return answer;
    }
    let Ok((pids, whole)) = tree.job.pids(deadline) else {
        return answer;
    };
    let mut opened_all = true;
    for pid in pids {
        match member_identity(tree.job.raw(), pid) {
            Ok(Some(found)) => {
                if found == record.root || record.members.contains(&found) {
                    answer
                        .exact
                        .push(ExactSurvivor::new(found, record.tag.clone()));
                } else {
                    answer.related.push(found);
                }
            }
            Ok(None) => {}
            Err(_) => opened_all = false,
        }
    }
    let listed = answer.exact.len() + answer.related.len();
    answer.complete = whole && opened_all && listed >= active as usize;
    answer
}

/// A record of an earlier instance: its job closed with that instance and took its processes
/// with it (`KILL_ON_JOB_CLOSE`), so each recorded identity still alive is listed as exact.
fn from_record(record: &RecordedTree) -> Survivors {
    let mut answer = Survivors {
        tag: record.tag.clone(),
        exact: Vec::new(),
        related: Vec::new(),
        complete: matches!(record.containment, Containment::Job),
    };
    let mut seen = HashSet::new();
    for recorded in std::iter::once(&record.root).chain(&record.members) {
        if !seen.insert(recorded.pid) {
            continue;
        }
        match live_identity(recorded.pid) {
            Ok(Some(found)) if found == *recorded => answer
                .exact
                .push(ExactSurvivor::new(found, record.tag.clone())),
            Ok(_) => {}
            Err(_) => answer.complete = false,
        }
    }
    answer
}

pub(super) fn identity(pid: u32, created: u64) -> ProcessIdentity {
    ProcessIdentity {
        pid,
        started: created.to_string(),
        boot: BootId::Unknown.as_str().to_owned(),
    }
}

/// Creation time in 100 ns units since 1601-01-01 UTC (1.3).
pub(super) fn creation_time(process: HANDLE) -> io::Result<u64> {
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: a process handle with query access and four output structures.
    check(unsafe { GetProcessTimes(process, created, exited, kernel, user) })?;
    Ok((u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime))
}

/// The process `pid`, or None when no process has that id.
pub(super) fn open_process(
    pid: u32,
    access: PROCESS_ACCESS_RIGHTS,
) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: the result is checked; a null handle is the call's failure.
    match owned(unsafe { OpenProcess(access, 0, pid) }) {
        Ok(handle) => Ok(Some(handle)),
        Err(error) if is_code(&error, ERROR_INVALID_PARAMETER) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The identity of `pid` from a job's process list, read on a handle that is checked to be in
/// `job`: a listed member can end and its pid be reused between the list and the open, and that
/// process is not the job's. None when it has ended, is gone, or is not in the job (1.5.2).
pub(super) fn member_identity(job: HANDLE, pid: u32) -> io::Result<Option<ProcessIdentity>> {
    match open_member(job, pid)? {
        Some(process) => Ok(Some(identity(pid, creation_time(raw(&process))?))),
        None => Ok(None),
    }
}

/// `pid` from a job's list, opened with query access and checked as `member_identity` says:
/// None when it has ended, is gone, or is not in `job`.
fn open_member(job: HANDLE, pid: u32) -> io::Result<Option<OwnedHandle>> {
    let process = match open_process(pid, MEMBER_ACCESS) {
        Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => None,
        result => result?,
    };
    Ok(check_job_member(job, process)?.filter(|process| !signaled(raw(process))))
}

/// A job member, including one whose handle has signaled. None means gone or outside the job.
fn open_job_member(job: HANDLE, pid: u32) -> io::Result<Option<OwnedHandle>> {
    check_job_member(job, open_process(pid, MEMBER_ACCESS)?)
}

fn check_job_member(job: HANDLE, process: Option<OwnedHandle>) -> io::Result<Option<OwnedHandle>> {
    let Some(process) = process else {
        return Ok(None);
    };
    let mut inside = 0;
    // SAFETY: a process handle with query access, ADE's own job handle and an output BOOL.
    check(unsafe { IsProcessInJob(raw(&process), job, &mut inside) })?;
    Ok((inside != 0).then_some(process))
}

#[cfg(test)]
fn is_console_host(process: HANDLE) -> bool {
    matches_console_host_image(process) == Some(true)
}

/// Whether `process` runs `<system directory>\conhost.exe`. An unavailable image is inconclusive.
fn matches_console_host_image(process: HANDLE) -> Option<bool> {
    static HOST: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    let host = HOST
        .get_or_init(|| spawn::system_file("conhost.exe").ok())
        .as_ref()?;
    let mut image = vec![0u16; 1024];
    let mut len = image.len() as u32;
    // SAFETY: a process handle with limited query access; the buffer holds `len` units.
    if unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, image.as_mut_ptr(), &mut len)
    } == 0
    {
        return None;
    }
    // SAFETY: both slices are valid for the lengths passed; ordinal, case-insensitive, as file
    // names compare.
    unsafe {
        Some(
            CompareStringOrdinal(
                image.as_ptr(),
                len as i32,
                host.as_ptr(),
                host.len() as i32,
                1,
            ) == CSTR_EQUAL,
        )
    }
}

/// `pid` while it runs; None once it has ended or no such process exists.
/// A process ADE may not open belongs to another account, so it is none of ADE's.
fn open_live(pid: u32) -> io::Result<Option<OwnedHandle>> {
    match open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
        Ok(process) => Ok(process.filter(|process| !signaled(raw(process)))),
        Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The identity of `pid` while it runs, as `open_live` finds it.
pub(super) fn live_identity(pid: u32) -> io::Result<Option<ProcessIdentity>> {
    match open_live(pid)? {
        Some(process) => Ok(Some(identity(pid, creation_time(raw(&process))?))),
        None => Ok(None),
    }
}

/// Every process of the machine with the id of the process that started it.
fn parent_ids() -> io::Result<Vec<(u32, u32)>> {
    // SAFETY: a snapshot of the process list takes no process id; the result is checked.
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: a snapshot this function owns and an entry that holds its own size.
    let mut more = unsafe { Process32FirstW(raw(&snapshot), &mut entry) };
    while more != 0 {
        found.push((entry.th32ProcessID, entry.th32ParentProcessID));
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw(&snapshot), &mut entry) };
    }
    Ok(found)
}

pub(crate) fn process_facts(pid: u32) -> Option<ProcessFacts> {
    // While the handle is open the id cannot be reused, so the snapshot shows the same process.
    let process = open_live(pid).ok()??;
    let start = creation_time(raw(&process)).ok()?;
    let (_, parent) = parent_ids().ok()?.into_iter().find(|&(id, _)| id == pid)?;
    Some(ProcessFacts { parent, start })
}

pub(crate) fn process_runs(pid: u32, start: u64) -> bool {
    let process = open_live(pid).ok().flatten();
    process.is_some_and(|process| creation_time(raw(&process)).is_ok_and(|at| at == start))
}

pub(crate) fn process_program(pid: u32) -> Option<PathBuf> {
    let process = open_live(pid).ok()??;
    let mut image = vec![0u16; 32_768];
    let mut len = image.len() as u32;
    // SAFETY: a process handle with limited query access; the buffer holds `len` units.
    check(unsafe {
        QueryFullProcessImageNameW(
            raw(&process),
            PROCESS_NAME_WIN32,
            image.as_mut_ptr(),
            &mut len,
        )
    })
    .ok()?;
    std::fs::canonicalize(OsString::from_wide(&image[..len as usize])).ok()
}

/// A process keeps its parent's id after the parent has ended. So a process that names `pid` and
/// started before it is a child of an earlier process with that id.
pub(crate) fn process_children(pid: u32) -> Vec<u32> {
    let read = || {
        let parent = open_live(pid).ok()??;
        let started = creation_time(raw(&parent)).ok()?;
        let mut children: Vec<u32> = parent_ids()
            .ok()?
            .into_iter()
            .filter(|&(id, of)| of == pid && id != pid)
            .map(|(id, _)| id)
            .filter(|&id| {
                open_live(id)
                    .ok()
                    .flatten()
                    .and_then(|child| creation_time(raw(&child)).ok())
                    .is_some_and(|child| child >= started)
            })
            .collect();
        children.sort_unstable();
        Some(children)
    };
    read().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::process::{Command, Stdio};

    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

    use super::*;

    #[test]
    fn settle_rechecks_a_gone_member_absent_from_the_job() {
        let job = Job::new().expect("create a job");
        let mut env = crate::Environment::new();
        env.set(
            "SystemRoot",
            std::env::var_os("SystemRoot").expect("SystemRoot"),
        );
        let cmd = spawn::system_file("cmd.exe").expect("the system command interpreter");
        let spec = LaunchSpec {
            program: PathBuf::from(OsString::from_wide(&cmd)),
            args: vec!["/D".into(), "/C".into(), "exit".into(), "0".into()],
            cwd: std::env::temp_dir(),
            env,
            tag: "windows-settle-gone".into(),
            sandbox: None,
        };
        let stdio = [
            null_device().expect("NUL"),
            null_device().expect("NUL"),
            null_device().expect("NUL"),
        ];
        let pipes = [raw(&stdio[0]), raw(&stdio[1]), raw(&stdio[2])];
        let root = spawn::create(&spec, &job, ChildStdio::Pipes(pipes)).expect("start the root");
        let pid = root.pid;
        let context = NativeContext {
            root_override: None,
            instance_suffix: None,
            paths_override: None,
            probe_exe: None,
            trace: Arc::new(Trace::new(Vec::new(), None)),
            shared: Mutex::default(),
        };
        let host = Host::new(&context).expect("create the process host");
        let tree = host.adopt(&spec, job, root).expect("adopt the root");
        let ready_by = Instant::now() + Duration::from_secs(10);
        assert_eq!(
            tree.wait(ready_by.saturating_duration_since(Instant::now())),
            Some(ExitStatus::WindowsCode { code: 0 }),
            "the root exits and its waiter closes the original handle",
        );
        loop {
            let (pids, complete) = tree.job.pids(ready_by).expect("list the job");
            if complete
                && pids.is_empty()
                && tree.job.active().expect("read the job count") == 0
                && open_process(pid, PROCESS_SYNCHRONIZE)
                    .expect("look up the exited root")
                    .is_none()
            {
                break;
            }
            let remaining = ready_by.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "setup: job or root PID is still present"
            );
            thread::sleep(POLL.min(remaining));
        }

        let mut members = StopMembers {
            processes: HashMap::from([(pid, None)]),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(
            tree.settle(deadline, &mut members) && Instant::now() <= deadline,
            "settle must clear gone PID {pid} from an empty job within grace",
        );
    }

    /// A pid taken from a job's list counts only while the process behind it is in that job
    /// (1.5.2): this process is not in the test's job, and a child assigned to it is.
    #[test]
    fn member_identity_checks_the_job() {
        let job = Job::new().expect("a job");
        // SAFETY: no arguments.
        let me = unsafe { GetCurrentProcessId() };
        assert_eq!(member_identity(job.raw(), me).expect("query"), None);
        assert!(live_identity(me).expect("query").is_some());

        // A child that starts no process of its own, so nothing escapes before the assignment.
        let mut child = Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start a child");
        let pid = child.id();
        assert_eq!(member_identity(job.raw(), pid).expect("query"), None);
        // SAFETY: the job and the child's process handle both live through the call.
        let assigned = check(unsafe { AssignProcessToJobObject(job.raw(), child.as_raw_handle()) });
        if assigned.is_err() {
            let _ = child.kill();
        }
        assigned.expect("assign the child to the job");
        let found = member_identity(job.raw(), pid)
            .expect("query")
            .expect("the child is a member");
        assert_eq!(found.pid, pid);
        assert_eq!(Some(found), live_identity(pid).expect("query"));
        job.terminate(1).expect("end the job");
        child.wait().expect("reap the child");
        assert_eq!(member_identity(job.raw(), pid).expect("query"), None);
    }

    /// The facts of 1.5.4 on a child that this test keeps a handle to: they are there while it
    /// runs and gone once it has ended.
    #[test]
    fn a_child_is_read_with_its_parent_start_and_program_until_it_ends() {
        let ping = spawn::system_file("ping.exe").expect("the system directory");
        let ping = OsString::from_wide(&ping);
        // SAFETY: no arguments.
        let me = unsafe { GetCurrentProcessId() };
        let mut child = Command::new(&ping)
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start a child");
        let pid = child.id();
        let facts = process_facts(pid);
        let program = process_program(pid);
        let children = process_children(me);
        let live = facts.is_some_and(|facts| process_runs(pid, facts.start));
        child.kill().expect("end the child");
        child.wait().expect("reap the child");

        assert!(live);
        let facts = facts.expect("facts of a live child");
        assert!(!process_runs(pid, facts.start));
        assert_eq!(facts.parent, me);
        assert!(facts.start >= process_facts(me).expect("own facts").start);
        assert_eq!(program, std::fs::canonicalize(&ping).ok());
        assert!(children.contains(&pid), "{children:?}");

        assert_eq!(process_facts(pid), None);
        assert_eq!(process_program(pid), None);
        assert!(process_children(pid).is_empty());
        assert!(!process_children(me).contains(&pid));
    }

    /// A console program started as `spawn_piped` starts it (`CREATE_NO_WINDOW`, in its job from
    /// creation) gets a console host inside that job, which `unit` waits for after the program
    /// ends (1.5.1, "Unit empty"); `is_console_host` finds the host and not the program.
    #[test]
    fn piped_child_console_host_in_its_job() {
        let job = Job::new().expect("a job");
        let mut env = crate::Environment::new();
        for (name, value) in std::env::vars_os() {
            env.set(name, value);
        }
        let ping = spawn::system_file("ping.exe").expect("the system directory");
        let spec = LaunchSpec {
            program: std::path::PathBuf::from(String::from_utf16(&ping).expect("a UTF-16 path")),
            args: vec!["-n".into(), "30".into(), "127.0.0.1".into()],
            cwd: std::env::temp_dir(),
            env,
            tag: "console-host".into(),
            sandbox: None,
        };
        let stdio = [
            null_device().expect("NUL"),
            null_device().expect("NUL"),
            null_device().expect("NUL"),
        ];
        let started = spawn::create(
            &spec,
            &job,
            ChildStdio::Pipes([raw(&stdio[0]), raw(&stdio[1]), raw(&stdio[2])]),
        )
        .expect("start the child");
        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut root_is_host, mut hosts) = (None, Vec::new());
        while hosts.is_empty() && Instant::now() < deadline {
            let (pids, _) = job.pids(deadline).expect("list the job");
            for pid in pids {
                if let Ok(Some(process)) = open_member(job.raw(), pid) {
                    let host = is_console_host(raw(&process));
                    if pid == started.pid {
                        root_is_host = Some(host);
                    } else if host {
                        hosts.push(pid);
                    }
                }
            }
            thread::sleep(POLL);
        }
        job.terminate(1).expect("end the job");
        assert_eq!(
            root_is_host,
            Some(false),
            "the child is listed and is no host"
        );
        assert!(
            !hosts.is_empty(),
            "no console host in the piped child's job"
        );
    }

    struct SettleFixture {
        directory: PathBuf,
        member: Option<OwnedHandle>,
    }

    impl Drop for SettleFixture {
        fn drop(&mut self) {
            use windows_sys::Win32::Foundation::WAIT_TIMEOUT;

            if let Some(member) = &self.member {
                // SAFETY: this is the original process handle for the fixture we started.
                unsafe {
                    if WaitForSingleObject(raw(member), 0) == WAIT_TIMEOUT {
                        let _ = TerminateProcess(raw(member), 1);
                        let _ = WaitForSingleObject(raw(member), KILL_WAIT.as_millis() as u32);
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn piped_stop_waits_for_a_live_job_member() {
        use std::fs::TryLockError;
        use std::time::{SystemTime, UNIX_EPOCH};

        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};

        const CASE: &str = "windows::process::tests::piped_stop_waits_for_a_live_job_member";
        const MEMBER: &str = "ADE_TEST_WINDOWS_SETTLE_MEMBER";
        const LIFE: &str = "member-life";
        const MEMORY: usize = 256 * 1024 * 1024;

        if std::env::var_os(MEMBER).is_some() {
            let mut memory = vec![0u8; MEMORY];
            for page in memory.iter_mut().step_by(4096) {
                *page = 1;
            }
            std::hint::black_box(&memory);
            let life = File::options()
                .read(true)
                .write(true)
                .open(LIFE)
                .expect("open the member's fixture");
            life.lock().expect("hold the member's fixture");
            thread::sleep(Duration::from_secs(30));
            std::hint::black_box(&memory);
            drop(life);
            return;
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after the Unix epoch")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("ade-settle-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&directory).expect("create the fixture directory");
        let mut fixture = SettleFixture {
            directory,
            member: None,
        };
        let life = fixture.directory.join(LIFE);
        drop(File::create_new(&life).expect("create the member's fixture"));

        let job = Job::new().expect("create a job");
        let stdio = [
            null_device().expect("NUL"),
            null_device().expect("NUL"),
            null_device().expect("NUL"),
        ];
        let pipes = [raw(&stdio[0]), raw(&stdio[1]), raw(&stdio[2])];
        let mut env = crate::Environment::new();
        env.set(
            "SystemRoot",
            std::env::var_os("SystemRoot").expect("SystemRoot"),
        );
        let mut spec = LaunchSpec {
            program: std::env::current_exe().expect("path to the test binary"),
            args: vec!["--list".into(), "--exact".into(), CASE.into()],
            cwd: fixture.directory.clone(),
            env,
            tag: "windows-settle".into(),
            sandbox: None,
        };
        let root = spawn::create(&spec, &job, ChildStdio::Pipes(pipes)).expect("start the root");
        spec.args = vec!["--exact".into(), CASE.into()];
        spec.env.set(MEMBER, "1");
        let member =
            spawn::create(&spec, &job, ChildStdio::Pipes(pipes)).expect("start the job member");
        let pid = member.pid;
        let member_handle = raw(fixture.member.insert(member.process));

        let context = NativeContext {
            root_override: None,
            instance_suffix: None,
            paths_override: None,
            probe_exe: None,
            trace: Arc::new(Trace::new(Vec::new(), None)),
            shared: Mutex::default(),
        };
        let host = Host::new(&context).expect("create the process host");
        let tree = host.adopt(&spec, job, root).expect("adopt the root");
        let process = ProcessHandle {
            tree: tree.clone(),
            stop: Arc::new(PipedStop {
                tree,
                done: Mutex::new(None),
            }),
        };

        let ready_by = Instant::now() + Duration::from_secs(10);
        assert_eq!(
            process
                .wait(ready_by.saturating_duration_since(Instant::now()))
                .expect("wait for the root"),
            Some(ExitStatus::WindowsCode { code: 0 }),
            "root fixture failed before stop",
        );
        loop {
            // SAFETY: fixture owns the original process handle until after both return samples.
            assert_eq!(
                unsafe { WaitForSingleObject(member_handle, 0) },
                WAIT_TIMEOUT,
                "member {pid} exited before holding its fixture",
            );
            match File::open(&life)
                .expect("open the fixture to check readiness")
                .try_lock()
            {
                Err(TryLockError::WouldBlock) => break,
                Err(error) => panic!("could not check fixture readiness: {error:?}"),
                Ok(()) => {}
            }
            let remaining = ready_by.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "member {pid} never locked its fixture"
            );
            thread::sleep(POLL.min(remaining));
        }

        let stop_at = Instant::now();
        let report = process
            .stop(Signal::Terminate, Duration::from_secs(2))
            .expect("stop the job");
        // SAFETY: the member's original process handle is still owned by fixture.
        let wait_at_return = unsafe { WaitForSingleObject(member_handle, 0) };
        let lock_at_return = File::open(&life)
            .map_err(TryLockError::Error)
            .and_then(|file| file.try_lock());
        let sampled_after = stop_at.elapsed();
        eprintln!(
            "Windows settle member {pid}: stop={report:?}, wait={wait_at_return:#x}, \
             fixture lock={lock_at_return:?}, sampled {sampled_after:?} after calling stop",
        );

        assert!(
            report.forced,
            "the ready member should require the kill phase"
        );
        assert_eq!(report.unit, UnitState::Empty, "job did not settle");
        assert_eq!(
            wait_at_return, WAIT_OBJECT_0,
            "settle returned Empty before member {pid}'s original handle signaled",
        );
        assert!(
            lock_at_return.is_ok(),
            "settle returned Empty with member {pid}'s fixture unavailable: {lock_at_return:?}",
        );
    }
}
