//! Windows PTYs (contract 1.4): a pseudoconsole whose ADE ends are overlapped named pipes, with a
//! reader, a control thread and a short-lived closer thread per terminal.

use std::collections::VecDeque;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_OPERATION_ABORTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResultEx, OVERLAPPED};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

use super::conpty::ConPty;
use super::job::Job;
use super::pipes::{ConsolePipes, console_pipes};
use super::process::{Host, ProcessHandle, StopStatus, StopTree, Tree};
use super::spawn::{self, ChildStdio};
use super::win::{Event, is_code, last_error, millis, raw};
use crate::api::process::{KILL_WAIT, WINDOWS_HANGUP_GRACE};
use crate::{
    CLOSE_EXTRA, Delivery, ExitStatus, INPUT_CLOSE_BOUND, LaunchSpec, NativeContext, OutputEnd,
    PlatformError, PtyChild, PtyControl, PtyInput, PtyOutput, PtySize, PtySystem, RESIZE_BOUND,
    SPAWN_BOUND, Settled, Signal, Stage, StopReport, TerminalState,
};

const DRAIN_BOUND: Duration = Duration::from_secs(1);
/// The most one overlapped write carries; the rest goes in later calls.
const INPUT_CHUNK: usize = 64 * 1024;
const OUTPUT_CHUNK: usize = 16 * 1024;
/// How often an idle control thread looks for the end of the tree.
const IDLE_POLL: Duration = Duration::from_millis(100);
/// How long the output stays quiet after the tree has ended before the pseudoconsole is closed.
/// The pseudoconsole renders on a timer and does not end its output when the child exits, so ADE
/// closes it, and waits this long first so the child's last output is not lost.
const QUIET: Duration = Duration::from_millis(250);

pub(crate) fn pty_system(ctx: &Arc<NativeContext>) -> Result<Arc<dyn PtySystem>, PlatformError> {
    Ok(Arc::new(WinPty(Host::new(ctx)?)))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct WinPty(Host);

impl PtySystem for WinPty {
    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        spec.check()?;
        let spec = spec.clone();
        let host = self.0.clone();
        let (tx, rx) = mpsc::sync_channel(0);
        thread::Builder::new()
            .name("ade-pty-control".into())
            .spawn(move || match open_terminal(&host, &spec, size, output) {
                Ok((child, work, gate)) => {
                    let abandoned = if let Err(mpsc::SendError(Ok((child, gate)))) =
                        tx.send(Ok((child, gate)))
                    {
                        work.tree.emit(Stage::SpawnAbandoned);
                        drop(child);
                        Some(gate)
                    } else {
                        None
                    };
                    work.run(abandoned);
                }
                Err(error) => {
                    let _ = tx.send(Err(error));
                }
            })
            .map_err(|e| PlatformError::io("start PTY control thread", e))?;

        let (child, gate) = rx.recv_timeout(SPAWN_BOUND).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => PlatformError::Timeout {
                what: "spawn PTY",
                after: SPAWN_BOUND,
            },
            mpsc::RecvTimeoutError::Disconnected => PlatformError::Closed {
                what: "PTY control thread",
            },
        })??;
        let _ = gate.send(OutputGate::Publish);
        Ok(child)
    }
}

/// ConPTY takes cells only: pixel sizes are dropped and read back as 0 (1.4.1).
fn cells(size: PtySize) -> PtySize {
    PtySize::new(size.cols(), size.rows(), 0, 0).unwrap_or(size)
}

/// Closes a pseudoconsole on a thread of its own, so a close that waits never blocks the caller.
fn close_detached(console: ConPty, done: impl FnOnce() + Send + 'static) {
    let slot = Arc::new(Mutex::new(Some(console)));
    let theirs = slot.clone();
    let closer = move || {
        if let Some(console) = lock(&theirs).take() {
            console.close();
        }
        done();
    };
    if thread::Builder::new()
        .name("ade-pty-closer".into())
        .spawn(closer)
        .is_err()
        && let Some(console) = lock(&slot).take()
    {
        console.close();
    }
}

/// Closes the pseudoconsole if the spawn fails before the control thread owns it.
struct ConsoleGuard(Option<ConPty>);

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        if let Some(console) = self.0.take() {
            close_detached(console, || {});
        }
    }
}

/// A mailbox whose receiver waits on an event.
struct Mailbox<T> {
    tx: mpsc::Sender<T>,
    wake: Arc<Event>,
}

impl<T> Clone for Mailbox<T> {
    fn clone(&self) -> Self {
        Mailbox {
            tx: self.tx.clone(),
            wake: self.wake.clone(),
        }
    }
}

impl<T> Mailbox<T> {
    fn send(&self, message: T) -> Result<(), ()> {
        self.tx.send(message).map_err(|_| ())?;
        self.wake.set();
        Ok(())
    }
}

struct Inbox<T> {
    rx: mpsc::Receiver<T>,
    wake: Arc<Event>,
}

fn mailbox<T>() -> io::Result<(Mailbox<T>, Inbox<T>)> {
    let wake = Arc::new(Event::new(false)?);
    let (tx, rx) = mpsc::channel();
    Ok((
        Mailbox {
            tx,
            wake: wake.clone(),
        },
        Inbox { rx, wake },
    ))
}

/// A buffer and its `OVERLAPPED` at fixed addresses, with the manual-reset event the OS sets when
/// the operation completes. Neither may move or be freed while an operation is pending.
struct Op {
    buffer: Box<[u8]>,
    overlapped: Box<OVERLAPPED>,
    event: Event,
}

// SAFETY: the raw pointers inside OVERLAPPED are an event handle and OS-private fields; the
// operation they describe belongs to whichever thread holds the Op.
unsafe impl Send for Op {}

impl Op {
    fn new(size: usize) -> io::Result<Op> {
        Ok(Op {
            buffer: vec![0; size].into_boxed_slice(),
            // SAFETY: an all-zero OVERLAPPED is valid.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            event: Event::new(true)?,
        })
    }

    fn reset(&mut self) -> *mut OVERLAPPED {
        // SAFETY: as in `new`.
        *self.overlapped = unsafe { std::mem::zeroed() };
        self.overlapped.hEvent = self.event.raw();
        &mut *self.overlapped
    }

    /// Waits up to `ms` for the operation and reads its result.
    fn outcome(&self, pipe: HANDLE, ms: u32) -> Outcome {
        let mut count = 0u32;
        // SAFETY: the OVERLAPPED of an operation started on `pipe`; its event is manual-reset.
        let ok = unsafe { GetOverlappedResultEx(pipe, &*self.overlapped, &mut count, ms, 0) };
        if ok != 0 {
            return Outcome::Done(count as usize);
        }
        let error = last_error();
        if is_code(&error, WAIT_TIMEOUT) || is_code(&error, ERROR_IO_INCOMPLETE) {
            Outcome::Pending
        } else {
            Outcome::Failed(count as usize, error)
        }
    }
}

enum Outcome {
    Done(usize),
    Failed(usize, io::Error),
    Pending,
}

/// The pipe's other end is gone: for output the end of file, for input a closed terminal.
fn broken(error: &io::Error) -> bool {
    [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED]
        .iter()
        .any(|&code| is_code(error, code))
}

/// When the reader last delivered output.
struct Activity {
    base: Instant,
    last_ms: AtomicU64,
}

impl Activity {
    fn new() -> Self {
        Activity {
            base: Instant::now(),
            last_ms: AtomicU64::new(0),
        }
    }

    fn touch(&self) {
        let now = u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_ms.store(now, Ordering::Relaxed);
    }

    fn quiet_for(&self) -> Duration {
        let last = Duration::from_millis(self.last_ms.load(Ordering::Relaxed));
        self.base.elapsed().saturating_sub(last)
    }
}

type Startup = (PtyChild, ControlThread, mpsc::Sender<OutputGate>);

fn open_terminal(
    host: &Host,
    spec: &LaunchSpec,
    size: PtySize,
    output: Arc<dyn PtyOutput>,
) -> Result<Startup, PlatformError> {
    host.trace.emit(&spec.tag, None, Stage::SpawnBegin);
    let size = cells(size);
    let ConsolePipes {
        ade_input,
        ade_output,
        console_input,
        console_output,
    } = console_pipes(&host.user)
        .map_err(|e| PlatformError::io("create the pseudoconsole pipes", e))?;
    let mut console = ConsoleGuard(Some(
        ConPty::create(size, &console_input, &console_output)
            .map_err(|e| PlatformError::io("create the pseudoconsole", e))?,
    ));
    host.trace.emit(&spec.tag, None, Stage::PtyCreated);
    let job = Job::new().map_err(|e| PlatformError::Containment {
        reason: format!("create the job: {e}"),
    })?;
    let handle = console.0.as_ref().map(ConPty::handle).unwrap_or_default();
    let started = spawn::create(spec, &job, ChildStdio::Console(handle))?;
    // The pseudoconsole holds its own copies; with ours closed, its end shows as a broken pipe.
    drop((console_input, console_output));
    let tree = host.adopt(spec, job, started)?;

    let mailboxes = mailbox().and_then(|commands| Ok((commands, mailbox()?, Event::new(true)?)));
    let ((commands, inbox), (reader_tx, reader_rx), closing) = match mailboxes {
        Ok(made) => made,
        Err(error) => {
            let _ = tree.kill();
            return Err(PlatformError::io("create the PTY mailboxes", error));
        }
    };
    let (gate, published) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let sink: Sink = Arc::new(Mutex::new(Some(output)));
    let activity = Arc::new(Activity::new());
    let reader = Reader {
        tree: tree.clone(),
        pipe: ade_output,
        sink: sink.clone(),
        inbox: reader_rx,
        activity: activity.clone(),
    };
    let join = thread::Builder::new()
        .name("ade-pty-reader".into())
        .spawn(move || {
            match published.recv() {
                Ok(OutputGate::Publish) => reader.run(),
                Ok(OutputGate::Abandoned) => {
                    let Reader {
                        tree, pipe, sink, ..
                    } = reader;
                    drop(pipe);
                    Reader::end(&tree, &sink, OutputEnd::Abandoned, 0);
                }
                Err(_) => {}
            }
            let _ = done.send(());
        });
    let join = match join {
        Ok(join) => join,
        Err(error) => {
            let _ = tree.kill();
            return Err(PlatformError::io("start PTY reader thread", error));
        }
    };
    tree.emit(Stage::ReaderStarted);
    let shared = Arc::new(Shared {
        tree: tree.clone(),
        terminal: Mutex::new(Terminal {
            state: TerminalState::Open,
            size,
            input: Some(Arc::new(ade_input)),
            console_closed: false,
        }),
        sink,
        stopped: StopStatus::default(),
        closing,
        reader: reader_tx,
        activity,
    });
    let control = Arc::new(Control {
        shared: shared.clone(),
        commands,
    });
    let child = PtyChild {
        control: Box::new(ControlHandle(control.clone())),
        input: Box::new(Input {
            shared: shared.clone(),
            op: None,
            unsettled: None,
        }),
        tree: Box::new(ProcessHandle {
            tree: tree.clone(),
            stop: control,
        }),
    };
    let work = ControlThread {
        tree,
        console: console.0.take(),
        shared,
        inbox,
        reader_done: finished,
        reader_join: join,
    };
    Ok((child, work, gate))
}

enum OutputGate {
    Publish,
    Abandoned,
}

enum ReaderCommand {
    Settled(Settled),
    End,
}

type Sink = Arc<Mutex<Option<Arc<dyn PtyOutput>>>>;

struct Reader {
    tree: Arc<Tree>,
    pipe: OwnedHandle,
    sink: Sink,
    inbox: Inbox<ReaderCommand>,
    activity: Arc<Activity>,
}

impl Reader {
    fn run(self) {
        let mut op = match Op::new(OUTPUT_CHUNK) {
            Ok(op) => op,
            Err(error) => {
                let failed = OutputEnd::Failed(PlatformError::io("create the output event", error));
                Self::end(&self.tree, &self.sink, failed, 0);
                return;
            }
        };
        let pipe = raw(&self.pipe);
        let mut first = true;
        let mut dropped = 0u64;
        let mut pending = false;
        let mut deliver = |chunk: &[u8]| {
            if chunk.is_empty() {
                return;
            }
            if first {
                first = false;
                self.tree.emit(Stage::FirstOutput {
                    bytes: chunk.len(),
                    newlines: chunk.iter().filter(|&&byte| byte == b'\n').count(),
                });
            }
            self.activity.touch();
            if let Some(sink) = &*lock(&self.sink) {
                sink.bytes(chunk);
            } else {
                dropped = dropped.saturating_add(chunk.len() as u64);
            }
        };
        let end = 'read: loop {
            if !pending {
                let overlapped = op.reset();
                // SAFETY: the buffer and OVERLAPPED stay in place until the read completes; the
                // reader waits for that, or leaks them, before it returns.
                let ok = unsafe {
                    ReadFile(
                        pipe,
                        op.buffer.as_mut_ptr(),
                        op.buffer.len() as u32,
                        std::ptr::null_mut(),
                        overlapped,
                    )
                };
                if ok == 0 {
                    let error = last_error();
                    if broken(&error) {
                        break OutputEnd::Eof;
                    }
                    if !is_code(&error, ERROR_IO_PENDING) {
                        break OutputEnd::Failed(PlatformError::io("read PTY output", error));
                    }
                }
                pending = true;
            }
            let handles = [op.event.raw(), self.inbox.wake.raw()];
            // SAFETY: two valid event handles.
            unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            loop {
                match self.inbox.rx.try_recv() {
                    Ok(ReaderCommand::Settled(result)) => {
                        if let Some(sink) = &*lock(&self.sink) {
                            sink.settled(result);
                        }
                    }
                    Ok(ReaderCommand::End) | Err(mpsc::TryRecvError::Disconnected) => {
                        // SAFETY: cancels this reader's own read on its own handle.
                        unsafe { CancelIoEx(pipe, &*op.overlapped) };
                        match op.outcome(pipe, millis(DRAIN_BOUND)) {
                            Outcome::Done(n) | Outcome::Failed(n, _) => deliver(&op.buffer[..n]),
                            // The OS may still write into the buffer: it is never freed.
                            Outcome::Pending => std::mem::forget(op),
                        }
                        break 'read OutputEnd::Eof;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if !op.event.is_set() {
                continue;
            }
            match op.outcome(pipe, 0) {
                Outcome::Pending => {}
                Outcome::Done(n) => {
                    pending = false;
                    deliver(&op.buffer[..n]);
                }
                Outcome::Failed(n, error) => {
                    deliver(&op.buffer[..n]);
                    if broken(&error) || is_code(&error, ERROR_OPERATION_ABORTED) {
                        break OutputEnd::Eof;
                    }
                    break OutputEnd::Failed(PlatformError::io("read PTY output", error));
                }
            }
        };
        Self::end(&self.tree, &self.sink, end, dropped);
    }

    fn end(tree: &Tree, sink: &Sink, end: OutputEnd, dropped: u64) {
        let error = match &end {
            OutputEnd::Failed(error) => Some(error.code()),
            _ => None,
        };
        if let Some(sink) = lock(sink).take() {
            sink.closed(end);
        }
        if dropped != 0 {
            tree.emit(Stage::DroppedAfterDetach { bytes: dropped });
        }
        tree.emit(Stage::ReaderClosed { error });
    }
}

struct Terminal {
    state: TerminalState,
    size: PtySize,
    /// ADE's input end; taken when the close sequence begins.
    input: Option<Arc<OwnedHandle>>,
    /// `ClosePseudoConsole` has returned.
    console_closed: bool,
}

struct Shared {
    tree: Arc<Tree>,
    terminal: Mutex<Terminal>,
    sink: Sink,
    stopped: StopStatus,
    /// Set once the close sequence begins; a pending write waits on it too.
    closing: Event,
    reader: Mailbox<ReaderCommand>,
    activity: Arc<Activity>,
}

struct Input {
    shared: Arc<Shared>,
    op: Option<Op>,
    unsettled: Option<usize>,
}

fn input_error(error: io::Error) -> PlatformError {
    if broken(&error) {
        PlatformError::Closed {
            what: "terminal input",
        }
    } else {
        PlatformError::io("write PTY input", error)
    }
}

/// An unsettled write's buffer, handed to the thread that waits for it.
struct Unsettled(*mut Op);

// SAFETY: the Op is leaked and owned by exactly one thread at a time.
unsafe impl Send for Unsettled {}

impl Input {
    /// The write did not settle within the bound (1.4.3): input is over, and a thread of its own
    /// waits for the OS and reports the count through the reader.
    fn unsettled(&mut self, op: Op, pipe: Arc<OwnedHandle>, len: usize) -> PlatformError {
        self.unsettled = Some(len);
        {
            let mut terminal = lock(&self.shared.terminal);
            if terminal.state == TerminalState::Open {
                terminal.state = TerminalState::InputFaulted { len };
            }
        }
        self.shared.tree.emit(Stage::InputUnsettled { len });
        // Leaked first, so a failed thread start can never free what the OS may still write to.
        let leaked = Unsettled(Box::into_raw(Box::new(op)));
        let reader = self.shared.reader.clone();
        let tree = self.shared.tree.clone();
        let _ = thread::Builder::new()
            .name("ade-pty-input-settle".into())
            .spawn(move || {
                let leaked = leaked;
                // SAFETY: this thread alone owns the leaked Op from here on.
                let op = unsafe { &*leaked.0 };
                let written = match op.outcome(raw(&*pipe), INFINITE) {
                    Outcome::Done(n) | Outcome::Failed(n, _) => n,
                    Outcome::Pending => return,
                };
                // SAFETY: the operation has completed, so the OS no longer uses the Op.
                drop(unsafe { Box::from_raw(leaked.0) });
                drop(pipe);
                tree.emit(Stage::InputSettled { written, len });
                let _ = reader.send(ReaderCommand::Settled(Settled::Input { written, len }));
            });
        PlatformError::InputUnsettled { len }
    }
}

impl PtyInput for Input {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        if let Some(len) = self.unsettled {
            return Err(PlatformError::InputUnsettled { len });
        }
        let pipe = lock(&self.shared.terminal)
            .input
            .clone()
            .ok_or(PlatformError::Closed {
                what: "terminal input",
            })?;
        if self.shared.closing.is_set() {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.op.is_none() {
            self.op = Some(
                Op::new(INPUT_CHUNK).map_err(|e| PlatformError::io("create the input event", e))?,
            );
        }
        let Some(op) = self.op.as_mut() else {
            unreachable!("the input buffer was just made");
        };
        let len = bytes.len().min(INPUT_CHUNK);
        op.buffer[..len].copy_from_slice(&bytes[..len]);
        let overlapped = op.reset();
        let started = Instant::now();
        // SAFETY: the Op owns the buffer and OVERLAPPED until the write completes; an unsettled
        // write hands them to a thread that waits for the completion.
        let ok = unsafe {
            WriteFile(
                raw(&*pipe),
                op.buffer.as_ptr(),
                len as u32,
                std::ptr::null_mut(),
                overlapped,
            )
        };
        let mut bound = 0;
        if ok == 0 {
            let error = last_error();
            if !is_code(&error, ERROR_IO_PENDING) {
                return Err(input_error(error));
            }
            let handles = [op.event.raw(), self.shared.closing.raw()];
            // SAFETY: two valid event handles.
            let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis(wait)) };
            if waited != WAIT_OBJECT_0 {
                // SAFETY: cancels this write only.
                unsafe { CancelIoEx(raw(&*pipe), &*op.overlapped) };
                bound = millis(INPUT_CLOSE_BOUND);
            }
        }
        let written = match op.outcome(raw(&*pipe), bound) {
            Outcome::Done(n) => n,
            Outcome::Failed(n, error) if n == 0 && !is_code(&error, ERROR_OPERATION_ABORTED) => {
                return Err(input_error(error));
            }
            Outcome::Failed(n, _) => n,
            Outcome::Pending => {
                let op = self.op.take().unwrap_or_else(|| unreachable!());
                return Err(self.unsettled(op, pipe, len));
            }
        };
        if written < bytes.len() {
            self.shared.tree.emit(Stage::InputWaited {
                pending: bytes.len() - written,
                waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            });
        }
        if written != 0 {
            self.shared
                .tree
                .emit(Stage::InputWritten { bytes: written });
        } else if self.shared.closing.is_set() {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
        Ok(written)
    }
}

struct Resize {
    size: PtySize,
    state: Mutex<ResizeState>,
    finished: Condvar,
}

enum ResizeState {
    Pending,
    TimedOut,
    Finished(Result<(), PlatformError>),
}

impl Resize {
    fn new(size: PtySize) -> Self {
        Self {
            size,
            state: Mutex::new(ResizeState::Pending),
            finished: Condvar::new(),
        }
    }

    fn wait(&self) -> Result<(), PlatformError> {
        let state = lock(&self.state);
        let (mut state, _) = self
            .finished
            .wait_timeout_while(state, RESIZE_BOUND, |state| {
                matches!(state, ResizeState::Pending)
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match std::mem::replace(&mut *state, ResizeState::TimedOut) {
            ResizeState::Finished(result) => result,
            _ => Err(PlatformError::Timeout {
                what: "resize PTY",
                after: RESIZE_BOUND,
            }),
        }
    }

    fn timed_out(&self) -> bool {
        matches!(*lock(&self.state), ResizeState::TimedOut)
    }

    fn complete(&self, result: Result<(), PlatformError>, shared: &Shared) {
        let ok = result.is_ok();
        let mut state = lock(&self.state);
        if matches!(*state, ResizeState::TimedOut) {
            let _ = shared.reader.send(ReaderCommand::Settled(Settled::Resize {
                size: self.size,
                applied: ok,
            }));
            shared.tree.emit(Stage::ResizeSettled { applied: ok });
        } else {
            *state = ResizeState::Finished(result);
            self.finished.notify_one();
        }
    }
}

enum ControlCommand {
    Resize(Arc<Resize>),
    Close(Duration),
}

struct Control {
    shared: Arc<Shared>,
    commands: Mailbox<ControlCommand>,
}

impl Control {
    fn request_close(&self, grace: Duration) {
        self.shared.stopped.request(|| {
            let mut terminal = lock(&self.shared.terminal);
            terminal.state = TerminalState::Closing;
            terminal.input.take();
            self.shared.closing.set();
            if self.commands.send(ControlCommand::Close(grace)).is_err() {
                terminal.state = TerminalState::Closed;
                self.shared.stopped.finish(Err(PlatformError::Closed {
                    what: "PTY control thread",
                }));
            }
        });
    }

    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        self.request_close(grace);
        let result = self
            .shared
            .stopped
            .wait("close PTY", grace.saturating_add(CLOSE_EXTRA));
        if matches!(result, Err(PlatformError::Timeout { .. })) {
            let mut terminal = lock(&self.shared.terminal);
            if terminal.state == TerminalState::Closing {
                terminal.state = TerminalState::Wedged { call: "PTY close" };
            }
        }
        result
    }
}

impl StopTree for Control {
    fn stop(&self, _first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        self.close(grace)
    }

    /// Wire HUP on a PTY tree queues its close and returns at once (1.6).
    fn hangup(&self) -> Result<(), PlatformError> {
        self.request_close(WINDOWS_HANGUP_GRACE);
        Ok(())
    }

    fn drop_tree(&self) {
        self.request_close(Duration::ZERO);
    }
}

struct ControlHandle(Arc<Control>);

impl Drop for ControlHandle {
    fn drop(&mut self) {
        self.0.request_close(Duration::ZERO);
    }
}

impl PtyControl for ControlHandle {
    fn resize(&self, size: PtySize) -> Result<(), PlatformError> {
        let resize = Arc::new(Resize::new(cells(size)));
        {
            let terminal = lock(&self.0.shared.terminal);
            if !matches!(
                terminal.state,
                TerminalState::Open | TerminalState::InputFaulted { .. }
            ) {
                return Err(PlatformError::Closed { what: "terminal" });
            }
            self.0
                .commands
                .send(ControlCommand::Resize(resize.clone()))
                .map_err(|_| PlatformError::Closed {
                    what: "PTY control thread",
                })?;
        }
        resize.wait()
    }

    fn size(&self) -> PtySize {
        lock(&self.0.shared.terminal).size
    }

    /// Windows has no foreground group: the core writes 0x03, which the console turns into
    /// `CTRL_C_EVENT` unless the program reads raw input (1.6).
    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
        let terminal = lock(&self.0.shared.terminal);
        if terminal.state != TerminalState::Open {
            return Err(PlatformError::Closed { what: "terminal" });
        }
        Ok(Delivery::AsInput(0x03))
    }

    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        self.0.close(grace)
    }

    fn detach_output(&self) {
        let mut sink = lock(&self.0.shared.sink);
        if sink.take().is_some() {
            self.0.shared.tree.emit(Stage::OutputDetached);
        }
    }

    fn state(&self) -> TerminalState {
        lock(&self.0.shared.terminal).state
    }
}

struct ControlThread {
    tree: Arc<Tree>,
    console: Option<ConPty>,
    shared: Arc<Shared>,
    inbox: Inbox<ControlCommand>,
    reader_done: mpsc::Receiver<()>,
    reader_join: JoinHandle<()>,
}

impl ControlThread {
    fn run(mut self, abandoned: Option<mpsc::Sender<OutputGate>>) {
        let mut pending = VecDeque::new();
        let mut ended_since = None;
        let grace = loop {
            let mut disconnected = false;
            loop {
                match self.inbox.rx.try_recv() {
                    Ok(command) => pending.push_back(command),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            match pending.pop_front() {
                Some(ControlCommand::Resize(request)) => {
                    let superseded = request.timed_out()
                        && pending
                            .iter()
                            .any(|cmd| matches!(cmd, ControlCommand::Resize(_)));
                    self.resize(&request, superseded);
                }
                Some(ControlCommand::Close(grace)) => break grace,
                None if disconnected => break Duration::ZERO,
                None => {
                    self.natural_end(&mut ended_since);
                    self.inbox.wake.wait(IDLE_POLL);
                }
            }
        };

        {
            let mut terminal = lock(&self.shared.terminal);
            terminal.input.take();
            if matches!(
                terminal.state,
                TerminalState::Open | TerminalState::InputFaulted { .. }
            ) {
                terminal.state = TerminalState::Closing;
            }
        }
        self.shared.closing.set();
        self.tree.emit(Stage::CloseBegin);
        self.tree.emit(Stage::Hangup);
        self.start_closer();
        let report = self.stop_tree(grace);

        let Self {
            tree,
            shared,
            reader_done,
            reader_join,
            ..
        } = self;
        if let Some(gate) = abandoned {
            let _ = gate.send(OutputGate::Abandoned);
        } else if reader_done.recv_timeout(DRAIN_BOUND).is_err() {
            let _ = shared.reader.send(ReaderCommand::End);
        }
        let _ = reader_join.join();
        {
            let mut terminal = lock(&shared.terminal);
            terminal.state = if terminal.console_closed {
                TerminalState::Closed
            } else {
                TerminalState::Wedged {
                    call: "ClosePseudoConsole",
                }
            };
        }
        tree.emit(Stage::CloseEnd { ok: report.is_ok() });
        shared.stopped.finish(report);
    }

    /// Steps 2 and 3 of 1.4.3: grace for the root and the job, then the kill.
    fn stop_tree(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        let mut forced = false;
        if !self.tree.settle(Instant::now() + grace) {
            forced = true;
            self.tree.kill()?;
            self.tree.settle(Instant::now() + KILL_WAIT);
        }
        Ok(StopReport {
            root: self.tree.status().unwrap_or(ExitStatus::Unknown),
            forced,
            unit: self.tree.unit(),
        })
    }

    /// The pseudoconsole keeps its output open after the child exits; once the root has ended,
    /// the job is empty and the output has been quiet for a moment, ADE closes it, and the reader
    /// sees the end of file as on Unix.
    fn natural_end(&mut self, since: &mut Option<Instant>) {
        if self.console.is_none() {
            return;
        }
        if self.tree.status().is_none() || !matches!(self.tree.job.active(), Ok(0)) {
            *since = None;
            return;
        }
        let since = *since.get_or_insert_with(Instant::now);
        if since.elapsed() >= QUIET && self.shared.activity.quiet_for() >= QUIET {
            self.start_closer();
        }
    }

    /// `ClosePseudoConsole` on a thread of its own; the control thread never waits for it.
    fn start_closer(&mut self) {
        let Some(console) = self.console.take() else {
            return;
        };
        let shared = self.shared.clone();
        close_detached(console, move || {
            let mut terminal = lock(&shared.terminal);
            terminal.console_closed = true;
            if terminal.state
                == (TerminalState::Wedged {
                    call: "ClosePseudoConsole",
                })
            {
                terminal.state = TerminalState::Closed;
            }
        });
    }

    fn resize(&self, request: &Resize, superseded: bool) {
        let live = matches!(
            lock(&self.shared.terminal).state,
            TerminalState::Open | TerminalState::InputFaulted { .. }
        );
        let result = match &self.console {
            Some(console) if live && !superseded => {
                self.tree.emit(Stage::ResizeBegin(request.size));
                let result = console
                    .resize(request.size)
                    .map_err(|e| PlatformError::io("resize PTY", e));
                if result.is_ok() {
                    lock(&self.shared.terminal).size = request.size;
                }
                self.tree.emit(Stage::ResizeEnd { ok: result.is_ok() });
                result
            }
            _ => Err(PlatformError::Closed {
                what: "resize request",
            }),
        };
        request.complete(result, &self.shared);
    }
}
