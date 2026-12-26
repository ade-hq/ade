//! The product's own way on Windows: the core, its pipe, a terminal in the default shell, and a
//! client npm installed. The app's window cannot start the core there yet, so the test does.

use std::ffi::OsString;

use ade_platform::{
    Autostart, BoxFuture, CoreLifetime, CoreStatus, HostOs, IfCoreRunning, Installed,
    InstanceGuard, InstanceRecord, StartWait, Started, StopCause, Stopped, host_os,
};
use tokio::sync::Notify;

use super::*;
use crate::homes::codex_process::{self, ProcProcs, Procs, Recorded};

/// A cold runner needs several seconds for its first PowerShell.
const WAIT: Duration = Duration::from_secs(60);
/// The variable that keeps `clients::start::tests::stand_in` running while its file exists.
const RUNNING: &str = "ADE_TEST_START_RUNNING";

/// The platform's lifetime with a stop the test can ask for: Windows has no stop request yet.
struct Stoppable {
    native: Arc<dyn CoreLifetime>,
    asked: Notify,
}

impl CoreLifetime for Stoppable {
    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(async {
            self.asked.notified().await;
            StopCause::StopRequest
        })
    }

    fn stop(&self, _: Duration) -> Result<Stopped, PlatformError> {
        self.asked.notify_one();
        Ok(Stopped::Graceful)
    }

    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        self.native.acquire_instance()
    }

    fn notify_ready(&self) -> Result<(), PlatformError> {
        self.native.notify_ready()
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        self.native.notify_stopping()
    }

    fn install(&self, core: &Path) -> Result<Installed, PlatformError> {
        self.native.install(core)
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        self.native.uninstall()
    }

    fn start(&self, wait: StartWait) -> Result<Started, PlatformError> {
        self.native.start(wait)
    }

    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        self.native.running()
    }

    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError> {
        self.native.stop_and_hold(budget)
    }

    fn status(&self) -> Result<CoreStatus, PlatformError> {
        self.native.status()
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        self.native.autostart()
    }

    fn set_autostart(&self, on: bool, running: IfCoreRunning) -> Result<Autostart, PlatformError> {
        self.native.set_autostart(on, running)
    }
}

/// The platform's shells on a machine where npm's folder is on the user's PATH.
struct WithNpm {
    native: Arc<dyn Shells>,
    npm: PathBuf,
    local: PathBuf,
    running: PathBuf,
}

impl Shells for WithNpm {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.native.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.native.available()
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.native.base_environment(refresh)?;
        let user = base.env.get(OsStr::new("PATH")).unwrap().to_owned();
        // The machine's Node can be on this process's PATH alone.
        let own = std::env::var_os("PATH").unwrap();
        let dirs = std::iter::once(self.npm.clone())
            .chain(std::env::split_paths(&user))
            .chain(std::env::split_paths(&own));
        base.env.set("PATH", std::env::join_paths(dirs).unwrap());
        // No client of the machine itself.
        base.env.set("LOCALAPPDATA", &self.local);
        base.env.set(RUNNING, &self.running);
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.native.resolve_program(name, env)
    }

    fn find_programs(&self, name: &OsStr, env: &Environment) -> Vec<PathBuf> {
        self.native.find_programs(name, env)
    }
}

/// What `npm install --global @openai/codex` leaves in `npm`: the command file, which ends with 9 so
/// that a start through it shows, the script, and a copy of this test program as the native client.
fn install_codex(npm: &Path) -> PathBuf {
    let package = npm.join("node_modules").join("@openai").join("codex");
    let (platform, triple) = codex_process::platform_package().unwrap();
    let mut native = package.join("node_modules");
    native.extend(platform.split('/'));
    native.extend(["vendor", triple, "bin", "codex.exe"]);
    fs::create_dir_all(native.parent().unwrap()).unwrap();
    fs::copy(std::env::current_exe().unwrap(), &native).unwrap();
    fs::create_dir(package.join("bin")).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name": "@openai/codex", "bin": {"codex": "bin/codex.js"}}"#,
    )
    .unwrap();
    fs::write(
        package.join("bin").join("codex.js"),
        format!(
            r#"#!/usr/bin/env node
if (process.argv[2] === "--version") {{
  console.log("codex-cli 0.179.0");
}} else {{
  require("node:child_process")
    .spawn({}, ["--exact", "clients::start::tests::stand_in"], {{ stdio: "inherit" }})
    .on("exit", (code) => process.exit(code ?? 1));
}}
"#,
            json!(native)
        ),
    )
    .unwrap();
    let launcher = npm.join("codex.cmd");
    fs::write(&launcher, "@echo off\r\nexit /b 9\r\n").unwrap();
    launcher
}

fn next(core: &Core, socket: &mut dyn IpcStream) -> Frame {
    core.runtime
        .block_on(async { tokio::time::timeout(WAIT, frame(socket)).await })
        .expect("a frame in time")
        .expect("the core's pipe")
}

fn reply(
    core: &Core,
    socket: &mut dyn IpcStream,
    message: Value,
    mut accept: impl FnMut(Frame),
) -> Value {
    core.write(socket, &message);
    loop {
        match next(core, socket) {
            Frame::Text(text) if text["t"] == "res" => {
                assert_eq!(text["id"], message["id"], "{text}");
                assert_eq!(text["ok"], true, "{text}");
                return text["result"].clone();
            }
            packet => accept(packet),
        }
    }
}

fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn close(core: &Core, socket: &mut dyn IpcStream, id: u32, terminal: &Value) {
    let message = mutation(
        id,
        "terminal.close",
        json!({"terminal_id": terminal["id"], "expect_generation": 1, "grace_ms": 250}),
    );
    let closed = reply(core, socket, message, |_| {});
    assert_eq!(closed["terminal"]["state"], "closed", "{closed}");
}

#[test]
fn a_shell_and_a_client_npm_installed_run_in_the_cores_terminals_on_windows() {
    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    // A user's own folder can have a space and Cyrillic letters.
    let root = scratch.path().join("Мои программы");
    let (npm, local, running) = (root.join("npm"), root.join("local"), root.join("running"));
    fs::create_dir_all(&npm).unwrap();
    fs::create_dir(&local).unwrap();
    fs::write(&running, "").unwrap();
    let launcher = install_codex(&npm);

    let config = PlatformConfig {
        root_override: Some(root.join("ade")),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].into()),
        ..PlatformConfig::default()
    };
    let mut platform = ade_platform::native(config.clone()).unwrap();
    fs::create_dir_all(platform.paths.home()).unwrap();
    fs::create_dir_all(platform.paths.projects_root_default()).unwrap();
    let default = platform.shells.default_shell().unwrap().program;
    platform.lifetime = Arc::new(Stoppable {
        native: platform.lifetime,
        asked: Notify::new(),
    });
    platform.shells = Arc::new(WithNpm {
        native: platform.shells,
        npm,
        local,
        running,
    });
    let mut client = ade_platform::native(config).unwrap();
    client.lifetime = platform.lifetime.clone();
    client.ipc = platform.ipc.clone();

    let mut core = Core::start(platform, client);
    let mut socket = core.connect();
    let mut hello = service_helpers::hello();
    hello["features"] = json!(["accounts"]);
    core.write(&mut *socket, &hello);
    assert_eq!(core.read(&mut *socket)["t"], "welcome");
    let mut status = Value::Null;
    eventually("the core did not finish its start", || {
        status = reply(
            &core,
            &mut *socket,
            request(1, "core.status", json!({})),
            |_| {},
        );
        status["core"]["state"] != "starting"
    });
    assert_eq!(status["core"]["state"], "ready", "{status}");
    assert_eq!(status["environment"]["source"], "user_profile_block");
    assert_eq!(status["environment"]["warning"], Value::Null);
    assert_eq!(status["git"]["available"], true, "{status}");

    // A terminal without a program gets the default shell.
    let message = mutation(
        2,
        "terminal.create",
        json!({"cwd": {"kind": "path", "path": root}}),
    );
    let shell = reply(&core, &mut *socket, message, |_| {})["terminal"].clone();
    assert_eq!(shell["state"], "running", "{shell}");
    assert_eq!(shell["shell"]["program"], json!(default));
    let (stream, snap, seq, _) = attach(&core, &mut *socket, 3, &shell["id"], CREDIT);
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: Vec::new(),
    };
    // The echo of the line cannot hold the marker: PowerShell puts it together.
    write(
        &core,
        &mut *socket,
        4,
        stream,
        "Write-Output ('ade-' + $env:TERM_PROGRAM + '-marker')\r",
        |packet| transcript.accept(packet),
    );
    let deadline = Instant::now() + WAIT;
    while !String::from_utf8_lossy(&transcript.bytes).contains("ade-ADE-marker") {
        assert!(Instant::now() < deadline, "no output of the default shell");
        ack(
            &core,
            &mut *socket,
            transcript.stream,
            transcript.snap,
            transcript.seq,
        );
        transcript.accept(next(&core, &mut *socket));
    }
    close(&core, &mut *socket, 5, &shell);
    let pid = shell["process"]["pid"].as_u64().unwrap() as u32;
    eventually("the shell still runs after its terminal closed", || {
        codex_process::start_time(pid).is_none()
    });

    let mut detect = || {
        let message = request(6, "account.detect", json!({}));
        let detected = reply(&core, &mut *socket, message, |_| {});
        detected["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|info| info["client"] == "codex")
            .unwrap()
            .clone()
    };
    let mut codex = detect();
    assert_eq!(codex["installed"], true, "{codex}");
    assert_eq!(codex["program"], json!(launcher));
    // The core reads the version in the background, so the first answer can lack it.
    eventually("the client's version was not read", || {
        if codex["version"].is_null() {
            codex = detect();
        }
        !codex["version"].is_null()
    });
    assert_eq!(codex["version"], "0.179.0");

    let message = mutation(
        7,
        "terminal.create",
        json!({
            "cwd": {"kind": "path", "path": root},
            // What `cmd.exe` would refuse or expand.
            "shell": {"program": "codex", "args": ["notify=[\"a b\"]", "%PATH%"]}
        }),
    );
    let terminal = reply(&core, &mut *socket, message, |_| {})["terminal"].clone();
    assert_eq!(terminal["state"], "running", "{terminal}");
    assert_eq!(terminal["shell"]["program"], json!(launcher));
    let pid = terminal["process"]["pid"].as_u64().unwrap() as u32;
    let node = ade_platform::process_program(pid).unwrap();
    assert_eq!(
        node.file_name().map(OsStr::to_ascii_lowercase),
        Some(OsString::from("node.exe"))
    );
    let mut native = None;
    eventually("the stand-in was not recognised as Codex", || {
        if let Recorded::Native(stamp) = codex_process::record_at_launch(pid, &launcher) {
            native = Some(stamp);
        }
        native.is_some()
    });
    let native = native.unwrap();
    assert!(ProcProcs.runs(native));
    close(&core, &mut *socket, 8, &terminal);
    eventually("the client still runs after its terminal closed", || {
        !ProcProcs.runs(native)
    });
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}
