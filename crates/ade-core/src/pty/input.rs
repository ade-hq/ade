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
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::{
    ipc::error,
    wire::{common::ErrorCode, terminals::State},
};

use super::{Failure, InputCompletion, line::Line};

type Result = std::result::Result<u32, Failure>;

const NO_PROGRESS: Duration = Duration::from_secs(5);
const SLICE: Duration = Duration::from_millis(100);

pub(super) struct Writer {
    state: Mutex<Queue>,
    ready: Condvar,
    limit: usize,
    /// When a key, mouse button or other input that can affect the program last reached it.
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
    codex_mail_stop: bool,
    owner: OwnerInput,
    wake: WakeInput,
    wake_line: WakeLine,
    answered_wake_question: Option<i64>,
    last_paste_press: Option<u64>,
    draft: Sha256,
    edited: bool,
    entered: Option<i64>,
    typed: Option<i64>,
    line: Line,
}

#[derive(Clone, Copy, Default)]
pub(super) struct OwnerInput {
    /// Every input request, including reports, advances the physical write fence.
    pub position: u64,
    pub person_position: u64,
    pub submissions: u64,
    pub submitted: Option<([u8; 32], i64)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WakeInput {
    pub(super) person: u64,
    pub(super) submissions: u64,
    pub(super) submitted: Option<WakeSubmission>,
    pub(super) possible_recall: bool,
    pub(super) unmatched_turn_can_close: bool,
    replies: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WakeSubmission {
    pub(super) person: u64,
    pub(super) digest: [u8; 32],
    pub(super) at: i64,
}

#[derive(Clone, Copy)]
pub(super) enum WakeContext {
    Uncertain,
    Rest { settled: u64 },
    Question { since: i64 },
}

#[derive(Clone, Copy, Default)]
enum WakeLine {
    #[default]
    Empty,
    Arrows {
        up: bool,
    },
    Choice {
        up: bool,
    },
    Slash,
    SlashWord,
    Other,
}

impl WakeLine {
    fn key(&mut self, bytes: &[u8], enter: bool, context: WakeContext, submissions: u64) -> u64 {
        if enter {
            let line = std::mem::take(self);
            let certain = match context {
                WakeContext::Question { .. } => true,
                WakeContext::Rest { settled } => settled == submissions,
                WakeContext::Uncertain => false,
            };
            let empty = matches!(line, Self::Empty | Self::Arrows { .. })
                || matches!(
                    (line, context),
                    (Self::Choice { .. }, WakeContext::Question { .. })
                );
            return u64::from(
                !(certain
                    && (empty
                        || matches!((line, context), (Self::SlashWord, WakeContext::Rest { .. })))),
            );
        }

        *self = match (*self, bytes, context) {
            (Self::Empty | Self::Arrows { .. }, b"\x1b[A" | b"\x1bOA", _) => {
                Self::Arrows { up: true }
            }
            (Self::Empty, b"\x1b[B" | b"\x1bOB", _) => Self::Arrows { up: false },
            (line @ Self::Arrows { .. }, b"\x1b[B" | b"\x1bOB", _) => line,
            (
                line @ (Self::Empty | Self::Arrows { .. }),
                [b'0'..=b'9'],
                WakeContext::Question { .. },
            ) => Self::Choice {
                up: matches!(line, Self::Arrows { up: true }),
            },
            (Self::Empty, b"/", _) => Self::Slash,
            (Self::Slash | Self::SlashWord, [b'a'..=b'z' | b'A'..=b'Z' | b'-'], _) => {
                Self::SlashWord
            }
            _ => Self::Other,
        };
        bytes
            .iter()
            .filter(|byte| matches!(byte, b'\r' | b'\n'))
            .count() as u64
    }
}

impl Queue {
    #[cfg(test)]
    fn owner_input(&mut self, data: &[u8]) -> bool {
        self.owner_input_with(data, WakeContext::Uncertain)
    }

    fn owner_input_with(&mut self, data: &[u8], context: WakeContext) -> bool {
        self.owner.position += 1;
        let wake_line = &mut self.wake_line;
        let already_answered = &mut self.answered_wake_question;
        let mut context = match context {
            WakeContext::Question { since } if *already_answered == Some(since) => {
                WakeContext::Uncertain
            }
            context => context,
        };
        let mut counted = 0;
        let mut last_counted = false;
        let input = self.line.input(data, |bytes, enter| {
            let used_up = matches!(
                wake_line,
                WakeLine::Arrows { up: true } | WakeLine::Choice { up: true }
            );
            let added = wake_line.key(bytes, enter, context, self.wake.submissions + counted);
            if enter && added == 0 {
                let at_rest = matches!(context, WakeContext::Rest { .. });
                self.wake.unmatched_turn_can_close |= at_rest || used_up;
                // An idle Up can recall history if the client did not actually open its menu.
                // A later equal prompt cannot prove which copy started a reported turn.
                self.wake.possible_recall |= at_rest && used_up;
            }
            if let WakeContext::Question { since } = context
                && (enter || matches!(wake_line, WakeLine::Other))
            {
                *already_answered = Some(since);
                context = WakeContext::Uncertain;
            }
            last_counted = enter && added != 0;
            counted += added;
        });
        let touches_wake = !input.bytes.is_empty() || input.after_paste_click.is_some();
        if touches_wake {
            self.wake.person += 1;
        }
        if input.typed {
            self.typed = Some(crate::supervisor::now());
        }
        // Escape can dismiss a question without adding a draft. It cannot complete an earlier
        // submission or make a line that still stands safe to discard.
        if input.escape && !self.line.stands() {
            self.owner.submitted = None;
        } else {
            self.account_input(&input.bytes, input.after_paste_click);
        }
        if counted != 0 {
            self.wake.submissions += counted;
            self.wake.submitted =
                self.owner
                    .submitted
                    .filter(|_| last_counted)
                    .map(|(digest, at)| WakeSubmission {
                        person: self.wake.person,
                        digest,
                        at,
                    });
        }
        input.activity
    }

    fn account_input(&mut self, data: &[u8], after_paste_click: Option<usize>) {
        if data.is_empty() && after_paste_click.is_none() {
            return;
        }
        self.owner.person_position += 1;
        self.owner.submitted = None;
        if after_paste_click.is_some() {
            self.last_paste_press = Some(self.owner.person_position);
        }
        // Only the bytes after the last press can form a trailing Enter or Escape+Enter.
        if presses_enter(&data[after_paste_click.unwrap_or(0)..]) {
            self.entered = Some(crate::supervisor::now());
        }
        for (index, &byte) in data.iter().enumerate() {
            match byte {
                b'\r' | b'\n' => {
                    self.owner.submissions += 1;
                    let digest = std::mem::take(&mut self.draft).finalize();
                    // Input in the same request as a paste press cannot prove a submission.
                    if byte == b'\r'
                        && !self.edited
                        && index + 1 == data.len()
                        && after_paste_click.is_none()
                    {
                        self.owner.submitted = Some((digest.into(), crate::supervisor::now()));
                    }
                    self.edited = false;
                }
                0..=31 | 127 => self.edited = true,
                _ => self.draft.update([byte]),
            }
        }
    }
}

pub(super) fn presses_enter(data: &[u8]) -> bool {
    data.ends_with(b"\r") && !data.ends_with(b"\x1b\r")
}

/// Capacity reserved in the input queue for one request.
#[must_use]
pub(super) struct Reservation<'a> {
    writer: &'a Writer,
    len: usize,
    spent: bool,
}

impl Reservation<'_> {
    pub fn submit(self, data: Vec<u8>) -> std::result::Result<InputCompletion, Failure> {
        self.submit_with_activity(data)
            .map(|(completion, _)| completion)
    }

    pub fn submit_with_activity(
        self,
        data: Vec<u8>,
    ) -> std::result::Result<(InputCompletion, bool), Failure> {
        self.submit_in_draft(data, None)
    }

    pub(super) fn submit_in_draft(
        self,
        data: Vec<u8>,
        submissions: Option<u64>,
    ) -> std::result::Result<(InputCompletion, bool), Failure> {
        self.submit_with_wake(data, submissions, WakeContext::Uncertain)
    }

    pub(super) fn submit_with_wake(
        mut self,
        data: Vec<u8>,
        submissions: Option<u64>,
        wake: WakeContext,
    ) -> std::result::Result<(InputCompletion, bool), Failure> {
        debug_assert_eq!(data.len(), self.len);
        self.spent = true;
        let (response, receiver) = oneshot::channel();
        let activity = {
            let mut queue = self.writer.state.lock().expect("PTY input poisoned");
            if let Some(error) = queue.end.clone() {
                queue.bytes -= self.len;
                return Err(error);
            }
            if queue.handover_hold {
                queue.bytes -= self.len;
                return Err(handover_conflict());
            }
            if submissions.is_some_and(|expected| expected != queue.owner.submissions) {
                queue.bytes -= self.len;
                return Err(error(
                    ErrorCode::Conflict,
                    "The draft was already submitted",
                    false,
                    json!({"reason": "attachment_draft"}),
                ));
            }
            let activity = queue.owner_input_with(&data, wake);
            queue.input.push_back(Item {
                data,
                response: Some(response),
                activity,
            });
            activity
        };
        self.writer.ready.notify_one();
        Ok((receiver, activity))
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
    activity: bool,
}

#[cfg(test)]
impl super::Manager {
    pub(crate) fn age_last_write(&self, terminal: &str, by_ms: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        let at = process
            .writer
            .last_write()
            .expect("input reached the terminal");
        process
            .writer
            .last_write
            .store(at - by_ms, Ordering::Release);
    }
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
    /// `Reservation::submit_with_activity`; a dropped reservation gives the capacity back.
    pub fn reserve_input(&self, len: usize) -> std::result::Result<Reservation<'_>, Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.handover_hold {
            return Err(handover_conflict());
        }
        self.reserve(&mut queue, len)?;
        Ok(Reservation {
            writer: self,
            len,
            spent: false,
        })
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

    /// Input that goes before the queue: an interrupt or Escape.
    pub fn priority(&self, data: Vec<u8>) -> std::result::Result<(), Failure> {
        self.put_first(data, false)
    }

    /// The screen's answer to a question of the client. Until it is written it is queued like
    /// any other bytes, but it never counts as input (core-ipc.md 5.5).
    pub fn answer(&self, data: Vec<u8>) -> std::result::Result<(), Failure> {
        self.put_first(data, true)
    }

    pub(super) fn interrupt(
        &self,
        deliver: impl FnOnce() -> std::result::Result<ade_platform::Delivery, Failure>,
    ) -> std::result::Result<(), Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.codex_mail_stop {
            return Err(ended(0));
        }
        queue.wake.person += 1;
        queue.wake_line = WakeLine::Other;
        if let ade_platform::Delivery::AsInput(byte) = deliver()? {
            self.enqueue_first(&mut queue, vec![byte], false)?;
        }
        Ok(())
    }

    fn put_first(&self, data: Vec<u8>, answer: bool) -> std::result::Result<(), Failure> {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        self.enqueue_first(&mut queue, data, answer)?;
        if answer {
            queue.wake.replies += 1;
        } else {
            queue.wake.person += 1;
            queue.wake_line = WakeLine::Other;
        }
        Ok(())
    }

    fn enqueue_first(
        &self,
        queue: &mut Queue,
        data: Vec<u8>,
        answer: bool,
    ) -> std::result::Result<(), Failure> {
        self.reserve(queue, data.len())?;
        queue.priority.push_back(Item {
            data,
            response: None,
            activity: !answer,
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

    pub(super) fn is_stopped(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").end.is_some()
    }

    pub fn owner_input(&self) -> OwnerInput {
        self.state.lock().expect("PTY input poisoned").owner
    }

    pub(super) fn mail_input(&self) -> (OwnerInput, WakeInput) {
        let queue = self.state.lock().expect("PTY input poisoned");
        (queue.owner, queue.wake)
    }

    /// The personal input position of the last press that could paste inside the client.
    pub fn last_paste_press(&self) -> Option<u64> {
        self.state
            .lock()
            .expect("PTY input poisoned")
            .last_paste_press
    }

    /// When the person last pressed Enter, also after a line edited beyond `submitted`.
    pub fn entered(&self) -> Option<i64> {
        self.state.lock().expect("PTY input poisoned").entered
    }

    /// When the person last typed, as classified by `Line::input`.
    pub fn typed(&self) -> Option<i64> {
        self.state.lock().expect("PTY input poisoned").typed
    }

    #[cfg(test)]
    pub fn age_typing(&self, by: i64) {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        queue.typed = queue.typed.map(|at| at - by);
    }

    /// Whether the client may still hold a message of the person's in its queue.
    pub fn message_queued(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").line.queued()
    }

    /// Whether an unsent line may stand in the agent's input (control.md 7.1).
    pub fn line_stands(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").line.stands()
    }

    /// Whether the person typed text after their last Enter.
    pub fn line_begun(&self) -> bool {
        self.state.lock().expect("PTY input poisoned").line.begun()
    }

    pub fn line_report(&self, report: &crate::wire::agents::ReportArgs) {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        queue.line.report(report);
    }

    #[cfg(test)]
    pub(super) fn test_clear_mail_draft(&self) {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        assert!(queue.line.stands());
        assert_eq!(queue.bytes, 0);
        queue.line = Line::default();
    }

    pub fn stop_after_return(&self, position: u64) -> bool {
        self.stop_at_position(position, None, false)
    }

    pub fn stop_for_dispatch(&self, position: u64, last_write: Option<i64>) -> bool {
        self.stop_at_position(position, Some(last_write), false)
    }

    pub(super) fn stop_for_mail(&self, position: u64, last_write: Option<i64>) -> bool {
        self.stop_at_position(position, Some(last_write), true)
    }

    pub(super) fn stop_for_codex_mail(&self, expected: WakeInput) -> bool {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.end.is_some()
            || queue.bytes != 0
            || queue.unsettled
            || queue.handover_hold
            || queue.wake != expected
        {
            return false;
        }
        queue.codex_mail_stop = true;
        queue.end = Some(ended(0));
        self.ready.notify_one();
        true
    }

    fn stop_at_position(
        &self,
        position: u64,
        last_write: Option<Option<i64>>,
        require_clear_line: bool,
    ) -> bool {
        let mut queue = self.state.lock().expect("PTY input poisoned");
        if queue.end.is_some()
            || queue.bytes != 0
            || queue.unsettled
            || queue.handover_hold
            || queue.owner.position != position
            || last_write.is_some_and(|expected| self.last_write() != expected)
            || (require_clear_line && queue.line.stands())
        {
            return false;
        }
        queue.end = Some(ended(0));
        self.ready.notify_one();
        true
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
            let last_write = item.activity.then_some(&self.last_write);
            let result = write(input, &item.data, last_write);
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
            self.release(item.data.len());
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

#[cfg(test)]
mod return_stop_tests {
    use super::*;

    #[test]
    fn mouse_paste_presses_invalidate_a_submission_stamp() {
        let presses: &[&[u8]] = &[
            b"\x1b[<1;2;2M",
            b"\x1b[<2;2;2M",
            b"\x1b[<18;2;2M",
            b"\x1b[M\x21\x22\x22",
            b"\x1b[M\x22\x22\x22",
        ];
        for press in presses {
            let mut queue = Queue::default();
            queue.owner_input(b"prompt");
            queue.owner_input(b"\r");
            let submitted = queue.owner;
            assert!(submitted.submitted.is_some());

            assert!(queue.owner_input(press));
            assert_eq!(
                queue.owner.person_position,
                submitted.person_position + 1,
                "{press:?}"
            );
            assert_eq!(queue.owner.submissions, submitted.submissions, "{press:?}");
            assert!(queue.owner.submitted.is_none(), "{press:?}");
            assert!(!queue.line.begun(), "{press:?}");
        }
    }

    #[test]
    fn enter_in_the_same_write_as_a_mouse_paste_press_proves_no_submission() {
        let mut queue = Queue::default();
        queue.owner_input(b"prompt");
        queue.owner_input(b"\r\x1b[<2;2;2M");
        assert_eq!(queue.owner.submissions, 1);
        assert!(queue.owner.submitted.is_none());
    }

    #[test]
    fn a_paste_inside_a_typed_draft_cannot_settle_the_different_text() {
        use crate::pty::return_stop::test_codex_clear_input;

        let mut queue = Queue::default();
        queue.owner_input(b"Run the check");
        queue.owner_input(b"\x1b[<2;2;2M");
        queue.owner_input(b"\r");
        assert_eq!(queue.owner.submissions, 1);
        assert_eq!(
            test_codex_clear_input(queue.owner, "Run the check now"),
            None
        );
        assert_eq!(
            test_codex_clear_input(queue.owner, "Run the check"),
            Some(queue.owner.position),
        );
    }

    #[test]
    fn viewing_the_terminal_keeps_the_persons_submission_stamp() {
        let gestures: &[&[u8]] = &[
            b"\x1b[<0;2;2M",
            b"\x1b[<1;2;2m",
            b"\x1b[<2;2;2m",
            b"\x1b[<34;2;2M",
            b"\x1b[<64;2;2M",
            b"\x1b[M\x20\x22\x22",
            b"\x1b[M\x23\x22\x22",
            b"\x1b[M\x42\x22\x22",
            b"\x1b[M\x60\x22\x22",
        ];
        for gesture in gestures {
            let mut queue = Queue::default();
            queue.owner_input(b"prompt\r");
            let submitted = queue.owner;
            queue.owner_input(gesture);
            assert_eq!(queue.owner.position, submitted.position + 1, "{gesture:?}");
            assert_eq!(
                queue.owner.person_position, submitted.person_position,
                "{gesture:?}"
            );
            assert_eq!(queue.owner.submitted, submitted.submitted, "{gesture:?}");
            assert!(!queue.line.begun(), "{gesture:?}");
        }
    }

    #[test]
    fn an_answer_that_is_not_written_yet_keeps_the_terminal_busy() {
        // Nothing empties this writer's queue.
        let writer = Writer {
            state: Mutex::default(),
            ready: Condvar::new(),
            limit: 16,
            last_write: AtomicI64::new(i64::MIN),
            wait_changed: Arc::new(tokio::sync::Notify::new()),
        };
        assert!(writer.resting_since(None));
        writer.answer(b"\x1b[1;1R".to_vec()).unwrap();
        assert!(!writer.resting_since(None));
        assert!(!writer.check_handover_idle(None, false));
        assert!(!writer.stop_if_unchanged(None));
        assert!(!writer.stop_after_return(0));
        assert_eq!(writer.owner_input().position, 0);
    }

    #[test]
    fn owner_reservation_blocks_the_atomic_stop_even_before_submission() {
        let writer = Writer {
            state: Mutex::default(),
            ready: Condvar::new(),
            limit: 4,
            last_write: AtomicI64::new(i64::MIN),
            wait_changed: Arc::new(tokio::sync::Notify::new()),
        };
        let reservation = writer.reserve_input(4).unwrap();
        assert!(!writer.stop_after_return(0));
        let _completion = reservation.submit(b"type".to_vec()).unwrap();
        assert_eq!(writer.owner_input().position, 1);
        assert!(!writer.stop_after_return(0));
        assert!(!writer.stop_after_return(1));
    }

    fn wake_writer() -> Writer {
        Writer {
            state: Mutex::default(),
            ready: Condvar::new(),
            limit: 64,
            last_write: AtomicI64::new(i64::MIN),
            wait_changed: Arc::new(tokio::sync::Notify::new()),
        }
    }

    #[test]
    fn codex_mail_counts_clear_line_escape_paste_presses_and_interrupt() {
        let writer = wake_writer();
        let mut queue = writer.state.lock().unwrap();
        queue.owner_input(b"\x1b");
        assert_eq!(queue.wake.person, 1);
        assert_eq!(queue.owner.person_position, 0);
        queue.owner_input(b"\x1b[<1;2;2M");
        queue.owner_input(b"\x1b[<2;2;2M");
        let person = queue.owner.person_position;
        assert_eq!(queue.wake.person, 3);
        drop(queue);

        let (_, before_interrupt) = writer.mail_input();
        writer
            .interrupt(|| Ok(ade_platform::Delivery::Sent))
            .unwrap();
        let (owner, after_interrupt) = writer.mail_input();
        assert_eq!(owner.person_position, person);
        assert_eq!(after_interrupt.person, before_interrupt.person + 1);
        assert!(!writer.stop_for_codex_mail(before_interrupt));
        assert!(writer.stop_for_codex_mail(after_interrupt));
        assert!(
            writer
                .interrupt(|| panic!("the stop owns the writer"))
                .is_err()
        );
    }

    #[test]
    fn codex_mail_ignores_mouse_viewing_and_terminal_reports() {
        let gestures: &[&[u8]] = &[
            b"\x1b[<0;2;2M",
            b"\x1b[<2;2;2m",
            b"\x1b[<34;2;2M",
            b"\x1b[<64;2;2M",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[?4;9R",
            b"\x1b[>0;10;1c",
        ];
        for gesture in gestures {
            let writer = wake_writer();
            let (_, before) = writer.mail_input();
            let mut queue = writer.state.lock().unwrap();
            if queue.owner_input(gesture) {
                writer.last_write.store(1, Ordering::Release);
            }
            assert_eq!(queue.wake, before, "{gesture:?}");
            drop(queue);
            assert!(writer.stop_for_codex_mail(before), "{gesture:?}");
        }
    }

    #[test]
    fn codex_mail_fence_refuses_new_text_and_core_replies() {
        let writer = wake_writer();
        let (_, before) = writer.mail_input();
        writer.state.lock().unwrap().owner_input(b"x");
        assert!(!writer.stop_for_codex_mail(before));

        let (_, before_reply) = writer.mail_input();
        writer.answer(b"\x1b[4;5R".to_vec()).unwrap();
        assert!(!writer.stop_for_codex_mail(before_reply));
        let reply = writer.state.lock().unwrap().priority.pop_front().unwrap();
        writer.release(reply.data.len());
        assert!(!writer.stop_for_codex_mail(before_reply));
    }
}
