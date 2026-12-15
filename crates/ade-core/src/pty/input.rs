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
    wait_changed: Arc<tokio::sync::Notify>,
}

#[derive(Default)]
struct Queue {
    input: VecDeque<Item>,
    priority: VecDeque<Item>,
    bytes: usize,
    end: Option<Failure>,
    unsettled: bool,
    handover_hold: bool,
}

/// Capacity reserved in the input queue for one request.
#[must_use]
pub(super) struct Reservation<'a> {
    writer: &'a Writer,
    len: usize,
    spent: bool,
    handover: bool,
}

impl Reservation<'_> {
    pub fn submit(mut self, data: Vec<u8>) -> std::result::Result<InputCompletion, Failure> {
        debug_assert_eq!(data.len(), self.len);
        self.spent = true;
        let (response, receiver) = oneshot::channel();
        {
            let mut queue = self.writer.state.lock().expect("PTY input poisoned");
            if let Some(error) = queue.end.clone() {
                queue.bytes -= self.len;
                return Err(error);
            }
            if queue.handover_hold && !self.handover {
                queue.bytes -= self.len;
                return Err(handover_conflict());
            }
            queue.input.push_back(Item {
                data,
                response: Some(response),
                then: None,
            });
        }
        self.writer.ready.notify_one();
        Ok(receiver)
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.spent {
            self.writer.release(self.len);
        }
    }
}

struct Item {
    data: Vec<u8>,
    response: Option<oneshot::Sender<Result>>,
    /// Written after a pause, as part of the same item, so no other input
    /// comes between the two.
    then: Option<(Duration, Vec<u8>)>,
}

impl Writer {
    pub fn start(
        mut input: Box<dyn PtyInput>,
        limit: usize,
        tag: String,
        trace: Arc<Trace>,
        wait_changed: Arc<tokio::sync::Notify>,
    ) -> Arc<Self> {
        let writer = Arc::new(Self {
            state: Mutex::default(),
            ready: Condvar::new(),
            limit,
            last_write: AtomicI64::new(i64::MIN),
            wait_changed,
        });
        let worker = writer.clone();
        std::thread::spawn(move || worker.run(input.as_mut(), &tag, trace.as_ref()));
        writer
    }

    /// Reserves queue capacity for `len` bytes of input. The bytes are queued with
    /// `Reservation::submit`; a reservation dropped instead gives the capacity back.
    pub fn reserve_input(&self, len: usize) -> std::result::Result<Reservation<'_>, Failure> {
        self.reserve_item(len, false)
    }

    fn reserve_item(
        &self,
        len: usize,
        handover: bool,
    ) -> std::result::Result<Reservation<'_>, Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.handover_hold && !handover {
            return Err(handover_conflict());
        }
        self.reserve(&mut queue, len)?;
        Ok(Reservation {
            writer: self,
            len,
            spent: false,
            handover,
        })
    }

    pub fn handover_input(&self, data: Vec<u8>) -> std::result::Result<InputCompletion, Failure> {
        self.reserve_item(data.len(), true)?.submit(data)
    }

    pub fn handover_held(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").handover_hold
    }

    pub fn check_handover_idle(&self, last_write: Option<i64>, hold: bool) -> bool {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.end.is_some()
            || queue.bytes != 0
            || queue.unsettled
            || self.last_write() != last_write
        {
            return false;
        }
        queue.handover_hold |= hold;
        true
    }

    pub fn resting_since(&self, last_write: Option<i64>) -> bool {
        let queue = self.state.lock().expect("PTY input poisoned");
        queue.end.is_none()
            && !queue.handover_hold
            && !queue.unsettled
            && queue.bytes == 0
            && self.last_write() == last_write
    }

    /// Queue `data`, a pause and `tail` as one item, only if the writer still
    /// rests since `last_write`: nothing queued, reserved, unsettled or held.
    /// Input that arrives afterwards waits behind the item.
    pub fn type_if_unchanged(
        &self,
        last_write: Option<i64>,
        data: Vec<u8>,
        pause: Duration,
        tail: Vec<u8>,
    ) -> bool {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        let len = data.len() + tail.len();
        if queue.handover_hold
            || queue.unsettled
            || queue.bytes != 0
            || self.last_write() != last_write
            || self.reserve(&mut queue, len).is_err()
        {
            return false;
        }
        // Nobody waits for the write itself: the prompt report is the proof.
        let (response, _) = oneshot::channel();
        queue.input.push_back(Item {
            data,
            response: Some(response),
            then: Some((pause, tail)),
        });
        self.ready.notify_one();
        true
    }

    pub fn hold_for_handover(&self) {
        self.state.lock().expect("PTY input poisoned").handover_hold = true;
    }

    pub fn release_handover_hold(&self) {
        self.state.lock().expect("PTY input poisoned").handover_hold = false;
    }

    fn release(&self, len: usize) {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        queue.bytes -= len;
        if queue.bytes == 0 {
            self.wait_changed.notify_waiters();
        }
    }

    pub fn priority(&self, data: Vec<u8>) -> std::result::Result<(), Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        self.reserve(&mut queue, data.len())?;
        queue.priority.push_back(Item {
            data,
            response: None,
            then: None,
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
            removed += item.data.len() + item.then.as_ref().map_or(0, |(_, tail)| tail.len());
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
            let mut len = item.data.len();
            let activity = (!is_focus_report(&item.data)).then_some(&self.last_write);
            let mut result = write(input, &item.data, activity);
            if let Some((pause, tail)) = &item.then {
                len += tail.len();
                if result.is_ok() {
                    std::thread::sleep(*pause);
                    result = write(input, tail, Some(&self.last_write));
                }
            }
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
            self.release(len);
            if let Some(response) = item.response {
                let _ = response.send(result);
            } else if result.is_ok() {
                trace.emit(tag, None, Stage::Core("reply_written"));
            }
        }
    }
}

pub(super) fn handover_conflict() -> Failure {
    error(
        ErrorCode::Conflict,
        "The role is handing over",
        true,
        json!({"state": "handing_over"}),
    )
}

/// A focus report reaches the client without changing its draft or idle evidence.
pub(super) fn is_focus_report(data: &[u8]) -> bool {
    let mut reports = data.chunks_exact(3);
    !data.is_empty()
        && reports.remainder().is_empty()
        && reports.all(|report| matches!(report, b"\x1b[I" | b"\x1b[O"))
}

fn write(input: &mut dyn PtyInput, data: &[u8], last_write: Option<&AtomicI64>) -> Result {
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
                if let Some(last_write) = last_write {
                    last_write.store(crate::supervisor::now(), Ordering::Release);
                }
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
