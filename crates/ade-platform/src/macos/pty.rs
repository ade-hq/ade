//! macOS PTYs: a nonblocking master, a reader and a control thread per terminal.
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::kqueue::cloexec;
use super::process::{Host, ProcessHandle, StopStatus, StopTree, Tree};
use crate::unix::process::{self as unix, Inbox, Mailbox, cvt, poll, poll_fd};
use crate::unix::pty;
use crate::{
    CLOSE_EXTRA, Delivery, LaunchSpec, NativeContext, OutputEnd, PlatformError, PtyChild,
    PtyControl, PtyInput, PtyOutput, PtySize, PtySystem, RESIZE_BOUND, SPAWN_BOUND, Settled,
    Signal, Stage, StopReport, TerminalState,
};

const DRAIN_BOUND: Duration = Duration::from_secs(1);

pub(crate) fn pty_system(ctx: &Arc<NativeContext>) -> Result<Arc<dyn PtySystem>, PlatformError> {
    Ok(Arc::new(MacPty(Host::new(ctx))))
}

struct MacPty(Host);

impl PtySystem for MacPty {
    fn has_cgroup_containment(&self) -> bool {
        // Control 3.3: every PTY is its own session, and the start-up test of the audit token
        // decides whether peers can be named.
        super::ipc::audit_token_works()
    }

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
            .spawn(move || {
                match open_terminal(&host, &spec, size, output) {
                    Ok((child, work, gate)) => {
                        let abandoned = if let Err(mpsc::SendError(Ok((child, gate)))) =
                            tx.send(Ok((child, gate)))
                        {
                            // Keep the unpublished reader gated while the stop runs.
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

fn open_pair() -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes the two descriptors into live slots. Null leaves the slave's
    // default termios and size in place and asks for no device name.
    cvt(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    })?;
    // SAFETY: openpty returned two newly owned descriptors.
    let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    cloexec(&master)?;
    cloexec(&slave)?;

    Ok((master, slave))
}

type Startup = (PtyChild, ControlThread, mpsc::Sender<OutputGate>);

fn open_terminal(
    host: &Host,
    spec: &LaunchSpec,
    size: PtySize,
    output: Arc<dyn PtyOutput>,
) -> Result<Startup, PlatformError> {
    host.trace.emit(&spec.tag, None, Stage::SpawnBegin);
    let mut command = unix::command(spec)?;
    let (master, slave) = open_pair().map_err(|e| PlatformError::io("open PTY", e))?;
    pty::set_nonblocking(master.as_fd())
        .map_err(|e| PlatformError::io("set PTY nonblocking", e))?;
    pty::resize(master.as_fd(), size).map_err(|e| PlatformError::io("set initial PTY size", e))?;
    let tty = slave
        .metadata()
        .map_err(|e| PlatformError::io("identify PTY slave", e))?
        .rdev();
    let duplicate = || {
        slave
            .try_clone()
            .map_err(|e| PlatformError::io("duplicate PTY slave", e))
    };
    command
        .stdin(Stdio::from(duplicate()?))
        .stdout(Stdio::from(duplicate()?))
        .stderr(Stdio::from(slave));
    host.trace.emit(&spec.tag, None, Stage::PtyCreated);

    let (commands, inbox) =
        unix::mailbox().map_err(|e| PlatformError::io("create PTY control mailbox", e))?;
    let (reader_tx, reader_rx) =
        unix::mailbox().map_err(|e| PlatformError::io("create PTY reader mailbox", e))?;
    let (input_close, cancel_input) =
        unix::cancellation().map_err(|e| PlatformError::io("create PTY input wake pipe", e))?;
    let (gate, published) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let master = Arc::new(master);
    let (tree, _) = host.spawn(spec, command, Some(tty))?;
    let sink = Arc::new(Mutex::new(Some(output)));
    let reader = Reader {
        tree: tree.clone(),
        master: master.clone(),
        sink: sink.clone(),
        inbox: reader_rx,
    };
    let join = match thread::Builder::new()
        .name("ade-pty-reader".into())
        .spawn(move || {
            match published.recv() {
                Ok(OutputGate::Publish) => reader.run(),
                Ok(OutputGate::Abandoned) => {
                    let Reader {
                        tree, master, sink, ..
                    } = reader;
                    drop(master);
                    Reader::end(&tree, &sink, OutputEnd::Abandoned, 0);
                }
                Err(_) => {}
            }
            let _ = done.send(());
        }) {
        Ok(join) => join,
        Err(error) => {
            let _ = tree.stop(Signal::Kill, Duration::ZERO);
            tree.finish_reaping();
            return Err(PlatformError::io("start PTY reader thread", error));
        }
    };
    tree.emit(Stage::ReaderStarted);
    let shared = Arc::new(Shared {
        tree: tree.clone(),
        terminal: Mutex::new(Terminal {
            state: TerminalState::Open,
            size,
            master: Some(master.clone()),
            cancel_input: Some(cancel_input),
        }),
        sink,
        stopped: StopStatus::default(),
    });
    let control = Arc::new(Control {
        shared: shared.clone(),
        commands: Mutex::new(Some(commands)),
    });
    let child = PtyChild {
        control: Box::new(ControlHandle(control.clone())),
        input: Box::new(Input {
            shared: shared.clone(),
            close: input_close,
        }),
        tree: Box::new(ProcessHandle {
            tree: tree.clone(),
            stop: control,
        }),
    };
    let work = ControlThread {
        tree,
        master,
        shared,
        inbox,
        reader: reader_tx,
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
    master: Arc<File>,
    sink: Sink,
    inbox: Inbox<ReaderCommand>,
}

impl Reader {
    fn run(&self) {
        let mut first = true;
        let mut dropped = 0u64;
        let mut bytes = [0; 16 * 1024];
        let end = 'read: loop {
            self.inbox.clear_wake();
            loop {
                match self.inbox.rx.try_recv() {
                    Ok(ReaderCommand::Settled(result)) => {
                        if let Some(sink) = &*self.sink.lock().unwrap() {
                            sink.settled(result);
                        }
                    }
                    Ok(ReaderCommand::End) | Err(mpsc::TryRecvError::Disconnected) => {
                        break 'read OutputEnd::Eof;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let mut events = [
                poll_fd(self.master.as_raw_fd(), libc::POLLIN),
                poll_fd(self.inbox.fd(), libc::POLLIN),
            ];
            if let Err(error) = poll(&mut events, None) {
                break OutputEnd::Failed(PlatformError::io("poll PTY output", error));
            }
            if events[1].revents != 0 {
                continue;
            }
            match (&*self.master).read(&mut bytes) {
                Ok(0) => break OutputEnd::Eof,
                Ok(n) => {
                    let chunk = &bytes[..n];
                    if first {
                        first = false;
                        self.tree.emit(Stage::FirstOutput {
                            bytes: n,
                            newlines: chunk.iter().filter(|&&byte| byte == b'\n').count(),
                        });
                    }
                    if let Some(sink) = &*self.sink.lock().unwrap() {
                        sink.bytes(chunk);
                    } else {
                        dropped = dropped.saturating_add(n as u64);
                    }
                }
                Err(error) if error.raw_os_error() == Some(libc::EIO) => break OutputEnd::Eof,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => break OutputEnd::Failed(PlatformError::io("read PTY output", error)),
            }
        };
        Self::end(&self.tree, &self.sink, end, dropped);
    }

    fn end(tree: &Tree, sink: &Sink, end: OutputEnd, dropped: u64) {
        let error = match &end {
            OutputEnd::Failed(error) => Some(error.code()),
            _ => None,
        };
        if let Some(sink) = sink.lock().unwrap().take() {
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
    master: Option<Arc<File>>,
    cancel_input: Option<OwnedFd>,
}

struct Shared {
    tree: Arc<Tree>,
    terminal: Mutex<Terminal>,
    sink: Sink,
    stopped: StopStatus,
}

struct Input {
    shared: Arc<Shared>,
    close: OwnedFd,
}

impl PtyInput for Input {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        let master =
            self.shared
                .terminal
                .lock()
                .unwrap()
                .master
                .clone()
                .ok_or(PlatformError::Closed {
                    what: "terminal input",
                })?;
        let started = Instant::now();
        let result = pty::write(&*master, self.close.as_fd(), bytes, wait);
        let written = result.as_ref().copied().unwrap_or(0);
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
        }
        result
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
        let state = self.state.lock().unwrap();
        let (mut state, _) = self
            .finished
            .wait_timeout_while(state, RESIZE_BOUND, |state| {
                matches!(state, ResizeState::Pending)
            })
            .unwrap();
        match std::mem::replace(&mut *state, ResizeState::TimedOut) {
            ResizeState::Finished(result) => result,
            _ => Err(PlatformError::Timeout {
                what: "resize PTY",
                after: RESIZE_BOUND,
            }),
        }
    }

    fn timed_out(&self) -> bool {
        matches!(*self.state.lock().unwrap(), ResizeState::TimedOut)
    }

    fn complete(
        &self,
        result: Result<(), PlatformError>,
        reader: &Mailbox<ReaderCommand>,
        tree: &Tree,
    ) {
        let ok = result.is_ok();
        let mut state = self.state.lock().unwrap();
        if matches!(*state, ResizeState::TimedOut) {
            let _ = reader.send(ReaderCommand::Settled(Settled::Resize {
                size: self.size,
                applied: ok,
            }));
            tree.emit(Stage::ResizeSettled { applied: ok });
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
    /// Gone with the close, its last command, so that a closed terminal whose tree the core keeps
    /// holds no descriptor (platform.md 1.5.1).
    commands: Mutex<Option<Mailbox<ControlCommand>>>,
}

impl Control {
    fn request_close(&self, grace: Duration) {
        self.shared.stopped.request(|| {
            let mut terminal = self.shared.terminal.lock().unwrap();
            terminal.state = TerminalState::Closing;
            terminal.master.take();
            terminal.cancel_input.take();
            let commands = self.commands.lock().unwrap().take();
            if commands.is_none_or(|commands| commands.send(ControlCommand::Close(grace)).is_err())
            {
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
            let mut terminal = self.shared.terminal.lock().unwrap();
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
        let resize = Arc::new(Resize::new(size));
        {
            let terminal = self.0.shared.terminal.lock().unwrap();
            if terminal.state != TerminalState::Open {
                return Err(PlatformError::Closed { what: "terminal" });
            }
            let commands = self.0.commands.lock().unwrap();
            let sent = commands.as_ref().is_some_and(|commands| {
                commands
                    .send(ControlCommand::Resize(resize.clone()))
                    .is_ok()
            });
            if !sent {
                return Err(PlatformError::Closed {
                    what: "PTY control thread",
                });
            }
        }
        resize.wait()
    }

    fn size(&self) -> PtySize {
        self.0.shared.terminal.lock().unwrap().size
    }

    fn foreground_session(&self) -> Option<crate::ForegroundSession> {
        self.0.shared.tree.foreground_session()
    }

    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
        let terminal = self.0.shared.terminal.lock().unwrap();
        if terminal.state != TerminalState::Open {
            return Err(PlatformError::Closed { what: "terminal" });
        }
        self.0.shared.tree.interrupt_foreground()?;
        Ok(Delivery::Sent)
    }

    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        self.0.close(grace)
    }

    fn detach_output(&self) {
        let mut sink = self.0.shared.sink.lock().unwrap();
        if sink.take().is_some() {
            self.0.shared.tree.emit(Stage::OutputDetached);
        }
    }

    fn state(&self) -> TerminalState {
        self.0.shared.terminal.lock().unwrap().state
    }
}

struct ControlThread {
    tree: Arc<Tree>,
    master: Arc<File>,
    shared: Arc<Shared>,
    inbox: Inbox<ControlCommand>,
    reader: Mailbox<ReaderCommand>,
    reader_done: mpsc::Receiver<()>,
    reader_join: JoinHandle<()>,
}

impl ControlThread {
    fn run(self, abandoned: Option<mpsc::Sender<OutputGate>>) {
        let mut pending = VecDeque::new();
        let grace = loop {
            self.inbox.clear_wake();
            pending.extend(self.inbox.rx.try_iter());
            match pending.pop_front() {
                Some(ControlCommand::Resize(request)) => {
                    let superseded = request.timed_out()
                        && pending
                            .iter()
                            .any(|cmd| matches!(cmd, ControlCommand::Resize(_)));
                    self.resize(&request, superseded);
                }
                Some(ControlCommand::Close(grace)) => break grace,
                None => {
                    if self.tree.wait_activity(self.inbox.fd(), None).is_err() {
                        break Duration::ZERO;
                    }
                }
            }
        };

        let Self {
            tree,
            master,
            shared,
            reader,
            reader_done,
            reader_join,
            ..
        } = self;
        {
            let mut terminal = shared.terminal.lock().unwrap();
            terminal.master.take();
            terminal.cancel_input.take();
            if terminal.state == TerminalState::Open {
                terminal.state = TerminalState::Closing;
            }
        }
        tree.emit(Stage::CloseBegin);
        let report = tree.stop(Signal::Hangup, grace);
        if let Some(gate) = abandoned {
            drop(master);
            let _ = gate.send(OutputGate::Abandoned);
            let _ = reader_join.join();
        } else {
            if reader_done.recv_timeout(DRAIN_BOUND).is_err() {
                let _ = reader.send(ReaderCommand::End);
            }
            let _ = reader_join.join();
            drop(master);
        }
        shared.terminal.lock().unwrap().state = TerminalState::Closed;
        tree.emit(Stage::CloseEnd { ok: report.is_ok() });
        shared.stopped.finish(report);
        tree.finish_reaping();
    }

    fn resize(&self, request: &Resize, superseded: bool) {
        let open = self.shared.terminal.lock().unwrap().state == TerminalState::Open;
        let result = if superseded || !open {
            Err(PlatformError::Closed {
                what: "resize request",
            })
        } else {
            self.tree.emit(Stage::ResizeBegin(request.size));
            let result = pty::resize(self.master.as_fd(), request.size)
                .map_err(|e| PlatformError::io("resize PTY", e));
            if result.is_ok() {
                self.shared.terminal.lock().unwrap().size = request.size;
            }
            self.tree.emit(Stage::ResizeEnd { ok: result.is_ok() });
            result
        };
        request.complete(result, &self.reader, &self.tree);
    }
}
