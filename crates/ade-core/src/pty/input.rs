//! Each generation has one writer. Queue capacity counts the item in progress
//! as well as pending items, and emulator replies run between whole items.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use ade_platform::{PlatformError, PtyInput, Stage, Trace};
use serde_json::json;
use tokio::sync::oneshot;

use crate::{
    ipc::error,
    wire::{common::ErrorCode, terminals::State},
};

use super::{Failure, InputCompletion};

type Result = std::result::Result<u32, Failure>;

const NO_PROGRESS: Duration = Duration::from_secs(5);
const SLICE: Duration = Duration::from_millis(100);

pub(super) struct Writer {
    state: Mutex<Queue>,
    ready: Condvar,
    limit: usize,
    last_write: AtomicI64,
}

#[derive(Default)]
struct Queue {
    input: VecDeque<Item>,
    priority: VecDeque<Item>,
    bytes: usize,
    end: Option<Failure>,
    unsettled: bool,
    /// Enter and Tab presses in the tab's input outside a bracketed paste:
    /// each can submit a turn, and Codex queues the next prompt with Tab
    /// (accounts.md 4.4).
    submissions: u64,
    paste: bool,
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

impl Queue {
    /// Count the carriage returns and tabs of `data` that lie outside a
    /// bracketed paste. A pasted line break or tab is text, not a submission.
    fn count_submissions(&mut self, data: &[u8]) {
        let mut rest = data;
        loop {
            let marker = if self.paste { PASTE_END } else { PASTE_START };
            let found = rest
                .windows(marker.len())
                .position(|window| window == marker);
            let scanned = found.map_or(rest, |at| &rest[..at]);
            if !self.paste {
                self.submissions += scanned
                    .iter()
                    .filter(|byte| matches!(**byte, b'\r' | b'\t'))
                    .count() as u64;
            }
            let Some(at) = found else { return };
            self.paste = !self.paste;
            rest = &rest[at + marker.len()..];
        }
    }
}

struct Item {
    data: Vec<u8>,
    response: Option<oneshot::Sender<Result>>,
}

impl Writer {
    pub fn start(
        mut input: Box<dyn PtyInput>,
        limit: usize,
        tag: String,
        trace: Arc<Trace>,
    ) -> Arc<Self> {
        let writer = Arc::new(Self {
            state: Mutex::default(),
            ready: Condvar::new(),
            limit,
            last_write: AtomicI64::new(i64::MIN),
        });
        let worker = writer.clone();
        std::thread::spawn(move || worker.run(input.as_mut(), &tag, trace.as_ref()));
        writer
    }

    pub fn input(&self, data: Vec<u8>) -> std::result::Result<InputCompletion, Failure> {
        let (response, receiver) = oneshot::channel();
        {
            let mut queue = self.state.lock().expect("PTY input poisoned");
            self.reserve(&mut queue, data.len())?;
            queue.count_submissions(&data);
            queue.input.push_back(Item {
                data,
                response: Some(response),
            });
        }
        self.ready.notify_one();
        Ok(receiver)
    }

    pub fn priority(&self, data: Vec<u8>) -> std::result::Result<(), Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        self.reserve(&mut queue, data.len())?;
        queue.priority.push_back(Item {
            data,
            response: None,
        });
        self.ready.notify_one();
        Ok(())
    }

    fn reserve(&self, queue: &mut Queue, len: usize) -> std::result::Result<(), Failure> {
        if let Some(error) = &queue.end {
            return Err(error.clone());
        }
        if queue.bytes + len > self.limit {
            return Err(error(
                ErrorCode::InputBusy,
                "The terminal input queue is full",
                true,
                json!({"queued_bytes": queue.bytes, "limit": self.limit}),
            ));
        }
        queue.bytes += len;
        Ok(())
    }

    pub fn unsettled(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").unsettled
    }

    /// Enter and Tab presses the tab accepted as input so far, outside
    /// bracketed pastes.
    pub fn submissions(&self) -> u64 {
        self.state.lock().expect("PTY input poisoned").submissions
    }

    pub fn last_write(&self) -> Option<i64> {
        let at = self.last_write.load(Ordering::Acquire);
        (at != i64::MIN).then_some(at)
    }

    pub fn stop(&self) {
        self.finish(ended(0), false);
    }

    /// Commit an idle stop only if no input arrived since the caller checked the adapter.
    pub fn stop_if_unchanged(&self, last_write: Option<i64>) -> bool {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.bytes != 0 || queue.unsettled || self.last_write() != last_write {
            return false;
        }
        queue.end = Some(ended(0));
        self.ready.notify_one();
        true
    }

    fn finish(&self, cause: Failure, unsettled: bool) {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        queue.unsettled |= unsettled;
        if queue.end.is_none() {
            queue.end = Some(cause.clone());
        }
        let mut removed = 0;
        for item in queue.input.drain(..) {
            removed += item.data.len();
            if let Some(response) = item.response {
                let _ = response.send(Err(cause.clone()));
            }
        }
        removed += queue
            .priority
            .drain(..)
            .map(|item| item.data.len())
            .sum::<usize>();
        queue.bytes -= removed;
        self.ready.notify_one();
    }

    fn run(&self, input: &mut dyn PtyInput, tag: &str, trace: &Trace) {
        loop {
            let item = {
                let queue = self.state.lock().expect("PTY input poisoned");
                let mut queue = self
                    .ready
                    .wait_while(queue, |queue| {
                        queue.end.is_none() && queue.priority.is_empty() && queue.input.is_empty()
                    })
                    .expect("PTY input poisoned");
                let item = queue
                    .priority
                    .pop_front()
                    .or_else(|| queue.input.pop_front());
                let Some(item) = item else { return };
                item
            };
            let result = write(input, &item.data, &self.last_write);
            if let Err(cause) = &result {
                if cause.details.contains_key("unsettled") {
                    self.finish(
                        error(
                            ErrorCode::PtyIo,
                            "Terminal input did not settle",
                            false,
                            json!({"platform_code": "input_unsettled", "written": 0}),
                        ),
                        true,
                    );
                } else if cause.code == ErrorCode::TerminalNotRunning {
                    self.stop();
                }
            }
            self.state.lock().expect("PTY input poisoned").bytes -= item.data.len();
            if let Some(response) = item.response {
                let _ = response.send(result);
            } else if result.is_ok() {
                trace.emit(tag, None, Stage::Core("reply_written"));
            }
        }
    }
}

fn write(input: &mut dyn PtyInput, data: &[u8], last_write: &AtomicI64) -> Result {
    let mut written = 0;
    let mut deadline = Instant::now() + NO_PROGRESS;
    while written < data.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(error(
                ErrorCode::Timeout,
                "Terminal input timed out",
                true,
                json!({"what": "input", "after_ms": NO_PROGRESS.as_millis(), "written": written}),
            ));
        }
        match input.write(&data[written..], remaining.min(SLICE)) {
            Ok(0) => {}
            Ok(count) => {
                last_write.store(crate::supervisor::now(), Ordering::Release);
                written += count;
                deadline = Instant::now() + NO_PROGRESS;
            }
            Err(PlatformError::Closed { .. }) => return Err(ended(written)),
            Err(PlatformError::InputUnsettled { len }) => {
                return Err(error(
                    ErrorCode::PtyIo,
                    "Terminal input did not settle",
                    false,
                    json!({"platform_code": "input_unsettled", "written": written, "unsettled": len}),
                ));
            }
            Err(cause) => {
                return Err(error(
                    ErrorCode::PtyIo,
                    "Terminal input failed",
                    false,
                    json!({"platform_code": cause.code(), "written": written}),
                ));
            }
        }
    }
    Ok(written as u32)
}

pub(super) fn ended(written: usize) -> Failure {
    error(
        ErrorCode::TerminalNotRunning,
        "The terminal is no longer running",
        false,
        json!({"state": State::Exited, "written": written}),
    )
}
