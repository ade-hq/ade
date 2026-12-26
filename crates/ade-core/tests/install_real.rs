//! ADE-90 (accounts.md 2.7): the install flow through the real core and the real process path.
//!
//! The core here is the `ade-core` binary on the real Linux platform layer, with its own home,
//! cache and logs under a scratch folder. The "vendor" is a loopback server that serves a harmless
//! shell script; no vendor host is contacted. The script is fetched over HTTP, written to the
//! core's cache, run by a real `bash` as a child of the core in file form, and the client it puts
//! in the vendor's default folder is then found by detection and asked for its version. This
//! checks what the fake-platform tests cannot: the file-form invocation, the environment the child
//! really gets, the exit status, the cleanup, and a stop of the core while the installer runs.
//! A test build only: the flag that names the loopback origin exists only under `test-loopback`.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_platform::{HostOs, IpcStream, Platform, PlatformConfig, SHUTDOWN_BUDGET, host_os};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(20);
const SUFFIX: &str = "instreal";

/// What a harmless Claude installer does: reports how it was started and what its environment
/// holds, then puts a client that answers `--version` in the vendor's default folder.
const HARMLESS: &str = r#"#!/bin/bash
set -eu
echo "script: $0"
echo "args: $#"
echo "cwd: $(pwd)"
for name in CLAUDE_CONFIG_DIR CODEX_HOME QWEN_HOME ANTHROPIC_API_KEY OPENAI_API_KEY CLAUDE_INSTALL_ALLOW_SUDO; do
  if [ -n "${!name+x}" ]; then echo "leaked: $name"; else echo "clean: $name"; fi
done
echo "home: $HOME"
echo "to stderr" >&2
mkdir -p "$HOME/.local/bin"
printf '#!/bin/sh\necho "9.9.9 (Claude Code)"\n' > "$HOME/.local/bin/claude"
chmod 755 "$HOME/.local/bin/claude"
echo "done"
"#;

/// An installer that stays running, with a child of its own, until it is stopped.
const HOLDING: &str = r#"#!/bin/bash
echo $$ > "$HOME/installer.pid"
sleep 300 &
echo $! > "$HOME/installer-child.pid"
echo "started"
wait
"#;

/// The fake script server: one body for every path, and the paths asked.
struct Server {
    origin: String,
    body: Arc<Mutex<String>>,
    asked: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start(body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let body = Arc::new(Mutex::new(body.to_owned()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (body, asked, stop) = (body.clone(), asked.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &body, &asked),
                        Err(_) => thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };
        Self {
            origin,
            body,
            asked,
            stop,
            thread: Some(thread),
        }
    }

    fn serve_script(&self, script: &str) {
        *self.body.lock().unwrap() = script.to_owned();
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

fn serve(mut stream: TcpStream, body: &Arc<Mutex<String>>, asked: &Arc<Mutex<Vec<String>>>) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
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
    let body = body.lock().unwrap().clone();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// The real `ade-core` binary, started against a scratch root, and a connection to its endpoint.
struct RealCore {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
    child: Child,
    platform: Platform,
}

impl RealCore {
    /// `None` off Linux, where the install is not offered yet (accounts.md 2.7).
    fn start(root: &Path, origin: &str) -> Option<Self> {
        if host_os() != HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "managed account installation is offered by the product on Linux only",
            );
            return None;
        }
        let home = root.join("home");
        let xdg = root.join("xdg");
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.to_owned()),
            instance_suffix: Some(SUFFIX.to_owned()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in [&home, &xdg, &root.join("config"), &root.join("projects")] {
            platform.paths.ensure_private_dir(dir).unwrap();
        }
        fs::write(
            root.join("config/config.toml"),
            format!(
                "config_version = 1\nprojects_root = {}\n",
                json!(root.join("projects"))
            ),
        )
        .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(root)
            .args(["--test-instance", SUFFIX, "--test-install-origin", origin])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", &xdg)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("SHELL", "/bin/bash")
            // What the installer must never see (2.7, step 2).
            .env("CLAUDE_CONFIG_DIR", "/nonexistent/claude-account")
            .env("CODEX_HOME", "/nonexistent/codex-account")
            .env("QWEN_HOME", "/nonexistent/qwen-account")
            .env("ANTHROPIC_API_KEY", "synthetic-value")
            .env("OPENAI_API_KEY", "synthetic-value")
            .env("CLAUDE_INSTALL_ALLOW_SUDO", "1")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let stream = match runtime.block_on(platform.ipc.connect(BOUND)) {
            Ok(connection) => connection.stream,
            Err(error) => {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                panic!("the core did not bind its socket: {error}");
            }
        };
        let mut core = Self {
            stream,
            runtime,
            child,
            platform,
        };
        let welcome = core.exchange(json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "install-real", "version": "1"},
            "features": ["accounts"]
        }));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        core.until("the core is ready", |core| {
            core.call("core.status", json!({}), None)["result"]["core"]["state"] == "ready"
        });
        Some(core)
    }

    fn exchange(&mut self, frame: Value) -> Value {
        let body = serde_json::to_vec(&frame).unwrap();
        let size = u32::try_from(body.len() + 1).unwrap();
        self.runtime.block_on(async {
            timeout(BOUND, async {
                let stream = &mut self.stream;
                stream.write_u32(size).await.unwrap();
                stream.write_u8(0).await.unwrap();
                stream.write_all(&body).await.unwrap();
                let size = stream.read_u32().await.unwrap() as usize;
                assert!((2..=4_194_305).contains(&size));
                assert_eq!(stream.read_u8().await.unwrap(), 0);
                let mut reply = vec![0; size - 1];
                stream.read_exact(&mut reply).await.unwrap();
                serde_json::from_slice(&reply).unwrap()
            })
            .await
            .expect("bounded local IPC")
        })
    }

    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if let Some(op_id) = op_id {
            frame["op_id"] = json!(op_id);
        }
        let response = self.exchange(frame);
        assert_eq!(response["id"], 1, "{response}");
        response
    }

    fn until(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn install_claude(&mut self) -> Value {
        self.call(
            "account.install",
            json!({"client": "claude_code"}),
            Some(Uuid::now_v7()),
        )
    }

    /// Polls `account.install.get` until the install is in one of `states`.
    fn wait_for(&mut self, states: &[&str]) -> Value {
        let mut latest = Value::Null;
        self.until("the install state", |core| {
            let frame = core.call(
                "account.install.get",
                json!({"client": "claude_code"}),
                None,
            );
            assert_eq!(frame["ok"], true, "{frame}");
            latest = frame["result"]["install"].clone();
            states.contains(&latest["state"].as_str().unwrap())
        });
        latest
    }

    fn claude(&mut self) -> Value {
        self.client("claude_code")
    }

    fn client(&mut self, client: &str) -> Value {
        let frame = self.call("account.detect", json!({"rescan": true}), None);
        assert_eq!(frame["ok"], true, "{frame}");
        frame["result"]["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|info| info["client"] == client)
            .unwrap()
            .clone()
    }

    /// Stops the core the way ADE stops it, and waits for the process to end.
    fn stop(&mut self) {
        self.platform
            .lifetime
            .stop(SHUTDOWN_BUDGET)
            .expect("the core stopped");
        let deadline = Instant::now() + BOUND;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the core process did not end");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for RealCore {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        }
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

fn files_named(root: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                folders.push(path);
            } else if path.file_name().is_some_and(|found| found == name) {
                found.push(path);
            }
        }
    }
    found
}

/// A process that is still running: a zombie nobody has reaped yet is not.
fn alive(pid: u32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    stat.rsplit(')')
        .next()
        .and_then(|rest| rest.trim_start().chars().next())
        .is_some_and(|state| state != 'Z' && state != 'X')
}

fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[test]
fn a_harmless_script_runs_as_a_real_child_in_file_form_and_the_client_is_found() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let server = Server::start(HARMLESS);
    let mut core = RealCore::start(&root, &server.origin).unwrap();
    let home = root.join("home");

    let missing = core.claude();
    assert_eq!(missing["installed"], false, "{missing}");
    assert_eq!(missing["install"]["command"], "bash <script>");

    let admitted = core.install_claude();
    assert_eq!(admitted["ok"], true, "{admitted}");
    let done = core.wait_for(&["succeeded", "failed"]);
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(done["exit_code"], 0);
    assert_eq!(
        done["install_id"],
        admitted["result"]["install"]["install_id"]
    );

    // The script was fetched once from the path of the vendor's own URL and run unchanged, by
    // `bash <file>` with no argument: `$0` is the file in the core's cache, and its folder is
    // the child's working directory.
    assert_eq!(server.asked(), ["GET /install.sh"]);
    let output = done["output"].as_str().unwrap();
    let line = |prefix: &str| {
        output
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no `{prefix}` line in {output}"))
            .to_owned()
    };
    let script = PathBuf::from(line("script: "));
    assert!(script.ends_with("install.sh"), "{script:?}");
    assert!(script.starts_with(&root), "{script:?}");
    assert_eq!(line("args: "), "0");
    assert_eq!(Path::new(&line("cwd: ")), script.parent().unwrap());
    assert_eq!(Path::new(&line("home: ")), home);
    assert!(output.contains("to stderr"), "stderr is shown: {output}");
    assert!(output.ends_with("done\n"), "{output}");

    // The child's environment: the base environment minus the homes, the keys and the sudo override.
    for name in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "QWEN_HOME",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "CLAUDE_INSTALL_ALLOW_SUDO",
    ] {
        assert!(
            output.contains(&format!("clean: {name}"))
                && !output.contains(&format!("leaked: {name}")),
            "{name} reached the installer: {output}"
        );
    }

    // The staged script and its folder are gone, and its hash is in the log.
    assert!(!script.exists(), "{script:?}");
    assert!(files_named(&root, "install.sh").is_empty());
    let digest: String = Sha256::digest(HARMLESS.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(done["script_sha256"], digest.as_str());
    let logs = files_named(&root, "install.log");
    assert_eq!(logs.len(), 1, "{logs:?}");
    let log = fs::read_to_string(&logs[0]).unwrap();
    assert!(log.contains(&digest), "{log}");

    // Detection finds what the script put in the vendor's folder, and its version was read from
    // the program itself.
    let program = home.join(".local").join("bin").join("claude");
    assert_eq!(done["program"], json!(program));
    assert!(
        done["version"]
            .as_str()
            .is_some_and(|version| version.contains("9.9.9")),
        "{done}"
    );
    let found = core.claude();
    assert_eq!(found["installed"], true, "{found}");
    assert_eq!(found["program"], json!(program));
    assert!(found.get("install").is_none(), "{found}");
}

#[test]
fn stopping_the_core_stops_a_running_installer_and_removes_its_script() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let server = Server::start(HOLDING);
    let home = root.join("home");
    let mut core = RealCore::start(&root, &server.origin).unwrap();

    assert_eq!(core.install_claude()["ok"], true);
    core.until("the installer runs and has started its child", |core| {
        let running = core.wait_for(&["running", "succeeded", "failed"]);
        running["state"] == "running"
            && running["output"]
                .as_str()
                .is_some_and(|output| output.contains("started"))
            && read_pid(&home.join("installer.pid")).is_some()
            && read_pid(&home.join("installer-child.pid")).is_some()
    });
    let (installer, child) = (
        read_pid(&home.join("installer.pid")).unwrap(),
        read_pid(&home.join("installer-child.pid")).unwrap(),
    );
    assert!(alive(installer) && alive(child));
    assert_eq!(files_named(&root, "install.sh").len(), 1);

    // The core stops while the installer runs: nothing is left running, and the staged script is gone.
    core.stop();
    let deadline = Instant::now() + BOUND;
    while (alive(installer) || alive(child)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(installer), "the installer is still running");
    assert!(!alive(child), "the installer's child is still running");
    assert!(
        files_named(&root, "install.sh").is_empty(),
        "{:?}",
        files_named(&root, "install.sh")
    );
    drop(core);

    // The next attempt starts clean: a new core has no record of the stopped install, and a
    // harmless script installs and is found.
    server.serve_script(HARMLESS);
    let mut next = RealCore::start(&root, &server.origin).unwrap();
    let before = next.call(
        "account.install.get",
        json!({"client": "claude_code"}),
        None,
    );
    assert_eq!(before["error"]["code"], "not_found", "{before}");
    assert_eq!(next.claude()["installed"], false);
    assert_eq!(next.install_claude()["ok"], true);
    let done = next.wait_for(&["succeeded", "failed"]);
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(next.claude()["installed"], true);
}

#[test]
fn the_plan_for_qwen_names_the_bash_profile_file_the_script_would_edit() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "managed account installation is offered by the product on Linux only",
        );
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let server = Server::start(HARMLESS);
    let mut core = RealCore::start(&root, &server.origin).unwrap();
    let home = root.join("home");

    // A home with `~/.bashrc` is named as such, and with only `~/.bash_profile` that file is,
    // as Qwen's script picks it (existence only; the core reads no content).
    fs::write(home.join(".bashrc"), "").unwrap();
    let plan = core.client("qwen_code")["install"].clone();
    assert_eq!(plan["profile_edit"], "shell_profile", "{plan}");
    assert_eq!(plan["profile_files"], json!(["~/.bashrc"]));
    fs::remove_file(home.join(".bashrc")).unwrap();
    fs::write(home.join(".bash_profile"), "").unwrap();
    let plan = core.client("qwen_code")["install"].clone();
    assert_eq!(plan["profile_files"], json!(["~/.bash_profile"]), "{plan}");
}
