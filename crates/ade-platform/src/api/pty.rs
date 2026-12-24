//! PTY (contract 1.4).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::api::process::{ProcessTree, StopReport};
use crate::error::PlatformError;
use crate::types::{LaunchSpec, PtySize};

/// How long `PtySystem::spawn` may block (1.4).
pub const SPAWN_BOUND: Duration = Duration::from_secs(5);
/// How long `PtyControl::resize` may block (1.4).
pub const RESIZE_BOUND: Duration = Duration::from_secs(2);
/// `PtyControl::close` and `ProcessTree::stop` block at most `grace` plus this (1.4, 1.5).
pub const CLOSE_EXTRA: Duration = Duration::from_secs(4);
/// Once the close sequence has begun, a blocked `PtyInput::write` returns within this (1.4).
pub const INPUT_CLOSE_BOUND: Duration = Duration::from_millis(100);
/// Output an unfinished spawn holds before its reader pauses (1.4.3).
pub const HELD_OUTPUT_LIMIT: usize = 64 * 1024;

pub trait PtySystem: Send + Sync {
    /// Whether this backend starts every PTY in a unit that can identify local peers: a cgroup on
    /// Linux, a session whose peers the audit token names on macOS (control 3.3).
    fn has_cgroup_containment(&self) -> bool {
        false
    }

    /// Blocking, bounded by 5 s; 1.4.3 says what a spawn past its bound may still do. Opens a PTY of
    /// `size`, starts `spec` as its first process inside a new containment unit, starts the reader and
    /// control threads, and returns once the child exists and is contained. `output` belongs to this
    /// spawn alone: the core passes a new sink for every generation (1.4.3, "Generation fence").
    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError>;
}

pub struct PtyChild {
    pub control: Box<dyn PtyControl>,
    pub input: Box<dyn PtyInput>,
    pub tree: Box<dyn ProcessTree>,
}

/// Implemented by the core. Called only from this spawn's reader thread, never concurrently, and
/// never before `spawn` has returned Ok. Must not block. After `closed`, or once
/// `PtyControl::detach_output` has returned, the platform makes no further call.
pub trait PtyOutput: Send + Sync {
    fn bytes(&self, chunk: &[u8]);
    /// The late result of a call that returned Timeout or InputUnsettled (1.4.3), in the order the OS
    /// calls finished, between the output read before and after it.
    fn settled(&self, result: Settled);
    /// Called once, last.
    fn closed(&self, end: OutputEnd);
}

#[derive(Debug)]
pub enum OutputEnd {
    Eof,
    Failed(PlatformError),
    Abandoned,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Settled {
    /// A resize that returned Timeout has finished. `applied` is false when the OS call failed or a
    /// newer size replaced this one before it ran.
    Resize { size: PtySize, applied: bool },
    /// A write that returned InputUnsettled has finished: the OS took `written` of its `len` bytes.
    Input { written: usize, len: usize },
}

/// The terminal's input. One owner: the core's serialized writer (decision 7).
pub trait PtyInput: Send {
    /// Writes a prefix of `bytes`, waiting at most `wait` for the child to make room, and returns
    /// exactly how many bytes the OS took: 0 when nothing fitted in time. Never reorders or repeats
    /// bytes; the caller sends the rest later. Once the close sequence has begun, a call returns
    /// within 100 ms: the count if the OS took any of these bytes, `Closed` if it took none.
    /// Windows only: `InputUnsettled { len }` when the result of a cancelled write is still unknown
    /// at that point (1.4.3).
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ForegroundClient {
    ClaudeCode,
    Codex,
}

#[derive(PartialEq, Eq)]
pub struct ForegroundSession {
    pub client: ForegroundClient,
    pub pid: u32,
    pub started_ms: i64,
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
}

pub trait PtyControl: Send + Sync {
    /// Blocking, bounded by 2 s. Never from the reader thread or from inside PtyOutput. After Timeout
    /// the sink receives exactly one `Settled::Resize` for this call (1.4.3).
    fn resize(&self, size: PtySize) -> Result<(), PlatformError>;
    /// The last size the OS accepted.
    fn size(&self) -> PtySize;
    /// The observed client of a foreground job, where the OS identifies one.
    fn foreground_session(&self) -> Option<ForegroundSession> {
        None
    }
    /// Wire INT: the terminal's foreground process group (1.6).
    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError>;
    /// Blocking, bounded by grace + 4 s. The close sequence of 1.4.3. A second call waits for the first.
    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError>;
    /// Waits only for a sink call already in progress, which must not block. Ends this spawn's sink:
    /// when it returns, the platform is not inside a sink call and makes none afterwards, not even
    /// `closed`. Later output is read and dropped, and counted in the trace. Works in every state,
    /// `Wedged` included.
    fn detach_output(&self);
    fn state(&self) -> TerminalState;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Delivery {
    /// The OS delivered a signal.
    Sent,
    /// This OS has no such signal for the target; the caller writes this byte through its PtyInput
    /// (Windows INT: 0x03).
    AsInput(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TerminalState {
    Open,
    /// Windows only: a write did not settle (1.4.3). Output still flows; input is over for good.
    InputFaulted {
        len: usize,
    },
    Closing,
    Closed,
    /// An OS call of the close sequence has outlived its bound (1.4.3).
    Wedged {
        call: &'static str,
    },
}
