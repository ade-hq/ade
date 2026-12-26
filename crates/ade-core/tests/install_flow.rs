//! ADE-90 (accounts.md 2.7): the install flow runs end to end against a local fake script server.
//! No vendor host is contacted: the core fetches from the loopback origin this file serves, and
//! the "vendor script" runs as a fake program of the fake platform. A test build only; the entry
//! point that names an origin does not exist in a release build.
#![cfg(feature = "test-loopback")]

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_core::supervisor::{StartError, run_with_install_origin};
use ade_platform::{
    BaseEnvironment, CoreLifetime, Environment, HostOs, IpcStream, Platform, PlatformError,
    ShellInfo, Shells, UserId,
    fake::{FakeConfig, FakeHandle, ProcCtx, platform, set_unix_mode},
    host_os,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

const IO_BOUND: Duration = Duration::from_secs(5);
const INSTALL_BOUND: Duration = Duration::from_secs(20);
const REMOVED: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "QWEN_HOME",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    // Claude's script runs as root only with this set; the core never passes it on.
    "CLAUDE_INSTALL_ALLOW_SUDO",
];

/// The install is offered on Linux only for now (accounts.md 2.7); on another OS these tests
/// check that it is not offered and stop there.
fn linux() -> bool {
    host_os() == HostOs::Linux
}

// The vendor script's own text: the fake program reads it and acts on the marker.
const GOOD: &str = "#!/bin/sh\n# fake vendor script: OK\n";
const FAILING: &str = "#!/bin/sh\n# fake vendor script: FAIL\n";
const SILENT: &str = "#!/bin/sh\n# fake vendor script: NOOP\n";
const SLOW: &str = "#!/bin/sh\n# fake vendor script: HOLD OK\n";

type Answer = (u16, Vec<u8>);

/// One answer for every path unless a route names the path, and the paths asked. A 3xx answer's
/// body is its `Location`.
struct Server {
    origin: String,
    answer: Arc<Mutex<Answer>>,
    routes: Arc<Mutex<HashMap<String, Answer>>>,
    asked: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let answer = Arc::new(Mutex::new((200, GOOD.as_bytes().to_vec())));
        let routes = Arc::new(Mutex::new(HashMap::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (answer, routes, asked, stop) =
                (answer.clone(), routes.clone(), asked.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &answer, &routes, &asked),
                        Err(_) => thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };
        Self {
            origin,
            answer,
            routes,
            asked,
            stop,
            thread: Some(thread),
        }
    }

    fn answer(&self, status: u16, body: &str) {
        *self.answer.lock().unwrap() = (status, body.as_bytes().to_vec());
    }

    fn route(&self, path: &str, status: u16, body: &str) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_owned(), (status, body.as_bytes().to_vec()));
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    answer: &Arc<Mutex<Answer>>,
    routes: &Arc<Mutex<HashMap<String, Answer>>>,
    asked: &Arc<Mutex<Vec<String>>>,
) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(IO_BOUND)).unwrap();
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut words = head.split_whitespace();
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    asked.lock().unwrap().push(format!("{method} {path}"));
    let routed = routes.lock().unwrap().get(path).cloned();
    let (status, body) = routed.unwrap_or_else(|| answer.lock().unwrap().clone());
    if (300..400).contains(&status) {
        let location = String::from_utf8_lossy(&body).into_owned();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    }
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}

struct FixtureShells {
    delegate: Arc<dyn Shells>,
    environment: Environment,
}

impl Shells for FixtureShells {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.delegate.base_environment(refresh)?;
        base.env = self.environment.clone();
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.delegate.resolve_program(name, env)
    }

    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.delegate.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.delegate.available()
    }
}

/// What the fake vendor script saw when the core started it.
#[derive(Clone)]
struct Run {
    args: Vec<String>,
    env: Vec<String>,
    script: String,
}

/// The core and the client end of its local endpoint, as `service_helpers::Core` does for the
/// other service tests, with the origin of the fake server.
struct Core {
    client: Platform,
    runtime: Runtime,
    task: Option<JoinHandle<Result<(), StartError>>>,
}

impl Core {
    fn start(platform: Platform, client: Platform, origin: String) -> Self {
        let task = thread::Builder::new()
            .name("install-test-core".into())
            .spawn(move || run_with_install_origin(platform, origin))
            .unwrap();
        Self {
            client,
            runtime: Builder::new_current_thread().enable_all().build().unwrap(),
            task: Some(task),
        }
    }

    fn connect(&self) -> Box<dyn IpcStream> {
        self.runtime
            .block_on(self.client.ipc.connect(IO_BOUND))
            .expect("platform IPC connected")
            .stream
    }

    fn write(&self, stream: &mut dyn IpcStream, message: &Value) {
        self.runtime.block_on(async {
            let body = serde_json::to_vec(message).unwrap();
            let sent = async {
                stream
                    .write_u32((body.len() + 1).try_into().unwrap())
                    .await?;
                stream.write_u8(0).await?;
                stream.write_all(&body).await
            };
            timeout(IO_BOUND, sent)
                .await
                .expect("bounded local I/O")
                .expect("local I/O");
        });
    }

    fn read(&self, stream: &mut dyn IpcStream) -> Value {
        self.runtime.block_on(async {
            let received = async {
                let length = stream.read_u32().await?;
                assert!((1..=4_194_305).contains(&length));
                assert_eq!(stream.read_u8().await?, 0);
                let mut body = vec![0; length as usize - 1];
                stream.read_exact(&mut body).await?;
                std::io::Result::Ok(serde_json::from_slice::<Value>(&body).unwrap())
            };
            timeout(IO_BOUND, received)
                .await
                .expect("bounded local I/O")
                .expect("local I/O")
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished() {
                let lifetime: Arc<dyn CoreLifetime> = self.client.lifetime.clone();
                let _ = lifetime.stop(IO_BOUND);
            }
            if task.is_finished() {
                let _ = task.join();
            }
        }
    }
}

struct Fixture {
    core: Core,
    control: Box<dyn IpcStream>,
    next: u32,
    events: Vec<Value>,
    home: PathBuf,
    cache: PathBuf,
    logs: PathBuf,
    server: Server,
    runs: Arc<Mutex<Vec<Run>>>,
    release: Arc<AtomicBool>,
    _machine: FakeHandle,
    _root: tempfile::TempDir,
}

fn exe(name: &str) -> String {
    if host_os() == HostOs::Windows {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

impl Fixture {
    fn new() -> Self {
        Self::start(false)
    }

    /// `claude_on_path`: the client is already installed, where PATH shows it.
    fn start(claude_on_path: bool) -> Self {
        Self::start_as(claude_on_path, false)
    }

    /// The core runs as root.
    fn elevated() -> Self {
        Self::start_as(false, true)
    }

    fn start_as(claude_on_path: bool, elevated: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let home = platform.paths.home().to_owned();
        let cache = platform.paths.dirs().cache.clone();
        let logs = platform.paths.dirs().logs.clone();
        fs::create_dir_all(&home).unwrap();
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let runs = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(AtomicBool::new(true));
        let installed = home.join(".local").join("bin").join(exe("claude"));
        // The vendor's script: whichever shell the core picks for this OS runs the same program.
        let vendor = {
            let (runs, release, installed) = (runs.clone(), release.clone(), installed.clone());
            Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
                let script = fs::read_to_string(args.last().unwrap()).unwrap_or_default();
                runs.lock().unwrap().push(Run {
                    args,
                    env: ctx
                        .environment()
                        .names()
                        .map(|name| name.to_string_lossy().into_owned())
                        .collect(),
                    script: script.clone(),
                });
                if script.contains("FAIL") {
                    let _ = ctx.write_out(b"oops: no space left\n");
                    ctx.exit(3);
                    return;
                }
                if script.contains("NOOP") {
                    let _ = ctx.write_out(b"nothing to do\n");
                    return;
                }
                let _ = ctx.write_out(b"Downloading the fake client\n");
                if script.contains("HOLD") {
                    while !release.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(10));
                    }
                }
                fs::create_dir_all(installed.parent().unwrap()).unwrap();
                fs::write(&installed, b"").unwrap();
                set_unix_mode(&installed, 0o755);
                let _ = ctx.write_out(b"Installed the fake client\n");
            })
        };
        for shell in ["bash", "sh", "powershell"] {
            fs::write(bin.join(shell), b"").unwrap();
            machine.register_program(bin.join(shell), vendor.clone());
        }
        // The program the script "installs", answering `--version` once the file exists.
        let client = Arc::new(|ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                let _ = ctx.write_out(b"2.1.345 (Claude Code)\n");
            }
        });
        machine.register_program(&installed, client.clone());
        if claude_on_path {
            fs::write(bin.join("claude"), b"").unwrap();
            machine.register_program(bin.join("claude"), client);
        }
        let mut environment = Environment::new();
        environment.set("HOME", home.as_os_str());
        environment.set("PATH", bin.as_os_str());
        environment.set("ADE_TEST_KEEP", "1");
        environment.set("SHELL", "/bin/bash");
        for name in REMOVED {
            environment.set(name, "synthetic-value");
        }
        if elevated {
            machine.set_user(UserId::Uid(0));
        }
        let client_side = machine.another_instance();
        let mut core_side = platform;
        core_side.shells = Arc::new(FixtureShells {
            delegate: core_side.shells.clone(),
            environment,
        });
        let server = Server::start();
        let core = Core::start(core_side, client_side, server.origin.clone());
        let mut control = core.connect();
        core.write(
            &mut *control,
            &json!({
                "t": "hello",
                "protocol": {"versions": [1]},
                "client": {"name": "install-test", "version": "1"},
                "features": ["accounts"]
            }),
        );
        let welcome = core.read(&mut *control);
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        let mut fixture = Self {
            core,
            control,
            next: 0,
            events: Vec::new(),
            home,
            cache,
            logs,
            server,
            runs,
            release,
            _machine: machine,
            _root: root,
        };
        let deadline = Instant::now() + IO_BOUND;
        loop {
            let status = fixture.call("core.status", json!({}), None);
            match status["result"]["core"]["state"].as_str() {
                Some("ready" | "degraded") => break,
                _ if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => panic!("the core did not start: {status}"),
            }
        }
        let subscribed = fixture.call(
            "events.subscribe",
            json!({"topics": ["accounts"], "snapshot": true}),
            None,
        );
        assert_eq!(subscribed["ok"], true, "{subscribed}");
        fixture
    }

    /// One request; events that arrive before its answer are kept in `events`.
    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        self.next += 1;
        let id = self.next;
        let mut request = json!({"t": "req", "id": id, "op": op, "args": args});
        if let Some(op_id) = op_id {
            request["op_id"] = json!(op_id);
        }
        self.core.write(&mut *self.control, &request);
        loop {
            let frame = self.core.read(&mut *self.control);
            match frame["t"].as_str() {
                Some("res") => {
                    assert_eq!(frame["id"], id, "{frame}");
                    return frame;
                }
                Some("evt") => self.events.push(frame),
                other => panic!("unexpected frame {other:?}: {frame}"),
            }
        }
    }

    fn install(&mut self, client: &str) -> Value {
        self.call(
            "account.install",
            json!({"client": client}),
            Some(Uuid::now_v7()),
        )
    }

    fn latest(&mut self, client: &str) -> Value {
        self.call("account.install.get", json!({"client": client}), None)
    }

    /// Polls `account.install.get` until the install is in one of `states`.
    fn wait_for(&mut self, client: &str, states: &[&str]) -> Value {
        let deadline = Instant::now() + INSTALL_BOUND;
        loop {
            let frame = self.latest(client);
            assert_eq!(frame["ok"], true, "{frame}");
            let install = frame["result"]["install"].clone();
            if states.contains(&install["state"].as_str().unwrap()) {
                return install;
            }
            assert!(
                Instant::now() < deadline,
                "install did not finish: {install}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn detected(&mut self, client: &str) -> Value {
        let frame = self.call("account.detect", json!({}), None);
        assert_eq!(frame["ok"], true, "{frame}");
        frame["result"]["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|info| info["client"] == client)
            .unwrap()
            .clone()
    }

    /// The states the core published for one client's install, in order.
    fn published(&self) -> Vec<String> {
        self.events
            .iter()
            .filter(|event| event["name"] == "account.install.updated")
            .map(|event| {
                event["data"]["install"]["state"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    fn runs(&self) -> Vec<Run> {
        self.runs.lock().unwrap().clone()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn left_behind(cache: &Path) -> Vec<PathBuf> {
    fs::read_dir(cache.join("install"))
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

#[test]
fn the_missing_client_gets_a_plan_the_installed_one_does_not() {
    let mut fx = Fixture::new();
    let missing = fx.detected("claude_code");
    assert_eq!(missing["installed"], false);
    if !linux() {
        // No offer where the platform layer cannot run an installer yet (B2).
        assert!(missing.get("install").is_none(), "{missing}");
        let refused = fx.install("claude_code");
        assert_eq!(refused["error"]["code"], "unsupported", "{refused}");
        assert!(fx.server.asked().is_empty() && fx.runs().is_empty());
        return;
    }
    let plan = &missing["install"];
    // Claude's script is passed on to the vendor's own download host, which the plan names.
    assert_eq!(plan["other_hosts"], json!(["downloads.claude.ai"]));
    assert_eq!(plan["profile_files"], json!([]));
    assert_eq!(
        plan["source_host"],
        plan["script_url"]
            .as_str()
            .unwrap()
            .split('/')
            .nth(2)
            .unwrap()
    );
    assert_eq!(plan["profile_edit"], "none");
    assert!(plan["command"].as_str().unwrap().contains("<script>"));
    assert!(
        plan["script_url"]
            .as_str()
            .unwrap()
            .starts_with("https://claude.ai/install.")
    );
    // A file in the vendor's folder with no execute bit is not a client: left as it was.
    if host_os() != HostOs::Windows {
        let stub = fx.home.join(".local").join("bin").join("claude");
        fs::create_dir_all(stub.parent().unwrap()).unwrap();
        fs::write(&stub, b"").unwrap();
        set_unix_mode(&stub, 0o644);
        assert_eq!(fx.detected("claude_code")["installed"], false);
        fs::remove_file(&stub).unwrap();
    }
    // Detection reads the plan only: nothing was fetched or run.
    assert!(fx.server.asked().is_empty() && fx.runs().is_empty());
    assert_eq!(fx.latest("claude_code")["error"]["code"], "not_found");

    let mut installed = Fixture::start(true);
    let found = installed.detected("claude_code");
    assert_eq!(found["installed"], true);
    assert!(found.get("install").is_none(), "{found}");
    let refused = installed.install("claude_code");
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "conflict");
    assert_eq!(refused["error"]["details"]["state"], "client_installed");
    assert!(installed.server.asked().is_empty() && installed.runs().is_empty());
}

#[test]
fn the_vendor_script_runs_unchanged_and_the_client_is_found_afterwards() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    let op_id = Uuid::now_v7();
    let admitted = fx.call(
        "account.install",
        json!({"client": "claude_code"}),
        Some(op_id),
    );
    assert_eq!(admitted["ok"], true, "{admitted}");
    let started = &admitted["result"]["install"];
    assert_eq!(started["state"], "downloading");
    assert_eq!(started["client"], "claude_code");

    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(done["install_id"], started["install_id"]);
    assert_eq!(done["exit_code"], 0);
    assert_eq!(done["failure"], Value::Null);
    assert_eq!(done["version"], "2.1.345");
    let program = done["program"].as_str().unwrap();
    assert!(
        Path::new(program).ends_with(Path::new(".local").join("bin").join(exe("claude"))),
        "{program}"
    );
    assert_eq!(
        done["output"],
        "Downloading the fake client\nInstalled the fake client\n"
    );
    assert_eq!(done["output_truncated"], false);

    // The script was fetched once, from the path the vendor's own URL has, and run once.
    let asked = fx.server.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    let path = if host_os() == HostOs::Windows {
        "/install.ps1"
    } else {
        "/install.sh"
    };
    assert_eq!(asked[0], format!("GET {path}"));
    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    // Unchanged: the file the shell was given holds exactly what the server sent.
    assert_eq!(run.script, GOOD);
    let given = Path::new(run.args.last().unwrap());
    assert!(given.starts_with(fx.cache.join("install")), "{given:?}");
    if host_os() == HostOs::Windows {
        assert_eq!(
            run.args[..4],
            ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]
        );
    } else {
        assert_eq!(run.args.len(), 1, "no flag and no pipe: {:?}", run.args);
    }
    // The base environment, minus the homes and the keys.
    assert!(run.env.iter().any(|name| name == "ADE_TEST_KEEP"));
    assert!(run.env.iter().any(|name| name == "PATH"));
    for name in REMOVED {
        assert!(
            !run.env.iter().any(|set| set.eq_ignore_ascii_case(name)),
            "{name} reached the installer"
        );
    }
    // The script and its folder are gone; its hash is in the log, its text is not.
    assert!(!given.exists());
    assert!(
        left_behind(&fx.cache).is_empty(),
        "{:?}",
        left_behind(&fx.cache)
    );
    let log = fs::read_to_string(fx.logs.join("install.log")).unwrap();
    let digest = hex(&Sha256::digest(GOOD.as_bytes()));
    assert_eq!(done["script_sha256"], digest.as_str());
    assert!(log.contains(&digest) && log.contains(done["install_id"].as_str().unwrap()));
    assert!(!log.contains("fake vendor script"));

    // The core published each step, in order, and detection now finds the client.
    let deadline = Instant::now() + IO_BOUND;
    while !fx.published().contains(&"succeeded".to_owned()) {
        assert!(
            Instant::now() < deadline,
            "no succeeded event: {:?}",
            fx.published()
        );
        fx.latest("claude_code");
    }
    let mut order = fx.published();
    order.dedup();
    assert_eq!(order, ["downloading", "running", "detecting", "succeeded"]);
    let found = fx.detected("claude_code");
    assert_eq!(found["installed"], true);
    assert!(found.get("install").is_none());
    assert!(found["program"].as_str().unwrap().ends_with(&exe("claude")));
    assert!(fx.home.join(".local").exists());

    // The same op_id gives the recorded answer and starts nothing.
    let replayed = fx.call(
        "account.install",
        json!({"client": "claude_code"}),
        Some(op_id),
    );
    assert_eq!(replayed["result"], admitted["result"]);
    assert_eq!(fx.server.asked().len(), 1);
    // And a client that is found cannot be installed again.
    let again = fx.install("claude_code");
    assert_eq!(again["error"]["details"]["state"], "client_installed");
}

#[test]
fn a_failing_script_shows_its_exit_code_and_output_and_can_be_run_again() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    fx.server.answer(200, FAILING);
    assert_eq!(fx.install("claude_code")["ok"], true);
    let failed = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"], "exit_nonzero");
    assert_eq!(failed["exit_code"], 3);
    assert_eq!(failed["output"], "oops: no space left\n");
    assert_eq!(failed["program"], Value::Null);
    assert!(failed["finished_at"].is_string());
    assert_eq!(fx.detected("claude_code")["installed"], false);
    assert!(left_behind(&fx.cache).is_empty());

    // A failed install does not block the next one.
    fx.server.answer(200, GOOD);
    assert_eq!(fx.install("claude_code")["ok"], true);
    let second = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(second["state"], "succeeded", "{second}");
    assert_ne!(second["install_id"], failed["install_id"]);
}

#[test]
fn a_script_that_exits_cleanly_but_installs_nothing_is_not_called_installed() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    fx.server.answer(200, SILENT);
    assert_eq!(fx.install("claude_code")["ok"], true);
    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["failure"], "not_found_after");
    assert_eq!(done["exit_code"], 0);
    assert_eq!(done["output"], "nothing to do\n");
    assert_eq!(fx.detected("claude_code")["installed"], false);
}

#[test]
fn a_download_that_fails_runs_nothing() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    fx.server.answer(404, "no such script");
    assert_eq!(fx.install("claude_code")["ok"], true);
    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["failure"], "download_failed");
    assert_eq!(done["failure_detail"], "HTTP 404");
    assert_eq!(done["script_sha256"], Value::Null);
    assert_eq!(done["output"], "");
    assert!(fx.runs().is_empty());
    assert!(!fx.logs.join("install.log").exists());
    assert!(left_behind(&fx.cache).is_empty());
}

#[test]
fn a_second_install_of_the_same_client_is_refused_while_one_runs() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    fx.server.answer(200, SLOW);
    fx.release.store(false, Ordering::SeqCst);
    let first = fx.install("claude_code");
    assert_eq!(first["ok"], true, "{first}");
    let running = fx.wait_for("claude_code", &["running"]);
    // The vendor's output shows while it still runs.
    let deadline = Instant::now() + IO_BOUND;
    let shown = loop {
        let install = fx.wait_for("claude_code", &["running"]);
        if install["output"] == "Downloading the fake client\n" {
            break install;
        }
        assert!(
            Instant::now() < deadline,
            "no output while running: {install}"
        );
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(shown["install_id"], running["install_id"]);
    assert_eq!(shown["exit_code"], Value::Null);

    let refused = fx.install("claude_code");
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "conflict");
    assert_eq!(refused["error"]["details"]["state"], "install_running");
    assert_eq!(
        refused["error"]["details"]["install_id"],
        running["install_id"]
    );
    assert_eq!(fx.server.asked().len(), 1);

    fx.release.store(true, Ordering::SeqCst);
    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(
        done["output"],
        "Downloading the fake client\nInstalled the fake client\n"
    );
}

#[test]
fn a_redirect_off_the_vendors_hosts_is_refused_and_nothing_runs() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    // `localhost` reaches the same fake server, but it is not the host the recipe allows.
    let port = fx.server.origin.rsplit(':').next().unwrap().to_owned();
    fx.server.route(
        "/install.sh",
        302,
        &format!("http://localhost:{port}/other.sh"),
    );
    assert_eq!(fx.install("claude_code")["ok"], true);
    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["failure"], "download_failed");
    assert_eq!(done["failure_detail"], "refused a redirect");
    assert_eq!(done["script_sha256"], Value::Null);
    // The refused hop was never fetched, and no script was saved or run.
    assert_eq!(fx.server.asked(), ["GET /install.sh"]);
    assert!(fx.runs().is_empty());
    assert!(!fx.logs.join("install.log").exists());
    assert!(left_behind(&fx.cache).is_empty());
}

#[test]
fn a_redirect_inside_the_vendors_host_is_followed() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::new();
    fx.server.route("/install.sh", 302, "/moved/install.sh");
    fx.server.route("/moved/install.sh", 200, GOOD);
    assert_eq!(fx.install("claude_code")["ok"], true);
    let done = fx.wait_for("claude_code", &["succeeded", "failed"]);
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(
        fx.server.asked(),
        ["GET /install.sh", "GET /moved/install.sh"]
    );
    assert_eq!(fx.runs()[0].script, GOOD);
}

#[test]
fn a_core_running_as_root_refuses_to_install() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let mut fx = Fixture::elevated();
    let refused = fx.install("claude_code");
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "conflict");
    assert_eq!(refused["error"]["details"]["state"], "install_elevated");
    // Nothing was fetched or run, and no install is on record.
    assert!(fx.server.asked().is_empty() && fx.runs().is_empty());
    assert_eq!(fx.latest("claude_code")["error"]["code"], "not_found");
}
