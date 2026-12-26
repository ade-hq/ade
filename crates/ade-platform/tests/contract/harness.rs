//! What every contract test gets: a platform (fake or native), the fixture, a scratch directory and
//! the few hooks only one side can offer (fault injection, pid reuse, another OS user).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ade_platform::fake::{self, FakeConfig, FakeContainment, FakeFaults, FakeHandle};
use ade_platform::{
    Containment, Environment, IpcListener, LaunchSpec, OutputEnd, PipedChild, PipedStdio, Platform,
    PlatformConfig, PlatformError, ProcessIdentity, ProcessTree, PtyChild, PtyOutput, PtySize,
    Settled, TraceEvent, TraceSink,
};

/// Long enough for a loaded CI machine; every contract bound is shorter.
pub const WAIT: Duration = Duration::from_secs(20);
/// What a scheduling hiccup may add to a contract bound before a test calls it late.
pub const SLACK: Duration = Duration::from_millis(250);

pub const FIXTURE: &str = env!("CARGO_BIN_EXE_ade-platform-fixture");

/// The longest one contract test may run before it counts as hung: about twice the longest
/// legitimate case (a 45 s stop budget), so only a hang reaches it. Without it a hang would stall
/// the whole test binary until the CI job's own timeout.
pub const TEST_LIMIT: Duration = Duration::from_secs(90);

/// Runs one test body on its own thread and fails the test if it passes `TEST_LIMIT`. A panic in
/// the body is passed on unchanged. Both are also written straight to stderr when they happen:
/// libtest prints captured output only at the end of the run, which a cancelled job never reaches.
pub fn bounded(name: &'static str, body: impl FnOnce() + Send + 'static) {
    struct Done(std::sync::mpsc::Sender<()>);
    impl Drop for Done {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    fn report(line: &str) {
        use std::io::Write;
        // Direct writes bypass libtest's capture, which covers only the print macros.
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    let (done, finished) = std::sync::mpsc::channel();
    let caller = std::thread::current();
    let test_name = caller
        .name()
        .filter(|caller| *caller != "main")
        .unwrap_or(name);
    let thread = std::thread::Builder::new()
        .name(test_name.to_owned())
        .spawn(move || {
            let _done = Done(done);
            body();
        })
        .expect("spawn the test thread");
    if finished.recv_timeout(TEST_LIMIT).is_err() {
        report(&format!(
            "contract test {name}: still running after {TEST_LIMIT:?}"
        ));
        panic!("{name} still running after {TEST_LIMIT:?}: treated as hung");
    }
    if let Err(panic) = thread.join() {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("(no message)");
        report(&format!("contract test {name} failed: {message}"));
        std::panic::resume_unwind(panic);
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);
/// `native()` reads the process environment; tests that change it hold this lock.
pub static ENV_LOCK: Mutex<()> = Mutex::new(());

pub fn env_lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Every stage event of one platform.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<TraceEvent>>);

impl TraceSink for Recorder {
    fn event(&self, event: &TraceEvent) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(event.clone());
    }
}

impl Recorder {
    pub fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(TraceEvent::to_json_line)
            .collect()
    }
}

pub enum Side {
    Fake(FakeHandle),
    Native(PlatformConfig),
}

pub struct Env {
    pub platform: Platform,
    pub side: Side,
    /// A scratch directory of this test, removed afterwards.
    pub dir: PathBuf,
    /// Native with this OS's own `Paths`: the scratch home HOME (USERPROFILE) names while `native()`
    /// builds a platform (decision 26).
    native_home: Option<PathBuf>,
    pub fixture: PathBuf,
    pub trace: Arc<Recorder>,
    /// Windows semantics: job containment, Windows exit codes, `AsInput` interrupts.
    pub windows: bool,
    pub name: &'static str,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn scratch() -> PathBuf {
    // Short: a Unix socket path below it must stay under 108 bytes.
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("adc{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the scratch directory");
    std::fs::canonicalize(&dir).expect("canonicalize the scratch directory")
}

/// The fakes as Linux under systemd.
pub fn fake(name: &'static str) -> Env {
    fake_with(name, FakeContainment::Cgroup, |_| {})
}

/// The fakes with a containment model and faults; `Job` also switches on the Windows behaviours.
pub fn fake_with(
    name: &'static str,
    containment: FakeContainment,
    faults: impl FnOnce(&mut FakeFaults),
) -> Env {
    let dir = scratch();
    let trace = Arc::new(Recorder::default());
    let mut config = FakeConfig::new(dir.join("root"));
    config.containment = containment;
    config.trace_sinks = vec![trace.clone() as Arc<dyn TraceSink>];
    let (platform, handle) = fake::platform(config).expect("fake platform");
    let windows = containment == FakeContainment::Job;
    handle.set_faults(|f| {
        if windows {
            f.interrupt = fake::InterruptModel::AsInput;
            f.close = fake::CloseModel::PseudoConsole { hang: false };
        }
        faults(f);
    });
    Env {
        platform,
        side: Side::Fake(handle),
        dir,
        native_home: None,
        fixture: PathBuf::from(FIXTURE),
        trace,
        windows,
        name,
    }
}

/// The native platform of this OS under a test root and suffix, for every row that is not a paths
/// card's own (cards L1, L2, W1, W2, M1, M2): its `Paths` is `fake::test_paths` under the root, so
/// no row waits on another card's paths (decision 25). The login-shell probe runs the fixture.
pub fn native(name: &'static str) -> Env {
    native_env(name, false)
}

/// The native platform with this OS's own `Paths`, for the paths and shell rows (cards L2, W3, M3).
/// HOME (USERPROFILE on Windows) names a scratch home under the test root while `native()` builds
/// the platform; the native paths constructors read it then, and the probe takes its home from
/// `Paths` (decision 26). No row writes into a real account's home: `write_profile` checks first.
pub fn native_own_paths(name: &'static str) -> Env {
    native_env(name, true)
}

fn native_env(name: &'static str, own_paths: bool) -> Env {
    let dir = scratch();
    let trace = Arc::new(Recorder::default());
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let root = dir.join("root");
    let suffix = format!("t{}x{n}", std::process::id() % 100_000);
    let paths_override = if own_paths {
        None
    } else {
        Some(fake::test_paths(&root, &suffix).expect("test paths"))
    };
    let config = PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some(suffix),
        trace_sinks: vec![trace.clone() as Arc<dyn TraceSink>],
        paths_override,
        probe_exe: Some(PathBuf::from(FIXTURE)),
    };
    let native_home = own_paths.then(|| root.join("home"));
    let platform = build_native(config.clone(), native_home.as_deref()).expect("native platform");
    Env {
        platform,
        side: Side::Native(config),
        dir,
        native_home,
        fixture: PathBuf::from(FIXTURE),
        trace,
        windows: cfg!(windows),
        name,
    }
}

/// `native(config)` under the environment lock; with `home`, HOME (USERPROFILE on Windows) names it
/// while `native()` runs and is restored afterwards.
fn build_native(config: PlatformConfig, home: Option<&Path>) -> Result<Platform, PlatformError> {
    let _guard = env_lock();
    let Some(home) = home else {
        return ade_platform::native(config);
    };
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::fs::create_dir_all(home).expect("create the scratch home");
    let saved = std::env::var_os(var);
    // SAFETY: the variable changes under ENV_LOCK, which every native() of this suite holds, and the
    // suite starts no C code that reads the environment while it does.
    unsafe { std::env::set_var(var, home) };
    let built = ade_platform::native(config);
    // SAFETY: as above.
    unsafe {
        match saved {
            Some(value) => std::env::set_var(var, value),
            None => std::env::remove_var(var),
        }
    }
    built
}

/// Collects one spawn's output; checks that sink calls never overlap and nothing follows `closed`.
#[derive(Default)]
pub struct Collect {
    state: Mutex<Collected>,
    changed: Condvar,
    in_call: AtomicBool,
    pub overlaps: AtomicUsize,
    pub after_close: AtomicUsize,
}

#[derive(Default)]
pub struct Collected {
    pub bytes: Vec<u8>,
    pub settled: Vec<Settled>,
    /// "eof", "abandoned" or "failed: <code>".
    pub closed: Option<String>,
    /// Calls in order: 'b' bytes, 's' settled, 'c' closed.
    pub calls: Vec<char>,
}

impl Collect {
    fn enter(&self) {
        if self.in_call.swap(true, Ordering::SeqCst) {
            self.overlaps.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn leave(&self) {
        self.in_call.store(false, Ordering::SeqCst);
        self.changed.notify_all();
    }

    fn update(&self, change: impl FnOnce(&mut Collected)) {
        self.enter();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.closed.is_some() {
                self.after_close.fetch_add(1, Ordering::SeqCst);
            }
            change(&mut state);
        }
        self.leave();
    }

    pub fn snapshot<T>(&self, read: impl FnOnce(&Collected) -> T) -> T {
        read(&self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Waits until `done` holds; false at the timeout.
    pub fn wait(&self, timeout: Duration, mut done: impl FnMut(&Collected) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if done(&state) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, (deadline - now).min(Duration::from_millis(50)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    pub fn wait_bytes(&self, needle: &[u8], timeout: Duration) -> bool {
        self.wait(timeout, |s| {
            s.bytes.windows(needle.len()).any(|w| w == needle)
        })
    }

    pub fn wait_closed(&self, timeout: Duration) -> Option<String> {
        self.wait(timeout, |s| s.closed.is_some());
        self.snapshot(|s| s.closed.clone())
    }
}

impl PtyOutput for Collect {
    fn bytes(&self, chunk: &[u8]) {
        self.update(|s| {
            s.bytes.extend_from_slice(chunk);
            s.calls.push('b');
        });
    }

    fn settled(&self, result: Settled) {
        self.update(|s| {
            s.settled.push(result);
            s.calls.push('s');
        });
    }

    fn closed(&self, end: OutputEnd) {
        self.update(|s| {
            s.closed = Some(match end {
                OutputEnd::Eof => "eof".to_owned(),
                OutputEnd::Abandoned => "abandoned".to_owned(),
                OutputEnd::Failed(e) => format!("failed: {}", e.code()),
            });
            s.calls.push('c');
        });
    }
}

/// Marker lines written so far.
pub fn markers(path: &Path) -> Vec<String> {
    fake::fixture::read_markers(path)
}

/// Waits for a marker line that `matches`; returns it.
pub fn wait_marker(
    path: &Path,
    timeout: Duration,
    matches: impl Fn(&str) -> bool,
) -> Option<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(line) = markers(path).into_iter().find(|l| matches(l)) {
            return Some(line);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The pid in a marker line such as "grandchild 4711".
pub fn marker_pid(line: &str) -> u32 {
    line.rsplit(' ')
        .next()
        .and_then(|p| p.parse().ok())
        .expect("a pid in the marker")
}

pub fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn size(cols: u16, rows: u16) -> PtySize {
    PtySize::new(cols, rows, 0, 0).expect("a valid size")
}

pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

impl Env {
    pub fn fake_handle(&self) -> Option<&FakeHandle> {
        match &self.side {
            Side::Fake(handle) => Some(handle),
            Side::Native(_) => None,
        }
    }

    pub fn is_fake(&self) -> bool {
        self.fake_handle().is_some()
    }

    pub fn marker(&self, label: &str) -> PathBuf {
        self.dir.join(format!("{label}.marker"))
    }

    /// A launch of the fixture with `args`, in the scratch directory, with the test's PATH.
    pub fn spec(&self, args: &[&str]) -> LaunchSpec {
        let mut env = Environment::new();
        if let Some(path) = std::env::var_os("PATH") {
            env.set("PATH", path);
        }
        LaunchSpec {
            program: self.fixture.clone(),
            args: args.iter().map(Into::into).collect(),
            cwd: self.dir.clone(),
            env,
            tag: format!("{}:1", self.name),
            sandbox: None,
        }
    }

    pub fn spawn_pty(&self, args: &[&str]) -> (PtyChild, Arc<Collect>) {
        self.spawn_pty_sized(args, size(80, 24))
    }

    pub fn spawn_pty_sized(&self, args: &[&str], size: PtySize) -> (PtyChild, Arc<Collect>) {
        let sink = Arc::new(Collect::default());
        let child = self
            .platform
            .pty
            .spawn(&self.spec(args), size, sink.clone())
            .expect("PTY spawn");
        (child, sink)
    }

    pub fn spawn_piped(&self, args: &[&str], stdio: PipedStdio) -> PipedChild {
        self.platform
            .processes
            .spawn_piped(&self.spec(args), stdio)
            .expect("piped spawn")
    }

    /// The containment kinds this side may report for a new tree.
    pub fn containment_ok(&self, containment: &Containment) -> bool {
        match (&self.side, containment) {
            (Side::Fake(_), Containment::Job) => self.windows,
            (Side::Fake(_), _) => !self.windows,
            (Side::Native(_), Containment::Job) => cfg!(windows),
            (Side::Native(_), Containment::Cgroup { .. }) => cfg!(target_os = "linux"),
            (Side::Native(_), Containment::Session { .. }) => cfg!(unix),
        }
    }

    /// Another platform instance on the same machine: what a restarted core would see.
    pub fn restart(&self) -> Platform {
        match &self.side {
            Side::Fake(handle) => handle.another_instance(),
            Side::Native(config) => {
                build_native(config.clone(), self.native_home.as_deref()).expect("native platform")
            }
        }
    }

    /// A platform whose test root is `root`, for path-length checks.
    pub fn platform_at(&self, root: &Path) -> Result<Platform, PlatformError> {
        match &self.side {
            Side::Fake(_) => {
                let mut config = FakeConfig::new(root);
                config.containment = if self.windows {
                    FakeContainment::Job
                } else {
                    FakeContainment::Cgroup
                };
                fake::platform(config).map(|(platform, _)| platform)
            }
            Side::Native(config) => {
                let paths_override = match (&config.paths_override, &config.instance_suffix) {
                    (Some(_), Some(suffix)) => Some(fake::test_paths(root, suffix)?),
                    _ => None,
                };
                let config = PlatformConfig {
                    root_override: Some(root.to_path_buf()),
                    paths_override,
                    ..config.clone()
                };
                build_native(config, self.native_home.as_deref())
            }
        }
    }

    /// Fakes only: a new process takes `pid`.
    pub fn reuse_pid(&self, pid: u32) -> Option<ProcessIdentity> {
        self.fake_handle().and_then(|h| h.reuse_pid(pid))
    }

    /// Fakes only: a server of another OS user takes this platform's endpoint until the value is
    /// dropped. None when this side cannot do it (a second account, 9.3).
    pub fn serve_as_other_user(&self) -> Option<fake::OtherUserServer> {
        let handle = self.fake_handle()?;
        let address = self.platform.ipc.address().expect("address");
        Some(handle.serve_as_other_user(&address))
    }

    /// Fakes only: a client of another OS user connects. None when this side cannot do it.
    pub fn connect_as_other_user(&self) -> Option<bool> {
        self.fake_handle().map(FakeHandle::connect_as_other_user)
    }

    /// Native Linux reads the kernel's boot id; None elsewhere.
    pub fn os_boot_id(&self) -> Option<String> {
        if self.is_fake() {
            return None;
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .ok()
                .map(|s| s.trim().to_owned())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// Whether `base_environment` runs the user's profiles under `Paths::home()` (native Unix).
    pub fn probes_profiles(&self) -> bool {
        !self.is_fake() && cfg!(unix)
    }

    /// Locks or unlocks the secret store; false when this side cannot.
    pub fn lock_secrets(&self, locked: bool) -> bool {
        match self.fake_handle() {
            Some(handle) => {
                handle.lock_secrets(locked);
                true
            }
            None => false,
        }
    }
}

/// For a failure message: the tree's members as `members` lists them, each with its pid and, on
/// Windows, its image and whether it still runs when described.
pub fn describe_members(tree: &dyn ProcessTree) -> String {
    match tree.members() {
        Ok(members) => {
            let each: Vec<String> = members
                .processes
                .iter()
                .map(|p| describe_pid(p.pid))
                .collect();
            format!(
                "members (complete: {}): [{}]",
                members.complete,
                each.join("; ")
            )
        }
        Err(error) => format!("members could not be read: {error}"),
    }
}

#[cfg(windows)]
fn describe_pid(pid: u32) -> String {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::{GetLastError, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
    };

    // SAFETY: plain arguments; a null handle is the call's failure.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        // SAFETY: no arguments.
        let error = unsafe { GetLastError() };
        return format!("pid {pid}, not opened (error {error})");
    }
    // SAFETY: OpenProcess returned this handle to us.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut buffer = vec![0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: a process handle with limited query access; the buffer holds `len` units.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &mut len,
        )
    };
    let image = if read != 0 {
        String::from_utf16_lossy(&buffer[..len as usize])
    } else {
        "image not read".to_owned()
    };
    // SAFETY: a zero-timeout wait on the handle opened above.
    let state = if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_TIMEOUT {
        "running".to_owned()
    } else {
        let mut code = 0u32;
        // SAFETY: the handle opened above and an output u32.
        if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0 {
            format!("exited with code {code}")
        } else {
            "exited".to_owned()
        }
    };
    format!("pid {pid}, {image}, {state}")
}

#[cfg(not(windows))]
fn describe_pid(pid: u32) -> String {
    format!("pid {pid}")
}

/// A core for the lifetime rows: the fixture in `--core-like` mode natively, another platform
/// instance on the fakes.
pub struct TestCore {
    pub pid: u32,
    kind: CoreKind,
}

enum CoreKind {
    /// Started with `std::process`, not the platform's `ProcessSupervisor`, so the IPC and lifetime
    /// cards need no process card (decision 25).
    Native(Mutex<std::process::Child>),
    Fake,
}

impl Drop for TestCore {
    fn drop(&mut self) {
        if let CoreKind::Native(child) = &self.kind {
            let mut child = child.lock().unwrap_or_else(|p| p.into_inner());
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child_exit(&mut child, Duration::from_secs(2));
            }
        }
    }
}

pub enum CoreStart {
    Serving(TestCore),
    /// A refused second start: exit code and the JSON line on stderr.
    Refused {
        code: u32,
        line: String,
    },
}

impl Env {
    pub fn start_core(&self, ignore_term: bool, bind_after: Option<Duration>) -> CoreStart {
        match &self.side {
            Side::Native(config) => self.start_native_core(config, ignore_term, bind_after),
            Side::Fake(handle) => {
                start_fake_core(handle.another_instance(), ignore_term, bind_after)
            }
        }
    }

    fn start_native_core(
        &self,
        config: &PlatformConfig,
        ignore_term: bool,
        bind_after: Option<Duration>,
    ) -> CoreStart {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let marker = self.marker(&format!("core{n}"));
        let root = config.root_override.clone().expect("a test root");
        let suffix = config.instance_suffix.clone().expect("a test suffix");
        let mut args = vec![
            "--core-like".to_owned(),
            "--marker".to_owned(),
            marker.display().to_string(),
            "--root".to_owned(),
            root.display().to_string(),
            "--suffix".to_owned(),
            suffix,
        ];
        if ignore_term {
            args.push("--ignore-term".to_owned());
        }
        if let Some(after) = bind_after {
            args.push("--bind-after".to_owned());
            args.push(after.as_millis().to_string());
        }
        if config.paths_override.is_some() {
            args.push("--test-paths".to_owned());
        }
        let stderr_path = self.dir.join(format!("core{n}.stderr"));
        let stderr = std::fs::File::create(&stderr_path).expect("capture fixture diagnostics");
        let child = std::process::Command::new(&self.fixture)
            .args(&args)
            // The flags name the instance; nothing inherited may point it elsewhere.
            .env_remove(fake::fixture::TEST_ROOT_ENV)
            .env_remove(fake::fixture::TEST_SUFFIX_ENV)
            .env_remove(fake::fixture::TEST_PATHS_ENV)
            .env_remove(ade_platform::portable::names::TRACE_ENV)
            .current_dir(&self.dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("start the fixture core");
        let core = TestCore {
            pid: child.id(),
            kind: CoreKind::Native(Mutex::new(child)),
        };
        let deadline = Instant::now() + WAIT;
        let ready = wait_marker(&marker, WAIT, |l| {
            l == "locked" || l.starts_with("exit ") || l.starts_with("error ")
        });
        match ready.as_deref() {
            Some("locked") => {
                if bind_after.is_none() {
                    wait_marker(
                        &marker,
                        deadline.saturating_duration_since(Instant::now()),
                        |l| l == "serving",
                    )
                    .expect("the core serves");
                }
                CoreStart::Serving(core)
            }
            _ => {
                use std::io::Read;

                let CoreKind::Native(child) = &core.kind else {
                    unreachable!()
                };
                let status = child_exit(
                    &mut child.lock().unwrap_or_else(|p| p.into_inner()),
                    deadline.saturating_duration_since(Instant::now()),
                );
                // The file never waits for a still-running process to close its stderr.
                let mut line = String::new();
                let _ = std::fs::File::open(&stderr_path)
                    .and_then(|file| file.take(16 * 1024).read_to_string(&mut line));
                let status = status.unwrap_or_else(|| {
                    panic!(
                        "the core did not start or exit within {WAIT:?}: {}",
                        line.trim()
                    )
                });
                let code = status
                    .code()
                    .unwrap_or_else(|| panic!("the core ended by a signal: {status:?}"));
                CoreStart::Refused {
                    // Windows codes are u32; `code()` gives their bits as i32.
                    code: code as u32,
                    line: line.trim().to_owned(),
                }
            }
        }
    }

    pub fn kill_core(&self, core: &TestCore) {
        match (&core.kind, &self.side) {
            (CoreKind::Native(child), _) => {
                child
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .kill()
                    .expect("kill the core");
            }
            (CoreKind::Fake, Side::Fake(handle)) => {
                assert!(handle.crash(core.pid), "the fake core exists");
            }
            (CoreKind::Fake, Side::Native(_)) => unreachable!("a fake core on a native side"),
        }
    }

    pub fn core_exited(&self, core: &TestCore, timeout: Duration) -> bool {
        match (&core.kind, &self.side) {
            (CoreKind::Native(child), _) => child_exit(
                &mut child.lock().unwrap_or_else(|p| p.into_inner()),
                timeout,
            )
            .is_some(),
            (CoreKind::Fake, Side::Fake(handle)) => {
                wait_until(timeout, || handle.identity_of(core.pid).is_none())
            }
            (CoreKind::Fake, Side::Native(_)) => unreachable!("a fake core on a native side"),
        }
    }
}

/// The child's exit status once it has exited, waiting up to `timeout`.
fn child_exit(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => return None,
        }
    }
}

/// A fake core: its own platform instance takes the lock, binds and serves until asked to stop.
fn start_fake_core(
    platform: Platform,
    ignore_term: bool,
    bind_after: Option<Duration>,
) -> CoreStart {
    let pid = platform.processes.current().expect("current").pid;
    let guard = match platform.lifetime.acquire_instance() {
        Ok(guard) => guard,
        Err(PlatformError::AlreadyRunning { pid, endpoint }) => {
            let line = serde_json::json!({
                "error": "already_running",
                "pid": pid,
                "endpoint": endpoint.raw(),
            });
            return CoreStart::Refused {
                code: 3,
                line: line.to_string(),
            };
        }
        Err(other) => panic!("acquire_instance: {other}"),
    };
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Some(after) = bind_after {
            std::thread::sleep(after);
        }
        let listener = platform.ipc.bind(&guard).expect("bind");
        guard
            .set_phase(ade_platform::InstancePhase::Serving)
            .expect("serving");
        let _ = ready_tx.send(());
        let rt = runtime();
        rt.spawn(accept_forever(listener));
        rt.block_on(platform.lifetime.stop_requested());
        if ignore_term {
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let _ = guard.set_phase(ade_platform::InstancePhase::Stopping);
        drop(guard);
    });
    if bind_after.is_none() {
        ready_rx.recv_timeout(WAIT).expect("the fake core serves");
    }
    CoreStart::Serving(TestCore {
        pid,
        kind: CoreKind::Fake,
    })
}

async fn accept_forever(mut listener: Box<dyn IpcListener>) {
    let mut held = Vec::new();
    while let Ok(connection) = listener.accept().await {
        held.push(connection);
    }
}
