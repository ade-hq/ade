//! A vendor's own client through the real core, in a scratch home: the `ade-core` binary on the
//! real Linux platform layer, asked over its IPC, with the client in a real PTY.
//!
//! The core proves that a tab's processes are gone only inside a delegated unit of the user's
//! systemd, and no session goes on without that proof, so the workflow of a client runs its cases
//! in one.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{IpcStream, Platform, PlatformConfig};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

/// One answer of the core, or one step of the client.
const BOUND: Duration = Duration::from_secs(60);
const FEATURES: [&str; 5] = ["agents", "accounts", "usage", "control", "tasks"];

/// One connection to the core.
struct Link {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
}

impl Link {
    fn open(platform: &Platform) -> Self {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let connection = runtime
            .block_on(platform.ipc.connect(BOUND))
            .unwrap_or_else(|error| panic!("the core did not bind its socket: {error}"));
        let mut link = Self {
            stream: connection.stream,
            runtime,
        };
        let welcome = link.exchange(&json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "real-client", "version": "1"}, "features": FEATURES,
        }));
        for feature in FEATURES {
            let granted = welcome["features"].as_array();
            assert!(
                granted.is_some_and(|granted| granted.contains(&json!(feature))),
                "the core does not grant {feature}: {welcome}"
            );
        }
        link
    }

    /// Sends one frame and returns its answer, past the events and the output in between.
    fn exchange(&mut self, frame: &Value) -> Value {
        let body = serde_json::to_vec(frame).unwrap();
        let stream = &mut self.stream;
        self.runtime.block_on(async {
            timeout(BOUND, async {
                let size = u32::try_from(body.len() + 1).unwrap();
                stream.write_u32(size).await.unwrap();
                stream.write_u8(0).await.unwrap();
                stream.write_all(&body).await.unwrap();
                loop {
                    let size = stream.read_u32().await.unwrap() as usize;
                    let kind = stream.read_u8().await.unwrap();
                    let mut body = vec![0; size - 1];
                    stream.read_exact(&mut body).await.unwrap();
                    if kind != 0 {
                        continue;
                    }
                    let reply: Value = serde_json::from_slice(&body).unwrap();
                    if reply["t"] == "res" || reply["t"] == "welcome" {
                        return reply;
                    }
                }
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
        let response = self.exchange(&frame);
        assert_eq!(response["ok"], true, "{op}: {response}");
        response["result"].clone()
    }
}

/// Sorts after the core's `state`, as `~/project` does after `~/.local/state`: Antigravity before
/// 1.5.32 took the first folder by name for the agent's commands (ADE-644).
pub const PROJECTS: &str = "z-projects";

/// The core of a scratch home. It stops with this value.
pub struct Core {
    child: Child,
    platform: Platform,
    link: Option<Link>,
    pub root: PathBuf,
    _scratch: TempDir,
}

impl Core {
    pub fn start_spending_probe(vendor: &Path) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in ["home", "xdg", "bin", "config", PROJECTS] {
            platform.paths.ensure_private_dir(&root.join(dir)).unwrap();
        }
        let projects = json!(root.join(PROJECTS));
        fs::write(
            root.join("config/config.toml"),
            format!("config_version = 1\nprojects_root = {projects}\n"),
        )
        .unwrap();
        let client = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        let bin = root.join("bin");
        if fs::hard_link(vendor, bin.join(client)).is_err() {
            fs::copy(vendor, bin.join(client)).unwrap();
        }
        if cfg!(unix) {
            fs::write(
                root.join("home/.profile"),
                format!("export PATH=\"{}:$PATH\"\n", bin.display()),
            )
            .unwrap();
        } else {
            let installed = root.join("home/.local/bin");
            fs::create_dir_all(&installed).unwrap();
            fs::copy(vendor, installed.join(client)).unwrap();
        }
        let child = Self::spawn_spending_probe(&root, &suffix);
        let mut core = Self {
            child,
            platform,
            link: None,
            root,
            _scratch: scratch,
        };
        fs::write(core.root.join("probe-instance"), suffix).unwrap();
        core.connect_spending_probe();
        core
    }

    fn spawn_spending_probe(root: &Path, suffix: &str) -> Child {
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            std::iter::once(root.join("bin")).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let home = root.join("home");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ade-core"));
        command
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(root)
            .args(["--test-instance", suffix])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("PATH", path)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", root.join("xdg"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cfg!(unix) {
            command.env("SHELL", "/bin/bash");
        }
        command.spawn().unwrap()
    }

    fn connect_spending_probe(&mut self) {
        self.link = Some(Link::open(&self.platform));
        let deadline = Instant::now() + BOUND;
        loop {
            let reply = self.spending_probe_reply("core.status", json!({}), false);
            if reply["result"]["core"]["state"] == "ready" {
                assert_eq!(
                    reply["result"]["control"]["available"], true,
                    "no fixture containment"
                );
                return;
            }
            assert!(
                Instant::now() < deadline,
                "fixture core did not become ready"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn restart_spending_probe(&mut self) {
        self.link.take();
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        let suffix = fs::read_to_string(self.root.join("probe-instance")).unwrap();
        self.child = Self::spawn_spending_probe(&self.root, &suffix);
        self.connect_spending_probe();
    }

    pub fn spending_probe_database(&self) -> PathBuf {
        self.platform.paths.dirs().state.join("ade.sqlite3")
    }

    pub fn spending_probe_reply(&mut self, op: &str, args: Value, write: bool) -> Value {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if write {
            frame["op_id"] = json!(Uuid::now_v7());
        }
        self.link.as_mut().unwrap().exchange(&frame)
    }

    /// `client`: the name under which the core finds the vendor's program.
    pub fn start(client: &str, vendor: &Path) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in ["home", "xdg", "bin", "config", PROJECTS] {
            platform.paths.ensure_private_dir(&root.join(dir)).unwrap();
        }
        let projects = json!(root.join(PROJECTS));
        let config = format!("config_version = 1\nprojects_root = {projects}\n");
        fs::write(root.join("config/config.toml"), config).unwrap();
        let (home, bin) = (root.join("home"), root.join("bin"));
        if fs::hard_link(vendor, bin.join(client)).is_err() {
            fs::copy(vendor, bin.join(client)).unwrap();
        }
        // The core reads the person's PATH from their login shell.
        let profile = format!("export PATH=\"{}:$PATH\"\n", bin.display());
        fs::write(home.join(".profile"), profile).unwrap();
        let path = std::env::var("PATH").unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(&root)
            .args(["--test-instance", &suffix])
            .env("HOME", &home)
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("SHELL", "/bin/bash")
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", root.join("xdg"))
            .stdin(Stdio::null())
            .stderr(File::create(root.join("core.log")).unwrap())
            .spawn()
            .unwrap();
        let mut core = Self {
            child,
            platform,
            link: None,
            root,
            _scratch: scratch,
        };
        core.link = Some(Link::open(&core.platform));
        core.until("the core is ready", |core| {
            let status = core.read("core.status", json!({}));
            (status["core"]["state"] == "ready").then(|| {
                assert_eq!(status["control"]["available"], true, "no unit: {status}");
            })
        });
        core
    }

    pub fn read(&mut self, op: &str, args: Value) -> Value {
        self.link.as_mut().unwrap().call(op, args, None)
    }

    pub fn write(&mut self, op: &str, args: Value) -> Value {
        let link = self.link.as_mut().unwrap();
        link.call(op, args, Some(Uuid::now_v7()))
    }

    /// A Git project of the person's with one commit. Returns its id.
    pub fn project(&mut self, name: &str) -> Value {
        let path = self.root.join(PROJECTS).join(name);
        fs::create_dir(&path).unwrap();
        let who = [
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.invalid",
        ];
        for args in [
            &["init", "--quiet", "--initial-branch=main"][..],
            &["commit", "--quiet", "--allow-empty", "--message=Start"],
        ] {
            let status = Command::new("git")
                .current_dir(&path)
                .env("HOME", self.root.join("home"))
                .args(who)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        self.write("project.register", json!({"path": path}))["project"]["id"].clone()
    }

    pub fn tab(&mut self, id: &Value) -> Value {
        let tabs = self.read("terminal.list", json!({}));
        let mut tabs = tabs["terminals"].as_array().unwrap().iter();
        tabs.find(|tab| tab["id"] == *id).unwrap().clone()
    }

    /// What the person sees in the tab.
    pub fn screen(&mut self, id: &Value) -> String {
        let read = self.read("terminal.read", json!({"terminal_id": id, "lines": 60}));
        let lines: Vec<String> = serde_json::from_value(read["lines"].clone()).unwrap();
        lines.join("\n")
    }

    /// Types into the tab, as the person does.
    pub fn types(&mut self, id: &Value, keys: &str) {
        let tab = self.tab(id);
        let mut link = Link::open(&self.platform);
        let attached = link.call(
            "terminal.attach",
            json!({
                "terminal_id": id, "mode": "control",
                "resume": {"epoch": tab["output_epoch"], "seq": tab["seq_head"]},
            }),
            None,
        );
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, keys);
        let input = json!({
            "stream": attached["stream"], "expect_generation": tab["generation"], "data": data,
        });
        link.call("terminal.input", input, None);
    }

    pub fn until<T>(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> Option<T>) -> T {
        let deadline = Instant::now() + BOUND;
        loop {
            if let Some(value) = ready(self) {
                return value;
            }
            if Instant::now() >= deadline {
                let tabs = self.read("terminal.list", json!({}));
                let ids = tabs["terminals"].as_array().unwrap().iter();
                let screens: Vec<_> = ids.map(|tab| self.screen(&tab["id"])).collect();
                panic!(
                    "timed out waiting: {label}\n{tabs:#}\n{}",
                    screens.join("\n")
                );
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if thread::panicking() {
            let log = fs::read_to_string(self.root.join("core.log")).unwrap_or_default();
            let lines: Vec<_> = log.lines().collect();
            let end = &lines[lines.len().saturating_sub(40)..];
            eprintln!("the end of the core's log:\n{}", end.join("\n"));
        }
    }
}
