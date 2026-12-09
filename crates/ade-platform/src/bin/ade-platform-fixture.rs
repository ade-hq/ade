//! The fixture child of the contract suite (contract 1.7). Its command line and marker lines are
//! documented in `ade_platform::fake::fixture`, which the fakes emulate.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use ade_platform::fake::fixture::{
    CURSOR_QUERY, FixtureArgs, Fnv1a64, READY_LINE, TEST_PATHS_ENV, TEST_ROOT_ENV, TEST_SUFFIX_ENV,
    append_marker, flood_byte,
};
use ade_platform::portable::names::ENV_DUMP_FLAG;
use ade_platform::{InstancePhase, PlatformConfig, PlatformError, env_dump_main, native};

/// The marker file, for signal and console handlers.
static MARKER: OnceLock<PathBuf> = OnceLock::new();
const GRANDCHILD_READY: u8 = 1;

fn mark(line: &str) {
    if let Some(marker) = MARKER.get() {
        let _ = append_marker(marker, line);
    }
}

fn finish(code: u32) -> ! {
    mark(&format!("exit {code}"));
    let _ = std::io::stdout().flush();
    // Unix keeps the low 8 bits; Windows reads the whole value back.
    std::process::exit(code as i32);
}

fn write_out(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

enum Input {
    Bytes(Vec<u8>),
    Eof,
}

fn main() {
    // The login-shell probe's helper (5.3), dispatched first thing as the core's main() does, so the
    // shell rows have a probe executable (decision 25).
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(ENV_DUMP_FLAG)) {
        env_dump_main();
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match FixtureArgs::parse(&argv) {
        Ok(args) => args,
        Err(problem) => {
            eprintln!("ade-platform-fixture: {problem}");
            std::process::exit(2);
        }
    };
    if let Some(marker) = &args.marker {
        let _ = MARKER.set(marker.clone());
    }
    if args.as_grandchild {
        grandchild(&args);
    }
    mark(&format!("entry {}", std::process::id()));
    if args.core_like {
        core_like(&args);
    }
    os::watch_signals(&args);
    if args.raw {
        os::raw_input();
    }
    if args.grandchild {
        start_grandchild(&args);
    }
    write_out(READY_LINE);
    mark("ready");
    if args.query_cursor {
        write_out(CURSOR_QUERY);
        mark("query-sent");
    }
    if let Some(total) = args.flood {
        let mut sent = 0u64;
        let mut chunk = Vec::with_capacity(8192);
        while sent < total {
            let n = (total - sent).min(8192);
            chunk.clear();
            chunk.extend((sent..sent + n).map(flood_byte));
            write_out(&chunk);
            sent += n;
        }
        mark(&format!("flooded {total}"));
    }
    if args.list_fds {
        mark(&format!("fds {}", os::open_fds()));
    }
    let mut size = None;
    if args.report_size {
        size = os::terminal_size();
        if let Some((cols, rows)) = size {
            mark(&format!("size {cols}x{rows}"));
        }
    }
    if args.exits_after_setup() {
        finish(args.exit.unwrap_or(0));
    }

    let (sender, input) = mpsc::channel();
    if args.reads() {
        let delay = args.read_after_ms.map(Duration::from_millis);
        std::thread::spawn(move || {
            if let Some(delay) = delay {
                std::thread::sleep(delay);
            }
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 4096];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = sender.send(Input::Eof);
                        return;
                    }
                    Ok(n) => {
                        if sender.send(Input::Bytes(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        });
    } else {
        // Keep the channel open: no input ever arrives.
        std::mem::forget(sender);
    }

    let mut eof = false;
    let mut total = 0u64;
    let mut hash = Fnv1a64::new();
    loop {
        os::handle_signals(&args);
        if args.report_size {
            let now = os::terminal_size();
            if now != size {
                size = now;
                if let Some((cols, rows)) = now {
                    mark(&format!("size {cols}x{rows}"));
                }
            }
        }
        if eof {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        match input.recv_timeout(Duration::from_millis(50)) {
            Ok(Input::Bytes(bytes)) => {
                mark(&format!("read {}", bytes.len()));
                if args.echo {
                    write_out(&bytes);
                }
                if let Some(expect) = args.expect {
                    let take = usize::try_from((expect - total).min(bytes.len() as u64))
                        .unwrap_or(bytes.len());
                    hash.update(&bytes[..take]);
                    total += take as u64;
                    if total >= expect {
                        mark(&format!("input {expect} {:016x}", hash.finish()));
                        finish(args.exit.unwrap_or(0));
                    }
                }
            }
            Ok(Input::Eof) | Err(RecvTimeoutError::Disconnected) => {
                if args.ignore_hup {
                    eof = true;
                } else {
                    finish(args.exit.unwrap_or(0));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn start_grandchild(args: &FixtureArgs) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        mark("grandchild-error current_exe");
        return false;
    };
    let mut command = Command::new(exe);
    command
        .args(args.grandchild_args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if args.breakaway {
        os::breakaway(&mut command);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            mark(&format!(
                "grandchild-error {}",
                error.raw_os_error().unwrap_or(-1)
            ));
            return false;
        }
    };
    let mut handshake = child.stdout.take().expect("piped grandchild stdout");
    let (send, ready) = mpsc::channel();
    std::thread::spawn(move || {
        let mut byte = [0];
        let acknowledged = handshake.read_exact(&mut byte).is_ok() && byte == [GRANDCHILD_READY];
        let _ = send.send(acknowledged);
    });
    if matches!(ready.recv_timeout(Duration::from_secs(5)), Ok(true)) {
        return true;
    }
    mark("grandchild-error handshake");
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// The grandchild: leaves the session if asked, records signals, ignores HUP and TERM, dies by INT.
fn grandchild(args: &FixtureArgs) -> ! {
    if args.setsid {
        os::setsid();
    }
    if args.double_fork {
        let last = FixtureArgs {
            double_fork: false,
            setsid: false,
            ..args.clone()
        };
        if start_grandchild(&FixtureArgs {
            grandchild: true,
            ..last
        }) {
            write_out(&[GRANDCHILD_READY]);
        }
        std::process::exit(0);
    }
    os::watch_signals(&FixtureArgs {
        ignore_hup: true,
        ignore_term: true,
        ..args.clone()
    });
    mark(&format!("grandchild {}", std::process::id()));
    // The root may exit as soon as it reads this byte. Install the HUP handler first.
    write_out(&[GRANDCHILD_READY]);
    loop {
        os::handle_grandchild_signals();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `--core-like`: the instance lock, the record and the endpoint as a core takes them (3.1).
fn core_like(args: &FixtureArgs) -> ! {
    let fail = |error: PlatformError| -> ! {
        mark(&format!("error {}", error.code()));
        finish(4)
    };
    let root_override = args
        .root
        .clone()
        .or_else(|| std::env::var_os(TEST_ROOT_ENV).map(PathBuf::from));
    let instance_suffix = args
        .suffix
        .clone()
        .or_else(|| std::env::var(TEST_SUFFIX_ENV).ok());
    let test_paths = args.test_paths || std::env::var_os(TEST_PATHS_ENV).is_some_and(|v| v == "1");
    let paths_override = match (test_paths, &root_override, &instance_suffix) {
        (false, _, _) => None,
        (true, Some(root), Some(suffix)) => {
            Some(ade_platform::fake::test_paths(root, suffix).unwrap_or_else(|e| fail(e)))
        }
        (true, _, _) => fail(PlatformError::InvalidInput {
            what: "--test-paths",
            reason: "needs a test root and suffix".into(),
        }),
    };
    let config = PlatformConfig {
        root_override,
        instance_suffix,
        paths_override,
        ..PlatformConfig::default()
    };
    let platform = native(config).unwrap_or_else(|e| fail(e));
    let guard = match platform.lifetime.acquire_instance() {
        Ok(guard) => guard,
        Err(PlatformError::AlreadyRunning { pid, endpoint }) => {
            let line = serde_json::json!({
                "error": "already_running",
                "pid": pid,
                "endpoint": endpoint.raw(),
            });
            eprintln!("{line}");
            finish(3);
        }
        Err(other) => fail(other),
    };
    mark("locked");
    if let Some(ms) = args.bind_after_ms {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let listener = platform.ipc.bind(&guard).unwrap_or_else(|e| fail(e));
    guard
        .set_phase(InstancePhase::Serving)
        .unwrap_or_else(|e| fail(e));
    let _ = platform.lifetime.notify_ready();
    mark("serving");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            fail(PlatformError::Io {
                op: "start the runtime",
                source: e,
            })
        });
    runtime.spawn(async move {
        let mut listener = listener;
        let mut held = Vec::new();
        while let Ok(connection) = listener.accept().await {
            held.push(connection);
        }
    });
    let cause = runtime.block_on(platform.lifetime.stop_requested());
    mark(&format!("stop-requested {cause:?}"));
    if args.ignore_term {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    mark("stopping");
    let _ = guard.set_phase(InstancePhase::Stopping);
    let _ = platform.lifetime.notify_stopping();
    drop(runtime);
    drop(guard);
    finish(0)
}

#[cfg(unix)]
mod os {
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ade_platform::fake::fixture::FixtureArgs;

    use super::mark;

    static HUP: AtomicBool = AtomicBool::new(false);
    static TERM: AtomicBool = AtomicBool::new(false);
    static INT: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(signal: libc::c_int) {
        match signal {
            libc::SIGHUP => HUP.store(true, Ordering::SeqCst),
            libc::SIGTERM => TERM.store(true, Ordering::SeqCst),
            libc::SIGINT => INT.store(true, Ordering::SeqCst),
            _ => {}
        }
    }

    pub(super) fn watch_signals(_args: &FixtureArgs) {
        for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
            // SAFETY: a zeroed sigaction is valid; the handler only stores to atomics, which is
            // async-signal-safe.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }

    fn die_by(signal: libc::c_int) -> ! {
        // SAFETY: restoring the default action and raising the signal ends this process as the
        // signal would have.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        std::process::exit(128 + signal);
    }

    fn take(flag: &AtomicBool) -> bool {
        flag.swap(false, Ordering::SeqCst)
    }

    pub(super) fn handle_signals(args: &FixtureArgs) {
        if take(&INT) {
            mark("signal SIGINT");
            die_by(libc::SIGINT);
        }
        if take(&HUP) {
            mark("signal SIGHUP");
            if !args.ignore_hup {
                die_by(libc::SIGHUP);
            }
        }
        if take(&TERM) {
            mark("signal SIGTERM");
            if !args.ignore_term {
                die_by(libc::SIGTERM);
            }
        }
    }

    pub(super) fn handle_grandchild_signals() {
        if take(&INT) {
            mark("grandchild-signal SIGINT");
            die_by(libc::SIGINT);
        }
        if take(&HUP) {
            mark("grandchild-signal SIGHUP");
        }
        if take(&TERM) {
            mark("grandchild-signal SIGTERM");
        }
    }

    pub(super) fn raw_input() {
        // SAFETY: tcgetattr fills the zeroed struct; tcsetattr reads it back.
        unsafe {
            let mut term: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut term) == 0 {
                // Bytes as they come (no line editing, no echo by the terminal), and 0x03 is a byte,
                // not an interrupt: a lone byte reaches the read at once.
                term.c_lflag &= !(libc::ISIG | libc::ICANON | libc::ECHO);
                term.c_cc[libc::VMIN] = 1;
                term.c_cc[libc::VTIME] = 0;
                libc::tcsetattr(0, libc::TCSANOW, &term);
            }
        }
    }

    pub(super) fn setsid() {
        // SAFETY: setsid has no memory effects.
        unsafe {
            libc::setsid();
        }
    }

    pub(super) fn breakaway(_command: &mut Command) {}

    pub(super) fn terminal_size() -> Option<(u16, u16)> {
        // SAFETY: TIOCGWINSZ fills the zeroed winsize.
        unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            (libc::ioctl(1, libc::TIOCGWINSZ, &mut size) == 0).then_some((size.ws_col, size.ws_row))
        }
    }

    pub(super) fn open_fds() -> String {
        // SAFETY: getrlimit fills the zeroed struct; F_GETFD only queries a descriptor.
        let limit = unsafe {
            let mut limit: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
                limit.rlim_cur.min(65_536) as libc::c_int
            } else {
                1024
            }
        };
        (0..limit)
            // SAFETY: as above.
            .filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1)
            .map(|fd| fd.to_string())
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[cfg(windows)]
mod os {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ade_platform::fake::fixture::FixtureArgs;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT,
        ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, GetConsoleMode,
        GetConsoleScreenBufferInfo, GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        SetConsoleCtrlHandler, SetConsoleMode,
    };
    use windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;

    use super::mark;

    static IGNORE_CLOSE: AtomicBool = AtomicBool::new(false);
    static GRANDCHILD: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn on_event(event: u32) -> windows_sys::core::BOOL {
        let prefix = if GRANDCHILD.load(Ordering::SeqCst) {
            "grandchild-signal"
        } else {
            "signal"
        };
        let name = match event {
            CTRL_C_EVENT => "CTRL_C",
            CTRL_BREAK_EVENT => "CTRL_BREAK",
            CTRL_CLOSE_EVENT => "CTRL_CLOSE",
            _ => "CTRL_OTHER",
        };
        mark(&format!("{prefix} {name}"));
        // FALSE lets the default handler end the process; TRUE keeps it, except for CTRL_CLOSE,
        // after which Windows ends the process anyway.
        let keep = event == CTRL_CLOSE_EVENT && IGNORE_CLOSE.load(Ordering::SeqCst);
        i32::from(keep)
    }

    pub(super) fn watch_signals(args: &FixtureArgs) {
        IGNORE_CLOSE.store(args.ignore_hup, Ordering::SeqCst);
        GRANDCHILD.store(args.as_grandchild, Ordering::SeqCst);
        // SAFETY: registers a handler that only writes the marker file.
        unsafe {
            SetConsoleCtrlHandler(Some(on_event), 1);
        }
    }

    pub(super) fn handle_signals(_args: &FixtureArgs) {}

    pub(super) fn handle_grandchild_signals() {}

    pub(super) fn raw_input() {
        // SAFETY: plain console calls on this process's own input handle.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(input, &mut mode) != 0 {
                // Ctrl-C as input, and characters as they come: echo needs line input, so both go.
                let off = ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT;
                SetConsoleMode(input, mode & !off);
            }
        }
    }

    pub(super) fn setsid() {}

    pub(super) fn breakaway(command: &mut Command) {
        command.creation_flags(CREATE_BREAKAWAY_FROM_JOB);
    }

    pub(super) fn terminal_size() -> Option<(u16, u16)> {
        // SAFETY: the zeroed struct is filled by the call.
        unsafe {
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) == 0 {
                return None;
            }
            let cols = info.srWindow.Right - info.srWindow.Left + 1;
            let rows = info.srWindow.Bottom - info.srWindow.Top + 1;
            Some((u16::try_from(cols).ok()?, u16::try_from(rows).ok()?))
        }
    }

    pub(super) fn open_fds() -> String {
        "unsupported".to_owned()
    }
}
