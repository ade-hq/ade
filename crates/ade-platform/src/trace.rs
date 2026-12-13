//! Stage trace (contract 1.7). Events carry no output content, argument values or environment
//! values. The file sink never blocks the caller: a bounded queue and one writer thread.

use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::types::{ExitStatus, PtySize};

pub trait TraceSink: Send + Sync {
    /// Must not block and must not do I/O on the caller's thread.
    fn event(&self, event: &TraceEvent);
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TraceEvent {
    /// Since Platform was built.
    pub at: Duration,
    pub tag: String,
    pub pid: Option<u32>,
    pub stage: Stage,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Stage {
    SpawnBegin,
    PtyCreated,
    ProcessCreated,
    Contained,
    ReaderStarted,
    FirstOutput {
        bytes: usize,
        newlines: usize,
    },
    InputWritten {
        bytes: usize,
    },
    InputWaited {
        pending: usize,
        waited_ms: u64,
    },
    InputUnsettled {
        len: usize,
    },
    InputSettled {
        written: usize,
        len: usize,
    },
    ResizeBegin(PtySize),
    ResizeEnd {
        ok: bool,
    },
    ResizeSettled {
        applied: bool,
    },
    CloseBegin,
    Hangup,
    Kill,
    CloseEnd {
        ok: bool,
    },
    SpawnAbandoned,
    Exit(ExitStatus),
    ReaderClosed {
        error: Option<&'static str>,
    },
    /// `detach_output` returned; later output of that spawn is dropped and counted here when the
    /// reader ends.
    OutputDetached,
    DroppedAfterDetach {
        bytes: u64,
    },
    /// Events lost because the file writer's queue was full.
    Dropped {
        events: u64,
    },
    /// The core's own markers in the same file, such as "query_seen" or "reply_written".
    Core(&'static str),
    ControlAvailability {
        cause: Option<&'static str>,
    },
    ControlApproval {
        op: String,
        reasons: Vec<String>,
        decision: String,
    },
    ControlRefused {
        role: Option<String>,
        op: String,
        reason: String,
    },
    RoleReapKept {
        task_id: String,
        role_id: Option<String>,
        reason: String,
    },
}

impl Stage {
    /// The stage's snake_case name and its fields, for the file's JSON lines.
    fn json_parts(&self) -> (&'static str, Map<String, Value>) {
        let mut fields = Map::new();
        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        let name = match self {
            Stage::SpawnBegin => "spawn_begin",
            Stage::PtyCreated => "pty_created",
            Stage::ProcessCreated => "process_created",
            Stage::Contained => "contained",
            Stage::ReaderStarted => "reader_started",
            Stage::FirstOutput { bytes, newlines } => {
                put("bytes", json!(bytes));
                put("newlines", json!(newlines));
                "first_output"
            }
            Stage::InputWritten { bytes } => {
                put("bytes", json!(bytes));
                "input_written"
            }
            Stage::InputWaited { pending, waited_ms } => {
                put("pending", json!(pending));
                put("waited_ms", json!(waited_ms));
                "input_waited"
            }
            Stage::InputUnsettled { len } => {
                put("len", json!(len));
                "input_unsettled"
            }
            Stage::InputSettled { written, len } => {
                put("written", json!(written));
                put("len", json!(len));
                "input_settled"
            }
            Stage::ResizeBegin(size) => {
                put("cols", json!(size.cols()));
                put("rows", json!(size.rows()));
                "resize_begin"
            }
            Stage::ResizeEnd { ok } => {
                put("ok", json!(ok));
                "resize_end"
            }
            Stage::ResizeSettled { applied } => {
                put("applied", json!(applied));
                "resize_settled"
            }
            Stage::CloseBegin => "close_begin",
            Stage::Hangup => "hangup",
            Stage::Kill => "kill",
            Stage::CloseEnd { ok } => {
                put("ok", json!(ok));
                "close_end"
            }
            Stage::SpawnAbandoned => "spawn_abandoned",
            Stage::Exit(status) => {
                put(
                    "status",
                    serde_json::to_value(status).unwrap_or(Value::Null),
                );
                "exit"
            }
            Stage::ReaderClosed { error } => {
                put("error", json!(error));
                "reader_closed"
            }
            Stage::OutputDetached => "output_detached",
            Stage::DroppedAfterDetach { bytes } => {
                put("bytes", json!(bytes));
                "dropped_after_detach"
            }
            Stage::Dropped { events } => {
                put("events", json!(events));
                "dropped"
            }
            Stage::ControlAvailability { cause } => {
                put("available", json!(cause.is_none()));
                if let Some(cause) = cause {
                    put("cause", json!(cause));
                }
                "control.availability"
            }
            Stage::ControlApproval {
                op,
                reasons,
                decision,
            } => {
                put("op", json!(op));
                put("reasons", json!(reasons));
                put("decision", json!(decision));
                "control.approval"
            }
            Stage::ControlRefused { role, op, reason } => {
                put("role", json!(role));
                put("op", json!(op));
                put("reason", json!(reason));
                "control.refused"
            }
            Stage::RoleReapKept {
                task_id,
                role_id,
                reason,
            } => {
                put("task_id", json!(task_id));
                put("role_id", json!(role_id));
                put("reason", json!(reason));
                "role.reap.kept"
            }
            Stage::Core(marker) => {
                put("marker", json!(marker));
                "core"
            }
        };
        (name, fields)
    }

    /// Stages after which the file writer flushes at once (1.7): spawn begin, exit, close end,
    /// abandoned spawns, and every error.
    fn is_urgent(&self) -> bool {
        matches!(
            self,
            Stage::SpawnBegin
                | Stage::Exit(_)
                | Stage::CloseEnd { .. }
                | Stage::SpawnAbandoned
                | Stage::InputUnsettled { .. }
                | Stage::ResizeEnd { ok: false }
                | Stage::ReaderClosed { error: Some(_) }
        )
    }
}

impl TraceEvent {
    /// One JSON object without a newline with the keys `at_us`, `tag`, `pid`, `stage` and the
    /// stage's own fields. Key order is not part of the format.
    pub fn to_json_line(&self) -> String {
        let (name, fields) = self.stage.json_parts();
        let mut line = Map::new();
        line.insert(
            "at_us".into(),
            json!(u64::try_from(self.at.as_micros()).unwrap_or(u64::MAX)),
        );
        line.insert("tag".into(), json!(self.tag));
        line.insert("pid".into(), json!(self.pid));
        line.insert("stage".into(), json!(name));
        line.extend(fields);
        Value::Object(line).to_string()
    }
}

/// Fans out to the sinks.
pub struct Trace {
    started: Instant,
    sinks: Vec<Arc<dyn TraceSink>>,
    file: Option<FileSink>,
}

impl Trace {
    pub(crate) fn new(sinks: Vec<Arc<dyn TraceSink>>, file: Option<FileSink>) -> Self {
        Trace {
            started: Instant::now(),
            sinks,
            file,
        }
    }

    pub fn emit(&self, tag: &str, pid: Option<u32>, stage: Stage) {
        let event = TraceEvent {
            at: self.started.elapsed(),
            tag: tag.to_owned(),
            pid,
            stage,
        };
        if let Some(file) = &self.file {
            file.push(&event);
        }
        for sink in &self.sinks {
            sink.event(&event);
        }
    }

    /// How many `flush` calls wait on the file sink now (the fakes' `trace_flushes_waiting`).
    pub(crate) fn flushes_waiting(&self) -> usize {
        self.file.as_ref().map_or(0, FileSink::flushes_waiting)
    }

    /// Blocking up to `timeout`, until every event emitted before the call is either written and
    /// flushed to the OS or counted as dropped. Never fails; the mark says how far it got.
    pub fn flush(&self, timeout: Duration) -> TraceMark {
        match &self.file {
            Some(file) => file.flush(timeout),
            None => TraceMark {
                target: 0,
                written: 0,
                dropped: 0,
                complete: true,
                writer_error: None,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TraceMark {
    /// Events the file sink received before the call.
    pub target: u64,
    /// Of those: written and flushed to the OS, and dropped because the queue was full.
    pub written: u64,
    pub dropped: u64,
    /// written + dropped == target: the file holds every surviving event up to the call.
    pub complete: bool,
    /// The writer's last I/O failure, as the operation's name ("write", "flush"); never a path's contents.
    pub writer_error: Option<&'static str>,
}

/// The file sink's queue bound (1.7).
pub const TRACE_QUEUE: usize = 8192;
/// The longest the writer waits before flushing what it has (1.7).
pub const TRACE_FLUSH_EVERY: Duration = Duration::from_millis(100);

#[derive(Default)]
struct FileState {
    /// Queued events with their sequence numbers: 1 for the first event received, and so on.
    queue: VecDeque<(u64, TraceEvent)>,
    /// Events received: also the sequence number of the newest.
    received: u64,
    dropped: u64,
    dropped_unreported: u64,
    /// Every event up to this sequence number is settled: written, dropped or failed.
    settled: u64,
    written: u64,
    /// The `flush` calls waiting, each counting the events up to its own target that were written.
    waiters: Vec<Waiter>,
    next_waiter: u64,
    wake_now: bool,
    error: Option<&'static str>,
    shutdown: bool,
}

/// One waiting `flush`: how many events with sequence numbers up to `target` were written. A
/// failed one never counts, whatever is written after it.
struct Waiter {
    id: u64,
    target: u64,
    written: u64,
}

struct FileShared {
    state: Mutex<FileState>,
    wake: Condvar,
    settled: Condvar,
    started: Instant,
}

impl FileShared {
    fn lock(&self) -> MutexGuard<'_, FileState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The `ADE_PLATFORM_TRACE` file sink: a bounded queue and one writer thread.
pub(crate) struct FileSink {
    shared: Arc<FileShared>,
}

impl FileSink {
    pub(crate) fn open(path: &Path) -> std::io::Result<FileSink> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        Self::with_writer(Box::new(file))
    }

    pub(crate) fn with_writer(out: Box<dyn Write + Send>) -> std::io::Result<FileSink> {
        let shared = Arc::new(FileShared {
            state: Mutex::new(FileState::default()),
            wake: Condvar::new(),
            settled: Condvar::new(),
            started: Instant::now(),
        });
        let writer_shared = shared.clone();
        std::thread::Builder::new()
            .name("ade-trace-writer".into())
            .spawn(move || write_loop(&writer_shared, out))?;
        Ok(FileSink { shared })
    }

    /// How many `flush` calls are waiting on this sink (the fakes' `TraceWatch`).
    pub(crate) fn flushes_waiting(&self) -> usize {
        self.shared.lock().waiters.len()
    }

    fn push(&self, event: &TraceEvent) {
        let mut state = self.shared.lock();
        state.received += 1;
        let seq = state.received;
        if state.queue.len() >= TRACE_QUEUE {
            state.dropped += 1;
            state.dropped_unreported += 1;
        } else {
            state.queue.push_back((seq, event.clone()));
        }
        if event.stage.is_urgent() {
            state.wake_now = true;
            self.shared.wake.notify_one();
        }
    }

    fn flush(&self, timeout: Duration) -> TraceMark {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        let target = state.received;
        let dropped = state.dropped;
        let id = state.next_waiter;
        state.next_waiter += 1;
        // Every event written so far has a sequence number up to `target`.
        let written = state.written;
        state.waiters.push(Waiter {
            id,
            target,
            written,
        });
        state.wake_now = true;
        self.shared.wake.notify_one();
        loop {
            let now = Instant::now();
            if state.settled >= target || now >= deadline {
                break;
            }
            state = self
                .shared
                .settled
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        let written = match state.waiters.iter().position(|w| w.id == id) {
            Some(index) => state.waiters.swap_remove(index).written,
            None => 0,
        };
        TraceMark {
            target,
            written,
            dropped,
            // A failed event is neither written nor dropped, so it keeps the mark incomplete.
            complete: written + dropped == target,
            writer_error: state.error,
        }
    }
}

impl Drop for FileSink {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.shutdown = true;
        self.shared.wake.notify_one();
    }
}

/// Writes all of `buf`; on failure, also how many bytes the OS took before it.
fn write_batch(out: &mut dyn Write, buf: &[u8]) -> Result<(), (&'static str, usize)> {
    let mut done = 0;
    while done < buf.len() {
        match out.write(&buf[done..]) {
            Ok(0) => return Err(("write", done)),
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(("write", done)),
        }
    }
    out.flush().map_err(|_| ("flush", done))
}

fn write_loop(shared: &FileShared, mut out: Box<dyn Write + Send>) {
    // A failed write may have left part of a line in the file; the next batch then starts on a new
    // line, so the torn line never swallows the next event.
    let mut torn = false;
    let mut state = shared.lock();
    loop {
        let deadline = Instant::now() + TRACE_FLUSH_EVERY;
        while !(state.wake_now || state.shutdown) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            state = shared
                .wake
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        state.wake_now = false;
        let shutdown = state.shutdown;
        let batch = std::mem::take(&mut state.queue);
        // Everything received so far is in this batch or was dropped before it.
        let upto = state.received;
        let dropped = std::mem::take(&mut state.dropped_unreported);
        drop(state);

        let mut buf = Vec::new();
        if torn {
            buf.push(b'\n');
        }
        for (_, event) in &batch {
            buf.extend_from_slice(event.to_json_line().as_bytes());
            buf.push(b'\n');
        }
        if dropped > 0 {
            let line = TraceEvent {
                at: shared.started.elapsed(),
                tag: String::new(),
                pid: None,
                stage: Stage::Dropped { events: dropped },
            };
            buf.extend_from_slice(line.to_json_line().as_bytes());
            buf.push(b'\n');
        }
        let result = if buf.is_empty() {
            Ok(())
        } else {
            write_batch(out.as_mut(), &buf)
        };
        torn = matches!(result, Err((_, done)) if done > 0 && buf[done - 1] != b'\n');

        state = shared.lock();
        let count = batch.len() as u64;
        match result {
            Ok(()) => {
                state.written += count;
                for waiter in &mut state.waiters {
                    waiter.written += batch
                        .iter()
                        .filter(|(seq, _)| *seq <= waiter.target)
                        .count() as u64;
                }
            }
            Err((op, _)) => {
                state.error = Some(op);
                // The `Dropped` line did not reach the file: the next batch reports these again.
                state.dropped_unreported += dropped;
            }
        }
        state.settled = upto;
        shared.settled.notify_all();
        if shutdown && state.queue.is_empty() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A writer that blocks until the test releases it, then records what it got.
    struct Gate {
        open: mpsc::Receiver<()>,
        lines: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Gate {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.lines.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let _ = self.open.recv();
            Ok(())
        }
    }

    #[test]
    fn event_lines_carry_no_values() {
        let event = TraceEvent {
            at: Duration::from_micros(1500),
            tag: "term_1:2".into(),
            pid: Some(7),
            stage: Stage::Exit(ExitStatus::UnixCode { code: 3 }),
        };
        let line = event.to_json_line();
        assert!(!line.contains('\n'), "{line}");
        // JSON objects are unordered; compare the parsed value.
        assert_eq!(
            serde_json::from_str::<Value>(&line).expect("one JSON object"),
            json!({
                "at_us": 1500,
                "tag": "term_1:2",
                "pid": 7,
                "stage": "exit",
                "status": {"kind": "unix_code", "code": 3}
            })
        );
    }

    #[test]
    fn flush_without_file_is_complete() {
        let trace = Trace::new(Vec::new(), None);
        trace.emit("t", None, Stage::SpawnBegin);
        let mark = trace.flush(Duration::from_millis(10));
        assert!(mark.complete);
        assert_eq!(mark.target, 0);
    }

    #[test]
    fn stalled_writer_drops_and_flush_reports_it() {
        let (release, open) = mpsc::channel();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = FileSink::with_writer(Box::new(Gate {
            open,
            lines: lines.clone(),
        }))
        .unwrap();
        let trace = Trace::new(Vec::new(), Some(sink));
        trace.emit("t", None, Stage::SpawnBegin);
        // The writer now blocks in its flush; fill the queue past its bound.
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        for _ in 0..TRACE_QUEUE + 10 {
            trace.emit("t", None, Stage::InputWritten { bytes: 1 });
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "emit never blocks"
        );
        let mark = trace.flush(Duration::from_millis(200));
        assert!(!mark.complete);
        assert_eq!(mark.target, TRACE_QUEUE as u64 + 11);
        assert!(mark.dropped >= 10);
        for _ in 0..16 {
            let _ = release.send(());
        }
        drop(release);
        let mark = trace.flush(Duration::from_secs(5));
        assert!(mark.complete, "{mark:?}");
        assert_eq!(mark.written + mark.dropped, mark.target);
        let text = String::from_utf8(lines.lock().unwrap().clone()).unwrap();
        assert!(text.lines().any(|l| l.contains(r#""stage":"dropped""#)));
        assert!(
            text.lines()
                .all(|l| serde_json::from_str::<Value>(l).is_ok())
        );
    }
}
