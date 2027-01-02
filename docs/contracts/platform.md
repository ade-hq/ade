# Platform contract: `crates/ade-platform`

Platform contract card of stage S1 (task ADE-9c), written against the binding decisions shared with the core contract, cited here as "decision N". Every external link in this document was read on 2026-12-08.

ADE must run on Linux, Windows and macOS. S1 prepares for that before S9 by keeping every OS-specific line of ADE in one crate, `crates/ade-platform`. The core, the desktop shell and later the CLI call it only through the traits below, so each OS lane can be built and checked on its own and no Linux-only choice sets in.

Companion contract: `docs/contracts/core-ipc.md` (ADE-9b) owns the wire protocol, operation semantics, the SQLite store, Git and worktree procedures, terminal semantics above the PTY (emulator, replay, views, replies), retries and errors. This contract owns the OS primitives under them: the core's lifetime under each service manager, the single-instance lock, the local endpoint and its peer check, process start, process trees, containment and survivors, the PTY, paths with canonical identity, shells and environment, the secret store and trace output. Section 14 lists what each side relies on.

## 0. Rules for the crate

- OS-specific code lives only in `crates/ade-platform`. ADE-9a's `check` fails on `cfg(target_os`, `cfg(windows)`, `cfg(unix)` and `cfg(target_family` anywhere else.
- Inside the crate, conditions are `cfg(target_os = "linux")`, `cfg(target_os = "macos")`, `cfg(target_os = "windows")` or `cfg(windows)`, and, for code Linux and macOS share, `cfg(unix)`. No `target_env` or `target_arch` conditions: the Linux runner lints Windows code through the `x86_64-pc-windows-gnu` target, so code behind `target_env = "msvc"` would never be checked.
- Pure algorithms that serve one OS (Windows command-line quoting, Windows reserved names, case-insensitive environment names, the slug rule) live in `src/portable/` without any `cfg`, so their unit tests run on Linux on every change.
- ADE does not depend on Orca: no Orca command, API, file or path appears in this crate.
- Errors, logs and traces carry no environment values, argument values, terminal bytes or secret values: names and counts only. Paths may appear.
- Descriptors and handles. A child ADE starts inherits only its PTY side or its own pipes (1.3), whatever other threads allocate or spawn at the same time. Two mechanisms give that, and the first alone suffices for every child the platform starts:
  - Child side, Unix. Between `fork` and `exec` the child marks every descriptor from 3 up close-on-exec after placing its standard ones: Linux with `close_range(3, ~0U, CLOSE_RANGE_CLOEXEC)` (Linux 5.11, [close_range(2)](https://man7.org/linux/man-pages/man2/close_range.2.html)); macOS, which has no `close_range`, with `fcntl(fd, F_SETFD, FD_CLOEXEC)` ([fcntl(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html)) for each descriptor in the list that the child asks of the kernel for itself, `proc_pidinfo` with `PROC_PIDLISTFDS` ([libproc.c](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c)), so that a start does not grow with the limit. If that call fails or fills its buffer, for each number below the soft `RLIMIT_NOFILE` the parent read before `fork`. Marking instead of closing keeps the standard library's own exec-error pipe working. A descriptor numbered above that limit, which only the list finds, cannot exist unless the limit was lowered after it was opened; the core never lowers it.
  - Child side, Windows. Every handle is created non-inheritable. A piped child's three pipe ends are made inheritable only inside the platform's process-wide spawn lock, for the one `CreateProcessW` call that lists them in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, and are closed in the parent right after it (1.5). A PTY child gets `bInheritHandles = FALSE` (1.4.2).
  - Creation, Unix. Where the OS can create a descriptor close-on-exec atomically, the crate does: on Linux `O_CLOEXEC`, `SOCK_CLOEXEC`, `accept4` with `SOCK_CLOEXEC`, `pipe2(O_CLOEXEC)`, `F_DUPFD_CLOEXEC`, and the PTY pair through `posix_openpt` and `TIOCGPTPEER` with `O_CLOEXEC` instead of `openpty` (1.4.2). Darwin cannot: its `socket.h` defines no `SOCK_CLOEXEC` and no `accept4` ([socket.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/socket.h)), and `openpty` takes no flags ([openpty(3)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/openpty.3.html)). There the crate sets `FD_CLOEXEC` with `fcntl` right after each such call, which leaves one window: a child that code outside this crate forks and execs on another thread between the two calls inherits the descriptor. The core starts no child outside this crate (1.5), so in the core the child-side rule covers it. Sockets that tokio accepts on macOS cannot be created close-on-exec either, and the child-side rule covers them the same way. `child_fds_only_stdio` (9.3) checks the result.
- Reaping: the crate waits only for processes it started, by pid or process descriptor, from one waiter per process (1.5). It never calls `waitpid(-1)` or `waitid(P_ALL)` and never sets `PR_SET_CHILD_SUBREAPER`, so it cannot take an exit status that belongs to other code in the core.
- Dependencies are the ones in section 13. A card that needs another one, or another `windows-sys` feature, stops and asks the lead, because the manifest belongs to card P0.

### 0.1 Support floors

| | API floor: what the calls in this contract need | Proposed support floor (the owner chooses) | Tested floor |
| --- | --- | --- | --- |
| Linux | kernel 5.11 for `close_range` with `CLOSE_RANGE_CLOEXEC` (`pidfd_open` needs 5.3, `TIOCGPTPEER` 4.13); cgroup v2 under a systemd user manager for cgroup mode, systemd 254 for `DelegateSubgroup=`; without them the platform runs in session mode (1.5.1) | Fedora 44 KDE, the development desktop | LX, Fedora Server 44 (9.1); on file systems other than LX's, case and file-id behaviour is untested |
| Windows | Windows 10 1809 for ConPTY ([CreatePseudoConsole](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole)); Windows 10 for `PROC_THREAD_ATTRIBUTE_JOB_LIST` and 1703 for `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` ([UpdateProcThreadAttribute](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)); `ClosePseudoConsole` returns at once from Windows 11 24H2 (build 26100) on; on older builds it may wait without limit, so it runs on a thread of its own and the forced stop does not depend on it (1.4.3) | Windows 11 25H2 x64 | none until WV exists; then WV's build |
| macOS | macOS 13 for `SMAppService` ([SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice)) | macOS 15.1 | none (9.1) |

## 1. The Rust interface

### 1.1 Shape, ownership and threads

```rust
// src/lib.rs
pub struct Platform {
    pub pty: Arc<dyn PtySystem>,
    pub processes: Arc<dyn ProcessSupervisor>,
    pub ipc: Arc<dyn LocalIpc>,
    pub lifetime: Arc<dyn CoreLifetime>,
    pub paths: Arc<dyn Paths>,
    pub shells: Arc<dyn Shells>,
    pub secrets: Arc<dyn SecretStore>,
    pub sandbox: Arc<dyn Sandbox>,
    pub desktop: Arc<DesktopLink>,
    pub trace: Arc<Trace>,
}

pub struct PlatformConfig {
    /// Tests only. Every ADE directory, the lock file and the Unix socket go under this root.
    /// Requires `instance_suffix`; `native` refuses one without the other.
    pub root_override: Option<PathBuf>,
    /// Tests only, 1 to 16 characters of [a-z0-9]. Appended to every name that does not live under a
    /// directory: the Windows pipe and stop event, the systemd unit, the launchd label and the Windows task.
    pub instance_suffix: Option<String>,
    /// Extra receivers of stage events (1.7).
    pub trace_sinks: Vec<Arc<dyn TraceSink>>,
    /// Tests only, with `root_override`. Supplies `Platform::paths` and the paths used by the
    /// native services (decision 25).
    pub paths_override: Option<Arc<dyn Paths>>,
    /// Tests only, with `root_override`. Supplies the executable the login-shell probe runs with
    /// `--ade-env-dump` in place of the core (5.3, decision 25).
    pub probe_exe: Option<PathBuf>,
}

/// The implementation for the OS this crate is compiled for.
pub fn native(config: PlatformConfig) -> Result<Platform, PlatformError>;

/// In-memory fakes of every trait for core and UI tests on any OS.
pub mod fake;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
```

Every implementation keeps these rules, and every caller may rely on them:

1. One `Platform` per process. Every trait object is `Send + Sync` unless its definition says otherwise; methods take `&self` and may be called from any thread unless a rule below says otherwise.
2. A method documented as *blocking* makes its caller wait at most the bound in its doc. Call it from `spawn_blocking` or a named thread, never from a tokio worker or the Tauri main thread. When an OS call outlives the bound, the caller gets `Timeout`, the call keeps running on the platform thread that owns it, and the method's doc says what may still happen afterwards (1.4.3, 1.5). Only `LocalIpc`, `IpcListener`, `IpcStream` and `CoreLifetime::stop_requested` are async (tokio).
3. Each terminal has two platform-owned threads: a reader that reads output and is the only caller of the core's `PtyOutput` sink (output, late results and the end, 1.4), and a control thread that finishes the spawn and runs resize and close, one at a time, in order. On Windows a third, short-lived thread makes the `ClosePseudoConsole` call (1.4.3). The sink must not block: it appends to the core's ring and returns. Resize and close never run on the reader thread or inside the sink. Microsoft asks for each pseudoconsole channel to be serviced on its own thread to avoid deadlock ([pseudoconsole session](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)), and ADE-9d's first hypothesis for the prototype's Windows timeout (11.1) includes output forwarding and a synchronous resize sharing one task.
4. A terminal's input has one owner. `PtyInput` is not `Clone` and its `write` takes `&mut self`; the core's single writer per terminal holds it (decision 7).
5. Dropping `PtyControl` starts the close sequence with no grace on the control thread and returns at once. Dropping a `ProcessTree` kills its unit; in session mode that means every member the platform can find (1.5.1). Nothing detaches silently.
6. Unix code between `fork` and `exec` makes only async-signal-safe calls (`setsid`, `ioctl(TIOCSCTTY)`, `dup2`, `write` to an already opened `cgroup.procs`, signal mask and disposition reset, `close_range` or `fcntl(F_SETFD)` for the descriptor rule of section 0) and does not allocate. One call there is not on POSIX's list: `proc_pidinfo` on macOS, a bare wrapper of one system call that the parent has already made once.
7. Timeouts are measured with `Instant` (monotonic).

### 1.2 Errors

```rust
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PlatformError {
    #[error("{what} is not supported on this OS")]
    Unsupported { what: &'static str },
    #[error("{what} not found: {detail}")]
    NotFound { what: &'static str, detail: String },
    #[error("permission denied: {what}: {detail}")]
    PermissionDenied { what: &'static str, detail: String },
    #[error("another adehq core is running (pid {pid:?}, endpoint {endpoint:?})")]
    AlreadyRunning { pid: Option<u32>, endpoint: EndpointAddress },
    #[error("invalid {what}: {reason}")]
    InvalidInput { what: &'static str, reason: String },
    #[error("path refused in S1: {reason:?}")]
    UnsupportedPath { reason: PathRefusal },
    #[error("path is {len} units long, the limit is {max}")]
    PathTooLong { len: usize, max: usize },
    #[error("runtime directory unavailable: {reason}")]
    RuntimeDirUnavailable { reason: String },
    #[error("could not contain the process tree: {reason}")]
    Containment { reason: String },
    #[error("{what} is closed")]
    Closed { what: &'static str },
    #[error("{what}: {reason}")]
    Conflict { what: &'static str, reason: String },
    #[error("{what} did not finish within {after:?}")]
    Timeout { what: &'static str, after: Duration },
    #[error("connection refused: {reason:?}")]
    PeerRejected { reason: PeerRejection },
    #[error("secret store is {state:?}")]
    SecretStore { state: SecretStoreState },
    #[error("{what}: the user declined")]
    UserDenied { what: &'static str },
    #[error("{op}: {source}")]
    Io { op: &'static str, #[source] source: std::io::Error },
    #[error("{op}: OS error {code:?}")]
    Os { op: &'static str, code: OsCode },
    /// Windows terminal input only (1.4.3): a cancelled write whose result is still unknown.
    #[error("terminal input: a write of {len} bytes has not settled")]
    InputUnsettled { len: usize },
    /// `durable_rename` only (4.8): `to` exists now, but its directory entry may not be durable.
    #[error("{path:?} was renamed but not made durable: {detail}")]
    NotDurable { path: PathBuf, detail: String },
    /// `publish_backup` only (4.9): the caller's write or verify step failed.
    #[error("backup {step} failed: {detail}")]
    Backup { step: &'static str, detail: String },
}

#[derive(Debug, Clone, Copy)]
pub enum OsCode { Errno(i32), Win32(u32), HResult(i32), OsStatus(i32) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefusal { NotAbsolute, NotUtf8, Unc, Device, DotComponent }
impl PathRefusal {
    /// The wire's reason, spelled out so a mechanical case conversion cannot produce "not_utf8":
    /// NotUtf8 "non_utf8", Unc "unc", Device "device", DotComponent "dot_component". NotAbsolute has
    /// none: ADE-9b maps it to `invalid_argument` (its 2.9).
    pub fn wire_reason(&self) -> Option<&'static str>;
}

impl PlatformError {
    /// Stable snake_case code: "unsupported", "not_found", "permission_denied", "already_running",
    /// "invalid_input", "unsupported_path", "path_too_long", "runtime_dir_unavailable", "containment",
    /// "closed", "conflict", "timeout", "peer_rejected", "secret_store", "user_denied", "io", "os",
    /// "input_unsettled", "not_durable", "backup". The set only grows.
    pub fn code(&self) -> &'static str;
}
```

`Containment` is fatal for a launch: the platform kills whatever it started and returns the error, so ADE never leaves running a process it could not stop; on Windows a failed job assignment is a launch error.

#### 1.2.1 What each code means to the core

The error section of `core-ipc.md` (2.9) holds the one mapping from these codes to wire codes; this table says only what each code means, so the two documents cannot disagree on the wire side.

| Platform code | Raised by | Meaning |
| --- | --- | --- |
| `unsupported` | `ProcessTree::signal`, `PtyControl::interrupt_foreground`, `Sandbox::wrap`, `Paths::durable_rename`, `sync_file`, `sync_dir` | this OS, or this file system, has no mechanism for the request (1.6, 4.8); for the two `Paths` calls, nothing was changed |
| `closed` | `PtyInput::write`, `PtyControl::resize`, `interrupt_foreground` | the terminal's close sequence has begun |
| `input_unsettled` | `PtyInput::write`, Windows only | the terminal's input is faulted: up to `len` bytes may or may not reach the child, and nothing more can be written (1.4.3) |
| `not_durable` | `Paths::durable_rename`, `publish_backup` | the file now exists under its new name, but the flush of its directory failed; 4.9 says what follows |
| `backup` | `publish_backup` | the caller's `write` or `verify` step failed; no backup was published and the migration must not start (4.9) |
| `timeout` | every bounded call | the bound passed; the method says what may still happen |
| `invalid_input`, `unsupported_path`, `path_too_long` | `PtySize::new`, `LaunchSpec` checks, `.cmd` quoting, `Paths` | the caller's value cannot be used; an `unsupported_path` reason reaches the wire only through `PathRefusal::wire_reason` |
| `not_found` | spawn (program or cwd), `Paths` | the named program, directory or path does not exist |
| `containment` | spawn | the child could not be contained and was killed |
| `conflict` | `set_autostart`, `start`, `bind`, `durable_rename` | the request clashes with the current state; `reason` says how |
| `already_running`, `runtime_dir_unavailable` | `acquire_instance`, `Paths::rendezvous` | the core cannot start (3.3) |
| `peer_rejected` | `accept`, `connect` | the peer failed the check of 2.4; the connection closes before any frame |
| `secret_store`, `user_denied` | `SecretStore` | the store's state, or the user's answer to a prompt (6.3) |
| `permission_denied`, `io`, `os` | any | the OS refused or failed; `op` names the call |

`Display` and `Debug` of every error carry the operation, the OS code and paths, never environment values, argument values, terminal bytes or secret bytes, so ADE-9b may log them as they are.

### 1.3 Shared types

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PtySize { /* cols, rows, pixel_width, pixel_height: u16, private */ }
impl PtySize {
    pub const COLS: RangeInclusive<u16> = 2..=500;
    pub const ROWS: RangeInclusive<u16> = 1..=500;
    /// InvalidInput outside COLS or ROWS.
    pub fn new(cols: u16, rows: u16, pixel_width: u16, pixel_height: u16) -> Result<Self, PlatformError>;
    pub fn cols(&self) -> u16;
    pub fn rows(&self) -> u16;
    pub fn pixels(&self) -> (u16, u16);
}
```

The range is the wire's (ADE-9b, terminal size bounds) and fits ConPTY's `COORD`, whose fields are `SHORT` ([COORD](https://learn.microsoft.com/en-us/windows/console/coord-str)). Pixel sizes reach Unix programs through `ws_xpixel` and `ws_ypixel`; ConPTY takes cells only, so on Windows they are dropped and `size()` reports 0 for them.

```rust
/// The complete environment of a child; nothing is inherited implicitly.
/// Names compare case-sensitively on Linux and macOS and case-insensitively on Windows (src/portable/env.rs).
pub struct Environment { /* ordered map */ }
impl Environment {
    pub fn new() -> Self;
    pub fn get(&self, name: &OsStr) -> Option<&OsStr>;
    /// Replaces an existing name that is equal under this OS's rule.
    pub fn set(&mut self, name: impl Into<OsString>, value: impl Into<OsString>);
    pub fn remove(&mut self, name: &OsStr);
    pub fn names(&self) -> impl Iterator<Item = &OsStr>;
    /// Whether `name` starts with ADE's reserved prefix `ADE_` in any letter case, on every OS
    /// (`ade_home` and `Ade_x` count on Linux too), so a name refused on one OS is refused on all.
    /// ADE-9b's refusal of caller names uses it.
    pub fn is_reserved(name: &OsStr) -> bool;
}

pub struct LaunchSpec {
    /// Absolute path. The platform never searches PATH; callers use Shells::resolve_program.
    pub program: PathBuf,
    /// argv[1..]. On Windows the platform builds the command line (1.5).
    pub args: Vec<OsString>,
    /// Absolute path of an existing directory.
    pub cwd: PathBuf,
    pub env: Environment,
    /// Opaque ADE ids (terminal id and generation) for traces and records.
    pub tag: String,
    /// None for an ordinary launch; ADE-228 sets it for an opted-in role (section 7).
    pub sandbox: Option<SandboxProfile>,
}
```

A child inherits only its PTY side or its own pipes, by the descriptor rule of section 0. S12 may add handles a role inherits on purpose (a capability descriptor) as a new `LaunchSpec` field; S1 has none.

```rust
/// Enough to recognise the same process later and never to signal a reused pid.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Decimal string: the Windows value exceeds JSON's safe integer range.
    pub started: String,
    /// `BootId::as_str` of the boot the process was seen in: a boot UUID, or "unknown".
    pub boot: String,
}

/// Decision 18. The only evidence of a reboot the platform gives.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BootId { Known(String), Unknown }
impl BootId {
    /// Known: the OS's UUID. Unknown: "unknown".
    pub fn as_str(&self) -> &str;
    pub fn parse(stored: &str) -> BootId;
    /// True only when both are Known and differ. Unknown on either side means "assume no reboot".
    pub fn proves_reboot_since(&self, earlier: &BootId) -> bool;
}
```

| | `started` | `boot` |
| --- | --- | --- |
| Linux | field 22, `starttime`, of `/proc/<pid>/stat`: clock ticks after boot ([proc_pid_stat(5)](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html)) | `/proc/sys/kernel/random/boot_id`, a UUID made once per boot ([random(4)](https://man7.org/linux/man-pages/man4/random.4.html)) |
| Windows | creation time from `GetProcessTimes`, in 100 ns units since 1601-01-01 UTC ([GetProcessTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes)) | `BootId::Unknown`, stored as "unknown". The boot time one can derive (system time minus `GetTickCount64`, [GetTickCount64](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64)) moves when the clock is set, so it proves nothing, and this contract found no documented per-boot identifier. Identity does not need one: pid plus creation time identify a process on their own |
| macOS | `pbi_start_tvsec` and `pbi_start_tvusec` from `proc_pidinfo(PROC_PIDTBSDINFO)`, as microseconds since the Unix epoch ([proc_info.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/proc_info.h), [libproc.h](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.h)) | sysctl `kern.bootsessionuuid`, a UUID per boot ([kern_sysctl.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_sysctl.c)) |

A live process matches a record when `pid`, `started` and `boot` are equal (on Windows `pid` and `started`). `ProcessSupervisor::boot_id()` (1.5) gives the current boot. The core never infers a reboot from wall-clock arithmetic: a reboot is proven only by `BootId::proves_reboot_since`, and `Unknown` disables every destructive path that depends on a reboot (decision 18). On Windows that is every such path, which costs nothing there, because Job Objects end a dead core's trees without one (1.5.2).

```rust
/// One tagged form for the wire (decision 6). The platform returns it; the core forwards it unchanged.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitStatus {
    /// Unix: exited with this code.
    UnixCode { code: u8 },
    /// Unix: ended by a signal. `name` is this OS's name for the number ("SIGTERM").
    UnixSignal { signal: i32, name: Option<String>, core_dumped: bool },
    /// Windows: the full 32-bit exit code.
    WindowsCode { code: u32 },
    /// Gone and its status cannot be read: not our child, recorded before a core restart,
    /// or not reaped within a bound.
    Unknown,
}
```

JSON: `{"kind":"unix_code","code":0}`, `{"kind":"unix_signal","signal":15,"name":"SIGTERM","core_dumped":false}`, `{"kind":"windows_code","code":3221225786}`, `{"kind":"unknown"}`. Signal numbers differ between Linux and macOS for some signals, so a record keeps the name the platform resolved where the process ran.

```rust
/// The wire's S1 signals (decision 5): INT, HUP, TERM, KILL. Mapping per OS in 1.6.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal { Interrupt, Hangup, Terminate, Kill }

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Containment {
    /// Linux under the systemd user unit: the cgroup's path below /sys/fs/cgroup. Its last component
    /// is derived from the tree's tag (terminal id and generation), so no later tree reuses the path.
    Cgroup { path: String },
    /// Linux without a systemd user manager, and macOS. `sid` is the session id (the root's pid);
    /// `tty` is the terminal's device for a PTY tree (Linux `tty_nr`, macOS `e_tdev`), None for a piped tree.
    Session { sid: u32, tty: Option<u64> },
    /// Windows. The job is unnamed and ends with the core's handle, so no id outlives the core.
    Job,
}
impl Containment {
    /// Cgroup and Job: true. Session: false (1.5.1). This is the kind's ability; whether one stop
    /// proved the unit empty is `UnitState::Empty` (1.5.1, "Evidence").
    pub fn proves_completeness(&self) -> bool;
}
```

### 1.4 PTY

```rust
pub trait PtySystem: Send + Sync {
    /// Blocking, bounded by 5 s; 1.4.3 says what a spawn past its bound may still do. Opens a PTY of
    /// `size`, starts `spec` as its first process inside a new containment unit, starts the reader and
    /// control threads, and returns once the child exists and is contained. `output` belongs to this
    /// spawn alone: the core passes a new sink for every generation (1.4.3, "Generation fence").
    fn spawn(&self, spec: &LaunchSpec, size: PtySize, output: Arc<dyn PtyOutput>)
        -> Result<PtyChild, PlatformError>;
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

pub enum OutputEnd { Eof, Failed(PlatformError), Abandoned }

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

pub trait PtyControl: Send + Sync {
    /// Blocking, bounded by 2 s. Never from the reader thread or from inside PtyOutput. After Timeout
    /// the sink receives exactly one `Settled::Resize` for this call (1.4.3).
    fn resize(&self, size: PtySize) -> Result<(), PlatformError>;
    /// The last size the OS accepted.
    fn size(&self) -> PtySize;
    /// Wire INT: the terminal's foreground process group (1.6).
    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError>;
    /// Blocking, bounded by grace + 4 s. The close sequence of 1.4.3. A second call waits for the first.
    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError>;
    /// Waits only for a sink call already in progress, which must not block. Ends this spawn's sink: when it returns, the
    /// platform is not inside a sink call and makes none afterwards, not even `closed`. Later output
    /// is read and dropped, and counted in the trace. Works in every state, `Wedged` included.
    fn detach_output(&self);
    fn state(&self) -> TerminalState;
}

pub enum Delivery {
    /// The OS delivered a signal.
    Sent,
    /// This OS has no such signal for the target; the caller writes this byte through its PtyInput
    /// (Windows INT: 0x03).
    AsInput(u8),
}

pub enum TerminalState {
    Open,
    /// Windows only: a write did not settle (1.4.3). Output still flows; input is over for good.
    InputFaulted { len: usize },
    Closing,
    Closed,
    /// An OS call of the close sequence has outlived its bound (1.4.3).
    Wedged { call: &'static str },
}
```

#### 1.4.1 Replies to terminal queries

The core's headless terminal emulator is the only source of replies to terminal queries (cursor position, device attributes), attached views or not; views suppress xterm.js's automatic replies, and replay never causes a reply (decision 7, ADE-9b). The platform does not scan output for queries and has no reply method. What it owes that design: output reaches the core's sink without waiting for any view; bytes the core's writer passes to `PtyInput::write` reach the child in order and within the `wait` it passes; and ADE never sets `PSEUDOCONSOLE_INHERIT_CURSOR`. With that flag, the pseudoconsole asks for the cursor position at start and the caller must answer on a background thread, or other pseudoconsole calls can hang ([CreatePseudoConsole, remarks](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole)). portable-pty 0.9.0 sets it, and ADE-9d ranks an unanswered query first among the possible causes of the prototype's Windows timeout (11.1); that ranking comes from the code mechanism, not from a log line.

#### 1.4.2 Per OS

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Create | the master by opening the multiplexer `/dev/ptmx` with `O_RDWR \| O_NOCTTY \| O_CLOEXEC`, which is what `posix_openpt` opens, though its page lists only the first two flags; `grantpt`, `unlockpt`, then the slave through `ioctl(master, TIOCGPTPEER, O_RDWR \| O_NOCTTY \| O_CLOEXEC)` (Linux 4.13), so neither descriptor exists without close-on-exec; glibc's `openpty` takes no flags ([posix_openpt(3)](https://man7.org/linux/man-pages/man3/posix_openpt.3.html), [TIOCGPTPEER(2const)](https://man7.org/linux/man-pages/man2/TIOCGPTPEER.2const.html), [pty(7)](https://man7.org/linux/man-pages/man7/pty.7.html)); the child through `std::process::Command` with `pre_exec`: `setsid`, `TIOCSCTTY`, stdio on the slave, join the terminal's cgroup (1.5) | two pipe pairs. ADE's ends are overlapped named-pipe handles (random name, one instance, `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, a DACL for the user's SID only); ConPTY's ends are synchronous handles, because `CreatePseudoConsole` restricts `hInput` and `hOutput` to synchronous I/O ([CreatePseudoConsole](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole)). Anonymous pipes cannot serve ADE's ends: they do not support overlapped I/O, and `WriteFile` to a full one does not return until the reader makes room ([anonymous pipe operations](https://learn.microsoft.com/en-us/windows/win32/ipc/anonymous-pipe-operations)). Then `CreatePseudoConsole` with flags 0 and `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT`, `CREATE_UNICODE_ENVIRONMENT` and an attribute list holding `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` and `PROC_THREAD_ATTRIBUTE_JOB_LIST` ([UpdateProcThreadAttribute](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)). ADE closes ConPTY's pipe ends after the child starts, so a closed session shows up as a broken pipe ([pseudoconsole session](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)) | `openpty`, then `fcntl(FD_CLOEXEC)` on both descriptors at once (section 0 covers the window between); the child as on Linux, without cgroups ([openpty(3)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/openpty.3.html), [Darwin pty(4)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man4/pty.4)) |
| Child's standard handles | the slave on 0, 1 and 2 | none from ADE: `bInheritHandles = FALSE`, and `STARTF_USESTDHANDLES` with `INVALID_HANDLE_VALUE` in all three, as portable-pty 0.9.0 does ([psuedocon.rs](https://docs.rs/crate/portable-pty/0.9.0/source/src/win/psuedocon.rs)). W1 (ADE-276) changed this from leaving the flag off: without it, a child can take over the parent's own standard handles, so a core whose handles are redirected (a test harness, a log file) would send the child's output there instead of to the pseudoconsole, which is the case portable-pty's comment describes. With invalid values, the console the pseudoconsole attribute attaches gives the child its handles; `pty_round_trip` on the hosted Windows job shows that the fixture reads its stdin and that its stdout write arrives | the slave on 0, 1 and 2 |
| Input (`PtyInput::write`) | the master is non-blocking; `write` writes what fits and polls for `POLLOUT`, and on a wake pipe that close uses, until `wait` passes | one overlapped `WriteFile` at a time on ADE's input end, from a buffer the `PtyInput` owns; when `wait` passes, `CancelIoEx` and then `GetOverlappedResultEx` give the count once the operation completes ([CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func), [GetOverlappedResultEx](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getoverlappedresultex)); 1.4.3 gives the outcomes | as on Linux |
| Output | the reader polls the non-blocking master and its wake pipe. Once every slave descriptor is closed, a master read fails (`EIO` on Linux) or returns 0; the platform reports either as `OutputEnd::Eof` (`pty_eof_after_exit` checks this on LX) | overlapped `ReadFile` on ADE's output end; a broken pipe is `Eof`. The pseudoconsole keeps its output open after its last client exits, so the end of file is ADE's doing: once the root has exited, the job's `ActiveProcesses` reads 0 and no output has come for 250 ms, the control thread starts the closer (1.4.3), the console host writes its last frame and closes its end, and the reader reports `Eof`. Output that arrives in those 250 ms restarts the wait | as on Linux; `pty_eof_after_exit` will check it on a Mac |
| Resize | `TIOCSWINSZ`; the foreground group gets `SIGWINCH` ([TIOCSWINSZ(2const)](https://man7.org/linux/man-pages/man2/TIOCSWINSZ.2const.html)) | `ResizePseudoConsole` ([ResizePseudoConsole](https://learn.microsoft.com/en-us/windows/console/resizepseudoconsole)) | `TIOCSWINSZ` ([Darwin tty(4)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man4/tty.4)) |
| Bytes | as the child writes them | UTF-8 with VT sequences in both directions ([CreatePseudoConsole](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole)) | as the child writes them |

ADE writes its own small spawn path on all three systems over `libc` and `windows-sys` instead of using portable-pty. portable-pty 0.9.0 (released 2025-02-11, crates.io) calls `CreateProcessW` with the fixed flags `EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`, so a Job Object cannot be attached at creation ([psuedocon.rs](https://docs.rs/crate/portable-pty/0.9.0/source/src/win/psuedocon.rs)), and its Unix spawn sets up the session in its own `pre_exec` with no hook to join a cgroup before `exec` ([unix.rs](https://docs.rs/crate/portable-pty/latest/source/src/unix.rs)). It also sets the inherit-cursor flag and waits for exit without a bound. portable-pty stays the reference implementation to read.

#### 1.4.3 Close, and what a call past its bound may still do

`PtyControl::close(grace)` runs one sequence on the terminal's control thread. `ProcessTree::stop` on a PTY tree runs the same sequence; the two calls are equivalent.

1. **Hangup.** State `Closing`. From here `resize` and `interrupt_foreground` return `Closed`, and `PtyInput::write` follows the input rules below. A resize already running finishes first, within its own 2 s bound. Unix: `SIGHUP` to every member of the unit (1.5); the master stays open, so the reader keeps draining. Windows: the control thread starts a closer thread that calls `ClosePseudoConsole`, which sends `CTRL_CLOSE_EVENT` to each client still connected; clients may keep writing until they disconnect ([ClosePseudoConsole](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)). The control thread does not wait for that call; it goes on to step 2.
2. **Grace.** Wait up to `grace` for the root to exit and, where containment can prove it, for the unit to empty.
3. **Kill.** If anything is left, kill the unit (1.5) and wait up to 2 s for the root's status and an empty unit.
4. **Drain.** The reader reads until end of file, or for at most 1 s more; then the platform closes the master (Unix) or ADE's pipe ends (Windows), joins the reader, and the sink gets `closed` once, unless `detach_output` came first.
5. **Closed.** Every handle the control thread owns is released, and `close` returns a `StopReport` (1.5) with the root's own exit status and the unit's state as read after step 3.

The forced stop never depends on `ClosePseudoConsole`. Before Windows 11 24H2, that call may wait until the output pipe is drained or closed, and Microsoft advises not calling it on the thread that reads the output ([ClosePseudoConsole](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)). Here it runs on the closer thread while the reader drains on its own thread and the control thread kills the job and closes ADE's pipe ends on its own schedule, so steps 3 to 5 keep their bounds even if the call never returns. Closing the output pipe is also what ends the call's wait on those builds. The closer thread owns the pseudoconsole handle until the call returns; if it has not returned when step 5 is reached, `close` still returns its `StopReport` and the terminal's state stays `Wedged { call: "ClosePseudoConsole" }` until it does.

Input during and after close:

- Unix: a `write` in progress is woken through the wake pipe. It returns the count the OS has taken in this call if that is above 0, otherwise `Closed`; later calls return `Closed`.
- Windows: the `PtyInput` owns one pending `WriteFile` at a time, its buffer and its `OVERLAPPED`, until the OS completes it. When `wait` passes, or close begins, the platform calls `CancelIoEx` and waits up to 100 ms for the completion. Microsoft says a cancelled operation can still complete normally, because the cancel may come too late, and that the caller must read the completion status to know which happened ([CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func)). The outcomes:
  - It completes, cancelled or not: `write` returns the exact count from `GetOverlappedResultEx`, which may be the whole buffer. A success that races the cancel is therefore reported as written, and the caller never sends those bytes again; a partial count is a prefix.
  - It completes with nothing taken: 0 before close, `Closed` after close began.
  - It has not completed within those 100 ms: `write` returns `InputUnsettled { len }`, the state becomes `InputFaulted { len }` (or stays `Closing`), and every later `write` returns `InputUnsettled` with the same `len`. The terminal's input is over: the core closes the terminal. When the OS completes the operation, the reader delivers `Settled::Input { written, len }` before `closed`. If it never completes before the drain ends, no settlement comes, and the core treats those `len` bytes as possibly written. The buffer and `OVERLAPPED` are freed only after completion; if `PtyInput` is dropped first, the control thread keeps them, and a write that never completes keeps at most 64 KiB until the core exits.
  - ADE-9b's `written` accounting (its terminal input operation) takes the returned counts as they are, and a settled count when one arrives.

When an OS call does not return within its bound:

- `spawn` returns `Timeout`, and the spawn continues on the control thread. If the child appears afterwards, the platform kills its unit, closes the PTY, releases everything, calls the sink's `closed(OutputEnd::Abandoned)` and traces `SpawnAbandoned`. The reader starts calling the sink only after `spawn` has returned Ok; output read before that is held (reading pauses at 64 KiB held), and an abandoned spawn's held output is dropped, so the sink of an abandoned spawn never receives `bytes`. Nothing the caller holds refers to that child.
- `resize` returns `Timeout`. The call may still take effect. A later `resize` waits behind it, and only the newest pending size is applied. Each call that returned `Timeout` gets exactly one `Settled::Resize`, in order: `applied: true` with the size the OS accepted, or `applied: false` when the call failed or a newer size replaced it. `size()` reports the last size the OS accepted. The core reconciles by treating the newest `applied: true` size, or the newest size that returned Ok, as the terminal's size.
- `close` returns `Timeout` with state `Wedged { call }` when one of its OS calls has not returned within `grace + 4 s`. The control thread finishes the sequence once the call returns, then traces `CloseEnd`; `tree.wait()` reports the root's exit as soon as it is known. What the core shows meanwhile is ADE-9b's decision.

Generation fence. A terminal's output, late results and end belong to the spawn that produced them. The core passes a new `PtyOutput` for every spawn (every generation) and calls `detach_output` on the old spawn before it publishes that generation's final sequence. After `detach_output` returns, nothing more from the old spawn reaches the core: not output still in the pipe after a wedged close, not a `Settled` result, not `closed`. The reader keeps reading and dropping, so the old child never blocks on a full pipe, and the trace records the dropped byte count as `DroppedAfterDetach`. A new spawn's sink never receives anything from an old one, because each reader holds only its own spawn's sink. An abandoned spawn (above) is fenced the same way: its sink never receives `bytes`.

On successful spawn the reader waits behind a gate. `spawn` opens it as its last step, after emitting its trace events and building the `PtyChild` (decision 24).

### 1.5 Process trees

```rust
/// One containment unit: the first process (the root) and everything it starts.
pub trait ProcessTree: Send + Sync {
    fn identity(&self) -> &ProcessIdentity;
    fn containment(&self) -> &Containment;
    /// Blocking, bounded by 1 s. Live members, the root included while it lives. Past the bound:
    /// what was found so far, with `complete: false`.
    fn members(&self) -> Result<Members, PlatformError>;
    /// To every member, mapped per 1.6.
    fn signal(&self, signal: Signal) -> Result<(), PlatformError>;
    /// The root's exit status, without blocking.
    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError>;
    /// Blocking up to `timeout`: the root's exit status.
    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError>;
    /// Blocking, bounded by 1 s: whether anything of the unit still lives. The root can exit first.
    /// May be called again after a stop to clear an earlier `Unknown`.
    fn unit(&self) -> Result<UnitState, PlatformError>;
    /// Blocking, bounded by grace + 4 s. Piped tree: `first` (Hangup or Terminate) to every member, up to
    /// `grace` for the unit to empty, then Kill. PTY tree: the close sequence of 1.4.3, whose first
    /// step is the hangup. Idempotent. Timeout or any other error means the stop proved nothing.
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError>;
    /// What the core stores so a restarted core can find survivors (1.5.2).
    fn record(&self) -> Result<RecordedTree, PlatformError>;
}

pub struct Members { pub processes: Vec<ProcessIdentity>, pub complete: bool }

pub enum UnitState {
    /// Proven empty by a complete check made after the stop: the cgroup's `cgroup.events` reads
    /// `populated 0` (which covers its whole subtree), or the job's `ActiveProcesses` is 0.
    Empty,
    /// Proven: this many members live (cgroup or job).
    Live { members: usize },
    /// Session mode: nothing found, which does not prove the unit is empty; on macOS the proof of
    /// 1.5.1 failed or did not finish.
    NoneFound,
    /// macOS session mode: the proof of 1.5.1 holds. The terminal's session, its kept groups and
    /// every member any check has seen are gone; a process that left the session while no check
    /// saw it may still live, so this does not prove the unit empty.
    SessionEmpty,
    /// Session mode: these members were found.
    Found { members: Vec<ProcessIdentity> },
    /// The check could not finish: it timed out, an OS call failed, or the unit was still being
    /// killed when the bound passed. Proves nothing.
    Unknown { reason: &'static str },
}
impl UnitState {
    /// True only for Empty, never for SessionEmpty. The single test behind the core's `none`
    /// (decision 16).
    pub fn proves_empty(&self) -> bool;
}

pub struct StopReport {
    /// The root's own status, recorded when it exited, before or during the stop. Unknown only when
    /// the root could not be reaped within the bound.
    pub root: ExitStatus,
    /// True when the platform had to kill.
    pub forced: bool,
    pub unit: UnitState,
}

pub trait ProcessSupervisor: Send + Sync {
    /// Blocking, bounded by 5 s. A child with pipes instead of a PTY (Git, a client's JSON-RPC server,
    /// the shell probe of 5.3), in its own containment unit, with no console window on Windows.
    fn spawn_piped(&self, spec: &LaunchSpec, stdio: PipedStdio) -> Result<PipedChild, PlatformError>;
    /// Blocking, bounded by 5 s. After a core restart: for each record, the live processes that
    /// provably belong to it (1.5.2).
    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError>;
    /// Kills one survivor only if it is still that process (1.5.2). Takes only an `exact` entry;
    /// `related` entries are bare identities and cannot be passed.
    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError>;
    /// The calling process.
    fn current(&self) -> Result<ProcessIdentity, PlatformError>;
    /// The current boot (1.3, decision 18). Linux and macOS: Known; Windows: Unknown.
    fn boot_id(&self) -> BootId;
    /// The OS user this process runs as; equal to `PeerIdentity::user` of a same-user peer (2.2).
    fn current_user(&self) -> UserId;
    /// The free function of the same name (1.5.4), which it calls unless a fake answers "cannot tell".
    fn processes_in(&self, dir: &CanonicalPath) -> Option<Vec<ProcessIn>>;
}

/// false: the stream goes to the null device.
pub struct PipedStdio { pub stdin: bool, pub stdout: bool, pub stderr: bool }

pub struct PipedChild {
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Option<Box<dyn Read + Send>>,
    pub stderr: Option<Box<dyn Read + Send>>,
    pub tree: Box<dyn ProcessTree>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedTree {
    pub tag: String,
    /// Kind and id of the unit.
    pub containment: Containment,
    pub root: ProcessIdentity,
    /// Members seen when the record was taken, with their start times.
    pub members: Vec<ProcessIdentity>,
}

pub struct Survivors {
    pub tag: String,
    /// Live processes whose identity equals a recorded root or member exactly. The only ones
    /// `kill_survivor` accepts.
    pub exact: Vec<ExactSurvivor>,
    /// Live processes tied to the record only by session or terminal number and start time. Such
    /// numbers can be reused after a crash, so these are evidence for `possible`, never for a kill.
    pub related: Vec<ProcessIdentity>,
    /// True only when the check finished and left out or skipped no process; an empty complete
    /// answer needs `populated 0`, a proven-absent cgroup or `ActiveProcesses` 0 (1.5.2).
    pub complete: bool,
}
/// Made only by `find_survivors`. It has no `Deserialize`, so it cannot come from the store or the
/// wire.
pub struct ExactSurvivor { /* private: the identity and the record's tag */ }
impl ExactSurvivor {
    pub fn identity(&self) -> &ProcessIdentity;
    pub fn tag(&self) -> &str;
}
pub enum KillOutcome { Killed, AlreadyGone, NotSameProcess }
```

The core starts Git and every other child through `spawn_piped` or `PtySystem::spawn`, never through `std::process::Command` directly. On Windows a console program started by a GUI-subsystem core opens a console window unless it gets `CREATE_NO_WINDOW` ([process creation flags](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags)), and that flag is OS code. A piped Windows child inherits exactly its three pipe ends: `bInheritHandles = TRUE` with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` naming those handles and nothing else ([UpdateProcThreadAttribute](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)). The listed handles must be inheritable, so the platform sets `HANDLE_FLAG_INHERIT` on them only while it holds its spawn lock around that one call (section 0); a concurrent spawn of another child cannot pick them up.

Windows command lines: the platform quotes `args` by the Microsoft C runtime rules (`src/portable/win_cmdline.rs`, unit-tested on Linux). A `.cmd` or `.bat` program is parsed by `cmd.exe`, whose rules differ; the platform runs it as `<system directory>\cmd.exe /d /s /c "<line>"`, with the system directory from `GetSystemDirectoryW` rather than `%ComSpec%`, which the child's environment could point elsewhere ([GetSystemDirectoryW](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemdirectoryw)). Each argument is quoted when it is empty, ends in a backslash or holds anything but letters, digits and `#$*+-./:?@\_` (non-ASCII letters included), with trailing backslashes doubled inside the quotes as for the C runtime. An argument, or a program path, holding `"`, `%`, `!`, a carriage return or a line feed returns `InvalidInput`, because `cmd.exe` expands `%` and, with delayed expansion, `!` even inside quotes, and a quote or a line break would end the argument early. Running batch files through `cmd.exe` with their own quoting, and refusing what cannot be quoted, follows the fix Rust's standard library made in 1.77.2 after CVE-2024-24576 ([Rust security advisory](https://blog.rust-lang.org/2024/04/09/cve-2024-24576/)). npm installs agent CLIs as `.cmd` shims. The core starts what such a file stands for, Node on the package's script or the package's own program, so those clients do not take this path (accounts.md 2.1); the rule above is the same for every command file that does. A command line the owner configured, such as a chained status line, runs through `hook_shell_command` in the same shape, `cmd.exe /D /S /C "<command>"`: `/S` takes off the outer pair only, so a quoted program path with a space stays whole. A command that already starts with two quotes and ends with one is passed on as it is.

Reaping has one owner per tree: a waiter on the tree's control thread. Linux polls a pidfd and then reaps that pid with `waitid`; Windows waits on the process handle; macOS waits with `kqueue` (`EVFILT_PROC`, `NOTE_EXIT`) and then `waitpid` on that pid. The waiter records the status once; `try_wait`, `wait`, `stop`, `close` and `record` read the recorded value, so concurrent calls never race to reap. When the root exits before the platform escalates, its own status is kept in `StopReport::root`, whatever the platform does to other members afterwards.

#### 1.5.1 Per OS

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Unit | Under the systemd user unit (3.3): one cgroup per terminal or piped child below the core's delegated cgroup (`Delegate=yes`, `DelegateSubgroup=core`, the latter since systemd 254) ([systemd.resource-control](https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html)). The child joins it in `pre_exec` by writing to a `cgroup.procs` descriptor opened before `fork`, and also gets its own session ([setsid(2)](https://man7.org/linux/man-pages/man2/setsid.2.html)). Without a systemd user manager (development, containers): session mode | One Job Object per terminal or piped child, attached at creation through `PROC_THREAD_ATTRIBUTE_JOB_LIST`, with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and neither breakaway limit. Children of a job's process join the job by default, and jobs nest since Windows 8, so a client that uses jobs of its own still works ([Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects), [nested jobs](https://learn.microsoft.com/en-us/windows/win32/procthread/nested-jobs), [limit flags](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information)). Only the core holds the job handle | session mode: its own session and process group per child (`setsid`) |
| Members | cgroup mode: `cgroup.procs` of the terminal's cgroup and of every cgroup below it, because `cgroup.procs` lists only a cgroup's own members and a process with write access can create and move into a child cgroup ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)); complete within the scope stated under "Evidence" below. Session mode: every process whose `/proc/<pid>/stat` session field (6) equals `sid`, or whose parent (field 4) is a member, started at or after the root in the same boot ([proc_pid_stat(5)](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html)); not complete | `QueryInformationJobObject` with `JobObjectBasicProcessIdList`, retried with a larger buffer until the list is whole ([QueryInformationJobObject](https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-queryinformationjobobject)); complete. A listed process can end and its pid be reused before ADE opens it, so each pid is opened and kept only when `IsProcessInJob` on that handle says it is in the tree's job ([IsProcessInJob](https://learn.microsoft.com/en-us/windows/win32/api/jobapi/nf-jobapi-isprocessinjob)); `members`, `unit`, the tree's record and `find_survivors` for a live tree all read it that way | from `proc_listallpids` and `proc_pidinfo(PROC_PIDTBSDINFO)` ([libproc.h](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.h), [libproc.c](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c), [proc_info.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/proc_info.h)): processes whose controlling terminal `e_tdev` is the terminal's device, whose group `pbi_pgid` is a known group, or whose parent `pbi_ppid` is a member, started at or after the root; taken before each signal; not complete |
| Who escapes | cgroup mode: nobody leaves the service unit; moves inside ADE's delegated subtree are scoped below. Session mode: see below | nobody: no breakaway is allowed | see below |
| Terminate, hangup, interrupt | to the process group, then to every member ([kill(2)](https://man7.org/linux/man-pages/man2/kill.2.html)) | 1.6 | to the group and to every member found ([killpg(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/killpg.2.html)) |
| Kill | write `1` to `cgroup.kill`, which kills the subtree and handles concurrent forks; session mode: `SIGKILL` to the group and to each member found | `TerminateJobObject(job, 1)` ([TerminateJobObject](https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-terminatejobobject)) | `SIGKILL` to the group and to each member found whose identity still matches |
| Root exit | `pidfd_open` (Linux 5.3) polled for exit, then `waitid` for the status; signals to the root go through `pidfd_send_signal`, so a reused pid is never hit ([pidfd_open(2)](https://man7.org/linux/man-pages/man2/pidfd_open.2.html), [pidfd_send_signal(2)](https://man7.org/linux/man-pages/man2/pidfd_send_signal.2.html), [waitid(2)](https://man7.org/linux/man-pages/man2/waitid.2.html)) | `WaitForSingleObject` on the process handle, then `GetExitCodeProcess` ([WaitForSingleObject](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitforsingleobject), [GetExitCodeProcess](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getexitcodeprocess)) | `kqueue` with `EVFILT_PROC` and `NOTE_EXIT` ([kqueue(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/kqueue.2.html)), then `waitpid` |
| Unit empty | `cgroup.events` shows `populated 0`, which is 0 only when no process lives in the cgroup or any cgroup below it ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html), "[Un]populated Notification"); session mode can only report `NoneFound` | A piped or PTY stop reports `Empty` only when the root exit is recorded, `JobObjectBasicAccountingInformation` reads `ActiveProcesses` 0, and every observed job member's process handle has signaled. The stop collects handles at each poll and again before terminating the job. It checks each opened handle against the job to fence PID reuse, retains unsignaled handles across both phases, and closes them when they signal. Each poll retries unresolved PIDs even after they disappear from the list, dropping an entry when its PID is gone or now belongs to a process outside the job and keeping access denials and other lookup errors outstanding. An incomplete proof within grace and `KILL_WAIT` yields `Live` or `Unknown`. Standalone `unit()` still reads job accounting. It checks listed members while the count stays positive and reports `Unknown` if the bound expires without a live member or a zero count. A piped console program started with `CREATE_NO_WINDOW` gets a console host, `<system directory>\conhost.exe`, inside the job. `unit()` waits within its bound for console hosts and, after the root exits, for members whose image query is inconclusive. A confirmed live non-host makes the unit `Live` immediately. At the bound, `unit()` counts every observed live member. A terminating process can leave the job count before its handle signals, and a process that has ended can still be counted while references remain ([job accounting](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information)). | `SessionEmpty` only by the proof below, after the root is reaped; otherwise `NoneFound`; never `Empty` |
| When the core dies | systemd kills what is left in the unit's control group, delegated sub-cgroups included (3.3) | the core's job handles close with it and `KILL_ON_JOB_CLOSE` ends every tree | the PTY masters close and each session gets `SIGHUP`; descendants that ignore it or left the session survive. launchd kills only processes in the agent's own process group when the job dies (`AbandonProcessGroup` in launchd.plist(5), 1.5.3), and ADE's children have their own groups |

Session mode, what can and cannot be proven. A process that only double-forks keeps its session and its controlling terminal, so it is still found. A process that calls `setsid` leaves both; it is found only while its parent is a member, through the parent link, and once that parent has exited nothing the OS keeps ties it to the terminal. The platform then reports what it found (`complete: false`) and never guesses from names or commands. On Linux this mode applies only without a systemd user manager; on macOS it is the only mode (12.1).

The proof of an empty session on macOS (Mac-3). macOS has no cgroup, but its kernel keeps every session and process group as an object, keeps a process in its group until its parent reaps it, and never gives a new process a pid that is still the id of a process, a process group or a session ([kern_fork.c], `forkproc`). Each macOS tree keeps what any check of it has seen: the identity (pid and start time) of each member, and each member's process group and session, the root's own included (both are the root's pid, from `setsid` at spawn). `unit()` and the stop report `SessionEmpty` only when a check that found no member is followed, within the same bound, by all of these steps, in this order:

1. The root has been reaped, so its status is recorded and nothing of it is left as a zombie.
2. No member any check has seen is alive with the same start time. A member that later calls `setsid` or `setpgid` is still caught by its identity while it lives.
3. Two full listings (`proc_listallpids`), one after the other, find no process whose `getsid` is one of the kept sessions. `getsid` makes no permission check ([kern_prot.c], `getsid`), so a process of another user in the session, such as a `sudo` child, counts too. A pid that has ended answers `ESRCH` and is skipped; any other error proves nothing.
4. `killpg(group, 0)` fails with `ESRCH` for every kept group. The kernel answers `ESRCH` only when it finds no such group ([kern_sig.c], `killpg1`, through `pgrp_find`); a group that still holds an unreaped zombie, or only processes this user may not signal, answers `EPERM` and proves nothing. A process leaves its group only when it is reaped ([kern_exit.c], `pgrp_leave_locked` in the reap path), so an empty answer covers zombies too.

Any failed step, a step past the bound included, leaves `NoneFound`. A stop that has found no member checks again for up to 200 ms (`EMPTY_PROOF_SETTLE`), so that zombies launchd has not reaped yet do not decide the answer.

Event: on macOS a Claude session was marked not resumable after every clean exit, because session mode never proved a unit empty (#37).

What a kept tree holds (ADE-636, ADE-645). A macOS unit is never proved empty, so the core keeps the tree of each ended terminal, and of each Git write that failed, until it restarts. A tree whose root is reaped holds no descriptor once its terminal is closed, and a piped child's holds none and no thread, whether a stop was asked for or not: the exit watch (`kqueue`) goes when the status is recorded, and the control thread's wake socket goes with the stop, the last command that thread takes. The thread of a piped child that nobody has asked to stop ends at the reap and takes the socket with it; a later stop, or the drop of the tree, does the same work on a short thread of its own. Both take the one sending end under its lock, so a stop asked for at that moment is not lost. The identity, the members seen, the session and the terminal's variables stay, so `unit()`, `contains_started_with` and the stop answer as before. The event it stops: in a long run of the core terminals end by the hundred and Git writes fail, two descriptors would stay open for each, and past the limit neither a new terminal nor a connection (2.2) gets one.

| Race | What the proof does |
| --- | --- |
| A member moves to a new group with `setpgid` after the last check | it stays in a kept session; step 3 finds it |
| A member that a check has seen calls `setsid` later | step 2 finds it by its identity while it lives |
| A member calls `setsid`, and its parent ends before any check sees the new process | nothing the OS keeps ties it to the unit; outside the proof, below |
| A zombie of the unit is not reaped yet | its group answers `EPERM`; no proof until it is reaped |
| A group or session id is reused | the kernel gives no new process an id that a live group or session holds; a later unrelated group or session with the same id can only make the proof fail |
| A pid is reused by another process | step 2 compares start times; a reused pid that leads a new session or group can only make the proof fail |
| A member forks and ends between a listing and its `getsid` | its child is in the second listing; a process that does it again during the second listing, in a group no check has seen, is outside the proof |

The scope of `SessionEmpty`, and why it is not `Empty`. The proof covers every process that stays in the terminal's session or that a check has seen. It does not cover a process that leaves the session with `setsid` while no check sees it and whose parent then ends, nor a process that keeps forking and ending faster than a listing. That case is an ordinary one: an agent starts a dev server or a file watcher in the background, detached into its own session (for example a child started with Node's `detached: true`), and exits. The core's `none` lets it remove a worktree, hand a role over, relaunch an agent after a crash and delete old records (core-ipc 4.4.8, 4.5.10, 6.6); with `Empty` it would decide that nothing runs in the folder while something does. The agent itself stays in the terminal's session, so `SessionEmpty` answers exactly whether the agent still runs, not whether anything it started still runs. `proves_empty()` is false for it, and the core keeps `possible` (the evidence table below). Linux and Windows never report `SessionEmpty`. 12.1 (c) is the way to close the gap.

A detached helper that carries the terminal's variables (Mac-3). The core starts each terminal with `ADE_TERMINAL_ID` and `ADE_GENERATION` in its environment, and a macOS tree keeps both values from its `LaunchSpec`. When the proof holds for such a tree, `unit()` and the stop then read, for each process of the same user that started after the root, the variables it was started with (`sysctl` `KERN_PROCARGS2`). A process that carries both values is reported as a member: the answer is `Found`, not `SessionEmpty`, and the stop does not signal it. The process's unique id (`PROC_PIDUNIQIDENTIFIERINFO`, `p_uniqueid`) is read before and after its variables, so a pid reused between the two reads is not taken for it. The variables find such a helper; they never prove a unit empty: an Apple platform program (`/bin/sh`, `tail`) hides them, and a program can start a child without them. A read that fails or passes the bound leaves `SessionEmpty`.

Sources read on 2026-12-24: [kern_fork.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_fork.c), [kern_sig.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_sig.c), [kern_prot.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_prot.c), [kern_exit.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_exit.c), [kill(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/kill.2.html).

Cgroup mode, the scope of "complete". A process moves to another cgroup by writing its pid to the `cgroup.procs` file of the common ancestor of the source and destination, and needs write access to that file ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html), "Delegation Containment"). systemd hands the user the unit's delegated subtree, so a process of the same user can move itself between cgroups inside it, into another terminal's cgroup or the core's, but never out of the service unit. Cgroups a process creates below its own terminal's are covered: the member list walks them, `populated` counts them and `cgroup.kill` reaches them. A deliberate move into another terminal's cgroup is outside the guarantee. It needs the same rights as killing the core or deleting the worktree outright, and protecting against such a process is the sandbox's job (S2, S12), not containment's; coding agents, shells and Git do not write cgroup files.

Evidence for the core's survivor state (decision 16). The core's `none` rests on one test, `UnitState::proves_empty()`, applied to a `UnitState` read after the stop:

| What the platform returned for the tree | Survivor state | It clears to `none` when |
| --- | --- | --- |
| `stop` or `close` returned Ok with `unit: Empty` (cgroup or job) | `none` | |
| `Live` | `possible`, members live | a later `unit()` returns `Empty` |
| `NoneFound` or `Found` (session mode), after a normal end too | `possible` | a proven reboot (`BootId::proves_reboot_since`); session mode never proves a unit empty |
| `SessionEmpty` (macOS, the proof above), after a normal end too | `possible` | a proven reboot; a process that detached while no check saw it may still run |
| `Unknown`, `Timeout`, `Wedged`, or any error from `stop`, `close` or `unit`, a failed `cgroup.kill` or `TerminateJobObject` included | `possible` | a later `unit()` on the same tree returns `Empty`, or `find_survivors` on its record returns `complete: true` with no `exact` and no `related` process; or a proven reboot |

Dropping a `ProcessTree` repeats the kill but proves nothing by itself. Recovery is fenced by generation: `find_survivors` and `kill_survivor` work from the record of one generation, kill only `exact` entries, and in session mode leave out of `related` the processes of other units the running platform instance started; a tree the running instance still holds is answered from that live tree, and no answer that left a process out is complete (1.5.2). The same fence covers Git (decision 16): a Git command started through `spawn_piped` is a tree like any other, and its state follows this table, so the core removes or rewrites no checkout while that tree is `possible`.

#### 1.5.2 Recovery after a core restart (decision 8)

The core stores `record()` in its store at spawn and at close, and may refresh it while the terminal runs (ADE-9b picks the interval). Each refresh replaces the member list. The stored form is the serde form of `RecordedTree`:

```json
{"tag":"term_01J…:3","containment":{"kind":"session","sid":48211,"tty":34817},
 "root":{"pid":48211,"started":"1765185600123456","boot":"6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9"},
 "members":[{"pid":48230,"started":"1765185603000001","boot":"6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9"}]}
```

`find_survivors` per containment:

- `Cgroup`: an answer is complete and empty only on positive evidence that nothing of the unit lives: the recorded cgroup's `cgroup.events` reads `populated 0` ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html#un-populated-notification)), or the cgroup is proven absent, because opening its generation-specific directory fails with `ENOENT` and the kernel removes only a cgroup with no children and no live processes. Under the systemd unit a crashed core's unit is stopped, its processes killed, before the restart (3.3). While `populated` reads 1 the answer is never empty: every process found in the subtree is listed, in `exact` when its identity is recorded and in `related` otherwise (in a cgroup named for that generation, nothing else can be), and if the walk found no process, skipped a cgroup or a process, failed a read or passed its bound, `complete` is false.
- `Job`, a job this platform instance still holds: answered from the live handle by 1.5.1's rule, complete and empty only when `ActiveProcesses` reads 0; while it reads more, every process the job lists is in `exact` or `related`, and a list shorter than the count is `complete: false`.
- `Job`, after a restart: the job was unnamed and its last handle closed with the old core, and with `KILL_ON_JOB_CLOSE` "closing the last job object handle terminates all associated processes" ([Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)); with no breakaway allowed, no member could leave. The platform still opens each recorded identity: any that matches exactly is in `exact`, since it may still be ending. Complete.
- `Session`: a live process whose identity matches a recorded root or member exactly goes to `exact`. A process in the recorded session (Linux: the session field equals `sid`; macOS: `e_tdev` equals the recorded terminal device) that started at or after the recorded root in the same boot goes to `related`: after a crash a session id or a terminal device can be reused, so this is evidence for `possible`, never for a kill. `complete` is false.

ADE-9b judges a tree its running instance still holds by `ProcessTree::unit()` and asks `find_survivors` only about records of earlier instances (its 4.5.10). If it is asked about a tree the running platform instance still holds anyway, the answer comes from that live tree: its members go to `exact` or `related` by the rules above, and the session filter below never removes them. No answer leaves a process out and still calls itself complete (decision 16). The one filter is in session mode: `related` omits processes in other units the running instance started, so a new generation that reused an old session id or terminal device is never reported against the old record; session answers are never complete anyway. Cgroup and job answers filter nothing: their units are generation-specific, so every process in them belongs to the record. The core reports a terminal or worktree whose result is not complete and empty as "may have survivors" on the wire, by the evidence table of 1.5.1, and in S1 a worktree in that state cannot be removed through ADE (decisions 8 and 21). The platform gives evidence, never a guess.

`kill_survivor` takes only an `ExactSurvivor`, which only `find_survivors` creates, so there is no platform call that signals a `related` process. In S1 its only caller is the core's own crash recovery (decision 21). `kill_survivor` fences the identity before it kills:

- Linux: `pidfd_open(pid)`, then compare `starttime` and `boot`, then `pidfd_send_signal(SIGKILL)`. The pidfd refers to that exact process, so the signal cannot reach a reused pid.
- Windows: `OpenProcess` with `PROCESS_TERMINATE`, `PROCESS_QUERY_LIMITED_INFORMATION` and `SYNCHRONIZE`, compare the creation time from `GetProcessTimes`, then `TerminateProcess`. The open handle keeps that process object, so the same holds ([OpenProcess](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openprocess)).
- macOS: compare the `proc_pidinfo` start time, then `kill(pid, SIGKILL)`. macOS offers no process descriptor for this, so a pid that is freed and reused between the check and the kill would be hit. The window is one system call wide. In S1 the core's crash recovery calls `kill_survivor` only if `ade_platform::can_kill_recovery_survivors()` returns `true` (decision 31). It returns `true` on Linux and Windows and `false` on macOS, where an `exact` survivor stays evidence (12.1). Signals to session-mode members during a stop have the same window.

#### 1.5.3 Sources for launchd and path_helper manuals

`launchd.plist(5)`, `launchctl(1)` and `path_helper(8)` have no current Apple web page; Apple ships them as man pages with macOS and the Xcode command line tools (`man launchd.plist` on a Mac). This contract links a public mirror of the Xcode man pages ([keith.github.io/xcode-man-pages](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)), which does not name the SDK version it was taken from. M2 records the macOS and Xcode versions whose man pages it checked against.

#### 1.5.4 Facts about one process

Five free functions beside the traits read a process the caller did not start through this crate: the Codex process check (homes.md 3.3) uses the first four, and a check that walks from a socket peer up to a role's root process can. The folder cleanup (core-ipc 4.4.9) uses the last.

```rust
/// Parent and start time of the same process. `start` is in the unit of `ProcessIdentity::started` (1.3).
pub struct ProcessFacts { pub parent: u32, pub start: u64 }
pub fn process_facts(pid: u32) -> Option<ProcessFacts>;
/// Whether the process with this id and start time still runs; an unreaped one that ended does not.
pub fn process_runs(pid: u32, start: u64) -> bool;
/// The executable the process runs, with links resolved.
pub fn process_program(pid: u32) -> Option<PathBuf>;
/// The direct children, in ascending order.
pub fn process_children(pid: u32) -> Vec<u32>;
/// This user's processes whose working directory is `dir` or below it. `None`: this system cannot tell.
pub fn processes_in(dir: &CanonicalPath) -> Option<Vec<ProcessIn>>;
pub struct ProcessIn { pub pid: u32, pub name: String }
```

- Linux reads `/proc/<pid>`. macOS calls `proc_pidinfo(PROC_PIDTBSDINFO)`, `proc_pidpath` and `proc_listchildpids`. On both, the parent and the start time come from one read. Windows takes them in two reads while it holds the process open, so that its id cannot be reused meanwhile: it uses `GetProcessTimes`, `QueryFullProcessImageNameW` and the parent ids of a `CreateToolhelp32Snapshot`; the program is the path `std::fs::canonicalize` gives, with its `\\?\` prefix.
- `None` means that nothing was learned: the process is gone, or it belongs to another user and the OS does not show it. A caller treats that as "not confirmed". There is no error to handle and no panic.
- On Linux and macOS an ended process that its parent has not reaped keeps its facts and has no program. On Windows an ended process has neither, even while someone holds a handle to it.
- A Windows process keeps its parent's id after the parent has ended, and the id can be reused. `process_children` leaves out a process that started before the parent asked about; a caller that walks up compares the start times itself (homes.md 3.3).
- `processes_in` reads the link `/proc/<pid>/cwd` of each process of the user on Linux. A process that hides its link, as a key agent does, is left out. It returns `None` on macOS and Windows until a card adds them there, and a caller never reads `None` as "nobody".
- Each call is one look. A caller that joins the facts of two calls reads the start time again after the second one and compares.

### 1.6 Signals: from the wire to the OS (decision 5)

| Wire | Platform call | Target | Linux and macOS | Windows |
| --- | --- | --- | --- | --- |
| `INT`, terminal | `PtyControl::interrupt_foreground` | the terminal's foreground process group | Linux: `tcgetpgrp` on the master, which Linux allows for a master pseudoterminal ([TIOCGPGRP(2const)](https://man7.org/linux/man-pages/man2/TIOCGPGRP.2const.html)), then `killpg(pgrp, SIGINT)`. macOS: `tcgetpgrp` works only on the caller's controlling terminal ([tcgetpgrp(3)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/tcgetpgrp.3.html)), so the platform reads the root's `e_tpgid` from `proc_pidinfo` instead, then `killpg`. `Sent` whatever the terminal mode, raw mode included. No foreground group (the session leader has exited): `Unsupported` | `Delivery::AsInput(0x03)`. The core writes 0x03 through its writer; the console turns it into `CTRL_C_EVENT` for every process attached to the pseudoconsole unless a program turned processed input off, in which case it reads the byte ([Ctrl-C and Ctrl-Break](https://learn.microsoft.com/en-us/windows/console/ctrl-c-and-ctrl-break-signals)). A process that ignores Ctrl+C runs no handler for that event, and a child inherits the state from its creator ([SetConsoleCtrlHandler](https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler)). ADE can be in it without asking: Git Bash's MSYS2 runtime sets it before it starts a native program when it has no controlling terminal, as in the hosted CI step, and `CREATE_NEW_PROCESS_GROUP` sets it. So before every terminal child the platform calls `SetConsoleCtrlHandler(NULL, FALSE)`, which also makes ADE's own process take Ctrl+C from its console, if it has one. Not an exact equivalent: there is no foreground group, and a raw-mode program sees a byte |
| `INT`, piped child | `ProcessTree::signal(Interrupt)` | every member | `SIGINT` | `Unsupported`: `GenerateConsoleCtrlEvent` reaches only processes sharing the caller's console ([GenerateConsoleCtrlEvent](https://learn.microsoft.com/en-us/windows/console/generateconsolectrlevent)) |
| `HUP` | `ProcessTree::signal(Hangup)` | every member | `SIGHUP` | PTY tree: the close sequence of 1.4.3, queued on the control thread with a grace of 3 s, ADE-9b's default `stop_grace_ms`; `signal` returns once it is queued, so `Ok` acknowledges the request, not the end, which `wait` or a later `close` reports. Piped tree: `Unsupported` |
| `TERM` | `ProcessTree::signal(Terminate)` | every member | `SIGTERM` | `Unsupported`: no equivalent; the wire uses `HUP` or `KILL` |
| `KILL` | `ProcessTree::signal(Kill)` | the unit | `cgroup.kill`, or `SIGKILL` to the group and each member found | `TerminateJobObject(job, 1)` |
| `QUIT`, `TSTP`, `CONT` | none in S1 (decision 5) | | | |
| Ctrl-C typed in a view | `PtyInput::write(&[0x03])` | the line discipline | `SIGINT` to the foreground group only while `ISIG` is on and the `VINTR` character is 0x03, its default; a program in raw mode, or one that changed `VINTR`, reads the byte ([termios(3)](https://man7.org/linux/man-pages/man3/termios.3.html)) | `CTRL_C_EVENT` while processed input is on; otherwise the byte |
| resize | `PtyControl::resize` | | `TIOCSWINSZ`, then `SIGWINCH` to the foreground group | `ResizePseudoConsole` |

On Windows a piped tree has no graceful signal: `stop` sends nothing in its first step, waits up to `grace` for the root to exit by itself (callers close its stdin first), then kills the job. `StopReport::forced` says whether it had to.

Exit status after these: on Unix a process that does not handle the signal ends as `UnixSignal`; on Windows a killed tree ends as `WindowsCode { code: 1 }`, because ADE passes 1 to `TerminateJobObject`. On Windows, `GetExitCodeProcess` returns `STILL_ACTIVE` (259) for a running process, which a process can also return as its real code ([GetExitCodeProcess](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getexitcodeprocess)); the platform reads the code only after the handle signals exit, so 259 then means 259.

The fixture's `--raw` mode clears `ISIG`, `ICANON` and `ECHO` on Unix. On Windows it clears `ENABLE_PROCESSED_INPUT`, `ENABLE_LINE_INPUT` and `ENABLE_ECHO_INPUT` ([Ctrl-C and Ctrl-Break](https://learn.microsoft.com/en-us/windows/console/ctrl-c-and-ctrl-break-signals)). In raw mode the fixture can read a single byte without waiting for a newline, and Ctrl-C reaches it as input. With both `--echo` and `--expect`, the fixture echoes each read before counting its bytes toward `--expect`, including the read that triggers exit. Tests check both modes: typed 0x03 interrupts only in the default mode, wire `INT` interrupts in both on Unix, and on Windows `AsInput(0x03)` behaves exactly like typed input. The Windows fixture reads the console input the pseudoconsole gives it; it inherits nothing from the test harness, because the platform clears the "ignore Ctrl+C" state the harness may carry (1.6).

### 1.7 Stage trace

```rust
pub trait TraceSink: Send + Sync {
    /// Must not block and must not do I/O on the caller's thread.
    fn event(&self, event: &TraceEvent);
}

pub struct TraceEvent {
    /// Since Platform was built.
    pub at: Duration,
    pub tag: String,
    pub pid: Option<u32>,
    pub stage: Stage,
}

pub enum Stage {
    SpawnBegin, PtyCreated, ProcessCreated, Contained, ReaderStarted,
    FirstOutput { bytes: usize, newlines: usize },
    InputWritten { bytes: usize }, InputWaited { pending: usize, waited_ms: u64 },
    InputUnsettled { len: usize }, InputSettled { written: usize, len: usize },
    ResizeBegin(PtySize), ResizeEnd { ok: bool }, ResizeSettled { applied: bool },
    CloseBegin, Hangup, Kill, CloseEnd { ok: bool },
    SpawnAbandoned, Exit(ExitStatus), ReaderClosed { error: Option<&'static str> },
    /// `detach_output` returned; later output of that spawn is dropped and counted here when the
    /// reader ends.
    OutputDetached, DroppedAfterDetach { bytes: u64 },
    /// Events lost because the file writer's queue was full.
    Dropped { events: u64 },
    /// The core's own markers in the same file, such as "query_seen" or "reply_written".
    Core(&'static str),
}

pub struct Trace { /* fans out to the sinks */ }
impl Trace {
    pub fn emit(&self, tag: &str, pid: Option<u32>, stage: Stage);
    /// Blocking up to `timeout`, until every event emitted before the call is either written and
    /// flushed to the OS or counted as dropped. Never fails; the mark says how far it got.
    pub fn flush(&self, timeout: Duration) -> TraceMark;
}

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
```

Events carry no output content, argument values or environment values. With `ADE_PLATFORM_TRACE=<file>` set, `native()` adds a file sink. Its `event` pushes into a bounded queue of 8,192 events and returns; one writer thread appends one JSON line per event and, while writes succeed, flushes to the OS at least every 100 ms, and at once after `SpawnBegin`, `Exit`, `CloseEnd`, `SpawnAbandoned` and every error (those events wake the writer; the caller never writes). When the queue is full, events are dropped and the next line written is `Dropped`. A disk stall therefore never reaches the PTY reader; while it lasts, nothing reaches the file either. The core calls `flush(2 s)` as the last step of its ordered shutdown, inside `SHUTDOWN_BUDGET` (3.2), and writes the returned mark to its log. A CI job that kills a hung run reads the file knowing that, with a healthy writer, at most the last 100 ms is missing, and that a stalled writer shows as a gap ending in `Dropped`. This is the per-stage evidence ADE-9d needed for a stall in the new build; it cannot reconstruct what happened in the prototype's run, since that prototype is retired (9.4).

The fixture child `ade-platform-fixture` (card P0) is a small separate binary, not the app re-run as a generator, which mixed app start-up with terminal start-up in the prototype (ADE-9d, stage table). It writes flushed markers to the file named by `--marker <path>`: entry, ready line written, input read, signal or console event received, grandchild started, exit. Modes: `--echo`, `--raw`, `--ignore-hup`, `--ignore-term`, `--grandchild` with `--setsid`, `--double-fork` or `--breakaway`, `--query-cursor`, `--flood <bytes>`, `--no-read` (stops reading input, for backpressure), `--exit <code>`, `--list-fds` (Unix: writes the numbers of its open descriptors to the marker file, for `child_fds_only_stdio`) and `--core-like` (takes the instance lock, writes the instance record, binds the endpoint and behaves as decision 1 says on a second start, 3.1, 3.3).

## 2. Local IPC endpoint

In `--core-like` mode the fixture accepts `--test-paths` or `ADE_PLATFORM_TEST_PATHS=1`. Both select the harness paths under the fixture's test root, so it resolves the same rendezvous as the test (decision 25). The fixture also dispatches `--ade-env-dump` before parsing its fixture flags, providing the probe executable for the shell rows (5.3).

### 2.1 One resolver for every party

```rust
pub struct Rendezvous {
    pub runtime_dir: PathBuf,
    pub lock: PathBuf,
    pub endpoint: EndpointAddress,
}

impl EndpointAddress {
    /// The socket path or pipe name as a string, without a platform prefix.
    pub fn raw(&self) -> String;
}
```

`Paths::rendezvous()` is the only place these are computed. `CoreLifetime::acquire_instance`, `LocalIpc::bind` and `LocalIpc::connect` all call it, so the lock, the listener and every client agree, including under `root_override` and `instance_suffix`.

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Runtime directory | `$XDG_RUNTIME_DIR/ade`. The variable must be set and name a directory the user owns with mode 0700, as the XDG spec requires of it ([XDG Base Directory](https://specifications.freedesktop.org/basedir/latest/)); otherwise `RuntimeDirUnavailable` and the core does not start. No `/tmp` fallback: a shared temporary directory invites endpoint hijack (decision 2) | `%LOCALAPPDATA%\ADE\run` (the lock only; a pipe has no file) | `~/Library/Application Support/ADE/run`. Not `confstr(_CS_DARWIN_USER_TEMP_DIR)`, which is "a user's temporary items directory" ([confstr(3)](https://github.com/apple-oss-distributions/Libc/blob/main/gen/confstr.3), [confstr.c](https://github.com/apple-oss-distributions/Libc/blob/main/gen/confstr.c)): ADE keeps its lock and socket out of temporary storage. When the socket there would not fit `sun_path`, `ADE/run` in the user's cache directory, `confstr(_CS_DARWIN_USER_CACHE_DIR)` (`/var/folders/<…>/C/`, about 50 bytes whatever the home is): macOS makes it for that user with mode 0700, derives it from the user and not from the environment, and "it will not be automatically cleaned by the system"; only a safe boot, which no core survives, empties it (same manual page) |
| Lock | `<runtime>/core.lock` | `<runtime>\core.lock` | `<runtime>/core.lock` |
| Endpoint | `<runtime>/core.sock` | `\\.\pipe\ade-core-<user SID>`, plus `-<suffix>` in tests. Pipe names are machine-wide and case-insensitive, up to 256 characters ([pipe names](https://learn.microsoft.com/en-us/windows/win32/ipc/pipe-names)) | `<runtime>/core.sock` |
| Length | the socket path must fit `sun_path`, 108 bytes with the terminating NUL ([unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html)) | 256 characters | `sun_path` is 104 bytes ([Darwin unix(4)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man4/unix.4), [un.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/un.h)) |

On macOS the default socket path is 46 bytes plus the length of the home directory, so a home longer than 57 bytes takes the cache directory of the table. `Paths` picks the runtime directory once, from the home in the user record and the user's id alone, and `AdeDirs::runtime` and `rendezvous()` both name the one it picked: the window, the core, launchd's core and the `ade` command agree whatever `HOME` or `TMPDIR` each of them has. Only the runtime directory moves. The lock moves with the socket, so there is one core in either place.

A path that still does not fit gives `PathTooLong` from `rendezvous()` itself, so every party fails the same way. That is any long path on Linux, a long `root_override` on every Unix (test roots must be short and never fall back), and a long macOS home when macOS names no cache directory.

### 2.2 Interface

```rust
pub trait LocalIpc: Send + Sync {
    fn address(&self) -> Result<EndpointAddress, PlatformError>;
    /// Core side. Needs the instance guard (3.1). Blocking, bounded by 2 s.
    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError>;
    /// Client side (the desktop bridge, later the CLI). Retries a missing or busy endpoint with backoff
    /// until `timeout`, then checks the server (2.4).
    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>>;
}

pub trait IpcListener: Send {
    /// The next connection whose peer passed the check of 2.4. Err(PeerRejected) concerns that one
    /// connection and the listener stays usable. So it does after an error for which
    /// `accept_error_passes` is true: wait a little, then accept again. Any other error is fatal
    /// for the listener.
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>>;
}

/// Whether an error of `IpcListener::accept` is about this moment and not about the listener.
pub fn accept_error_passes(error: &PlatformError) -> bool;

pub struct IpcConnection { pub stream: Box<dyn IpcStream>, pub peer: PeerIdentity }
pub trait IpcStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}

#[non_exhaustive]
pub struct PeerIdentity {
    /// Already checked equal to `ProcessSupervisor::current_user()`; exposed so the core can show and
    /// compare it without an OS call of its own.
    pub user: UserId,
    /// Linux and Windows: always. macOS: when the audit token answers. For display and audit only.
    pub pid: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UserId { Uid(u32), Sid(String) }

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EndpointAddress { UnixSocket(PathBuf), NamedPipe(String) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PeerRejection { OtherUser, Remote, NoCredentials, HandshakeTimeout }
```

`PeerIdentity` is `#[non_exhaustive]` on purpose. ADE-9b asked for an optional stable peer handle for S12; that is a future extension, not part of S1 (the lead's decision 9 keeps S12 fields reserved). S12 adds it as a new field: on Windows the client process handle the handshake already opens, on macOS the `LOCAL_PEERTOKEN` audit token ([un.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/un.h)), on Linux a mechanism S12 picks. Mac-3 (#37) reads the macOS token at accept and keeps it in the endpoint, not in a field; `LocalIpc::same_peer_process` answers from it (control 3.3).

`accept_error_passes` is true for the errors that say nothing about the listener (ADE-636). On Linux and macOS: `EMFILE`, `ENFILE`, `ENOBUFS`, `ENOMEM`, `ECONNABORTED` and `EINTR`, and `EPROTO` on Linux ([accept(2)](https://man7.org/linux/man-pages/man2/accept.2.html)). On Windows, where `accept` makes the next pipe instance: `ERROR_TOO_MANY_OPEN_FILES`, `ERROR_NOT_ENOUGH_MEMORY`, `ERROR_OUTOFMEMORY`, `ERROR_NO_SYSTEM_RESOURCES`, `ERROR_COMMITMENT_LIMIT` and `ERROR_NOT_ENOUGH_QUOTA`; the instance with the connected client stays for the next call. The core waits 100 ms after such an error and accepts again; the wait is part of the accept it can drop, so a stop is taken during it, and the log gets one `endpoint.accept_waits` for a row of errors. Every other error ends the core with `endpoint_unavailable`. At the descriptor limit macOS closes the connection it could not hand over ([uipc_syscalls.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/uipc_syscalls.c), `accept_nocancel`), so that one client has to connect again.

### 2.3 Making the endpoint owner-only

| | Linux and macOS | Windows |
| --- | --- | --- |
| Directory | `ensure_private_dir` (4.6): ours, mode 0700, not a symlink | `%LOCALAPPDATA%\ADE\run` through `ensure_private_dir` |
| Leftovers | Only the holder of the instance lock may touch the socket path. If something exists there: a socket owned by us is removed (`lstat`: `S_IFSOCK`, our uid); anything else gives `Conflict` and nothing is removed | none: a pipe disappears with its last handle |
| Create | `socket` (Linux with `SOCK_CLOEXEC`; macOS followed by `fcntl(FD_CLOEXEC)`, section 0), `bind`, `chmod(path, 0600)`, then `listen`, then hand the descriptor to `tokio::net::UnixListener`. The process umask is not changed: it is process-wide, and under `umask 077` a socket would be created 0700, not the 0600 the core contract names (decision 2). Before `listen` no client can connect, and the 0700 directory keeps other users away throughout. Portable code must not rely on socket file permissions ([unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html)), so the directory and the peer check are the barriers | `CreateNamedPipeW` with `PIPE_ACCESS_DUPLEX`, `FILE_FLAG_OVERLAPPED`, `FILE_FLAG_FIRST_PIPE_INSTANCE` on the first instance (so another user's pipe of the same name makes `bind` fail), `PIPE_TYPE_BYTE`, `PIPE_REJECT_REMOTE_CLIENTS` ([CreateNamedPipeW](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew)), and an explicit security descriptor: owner the user's SID, one access-allowed entry for that SID with `FILE_GENERIC_READ` and `FILE_GENERIC_WRITE`, nothing else. `FILE_GENERIC_WRITE` includes `FILE_CREATE_PIPE_INSTANCE`, which shares `FILE_APPEND_DATA`'s value; the default descriptor would also give Everyone and the anonymous account read access ([pipe security](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)) |
| Library | `tokio::net::UnixListener` and `UnixStream::peer_cred` ([tokio UnixStream](https://docs.rs/tokio/latest/tokio/net/struct.UnixStream.html)) | `tokio::net::windows::named_pipe`; the server creates the next instance before it hands a connected one on, so the name never disappears, and clients retry a busy pipe ([tokio NamedPipeServer](https://docs.rs/tokio/latest/tokio/net/windows/named_pipe/struct.NamedPipeServer.html)) |

### 2.4 Peer and server checks, and when they happen

Linux and macOS: credentials belong to the connection and are fixed at `connect` time, so no data has to flow first.

- Server, on accept: `SO_PEERCRED` (Linux) or `LOCAL_PEERCRED` and `getpeereid` (macOS); the uid must equal ours. The pid comes from `SO_PEERCRED` on Linux and from the `LOCAL_PEERTOKEN` audit token on macOS ([unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html), [Darwin unix(4)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man4/unix.4), [un.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/un.h), [getpeereid(3)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/getpeereid.3.html)).
- Client, after connect: the same call on its own socket; the server's uid must equal ours.

Windows: `ImpersonateNamedPipeClient` takes "the security context of the last message read from the pipe" and fails with `ERROR_CANNOT_IMPERSONATE` "until data has been read from that pipe" ([ImpersonateNamedPipeClient](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-impersonatenamedpipeclient), [system error codes](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1300-1699-)). So the platform adds a 4-byte handshake under ADE-9b's protocol, written and read only by platform code:

1. Client (`connect`): open the pipe with `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` ([CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)), which is tokio's default for `ClientOptions` ([tokio ClientOptions](https://docs.rs/tokio/latest/tokio/net/windows/named_pipe/struct.ClientOptions.html)). At that level the server can read the client's identity but cannot act as the client ([impersonation levels](https://learn.microsoft.com/en-us/windows/win32/secauthz/impersonation-levels)). Retry `ERROR_PIPE_BUSY` and a missing pipe until `timeout`.
2. Client checks the server: `GetNamedPipeServerProcessId` ([doc](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid)), `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE`, `OpenProcessToken`, `GetTokenInformation(TokenUser)` ([GetTokenInformation](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation)); the SID must equal ours. Then it confirms that the opened process has not exited and that the pipe still reports the same server pid. A live process's pid is not reused, and the open handle refers to that process, so the identity checked is the server's. Any failure closes the pipe and returns `PeerRejected` (fail closed).
3. Client writes the preamble `41 44 45 01` ("ADE" and a version byte) and returns the stream.
4. Server (`accept`): for each new connection, a task reads exactly the 4 preamble bytes within 2 s (`HandshakeTimeout` otherwise). Then, on one blocking thread with no `await` in between: `ImpersonateNamedPipeClient`; `OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, OpenAsSelf = TRUE, ...)`, because at identification level the thread token can be opened only as self ([OpenThreadToken](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openthreadtoken)); `GetTokenInformation(TokenUser)`; `RevertToSelf`. If `RevertToSelf` fails, the core aborts, as Microsoft says to shut down the process in that case ([RevertToSelf](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-reverttoself)). Microsoft's access-check example uses the same impersonate, open-thread-token, revert order ([verifying client access](https://learn.microsoft.com/en-us/windows/win32/secauthz/verifying-client-access-with-acls-in-c--)). The SID must equal ours; `GetNamedPipeClientProcessId` gives the audit pid ([doc](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeclientprocessid)).
5. `accept` returns the connection with the stream positioned after the preamble. Up to 16 handshakes run at once, each in its own task, so a slow client delays only itself; further clients wait at the pipe, which always has an instance listening.

What ADE-9b sees on every OS: `accept` returns a stream positioned at the client's first protocol byte, and `connect` returns one ready for the client's first frame. The core's 5 s deadline for `hello` starts when `accept` returns.

The Windows native check reads the pipe's descriptor back (`GetSecurityInfo`): owner our SID, exactly one allowed entry, for our SID, with `FILE_GENERIC_READ | FILE_GENERIC_WRITE`, no entry for Everyone (S-1-1-0) or anonymous (S-1-5-7). It also checks that the server sees an identification-level token and that a client which skips the preamble is dropped after 2 s while other clients connect (9.3).

### 2.5 What the core's IPC contract (ADE-9b) may assume

1. Each connection is an ordered, reliable, full-duplex byte stream (`SOCK_STREAM`, `PIPE_TYPE_BYTE`) without message boundaries. ADE-9b frames messages.
2. Every connection the core accepts comes from a process running as the same OS user, checked by the platform before the core sees it. The client has checked that the server runs as that user too.
3. Connections are local: Unix sockets are, and the pipe rejects remote clients.
4. There is one endpoint per user at the address `Paths::rendezvous()` gives, served by one core, because `bind` takes the instance guard.
5. Peer credentials are those in effect at connect time (Unix) or of the token that wrote the preamble (Windows).
6. EOF or a broken pipe means the peer is gone. After a core crash, clients see this and reconnect with `connect(timeout)`.
7. The platform adds no message size limit and no stream timeout after the handshake; backpressure is the stream's own.

ADE-9b may not assume:

- That the peer is a particular program. Any process of the same user can connect; that user boundary is the only one the OS gives. Role authority comes from S12's per-role keys. On Linux, a sandboxed role (S2, S12) reaches the socket only if its sandbox binds the runtime directory in.
- That `pid` is present (macOS) or stable (pids are reused). Never authorize by pid.
- A stable peer handle in S1 (2.2).
- Anything about other carriers. The S1 test-only loopback WebSocket (settled by ADE-9b as its O7) and S7's LAN listener live in the core, outside this crate, and are separate from each other and from this endpoint.

## 3. Core lifetime

### 3.1 Interface

```rust
pub trait CoreLifetime: Send + Sync {
    // In the core.
    /// Non-blocking (decision 1). Locks `Rendezvous::lock`, then writes the instance record with phase
    /// Starting (3.1, decision 19). AlreadyRunning { pid, endpoint } when another core holds the lock:
    /// pid and endpoint from its record if that names a live process, otherwise None and the address.
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError>;
    /// The service manager's readiness: after the lock and `bind` (decision 3).
    /// Linux: sd_notify READY=1. Windows and macOS: no-op.
    fn notify_ready(&self) -> Result<(), PlatformError>;
    /// Linux: sd_notify STOPPING=1. Windows and macOS: no-op.
    fn notify_stopping(&self) -> Result<(), PlatformError>;
    /// Resolves when the OS or `stop()` asks the core to stop (3.3). Then the core runs its ordered
    /// shutdown within SHUTDOWN_BUDGET.
    fn stop_requested(&self) -> BoxFuture<'_, StopCause>;

    // In the desktop app or the CLI.
    /// Idempotent. Makes the core startable by the OS service manager. Never turns on start at login.
    fn install(&self, core_exe: &Path) -> Result<Installed, PlatformError>;
    fn uninstall(&self) -> Result<(), PlatformError>;
    /// Idempotent (decision 1): returns the running core when one is live. Bounded by START_BOUND, plus
    /// the wait the caller asks for. Never waits for the core's own readiness (ADE-9b's `hello`).
    fn start(&self, wait: StartWait) -> Result<Started, PlatformError>;
    fn start_for_desktop(&self, wait: StartWait, waiting: &mut dyn FnMut()) -> Result<Started, PlatformError>;
    /// The record of a live core, checked against the OS (3.1); None when no recorded core lives.
    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError>;
    /// Asks the recorded core to stop, waits up to `budget`, then forces it, and returns once that
    /// instance has ended. Blocking, bounded by budget + 3 s. Never signals a process whose identity
    /// differs from the record.
    fn stop(&self, budget: Duration) -> Result<Stopped, PlatformError>;
    fn stop_for_desktop(&self, budget: Duration, target: &mut dyn FnMut(&ProcessIdentity)) -> Result<Stopped, PlatformError>;
    /// `stop(budget)` that never forces, for an installer, which leaves everything as it is when the
    /// core does not end: Timeout after `budget`, Conflict at once when the core cannot hear the
    /// request. A core that was asked may still end later. Windows only so far; Unsupported elsewhere.
    fn stop_in_order(&self, budget: Duration) -> Result<Stopped, PlatformError>;
    /// For offline maintenance such as a restore: `stop(budget)`, then take the instance lock for the
    /// caller, retrying for up to START_BOUND while the OS releases the old holder's lock. Conflict if
    /// another core took the lock first. While the guard lives, no core can start.
    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError>;
    fn status(&self) -> Result<CoreStatus, PlatformError>;
    fn autostart(&self) -> Result<Autostart, PlatformError>;
    fn set_autostart(&self, enabled: bool, if_running: IfCoreRunning) -> Result<Autostart, PlatformError>;
}

/// Holds the locked file. Released on drop and when the process dies.
pub struct InstanceGuard { /* private */ }
impl InstanceGuard {
    pub fn record(&self) -> &InstanceRecord;
    /// The core calls it after `bind` (Serving) and when its ordered shutdown begins (Stopping).
    pub fn set_phase(&self, phase: InstancePhase) -> Result<(), PlatformError>;
    pub fn set_shutdown_ready(&self, status: ShutdownReady) -> Result<(), PlatformError>;
}

/// Decision 19. Written only by the lock holder, as `<runtime>/core.instance` (JSON, mode 0600 on
/// Unix), replaced atomically by a rename in the runtime directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub process: ProcessIdentity,
    pub endpoint: EndpointAddress,
    pub core_version: String,
    pub phase: InstancePhase,
    /// Windows: the core's Remote Desktop Services session (`ProcessIdToSessionId`). None elsewhere.
    pub session: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shutdown_ready: Option<ShutdownReady>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShutdownReady {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_client: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum InstancePhase { Starting, Serving, Stopping }

pub enum StopCause { ServiceManager, StopRequest, SessionEnding, Signal(i32) }
pub enum StartWait { No, ServiceReady(Duration) }
pub enum Started { ServiceManager, Detached { pid: u32 }, AlreadyRunning { record: InstanceRecord } }
pub enum Stopped { NotRunning, Graceful, Forced }
pub struct CoreStatus { pub pid: Option<u32>, pub supervisor: Supervisor, pub installed: Installed }
pub enum Supervisor { SystemdUser, LaunchAgent, Detached, None }
pub enum Installed { Yes, No, NotNeeded }
pub enum Autostart { On, Off, NeedsUserApproval, Unavailable { reason: String } }
pub enum IfCoreRunning { Keep, StopFirst }
```

The lock is `std::fs::File::try_lock`, stable since Rust 1.89, which currently maps to `flock` with `LOCK_EX` on Unix and `LockFileEx` with `LOCKFILE_EXCLUSIVE_LOCK` on Windows ([std::fs::File](https://doc.rust-lang.org/std/fs/struct.File.html)). It never blocks (decision 1). The OS drops it when the holder dies: `flock` locks belong to the open file description, which process exit closes ([flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html)), and Windows unlocks a terminated process's locks, though not instantly ([LockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex)). Contention with a core that is still starting, or with a lock Windows has not yet released, is retried by `start()` within `START_BOUND`, never by `acquire_instance`.

The instance record (decision 19) lives in its own file because an exclusive Windows lock "denies all other processes both read and write access" to the locked region ([LockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex)). Only the lock holder writes it, so a record is trusted only together with an OS check of its `process`: `running()` opens the recorded process (Linux pidfd, Windows process handle, macOS `proc_pidinfo`) and compares the identity of 1.3. A record whose process is gone or differs is stale and means "no live core", whatever its phase. Readers never take the lock to test it, because a reader holding it for a moment would make a core starting at that moment exit 3. The phases separate the cases a client meets:

- no live record: no core runs, or one is between taking the lock and writing its record; `start()` starts one and waits within `START_BOUND` for a live record. If a core was in fact starting, the new one loses the lock and exits 3, and the record that appears is the first core's;
- `Starting`: the core holds the lock but has not bound its endpoint; `start()` returns `AlreadyRunning` and the caller's `connect(timeout)` waits for the endpoint (2.2);
- `Serving`: the endpoint is bound; `connect` reaches it;
- `Stopping`: the ordered shutdown has begun. `start()` waits up to `START_BOUND` for the instance to end. Desktop startup uses the longer wait in 3.2.

Decision 1's handle to the running instance is the pair: `Started::AlreadyRunning { record }` says which process it is and where it listens, and `LocalIpc::connect` gives the live channel to that endpoint. On Linux and Windows the client's server check (2.4) reads the server's pid, and the bridge compares it with `record.process.pid`; on macOS, where the audit token may not answer, the uid check of 2.4 and the record's identity check stand alone.

### 3.2 Numbers, in one place

| Name | Value | Meaning |
| --- | --- | --- |
| `SHUTDOWN_BUDGET` | 35 s | the longest ordered shutdown the core may take, the final `Trace::flush` (1.7) included. ADE-9b 1.5 bounds its ordered stop at `stop_grace_ms` (at most 10 s) plus 9 s, so 19 s; the other 16 s cover a slow disk and a later rise of that maximum without a unit change. The wait for a Claude Code client in an account's folder has the same bound, counted from the same signal (ADE-9b 1.5) |
| `TimeoutStopSec=` | 45 s | systemd's stop limit, longer than the budget (decision 4) |
| `ExitTimeOut` | 45 s | the same limit for launchd, in the LaunchAgent's plist. Without the key it is "system-defined" ([launchd.plist(5), mirror](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)). It counts when launchd stops the agent, not for `stop()`, which signals the process itself |
| default `stop()` budget | 45 s | what the app passes when it has no reason to differ; `stop(budget)` forces at the caller's `budget` on every OS, also under systemd (3.3) |
| `START_BOUND` | 10 s | how long `start()` waits for a core that holds the lock but has not yet bound its endpoint, or for Windows to release a dead core's lock |
| `PREVIOUS_CORE_BOUND` | 45 s | the desktop's wait for a live `Stopping` instance. Its window shows the wait. After the old instance ends, normal native startup has its own `START_BOUND`. The instance lock remains the arbiter of which process can use the data directory |

The stopping core may write the optional `shutdown_ready` object once its terminal stop and restore commit have settled and SQLite is closed (core-ipc.md 1.5). The record still has `phase: "Stopping"` and still names the same process. `held_client` is the stable account client ID if the core knows which client it still holds. An empty object also establishes shutdown readiness. Every native reader uses Serde: older readers ignore the additional object field and read the known `Stopping` phase. An unknown phase value fails deserialization. Readers use the object only from a live record for the process selected by their stop request.

If ADE-9b's bound rises above 35 s, these rise with it; ADE-9b may also ask to shrink them (the budget must remain above its bound).

### 3.3 Per OS

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Supervisor | systemd user unit `ade-core.service` (below), written by `install` to `~/.config/systemd/user/` (S7's RPM ships it in `/usr/lib/systemd/user/` instead) ([systemd.service](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html), [sd_notify](https://www.freedesktop.org/software/systemd/man/latest/sd_notify.html)) | no service: a Windows service runs in session 0, away from the user's desktop, sign-in prompts and credential set ([interactive services](https://learn.microsoft.com/en-us/windows/win32/services/interactive-services)). The core is an ordinary process in the user's session. It is a console program, because the `ade` command is a copy of it and has to work in a terminal. The normal, detached start gives it no console; a start through the task or at login shows a console window for a moment, until the core leaves it | LaunchAgent plist inside the app bundle (`Contents/Library/LaunchAgents/<label>.plist`) with `BundleProgram`, `RunAtLoad = true`, `ExitTimeOut` (3.2) and no `KeepAlive`, used through `SMAppService.agent(plistName:)` on macOS 13 and later ([agent(plistName:)](https://developer.apple.com/documentation/servicemanagement/smappservice/agent(plistname:)), [launchd agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)) |
| `install()` | writes the unit and runs `systemctl --user daemon-reload`; does not enable it | registers a per-user Task Scheduler task `ADE\Core-<SID>` without triggers, through `schtasks /create /xml` ([schtasks create](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/schtasks-create)), used by `start()` when breakaway is refused. The task's XML sets `ExecutionTimeLimit` to `PT0S`, because by default Task Scheduler stops a task 72 hours after it starts ([ExecutionTimeLimit](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-executiontimelimit)), and sets `DisallowStartIfOnBatteries` and `StopIfGoingOnBatteries` to false, both true by default ([DisallowStartIfOnBatteries](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-disallowstartifonbatteries), [StopIfGoingOnBatteries](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-stopifgoingonbatteries)). `uninstall()` deletes the task. W2 checks that a standard user can register it; if not, `Installed::No` and `start()` has no second path | nothing to register (`Installed::NotNeeded`): the plist ships in the bundle, and registering it would start the agent and enable it at login ([register()](https://developer.apple.com/documentation/servicemanagement/smappservice/register())) |
| `start()` | if a core is live, `AlreadyRunning`. Otherwise `systemctl --user start --no-block ade-core.service`, which only enqueues the job; with `StartWait::ServiceReady` the plain blocking form, bounded by the caller's wait ([systemctl](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html)). If no user manager answers (containers, some CI), start detached (`setsid`, output to the log file) | if a core is live, `AlreadyRunning`. Otherwise `CreateProcessW` with `DETACHED_PROCESS` and `CREATE_NEW_PROCESS_GROUP`, plus `CREATE_BREAKAWAY_FROM_JOB` when the app is in a job (`IsProcessInJob`, [IsProcessInJob](https://learn.microsoft.com/en-us/windows/win32/api/jobapi/nf-jobapi-isprocessinjob)). Breakaway works only if that job sets `JOB_OBJECT_LIMIT_BREAKAWAY_OK` ([process creation flags](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags), [Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)). Microsoft does not say how a refusal shows, so the platform also creates the core with `CREATE_SUSPENDED` and resumes it only if `IsProcessInJob(core, NULL)` reports no job; if creation fails or the core is still in a job, the platform terminates it and runs the installed task with `schtasks /run`, which Task Scheduler starts outside the app's job. If both fail: `Conflict` ("the app runs in a job that forbids breakaway"). The core is never started inside the app's job, where it would end with the window | if the agent is registered, `launchctl kickstart gui/<uid>/<label>` ([launchctl(1), mirror](https://keith.github.io/xcode-man-pages/launchctl.1.html)); otherwise start detached as on Linux. A core started by the app keeps ADE as its responsible app (11.2) |
| Readiness | two levels (decision 3): the service manager's, `READY=1` after the lock and `bind`; the application's, `ready` in ADE-9b's `welcome`. The app waits for the second with `connect(timeout)` and `hello` | the second level only | the second level only |
| Stop request reaches the core | `SIGTERM` from `systemctl --user stop`, with `KillMode=mixed`: the stop signal goes to the core alone, and the core stops its children in its own order ([systemd.kill](https://www.freedesktop.org/software/systemd/man/latest/systemd.kill.html), decision 4). A detached core gets `SIGTERM` from `stop()` | the named event `Global\ade-core-stop-<SID>`, created by the core with an owner and DACL for the user's SID only. The global namespace makes it reachable from every session of the user, as the singleton is per user and the pipe machine-wide; creating an event there needs no privilege, which Microsoft requires only for file mappings and symbolic links ([kernel object namespaces](https://learn.microsoft.com/en-us/windows/win32/termserv/kernel-object-namespaces), [CreateEventW](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createeventw)). If the name already exists with another owner (another user squatting it), the core logs it and runs without the event, and `stop()` has only the force path; and session end through a hidden top-level window that handles `WM_QUERYENDSESSION` and `WM_ENDSESSION`, because a message-only window does not receive broadcast messages ([WM_QUERYENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-queryendsession), [WM_ENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-endsession), [window features](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features)) | `SIGTERM`: from launchd when the agent stops, or from `stop()` |
| `stop(budget)` | every OS first opens the recorded process and checks its identity (3.1); a mismatch means "not running". Linux: a pidfd from that check; under systemd `systemctl --user stop --no-block ade-core.service`, which only enqueues the stop, so systemd's own `TimeoutStopSec` never sets the wait; a detached core gets `SIGTERM` through the pidfd. Then poll the pidfd up to `budget`; at `budget`, `systemctl --user kill --kill-whom=all --signal=SIGKILL ade-core.service` (managed) or `pidfd_send_signal(SIGKILL)` (detached), and up to 2 s more ([systemctl](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html)) | open the recorded process with `SYNCHRONIZE`, `PROCESS_TERMINATE` and `PROCESS_QUERY_LIMITED_INFORMATION` and compare its creation time; set the stop event; wait on the handle up to `budget`; then `TerminateProcess` through the same handle. If the open is refused (a core in another session whose process the caller may not open), `PermissionDenied` before anything is signalled | `SIGTERM` to the `proc_pidinfo`-checked pid, whether the core is managed or detached. Watch that pid with `kqueue` `EVFILT_PROC` and wait up to `budget`. At `budget` check the identity again and send `SIGKILL`. Both signals have the one-call window of 1.5.2. A label-based `launchctl kill` could target a successor between the identity check and command execution |
| Second raw start | `acquire_instance` returns `AlreadyRunning { pid, endpoint }`; the core writes one JSON line to stderr naming them and exits 3 (decision 1; the line's form is ADE-9b's) | same | same |
| Start at login (opt-in, off by default) | `systemctl --user enable` (`WantedBy=default.target`) | the installed task gains a `LogonTrigger` for this user with `InteractiveToken` ([LogonTrigger](https://learn.microsoft.com/en-us/windows/win32/taskschd/logontrigger)); if the task cannot be registered, a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (command line up to 260 characters) ([Run keys](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys)) | `SMAppService.register()`. This bootstraps the agent at once and at each later login ([register()](https://developer.apple.com/documentation/servicemanagement/smappservice/register())). If a detached core already runs, the agent's core finds the lock held and exits 3, and with no `KeepAlive` launchd does not retry; the next login starts it. `requiresApproval` from the framework becomes `NeedsUserApproval` ([requiresApproval](https://developer.apple.com/documentation/servicemanagement/smappservice/status-swift.enum/requiresapproval)). `notFound`, its answer until macOS has seen the agent once, is `Off` while the plist is in the bundle |
| Turning it off while the core runs | `systemctl --user disable` leaves the running core alone | removing the trigger leaves it alone | `unregister()` terminates a running registered agent ([unregister()](https://developer.apple.com/documentation/servicemanagement/smappservice/unregister())). With `IfCoreRunning::Keep` and the core under launchd, the platform returns `AutostartWouldStopCore`. With `StopFirst` it runs `stop()` first, then unregisters |
| The window closes | the core and its terminals keep running (separate unit) | keep running (separate process outside the window's job) | keep running (agent or detached process) |
| Logout | the user manager stops with the last session unless lingering is on ([loginctl](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html)). ADE does not turn lingering on. If an administrator has (ADE-9e does for the CI user), the core and its terminals survive logout; LX therefore cannot test this cell (9.1) | the session ends, and with it the core and every job | launchd stops the user's agents, the core with them; terminals end with the core when every member stays in its session, while a member that left its session (1.5.1, session mode) can survive logout as it can survive a crash |
| The core crashes | systemd stops the unit; with `KillMode=mixed` the processes left in its control group, delegated sub-cgroups included, get `SIGKILL` ([systemd.kill](https://www.freedesktop.org/software/systemd/man/latest/systemd.kill.html)). `Restart=on-failure` restarts it, and `RestartPreventExitStatus=3 4 5` keeps a start that cannot succeed from restarting in a loop: ADE-9b 1.2 exits 3 when another core holds the lock, 4 when the runtime directory or the endpoint is unavailable, 5 when a state directory is refused ([systemd.service](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html)). How soon the kill follows the crash is my reading of systemd's stop states, not a documented number; L2's `lifetime_crash_cleanup` measures it | nothing restarts it; the app starts it again at its next connect | nothing restarts it in S1 (no `KeepAlive`, so that a refused start cannot loop); the app starts it again at its next connect |

Windows today: the cells above are built (`src/windows/lifetime.rs`, `schtasks.rs`, `run_value.rs`, `session_window.rs`; the task's text in `src/portable/core_task.rs`), and 9.3.1 names the rows that run on the hosted Windows machine and what no machine has shown yet. What the table leaves open is settled so:

- The task is registered from `core-task.xml.in` with priority 5, because Task Scheduler's default, 7, runs a program below normal priority ([Priority](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-priority)), and the core's children would inherit that. `schtasks` prints a task in the console's code page, which loses Cyrillic letters, so the task carries the core's path a second time, in ASCII, as its `Source`. `install()` compares that: the same path changes nothing, another one registers the task again with the login trigger it had, or moves the `Run` value. A task or trigger the user switched off counts as off.
- When Windows refuses the task, `install()` returns `Installed::No` and the detached start still works. `set_autostart(true)` then writes the `Run` value `ADE Core`, and returns `Unavailable` when the command line is longer than 260 characters. A later registration that succeeds takes the choice over and removes the value.
- `start()` returns once a live record exists, for `ServiceReady` once its phase is `Serving`. A new core that finds the lock of a dead one still held is started again, and the task is run again every 2 s, within `START_BOUND`. A detached core writes to `core.log` as on Linux; one started by the task or at login has no output file.
- The core listens for its stop event and its session window before it publishes its record, and keeps the event until it has shut down, so a second `stop()` in a slow shutdown waits as the first does. When another user holds the event's name, `stop()` ends the core at once, because nothing could tell it to stop. `WM_ENDSESSION` returns only after the ordered stop, but Windows decides how long it waits for that.
- `status()` reports `Detached` for every live core: Task Scheduler starts a core and does not supervise it.
- The console window that Task Scheduler or the `Run` key opens for the core is left as soon as the core has the lock, and only when no other program shares it, so a core started by hand in a terminal keeps that terminal.
- A console program that the window or the core starts in the background gets no console window: `spawn_piped` and `schtasks` set `CREATE_NO_WINDOW` themselves, and code that uses `std::process::Command` calls `without_console` (`src/host.rs`), which does nothing on Linux and macOS. Programs that ADE's hooks and launchers start inside an agent's own process share that agent's console and need no flag. An editor the user picks is started as it is, because a terminal editor needs its console.
- An installer puts the window and the core on a machine, updates them and removes them (9.4). It is unsigned, and no automatic update exists.

The Linux unit, written by `install()` with the core's absolute path:

```ini
[Unit]
Description=adehq core

[Service]
Type=notify
NotifyAccess=main
ExecStart=<core exe> --service
Restart=on-failure
RestartPreventExitStatus=3 4 5
KillMode=mixed
TimeoutStopSec=45
Delegate=yes
DelegateSubgroup=core

[Install]
WantedBy=default.target
```

What survives what, for ADE-9b's recovery section: closing or reloading a window or the phone page detaches a view and stops nothing. A core crash, a logout (on Linux without lingering) or a reboot ends every terminal on all three systems, because the core owns the PTY masters, the job handles and the cgroups. In session mode (macOS, and Linux without a user manager) that covers each terminal's root and the members that stayed in its session; a member that left its session can survive a crash or a logout, though not a reboot. The restarted core has no live terminals, only its saved records, and `find_survivors` reports what may have escaped (1.5.2). Only the lock holder removes a leftover socket file, and only after taking the lock (2.3), so a starting core never deletes a live core's endpoint.

## 4. Paths

### 4.1 Interface

```rust
pub trait Paths: Send + Sync {
    fn home(&self) -> &Path;
    fn dirs(&self) -> &AdeDirs;
    /// Lock, endpoint and runtime directory (2.1). The only resolver for them.
    fn rendezvous(&self) -> Result<Rendezvous, PlatformError>;
    /// ~/project on every OS (the owner's layout); worktrees go to <root>/.worktrees/<project>/<task>.
    fn projects_root_default(&self) -> PathBuf;
    /// Creates `dir` if missing and makes it owner-only (4.6); refuses a link or another owner.
    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError>;
    /// Makes an open regular file owner-only (4.6), through its handle; refuses another owner. Call
    /// it before writing a secret into a new file.
    fn ensure_private_file(&self, file: &std::fs::File) -> Result<(), PlatformError>;
    fn create_private_file(&self, path: &Path) -> Result<std::fs::File, PlatformError>;
    fn repair_private_file(&self, path: &Path) -> Result<(), PlatformError>;
    /// Makes `link` a symbolic link to the directory `target` (4.6). `link` must not exist; its parent
    /// must. Windows creates a directory symbolic link, which needs the privilege or Developer Mode.
    fn link_directory(&self, target: &Path, link: &Path) -> Result<(), PlatformError>;
    /// An ADE-owned, private, empty directory, for `git -c core.hooksPath=<it>` (4.7).
    fn empty_dir(&self) -> Result<PathBuf, PlatformError>;
    /// 4.3. `path` must be absolute. Resolves links in the part that exists; the rest must be plain
    /// names and is appended as given.
    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError>;
    /// Component-wise: `path` equals `root` or lies below it. Both canonical.
    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool;
    /// The identity of an existing file or directory on its volume (4.3).
    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError>;
    /// Probes the directory itself.
    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError>;
    /// The task-folder slug rule (4.4).
    fn check_slug(&self, name: &str) -> Result<(), NameProblem>;
    /// Blocking. Flushes the file's data and metadata to stable storage by this OS's strongest
    /// documented call (4.8). Unsupported when the file system refuses that call; nothing weaker is
    /// tried.
    fn sync_file(&self, file: &std::fs::File) -> Result<(), PlatformError>;
    /// Blocking. Renames `from` to `to` in the same directory, refuses to replace an existing `to`, and
    /// returns once the new directory entry is durable as far as this OS documents (4.8). The caller has
    /// called `sync_file` on the file. Errors: Conflict (`to` exists; nothing changed), Unsupported
    /// (nothing changed), NotDurable (renamed, but the directory flush failed).
    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError>;
    /// Blocking. Flushes `dir`'s entries as `durable_rename` does; used to finish a publication that
    /// ended in NotDurable (4.9).
    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError>;
    fn long_paths(&self) -> LongPathSupport;
    /// The executable `name` (`.exe` added on Windows) beside the running executable, where the app
    /// bundle places the core and, in the smoke package, the fixture (9.4). NotFound if missing.
    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError>;
}

pub struct AdeDirs {
    pub config: PathBuf, pub state: PathBuf, pub data: PathBuf,
    pub cache: PathBuf, pub logs: PathBuf, pub runtime: PathBuf,
}
/// UTF-8, absolute, no `.` or `..`, links resolved in the existing part. Compared as bytes.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct CanonicalPath(String);
/// Text form: Unix "<st_dev>:<st_ino>" in decimal; Windows "<volume serial>:<128-bit file id>" in hex.
/// `same_object` ignores the disk's part: a restart can give a disk another device number (4.3).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct FileId(String);
pub enum CaseSensitivity { Sensitive, Insensitive, Unknown }
pub enum NameProblem { Empty, TooLong { max: usize }, BadChar(char), EdgeHyphen, ReservedName }
pub enum LongPathSupport { NotLimited, Enabled, Disabled { limit: usize } }
```

`recorded_home()`, a free function beside the traits, returns the current user's home as the system's account record spells it (`pw_dir` through `getpwuid_r`), links unresolved. `Paths::home()` stays `$HOME` as written. The function returns None when the lookup fails and outside Linux. The worktree sandbox compares the two (adapters.md 2.1.1).

### 4.2 Directories

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| config | `$XDG_CONFIG_HOME/ade` (`~/.config/ade`) | `%LOCALAPPDATA%\ADE\config` | `~/Library/Application Support/ADE/config` |
| state (the SQLite store) | `$XDG_STATE_HOME/ade` (`~/.local/state/ade`) | `%LOCALAPPDATA%\ADE\state` | `~/Library/Application Support/ADE/state` |
| data (models, downloads) | `$XDG_DATA_HOME/ade` (`~/.local/share/ade`) | `%LOCALAPPDATA%\ADE\data` | `~/Library/Application Support/ADE/data` |
| cache | `$XDG_CACHE_HOME/ade` (`~/.cache/ade`) | `%LOCALAPPDATA%\ADE\cache` | `~/Library/Caches/ADE` |
| logs | `$XDG_STATE_HOME/ade/logs` | `%LOCALAPPDATA%\ADE\logs` | `~/Library/Logs/ADE` |
| runtime (socket, lock) | `$XDG_RUNTIME_DIR/ade` (2.1) | `%LOCALAPPDATA%\ADE\run` | `~/Library/Application Support/ADE/run` (2.1) |
| projects root default | `~/project` | `%USERPROFILE%\project` | `~/project` |
| How resolved | [XDG Base Directory](https://specifications.freedesktop.org/basedir/latest/), with the spec's defaults when a variable is unset, except `XDG_RUNTIME_DIR`, which has no default (2.1) | `SHGetKnownFolderPath` with `FOLDERID_LocalAppData` and `FOLDERID_Profile` ([KNOWNFOLDERID](https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid), [SHGetKnownFolderPath](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shgetknownfolderpath)), not the environment variables, which a parent process can change | the home directory plus the fixed `Library` subpaths, which non-sandboxed apps get from Foundation as well ([using the file system effectively](https://developer.apple.com/documentation/foundation/using-the-file-system-effectively), [file system overview](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/FileSystemOverview/FileSystemOverview.html)) |

Windows uses local rather than roaming app data because ADE's records hold machine paths and pids. On macOS, `~/project` lies outside the folders macOS guards with privacy prompts (Desktop, Documents, Downloads). The folder name `ade`/`ADE` is one constant in `src/portable/names.rs`, since the product name is still open; the slug rule and the Windows device names of 4.4 live in the same file. Every directory is created through `ensure_private_dir`, and `PlatformConfig::root_override` moves all six under one test root.

### 4.3 Canonical paths and file identity (decision 10)

The core stores three things per project and worktree: the display path as the user gave it, the `CanonicalPath`, and the `FileId`. It compares by canonical path first and uses the file id to notice that a different directory now sits at the same path.

`canonicalize(path)`:

- Refuses, with `UnsupportedPath`: a relative path (`NotAbsolute`), a path that is not valid UTF-8 (`NotUtf8`), UNC paths (`\\server\share\…` and `\\?\UNC\…`, `Unc`), device paths (`\\.\…`, `Device`), and `.` or `..` in the part that does not exist yet (`DotComponent`). These are refused in S1, in both contracts (decision 10). A local extended path (`\\?\C:\…`) is accepted, and its prefix is not part of the result; turning a UNC form into anything else is never attempted.
- Resolves the longest existing prefix. Linux: `realpath(3)` ([realpath(3)](https://man7.org/linux/man-pages/man3/realpath.3.html)). macOS: open the prefix and read `fcntl(F_GETPATH)`, which gives the path as stored on disk, case included ([fcntl(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html)). Windows: `CreateFileW` with `FILE_FLAG_BACKUP_SEMANTICS`, then `GetFinalPathNameByHandleW` with `FILE_NAME_NORMALIZED | VOLUME_NAME_DOS`, which resolves symbolic links and junctions and returns a `\\?\` path ([GetFinalPathNameByHandleW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew)); a result under `\\?\UNC\` (a drive mapped to a share) is refused as `Unc`.
- Appends the rest as given. ADE creates only lowercase slugs (4.4), so a new component never differs from an existing one by case alone.

On a case-insensitive volume the existing part comes back in its on-disk case on Windows and macOS, so two spellings of one directory give the same canonical bytes. Git's output paths (for example from `git rev-parse --path-format=absolute`) go through `canonicalize` before the core compares them with anything stored.

`is_within(root, path)` compares components, never string prefixes, so `/home/a/project2` is not within `/home/a/project`. A check of the target of a new worktree canonicalizes its existing parent and then applies `is_within`; a link anywhere in the existing part has already been resolved, so a link out of the root is caught.

`file_id`: Unix `(st_dev, st_ino)` from `stat`; Windows the volume serial number and the 128-bit file id from `GetFileInformationByHandleEx` with `FileIdInfo`, which together "uniquely identify" a file ([FILE_ID_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info), [GetFileInformationByHandleEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfileinformationbyhandleex)). It is stable while the volume stays mounted. On Linux `st_dev` comes from the mount and may change after a remount or a reboot; on any OS a directory can be replaced by another at the same path. A changed file id at an unchanged canonical path therefore proves neither "same object" nor "different object". One rule on every OS, whatever the boot (decision 10, decision 18): such a path is unverified. The core re-runs the object's identity check (for a project or worktree, the repository identity evidence of decision 10), takes no destructive step on it and does not replace the stored file id until that check passes; if it fails, the object is treated as a different one. The canonical path and the file id stay stored side by side, and a stored id is never replaced on path equality alone. An account's folder has no identity evidence of its own like a repository's, and only its client can read it, so accounts.md 1.3 sets what counts there: the same path with the same object, whatever the disk's number (`FileId::same_object`), is the same folder; another object needs the client's sign-in check or the person's word. The folder of a worktree on a disk with another number may be removed when it proves by itself that it is the recorded one (core-ipc.md 4.1). An equal file id is not proof of the same directory either once the first one was deleted: Linux file systems such as ext4 give a freed inode to a new directory, so for a worktree the core also checks Git's own record (core-ipc.md 4.1).

Case: Linux file systems are case-sensitive, apart from directories with case folding, which LX does not test. Windows treats names as case-insensitive by default, and NTFS can flag a single directory case-sensitive ([naming files](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file), [per-directory case sensitivity](https://learn.microsoft.com/en-us/windows/wsl/case-sensitivity)). APFS is case-insensitive unless the volume was formatted as "APFS (Case-sensitive)" ([Disk Utility formats](https://support.apple.com/guide/disk-utility/file-system-formats-dsku19ed921c/mac)). `case_sensitivity(dir)` creates a temporary name in the directory and looks it up in the other case, so ADE never guesses from the OS name; a directory it cannot write gives `Unknown`.

### 4.4 Task folder names

ADE-9b defines the rule (decision 10): lowercase ASCII letters, digits and `-`, 1 to 64 characters, no `-` at either end. `check_slug` checks exactly that, and on every OS it also refuses the Windows device names that fit the rule: `con`, `prn`, `aux`, `nul`, `com1` to `com9` and `lpt1` to `lpt9`, which Windows reserves in every directory, with or without an extension ([naming files](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)). The superscript forms Microsoft also lists cannot occur in an ASCII slug. Refusing them everywhere keeps a repository usable when it moves between systems. S5 turns a title, Russian included, into such a slug. Repositories the owner registers keep the names they already have.

### 4.5 Long paths on Windows

Win32 paths stop at `MAX_PATH` (260) unless both the registry value `HKLM\SYSTEM\CurrentControlSet\Control\FileSystem\LongPathsEnabled = 1` and the executable's `longPathAware` manifest entry are present (Windows 10 1607 and later). Paths with the `\\?\` prefix reach about 32,767 characters through the Unicode APIs ([maximum path length](https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation)). ADE's manifests declare `longPathAware`, and ADE's own file operations use `\\?\` paths whatever the setting. `long_paths()` reports the registry value, which decides what ordinary Win32 calls in ADE's processes accept; a program ADE starts (Git, shells, agent CLIs) has limits of its own and its own manifest, and Git needs `core.longpaths`. Setting the registry value needs an administrator: see 12.3.

### 4.6 Private directories

- Linux and macOS: `mkdir` with mode 0700; then `lstat` must show a directory (not a link), owned by our uid, with no group or other bits. A directory of ours with looser bits is narrowed to 0700; anything else is refused.
- New state files (`create_private_file`): open exclusively with mode 0600 on Unix and check the open handle before writing. For legacy state (`repair_private_file`, Linux), pin the named file with a no-follow handle and set mode 0600 only for a regular file owned by the current user.
- Files (`ensure_private_file`, Linux): `fstat` on the open file must show a regular file owned by our uid; any other mode is narrowed to 0600 with `fchmod` on the same descriptor. The core calls it on a new temporary file before writing its first byte, and on an existing secret file before reading it (core-ipc.md 4.7, 4.8), so a copy made outside the private directory with permissions kept stays the owner's. macOS checks and narrows the same way. Windows (ADE-276) reopens the same file with `ReOpenFile` for `READ_CONTROL | WRITE_DAC` ([ReOpenFile](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-reopenfile)), refuses a directory or a reparse point, and applies the owner and DACL rule of the Windows bullet below with no inheritance flags; `create_private_file` creates the file exclusively and then does the same before returning it.
- Windows: `CreateDirectoryW` with a security descriptor whose owner is the user's SID and whose protected DACL (nothing inherited) grants full control to that SID and to SYSTEM ([CreateDirectoryW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createdirectoryw), [SetSecurityInfo](https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-setsecurityinfo)). An existing directory is opened with `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS` and refused if it is a reparse point (a symbolic link, a junction or a mounted folder, [reparse points](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-points)) or owned by someone else; otherwise its DACL is replaced by the protected one. The two entries carry `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`, so files and folders made inside inherit the same two. Missing parents are created the same way; parents that exist are left as they are. "Owned by someone else" means an owner other than the user's SID and other than the token's default owner: on an elevated token (an administrator's console, a GitHub-hosted runner) Windows makes Administrators the owner of new objects by default ([TOKEN_OWNER](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-token_owner)), so a folder the user made outside ADE in such a session is still the user's own. Files: the same two entries without inheritance flags. `windows_private_dir_descriptor` and `windows_private_file_descriptor` read the owner and DACL back on the hosted Windows job.

- Links (`link_directory`): `symlink(2)` on Linux and macOS, `CreateSymbolicLinkW` with `SYMBOLIC_LINK_FLAG_DIRECTORY` on Windows ([CreateSymbolicLinkW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createsymboliclinkw)), which needs the privilege or Developer Mode there. It refuses a `link` that exists. The caller makes `target` private first (`ensure_private_dir`) and canonicalizes through the link afterwards (4.3), so a launch can check where the link leads. ADE-95 uses it for the shared Codex store (accounts.md 2.4).

### 4.7 Git on every OS

ADE-9b runs every Git command with hooks off. `core.hooksPath=/dev/null` is a Unix path, and how Git for Windows treats it is not something this contract verified. `Paths::empty_dir()` gives an ADE-owned private directory (`<data>/empty`) that means "no hooks" to Git on every OS; The core passes it as `core.hooksPath` on every Git command (`core-ipc.md` 4.4.3). Each call checks that the directory is still private and has no entries; if anything has appeared in it, the call returns `Conflict` and empties nothing, because a file there would be a hook Git runs. `git_hooks_path_empty` (9.3) checks on LX and WV that Git uses this directory: in a throwaway repository whose `.git/hooks/pre-commit` writes a marker, `git -c core.hooksPath=<empty_dir> commit` succeeds and writes no marker, while the same commit without the option writes it.

### 4.8 Durable rename

A power loss can lose a new file's directory entry even after the file's data was flushed, and ADE-9b's store backups need that entry on disk (decision 17). The portable calls are `sync_file`, `durable_rename` and `sync_dir`; 4.9 puts them in order. Each OS gives a different strength of promise, and the table states it as documented, with nothing weaker substituted.

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| `sync_file` | `fsync` ([fsync(2)](https://man7.org/linux/man-pages/man2/fsync.2.html)) | `FlushFileBuffers`, which writes the file's buffered data ([FlushFileBuffers](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)); it needs write access, so a file open only for reading is reopened for writing with `ReOpenFile` and flushed through that handle | `fcntl(F_FULLFSYNC)`, which does what `fsync` does and then asks the drive to flush its cache; `fsync` alone does not ([fsync(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fsync.2.html), [fcntl(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html)). If the file system refuses it: `Unsupported`, with no `fsync` fallback |
| Rename without replacing | `renameat2` with `RENAME_NOREPLACE`, supported on ext4, btrfs, tmpfs and xfs among others; a file system without it gives `EINVAL`, reported as `Unsupported` ([rename(2)](https://man7.org/linux/man-pages/man2/rename.2.html)) | NTFS only: the file system name from `GetVolumeInformationByHandleW` must be `NTFS`, else `Unsupported` before anything changes ([GetVolumeInformationByHandleW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationbyhandlew)). `from` is opened with `GENERIC_READ`, `GENERIC_WRITE` and `DELETE` and with `FILE_FLAG_WRITE_THROUGH`, then renamed through that handle with `SetFileInformationByHandle(FileRenameInfo)` and `ReplaceIfExists` FALSE, which returns an error when `to` exists ([SetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle), [FILE_RENAME_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)) | `renamex_np` with `RENAME_EXCL`, on file systems that support it ([Darwin rename(2)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/rename.2)) |
| Directory entry durable (`durable_rename`, `sync_dir`) | `fsync` on a descriptor of the directory, because `fsync` of the file alone does not ensure that its directory entry has reached disk ([fsync(2)](https://man7.org/linux/man-pages/man2/fsync.2.html)) | the rename itself, sent through the write-through handle: Microsoft documents that "a write-through request via FILE_FLAG_WRITE_THROUGH also causes NTFS to flush any metadata changes, such as a time stamp update or a rename operation, that result from processing the request" ([CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)). Then `FlushFileBuffers` on the same handle, the other way Microsoft names to store metadata changes ([file caching](https://learn.microsoft.com/en-us/windows/win32/fileio/file-caching)); its failure is `NotDurable`. `MoveFileExW` is not used: its write-through promise covers moves done as copy and delete ([MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)). `sync_dir` (ADE-276) opens the directory itself for writing with `FILE_FLAG_BACKUP_SEMANTICS`, the flag that gives a directory handle at all ([CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)), and calls `FlushFileBuffers` on it, which needs write access ([FlushFileBuffers](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)). Microsoft's page names files and volumes and promises nothing more for a directory, so a directory flush that works never replaces a file's own flush (4.9); a file system that refuses the call gives `Unsupported` | `fcntl(F_FULLFSYNC)` on a descriptor of the directory. Apple's page predates APFS and does not say whether every file system accepts it on a directory, so this is untested until a Mac exists; a refusal is `Unsupported` |

`durable_rename` flushes the directory once before it renames (Linux and macOS) or checks for NTFS (Windows), so a file system that cannot give the promise gives `Unsupported` while nothing has changed. A failure of the flush after the rename gives `NotDurable`: the file now has its new name, and only the durability of that name is in doubt. An existing `to` gives `Conflict` and is left untouched.

During backup recovery, a leftover that has been renamed but still returns `NotDurable` after the repeated flush is reported at its final path in `Published::unconfirmed` (4.9).

### 4.9 Store backup publication (decision 17)

One procedure, defined here and called by ADE-9b before every migration of its store. The SQLite steps are ADE-9b's code, passed in as callbacks, because this crate does not link SQLite; the file-system steps and their order are the platform's. No migration starts without a confirmed result: a backup written by this call, flushed, verified and durably published. An unconfirmed file, a leftover included, never counts.

```rust
// src/backup.rs
pub enum Verdict { Valid, Invalid { reason: String } }
pub struct Published {
    /// Leftovers this call published under their own final names: earlier versions' backups.
    pub recovered: Vec<PathBuf>,
    /// Leftovers left as they are, because their check or publication was inconclusive.
    pub retained: Vec<PathBuf>,
    /// Earlier backups renamed to their final paths whose durability remains unconfirmed.
    pub unconfirmed: Vec<PathBuf>,
}
/// Blocking. Ok only when a backup written by this call has been flushed, verified and durably
/// published at `final_path`; only then may the migration start. `write` must create the database at
/// the given path (ADE-9b: `VACUUM INTO`). `verify` opens a file read-only and checks it against the
/// version its own final name records, never the store's current one: Ok(Valid); Ok(Invalid) when
/// it is provably not a usable backup; Err when the check could not finish, which counts as
/// inconclusive. A failed `write`, or a `verify` of the new backup that is not Ok(Valid), comes back
/// as `Backup { step, detail }`.
pub fn publish_backup(
    paths: &dyn Paths,
    final_path: &Path,
    write: &mut dyn FnMut(&Path) -> Result<(), String>,
    verify: &mut dyn FnMut(&Path) -> Result<Verdict, String>,
) -> Result<Published, PlatformError>;
```

The caller holds the instance guard, so nothing else writes in the directory. The steps:

1. **Leftovers.** Each `<name>.tmp-<16 hex>` in `final_path`'s directory comes from an earlier run that stopped part way, and none counts as a backup for this call's migration. For each one, in this order: `sync_file`, then `verify`, which judges it by the version in `<name>` (ADE-9b names backups `ade-v<v>-<UTC time>.sqlite3`, its 6.4), so a v1 snapshot left behind by a committed v1-to-v2 upgrade is checked as the v1 backup it is.
   - `Valid`, and `<name>` does not exist and differs from this call's `final_path`: run `durable_rename` to `<name>`. On success the final path goes in `recovered`. On `NotDurable`, repeat the flush once and put the final path in `recovered` if it succeeds or `unconfirmed` if it fails. On any other error the temporary path goes in `retained`.
   - `Valid`, and `<name>` exists or names this call's `final_path`: keep the leftover in `retained`.
   - `Invalid`: deleted, because the check proved it is not the backup its name says, as with the output of an interrupted `VACUUM INTO`, which SQLite says "might be incomplete and corrupt" ([VACUUM](https://sqlite.org/lang_vacuum.html#vacuuminto)).
   - A failed flush, or `verify` returning Err: it stays, in `retained`.

   Leftovers never count as the new backup. ADE-9b decides how the owner sees `retained` and `unconfirmed` files.
2. **Temporary name.** `<final file name>.tmp-<16 random hex digits>` in the same directory, so the rename stays on one volume. It must not exist; `VACUUM INTO` requires a missing or empty file (same page).
3. **Write.** `write(temp)`. ADE-9b runs `VACUUM INTO` on a connection with `synchronous` FULL, with which SQLite syncs the output after writing it (same page).
4. **Flush.** `sync_file` on the temporary file. On macOS this adds the drive-cache flush that SQLite's own sync does not ask for unless `PRAGMA fullfsync` is on ([PRAGMA](https://sqlite.org/pragma.html)).
5. **Verify.** `verify(temp)`: ADE-9b opens it read-only, `PRAGMA integrity_check` must return the single row `ok`, and `user_version` must equal the version in the name, which for this call's backup is the store's. Only `Valid` goes on.
6. **Publish.** `durable_rename(temp, final_path)`.
7. **Ok.** `Published`, and only now may the migration start.

Failure outcomes. A failure in step 2 creates nothing. This call's own temporary file is deleted on any failure in steps 3 to 5 and on `Conflict` or `Unsupported` in step 6: the store has not changed, so the file holds nothing the store does not. The error is returned, no file appears under `final_path`, and the migration does not start. `NotDurable` in step 6: the platform repeats the durability step once. Linux and macOS repeat `sync_dir`. Windows runs `sync_dir` and then, whatever it returned, `FlushFileBuffers` through a new write-through handle on the renamed file (4.8); the repeat holds only when that file flush works and the directory flush works or is `Unsupported`. If the repeat fails, the platform returns `NotDurable`. The file under `final_path` is then a complete, verified backup whose name is not confirmed durable. It does not count, the migration does not start, and the procedure keeps the file and never deletes or overwrites it; the next attempt writes a new backup under a new name. A crash at any step leaves nothing new, a leftover that step 1 settles, or a published backup.

What Ok promises, on every OS: the new backup's contents and its name are on stable storage as the OS documents it. Linux: `fsync` of the file and of the directory. macOS: `F_FULLFSYNC` of both. Windows: the write-through rename on NTFS and `FlushFileBuffers` (4.8). Where the platform cannot establish that, because a file system refuses the flush or a Windows volume is not NTFS, the result is an error and the migration stays blocked on that store.

## 5. Shell and environment

### 5.1 Interface

```rust
pub trait Shells: Send + Sync {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError>;
    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError>;
    /// The environment a new terminal or agent starts from (5.3). Linux and macOS: the probe's result,
    /// cached; `refresh` probes again. Windows: rebuilt from the registry on every call, `refresh` or
    /// not, because that costs no process start. Blocking, bounded by 10 s. Never fails for a probe
    /// problem: it falls back and says why. Carries the locale fallback of 5.4; sets no terminal
    /// variable.
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError>;
    /// Searches PATH (and PATHEXT on Windows) in `env`. Returns an absolute path.
    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError>;
    /// Every program the search meets, the one `resolve_program` returns first. Windows, where a
    /// command file can hide a program further along PATH. Elsewhere only that one.
    fn find_programs(&self, name: &OsStr, env: &Environment) -> Vec<PathBuf>;
}

pub struct BaseEnvironment { pub env: Environment, pub source: EnvSource, pub warnings: Vec<EnvWarning> }
pub enum EnvSource { LoginShell { kind: ShellKind }, UserProfileBlock, Inherited }
pub enum EnvWarning {
    ProbeTimedOut { after: Duration },
    ProbeExited { status: ExitStatus },
    ProbeOutputMissing,
    /// The profile wrote to stdout or stderr; only the byte count is kept.
    ProbeNoise { bytes: usize },
}

/// Called by the core binary's main() first thing when argv[1] is `--ade-env-dump`: writes the process
/// environment, NUL-separated, to the file named by argv[2] and exits.
pub fn env_dump_main() -> !;

pub struct ShellInfo { pub kind: ShellKind, pub program: PathBuf, pub args: Vec<OsString>, pub version: Option<String> }
pub enum ShellKind { Bash, Zsh, Fish, Sh, Pwsh, WindowsPowerShell, Cmd, GitBash, Other(String) }
```

The search on Windows (`src/portable/win_search.rs`, unit-tested on Linux) reads PATH and PATHEXT from `env`, never from the core's own environment. It takes the absolute folders of PATH in their order and skips relative ones. In each folder it adds the extensions of PATHEXT to the name, or `.COM;.EXE;.BAT;.CMD` when `env` has no PATHEXT. Only these four count, because every other one opens through a file association. `.exe` and `.com` come before the command files whatever PATHEXT's order. A name that already ends in one of the four is taken as it is. The editor search uses the same rule with programs only. Which match a client starts from is accounts.md 2.1's rule.

### 5.2 Default shell

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Default | the user's login shell from `getpwuid(getuid())->pw_shell` ([getpwuid(3)](https://man7.org/linux/man-pages/man3/getpwuid.3.html)), started as a login shell (`-l`) | `pwsh.exe` (PowerShell 7) if installed, else `powershell.exe` (Windows PowerShell 5.1), with `-NoLogo`. The two install side by side as separate programs ([installing PowerShell](https://learn.microsoft.com/en-us/powershell/scripting/install/installing-powershell-on-windows)) | the login shell from the user record, zsh by default since macOS 10.15 ([Apple: zsh as the default shell](https://support.apple.com/en-us/102360)), started with `-l` |
| Also offered | bash, zsh, fish and sh where installed | `cmd.exe` (`%ComSpec%`); Git Bash from the Git for Windows install (`<git>\bin\bash.exe --login -i`). WSL stays out of S1 | bash; fish where installed |

How Windows finds them (`src/windows/shell.rs`, the rules in `src/portable/win_shells.rs`). `available` lists only what is installed, the default first: PowerShell 7, Windows PowerShell, `cmd.exe`, Git Bash.

- PowerShell 7: `pwsh.exe` on the user's PATH, where its installer, the Store, winget, Scoop and the .NET tool put it; else the highest `<n>` of 7 or more in `%ProgramFiles%\PowerShell\<n>`. A preview's folder is not taken.
- Windows PowerShell: `WindowsPowerShell\v1.0\powershell.exe` in the system directory.
- `cmd.exe`: `%ComSpec%` when it names a `cmd.exe` that is there, else the one in the system directory.
- Git Bash: the folder Git's installer records in `Software\GitForWindows` (`InstallPath`), the user's own install before the machine's; else the install that a `git.exe` on PATH belongs to. `bash.exe` is never searched on PATH, because the one in the system directory starts WSL.

### 5.3 How the user's PATH reaches agents

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| What the core inherits | the systemd user manager's environment (`environment.d` and whatever the desktop session imported) ([environment.d](https://www.freedesktop.org/software/systemd/man/latest/environment.d.html)). It usually lacks PATH entries added in shell startup files, such as `~/.cargo/bin`, `~/.bun/bin` or version managers | the environment of the process that started it, frozen at that moment; changes an installer makes later do not reach a running process ([environment variables](https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables)) | a LaunchAgent gets launchd's minimal PATH. Login shells build PATH with `path_helper` from `/etc/paths` and `/etc/paths.d` ([path_helper(8), mirror](https://keith.github.io/xcode-man-pages/path_helper.8.html)) |
| `base_environment` | the probe below, `EnvSource::LoginShell` | `CreateEnvironmentBlock` with the user's token and `bInherit = FALSE` on every `base_environment` call, cached or not, so the core's per-terminal `base_environment(false)` still sees a PATH entry an installer has just added ([CreateEnvironmentBlock](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createenvironmentblock)); `EnvSource::UserProfileBlock` | the probe below, zsh by default |
| Agents | S10's detector stores each client's absolute path; `resolve_program` serves names the owner types. A child's environment is `base_environment` plus ADE's own variables (account home, task ids) and the caller's overrides, which the core merges with `Environment::set`, after refusing caller names for which `Environment::is_reserved` holds | same; on Windows the merge compares names case-insensitively, and `is_reserved` ignores case on every OS (1.3) | same |

The probe (Linux and macOS). Which files a shell reads depends on how it starts:

- bash as a login shell, interactive or not, reads `/etc/profile` and then the first of `~/.bash_profile`, `~/.bash_login` and `~/.profile`; an interactive non-login shell reads `~/.bashrc` ([Bash startup files](https://www.gnu.org/software/bash/manual/html_node/Bash-Startup-Files.html)). A non-interactive login shell therefore reads `~/.bashrc` only if the profile sources it, as Fedora's default `~/.bash_profile` does (`/etc/skel/.bash_profile` on this workstation, read 2026-12-08).
- zsh reads `.zshenv` always, `.zprofile` and `.zlogin` as a login shell, and `.zshrc` only when interactive ([zsh startup files](https://zsh.sourceforge.io/Doc/Release/Files.html)).
- fish reads `config.fish` and `conf.d` on the startup of every shell, interactive or login or not ([fish configuration](https://fishshell.com/docs/current/index.html)).

So the probe starts the shell as an interactive login shell, `<shell> -l -i -c 'exec "<core exe>" --ade-env-dump "<file>"'` for bash, zsh and fish, which covers each shell's profile and its interactive file (bash's `~/.bashrc` still through the profile). Other shells get `-l -c`. Details:

- The environment travels in a file the platform creates with mode 0600 in the runtime directory, never on stdout, so text a profile prints cannot mix with it. stdout and stderr go to the log as byte counts only (`ProbeNoise`).
- stdin is the null device; the probe runs through `spawn_piped` in its own containment unit, bounded at 10 s, and the platform kills the unit afterwards in every case. The platform owns that cleanup.
- If the probe times out, exits non-zero or writes no file, `base_environment` returns the inherited environment with `EnvSource::Inherited` and the warning; the core shows it in the UI.
- On Windows there is no probe. If Windows does not give the user's block, `base_environment` returns the inherited environment with `EnvSource::Inherited` and the warning `ProbeOutputMissing`.
- The core service card owns the dispatch: `main()` calls `env_dump_main()` before anything else when `argv[1]` is `--ade-env-dump`.

### 5.4 Terminal type and locale

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| `TERM` | `xterm-256color` | `xterm-256color`: native programs ignore it, Git Bash and other MSYS tools read it | `xterm-256color` |
| `COLORTERM` | `truecolor` | `truecolor` | `truecolor` |
| `TERM_PROGRAM` | `ADE` | `ADE` | `ADE` |
| Locale (set by `base_environment`) | `LANG` and `LC_*` as the probe found them; if none of `LC_ALL`, `LC_CTYPE` and `LANG` names UTF-8, `LANG=C.UTF-8` | none: no `LANG`; the pseudoconsole talks UTF-8 to ADE whatever the console code page | as on Linux, but the fallback is `<language>_<REGION>.UTF-8` from the user's current locale, else `en_US.UTF-8`; a LaunchAgent's environment has no `LANG` at all |

One owner for each, matching `core-ipc.md` 4.5.3: the core's terminal launch sets `TERM`, `COLORTERM` and `TERM_PROGRAM` with these values on top of `base_environment`, which does not set them; `base_environment` itself applies the locale fallback, on every OS where the row above has one, so Git and agents started through `spawn_piped` get it too, and reading the macOS user's locale stays in this crate.

### 5.5 The host OS and the vendor's install folder (ADE-90)

The core never selects an OS with `cfg`. `host_os()` returns `HostOs::Linux`, `Macos` or `Windows` for the build, and `is_runnable_file(path)` says whether a path is a regular file the user can run (a link is followed; on Linux and macOS it needs an execute bit, on Windows any regular file). accounts.md 2.7 uses them to pick a client's install plan and to look in the vendor's default install folder when PATH misses a fresh install.

## 6. Secret store

### 6.1 Interface

```rust
pub trait SecretStore: Send + Sync {
    /// Never prompts and never blocks on the user.
    fn status(&self) -> SecretStoreState;
    /// Blocking. With Interaction::Allowed the OS may show an unlock or access prompt and the call waits
    /// for the user up to 120 s, so only owner-initiated actions pass Allowed. Background work passes
    /// NotAllowed and gets SecretStore { state: Locked } instead of a prompt.
    fn get(&self, key: &SecretKey, interaction: Interaction) -> Result<Option<SecretValue>, PlatformError>;
    fn set(&self, key: &SecretKey, label: &str, value: &SecretValue, interaction: Interaction)
        -> Result<(), PlatformError>;
    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError>;
    /// ADE's own entries only (service "ADE"). `partial` is true when locked entries were skipped
    /// because interaction was not allowed.
    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError>;
}

/// A stable ADE id such as "endpoint:<uuid>". The service name is always "ADE".
/// Must not contain anything secret: stores keep it unencrypted.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct SecretKey { pub account: String }

/// Zeroized on drop. Debug and Display print "<secret, N bytes>".
pub struct SecretValue(zeroize::Zeroizing<Vec<u8>>);
impl SecretValue {
    /// InvalidInput above MAX_LEN.
    pub fn new(bytes: Vec<u8>) -> Result<Self, PlatformError>;
    pub fn expose(&self) -> &[u8];
    pub fn len(&self) -> usize;
    pub const MAX_LEN: usize = 2048;
}

pub struct SecretList { pub keys: Vec<SecretKey>, pub partial: bool }
pub enum Interaction { Allowed, NotAllowed }
#[derive(Clone, Debug)]
pub enum SecretStoreState { Available, Locked, Unavailable { reason: String } }
```

### 6.2 What ADE keeps there

S1 defines the store; S6, S7, S10 and S12 put things in it:

- API keys of endpoints and metered accounts the owner adds to ADE: the OpenAI-compatible speech endpoint (S6), and API keys of accounts 1.9, read by the core for the launch's helper.
- Keys ADE makes for itself and must keep across restarts: the signing key of paired phone sessions and the LAN TLS private key (S7), and any persistent key S12 decides it needs.
- Never: vendor client credentials (they stay in each client's own files or keyring, and ADE never reads them), the owner credential (memory only), anything outside a throwaway entry during tests.

The 2048-byte cap sits under Windows' `CRED_MAX_CREDENTIAL_BLOB_SIZE` of 5 × 512 bytes ([CREDENTIALW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)) and applies on all three systems, so a secret that works on one works on all.

### 6.3 Per OS

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Store | Secret Service on the session D-Bus: an item with a label and the attributes `service=ADE`, `account=<id>` in the default collection ([Secret Service API](https://specifications.freedesktop.org/secret-service-spec/latest/), [lookup attributes](https://specifications.freedesktop.org/secret-service-spec/latest/lookup-attributes.html)). Providers: GNOME Keyring, KeePassXC, or KWallet, which added the Secret Service API in KDE Frameworks 5.97 ([KDE Frameworks 5.97](https://kde.org/announcements/frameworks/5/5.97.0/)) | Credential Manager generic credential: `CRED_TYPE_GENERIC`, target `ADE/<id>`, `CRED_PERSIST_LOCAL_MACHINE`, not `CRED_PERSIST_ENTERPRISE`, which roams to the user's other computers ([CredWriteW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew), [CREDENTIALW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)) | Keychain generic password through the SecItem API: `kSecClassGenericPassword`, `kSecAttrService = "ADE"`, `kSecAttrAccount = <id>` ([kSecClassGenericPassword](https://developer.apple.com/documentation/security/ksecclassgenericpassword), [SecItemAdd](https://developer.apple.com/documentation/security/secitemadd(_:_:))), in the file-based login keychain until S9 (12.2) |
| Selecting it | the default collection (alias `default`) | the user's own credential set | explicitly the login keychain, not the default keychain or the search list: every query sets `kSecUseDataProtectionKeychain = false` ([kSecUseDataProtectionKeychain](https://developer.apple.com/documentation/security/ksecusedataprotectionkeychain)), adds go to `kSecUseKeychain` and searches to `kSecMatchSearchList` ([kSecUseKeychain](https://developer.apple.com/documentation/security/ksecusekeychain), [kSecMatchSearchList](https://developer.apple.com/documentation/security/ksecmatchsearchlist)), each naming `~/Library/Keychains/login.keychain-db` opened with `SecKeychainOpen` ([SecKeychainOpen](https://developer.apple.com/documentation/security/seckeychainopen(_:_:)), deprecated since macOS 10.10 and still present; Apple offers no other way to name a file-based keychain) |
| `NotAllowed` | never calls `Unlock`; an item in a locked collection gives `Locked` | nothing to unlock while the user is logged on | `kSecUseAuthenticationUI = kSecUseAuthenticationUIFail`, which returns `errSecInteractionNotAllowed` instead of asking ([kSecUseAuthenticationUIFail](https://developer.apple.com/documentation/security/ksecuseauthenticationuifail), deprecated since macOS 11), and `kSecUseAuthenticationContext` with an `LAContext` whose `interactionNotAllowed` is true ([kSecUseAuthenticationContext](https://developer.apple.com/documentation/security/ksecuseauthenticationcontext), [interactionNotAllowed](https://developer.apple.com/documentation/localauthentication/lacontext/interactionnotallowed)). Whether these stop the file-based keychain's access prompt is unverified until a Mac exists (12.2) |
| `Allowed` and the prompt | `Unlock` returns a prompt object; the platform calls `Prompt` and waits for `Completed`; `dismissed = true` is `UserDenied`; after 120 s it calls `Dismiss` and returns `Timeout` ([prompts](https://specifications.freedesktop.org/secret-service-spec/latest/prompts.html), [locking and unlocking](https://specifications.freedesktop.org/secret-service-spec/latest/unlocking.html)) | no prompts | the OS prompt; `errSecUserCanceled` is `UserDenied` ([errSecUserCanceled](https://developer.apple.com/documentation/security/errsecusercanceled)). There is no API to cancel the prompt: after 120 s the caller gets `Timeout`, and the call's late result is discarded |
| Not found | no matching item: `Ok(None)` | `ERROR_NOT_FOUND`: `Ok(None)` ([CredReadW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw)) | `errSecItemNotFound`: `Ok(None)` |
| Unavailable | no Secret Service on the bus (CI VM, headless): `Unavailable`; ADE keeps working, and features that need a secret say so | `ERROR_NO_SUCH_LOGON_SESSION`, a logon session without a credential set: `Unavailable` ([CredReadW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw)) | the login keychain cannot be opened: `Unavailable` |
| `status()` | reads the default collection's `Locked` property, which asks nothing | `Available` when the logon session has a credential set, including when it is empty. The read-only check uses the reserved target `ADE/`, which has no id. | `Available` unless the login keychain cannot be opened; `Locked` shows only through a `NotAllowed` call |
| `list()` | `SearchItems` on `service=ADE`, which returns unlocked and locked items separately; locked ones need an unlock to read, so with `NotAllowed` they are skipped and `partial` is true | `CredEnumerateW` with the filter `ADE/*`; returns only generic entries with a nonempty ADE id and sets `partial` to false | a search with `kSecMatchLimitAll` and `kSecReturnAttributes`; with `NotAllowed`, as for `get` |
| Who else can read an item | any client in the user's session while the collection is unlocked; the spec leaves per-client unlocking to the service | any process of the same user | apps on the item's access list; any other app causes a prompt |

Secret Service implementations keep attributes unencrypted for lookup (spec, lookup attributes), which is why `SecretKey` must hold nothing secret. On Windows, ADE wipes the credential blobs returned by `CredReadW` and `CredEnumerateW` before calling `CredFree`. Windows matches credential target names without regard to case, so IDs that differ only in case refer to the same entry. ADE rejects labels with NUL or more than 255 UTF-16 code units, and target names longer than 32,767 UTF-16 code units including the `ADE/` prefix ([`CREDENTIALW`](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw#members)).

The Linux client is the pure-Rust `oo7` crate (MIT), not libsecret, the C library the task names next to Secret Service. Both speak the same D-Bus API; `oo7` avoids linking a C library and GLib into the core and needs nothing from the build machine. This is a deliberate choice, and L2 may raise it with the lead.

## 7. Sandbox hook

```rust
pub trait Sandbox: Send + Sync {
    fn capability(&self) -> SandboxCapability;
    /// A LaunchSpec that runs `spec` inside the sandbox (Linux: bwrap with arguments built from `profile`).
    fn wrap(&self, spec: &LaunchSpec, profile: &SandboxProfile) -> Result<LaunchSpec, PlatformError>;
}

pub enum SandboxCapability {
    Bubblewrap { program: PathBuf, version: String },
    None { reason: &'static str },
}

#[derive(Clone, Debug)]
pub struct SandboxProfile {
    /// Apply in order. A later child mount can narrow an earlier directory bind.
    pub mounts: Vec<SandboxMount>,
    pub network: NetworkPolicy,
    pub die_with_parent: bool,
}

#[derive(Clone, Debug)]
pub enum SandboxMount {
    Bind { source: PathBuf, destination: PathBuf, access: MountAccess },
    BindFile { source: Arc<File>, destination: PathBuf, access: MountAccess },
    Tmpfs { destination: PathBuf, access: MountAccess },
    Mask { destination: PathBuf },
}

#[derive(Clone, Copy, Debug)]
pub enum MountAccess { ReadOnly, ReadWrite }

#[derive(Clone, Copy, Debug)]
pub enum NetworkPolicy { Host, None }
```

In S1 every implementation returns `SandboxCapability::None`, `wrap` returns `Unsupported`, and `LaunchSpec::sandbox` must be `None`. ADE-228 supersedes ADE-1b's plan to sandbox every Linux role. The implementation adds Bubblewrap on Linux for roles that select `worktree` (adapters.md 2.1.1, control.md 4.1). `off` is the default. Windows and macOS report `None` with their platform reason until their own card.

Use absolute paths. Resolve and validate host paths before wrapping. Open `BindFile` sources without following links, and carry the open descriptors through the wrapper until it installs the mounts. This stops a changed link from selecting the wrong file between validation and launch. Overlay read-only entries after writable ancestors. In particular, mounting a writable admin directory must leave the files that point it back to the shared repository read-only. `Tmpfs` supports the private writable `/tmp` and any private parent views the client needs. `Mask` hides the named host path. The platform owns the process and device mounts and the bounded setup confirmation. The core supplies the generation's files and capability by path (control.md 3.2).

Keep the controlling PTY in the wrapped launch. The role gets its own PTY, with Bubblewrap launching the client directly on the slave. There is no unsandboxed command interpreter on that slave to execute injected input. On the ADE-228 baseline, the Unix platform starts `spec.program` directly and gives the child the controlling terminal (`crates/ade-platform/src/unix/process.rs:13-32,57-73`). The core passes the agent spec to the PTY (`crates/ade-core/src/pty/lifecycle.rs:570-591`).

## 8. WebView differences the UI must handle

- **Folder fields (ADE-768).** The desktop window offers the system folder dialog beside the projects folder in Settings and in manual project registration. The dialog fills the editable path field. Closing it leaves that field as it was. The browser keeps the path field without the system dialog.

The engine differences that touch this contract or every screen:

- Three engines that update on their own schedules: WebKitGTK from the distribution, WebView2 Evergreen from Microsoft, WKWebView with macOS ([Tauri webview versions](https://v2.tauri.app/reference/webview-versions/)). Every smoke receipt records the engine and its version.
- The shipping desktop UI reaches the core through the Tauri bridge, in both contracts. The app's origin differs per OS (`http://<scheme>.localhost` on Windows, `<scheme>://localhost` on macOS and Linux, [Tauri config](https://v2.tauri.app/reference/config/)), which matters only to a carrier opened from the page: the S1 test-only loopback carrier and S7's LAN listener decide then.
- WebGL2 can be missing or lost; xterm.js then uses its DOM renderer.
- CSS: a solid panel under optional `backdrop-filter`, `vh` before `dvh`, media queries beneath container queries, fonts bundled as WOFF2 and loaded before the first terminal fit.
- Input: KDE Compose (Tauri #15859), IBus composition (xterm.js #6325), macOS dead keys and Option as Meta, the Windows IME. Shortcuts use Cmd on macOS and Ctrl elsewhere. Every shortcut hint names its keys as the system does: the symbols in the order ⌃⌥⇧⌘ on macOS («⇧⌘T», «⌃⇧F6»), words joined by «+» elsewhere («Ctrl+Shift+T»). A key the terminal takes with Control keeps Control on macOS too, so its hint shows ⌃, never «Ctrl» and never ⌘, since ⌘ with a key never reaches the program (Mac-4). In a terminal on macOS, Option+← and Option+→ send `ESC b` and `ESC f`, the word moves Terminal.app sends for them. Option with another key types the character of the keyboard layout; with the app setting `terminal_option_as_meta` (core-ipc.md 20), off by default, it sends `ESC` and the key, in open terminals too, without a reload. Settings and the command palette offer that setting on macOS only: not on an iPhone or an iPad, even when iPadOS in desktop mode reports a Mac, which a touch screen tells apart. An iPhone and an iPad keep Cmd for shortcuts. A core older than the setting answers `not_found` for it; the window then keeps the value it saved on the device, and every other error of that setting, and `not_found` of any other setting, stays an error.
- The macOS menu bar holds the application menu of a Mac app: «About adehq», «Settings…» on ⌘, , Services, Hide, Hide Others, Show All and Quit; File with «New Terminal» on ⌘T and Close Window; Edit with Undo, Redo, Cut, Copy, Paste and Select All; View with «Command Palette…» on ⌘K and Full Screen; Window with Minimize, Zoom and Bring All to Front. The items that are actions of the interface send the page the action's id from `ui/src/actions/keys.ts`, and the page runs what its keys run, so a dialog that keeps its keys keeps the menu's too. Such an item brings the window forward first, or opens it when it was closed to the Dock; an item chosen before the page listens waits for it, and only the last one counts. Linux and Windows show no menu bar (Mac-4).
- The menu bar speaks the window's language (ADE-618). Its words are the catalogs `ui/src/i18n/menu-bar/`: the items of the interface carry the window's names, the usual ones the words macOS itself uses. The page tells the words when it opens and on each change of the language (`window_menu_words`), and the desktop puts them on the items it has. It does not replace the menu, because muda 0.22 ends the tracking of a menu it drops, which would close the one the person holds open. The words last told are kept as `menu-words.json` in the state directory (4.2) and stand while no window is open and at the next start until the page speaks; before any page has spoken, and when the file does not fit this version's items, the menu is English. «New Terminal» is unavailable while ⌘T would do nothing on the page: the page asks one rule for both (`newTerminalHere` in `ui/src/actions/registry.ts`, and no dialog that keeps its keys) and tells the answer on each change (`window_menu_new_terminal`). It is also unavailable while no window is open. The name of the first menu, and the items macOS adds to Edit and Window, are the system's.
- A hidden or minimized view throttles timers and animation frames, at least in WebView2 (ADE-9d, hypothesis 2). WKWebView gives no frames to a window that opens behind another one. Neither the connection to the core nor terminal readiness waits for animation frames of a hidden window, and smoke runs use an interactive session (9.1).
- The window's header and language (ADE-19, `src/desktop.rs`). On Linux and macOS the page's top bar is the window's header, with no system title bar above it (`OWN_WINDOW_FRAME`). Linux has no system frame: the page draws the window buttons, moves the window from the header's empty space and maximizes it on a double-click there. macOS keeps its frame (ADE-199, `TRAFFIC_LIGHTS`): the title bar has Tauri's `Overlay` style, transparent, without its title, over the page, so the traffic lights, rounded corners, shadow and edge resizing stay the system's; the header leaves the traffic lights its leading corner, draws no window buttons, and moves the window as on Linux. A double-click there does what the person chose in macOS for a title bar (`AppleActionOnDoubleClick`, read at each double-click): zoom, also for `Fill` and without a choice, minimize, or nothing (ADE-647). The window takes the first press while it is inactive, and that press acts as on an active window: from the header's empty space it starts a move, and on a control it acts, so the click that activates the window is never lost (tauri#4316). After Cmd+Tab macOS itself drops a press made within about a quarter of a second of the keys, in any app, before the window gets it: measured on macOS 15, where TextEdit lost it at the same delays (ADE-199). Event: ADE-199 fix round 2 let that press only activate the window, and on macOS the first click on the command palette button, also right after Cmd+Tab, opened nothing. Every other surface that reaches the window's top start corner, such as the keyboard skip link, the sections drawer and the full-window handover pack, starts below the traffic lights. In full screen the lights leave the page, and with the mouse at the upper edge macOS slides them out in a strip of its own over the header, so no surface keeps them room there. The room goes as the page gets its new size, and comes back at macOS's notice that the way out begins (`on_full_screen`), before the smaller window is seen (ADE-633). Windows keeps the system title bar. The page's language comes from `interface_locale()`: WebKitGTK sets `navigator.language` from its web process's `LC_CTYPE` alone, and to `en-US` when the C library lacks that locale ([LanguageUnix.cpp](https://github.com/WebKit/WebKit/blob/webkitgtk-2.54.3/Source/WTF/wtf/unix/LanguageUnix.cpp), [WebProcessMainGtk.cpp](https://github.com/WebKit/WebKit/blob/webkitgtk-2.54.3/Source/WebKit/WebProcess/gtk/WebProcessMainGtk.cpp)), so `LANGUAGE` and `LC_MESSAGES` never reach it. `interface_locale()` reads them in gettext's order (`src/portable/locale.rs`); WebView2 and WKWebView follow the system language themselves.
- The system's colour scheme (ADE-204, `src/desktop.rs`). The window states it to the page before the page loads, again once it has loaded, and on each change of the window's theme. On Linux `system_scheme()` reads `color-scheme` of `org.freedesktop.appearance` from the desktop portal ([Settings portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html)): 1 is dark, 2 is light, and any other value, or no portal, states no preference. The window's own theme cannot say that there: tao 0.38 answers light for no preference (`platform_impl/linux/portal.rs`). A portal that does not answer within a second, as while it starts at login, or that fails, is no answer and not "no preference": the page is not told and keeps what it has, before the first answer its own media query. The window reads again after 1, 2, 4, 8 and 15 s until the system answers or a later read begins, and the answer of an older read never replaces a newer one's (ADE-608). Windows and macOS always state a scheme, and the window's theme is it. There the system also draws the window's frame, and the page tells the window the choice of `theme` (core-ipc.md 20) when it opens and on each change (`window_theme`): a chosen theme is the frame's too, and `system` gives the frame back to the system. While a theme is chosen, the window's theme answers with it in tao 0.38 (`current_theme`, `platform_impl/windows/window.rs`, `platform_impl/macos/window_delegate.rs`), so the window reads and tells nothing then, and reads the system's again after the choice is taken back.
- A start that ends before the page is in the window (ADE-480, `src/desktop_log.rs`, `app/src-tauri/src/failed_start.rs`) writes its reason into `desktop.log` in the logs directory (4.2), at most 64 KiB with the newest reason last, and ends with a non-zero code. Then a second process of the same executable (`--start-failed <log>`) shows one system message with the log's path: `MessageBoxW` on Windows, `CFUserNotificationDisplayAlert` on macOS, a GTK dialog on Linux. It shows nothing without a display, in the Windows services' session or in a macOS session without graphics. `ADE_NO_START_MESSAGE=1` keeps the message off a machine nobody sits at; `ADE_SMOKE_TEST=1` and the e2e build do the same. A panic after the window opened leaves only its place in the file, because its words can quote a dialogue.
- A window without a core (ADE-507, `ui/src/data/start-reason.ts`). The top bar says what happened and what to do, with the error's own line below it to select and copy. The reason stays while the next try runs and goes when the core answers; only a quiet line beside it changes. Until a window or a browser has read the list of projects once, the page says that it is loading them and shows neither the empty state, nor the setup checks, nor the add button. Once the list was read, empty or not, a lost connection leaves it as it was, with the checks and the add button disabled. The desktop window adds each change of the reason, not each try, to `desktop.log` as `the window has no core: <cause>: <line>`. A core that ended in order and a start still under way are not written. A browser starts no core, so its words send the person to the computer, and it writes no log.
- A start that hangs is given up, and the person is told, after: 90 s for `core_open`, covering the wait for the previous core and the bridge's own limits (3.2, core-ipc.md 2.2); 15 s from an open connection to `welcome`; 30 s for `core.status`, which the core answers from memory, also while its store migrates; 60 s for the first snapshot; 10 minutes for a core that keeps answering `starting`, as it does through a migration. "Restart core" gives the new core 60 s for its first answer; after it, the same limits and reasons apply. The page itself has 60 s from the start of the process to report `ui_ready`, which it does before it turns to the core; then the reason goes to `desktop.log`, the message above is shown, and the process ends unless the page came meanwhile.
- WebView2 that answers `0x800700AA` (busy: the browser process of the last window is still closing) gets one more try after 3 s. If that fails too, the start ends as above. ADE never deletes WebView2's data folder.
- The window's end (`APP_OUTLIVES_WINDOW`, `on_quit_request`, `src/desktop.rs`). On Linux and Windows the app ends when its window closes, and nothing else ends it. On macOS it stays in the Dock, where a click opens the window again or restores a minimized one, and a quit is a request of its own: AppKit asks the app delegate's `applicationShouldTerminate:`, which tao 0.38 does not implement, so the platform adds it. While the app closes its window first (core-ipc.md 4.10) the answer is `NSTerminateCancel`, and the app ends itself afterwards. A quit Apple event with a reason (`kAEQuitReason`) comes from the end of the login session and is allowed at once, so that adehq never holds up a logout.
- Output actions copy to the clipboard of the device displaying ADE. The browser and desktop WebView try the Clipboard API in the initiating tap when available. If it is absent, including on plain HTTP LAN, the view attempts legacy copy synchronously in that tap. A denied or unavailable copy leaves the value selected in a read-only text area outside the terminal.
- The Open action in the output panel and a terminal address click under core-ipc.md 4.5.15 use the same browser opener. The desktop command validates HTTP(S), rejects controls and userinfo, and passes the parsed URL to the installed system browser through the opener plugin. A paired browser opens a tab with opener and referrer isolation. A host loopback URL stays copy-only in the paired browser. LAN destinations are used as displayed and need a route from the device to that network.
- Hosted Chromium and WebKit exercise the output UI and clipboard denial. Before release, the PM checks the build on iOS Safari and Chrome Android on relay HTTPS and LAN HTTP, including an in-tap copy and manual selection when the browser denies it.

- **Open in IDE (ADE-268, ADE-768).** Settings stores the editor choice in the desktop window. Linux looks for runnable PATH launchers and known XDG desktop entries. macOS detects PATH shims and application bundles under the system and user Applications folders, and opens bundles with `/usr/bin/open -a`. Windows searches PATH using PATHEXT, the user's and machine's App Paths, and known install folders. Windows launches the native executable even when the install puts a batch shim on PATH. The default uses `xdg-open`, Finder or File Explorer on the respective OS. Under Other, the system picker fills the existing command field with an absolute path: an executable or `.desktop` entry on Linux, an `.app` bundle on macOS, or an `.exe` on Windows. The entire field is tried as one path before parsing a typed command with arguments. Linux uses the entry's `Exec` for both folders and files. Closing the picker keeps the draft, and a typed command still takes optional arguments. Linux and macOS accept double quotes for spaces, and Windows uses native command-line quoting. The desktop bridge passes the project or worktree folder as a single argument. [Desktop Entry Exec specification](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html) · [Windows App Paths](https://learn.microsoft.com/en-us/windows/win32/shell/app-registration).
- **Installed editors (ADE-768).** The previous choices keep their order and IDs. Linux adds applications with `IDE` or `TextEditor` in their XDG desktop entry, a runnable `Exec` with a file or URL placeholder, and no `Hidden`, `NoDisplay` or `Terminal` flag. macOS adds bundles from the scanned Applications folders that declare the Developer Tools category. Entries already represented by a known choice are omitted. The additional choices save a desktop file ID on Linux or a bundle identifier on macOS. If that ID goes away, the window reports that the saved editor is unavailable. [Desktop file IDs](https://specifications.freedesktop.org/desktop-entry/latest/file-naming.html) · [macOS application categories](https://developer.apple.com/documentation/bundleresources/information-property-list/lsapplicationcategorytype).
- **A file at its line (ADE-460).** The desktop bridge takes a file that the core found (core-ipc.md 4.5.14), checks that it is an absolute path of a file, and starts the chosen editor without a shell. The line and the column count from 1. A line past the end is passed as it is and the editor decides: VS Code goes to the last line, Kate opens the file and leaves the caret where it was.

  | Editor | What it gets |
  | --- | --- |
  | VS Code, VSCodium | `--goto file:line:column` ([command line](https://code.visualstudio.com/docs/configure/command-line)) |
  | Zed | `file:line:column` ([CLI](https://zed.dev/docs/reference/cli)) |
  | JetBrains IDEs | `--line line --column column file` ([command line](https://www.jetbrains.com/help/idea/opening-files-from-command-line.html)) |
  | Kate | `--line line --column column file` ([manual page](https://man.archlinux.org/man/kate.1.en)) |
  | JetBrains Gateway | the file alone, as it documents no line |
  | A custom command | the file as the last argument; in the form above when its program is one of these editors |
  | The system's default | the file's folder, never the file |

  The system's opener would run a script or a program instead of showing it, so it gets the folder. A Linux desktop entry that goes on after the file, as Flatpak's file forwarding does, takes each word before that for a path; such an editor gets the file without a line. On macOS `open -a` hands a running application no arguments, so the file goes to the command on PATH or to the tool inside the bundle, and to a JetBrains IDE through `open -na <bundle> --args`; Kate gets the file without a line there. An editor that takes no line opens the file at its start, and the menu says so.

## 9. Checks per OS without GitHub-hosted runners

Superseded for CI: checks now run in `ade-hq/ade` on GitHub-hosted runners only. Ubuntu 24.04 runs the whole gate, including LX-win and LX-mac below; Windows Server 2025 and macOS 15 run the types, the web build and the unit tests natively, Windows also Clippy and macOS Clippy for the loopback build alone (`.github/workflows/gate.yml`). The machine plan below is the earlier self-hosted one and stays as the record of what each OS needs; the installer and its check are built (9.4) and have no job there yet; W4's ten-pane smoke has not been built.

### 9.1 Machines

| Name | What it is | State |
| --- | --- | --- |
| LX | Linux VMs, Fedora Server 44, no GPU, self-hosted runners `[self-hosted, linux, ade-ci]`; run every change | online |
| LX-win | on LX: `cargo clippy --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings`. Compiles and lints Windows code and Windows test targets, runs nothing. The target is Tier 1 with host tools ([Rust platform support](https://doc.rust-lang.org/rustc/platform-support.html)) | `scripts/check-targets.sh` as ADE-9a added it runs it without `--all-targets`, so test targets are not compiled for Windows yet; P0 adds the flag |
| LX-mac | on LX, for `aarch64-apple-darwin` (Tier 1) and `x86_64-apple-darwin` (Tier 2 with host tools): `cargo check --locked --workspace --all-targets`, then `cargo clippy --locked --workspace --all-targets -- -D warnings`. The check stays beside the lint on both targets, so nothing ADE-9a checks today is replaced. Nothing links, so no Apple SDK is needed; ADE-9a already points `objc2`'s C helper at `clang` and `llvm-ar` | `main` runs `cargo check` without `--all-targets` on both targets; P0 adds the flag and the clippy step |
| WV | Windows 11 VM, self-hosted runner `[self-hosted, windows, x64, ade-ci-win]` | waits for a decision on the Windows licence |
| Mac | none | macOS runs nothing until a Mac is available or S9 decides |

What the runners need:

- LX: the runner is a system service of the user `runner`. Platform tests need that user's systemd manager and session bus: lingering on (ADE-9e), and each job exports `XDG_RUNTIME_DIR=/run/user/<uid>` and `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/<uid>/bus`. Cgroup tests run inside `systemd-run --user --scope -p Delegate=yes` ([systemd-run](https://www.freedesktop.org/software/systemd/man/latest/systemd-run.html)). Secret tests start their own `dbus-run-session` with `gnome-keyring-daemon --unlock` and a throwaway collection, so no real keyring is touched; that is not the owner's KDE provider, which stays unchecked (11.8). The nightly other-user IPC test needs a second local account on the VM. Because lingering is on for the runner user, LX cannot test the logout row of 3.3.
- WV: a Windows service runs in session 0 with no interactive desktop ([interactive services](https://learn.microsoft.com/en-us/windows/win32/services/interactive-services)). The WebView2 smoke needs a visible interactive desktop (ADE-9d, hypothesis 2; session 0 has no interactive desktop), and Credential Manager needs a logon session with a credential set. So the Windows runner runs as an ordinary process in an auto-logon session of a dedicated standard (non-administrator) local user, not as a service; the installer and WebView checks then run in that user's real context. Auto-logon keeps that user's password on the VM, which the VM's owner accepts or not. A second local account serves the other-user pipe test.

### 9.2 Which check runs on which head

- Every push and pull-request head, on LX: `cargo test -p ade-platform` (contract tests, Linux tests and the portable unit tests: Windows quoting, reserved names, case-insensitive environment names, the slug rule, error codes), LX-win, LX-mac and ADE-9a's guards.
- On WV, from W4's own workflow `.github/workflows/windows.yml`, two kinds of run:
  - Required on a pull-request head, blocking its merge, when the head touches any input of the Windows build or smoke: `crates/**` (the platform crate in full, the core and any later crate), `app/**`, `ui/**`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/**`, `package.json`, `bun.lock`, `scripts/check-targets.sh`, `scripts/ci/windows/**`, `e2e/native/windows/**` or that workflow. Each of these reaches the installed Windows app.
  - Nightly on `main`, whether or not a file changed, because WebView2 Evergreen and the runner's Windows update on their own schedules (section 8). A nightly failure blocks no merge by itself; the lead reads the nightly result.
- Nothing on macOS until a Mac exists.

### 9.3 Per trait method

Tests live in `crates/ade-platform/tests/contract/` (card P0; the same file runs unchanged on every OS) unless the name starts with an OS folder. "Compiled" means LX-win or LX-mac builds and lints the test target without running it, which holds once P0's `--all-targets` change lands.

Native IPC and lifetime rows start their fixture through the harness's `std::process` helper. Rows outside the paths and shell groups use `native` with harness paths under the test root, including rendezvous. The paths and shell groups use `native_own_paths` to exercise the OS paths. The harness gives each test a scratch home through `HOME` on Unix or `USERPROFILE` on Windows and verifies that `paths.home()` is inside the test root before writing a profile (decisions 25 and 26). Production Windows paths use `FOLDERID_Profile` (4.2). With `root_override` the Windows paths implementation must use `<root>/home` so tests can write profiles there (decision 27).

| Method | Test | Linux | Windows | macOS |
| --- | --- | --- | --- | --- |
| `PtySystem::spawn` | `pty_round_trip` (the fixture echoes input; markers show entry and a flushed ready line); `pty_spawn_bad_cwd`; `pty_ten_terminals` (ten fixtures, each delivers a first line, all exit within 45 s, stage trace kept); `pty_spawn_timeout_abandons` (a fake slow OS layer: the late child is killed and the sink gets `Abandoned`) | LX | compiled; WV | compiled; not run |
| `PtyOutput::bytes`, `closed`, `PtyControl::detach_output` | `pty_eof_after_exit` (EOF after the child exits, on each OS's error form); `pty_output_order` (1 MiB from `--flood` arrives complete and in order; sink calls never overlap); `fake/pty_output_fence` (a fake OS layer wedges the close while the child floods: after `detach_output` returns the old sink gets no call, `closed` included, and a respawn's sink gets only its own output); `fake/pty_sink_after_spawn` (output written before `spawn` returns arrives after it; an abandoned spawn's sink gets `closed(Abandoned)` and no `bytes`) | LX; fakes on LX | compiled; WV | compiled; not run |
| `PtyInput::write` | `pty_input_backpressure` (the fixture stops reading: `write` returns a partial count or 0 within `wait`, never blocks longer; once the fixture reads again the rest goes through in order, no byte twice); `pty_input_closed` (a `write` blocked on a full input returns, within 100 ms of `close`, its count if any of its bytes went in, else `Closed`); `fake/pty_input_cancel_races` (a fake overlapped layer: a cancelled write that completes in full returns the full count; one that completes late returns `InputUnsettled`, the state becomes `InputFaulted`, later writes repeat the error, and `Settled::Input` comes before `closed`) | LX; fakes on LX | compiled; WV, the real cancel path with a fixture that stops reading | compiled; not run |
| `PtyControl::resize`, `size` | `pty_resize_reported` (the fixture reports its new size); `pty_resize_while_flooding` (resize during 1 MiB of output; both finish within their bounds); `pty_size_range` (2x1 and 500x500 accepted, 1x1 and 501x1 refused); on Windows also that pixel sizes read back as 0; `fake/pty_resize_settled` (a resize that outlives 2 s returns `Timeout` and later gives exactly one `Settled::Resize`; a size replaced before it ran settles with `applied: false`) | LX; fakes on LX | compiled; WV | compiled; not run |
| `PtyControl::interrupt_foreground` | `pty_interrupt_foreground` (the fixture's foreground grandchild sees SIGINT in default and `--raw` mode on Unix; on Windows `AsInput(0x03)` is returned and, written as input, interrupts in default mode only) | LX | compiled; WV | compiled; not run |
| `PtyControl::close`, `state` | `pty_close_bounded` (the fixture ignores hangup; `close` returns within `grace + 4 s` with `forced`, the reader gets EOF); `pty_close_keeps_root_status` (the root exits 7 before the kill of a lingering grandchild; `StopReport::root` is `UnixCode 7` or `WindowsCode 7`); `fake/pty_close_hung_pseudoconsole` (a fake `ClosePseudoConsole` that never returns: `close` still kills the job and returns within `grace + 4 s`, state `Wedged { call: "ClosePseudoConsole" }`) | LX; fakes on LX | compiled; WV on the VM's build; the pre-24H2 path only through the fake | compiled; not run |
| `ProcessTree::identity`, `containment`, `record` | `tree_identity_matches_os` (pid, start time and boot read back from the OS for the root; `containment` is `Cgroup` under a delegated scope and `Session` without one; `record()` round-trips through JSON) | LX, both modes | compiled; WV (`Job`) | compiled; not run |
| `ProcessTree::members`, `unit` | `tree_members_include_grandchild`; `tree_unit_after_root_exit` (the root exits, a grandchild lives: `wait` returns, `unit` is `Live` or `Found`); `linux/tree_nested_cgroup` (a member creates a cgroup below its terminal's and moves into it: `members` lists it, `unit` is `Live`, the stop kills it, then `Empty`); `fake/tree_unit_unknown` (a check past its bound gives `Unknown`; `proves_empty` is true only for `Empty`); `tree_normal_end_session` (Linux session mode: a clean exit with no descendant seen reports `NoneFound`, never `Empty`; macOS: `SessionEmpty` by the proof of 1.5.1, never `Empty`); `macos/unit_not_empty_while_a_seen_member_lives_outside_the_session` (a grandchild calls `setsid`, a check sees it, the root exits: `unit` is not `SessionEmpty` until the grandchild ends, then `SessionEmpty`); `macos/pty_close_proves_the_session_empty_after_a_clean_exit` (a PTY root exits 0: `close` reports `SessionEmpty`); `macos/an_unseen_detached_process_keeps_a_macos_unit_from_empty` (the root starts a child, which leaves the session with `setsid`, starts a grandchild and exits, then the root exits, all before the first check: while the grandchild lives, `unit` and the stop report `SessionEmpty` or `NoneFound`, never `Empty`); `macos/a_detached_helper_with_the_terminals_variables_is_found` (the same, with the root started with `ADE_TERMINAL_ID` and `ADE_GENERATION` and the fixture program, not an Apple one, as the grandchild: `unit` and the stop report `Found` with the grandchild, not `SessionEmpty`); `macos/a_hundred_ended_terminals_hold_no_descriptor` (a hundred terminals and ten piped children end and are closed, their trees are kept: the count of open descriptors returns to the one before); `macos/failed_children_nobody_stops_hold_no_descriptor_and_no_thread` (ten piped children end with an error and nobody stops them, their trees are kept: the descriptors return to the count before and no thread is left); `macos/a_late_stop_of_a_failed_child_ends_the_member_it_left` (the thread has ended with the root: a stop still ends the grandchild); `macos/a_closed_terminal_still_finds_its_detached_helper` (after the close the kept tree finds the helper by its variables, and it is not the owner) | LX, both modes; fakes on LX | compiled; WV (`Empty` only after the platform closed its process handles) | compiled; not run |
| `ProcessTree::signal` | `tree_signal_map` (every row of 1.6, `Unsupported` where the table says so) | LX | compiled; WV | compiled; not run |
| `ProcessTree::try_wait`, `wait` | `tree_wait_timeout`; `exit_code_round_trip` (0, 1, 255; on Windows also a code above 255; on Unix a signal with its name); `tree_wait_concurrent` (two threads wait, one status, reaped once) | LX | compiled; WV | compiled; not run |
| `ProcessTree::stop` | `tree_stop_graceful`; `tree_stop_forced` (the fixture ignores the first signal); `tree_stop_escaped` (a grandchild calls `setsid`, double-forks or asks for breakaway) | LX: killed in cgroup mode; in session mode a double-forked grandchild is killed and a `setsid` one is reported while its parent lives | compiled; WV: `QueryInformationJobObject` shows neither breakaway limit; the fixture's breakaway request either fails (the fixture records the error in its marker) or yields a grandchild still in the job, and nothing outlives the stop | compiled; not run; expected "reported or not found" (12.1) |
| `Drop for ProcessTree`, `Drop for PtyControl` | `tree_drop_kills`; `pty_drop_closes` | LX | compiled; WV | compiled; not run |
| Descriptor rule (section 0) | `child_fds_only_stdio` (while two threads open sockets, pipes and PTYs in a loop, twenty fixtures started through `spawn` and `spawn_piped` with `--list-fds` report only descriptors 0, 1 and 2) | LX | compiled; WV through `windows/piped_handle_list` | compiled; not run |
| `ProcessSupervisor::spawn_piped` | `piped_round_trip`; `windows/piped_no_console` (no console window); `windows/piped_handle_list` (the child holds only its three pipe handles); `portable::win_cmdline` unit tests, `.cmd` refusal included | LX | compiled; WV; unit tests on LX | compiled; not run |
| `find_survivors`, `kill_survivor` | `survivors_match_identity` (a recorded pid now used by another process is neither reported nor killed: `NotSameProcess`); `survivors_session_mode` (a `setsid` escapee recorded in `members` is found in `exact` after a simulated restart; a process tied only by session number is in `related`, which `kill_survivor` does not accept); `survivors_live_tree_populated` (a record of a tree the same instance still holds, with a live grandchild in its cgroup: the answer lists it and is never complete and empty, also when the grandchild exits during the walk); `survivors_skip_own_units` (a tree the running platform started is never reported against an old record that shares its session number); `survivors_kill_live` (a live fixture recorded and killed by identity gives `Killed` and exits; a record with the same pid and another start time gives `NotSameProcess` and the process lives on) | LX | compiled; WV: `survivors_kill_live` and `survivors_match_identity` against live fixtures (creation time), and `find_survivors` for a `Job` record after the core holding the job was killed (complete, nothing in `exact`), and for a live job the same instance holds (never complete and empty while `ActiveProcesses` is above 0) | compiled; not run |
| `ProcessSupervisor::current`, `boot_id`, `current_user` | `current_identity` (equals what `find_survivors` would read for the test process); `boot_id_matches_os` (Linux: equals `/proc/sys/kernel/random/boot_id`; Windows: `Unknown`; `proves_reboot_since` is false whenever either side is `Unknown`); `current_user_matches_peer` (equals the `PeerIdentity::user` of a same-user connection) | LX | compiled; WV | compiled; not run |
| `Paths::rendezvous`, `LocalIpc::address` | `rendezvous_one_answer` (lock, bind and connect use the same paths; `root_override` without a suffix refused; a too-long test root gives `PathTooLong` for all three); `macos/paths.rs` unit tests (a long home takes the private cache directory, also when its name is not ASCII or not UTF-8, and the socket path there is UTF-8; a socket path of 103 bytes stays in Application Support and one of 104 moves; separate processes, each with its own `HOME` and `TMPDIR`, find the same directory, lock and socket there: owner-only modes, an exchange over the socket, a second owner refused, stop and restart; the test gives these processes the long home itself and does not read the user record); `macos/ipc_lifetime.rs` `a_test_root_too_long_for_the_socket_is_refused_and_never_moved` (a test root is never moved: 103 bytes stays, 104 gives `PathTooLong` for `rendezvous`, `address`, `connect` and `acquire_instance`); `linux/rendezvous_no_xdg` (`RuntimeDirUnavailable`, nothing created in `/tmp`) | LX | compiled; WV (pipe name carries the suffix) | compiled; not run |
| `LocalIpc::bind` | `ipc_bind_private` (directory 0700, socket 0600 read back; on Windows the descriptor read back as in 2.4); `ipc_stale_socket_replaced`; `ipc_foreign_file_refused` | LX | compiled; WV | compiled; not run |
| `IpcListener::accept` | `ipc_same_user_accepted` (peer uid or SID, and pid); `ipc_other_user_rejected`; `windows/ipc_preamble` (a client that skips the preamble is dropped after 2 s while another connects; the server's token is identification level; the first byte the core reads is the client's first protocol byte); `only_a_passing_system_error_leaves_the_listener_usable` (unit test of `accept_error_passes`) | LX; other-user test nightly once the second account exists | compiled; WV; other-user test once WV has a second account | compiled; not run |
| `LocalIpc::connect` | `ipc_connect_waits_for_server` (the server binds 500 ms later); `ipc_connect_timeout`; `ipc_server_identity_checked` (a server of another user, or a fake identity, is refused) | LX | compiled; WV | compiled; not run |
| `CoreLifetime::acquire_instance`, `running`, `InstanceGuard::set_phase` | `instance_second_refused` (the fixture in `--core-like` mode: second start exits 3 with the JSON line naming pid and endpoint, store and endpoint untouched); `instance_released_on_kill`; `instance_record` (the record reads `Starting`, then `Serving` after bind, with the fixture's identity; after a kill, `running()` reads the stale record as no core; no reader ever takes the lock) | LX | compiled; WV | compiled; not run |
| `notify_ready`, `notify_stopping`, `stop_requested` | `linux/lifetime_notify` under a test unit; `lifetime_stop_request` (`stop()` makes `stop_requested` resolve in the fixture core) | LX | `notify_*`: not applicable, a no-op by contract (3.1); `lifetime_stop_request` on WV (stop event); `windows/stop_event_squatted` (the event name pre-created by the second account: the core runs without it and `stop()` forces) once WV has that account | `notify_*`: not applicable, a no-op by contract; `lifetime_stop_request` compiled, not run |
| `install`, `uninstall` | `lifetime_install_uninstall` with a per-run label (`ade-core-test-<run>`): unit file or task appears and goes, nothing enabled at login; on Windows the registered task reads back with no time limit and no battery conditions | LX | compiled; WV, as the standard user (task registration) | compiled; not run; macOS returns `NotNeeded` |
| `start`, `stop`, `stop_and_hold`, `status` | `lifetime_start_idempotent` (two `start()` calls, one core; a lock held by a core that binds 2 s later gives `AlreadyRunning` with its record, not a second core); `lifetime_core_log_bounded` (what a start leaves of a `core.log` that is missing, at its limit and over it, logging.md 2.5); `lifetime_stop_graceful_then_forced`; `lifetime_stop_budget` (the fixture core ignores `SIGTERM`: `stop(5 s)` forces at 5 s under the test unit, not at `TimeoutStopSec`); `lifetime_stop_wrong_identity` (a record whose pid now belongs to another process: `stop` signals nothing and reports `NotRunning`); `lifetime_stop_and_hold` (while the guard lives a second core exits 3; `Conflict` when another core took the lock first); `linux/lifetime_crash_cleanup` (kill the core: the unit's processes are gone before the restart, and the time is recorded) | LX (`systemctl --user`, and detached without a user manager) | compiled; WV (detached start, breakaway refused by a test job leads to the task path, stop event, forced stop by creation-time-checked handle) | compiled; not run. Known limitation: `status` and the agent path need `SMAppService`, which needs a signed app on a Mac with a GUI session (S9) |
| `autostart`, `set_autostart` | `autostart_toggle` with the per-run label; `autostart_off_keeps_core` | LX (enable and disable; no real login) | compiled; WV (trigger added and removed; a real logon not run until S9) | compiled; not run; the `Conflict` on unregister is covered by the fake. Known limitation: the `NeedsUserApproval` prompt appears only for a signed app in a GUI session, so it stays unchecked until S9 |
| `Paths::dirs`, `home`, `projects_root_default`, `ensure_private_dir`, `ensure_private_file`, `empty_dir` | `paths_dirs_private` (modes or protected DACL read back; a link or reparse point refused; on Unix a file with mode 0644 narrowed to 0600, its contents kept); `paths_root_override`; `git_hooks_path_empty` (4.7: with the option, a repository's `pre-commit` hook writes no marker; without it, it does; a file placed in the directory makes `empty_dir` return `Conflict`) | LX | compiled; WV, with Git for Windows | compiled; not run |
| `canonicalize`, `is_within` | `portable::paths` unit tests (component prefix, refused forms with Windows and Unix inputs); `paths_canonical_links` (a symlink into and out of the root; a new path under an existing parent); `windows/paths_canonical_junction` (junction, mapped share refused, `\\?\` stripped) | LX | unit tests on LX; WV | unit tests on LX; not run |
| `file_id`, `case_sensitivity` | `paths_file_id_aliases` (case alias where the volume allows it, symlink, hard link); `paths_case_probe` (`Unknown` for an unwritable directory) | LX on its file system; the insensitive branch not run on Linux | compiled; WV, on a default NTFS directory and on one flagged case-sensitive | compiled; not run (APFS in both forms needs a Mac) |
| `sync_file`, `durable_rename`, `sync_dir`, `publish_backup` | `paths_durable_rename` (renames; an existing target gives `Conflict` and is untouched; the source is gone afterwards); `fake/backup_publish_outcomes` (with a fake `Paths` and fake callbacks: a failing `write`, a failing `verify`, `Conflict`, `Unsupported` and `NotDurable` each leave exactly the files 4.9 names, and only Ok lets the caller go on; leftovers from each crash point are settled by step 1: a valid leftover of an older version is published under its own name, an inconclusive one is retained, only an invalid one is deleted, and none lets the migration start); the unit test `repeat_flushes_the_published_file_where_it_reopens` (`src/backup.rs`: on Windows the repeat of step 6 fails when the renamed file's flush fails, even if the directory flush works; on Linux and macOS the directory flush alone decides). Durability across power loss is not testable in CI | LX; fakes on LX | compiled; WV: the write-through rename on NTFS, an existing target refused; `windows_flush_and_free_space`: `sync_dir` flushes a directory and `sync_file` a file open only for reading | compiled; not run |
| `check_slug` | `portable::names` unit tests (ADE-9b's rule; `con`, `nul`, `com1`, `lpt9` refused) | LX | LX | LX |
| `long_paths` | `windows/long_path_worktree` (create and remove a 300-character path through ADE's own I/O; read the registry value) | n/a | compiled; WV with the value off; with it on only if the VM's provisioning sets it (administrator) | n/a |
| `Shells::default_shell`, `available` | `shell_default_found`; `windows_shells_start` (every listed shell starts in the base environment; Git Bash is Git's own) | LX (bash; zsh and fish if ADE-9e installs them) | compiled; WV (pwsh if present, Windows PowerShell, cmd, Git Bash) | compiled; not run |
| `base_environment` | `shell_env_has_login_path` (a PATH entry set only in `~/.bash_profile`, and one only in `~/.bashrc` sourced from it, both show up); `shell_env_noisy_profile` (a profile that prints text: the environment is intact, `ProbeNoise` reported); `shell_env_hanging_profile` (falls back within 10 s with `ProbeTimedOut`, no process left); `windows_env_registry_refresh` (a user variable added to the registry shows up in the next `base_environment(false)` and is gone after its removal; a variable of the test process alone never does); `shell_env_locale_fallback` (a profile without a UTF-8 locale yields `LANG=C.UTF-8` on Linux and no `LANG` on Windows; one that sets `LC_ALL=en_US.UTF-8` keeps it and gets no `LANG`) | LX | compiled; WV | compiled; not run |
| `resolve_program`, `Environment::is_reserved` | `shell_resolve_program` (on Windows: PATHEXT and a `.cmd` shim); `portable::env` unit tests (`ADE_X`, `ade_x` and `Ade_x` reserved on Windows and Unix rules alike; `set` replaces `Path` with `PATH` on Windows rules only) | LX | compiled; WV; unit tests on LX | compiled; not run; unit tests on LX |
| `SecretStore::status` | `secrets_status_silent` (no prompt object is created; a locked collection reads `Locked`) | LX against a throwaway GNOME Keyring | compiled; WV | compiled; not run |
| `SecretStore::get`, `set`, `delete` | `secrets_round_trip`; `secrets_locked_not_allowed`; `secrets_prompt_dismissed` (a test prompter dismisses: `UserDenied`); `secrets_size_cap` | LX, as above | compiled; WV in the auto-logon session (9.1) | compiled; not run; prompts need a GUI session |
| `SecretStore::list` | `secrets_list_partial` (a locked entry with `NotAllowed` gives `partial: true`) | LX, as above | compiled; WV | compiled; not run |
| `SecretValue` | `secrets_canary_not_in_errors_or_traces` (a known value never appears in `Debug`, errors or the trace file); unit tests for `new` and `expose` | LX | LX | LX |
| `Sandbox::capability`, `wrap` | `sandbox_none_in_s1` | LX | compiled; WV | compiled; not run |
| `TraceSink::event`, `Trace::flush` | `trace_never_blocks` (a sink file on a stalled pipe: PTY output keeps flowing, `Dropped` appears, `flush` returns `complete: false` at its timeout, and `complete: true` with `written + dropped == target` once the pipe drains); `trace_file_lines` (every stage serializes as one JSON line without values) | LX | compiled; WV | compiled; not run |


#### 9.3.1 Windows rows as built (ADE-276)

WV was never built. GitHub's hosted Windows runner (`windows-2025`, Windows Server 2025, build 26100) runs the `native` job of `.github/workflows/gate.yml`. Its step "Run the Windows platform tests" runs `cargo test -p ade-platform --no-fail-fast`: the platform's unit tests, the fake contract rows of `tests/contract.rs` and the three Windows test targets below. It blocks the gate, and `--no-fail-fast` lets every target report before a failure fails the step. The step after it runs `cargo test --workspace`, the core's unit tests included, and stays report-only until ADE-49: a red test there prints a warning and does not fail the gate, so the lead reads the Windows result of each run. Build 26100 is Windows 11 24H2's, so `ClosePseudoConsole` returns at once there and the pre-24H2 wait is covered only by `fake/pty_close_hung_pseudoconsole`.

- `tests/windows/pty_process.rs`: the PTY rows `pty_round_trip`, `pty_spawn_bad_cwd`, `pty_ten_terminals`, `pty_eof_after_exit`, `pty_resize_reported`, `pty_size_range`, `pty_interrupt_foreground`, `pty_close_keeps_root_status`, `pty_drop_closes`; every process row but `survivors_session_mode`; `trace_file_lines` and `trace_never_blocks`. Windows rows: `windows_batch_file_runs_through_cmd` (a `.cmd` file whose path has a space gets `two words`, `a&b` and `plain` as written), `windows_batch_refuses_what_cmd_would_expand`, and `windows_children_inherit_no_other_handle`, which stands in for `windows/piped_handle_list` and section 0's `child_fds_only_stdio` (that row returns at once on Windows): the test holds an inheritable pipe end while a terminal and a piped child start, closes it, and the read end must reach end of file within 2 s while both children still run.
- `tests/windows/ipc_lifetime.rs`: every IPC row and every lifetime row. A row that registers a task gives it the name `ADE\ade-core-test-<run>` and removes it, its core and its `Run` value, also after a failure. Windows rows: `windows_pipe_descriptor` (the other half of `ipc_bind_private`: the owner and the one entry of 2.3 read back through a client handle opened with `READ_CONTROL`), and `windows_silent_client_does_not_block` with `windows_client_identification_only`, which together are `windows/ipc_preamble`. The other-user halves of `ipc_other_user_rejected` and `ipc_server_identity_checked` run against the fakes only, as on Linux.
- The same file's Windows lifetime rows: `windows_task_follows_an_update` (the registered task read back, and an update that keeps start at login on or off), `windows_start_waits_for_the_endpoint`, `windows_core_outlives_the_job_that_started_it` (a starter in a job without breakaway gets the core from the task; the job's end, a changed task and a deleted one leave the core running), `windows_second_stop_waits_for_the_drain` (two stops of a core that is slow to shut down), `windows_session_end_stops_the_core` (the two messages sent to the core's window) and `windows_stop_event_descriptor`. The unit tests of `src/windows/lifetime.rs` cover the `Run` value with a `schtasks.exe` that is missing.
- `tests/windows/paths_shell_secrets.rs`: every paths row and every shell row, through `native_own_paths`; the three rows that write a shell profile return at once, because Windows has no probe. Windows rows: `windows_env_registry_refresh` and `windows_shells_start` (5.2, 5.3; the first writes a variable of its own, not a PATH entry, so a killed run leaves the user's PATH as it was), `windows_program_search` (5.1: PATH's order, every match named, `.exe` before the `.cmd` beside it, a relative folder skipped, PATHEXT from the given environment), `windows_private_dir_descriptor` and `windows_private_file_descriptor` (4.6, read back from the OS) and `windows_junctions` (a junction made with `mklink /J` is followed by `canonicalize` and refused by `ensure_private_dir`), and `windows_flush_and_free_space` (4.8: `sync_dir` flushes a directory and `sync_file` a file open only for reading; the volume's free space reads while the other machine counters stay `Unsupported`). The native secret rows in the same target run against Credential Manager when the runner has a credential set. A runner without one checks the `Unavailable` result instead.
- The platform's unit test `member_identity_checks_the_job` (`src/windows/process.rs`): a pid counts as a member only while `IsProcessInJob` says its process is in the job, before and after the job ends it.
- The platform's unit test `piped_child_console_host_in_its_job` (`src/windows/process.rs`): a console program started as `spawn_piped` starts it has a console host in its job, which `unit()` recognizes by its image path, and the program itself is not taken for one (1.5.1, "Unit empty"). `tree_normal_end_session` then needs `Empty` after a clean exit; its failure message lists each member's pid, image and exit state.
- The core's unit test `a_shell_and_a_client_npm_installed_run_in_the_cores_terminals_on_windows` (`src/supervisor/windows_terminal_tests.rs`) runs in the report-only step: the core on the native platform, its pipe, a terminal in the default shell with its output read back, and a stand-in for Codex installed as npm does it, found by `account.detect`, started by its name, recognized as its native program and ended with its terminal. The test starts and stops the core itself, because the window cannot start it on Windows yet and `stop` is not built.
- `crates/ade-core`'s zip unit tests (`homes/provision/archive/zip/tests.rs`) run in the report-only step, so the package store's zip rules (local-models.md, "Pin") are checked on Windows as on Linux and macOS, and so does `runtime_packages::tests::windows_installs_a_zip_package_through_the_store`, which installs a zip package through `Store::install` on Windows: download, digest, extraction, the flushes, the free-space check and publication, twice.

Left out on Windows, each because the observation does not exist there:

- `pty_output_order` and `pty_resize_while_flooding`: ConPTY passes on what it rendered, not the child's bytes, so a scrolled or redrawn region comes out repainted (12.6).
- `pty_input_backpressure` and `pty_input_closed`: the console host reads the input pipe into its own buffer while the child does not read, so a write neither stalls on a full pipe nor fails while the host lives (12.6). The cancel path of 1.4.3 is covered by `fake/pty_input_cancel_races` only.
- `pty_close_bounded`: `ClosePseudoConsole` sends `CTRL_CLOSE_EVENT`, after which Windows ends the process even when its handler returns TRUE ([HandlerRoutine](https://learn.microsoft.com/en-us/windows/console/handlerroutine)), so the fixture's `--ignore-hup` cannot outlast the grace and the forced half never runs on Windows. `tree_stop_forced` covers the forced kill of a job.
- `survivors_session_mode`: Job Objects have no session mode.
- The locked-store and dismissed-prompt secret rows: Credential Manager has no prompt on Windows (6.3).

Not built yet from this table's Windows plan: `windows/piped_no_console` (the flag `CREATE_NO_WINDOW` is set, but nothing checks for a window), `windows/stop_event_squatted`, `windows/long_path_worktree`, and the mapped-share and `\\?\` parts of `windows/paths_canonical_junction`.

Not checked in S1 on any system: a real login, logout and reboot (S7 and S9 acceptance), a signed or per-machine package, updates, and GPU frame pacing (a workstation measurement under a named exception). On Windows nothing runs until WV exists; on macOS nothing runs until a Mac exists.

### 9.4 The Windows installer, and the app smoke (W4)

`scripts/bundle-windows.ps1` builds one unsigned installer, `ADE-windows-x64-setup.exe`, that holds the window and the core. It is Tauri's NSIS bundle with Tauri's own template; what Tauri does not know of, the core, its task and the person's data, is in `app/src-tauri/platform/windows/installer-hooks.nsh`. The hooks decide when and what to tell the person, and `ade-core --installer <verb>` (`crates/ade-core/src/installer.rs`) does the work through `CoreLifetime`, so the installer has no second way to stop or register a core.

| | |
| --- | --- |
| Configuration | `app/src-tauri/tauri.nsis.conf.json`, passed only by that script. It is not named `tauri.windows.conf.json`, which Tauri would merge into every Windows build |
| Folder | `%LOCALAPPDATA%\adehq`, for the current user, without administrator rights; `/D=<folder>` picks another in a silent install. `ade-core.exe` lies beside `ade-desktop.exe`, where `bundled_exe` looks. The data is apart, in `%LOCALAPPDATA%\ADE` (4) |
| C runtime | linked into both programs, so neither needs Visual C++'s package |
| WebView2 | Windows 11 has it, and Windows 10 since 2018. Where it is missing, the installer runs Microsoft's bootstrapper, which it carries (2 MB) and which needs the internet. Tauri's default would fetch the bootstrapper with NSIS' downloader, which has no TLS |
| Languages | English and Russian, after Windows' own language |

Installing over a running ADE goes in this order: close the window, which would start the core again; stop the core with `stop_in_order`, asked by the new core, so an older one need not know how; check that both programs can be replaced; replace them; `install()` with the new path, which keeps start at login as it was. A core that does not end within 45 s, or a program that stays in use, ends the installer with a message, in a silent install with exit code 2, before anything has changed, except that the window is closed. The core is never terminated. An install into another folder then removes the three programs from the old one.

Someone can open ADE in the moment between that check and the copy. NSIS skips a file in use: a silent install by itself and without a word, one with a window when the person chooses "Ignore". So before `install()` and before anything is removed from an old folder, the installer asks both installed programs for their build (`--version`) and compares it with that of the core it carries. When one differs it says that ADE is not fully installed, because a program was in use, and to close ADE and run the installer again, and ends with exit code 3; the task and the login entry stay as they were. The window cannot say this itself: it sees a core of another build, but beside an old core its advice is to open ADE again, which changes nothing.

| Exit code of the installer | |
| --- | --- |
| 0 | installed |
| 1 | the person cancelled |
| 2 | given up: the core did not stop or a program is in use, and nothing was changed. NSIS ends with 2 also when it breaks off during the copy, for example on a full disk or when the person chooses "Abort" for a file in use, and then files may have changed |
| 3 | not fully installed: a program was in use during the copy |

The installer starts nothing by itself in a silent install; the core runs again with the window or at the next login. When a person lets the installer remove the old version first, the uninstaller leaves a mark under `HKCU\Software\DXVSI\adehq` that start at login was on, and the installer turns it on again.

Removal closes the window, stops the core in the same way, removes the task and the login entry and deletes the programs. The data stays unless the person ticks "Delete the application data" in Tauri's uninstaller (`/DELETEAPPDATA` in a silent one). The core deletes it and not the script, because NSIS' recursive delete goes through a junction into the folder behind it.

When `ade-core.exe` is missing or cannot run, for example because an antivirus took the unsigned program away, the programs still go, but nothing can remove what the core registered or wrote. The uninstaller then says what stays and where: the task in Task Scheduler, in the folder ADE, and, when the person asked for the data to go, `%LOCALAPPDATA%\ADE`; and that installing ADE again and then removing it clears both. It says nothing in an update, or when the installer runs it, since the task is then registered anew. A silent removal writes its texts to the console of the process that started it. An uninstaller started in the usual way goes on in a copy of itself whose starter has already ended, so its texts are lost there; a script that wants them, or the exit code, starts a copy with `_?=<folder>` ([NSIS, Error Levels](https://github.com/NSIS-Dev/nsis/blob/v313/Docs/src/usefulinfos.but)).

ADE's own entries in Windows Credential Manager are part of that data. They go only when the person asks for the data to go, each by its exact name, `ADE/<id>` (6.3); an entry of another program stays, whatever its name resembles. ADE-470 implements the store. The uninstaller still needs its own change for removal and verification. The one place for it is the `Verb::DeleteData` arm of `run` in `crates/ade-core/src/installer.rs`, before the folders are deleted, while ADE's records can still say which entries are its own.

The installer is unsigned. A browser may say that the file is not commonly downloaded, and Windows SmartScreen shows "Windows protected your PC" with an unknown publisher for a downloaded copy; the person has to choose "More info" and then "Run anyway" ([SmartScreen](https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/)). Where a policy or Smart App Control allows only signed or known programs, it does not run at all ([Smart App Control](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview)).

`scripts/ci/windows/installer-check.ps1` builds the installer on a GitHub-hosted machine and takes it through install, start, an update over the running core, a core that does not stop, a program in use during the copy, a move to another folder and removal, with the core in place, missing and damaged, each step with a time limit and one line. It runs once as a standard account it makes, whose name and so whose profile folder has a space and Cyrillic letters, with the core alone, and once as the runner's own account with the window. The task has to be there after the first install, before the check registers anything itself. An exit code of 0 from the old core is its proof of an ordered stop, since `TerminateProcess` leaves 1. It does not see console windows, the installer's pages, a sign-in, SmartScreen or a machine without WebView2.

The rest of this section is W4's plan, which is not built. Its test package and staging script are not needed any more for the core, which the installer above carries; the smoke still needs the fixture.

The Windows acceptance is ADE-9d's criterion (decision 15): on WV, within 45 s, ten generators start, ten panes show output and paint, all report ready, and the app exits cleanly. W4's smoke:

- builds the unsigned NSIS bundle on WV, installs it per user, silently, and runs the installed app in the runner's interactive session; the uninstaller runs at the end. Signing, updates, per-machine installs and release acceptance stay with S9; this is the installer smoke the Windows runner plan lists, not a release check;
- opens ten panes, each running the fixture through the real core and UI, and records separate timings for "all ten ready" and "app exited cleanly", both inside 45 s;
- collects four sources after the run, or after a timeout: the platform trace (1.7; the core's last `TraceMark` in its log says whether the file is complete, and after a killed run the file is read as written), the fixture markers, the app's markers (renderer chosen, window visibility, first terminal write, first paint per pane, ready, exit; written by the desktop shell card, which owns that file and its format), and a screenshot plus the WebView2 runtime version;
- keeps ADE-9d's first, trace-only trial as its diagnostic: the counters that separate the three hypotheses (PTY bytes, newlines and cursor queries seen by the core, resize begin and end; xterm callbacks, animation frames, visibility and renderer; ready received, file writes, kill, wait and exit) are among those sources, so a stall in the new build is attributable to a stage without a second build. A second trial would need three controls (a reply path behind a flag, a DOM-renderer switch, an active desktop). The first already exists in this design (decision 7), the second needs the app to honour `ADE_RENDERER=dom`, which the UI card provides, and the third is the auto-logon session above. A comparison with the archived prototype run is out of scope: that prototype is retired.

`pty_ten_terminals` (W1) remains the PTY-level milestone. W4's smoke shows whether the new build meets ADE-9d's criterion and, if it stalls, at which stage. Neither identifies what happened in the prototype's run: that prototype is retired, and the ranked causes of 11.1 stay the account of record for it.

What the installed app needs, and who provides it (decision 15's acceptance runs on the installed NSIS app, so this is on the S1 path):

| Need | Owner | What |
| --- | --- | --- |
| Locating the core and the fixture | P0 | `Paths::bundled_exe(name)`: the file `name` (with `.exe` on Windows) in the directory of `own_exe()`, portable code. `own_exe()` is the path the program was started from, read once at its start: after a package update replaces the file of a running program, Linux answers `std::env::current_exe()` with ` (deleted)` at the end. Whatever hands the path to another program takes it from there. The desktop shell's `install` and `start` calls take the core's path from it; the smoke takes the fixture's path from it and passes it to the core as the pane's program |
| No sidecar in the default config | P0 | The default `app/src-tauri/tauri.conf.json` declares no `externalBin`. The tree ADE-9a built pins tauri-build 2.8.0 and calls it from `app/src-tauri/build.rs`; its build script copies every `bundle.externalBin` entry into the target directory on every build, whatever `bundle.active` says ([tauri-build 2.8.0, `lib.rs`](https://github.com/tauri-apps/tauri/blob/tauri-build-v2.8.0/crates/tauri-build/src/lib.rs), `copy_binaries` and its call in `try_build`), and a missing file stops the build with `ResourcePathNotFound` from the locked tauri-utils 2.11.0, the version at that tag ([`resources.rs`](https://github.com/tauri-apps/tauri/blob/tauri-build-v2.8.0/crates/tauri-utils/src/resources.rs)). `bun run gate` on a fresh checkout of `main` runs that script with nothing staged: workspace clippy and `cargo test`, `scripts/check-targets.sh` for the Windows and macOS targets, and `scripts/desktop-smoke.sh`. So a declaration exists only in an overlay passed with `tauri build --config` after explicit staging; the build script merges such an overlay from `TAURI_CONFIG` (same file, `try_build`). The Windows overlay with the core is `tauri.nsis.conf.json` above; W4's below would add the fixture. P0's other change to the default config, `bundle > macOS > files`, is read by the bundler only: that build script copies macOS frameworks, not `files` |
| The core beside the app in the ordinary desktop lane | desktop shell card | `bundled_exe("ade-core")` finds the core because the lane builds both packages in one `cargo build` (`-p ade-desktop -p ade-core`), which puts both executables in `target/<profile>/` ([Cargo build cache](https://doc.rust-lang.org/cargo/reference/build-cache.html)). The card changes `scripts/desktop-smoke.sh` (the gate's desktop lane) and `build:desktop` in `package.json`, which build `-p ade-desktop` alone on `main`, in the same change that makes the app start the core; until then nothing in the gate looks for the core |
| Test package | W4 | `app/src-tauri/tauri.smoke.conf.json`, merged only by the smoke with `tauri build --config` ([Tauri CLI](https://v2.tauri.app/reference/cli/)): `bundle.active` true, `targets` `["nsis"]`, and `externalBin` with both `binaries/ade-core` and `binaries/ade-platform-fixture`. The boundary is that file: nothing outside the smoke passes it |
| Staging | W4 | `scripts/ci/windows/stage-binaries.ps1`: builds `ade-core` and `ade-platform-fixture` for `x86_64-pc-windows-msvc` and copies them to `app/src-tauri/binaries/<name>-x86_64-pc-windows-msvc.exe`, the `-<target triple>` name Tauri requires for each declared binary ([sidecar](https://v2.tauri.app/develop/sidecar/)), before `tauri build` with the overlay. Its first check after install lists the install directory and fails with that listing unless both executables sit beside the app's; the sidecar page does not say where the bundler puts them |
| Manifests | W3 | both Windows manifests with `longPathAware` (4.5): the app's, `app/src-tauri/platform/windows/ade.manifest`, embedded through P0's hook in `app/src-tauri/build.rs`; and the core's, `crates/ade-core/windows/ade-core.manifest`, embedded by `crates/ade-core/build.rs` with the MSVC linker options `/MANIFEST:EMBED` and `/MANIFESTINPUT:` ([/MANIFESTINPUT](https://learn.microsoft.com/en-us/cpp/build/reference/manifestinput-specify-manifest-input)), so no new crate; that build script does nothing for other targets. The fixture needs no manifest |

Before W4 can pass: P0, W1, W2 and W3 merged; the S1 core service card (it serves the panes), the desktop shell card (it starts the core from `bundled_exe` and writes the app's markers) and the UI terminal view card (`ADE_RENDERER=dom`, reply suppression) merged. W4 lands after all of them, though it can be written earlier.

## 10. Card split

Eleven cards. P0 comes first. After it, L1, L2, W1, W2, W3 and M4 run in parallel. M1 starts when L1 has merged, and M2 and M3 when L2 has merged, because they build on the shared Unix code those two write in `src/unix/`; macOS has no runtime lane in S1, so that wait costs nothing on the critical path. W4 starts when W1 and W2 have merged and lands after the S1 core service, terminal view and desktop shell cards, because its smoke runs the whole app. Decision 14 assigns the migration of ADE-9a's module files to P0, so P0 stays; L1 and L2 put the Linux side in cards of their own, and folding P0 into L1 stays possible at the cost of Windows starting after the Linux PTY work.

No file belongs to two cards. A card changes only its own files. A contract test that looks wrong is a reason to stop and report, not to edit it. Hand-over rule: P0 writes the first, stub version of every file a later card owns (returning `Unsupported`) and registers every test target, so later cards replace their stubs and never touch a `mod.rs`, a manifest or the lockfile. After P0 merges, only the owning card edits each file. Paths are under `crates/ade-platform/` unless they start at the repository root.

| Card | Kind | Owns | Acceptance |
| --- | --- | --- | --- |
| P0 Platform API | implementation | `Cargo.toml`, with every dependency of section 13 and every `windows-sys` feature the later cards need, listed up front; the repository `Cargo.lock` changes those bring; `src/lib.rs`, `src/error.rs`, `src/types.rs`, `src/trace.rs`; `src/api/**`; `src/fake/**`; `src/portable/mod.rs`, `src/portable/env.rs`, `src/portable/names.rs`, `src/portable/paths.rs`; `src/unix/mod.rs`, `src/linux/mod.rs`, `src/windows/mod.rs`, `src/macos/mod.rs`, and the removal of ADE-9a's flat `src/linux.rs`, `src/windows.rs`, `src/macos.rs` (decision 14); `src/bin/ade-platform-fixture.rs`; `tests/contract.rs`, `tests/contract/**`; `scripts/check-targets.sh` (adds `--all-targets` to all three targets and, for both macOS targets, a `clippy -D warnings` step beside the `cargo check`, which stays); the integration hooks in `app/src-tauri/build.rs` (the Windows manifest through `tauri_build::WindowsAttributes::app_manifest`, [tauri-build](https://docs.rs/tauri-build/latest/tauri_build/struct.WindowsAttributes.html)) and in `app/src-tauri/tauri.conf.json` (`bundle > macOS > files` for the LaunchAgent plist, [macOS bundle](https://v2.tauri.app/distribute/macos-application-bundle/); no `externalBin`, 9.4), each pointing at a stub that W3 or M2 owns; `src/backup.rs` (4.9); the first version of every file below | the types and traits of sections 1 to 7 as written; `publish_backup`'s outcomes pass against the fakes; the fakes pass the contract suite on LX; the fixture builds for all three targets; LX-win and LX-mac clean with `--all-targets` |
| L1 Linux PTY and process tree | implementation | `src/unix/pty.rs`, `src/unix/process.rs`, `src/linux/pty.rs`, `src/linux/process.rs`, `src/linux/cgroup.rs`, `src/linux/pidfd.rs`, `tests/linux/pty_process.rs` | the PTY and process rows of 9.3 pass on LX in cgroup and session modes |
| L2 Linux IPC, lifetime, paths, shell, secrets | implementation | `src/unix/socket.rs`, `src/unix/shell.rs`, `src/unix/lock.rs`, `src/linux/ipc.rs`, `src/linux/lifetime.rs`, `src/linux/ade-core.service.in`, `src/linux/paths.rs`, `src/linux/shell.rs`, `src/linux/secrets.rs`, `src/linux/sandbox.rs`, `tests/linux/services.rs` | the other Linux rows of 9.3 pass on LX; the report names, from vendor documentation, which Secret Service provider Fedora KDE runs |
| W1 Windows PTY and process tree | implementation | `src/portable/win_cmdline.rs`, `src/windows/conpty.rs`, `src/windows/pty.rs`, `src/windows/pipes.rs`, `src/windows/job.rs`, `src/windows/process.rs`, `src/windows/spawn.rs`, `tests/windows/pty_process.rs` | LX-win clean; on WV the PTY and process rows pass, `pty_ten_terminals` included, with the stage trace |
| W2 Windows IPC and core lifetime | implementation | `src/windows/pipe.rs`, `src/windows/ipc.rs`, `src/windows/security.rs`, `src/windows/lifetime.rs`, `src/windows/session_window.rs`, `src/windows/core-task.xml.in`, `tests/windows/ipc_lifetime.rs` | LX-win clean; the IPC and lifetime rows pass on WV, task registration as a standard user included |
| W3 Windows paths, shell, secrets | implementation | `src/windows/paths.rs`, `src/windows/shell.rs`, `src/windows/env.rs`, `src/windows/secrets.rs`, `app/src-tauri/platform/windows/**` (the app's manifest with `longPathAware`), `crates/ade-core/windows/**` and `crates/ade-core/build.rs` (the core's manifest and its embedding, 9.4; the build script does nothing for other targets), `tests/windows/paths_shell_secrets.rs` | LX-win clean; the paths, shell and secret rows pass on WV; on WV the built `ade-core.exe` carries `longPathAware` (read back from its embedded manifest) |
| W4 Windows runner smoke | implementation | `.github/workflows/windows.yml`, `scripts/ci/windows/**` (staging included), `e2e/native/windows/**`, `app/src-tauri/tauri.smoke.conf.json` (the test package, 9.4) | jobs run only on `[self-hosted, windows, x64, ade-ci-win]` and pass ADE-9a's hosted-label guard; triggers as in 9.2; the installed smoke package holds the core and the fixture beside the app, and the default config declares no sidecar (9.4); the platform suite plus the app smoke of 9.4 with ADE-9d's criterion |
| M1 macOS PTY and process tree | implementation | `src/macos/pty.rs`, `src/macos/process.rs`, `src/macos/libproc.rs`, `src/macos/kqueue.rs`, `tests/macos/pty_process.rs` | LX-mac clean; the runtime rows stay "not run" in the report |
| M2 macOS IPC and core lifetime | implementation | `src/macos/ipc.rs`, `src/macos/lifetime.rs`, `src/macos/launchd.rs`, `app/src-tauri/platform/macos/**` (the LaunchAgent plist), `app/src-tauri/Info.plist` (`NSLocalNetworkUsageDescription`; Tauri merges this file into the bundle's, [macOS bundle](https://v2.tauri.app/distribute/macos-application-bundle/)), `tests/macos/ipc_lifetime.rs` | LX-mac clean; runtime not run; the report names the macOS and Xcode versions of the man pages it followed (1.5.3) |
| M3 macOS paths, shell, secrets | implementation | `src/macos/paths.rs`, `src/macos/shell.rs`, `src/macos/locale.rs`, `src/macos/secrets.rs`, `tests/macos/paths_shell_secrets.rs` | LX-mac clean; runtime not run |
| M4 macOS compile checks | routine | `scripts/ci/macos/**` | a script that lists crates whose build scripts need the Apple SDK, run once and reported; the macOS runtime smoke and the LAN prompt check of 11.2 written and ready for the day a Mac exists |

Cross-card dependencies outside this table:

- The S1 core service card (ADE-9b's "core service and supervisor") owns `crates/ade-core/src/main.rs`: the `--ade-env-dump` dispatch (5.3), `acquire_instance`, `bind`, `notify_ready` and `stop_requested`, and the exit 3 line. It needs P0's API and fakes only.
- The desktop shell card owns the bridge's `CoreLifetime::install`, `start` and `connect` calls, with the core's path from `Paths::bundled_exe("ade-core")`, the change of `build:desktop` and `scripts/desktop-smoke.sh` to build `ade-core` with the app (9.4), and the app's marker file for 9.4.
- The S1 core service card leaves `crates/ade-core/build.rs` and `crates/ade-core/windows/**` to W3 (9.4); the lead confirms that split, since the rest of the crate is that card's.
- The UI terminal view card owns the `ADE_RENDERER=dom` switch (9.4) and the suppression of xterm.js replies (decision 7).
- ADE-9a's gate (`package.json`, `.github/workflows/gate.yml`) already calls `scripts/check-targets.sh`, so P0's change to that script needs no other wiring.

## 11. Known risks

11.1 The Windows ten-terminal start. The prototype's Windows job built the app but did not report ten terminals ready within 45 s. ADE-9d found that the run started ten generator children and ranks the causes: first, ConPTY's first output or a cursor-position query nobody answered (portable-pty sets the inherit-cursor flag), with a synchronous resize in the task that forwards output; second, WebView2 throttled in a hidden or non-interactive session. Two more points: portable-pty starts children with `INVALID_HANDLE_VALUE` standard handles, and the order of the first two causes comes from the code, not from the log. This contract answers each point: no inherit-cursor flag and one responder for queries (1.4.1), bounded input and resize off the output path (1.1 rule 3, 1.4), children get the pseudoconsole's own handles (1.4.2), a trace that never blocks the reader (1.7), and a Windows runner in an interactive session (9.1). The cause stays unconfirmed until W4's smoke (9.4) passes or fails with its trace.

11.2 macOS local-network prompts for terminal children. macOS asks before a process sends to the local network (an outgoing TCP connection, UDP sends; listening for incoming TCP needs no permission) and attributes the request to the responsible code, an app for the helpers it spawns. A launchd agent installed with `SMAppService` has its app as responsible code; one installed otherwise needs `AssociatedBundleIdentifiers` in its plist. macOS does not show the alert when a very short-lived process makes the request ([TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)). ADE must carry `NSLocalNetworkUsageDescription` ([NSLocalNetworkUsageDescription](https://developer.apple.com/documentation/bundleresources/information-property-list/nslocalnetworkusagedescription)); M2 ships it and the agent. TN3179 also says local network privacy tracks a program by its code signature and recommends an Apple-issued signing identity, so the check waits for a signed build. The test, ready in M4's Mac lane: the registered LaunchAgent starts the core, the core starts a fixture that opens a TCP connection to a LAN address and keeps running for at least 10 s; the alert names ADE; grant, deny, and retry after a reset each give the expected result; the same for a core started detached by the app. It runs on a Mac with a screen and a signed build, so S9 at the latest. With no Mac in S1, the check waits for one. `core-ipc.md` records the same deferral (9.3).

11.3 In session mode (macOS always, Linux without systemd), a process that leaves its session after its parent has exited survives a stop and cannot be attributed later (1.5.1, 12.1).

11.4 On macOS, the keychain may ask again after every rebuild until S9 signs the app, and `NotAllowed` is not proven to suppress the file-based keychain's prompt (12.2).

11.5 Cross-checks compile and lint but neither link nor run. A crate whose build script needs the Apple SDK will fail LX-mac; M4 lists such crates. Behaviour that only the MSVC target has is not linted through the GNU target, which is why section 0 forbids `target_env` conditions.

11.6 `x86_64-apple-darwin` is a Tier 2 target ([Rust platform support](https://doc.rust-lang.org/rustc/platform-support.html)), so upstream tests it less. Shipping for Intel Macs is an S9 decision.

11.7 Linux without a systemd user manager (containers, some CI images): session mode as on macOS. The core logs which mode it runs in.

11.8 The Secret Service provider on the development KDE desktop, and whether it is enabled, were not checked (no tests on the workstation). If none answers, the store reports `Unavailable`, and S6 and S10 features that need a secret say so.

11.9 Whether a standard Windows user can register the core's task with `schtasks` is unverified. If not, a Windows app running in a job that forbids breakaway cannot start the core outside it and says so (`Conflict`), and login start falls back to the Run key.

11.10 On macOS, unregistering a running LaunchAgent stops the core (3.3). Settings uses `IfCoreRunning::Keep` and explains the conflict if launchd is running the core.

11.11 How soon systemd kills the remaining processes after a core crash under `KillMode=mixed` is my reading of systemd's states, not documented; L2 measures it.

11.12 WV and a Mac do not exist. GitHub's hosted Windows and macOS runners run the native rows instead. On Windows the platform's own tests block the gate, while the workspace run is report-only until ADE-49 (9.3.1), so a regression of the core's tests on Windows shows as a warning, not a red gate.

11.13 On Windows a backup can be published durably only on an NTFS volume, where Microsoft documents the write-through rename (4.8). On any other file system (ReFS, exFAT) `publish_backup` returns `Unsupported`, and migrations of a store there stay blocked. ADE's store lives under `%LOCALAPPDATA%` (4.2), so this matters only where that folder is on another file system.

11.14 Cgroup mode is complete except against a process that deliberately writes cgroup files to move into another terminal's cgroup (1.5.1). That needs the user's own rights, the same ones that can delete the worktree directly; S2 and S12's sandbox is the protection.

11.15 Whether `CancelIoEx` settles a pending write on ADE's input pipe within 100 ms is not documented. If it often does not, terminals end in `InputFaulted` under heavy backpressure; W1's cancel test on WV measures it (section 15).

## 12. Requirements one OS cannot fully meet

12.1 Stopping every descendant on macOS. Linux has cgroups and Windows has Job Objects; macOS has nothing that holds a descendant which calls `setsid` after its parent exits, and no process descriptor that would make a signal to a recorded pid safe against reuse.
- (a) Session mode as in 1.5.1 and 1.5.2: a snapshot of members before each signal, records refreshed while the terminal runs, `find_survivors` after restarts with `exact` and `related` kept apart, "may have survivors" on the wire until a proven reboot, also after the proof of an empty session (`SessionEmpty`, 1.5.1, Mac-3), which does not see a process that detached unseen, the one-call window before `kill`, and no `kill_survivor` call on macOS in S1.
- (b) One launchd job per terminal. launchd also kills only its job's process group, so this gains nothing.
- (c) Endpoint Security process events. That needs an entitlement Apple grants on request and a signed system extension: S9 work and the owner's money.

Recommendation: (a) in S1; consider (c) in S9 only if escapes show up in practice.

12.2 Silent access to ADE's own secrets on macOS across updates. The data protection keychain takes its access groups from code-signing entitlements that a provisioning profile must authorize ([TN3137](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)), which means an Apple developer membership (USD 99 a year, the owner's money). The file-based login keychain works without it, but its access list is tied to the app's code signature, so an ad hoc or unsigned build is asked again after each rebuild (my reading of TN3137's access-control section; not tested on a Mac). Whether `kSecUseAuthenticationUIFail` or a non-interactive `LAContext` suppresses that prompt for the file-based keychain is also untested.
- (a) The file-based keychain now; prompts accepted during development; on macOS in S1 the core reads secrets only on owner-initiated actions; stable once S9 signs with Developer ID.
- (b) The data protection keychain from S1, which needs the membership now.
- (c) An ADE-encrypted file whose key lives in the keychain: the same prompt, plus a file to protect.

Recommendation: (a). S1 stores no secret yet, so nothing waits on it.

12.3 Long paths on Windows without an administrator. The switch lives in `HKLM`.
- (a) Declare `longPathAware`, use `\\?\` in ADE's own I/O, keep the projects root short (`%USERPROFILE%\project`), and when the switch is off show the owner the one command that turns it on.
- (b) A per-machine installer that sets it with elevation (S9).
- (c) Refuse worktrees whose paths could pass 260 characters.

Recommendation: (a) in S1, (b) as an S9 option.

12.4 A sandbox on Windows and macOS: none in S1, as the build plan already says (S9). Listed for completeness; nothing new.

12.5 `TERM` and `INT` for Windows children without a pseudoconsole: Windows has no way to deliver either to a process outside the caller's console (1.6).
- (a) `Unsupported`, as specified; `stop` waits for a voluntary exit after the caller closes stdin, then kills.
- (b) Start every piped child in a hidden console of its own so `GenerateConsoleCtrlEvent` can reach it: a console per Git call, which `CREATE_NO_WINDOW` exists to avoid.

Recommendation: (a). The wire's terminal signals reach PTY trees, which have the pseudoconsole.

12.6 Terminal bytes and input backpressure on Windows. ConPTY sits between the child and ADE: it renders the child's output into its own screen buffer and sends VT sequences that reproduce the screen, and it reads ADE's input into the console's input buffer whether or not the child reads (1.4.2, "Bytes"). So on Windows the output is what the screen showed, in screen order, not the child's bytes; a region that scrolls or is redrawn before a frame is sent comes out repainted. And a write to a terminal whose child has stopped reading does not stall, so the core's writer sees no backpressure from that child.
- (a) Accept both: the core's terminal emulator renders ConPTY's VT output as it renders any other, and each write's count stays exact (1.4.3), so no input is sent twice or lost.
- (b) Read the child's output directly and skip the pseudoconsole: programs that use the console API (cursor moves, colours through `SetConsoleTextAttribute`) would then show nothing useful.

Recommendation: (a). The rows that compare raw byte order or wait for backpressure do not run on Windows (9.3.1).

## 13. Dependencies

Versions, dates and licences checked against the package registry. Cards may use these without asking; any other crate goes through the lead, because P0 owns the manifest.

| Crate | Version | Released | Licence | Used for |
| --- | --- | --- | --- | --- |
| thiserror | 2.0.21 | 2026-09-23 | MIT OR Apache-2.0 | `PlatformError` |
| serde | 1.0.229 | 2026-07-18 | MIT OR Apache-2.0 | records that the core stores |
| serde_json | 1.0.157 | 2026-12-07 | MIT OR Apache-2.0 | trace lines, fixture markers |
| tokio | 1.54.1 | 2026-10-21 | MIT | IPC (`net`, `io-util`); the core uses it too |
| chrono | 0.4.45 | 2026-06-04 | MIT OR Apache-2.0 | local calendar dates in the core host's time zone (`clock`) |
| zeroize | 1.9.2 | 2026-11-17 | Apache-2.0 OR MIT | `SecretValue` |
| libc | 0.2.191 | 2026-10-16 | MIT OR Apache-2.0 | Unix system calls, libproc, kqueue |
| windows-sys | 0.101.0 | 2026-11-30 | MIT OR Apache-2.0 | ConPTY, jobs, pipes, security, credentials, known folders, environment blocks, file ids, the session window |
| futures-core | 0.3.34 | 2026-08-11 | MIT OR Apache-2.0 | `Stream`, to read the signals zbus delivers (17); already brought by zbus |
| gtk | 0.19.0 | 2026-09-08 | MIT | `raise_window!` (17), only with the feature `window`, which the desktop crate enables; already brought by Tauri |
| oo7 | 0.7.3 | 2026-11-21 | MIT | Secret Service client; brings zbus 6.6.0 (MIT) |
| security-framework | 3.7.0 | 2026-02-20 | MIT OR Apache-2.0 | Keychain through SecItem |
| core-foundation | 0.10.1 | 2025-05-26 | MIT OR Apache-2.0 | User locale and typed dictionaries for SecItem |
| objc2 | 0.6.5 | 2026-10-05 | MIT | Non-interactive LocalAuthentication context |
| objc2-foundation | 0.3.2 | 2025-10-04 | MIT | LaunchAgent plist name passed to `SMAppService` |
| objc2-service-management | 0.3.2 | 2025-10-04 | Zlib OR Apache-2.0 OR MIT | `SMAppService` |
| libloading | 0.9.1 | 2026-11-13 | ISC | Loads the pinned sherpa-onnx C API in the local speech helper. |

The core downloads the Supertonic model and the sherpa-onnx 2.0.4 CPU runtime after explicit assent. The pinned runtime covers Linux x64 and arm64, macOS universal2, and Windows x64 and arm64. The helper loads the installed runtime with a Linux-only `LD_LIBRARY_PATH` pointing at the pack's library directory. The pack carries `THIRD-PARTY-NOTICES.txt`, including the ONNX Runtime dependency notices. [Pins and upstream sources](../../third-party/notices/speech.md).

Considered and not used: portable-pty 0.9.0 (MIT; reasons in 1.4.2); keyring 4.2.0 (MIT OR Apache-2.0), because ADE needs the `Interaction` flag, the explicit login keychain and its own error mapping, which a thin layer per OS gives directly (my judgement; L2, W3 and M3 may raise it with the lead); rustix 1.1.6 (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT), kept out so the Unix code has one system-call crate; libsecret (see 6.3).

## 14. The seam with ADE-9b

This revision was checked against `core-ipc.md`. Its inventory of platform names (8.1) predates some names of this revision; those are listed below (`ExactSurvivor`, `Verdict` and `Published` are new here).

What this contract provides and ADE-9b uses, by name: `CoreLifetime` with `InstanceGuard::set_phase`, `InstanceRecord`, `running` and `stop_and_hold` (3), `Paths::rendezvous` and `LocalIpc` (2), `PtySystem`, `PtyInput`, `PtyControl` with `detach_output`, `PtyOutput` with `Settled` (1.4), `ProcessTree`, `UnitState::proves_empty`, `ProcessSupervisor` with `boot_id` and `current_user`, `RecordedTree`, `Survivors` and `ExactSurvivor` (1.5), `BootId`, `ExitStatus` and `Signal` (1.3, 1.6), `Paths::canonicalize`, `is_within`, `file_id`, `check_slug`, `empty_dir`, `sync_file`, `durable_rename`, `sync_dir`, `bundled_exe`, and `publish_backup` with `Verdict` and `Published` (4), `Shells` and `Environment::is_reserved` (5), `PlatformError::code` and `PathRefusal::wire_reason` (1.2), `Trace::flush` and `TraceMark` (1.7).

ADE-9b keeps the caller's rules (when to stop, what to show, what the wire says); the mechanisms stay behind these names, and where ADE-9b's text describes one, this contract's section is the one that binds.

What this contract assumes ADE-9b decides or does; the report of this card lists how ADE-9b's current text stands on each:

- The wire signal set is `INT`, `HUP`, `TERM`, `KILL`, and `unsupported` results follow 1.6 (decision 5).
- Exit status travels in the tagged form of 1.3 (decision 6).
- The core's emulator answers terminal queries through the single writer, with a priority rule for replies; views suppress xterm.js replies (decision 7).
- The core stores `RecordedTree` per generation, reports "may have survivors", and in S1 refuses worktree removal in that state with a typed error naming the terminal or operation tree that may still run (decisions 8 and 21).
- The core's `none` comes only from `UnitState::proves_empty()` on the state read after a stop; every other result, a session-mode normal end included, is `possible` until 1.5.1's evidence table clears it. The same holds for Git trees, and no Git reconciliation removes or rewrites a checkout while its tree is `possible` (decision 16). The core kills only `Survivors::exact` entries, and only in its own crash recovery on Linux and Windows; `related` ones keep the record `possible`, and a record clears only on a `complete` answer with neither (1.5.2).
- Before every migration the core calls `publish_backup` (4.9) with `VACUUM INTO` on a `synchronous` FULL connection as `write` and its read-only checks (`integrity_check`, `application_id`, and `user_version` against the version in the file's own name) as `verify`, answering `Invalid` only when a check proves the file unusable and an error when a check could not finish, and starts the migration only on Ok. Leftovers are settled by `publish_backup`'s first step and never count; the core shows `retained` files to the owner. The switch to WAL outside any transaction and the restart of an interrupted first-run initialization are ADE-9b's (decision 17).
- The core infers a reboot only from `BootId::proves_reboot_since`, and a changed file id at the same canonical path follows 4.3's revalidation rule (decisions 10 and 18).
- The core calls `set_phase(Serving)` after `bind` and `set_phase(Stopping)` when its ordered shutdown begins; offline stop and restore go through `stop` and `stop_and_hold`, never through a bare pid (decision 19).
- The core passes a new `PtyOutput` per spawn and fences the old one before it publishes a generation's final sequence, either inside its own sink, as `core-ipc.md` 5.1 does, or with `detach_output`. It maps `input_unsettled` to its `pty_io`, closes that terminal, and counts a late `Settled::Input` in its `written` accounting (1.4.3).
- Task folder names follow the slug rule of 4.4, Windows device names included; paths are stored as display, canonical and file id; non-UTF-8 and UNC paths are refused, with the wire reason from `PathRefusal::wire_reason` (decision 10).
- The core binary exits 3 with one JSON line on a refused second start, refuses to start without `XDG_RUNTIME_DIR`, and reports application readiness in `welcome` (decisions 1 to 3).
- The core's ordered shutdown fits `SHUTDOWN_BUDGET` (3.2), is triggered by `stop_requested`, and ends with `Trace::flush(2 s)` (1.7).
- The core's terminal launch sets `TERM`, `COLORTERM` and `TERM_PROGRAM`; the locale fallback comes with `base_environment` (5.4).
- Every Git call and child goes through `spawn_piped` or `PtySystem::spawn`; hooks are off through `empty_dir` on every OS (4.7).
- The core's `hello` deadline starts when `accept` returns; the Windows preamble is invisible to it (2.4).
- Where the macOS LAN prompt check runs: conditional on a Mac (11.2).

## 15. Open items (decision 20)

None of these loses stored data, weakens a security check or blocks an S1 acceptance path; each is a fact only a running system can settle, and the named card must close it as an acceptance item.

| Item | Card | Acceptance item |
| --- | --- | --- |
| How long `CancelIoEx` takes to settle a pending write on ADE's input pipe (11.15) | W1 | on WV, `pty_input_cancel_races` with a fixture that stops reading records the settle time of 100 cancelled writes; any above 100 ms goes to the lead before W1 merges |
| Where the NSIS bundle puts the sidecars (9.4) | W4 | the staging check lists the install directory and passes only with `ade-core.exe` and `ade-platform-fixture.exe` beside the app |
| Whether APFS accepts `F_FULLFSYNC` on a directory descriptor (4.8) | M3 | on the first Mac, `paths_durable_rename` reports which way it went; until then the `Unsupported` path is covered by the fakes |
| `systemctl --user kill --kill-whom=all` on LX's systemd (3.3) | L2 | `lifetime_stop_budget` passes on LX; the report names the systemd version |
| The Darwin descriptor window and the child-side loop (section 0) | M1 | on the first Mac, `child_fds_only_stdio` passes |
| `stop()` for a core in another session of the same Windows user (3.3) | W2 | once WV has a second interactive session, `stop` from it either ends the core through the global event or returns `PermissionDenied` before signalling anything; the report says which |

Backlog, with the cards it names; each is that card's acceptance item:

| Item | Card | Acceptance item |
| --- | --- | --- |
| A systemd instance replaced between `stop()`'s identity check and the `systemctl` command, which addresses the reusable service name (3.3) | core service and supervisor, with L2 | a test replaces the instance in that window; the stale stop reports `Conflict` and leaves the successor running |
| The sink rule against the abandoned-spawn callback, the once-only resize settlement scoped to a sink still attached, and the extra 100 ms cancellation window beyond `write(wait)` (1.4, 1.4.3) | PTY manager, with W1 | the contract text reconciled in the card's change; tests for a timeout before `spawn` returns and for `detach_output` during a resize or an input settlement |
| A unique containment identity per spawn when the core repeats a tag such as `git:read`, and a visible recovery path for interrupted operations that stay inconclusive in session mode (1.5, 1.5.2) | Git and worktrees, with L1 and M1 | two concurrent spawns with one tag get distinct cgroups and records; the owner sees and can resolve an inconclusive operation; decision 16's evidence and destructive-operation rules unchanged |
| Where the bridge checks the recorded server pid on Linux and Windows (3.1), and the non-blocking listener and stream setup at the tokio hand-off (2.3) | core service and supervisor, with the IPC client card and L2 | the bridge's start and connect path compares `record.process.pid` with the server pid of 2.4; listener and streams are non-blocking before tokio takes them |
| The lead's call on W3 owning the core's manifest build hook (9.4, 10), and when the signed-Mac LAN prompt check runs (11.2) | W3 and M4 | the lead's decision recorded in the card; M4's Mac lane names the build and date of the check |

Deferred past S1 by decision 21:

| Item | Card | Acceptance item |
| --- | --- | --- |
| Owner-forced removal of a worktree whose survivor evidence is `possible`, and any stop or kill that would come with it (1.5.2) | a later stage with its own contract, under team controls (S3) | that contract says which processes an owner's override may signal, if any; until then S1 refuses such a removal and `kill_survivor` serves only the core's crash recovery on `exact` identities |

## 16. Network addresses (ADE-26)

The LAN listener of core IPC 4.7 binds the machine's home-network addresses, so the platform lists the candidates and the core picks from them.

```rust
pub trait NetworkSource: Send + Sync {
    fn lan_candidates(&self) -> Result<Vec<InterfaceAddress>, PlatformError>;
}

pub struct InterfaceAddress {
    pub interface: String,
    pub address: Ipv4Addr,
}
```

`Platform.network` holds it. A candidate is an IPv4 address of an interface that is up and running and is neither loopback nor point-to-point (a VPN tunnel), and whose name does not start with one of `VIRTUAL_INTERFACE_PREFIXES`: the bridges and virtual links Docker, Podman, libvirt, LXC, Incus, VirtualBox, VMware, WireGuard, Tailscale and ZeroTier create for themselves (`docker`, `br-`, `virbr`, `veth`, `podman`, `cni`, `flannel`, `cali`, `vnet`, `lxcbr`, `lxdbr`, `incusbr`, `vboxnet`, `vmnet`, `tun`, `tap`, `wg`, `tailscale`, `zt`, `utun`, `bridge`). The core keeps only private addresses (RFC 1918) of that list, so this layer never decides whether an address is safe to listen on.

| OS | Source |
| --- | --- |
| Linux, macOS | `getifaddrs(3)` with `IFF_UP`, `IFF_RUNNING`, not `IFF_LOOPBACK`, not `IFF_POINTOPOINT`, family `AF_INET` |
| Windows | `Unsupported` in this cut; the listener reports `failure: "unsupported"` (core IPC 4.7). `GetAdaptersAddresses` is the later source. |
| Fakes | `Unsupported`; tests of the core pass the addresses to bind directly |

Listening needs no macOS local-network permission (11.2), so the listener adds nothing to M4's check. The Linux source is the one exercised by the gate; macOS shares its code and is only compiled.

## 17. A press on a desktop notice (ADE-452)

`DesktopLink` is the way from a notice the core shows to the row it is about in ADE's window. The list below is Linux; macOS is 17.1. On Windows its functions do nothing and return `false`.

- The core calls `notify(title, body, link, label, address)`. The notice goes to `org.freedesktop.Notifications` with the one action `default`, if the service lists `actions` among its capabilities. The core keeps that bus connection and the last 64 notices that can be pressed, each with the unique bus name of the service that shows it: a restarted service counts from one again. A restarted core knows no earlier notice and does nothing on its press.
- The notice carries the icon name `ade-desktop`, under which the package installs the app's icon in the hicolor theme.
- `ActivationToken` comes before `ActionInvoked` and is kept with the notice; `NotificationClosed` forgets it.
- The window owns `ai.adehq.Window` (with `-<instance_suffix>` for a test instance) on the session bus and serves `Open(address: s, token: s) -> b` of the interface of the same name at `/ai/adehq/Window`. An empty token means none. `false` means there is no window to open the address in.
- When nobody took the address, the core starts `ade-desktop --open <address>` beside its own executable, with the token in `DESKTOP_STARTUP_ID`, the variable GTK 3 reads. A core that systemd runs starts it through `systemd-run --user`, because a child in the core's own unit would end with the core. A core with an `instance_suffix` starts nothing: a window of the user's own ADE could not know the row.
- A window started on an address that finds the name taken hands the address over and exits. A window started without one opens as before and waits for the name.
- `raise_window!` uses the token. On Wayland `gtk_window_set_startup_id` sends it through xdg-activation, and nothing more is asked; without a token, and on X11, the window is also presented. The compositor may decline, and the row is open all the same.

### 17.1 macOS (Mac-3)

The core and the window are executables of one app bundle, `io.github.dxvsi.ade` (3.3), and both use `UNUserNotificationCenter` under that identifier. `macos/notices.rs` holds this.

- A process outside an app bundle has no bundle identifier: a build run from the source tree, a test binary, the `ade` command copied elsewhere. There `notify` and `desktop_notification` return `false` and do not touch the center. Event: `currentNotificationCenter` in an unbundled binary raises `NSInternalInconsistencyException` ("bundleProxyForCurrentProcess is nil") and ends the process.
- Before each notice the core asks for authorization (alert, sound, badge) and waits for the answer within the 3 s bound. The system asks the person once per bundle; a refusal, a question not yet answered, or no answer in time gives `false`, which the core traces as `notifications.desktop_failed`. The window asks once at its start, so the question comes while the person looks at the window.
- `notify(title, body, link, label, address)` adds a request with a new identifier, the title, the body with `link` on a line of its own, the default sound and `userInfo` `{"address": <address>}`. `label` is not shown: a press on the notice itself opens the row, as on Linux without actions. `desktop_notification` adds the same request without `userInfo`. `true` when the center accepted the request. A core with an `instance_suffix` leaves out `userInfo`: a window of the user's own ADE could not know the row.
- A press: the system brings the app forward, and starts the window when none runs, and gives the response to the center's delegate. The window sets that delegate in `serve_window`, before it finishes launching, as Apple requires [un-delegate]. The delegate reads `address` from a press on the notice itself (`UNNotificationDefaultActionIdentifier`) and gives it to `open` without a token. A notice without an address opens only the window. `raise_window!` brings the window forward.
- `serve_window` returns `false`: Launch Services keeps one process of the app, so there is no window to hand an address to. `started_on` is not used, and the core starts no window.
- While the window is in front, the delegate asks for the banner, the list and the sound: the notice comes also while its tab is open (waiting.md 4).
- `DOCK_BADGE` is `true` on macOS only. The window then shows on the Dock icon the number of rows that the left panel counts (`waiting.total` in `ui/src/waiting/waiting.ts`) and removes the badge at 0. Elsewhere the window sets no badge.

Tests: `macos/notices.rs` on the hosted macOS job checks the address in `userInfo` and its absence, the text with the link and the unbundled process. A hosted runner has no signed bundle and nobody to answer the system's question, so the question, a shown notice, a press and the badge are checked by hand on a Mac.

Sources read on 2026-12-24: [un-center] https://developer.apple.com/documentation/usernotifications/unusernotificationcenter, [un-authorization] https://developer.apple.com/documentation/usernotifications/asking-permission-to-use-notifications, [un-delegate] https://developer.apple.com/documentation/usernotifications/unusernotificationcenterdelegate, [dock-tile] https://developer.apple.com/documentation/appkit/nsdocktile/badgelabel.
