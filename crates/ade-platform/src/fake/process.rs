//! Fake process trees and supervisor (contract 1.5, 1.5.1, 1.5.2, 1.6).

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::pty;
use super::world::{ChanId, FakeContainment, UnitId, World};
use super::{CloseModel, Instance};
use crate::api::ipc::UserId;
use crate::api::paths::CanonicalPath;
use crate::api::process::{
    ExactSurvivor, KILL_WAIT, KillOutcome, MEMBERS_BOUND, Members, PipedChild, PipedStdio,
    ProcessIn, ProcessSupervisor, ProcessTree, RecordedTree, StopReport, Survivors, UnitState,
};
use crate::error::PlatformError;
use crate::trace::Stage;
use crate::types::{BootId, Containment, ExitStatus, LaunchSpec, ProcessIdentity, Signal};

/// Bytes a piped stream holds before its writer waits.
const PIPE_CAPACITY: usize = 64 * 1024;

pub(crate) struct FakeTree {
    inst: Arc<Instance>,
    unit: UnitId,
    pty: bool,
    tag: String,
    identity: ProcessIdentity,
    containment: Containment,
    stopped: Mutex<Option<StopReport>>,
}

impl FakeTree {
    pub(crate) fn new(inst: Arc<Instance>, unit: UnitId, pty: bool, tag: String) -> Self {
        let (identity, containment) = {
            let state = inst.world.lock();
            let u = &state.units[&unit];
            (state.procs[&u.root].identity.clone(), u.containment.clone())
        };
        FakeTree {
            inst,
            unit,
            pty,
            tag,
            identity,
            containment,
            stopped: Mutex::new(None),
        }
    }

    fn windows(&self) -> bool {
        self.inst.world.lock().containment == FakeContainment::Job
    }

    fn stop_piped(&self, first: Signal, grace: Duration) -> StopReport {
        let world = &self.inst.world;
        let unit = self.unit;
        if !self.windows() {
            world.lock().signal_members(unit, first);
            world.notify();
        }
        let complete = world.lock().complete(unit);
        let guard = world.lock();
        let (state, _) = world.wait_until(guard, Some(Instant::now() + grace), |s| {
            !s.root_alive(unit) && (!complete || s.members(unit).is_empty())
        });
        let leftover = state.root_alive(unit) || !state.members(unit).is_empty();
        drop(state);
        if leftover {
            world.lock().kill_unit(unit);
            world.notify();
            let guard = world.lock();
            let _ = world.wait_until(guard, Some(Instant::now() + KILL_WAIT), |s| {
                !s.root_alive(unit) && s.members(unit).is_empty()
            });
        }
        let state = world.lock();
        StopReport {
            root: state.root_status(unit).unwrap_or(ExitStatus::Unknown),
            forced: leftover,
            unit: state.unit_state(unit),
        }
    }
}

impl super::FakeHandle {
    /// Run before a root status read, outside the simulated machine's lock.
    pub fn before_try_wait(&self, hook: impl Fn() + Send + Sync + 'static) {
        assert!(self.world.before_try_wait.set(Box::new(hook)).is_ok());
    }
}

impl ProcessTree for FakeTree {
    fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    fn containment(&self) -> &Containment {
        &self.containment
    }

    fn contains(&self, pid: u32) -> Option<bool> {
        if !matches!(self.containment, Containment::Cgroup { .. }) {
            return None;
        }
        let state = self.inst.world.lock();
        match state.procs.get(&pid) {
            Some(process) if process.alive => Some(process.unit == self.unit),
            Some(_) => None,
            // A native socket fixture can have peers outside the fake machine.
            None => Some(false),
        }
    }

    fn members(&self) -> Result<Members, PlatformError> {
        let hangs = self.inst.faults().members_check_hangs;
        if hangs {
            std::thread::sleep(MEMBERS_BOUND);
        }
        let state = self.inst.world.lock();
        let processes = state
            .members(self.unit)
            .iter()
            .map(|pid| state.procs[pid].identity.clone())
            .collect();
        Ok(Members {
            processes,
            complete: state.complete(self.unit) && !hangs,
        })
    }

    fn parent(&self, pid: u32) -> Option<u32> {
        self.inst.world.lock().procs.get(&pid)?.parent
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        if self.windows() {
            match signal {
                Signal::Kill => {}
                Signal::Hangup if self.pty => {
                    pty::queue_close(&self.inst, self.unit, &self.tag);
                    return Ok(());
                }
                _ => {
                    return Err(PlatformError::Unsupported {
                        what: "this signal for this tree on Windows (1.6)",
                    });
                }
            }
        }
        if signal == Signal::Hangup
            && self.pty
            && matches!(self.inst.faults().close, CloseModel::PseudoConsole { .. })
        {
            pty::queue_close(&self.inst, self.unit, &self.tag);
            return Ok(());
        }
        self.inst.world.lock().signal_members(self.unit, signal);
        self.inst.world.notify();
        Ok(())
    }

    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError> {
        if let Some(hook) = self.inst.world.before_try_wait.get() {
            hook();
        }
        Ok(self.inst.world.lock().root_status(self.unit))
    }

    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError> {
        let world = &self.inst.world;
        let guard = world.lock();
        let (state, _) = world.wait_until(guard, Some(Instant::now() + timeout), |s| {
            !s.root_alive(self.unit)
        });
        Ok(state.root_status(self.unit))
    }

    fn unit(&self) -> Result<UnitState, PlatformError> {
        if self.inst.faults().unit_check_hangs {
            std::thread::sleep(MEMBERS_BOUND);
            return Ok(UnitState::Unknown {
                reason: "the check passed its bound",
            });
        }
        Ok(self.inst.world.lock().unit_state(self.unit))
    }

    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        if !matches!(first, Signal::Hangup | Signal::Terminate) {
            return Err(PlatformError::InvalidInput {
                what: "first stop signal",
                reason: "stop starts with Hangup or Terminate (1.5)".into(),
            });
        }
        if self.pty {
            return pty::close(&self.inst, self.unit, &self.tag, grace);
        }
        let mut stopped = self
            .stopped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(report) = stopped.as_ref() {
            let mut report = report.clone();
            report.unit = self.inst.world.lock().unit_state(self.unit);
            return Ok(report);
        }
        let report = self.stop_piped(first, grace);
        *stopped = Some(report.clone());
        Ok(report)
    }

    fn record(&self) -> Result<RecordedTree, PlatformError> {
        let state = self.inst.world.lock();
        Ok(RecordedTree {
            tag: self.tag.clone(),
            containment: self.containment.clone(),
            root: self.identity.clone(),
            members: state
                .members(self.unit)
                .iter()
                .map(|pid| state.procs[pid].identity.clone())
                .collect(),
        })
    }
}

impl Drop for FakeTree {
    /// Repeats the kill; proves nothing (1.5.1).
    fn drop(&mut self) {
        self.inst.world.lock().kill_unit(self.unit);
        self.inst.world.notify();
    }
}

/// The parent's end of a piped child's stdin.
struct PipeWriter {
    world: Arc<World>,
    chan: ChanId,
}

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let mut wrote = 0;
        let mut broken = false;
        let guard = self.world.lock();
        let (_guard, _) = self.world.wait_until(guard, None, |s| {
            let Some(chan) = s.chans.get_mut(&self.chan) else {
                broken = true;
                return true;
            };
            if chan.read_closed {
                broken = true;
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
        if broken {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        Ok(wrote)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        if let Some(chan) = self.world.lock().chans.get_mut(&self.chan) {
            chan.write_closed = true;
        }
        self.world.notify();
    }
}

/// The parent's end of a piped child's stdout or stderr.
struct PipeReader {
    world: Arc<World>,
    chan: ChanId,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut n = 0;
        let guard = self.world.lock();
        let (_guard, _) = self.world.wait_until(guard, None, |s| {
            let Some(chan) = s.chans.get_mut(&self.chan) else {
                return true;
            };
            if !chan.buf.is_empty() {
                n = chan.buf.len().min(out.len());
                for (slot, b) in out.iter_mut().zip(chan.buf.drain(..n)) {
                    *slot = b;
                }
                return true;
            }
            chan.write_closed
        });
        self.world.notify();
        Ok(n)
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        if let Some(chan) = self.world.lock().chans.get_mut(&self.chan) {
            chan.read_closed = true;
            chan.buf.clear();
        }
        self.world.notify();
    }
}

pub(crate) struct FakeSupervisor {
    inst: Arc<Instance>,
}

impl FakeSupervisor {
    pub(crate) fn new(inst: Arc<Instance>) -> Self {
        FakeSupervisor { inst }
    }

    fn survivors_of(&self, record: &RecordedTree) -> Survivors {
        let state = self.inst.world.lock();
        let recorded: Vec<&ProcessIdentity> = std::iter::once(&record.root)
            .chain(&record.members)
            .collect();
        let is_recorded = |identity: &ProcessIdentity| recorded.contains(&identity);
        let mut exact = Vec::new();
        let mut related = Vec::new();
        let mut sort = |identity: &ProcessIdentity| {
            if is_recorded(identity) {
                exact.push(ExactSurvivor::new(identity.clone(), record.tag.clone()));
            } else {
                related.push(identity.clone());
            }
        };
        // A cgroup is visible by its path to any instance; a session unit or a job only to the
        // instance that holds it, which answers from the live tree.
        let live_unit = state
            .units
            .iter()
            .find(|(_, u)| match &u.containment {
                Containment::Cgroup { .. } => u.containment == record.containment,
                _ => {
                    u.instance == self.inst.id
                        && state
                            .procs
                            .get(&u.root)
                            .is_some_and(|p| p.identity == record.root)
                }
            })
            .map(|(id, _)| *id);
        let complete = match &record.containment {
            Containment::Cgroup { .. } | Containment::Job => {
                match live_unit {
                    Some(unit) => {
                        for pid in state.members(unit) {
                            sort(&state.procs[&pid].identity);
                        }
                    }
                    None => {
                        // A dead core's job closed with KILL_ON_JOB_CLOSE, and a crashed core's
                        // cgroups were emptied before the restart; an exact match may still be ending.
                        for identity in &recorded {
                            if state.alive_identity(identity.pid).as_ref() == Some(*identity) {
                                sort(identity);
                            }
                        }
                    }
                }
                true
            }
            Containment::Session { sid, .. } => {
                let root_started: u64 = record.root.started.parse().unwrap_or(0);
                for proc in state.procs.values().filter(|p| p.alive) {
                    let identity = &proc.identity;
                    if is_recorded(identity) {
                        sort(identity);
                        continue;
                    }
                    let in_live_tree = live_unit.is_some_and(|unit| proc.unit == unit);
                    let other_own_unit = !in_live_tree
                        && state
                            .units
                            .get(&proc.unit)
                            .is_some_and(|u| u.instance == self.inst.id);
                    let tied = proc.session == *sid
                        && identity.boot == record.root.boot
                        && identity.started.parse::<u64>().unwrap_or(0) >= root_started;
                    if in_live_tree || (tied && !other_own_unit) {
                        sort(identity);
                    }
                }
                false
            }
        };
        Survivors {
            tag: record.tag.clone(),
            exact,
            related,
            complete: complete && !self.inst.faults().members_check_hangs,
        }
    }
}

impl ProcessSupervisor for FakeSupervisor {
    fn processes_in(&self, dir: &CanonicalPath) -> Option<Vec<ProcessIn>> {
        if self.inst.faults().programs_untold {
            return None;
        }
        crate::processes_in(dir)
    }

    fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
        let state = self.inst.world.lock();
        let Some(process) = state.procs.get(&pid) else {
            return Some(false);
        };
        process.alive.then(|| {
            state.units.get(&process.unit).is_some_and(|unit|
            matches!(&unit.containment, Containment::Cgroup { path: live } if live == path))
        })
    }

    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        let inst = &self.inst;
        let (program, args) = pty::resolve(inst, spec)?;
        inst.trace.emit(&spec.tag, None, Stage::SpawnBegin);
        let (unit, stdin, stdout, stderr) = {
            let mut state = inst.world.lock();
            let unit = state.new_unit(inst.id, &spec.tag, false);
            let mut chan = |on: bool| on.then(|| state.new_chan(PIPE_CAPACITY));
            let (stdin, stdout, stderr) =
                (chan(stdio.stdin), chan(stdio.stdout), chan(stdio.stderr));
            let pid = state.new_proc(unit, None, None, None);
            if let Some(proc) = state.procs.get_mut(&pid) {
                proc.stdin = stdin;
                proc.stdout = stdout;
                proc.stderr = stderr;
            }
            state.set_root(unit, pid);
            (unit, stdin, stdout, stderr)
        };
        let pid = inst.world.lock().units[&unit].root;
        super::program::start(inst.world.clone(), pid, program, args, spec.env.clone());
        let world = &inst.world;
        Ok(PipedChild {
            stdin: stdin.map(|chan| {
                Box::new(PipeWriter {
                    world: world.clone(),
                    chan,
                }) as Box<dyn Write + Send>
            }),
            stdout: stdout.map(|chan| {
                Box::new(PipeReader {
                    world: world.clone(),
                    chan,
                }) as Box<dyn Read + Send>
            }),
            stderr: stderr.map(|chan| {
                Box::new(PipeReader {
                    world: world.clone(),
                    chan,
                }) as Box<dyn Read + Send>
            }),
            tree: Box::new(FakeTree::new(inst.clone(), unit, false, spec.tag.clone())),
        })
    }

    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError> {
        Ok(recorded.iter().map(|r| self.survivors_of(r)).collect())
    }

    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        let wanted = survivor.identity();
        let mut state = self.inst.world.lock();
        let outcome = match state.alive_identity(wanted.pid) {
            None => KillOutcome::AlreadyGone,
            Some(identity) if identity != *wanted => KillOutcome::NotSameProcess,
            Some(_) => {
                state.deliver(wanted.pid, Signal::Kill);
                KillOutcome::Killed
            }
        };
        drop(state);
        self.inst.world.notify();
        Ok(outcome)
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        Ok(self.inst.world.lock().procs[&self.inst.core_pid]
            .identity
            .clone())
    }

    fn boot_id(&self) -> BootId {
        let state = self.inst.world.lock();
        match state.containment {
            FakeContainment::Job => BootId::Unknown,
            _ => state.boot.clone(),
        }
    }

    fn current_user(&self) -> UserId {
        self.inst.world.lock().user.clone()
    }
}
