//! The fake PTY (contract 1.4): a reader thread per spawn that alone calls the sink, a resize worker
//! that applies only the newest size, the close sequence of 1.4.3 with its bounds, and both input
//! models (a non-blocking master, and one overlapped write at a time).

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::program;
use super::world::{ClosePhase, ResizeReq, State, Term, UnitId, World};
use super::{CancelRace, CloseModel, InputModel, Instance, InterruptModel};
use crate::api::process::{KILL_WAIT, StopReport, UnitState};
use crate::api::pty::{
    Delivery, INPUT_CLOSE_BOUND, OutputEnd, PtyChild, PtyControl, PtyInput, PtyOutput, PtySystem,
    RESIZE_BOUND, SPAWN_BOUND, Settled, TerminalState,
};
use crate::error::PlatformError;
use crate::trace::Stage;
use crate::types::{ExitStatus, LaunchSpec, PtySize, Signal};

use super::process::FakeTree;

const INPUT_CAPACITY: usize = 4096;
const OUTPUT_CAPACITY: usize = crate::api::pty::HELD_OUTPUT_LIMIT;
/// After the kill step the reader drains for at most this long (1.4.3, step 4).
const DRAIN: Duration = Duration::from_secs(1);

pub(crate) struct FakePty {
    inst: Arc<Instance>,
}

impl FakePty {
    pub(crate) fn new(inst: Arc<Instance>) -> Self {
        FakePty { inst }
    }
}

fn open(state: &TerminalState) -> bool {
    matches!(
        state,
        TerminalState::Open | TerminalState::InputFaulted { .. }
    )
}

fn term(state: &mut State, unit: UnitId) -> &mut Term {
    state
        .terms
        .get_mut(&unit)
        .expect("a fake terminal lives as long as its machine")
}

/// Bytes the child has written to the terminal so far: where a settled result belongs in the
/// output order.
fn output_position(state: &mut State, unit: UnitId) -> u64 {
    let output = term(state, unit).output;
    state.chans.get(&output).map_or(0, |c| c.total_in)
}

/// Checks shared by both fake spawns: the spec, the working directory, the program.
pub(crate) fn resolve(
    inst: &Instance,
    spec: &LaunchSpec,
) -> Result<(super::FakeProgram, Vec<String>), PlatformError> {
    spec.check()?;
    if !spec.cwd.is_dir() {
        return Err(PlatformError::NotFound {
            what: "working directory",
            detail: spec.cwd.display().to_string(),
        });
    }
    let program =
        program::lookup(&inst.world, &spec.program).ok_or_else(|| PlatformError::NotFound {
            what: "program",
            detail: spec.program.display().to_string(),
        })?;
    let args = spec
        .args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    Ok((program, args))
}

impl PtySystem for FakePty {
    fn has_cgroup_containment(&self) -> bool {
        self.inst.world.lock().containment == super::FakeContainment::Cgroup
    }

    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        let inst = &self.inst;
        let size = os_size(inst, size);
        let (program, args) = resolve(inst, spec)?;
        let tag = spec.tag.clone();
        inst.trace.emit(&tag, None, Stage::SpawnBegin);
        let faults = inst.faults();
        let unit = {
            let mut state = inst.world.lock();
            let unit = state.new_unit(inst.id, &tag, true);
            let input = state.new_chan(INPUT_CAPACITY);
            let out = state.new_chan(OUTPUT_CAPACITY);
            state.terms.insert(
                unit,
                Term {
                    input,
                    output: out,
                    isig: true,
                    size,
                    resizes_applied: 0,
                    state: TerminalState::Open,
                    created: None,
                    spawn_returned: false,
                    abandoned: false,
                    detached: false,
                    in_sink: false,
                    reader_done: false,
                    stop_reader: false,
                    reader_thread: None,
                    settled: Default::default(),
                    delivered: 0,
                    dropped_after_detach: 0,
                    resize_reqs: Vec::new(),
                    resize_worker: false,
                    next_resize: 0,
                    close: ClosePhase::NotStarted,
                    closer_hung: false,
                    fg_pgrp: 0,
                    input_fault: None,
                    pending_inputs: 0,
                },
            );
            unit
        };
        inst.trace.emit(&tag, None, Stage::PtyCreated);
        {
            let (inst, tag) = (inst.clone(), tag.clone());
            std::thread::Builder::new()
                .name(format!("fake-pty-reader-{unit}"))
                .spawn(move || reader(&inst, unit, &tag, output))
                .map_err(|e| PlatformError::io("start the reader thread", e))?;
        }
        let create = {
            let (inst, tag) = (inst.clone(), tag.clone());
            let env = spec.env.clone();
            move || create_child(&inst, unit, &tag, program, args, env)
        };
        match faults.spawn_delay {
            None => create(),
            Some(delay) => {
                std::thread::Builder::new()
                    .name(format!("fake-pty-spawn-{unit}"))
                    .spawn(move || {
                        std::thread::sleep(delay);
                        create();
                    })
                    .map_err(|e| PlatformError::io("start the spawn thread", e))?;
            }
        }
        let guard = inst.world.lock();
        let (mut state, created) =
            inst.world
                .wait_until(guard, Some(Instant::now() + SPAWN_BOUND), |s| {
                    term(s, unit).created.is_some()
                });
        if !created {
            term(&mut state, unit).abandoned = true;
            drop(state);
            inst.world.notify();
            return Err(PlatformError::Timeout {
                what: "PTY spawn",
                after: SPAWN_BOUND,
            });
        }
        let pid = term(&mut state, unit).created.unwrap_or_default();
        drop(state);
        inst.trace.emit(&tag, Some(pid), Stage::ProcessCreated);
        inst.trace.emit(&tag, Some(pid), Stage::Contained);
        let child = PtyChild {
            control: Box::new(FakeControl {
                inst: inst.clone(),
                unit,
                tag: tag.clone(),
            }),
            input: Box::new(FakeInput {
                inst: inst.clone(),
                unit,
                tag: tag.clone(),
            }),
            tree: Box::new(FakeTree::new(inst.clone(), unit, true, tag)),
        };
        if let Some(delay) = faults.spawn_return_delay {
            std::thread::sleep(delay);
        }
        // The reader's gate opens as the last step, after the trace events and the return value
        // (1.4, decision 24): the child's output waits until `spawn` returns. It opens without a
        // wake. A wake here readies the reader while this thread is still inside `spawn`, and
        // Windows boosts a thread released from a wait, so the reader can preempt this thread and
        // call the sink before the caller's next statement (seen on hosted Windows). The reader
        // finds the open gate at its own next look, within the world's 50 ms poll, or at the next
        // change of the world.
        term(&mut inst.world.lock(), unit).spawn_returned = true;
        Ok(child)
    }
}

/// What the modelled OS keeps of a size: a pseudoconsole has no pixel size, so it reads back as 0
/// (1.4). Takes the world lock; never call it with a guard held.
fn os_size(inst: &Instance, size: PtySize) -> PtySize {
    if inst.world.lock().containment == super::FakeContainment::Job {
        PtySize::new(size.cols(), size.rows(), 0, 0).unwrap_or(size)
    } else {
        size
    }
}

fn create_child(
    inst: &Arc<Instance>,
    unit: UnitId,
    tag: &str,
    program: super::FakeProgram,
    args: Vec<String>,
    env: crate::Environment,
) {
    let (pid, abandoned) = {
        let mut state = inst.world.lock();
        let (input, output) = {
            let t = term(&mut state, unit);
            (t.input, t.output)
        };
        let pid = state.new_proc(unit, None, None, None);
        if let Some(proc) = state.procs.get_mut(&pid) {
            proc.stdin = Some(input);
            proc.stdout = Some(output);
            proc.stderr = Some(output);
            proc.terminal = Some(unit);
        }
        state.set_root(unit, pid);
        let t = term(&mut state, unit);
        t.fg_pgrp = pid;
        t.created = Some(pid);
        let abandoned = t.abandoned;
        if abandoned {
            state.kill_unit(unit);
        }
        (pid, abandoned)
    };
    inst.world.notify();
    if abandoned {
        inst.trace.emit(tag, Some(pid), Stage::SpawnAbandoned);
    } else {
        program::start(inst.world.clone(), pid, program, args, env);
    }
}

enum Step {
    Bytes(Vec<u8>),
    Settled(Settled),
    End(bool),
}

/// The only caller of the spawn's sink (1.1, rule 3).
fn reader(inst: &Instance, unit: UnitId, tag: &str, sink: Arc<dyn PtyOutput>) {
    let world: &World = &inst.world;
    term(&mut world.lock(), unit).reader_thread = Some(std::thread::current().id());
    inst.trace.emit(tag, None, Stage::ReaderStarted);
    let mut first = true;
    loop {
        let mut step = None;
        let guard = world.lock();
        let (mut state, _) = world.wait_until(guard, None, |s| {
            let State { terms, chans, .. } = s;
            let Some(t) = terms.get_mut(&unit) else {
                step = Some(Step::End(false));
                return true;
            };
            if t.abandoned {
                if t.created.is_some() {
                    step = Some(Step::End(true));
                    return true;
                }
                return false;
            }
            if !t.spawn_returned {
                return false;
            }
            let chan = chans.get_mut(&t.output);
            if t.stop_reader {
                // The master is closed: unread output goes; settled results still arrive.
                if let Some(chan) = chan {
                    chan.buf.clear();
                }
                return match t.settled.pop_front() {
                    Some((_, item)) => {
                        step = Some(Step::Settled(item));
                        true
                    }
                    None if t.pending_inputs > 0 => false,
                    None => {
                        step = Some(Step::End(false));
                        true
                    }
                };
            }
            if let Some(&(pos, item)) = t.settled.front()
                && pos <= t.delivered
            {
                t.settled.pop_front();
                step = Some(Step::Settled(item));
                return true;
            }
            let Some(chan) = chan else {
                step = Some(Step::End(false));
                return true;
            };
            if !chan.buf.is_empty() {
                let n = chan.buf.len().min(4096);
                t.delivered += n as u64;
                step = Some(Step::Bytes(chan.buf.drain(..n).collect()));
                return true;
            }
            if chan.write_closed {
                return match t.settled.pop_front() {
                    Some((_, item)) => {
                        step = Some(Step::Settled(item));
                        true
                    }
                    None if t.pending_inputs > 0 => false,
                    None => {
                        step = Some(Step::End(false));
                        true
                    }
                };
            }
            false
        });
        let Some(step) = step else { continue };
        let t = term(&mut state, unit);
        match step {
            Step::Bytes(chunk) => {
                if t.detached {
                    t.dropped_after_detach += chunk.len() as u64;
                    continue;
                }
                t.in_sink = true;
                drop(state);
                world.notify();
                if first {
                    first = false;
                    let newlines = chunk.iter().filter(|&&b| b == b'\n').count();
                    inst.trace.emit(
                        tag,
                        None,
                        Stage::FirstOutput {
                            bytes: chunk.len(),
                            newlines,
                        },
                    );
                }
                sink.bytes(&chunk);
            }
            Step::Settled(item) => {
                if t.detached {
                    continue;
                }
                t.in_sink = true;
                drop(state);
                world.notify();
                inst.trace.emit(
                    tag,
                    None,
                    match item {
                        Settled::Resize { applied, .. } => Stage::ResizeSettled { applied },
                        Settled::Input { written, len } => Stage::InputSettled { written, len },
                    },
                );
                sink.settled(item);
            }
            Step::End(abandoned) => {
                t.reader_done = true;
                let detached = t.detached;
                let dropped = t.dropped_after_detach;
                t.in_sink = !detached;
                let status = state.root_status(unit);
                drop(state);
                world.notify();
                if let Some(status) = status.filter(|_| !abandoned) {
                    inst.trace.emit(tag, None, Stage::Exit(status));
                }
                inst.trace
                    .emit(tag, None, Stage::ReaderClosed { error: None });
                if dropped > 0 {
                    inst.trace
                        .emit(tag, None, Stage::DroppedAfterDetach { bytes: dropped });
                }
                if !detached {
                    sink.closed(if abandoned {
                        OutputEnd::Abandoned
                    } else {
                        OutputEnd::Eof
                    });
                }
                term(&mut world.lock(), unit).in_sink = false;
                world.notify();
                return;
            }
        }
        term(&mut world.lock(), unit).in_sink = false;
        world.notify();
    }
}

/// The close sequence of 1.4.3, shared by `PtyControl::close` and `ProcessTree::stop`.
pub(crate) fn close(
    inst: &Arc<Instance>,
    unit: UnitId,
    tag: &str,
    grace: Duration,
) -> Result<StopReport, PlatformError> {
    let world = &inst.world;
    {
        let guard = world.lock();
        let mut result = None;
        let (mut state, _) = world.wait_until(guard, None, |s| match &term(s, unit).close {
            ClosePhase::Running => false,
            ClosePhase::Done(done) => {
                result = Some(done.clone());
                true
            }
            ClosePhase::NotStarted => true,
        });
        if let Some(done) = result {
            return done.map_err(|reason| PlatformError::Conflict {
                what: "terminal close",
                reason,
            });
        }
        let t = term(&mut state, unit);
        t.close = ClosePhase::Running;
        if open(&t.state) {
            t.state = TerminalState::Closing;
        }
    }
    world.notify();
    inst.trace.emit(tag, None, Stage::CloseBegin);

    // 1. Hangup.
    inst.trace.emit(tag, None, Stage::Hangup);
    let faults = inst.faults();
    match faults.close {
        CloseModel::Unix => {
            world.lock().signal_members(unit, Signal::Hangup);
            world.notify();
        }
        CloseModel::PseudoConsole { hang } => {
            term(&mut world.lock(), unit).closer_hung = hang;
            let inst = inst.clone();
            let _ = std::thread::Builder::new()
                .name(format!("fake-closer-{unit}"))
                .spawn(move || {
                    let world = &inst.world;
                    world.lock().signal_members(unit, Signal::Hangup);
                    world.notify();
                    if hang {
                        let guard = world.lock();
                        let (mut state, _) = world.wait_until(guard, None, |s| s.hang_released);
                        let t = term(&mut state, unit);
                        t.closer_hung = false;
                        if matches!(t.state, TerminalState::Wedged { .. }) {
                            t.state = TerminalState::Closed;
                        }
                        drop(state);
                        world.notify();
                    }
                });
        }
    }

    // 2. Grace.
    let complete = world.lock().complete(unit);
    let settled = |s: &mut State| !s.root_alive(unit) && (!complete || s.members(unit).is_empty());
    let guard = world.lock();
    let (state, _) = world.wait_until(guard, Some(Instant::now() + grace), settled);
    let leftover = state.root_alive(unit) || !state.members(unit).is_empty();
    drop(state);

    // 3. Kill.
    if leftover {
        inst.trace.emit(tag, None, Stage::Kill);
        world.lock().kill_unit(unit);
        world.notify();
        let guard = world.lock();
        let _ = world.wait_until(guard, Some(Instant::now() + KILL_WAIT), |s| {
            !s.root_alive(unit) && s.members(unit).is_empty()
        });
    }

    // 4. Drain, then close the master.
    let guard = world.lock();
    let (mut state, drained) = world.wait_until(guard, Some(Instant::now() + DRAIN), |s| {
        term(s, unit).reader_done
    });
    if !drained {
        term(&mut state, unit).stop_reader = true;
        drop(state);
        world.notify();
        let guard = world.lock();
        state = world
            .wait_until(guard, Some(Instant::now() + DRAIN), |s| {
                term(s, unit).reader_done
            })
            .0;
    }

    // 5. Closed.
    let report = StopReport {
        root: state.root_status(unit).unwrap_or(ExitStatus::Unknown),
        forced: leftover,
        unit: if faults.close_unit_unknown {
            UnitState::Unknown {
                reason: "the final unit check failed",
            }
        } else {
            state.unit_state(unit)
        },
    };
    let input = term(&mut state, unit).input;
    if let Some(chan) = state.chans.get_mut(&input) {
        chan.read_closed = true;
    }
    let t = term(&mut state, unit);
    t.state = if t.closer_hung {
        TerminalState::Wedged {
            call: "ClosePseudoConsole",
        }
    } else {
        TerminalState::Closed
    };
    t.close = ClosePhase::Done(Ok(report.clone()));
    drop(state);
    world.notify();
    inst.trace.emit(tag, None, Stage::CloseEnd { ok: true });
    Ok(report)
}

struct FakeControl {
    inst: Arc<Instance>,
    unit: UnitId,
    tag: String,
}

impl PtyControl for FakeControl {
    fn resize(&self, size: PtySize) -> Result<(), PlatformError> {
        let size = os_size(&self.inst, size);
        let world = &self.inst.world;
        let (id, start_worker) = {
            let mut state = world.lock();
            let t = term(&mut state, self.unit);
            if !open(&t.state) {
                return Err(PlatformError::Closed { what: "terminal" });
            }
            let id = t.next_resize;
            t.next_resize += 1;
            t.resize_reqs.push(ResizeReq {
                id,
                size,
                timed_out: false,
                outcome: None,
            });
            let start = !t.resize_worker;
            t.resize_worker = true;
            (id, start)
        };
        world.notify();
        self.inst
            .trace
            .emit(&self.tag, None, Stage::ResizeBegin(size));
        if start_worker {
            let (inst, unit) = (self.inst.clone(), self.unit);
            let _ = std::thread::Builder::new()
                .name(format!("fake-pty-control-{unit}"))
                .spawn(move || resize_worker(&inst, unit));
        }
        let guard = world.lock();
        let (mut state, done) = world.wait_until(guard, Some(Instant::now() + RESIZE_BOUND), |s| {
            term(s, self.unit)
                .resize_reqs
                .iter()
                .any(|r| r.id == id && r.outcome.is_some())
        });
        let t = term(&mut state, self.unit);
        if done {
            t.resize_reqs.retain(|r| r.id != id);
            drop(state);
            self.inst
                .trace
                .emit(&self.tag, None, Stage::ResizeEnd { ok: true });
            Ok(())
        } else {
            if let Some(req) = t.resize_reqs.iter_mut().find(|r| r.id == id) {
                req.timed_out = true;
            }
            drop(state);
            self.inst
                .trace
                .emit(&self.tag, None, Stage::ResizeEnd { ok: false });
            Err(PlatformError::Timeout {
                what: "resize",
                after: RESIZE_BOUND,
            })
        }
    }

    fn size(&self) -> PtySize {
        term(&mut self.inst.world.lock(), self.unit).size
    }

    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
        let mut state = self.inst.world.lock();
        if !open(&term(&mut state, self.unit).state) {
            return Err(PlatformError::Closed { what: "terminal" });
        }
        if self.inst.faults().interrupt == InterruptModel::AsInput {
            return Ok(Delivery::AsInput(0x03));
        }
        let foreground = state.foreground(self.unit);
        if foreground.is_empty() {
            return Err(PlatformError::Unsupported {
                what: "interrupt without a foreground process group",
            });
        }
        for pid in foreground {
            state.deliver(pid, Signal::Interrupt);
        }
        drop(state);
        self.inst.world.notify();
        Ok(Delivery::Sent)
    }

    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        close(&self.inst, self.unit, &self.tag, grace)
    }

    fn detach_output(&self) {
        let world = &self.inst.world;
        let mut state = world.lock();
        let t = term(&mut state, self.unit);
        t.detached = true;
        let on_reader = t.reader_thread == Some(std::thread::current().id());
        drop(state);
        world.notify();
        self.inst.trace.emit(&self.tag, None, Stage::OutputDetached);
        if !on_reader {
            let guard = world.lock();
            let _ = world.wait_until(guard, None, |s| !term(s, self.unit).in_sink);
        }
    }

    fn state(&self) -> TerminalState {
        term(&mut self.inst.world.lock(), self.unit).state
    }
}

impl Drop for FakeControl {
    /// Starts the close sequence with no grace and returns at once (1.1, rule 5).
    fn drop(&mut self) {
        let (inst, unit, tag) = (self.inst.clone(), self.unit, self.tag.clone());
        let _ = std::thread::Builder::new()
            .name(format!("fake-pty-drop-{unit}"))
            .spawn(move || {
                let _ = close(&inst, unit, &tag, Duration::ZERO);
            });
    }
}

fn resize_worker(inst: &Instance, unit: UnitId) {
    let world = &inst.world;
    loop {
        let (id, size) = {
            let mut state = world.lock();
            let position = output_position(&mut state, unit);
            let t = term(&mut state, unit);
            let pending: Vec<usize> = (0..t.resize_reqs.len())
                .filter(|&i| t.resize_reqs[i].outcome.is_none())
                .collect();
            let Some(&newest) = pending.last() else {
                t.resize_worker = false;
                drop(state);
                world.notify();
                return;
            };
            for &i in &pending[..pending.len() - 1] {
                let req = &mut t.resize_reqs[i];
                req.outcome = Some(false);
                if req.timed_out {
                    t.settled.push_back((
                        position,
                        Settled::Resize {
                            size: req.size,
                            applied: false,
                        },
                    ));
                }
            }
            t.resize_reqs
                .retain(|r| !(r.timed_out && r.outcome.is_some()));
            let newest = &t.resize_reqs[t
                .resize_reqs
                .iter()
                .position(|r| r.outcome.is_none())
                .unwrap_or(newest.min(t.resize_reqs.len() - 1))];
            (newest.id, newest.size)
        };
        world.notify();
        if let Some(delay) = inst.faults().resize_delay {
            std::thread::sleep(delay);
        }
        let mut state = world.lock();
        let position = output_position(&mut state, unit);
        let t = term(&mut state, unit);
        let applied = open(&t.state);
        if applied {
            t.size = size;
            t.resizes_applied += 1;
        }
        if let Some(req) = t.resize_reqs.iter_mut().find(|r| r.id == id) {
            req.outcome = Some(applied);
            if req.timed_out {
                t.settled
                    .push_back((position, Settled::Resize { size, applied }));
            }
        }
        t.resize_reqs
            .retain(|r| !(r.timed_out && r.outcome.is_some()));
        drop(state);
        world.notify();
    }
}

struct FakeInput {
    inst: Arc<Instance>,
    unit: UnitId,
    tag: String,
}

impl FakeInput {
    /// Moves what fits of `bytes[*written..]` into the child's input. With ISIG on, 0x03 is taken by
    /// the line discipline and interrupts the foreground group instead (1.6).
    fn transfer(
        state: &mut State,
        unit: UnitId,
        bytes: &[u8],
        written: &mut usize,
        unbounded: bool,
    ) {
        let (input, isig) = {
            let t = term(state, unit);
            (t.input, t.isig)
        };
        let mut interrupt = false;
        if let Some(chan) = state.chans.get_mut(&input) {
            if chan.read_closed {
                *written = bytes.len();
                return;
            }
            while *written < bytes.len() && (unbounded || chan.buf.len() < chan.cap) {
                let b = bytes[*written];
                if isig && b == 0x03 {
                    interrupt = true;
                } else {
                    chan.buf.push_back(b);
                    chan.total_in += 1;
                }
                *written += 1;
            }
        }
        if interrupt {
            for pid in state.foreground(unit) {
                state.deliver(pid, Signal::Interrupt);
            }
        }
    }
}

impl PtyInput for FakeInput {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        let world = self.inst.world.clone();
        let unit = self.unit;
        let model = self.inst.faults().input;
        if let Some(len) = term(&mut world.lock(), unit).input_fault {
            return Err(PlatformError::InputUnsettled { len });
        }
        let started = Instant::now();
        let mut written = 0;
        let mut closing = false;
        let guard = world.lock();
        let (state, _) = world.wait_until(guard, Some(started + wait), |s| {
            if !open(&term(s, unit).state) {
                closing = true;
                return true;
            }
            Self::transfer(s, unit, bytes, &mut written, false);
            written == bytes.len()
        });
        drop(state);
        world.notify();
        if written < bytes.len() && !closing {
            match model {
                InputModel::Direct
                | InputModel::Overlapped {
                    cancel: CancelRace::Prompt,
                } => {}
                InputModel::Overlapped {
                    cancel: CancelRace::CompletesInFull,
                } => {
                    Self::transfer(&mut world.lock(), unit, bytes, &mut written, true);
                    world.notify();
                }
                InputModel::Overlapped {
                    cancel: CancelRace::Late(delay),
                } => {
                    let len = bytes.len();
                    let taken = written;
                    std::thread::sleep(delay.min(INPUT_CLOSE_BOUND));
                    if delay > INPUT_CLOSE_BOUND {
                        let mut state = world.lock();
                        let t = term(&mut state, unit);
                        t.input_fault = Some(len);
                        t.pending_inputs += 1;
                        if open(&t.state) {
                            t.state = TerminalState::InputFaulted { len };
                        }
                        drop(state);
                        world.notify();
                        self.inst
                            .trace
                            .emit(&self.tag, None, Stage::InputUnsettled { len });
                        let (world, rest) = (world.clone(), delay - INPUT_CLOSE_BOUND);
                        let _ = std::thread::Builder::new()
                            .name(format!("fake-input-completion-{unit}"))
                            .spawn(move || {
                                std::thread::sleep(rest);
                                let mut state = world.lock();
                                let position = output_position(&mut state, unit);
                                let t = term(&mut state, unit);
                                t.pending_inputs -= 1;
                                t.settled.push_back((
                                    position,
                                    Settled::Input {
                                        written: taken,
                                        len,
                                    },
                                ));
                                drop(state);
                                world.notify();
                            });
                        return Err(PlatformError::InputUnsettled { len });
                    }
                }
            }
        }
        if written > 0 {
            self.inst
                .trace
                .emit(&self.tag, None, Stage::InputWritten { bytes: written });
        }
        if written < bytes.len() {
            self.inst.trace.emit(
                &self.tag,
                None,
                Stage::InputWaited {
                    pending: bytes.len() - written,
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                },
            );
        }
        if closing && written == 0 {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
        Ok(written)
    }
}

/// `ProcessTree::signal(Hangup)` on a PTY tree under the pseudoconsole model queues the close
/// sequence with a 3 s grace (1.6); the Unix model sends SIGHUP like any other signal.
pub(crate) fn queue_close(inst: &Arc<Instance>, unit: UnitId, tag: &str) {
    let (inst, tag) = (inst.clone(), tag.to_owned());
    let _ = std::thread::Builder::new()
        .name(format!("fake-pty-hangup-{unit}"))
        .spawn(move || {
            let _ = close(&inst, unit, &tag, crate::api::process::WINDOWS_HANGUP_GRACE);
        });
}
