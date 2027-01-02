//! ADE-537: the official OpenCode 2 builds through the real core, with a local stand-in for the
//! model provider.
//!
//! The core here is the `ade-core` binary on the real Linux platform layer, and every step goes
//! through its IPC: the client is started, stopped, killed and resumed by ADE's own adapter, in a
//! real PTY. OpenCode is the vendor's release, unchanged. Only its provider is a stand-in: aimock,
//! which speaks the OpenAI Chat Completions protocol on loopback, plays the scripted answers below
//! and keeps every request, so a case can say what the client really sent. There is no account of
//! anyone, and the one key is made up.
//!
//! `.github/workflows/opencode-real.yml` downloads both programs, checks their hashes and runs
//! these cases without a network, on Linux. They are ignored in every other run. The first case
//! needs neither program and runs with the ordinary tests: it holds what the others ask of the
//! core against the core. The second needs neither program too and runs before the others: a
//! session goes on only when the end of its last process is proved, and the core can prove an end
//! only inside a delegated unit of the user's systemd.
//!
//! One case has a real model instead of the script: a small one of an open licence, in the server
//! ADE pins for local models, on the same loopback. It runs in a job of its own.
#![cfg(feature = "test-loopback")]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    net::{TcpListener, TcpStream},
    num::NonZero,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{LazyLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use ade_core::wire::RequestDecoder;
use ade_platform::{HostOs, IpcStream, Platform, PlatformConfig, host_os};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

#[path = "opencode_real/commands.rs"]
mod commands;
#[path = "opencode_real/mail.rs"]
mod mail;

/// One answer of the core. A start waits for the client's private server.
const IPC_BOUND: Duration = Duration::from_secs(60);
/// One step of the client: a turn, a dialog, an exit.
const BOUND: Duration = Duration::from_secs(60);
/// The core says that a server is silent after a minute of failed connects.
const SILENT_SERVER_SAID: Duration = Duration::from_secs(3 * 60);
/// Both pinned builds give up on a refused connection within this time of their first try when
/// nothing holds them.
const CLIENT_GIVES_UP: Duration = Duration::from_secs(110);
/// Longer than the monitor's 4 s reading and the 3 s it leaves to `--auto`.
const SETTLED: Duration = Duration::from_secs(10);
const OWNER_EMAIL: &str = "owner@example.invalid";
/// The managed policy the workflow installs for the release that has such policies.
const MANAGED_CONFIG: &str = "/etc/opencode/opencode.json";
/// The core's own trace of its terminals, in the scratch home.
const TRACE: &str = "trace.jsonl";
/// What the core writes to its log, in the scratch home.
const LOG: &str = "core.log";
/// What the person types where a provider's key belongs. No provider made it.
const TYPED: &str = "made-up-words-of-no-provider";
/// How the account's settings name the real model.
const REAL_MODEL: &str = "local/small";
/// A hosted runner's processor reads 9000 tokens, about what the client sends, in 100 s. A title and
/// four steps of 1024 tokens each, the most that one answer may have, take it up to six more minutes.
const REAL_TURN: Duration = Duration::from_secs(8 * 60);
/// The server takes one request at a time, and the client asks for the conversation's title beside
/// the turn. By now the turn has had to begin.
const TURN_BEGINS: Duration = Duration::from_secs(2 * 60);
/// What this file asks the core for. `control` is not among it: the core grants it only inside a
/// delegated unit, and the first case also runs outside of one.
const FEATURES: [&str; 5] = [
    "agents",
    "accounts",
    "usage",
    "create_project",
    "agent_answer",
];
/// What OpenCode's own window says over a request for permission.
const DIALOG: &str = "Permission required";

/// The core's own reading of requests.
static DECODER: LazyLock<RequestDecoder> = LazyLock::new(|| RequestDecoder::new().unwrap());

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is set by opencode-real.yml"))
}

/// Input, cache read, output (reasoning included) and reasoning tokens of one provider answer.
type Tokens = [u64; 4];

fn provider_usage([input, cached, output, reasoning]: Tokens) -> Value {
    json!({
        "prompt_tokens": input + cached,
        "completion_tokens": output,
        "total_tokens": input + cached + output,
        "prompt_tokens_details": {"cached_tokens": cached},
        "completion_tokens_details": {"reasoning_tokens": reasoning},
    })
}

const FEW: Tokens = [12, 0, 5, 0];

/// The model's answer in words, to a turn whose tools are done or that needs none.
fn says(prompt: &str, text: &str, tokens: Tokens) -> Value {
    json!({
        "match": {"userMessage": prompt},
        "response": {"content": text, "reasoning": "thinking", "usage": provider_usage(tokens)},
    })
}

/// The name that the conversation with this message gets.
fn names(prompt: &str, title: &str) -> Value {
    json!({
        "match": {"systemMessage": "You name conversations", "userMessage": prompt},
        "response": {"content": title},
    })
}

/// The model's first answer to a turn: one tool call.
fn calls(prompt: &str, tool: &str, arguments: Value, tokens: Tokens) -> Value {
    json!({
        "match": {"userMessage": prompt, "hasToolResult": false},
        "response": {
            "toolCalls": [{"name": tool, "arguments": arguments.to_string()}],
            "usage": provider_usage(tokens),
        },
    })
}

/// The model's first answer to a turn: it reads two files that OpenCode asks about, in one message.
fn two_reads(prompt: &str) -> Value {
    let read = |path: &str| json!({"name": "read", "arguments": json!({"path": path}).to_string()});
    json!({
        "match": {"userMessage": prompt, "hasToolResult": false},
        "response": {
            "toolCalls": [read(".env"), read(".env.local")],
            "usage": provider_usage(FEW),
        },
    })
}

/// An answer that starts and then stays open, so the turn is still running.
fn holds(prompt: &str) -> Value {
    json!({
        "match": {"userMessage": prompt},
        "response": {"content": "an answer that never ends", "usage": provider_usage(FEW)},
        "hold": {"afterFrames": 1, "timeoutMs": 600_000},
    })
}

async fn send_frame(stream: &mut (impl AsyncWrite + Unpin), frame: &Value) {
    let body = serde_json::to_vec(frame).unwrap();
    let size = u32::try_from(body.len() + 1).unwrap();
    stream.write_u32(size).await.unwrap();
    stream.write_u8(0).await.unwrap();
    stream.write_all(&body).await.unwrap();
}

/// The next frame of the core: its type, 0 for JSON, and its body.
async fn next_frame(stream: &mut (impl AsyncRead + Unpin)) -> (u8, Vec<u8>) {
    let size = stream.read_u32().await.unwrap() as usize;
    let kind = stream.read_u8().await.unwrap();
    let mut body = vec![0; size - 1];
    stream.read_exact(&mut body).await.unwrap();
    (kind, body)
}

/// One connection to the core.
struct Link {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
    granted: Vec<String>,
}

impl Link {
    fn open(platform: &Platform) -> Result<Self, String> {
        Self::open_with(platform, &FEATURES)
    }

    fn open_with(platform: &Platform, features: &[&str]) -> Result<Self, String> {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let connection = runtime
            .block_on(platform.ipc.connect(IPC_BOUND))
            .map_err(|error| error.to_string())?;
        let mut link = Self {
            stream: connection.stream,
            runtime,
            granted: Vec::new(),
        };
        let welcome = link.exchange(&json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "opencode-real", "version": "1"},
            "features": features,
        }));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        link.granted = serde_json::from_value(welcome["features"].clone()).unwrap();
        for asked in features {
            assert!(
                link.has(asked),
                "the core does not grant {asked}: {welcome}"
            );
        }
        Ok(link)
    }

    fn has(&self, feature: &str) -> bool {
        self.granted.iter().any(|granted| granted == feature)
    }

    /// Sends one frame and returns its answer, past any terminal output in between.
    fn exchange(&mut self, frame: &Value) -> Value {
        let stream = &mut self.stream;
        self.runtime.block_on(async {
            timeout(IPC_BOUND, async {
                send_frame(stream, frame).await;
                loop {
                    let (kind, body) = next_frame(stream).await;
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

    /// A request as it goes to the core. One that the core's schemas do not take, or whose feature
    /// is not granted, is a mistake of this file: it is not sent.
    fn request(&self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if let Some(op_id) = op_id {
            frame["op_id"] = json!(op_id);
        }
        let read = DECODER.decode_with_extensions(
            frame.clone(),
            self.has("agents"),
            self.has("accounts"),
            self.has("create_project"),
            self.has("usage"),
            (self.has("control"), false),
        );
        if let Err(error) = read {
            panic!("{op} is not sent: {error:?}\n{frame:#}");
        }
        frame
    }

    fn ask(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let frame = self.request(op, args, op_id);
        self.exchange(&frame)
    }

    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let response = self.ask(op, args, op_id);
        assert_eq!(response["ok"], true, "{op}: {response}");
        response["result"].clone()
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, None)
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, Some(Uuid::now_v7()))
    }

    /// The core refuses the write, for the reason that `details` name.
    fn refused(&mut self, op: &str, args: Value, details: &Value) {
        let response = self.ask(op, args, Some(Uuid::now_v7()));
        assert_eq!(response["ok"], false, "{op}: {response}");
        assert_eq!(response["error"]["code"], "unsupported", "{response}");
        assert_eq!(response["error"]["details"], *details, "{response}");
    }
}

/// A project with its one agent.
struct Project {
    id: Value,
    path: PathBuf,
}

impl Project {
    fn make(link: &mut Link, root: &Path, name: &str) -> Self {
        let (path, home) = (root.join("projects").join(name), root.join("home"));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("README.md"), "A made-up project.\n").unwrap();
        fs::write(path.join(".env"), "COLOUR=green\n").unwrap();
        fs::write(path.join("guarded.txt"), "behind the policy\n").unwrap();
        commit_fixture(&path, &home, "README.md");
        let registered = link.write("project.register", json!({"path": path}));
        Self {
            id: registered["project"]["id"].clone(),
            path,
        }
    }

    fn tab(&self, link: &mut Link) -> Value {
        link.read("terminal.list", json!({"project_id": self.id}))["terminals"][0].clone()
    }
}

fn commit_fixture(path: &Path, home: &Path, file: &str) {
    for args in [
        &["init", "--quiet", "--initial-branch=main"][..],
        &["add", file],
        &["commit", "--quiet", "--message=Start"],
    ] {
        let status = Command::new("git")
            .current_dir(path)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

fn with(mut args: Value, more: Value) -> Value {
    let more: serde_json::Map<String, Value> = serde_json::from_value(more).unwrap();
    args.as_object_mut().unwrap().extend(more);
    args
}

fn account_args() -> Value {
    json!({"client": "open_code2", "label": "Stand-in", "kind": "subscription"})
}

/// An account that pays by a provider's key.
fn key_account_args() -> Value {
    with(
        account_args(),
        json!({"label": "By use", "kind": "api_key"}),
    )
}

fn sign_in_args(account: &Value) -> Value {
    json!({"account_id": account})
}

fn limits_args(account: &Value) -> Value {
    json!({"account_id": account})
}

fn usage_args(project: &Value) -> Value {
    json!({"from": "2026-12-01T00:00:00.000Z", "project_id": project})
}

fn start_args(project: &Value, account: &Value, prompt: &str, more: Value) -> Value {
    let args = json!({
        "project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "open_code2", "account_id": account, "prompt": prompt,
    });
    with(args, more)
}

fn resume_args(role: &Value, generation: &Value, prompt: &str, more: Value) -> Value {
    let args = json!({
        "role_id": role, "expect_generation": generation,
        "session": "resume", "prompt": prompt,
    });
    with(args, more)
}

/// The resume of a session that gets no message with it.
fn reopen_args(role: &Value, generation: &Value) -> Value {
    let mut args = resume_args(role, generation, "", json!({}));
    args.as_object_mut().unwrap().remove("prompt");
    args
}

/// A project in a folder that is there already, with one agent that has an introduction and no
/// first message, as the wizard sends it.
fn create_args(path: &Path, account: &Value, introduction: &str) -> Value {
    json!({
        "name": "Alone", "key": "alone", "code": {"kind": "folder", "path": path},
        "agent_mode": "single",
        "roles": [{
            "key": "agent", "title": "Agent", "client": "open_code2", "account_id": account,
            "start": "now", "introduction": introduction,
        }],
    })
}

/// Sets the permission of new roles and puts it on the roles that exist, as the window does.
/// Returns how many roles it changed, left alone and passed over.
fn give_every_role(link: &mut Link, permission: &str) -> Value {
    let setting = json!({"id": "new_roles_permission", "value": permission});
    link.call("settings.set", setting, None);
    let applied = json!({"permission": permission});
    link.call("role.apply_permission_default", applied, None)
}

fn stop_args(role: &Value, generation: &Value) -> Value {
    json!({"role_id": role, "expect_generation": generation})
}

/// Types into a tab, as the person does.
fn question_args(terminal: &Value) -> Value {
    json!({"terminal_id": terminal})
}

/// A press on a button of the page.
fn press_args(terminal: &Value, question: &Value, choice: &str) -> Value {
    json!({"terminal_id": terminal, "id": question, "choice": choice})
}

fn type_into(platform: &Platform, tab: &Value, keys: &str) {
    let mut link = Link::open(platform).unwrap();
    let attached = link.read(
        "terminal.attach",
        json!({
            "terminal_id": tab["id"], "mode": "control",
            "resume": {"epoch": tab["output_epoch"], "seq": tab["seq_head"]},
        }),
    );
    link.read(
        "terminal.input",
        json!({
            "stream": attached["stream"], "expect_generation": tab["generation"],
            "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, keys),
        }),
    );
}

/// The rows of a tab's screen, drawn as a window draws them: from the snapshot that every
/// attachment without a resume point starts with (core-ipc 5.2).
fn screen(platform: &Platform, tab: &Value) -> Vec<String> {
    let mut link = Link::open(platform).unwrap();
    let args = json!({"terminal_id": tab["id"], "mode": "view"});
    let request = link.request("terminal.attach", args, None);
    let stream = &mut link.stream;
    let (size, bytes) = link.runtime.block_on(async {
        timeout(IPC_BOUND, async {
            send_frame(stream, &request).await;
            let (mut size, mut bytes) = (Value::Null, Vec::new());
            loop {
                let (kind, body) = next_frame(stream).await;
                // Behind 16 bytes of header (core-ipc 2.5): 2 is a part of a snapshot, and bit 0
                // of the flags marks the last one.
                if kind != 0 {
                    if body[0] == 2 {
                        bytes.extend_from_slice(&body[16..]);
                        if body[1] & 1 == 1 {
                            return (size, bytes);
                        }
                    }
                    continue;
                }
                let frame: Value = serde_json::from_slice(&body).unwrap();
                assert_ne!(frame["ok"], false, "terminal.attach: {frame}");
                if frame["name"] == "stream.snapshot" {
                    size = frame["data"].clone();
                    if size["bytes"] == 0 {
                        return (size, bytes);
                    }
                }
            }
        })
        .await
        .expect("bounded local IPC")
    });
    let side = |name: &str| {
        let side = u16::try_from(size[name].as_u64().unwrap()).unwrap();
        NonZero::new(side).unwrap()
    };
    let (rows, cols) = (side("rows"), side("cols"));
    let mut parser = vt100::Parser::new(rows, cols, 0);
    parser.process(&bytes);
    let screen = parser.screen();
    screen.rows(0, cols.get()).collect()
}

/// What the core keeps of a tab's output: every byte since its start, also what the program has
/// drawn over since. It is what a window gets that has seen nothing yet (core-ipc 5.2).
fn kept_output(platform: &Platform, tab: &Value) -> String {
    let mut link = Link::open(platform).unwrap();
    let args = json!({
        "terminal_id": tab["id"], "mode": "view",
        "resume": {"epoch": tab["output_epoch"], "seq": 0},
    });
    let request = link.request("terminal.attach", args, None);
    let stream = &mut link.stream;
    let bytes = link.runtime.block_on(async {
        timeout(IPC_BOUND, async {
            send_frame(stream, &request).await;
            let mut head: Option<usize> = None;
            let mut bytes: Vec<u8> = Vec::new();
            while head.is_none_or(|head| bytes.len() < head) {
                let (kind, body) = next_frame(stream).await;
                // Behind 16 bytes of header (core-ipc 2.5): 1 is output.
                if kind != 0 {
                    assert_eq!(body[0], 1, "the output itself and no snapshot");
                    bytes.extend_from_slice(&body[16..]);
                    continue;
                }
                let frame: Value = serde_json::from_slice(&body).unwrap();
                assert_ne!(frame["ok"], false, "terminal.attach: {frame}");
                if frame["t"] == "res" {
                    assert_eq!(frame["result"]["mode_used"], "replay", "{frame}");
                    let end = frame["result"]["seq_head"].as_u64().unwrap();
                    head = Some(usize::try_from(end).unwrap());
                }
            }
            bytes
        })
        .await
        .expect("bounded local IPC")
    });
    String::from_utf8_lossy(&bytes).into_owned()
}

/// How often the screen of the project's tab has `text`.
fn shown(platform: &Platform, link: &mut Link, project: &Project, text: &str) -> usize {
    let tab = project.tab(link);
    screen(platform, &tab)
        .iter()
        .map(|row| row.matches(text).count())
        .sum()
}

/// The folders of a scratch home, and the platform of the core that will live in it.
fn scratch_home(root: &Path) -> (Platform, String) {
    let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some(suffix.clone()),
        ..PlatformConfig::default()
    })
    .unwrap();
    for dir in ["home", "xdg", "bin", "config", "projects"] {
        platform.paths.ensure_private_dir(&root.join(dir)).unwrap();
    }
    fs::write(
        root.join("config/config.toml"),
        format!(
            "config_version = 1\nprojects_root = {}\n",
            json!(root.join("projects"))
        ),
    )
    .unwrap();
    // The owner's Git identity where only the owner's own XDG folder leads to it.
    let git = root.join("home/.config/git");
    fs::create_dir_all(&git).unwrap();
    fs::write(
        git.join("config"),
        format!("[user]\n\tname = Owner\n\temail = {OWNER_EMAIL}\n"),
    )
    .unwrap();
    (platform, suffix)
}

/// The core of a scratch home. It stops with this value.
struct Core {
    child: Child,
    platform: Platform,
    log: PathBuf,
}

impl Core {
    /// In a home that `scratch_home` made. `content`: settings of the person's own in the
    /// environment of their shell.
    fn start(
        root: &Path,
        (platform, suffix): (Platform, String),
        content: Option<&Value>,
    ) -> (Self, Link) {
        let home = root.join("home");
        let path = std::env::join_paths(
            std::iter::once(root.join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let log = root.join(LOG);
        let child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(root)
            .args(["--test-instance", &suffix])
            .env("HOME", &home)
            .env("PATH", path)
            .envs(content.map(|content| ("OPENCODE_CONFIG_CONTENT", content.to_string())))
            .env("SHELL", "/bin/bash")
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", root.join("xdg"))
            // The address of the user's bus stays: through it the core learns that it may keep
            // each tab in a unit of its own.
            .env("ADE_PLATFORM_TRACE", root.join(TRACE))
            .stdin(Stdio::null())
            .stderr(File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let core = Self {
            child,
            platform,
            log,
        };
        let link = Link::open(&core.platform)
            .unwrap_or_else(|error| panic!("the core did not bind its socket: {error}"));
        (core, link)
    }
}

impl Core {
    fn stop(&mut self) {
        if self.child.try_wait().ok().flatten().is_some() {
            return;
        }
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.stop();
        if thread::panicking() {
            let log = fs::read_to_string(&self.log).unwrap_or_default();
            print_end("core log", &log.lines().collect::<Vec<_>>());
        }
    }
}

/// The stand-in for the model provider. It stops with this value.
struct Provider(Child);

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The core, the stand-in and one OpenCode account in a scratch home. The fields go in this
/// order: the core stops before its provider, and both before their folder.
struct Bench {
    core: Core,
    link: Link,
    _provider: Provider,
    provider_url: String,
    /// This bench's own name for the client, so its processes can be told from another's.
    client: PathBuf,
    root: PathBuf,
    home: PathBuf,
    account: Value,
    account_home: PathBuf,
    _scratch: TempDir,
}

impl Bench {
    fn start(answers: Vec<Value>) -> Self {
        Self::start_with(answers, None)
    }

    /// The same scratch project and provider, with a new core and connection.
    fn restart(&mut self) {
        self.core.stop();
        (self.core, self.link) = Core::start(&self.root, scratch_home(&self.root), None);
        self.wait_for_core();
    }

    /// `content`: settings of the person's own in the environment of their shell.
    fn start_with(answers: Vec<Value>, content: Option<Value>) -> Self {
        let mut bench = Self::without_account(answers, content);
        bench.add_account();
        bench
    }

    fn without_account(answers: Vec<Value>, content: Option<Value>) -> Self {
        Self::with_profile(answers, content, "")
    }

    fn with_profile(answers: Vec<Value>, content: Option<Value>, extra: &str) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let instance = scratch_home(&root);
        let (home, bin) = (root.join("home"), root.join("bin"));
        let client = bin.join("opencode");
        let vendor = required("ADE_OPENCODE");
        if fs::hard_link(&vendor, &client).is_err() {
            fs::copy(&vendor, &client).unwrap();
        }
        let mut profile = format!("export PATH=\"{}:$PATH\"\n", bin.display());
        if let Some(content) = &content {
            profile += &format!("export OPENCODE_CONFIG_CONTENT='{content}'\n");
        }
        profile.push_str(extra);
        fs::write(home.join(".profile"), profile).unwrap();

        let (provider, provider_url) = start_provider(&root, answers);
        let (core, link) = Core::start(&root, instance, content.as_ref());
        let mut bench = Self {
            core,
            link,
            _provider: provider,
            provider_url,
            client,
            root,
            home,
            account: Value::Null,
            account_home: PathBuf::new(),
            _scratch: scratch,
        };
        bench.wait_for_core();
        bench
    }

    fn wait_for_core(&mut self) {
        self.until("the core is ready", |bench| {
            bench.link.read("core.status", json!({}))["core"]["state"] == "ready"
        });
    }

    /// An account of ADE's own, with the stand-in as the only provider of its settings.
    fn add_account(&mut self) {
        let created = self.link.write("account.create", account_args());
        self.account = created["account"]["id"].clone();
        self.account_home = PathBuf::from(created["account"]["home"]["path"].as_str().unwrap());
        let model = json!({
            "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
            "limit": {"context": 200_000, "output": 8_000},
            "variants": [{"id": "deep", "settings": {"reasoningEffort": "high"}}],
        });
        let settings = json!({
            "model": "standin/preset",
            "providers": {"standin": {
                "name": "Stand-in",
                "package": "@opencode/ai/providers/openai-compatible",
                // No `apiKey`: OpenCode sends a configured provider without one no key at all. `false`
                // passes its settings schema and then stops the client from listing any model.
                "settings": {"baseURL": format!("{}/v1", self.provider_url)},
                "models": {
                    "preset": model.clone(), "chosen": model,
                    "painter": {"type": "image", "capabilities": {
                        "tools": false, "input": ["text"], "output": ["image"],
                    }},
                },
            }},
        });
        let dir = self.account_home.join("config/opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("opencode.json"), settings.to_string()).unwrap();
    }

    /// Changes the account's own settings file.
    fn settings(&self, change: impl FnOnce(&mut Value)) {
        let file = self.account_home.join("config/opencode/opencode.json");
        let mut settings = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        change(&mut settings);
        fs::write(file, settings.to_string()).unwrap();
    }

    fn project(&mut self, name: &str) -> Project {
        Project::make(&mut self.link, &self.root, name)
    }

    fn start_args(&self, project: &Project, prompt: &str, more: Value) -> Value {
        start_args(&project.id, &self.account, prompt, more)
    }

    fn launch(&mut self, project: &Project, prompt: &str, more: Value) {
        let args = self.start_args(project, prompt, more);
        self.link.write("agent.start", args);
    }

    fn resume_args(&mut self, project: &Project, prompt: &str, more: Value) -> Value {
        let (role, tab) = (self.role(project), self.tab(project));
        resume_args(&role["id"], &tab["generation"], prompt, more)
    }

    fn resume(&mut self, project: &Project, prompt: &str, more: Value) {
        let args = self.resume_args(project, prompt, more);
        self.link.write("agent.relaunch", args);
    }

    /// Makes a project with one agent from a folder of the person's and starts the agent.
    fn introduced(&mut self, path: PathBuf, introduction: &str) -> Project {
        let args = create_args(&path, &self.account, introduction);
        let planned = self.link.read("project.plan", json!({"args": args}));
        assert_eq!(planned["plan"]["problems"], json!([]), "{planned}");
        let request = json!({"args": args, "plan_hash": planned["plan_hash"]});
        let made = self.link.write("project.create", request);
        assert_eq!(made["creation"]["state"], "done", "{made}");
        Project {
            id: made["project"]["id"].clone(),
            path,
        }
    }

    /// Ends the agent and starts its session again without a message.
    fn reopens(&mut self, project: &Project) {
        self.stop(project);
        let (role, tab, sent) = (self.role(project), self.tab(project), self.sent().len());
        let args = reopen_args(&role["id"], &tab["generation"]);
        self.link.write("agent.relaunch", args);
        self.waits_unasked(project, sent);
    }

    /// The agent is up and waits for the person, and the model gets nothing beyond what it had.
    fn waits_unasked(&mut self, project: &Project, sent: usize) {
        self.until("the agent waits for the person", |bench| {
            bench.state(project) == "waiting_input"
        });
        thread::sleep(SETTLED);
        assert_eq!(self.sent().len(), sent, "a request before the person wrote");
    }

    /// The person makes the project one of a team, in its settings.
    fn becomes_a_team(&mut self, project: &Project) {
        let features = [&FEATURES[..], &["control"]].concat();
        let mut owner = Link::open_with(&self.core.platform, &features).unwrap();
        let args = json!({"project_id": project.id, "mode": "team"});
        let changed = owner.call("project.set_agent_mode", args, None);
        assert_eq!(changed["project"]["agent_mode"], "team", "{changed}");
    }

    /// Where ADE keeps a rule of the tab for all its launches: beside their folders.
    fn rule(&mut self, project: &Project, name: &str) -> String {
        let settings = PathBuf::from(self.environment(project, "OPENCODE_CONFIG"));
        let folder = settings.ancestors().nth(2).unwrap();
        folder.join(name).to_str().unwrap().to_owned()
    }

    fn stop(&mut self, project: &Project) {
        let (role, tab) = (self.role(project), self.tab(project));
        self.link
            .write("agent.stop", stop_args(&role["id"], &tab["generation"]));
        self.until("the stopped tab has exited", |bench| {
            bench.tab(project)["state"] == "exited"
        });
    }

    fn role(&mut self, project: &Project) -> Value {
        self.link
            .read("role.list", json!({"project_id": project.id}))["roles"][0]
            .clone()
    }

    fn tab(&mut self, project: &Project) -> Value {
        project.tab(&mut self.link)
    }

    fn state(&mut self, project: &Project) -> String {
        self.tab(project)["agent"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// The verified session of the running tab.
    fn session(&mut self, project: &Project) -> String {
        let mut id = String::new();
        self.until("the session is verified", |bench| {
            let session = bench.tab(project)["agent"]["session"].clone();
            id = session["id"].as_str().unwrap_or_default().to_owned();
            session["verification"] == "verified" && session["resumable"] == true
        });
        assert!(id.starts_with("ses_"), "{id}");
        id
    }

    /// Waits until the client has shown the whole answer and the tab waits for the next message.
    fn finished(&mut self, project: &Project, prompt: &str, requests: usize) {
        self.until(
            &format!("{prompt}: {requests} provider requests"),
            |bench| bench.requests(prompt).len() >= requests,
        );
        self.until(&format!("{prompt}: the turn is over"), |bench| {
            let agent = bench.tab(project)["agent"].clone();
            agent["state"] == "waiting_input" && agent["idle_confirmed_at"].is_string()
        });
        let tab = self.tab(project);
        assert_eq!(tab["agent"]["last_error"], Value::Null, "{prompt}: {tab}");
        assert_eq!(self.requests(prompt).len(), requests, "{prompt}");
    }

    /// Everything counted for the project's session, over all its launches.
    fn counted(&mut self, project: &Project) -> Tokens {
        let usage = self.link.read("agent.usage", usage_args(&project.id));
        let mut sum = Tokens::default();
        for bucket in usage["buckets"].as_array().unwrap() {
            let tokens = &bucket["tokens"];
            assert_eq!(tokens["cache_write_tokens"], 0, "{bucket}");
            for (total, name) in sum.iter_mut().zip([
                "input_tokens",
                "cache_read_tokens",
                "output_tokens",
                "reasoning_tokens",
            ]) {
                *total += tokens[name].as_u64().unwrap_or(0);
            }
        }
        sum
    }

    fn expect_counted(&mut self, project: &Project, expected: Tokens) {
        let deadline = Instant::now() + BOUND;
        while self.counted(project) != expected {
            assert!(
                Instant::now() < deadline,
                "counted {:?}, the provider reported {expected:?}",
                self.counted(project)
            );
            thread::sleep(Duration::from_millis(200));
        }
        // The next readings of the same history must not count it again.
        thread::sleep(SETTLED);
        assert_eq!(self.counted(project), expected);
        let notes = self.tab(project)["agent"]["notes"].clone();
        assert!(!notes.to_string().contains("usage_unreadable"), "{notes}");
    }

    /// Every model request, as the client sent it.
    fn sent(&self) -> Vec<Value> {
        let output = Command::new("curl")
            .args(["--silent", "--fail", "--max-time", "10"])
            .arg(format!("{}/v1/_requests", self.provider_url))
            .output()
            .unwrap();
        assert!(output.status.success(), "the stand-in's journal");
        let journal: Value = serde_json::from_slice(&output.stdout).unwrap();
        journal
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["method"] == "POST")
            .map(|entry| {
                let headers = entry["headers"].as_object().unwrap();
                assert!(
                    !headers.contains_key("authorization") && !headers.contains_key("x-api-key"),
                    "no request carries a key"
                );
                match &entry["requestBody"] {
                    Value::Null => entry["body"].clone(),
                    body => body.clone(),
                }
            })
            .collect()
    }

    /// The model requests whose newest user message holds `prompt`. The requests that only name
    /// the conversation are left out.
    fn requests(&self, prompt: &str) -> Vec<Value> {
        let mut sent = self.sent();
        sent.retain(|body| {
            let messages = body["messages"].as_array().unwrap();
            let newest = messages.iter().rfind(|message| message["role"] == "user");
            newest.is_some_and(|message| message["content"].to_string().contains(prompt))
                && !names_a_conversation(body)
        });
        sent
    }

    /// Everything that was sent, a conversation's title included, went to this one model.
    fn only_model(&mut self, model: &str) {
        self.until("the conversation gets its title", |bench| {
            bench.sent().iter().any(names_a_conversation)
        });
        for body in self.sent() {
            assert_eq!(body["model"], model, "{body}");
        }
    }

    fn newest_request(&self, prompt: &str) -> String {
        self.requests(prompt).last().unwrap().to_string()
    }

    /// Types into the project's tab, as the person does.
    fn types(&mut self, project: &Project, keys: &str) {
        let tab = self.tab(project);
        type_into(&self.core.platform, &tab, keys);
    }

    /// How often the client's screen has `text`.
    fn shown(&mut self, project: &Project, text: &str) -> usize {
        shown(&self.core.platform, &mut self.link, project, text)
    }

    /// Whether the screen gets more of `text` than `before` within `bound`.
    fn shows(&mut self, project: &Project, text: &str, before: usize, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        while Instant::now() < deadline {
            if self.shown(project, text) > before {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// Presses keys until the screen shows what they lead to. A client that is still drawing
    /// can lose a key.
    fn presses(&mut self, project: &Project, keys: &str, text: &str) {
        let before = self.shown(project, text);
        for _ in 0..8 {
            self.types(project, keys);
            if self.shows(project, text, before, Duration::from_secs(2)) {
                return;
            }
        }
        panic!("{keys:?} does not lead to {text}: {}", self.picture());
    }

    /// Writes a message in the client and sends it, as the person does.
    fn sends(&mut self, project: &Project, prompt: &str) {
        let written = (0..5).any(|attempt| {
            if attempt > 0 {
                self.types(project, "\x15");
            }
            let before = self.shown(project, prompt);
            self.types(project, prompt);
            self.shows(project, prompt, before, Duration::from_secs(2))
        });
        assert!(written, "{prompt} is not on the screen");
        for attempt in 0..4 {
            if attempt > 0 {
                // An open list of suggestions takes Enter for itself.
                self.types(project, "\x1b");
                thread::sleep(Duration::from_millis(400));
            }
            self.types(project, "\r");
            let deadline = Instant::now() + SETTLED;
            while Instant::now() < deadline {
                if !self.requests(prompt).is_empty() {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        panic!("{prompt} was not sent: {}", self.picture());
    }

    /// Presses Enter on the open dialog until the tab stops waiting for the person.
    fn confirms(&mut self, project: &Project) {
        for _ in 0..5 {
            self.types(project, "\r");
            let deadline = Instant::now() + SETTLED;
            while Instant::now() < deadline {
                if self.state(project) != "waiting_approval" {
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
        panic!("the dialog did not take Enter: {}", self.tab(project));
    }

    /// The tab waits for the person, and goes on waiting: nothing answers in their place.
    fn waits_for_the_person(&mut self, project: &Project, prompt: &str) {
        self.until(
            &format!("{prompt}: the tab waits for the person"),
            |bench| bench.state(project) == "waiting_approval",
        );
        let until = Instant::now() + SETTLED;
        while Instant::now() < until {
            assert_eq!(self.state(project), "waiting_approval", "{prompt}");
            thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(self.requests(prompt).len(), 1, "{prompt}: no answer yet");
    }

    /// The question that the page shows of the tab, once the tab says that it waits with it.
    fn question(&mut self, project: &Project) -> Value {
        let terminal = self.tab(project)["id"].clone();
        let mut question = Value::Null;
        self.until("the core has the question", |bench| {
            let answer = bench.link.read("agent.question", question_args(&terminal));
            question = answer["question"].clone();
            !question.is_null() && question["id"] == bench.tab(project)["waits"]["id"]
        });
        question
    }

    /// Presses a button of a question the page has shown.
    fn answered(&mut self, project: &Project, question: &Value, choice: &str) {
        let args = press_args(&self.tab(project)["id"], &question["id"], choice);
        self.link.call("agent.answer", args, None);
    }

    /// The same, when the question is answered already.
    fn comes_too_late(&mut self, project: &Project, question: &Value, choice: &str) {
        let args = press_args(&self.tab(project)["id"], &question["id"], choice);
        let response = self.link.ask("agent.answer", args, None);
        assert_eq!(response["error"]["code"], "conflict", "{response}");
        let details = &response["error"]["details"];
        assert_eq!(details["reason"], "question_answered", "{response}");
    }

    /// The turn ends without the tab ever waiting for the person.
    fn finishes_unasked(&mut self, project: &Project, prompt: &str) {
        let deadline = Instant::now() + BOUND;
        while self.requests(prompt).len() < 2 {
            assert_ne!(self.state(project), "waiting_approval", "{prompt}");
            assert!(Instant::now() < deadline, "{prompt}: no second request");
            thread::sleep(Duration::from_millis(100));
        }
        self.finished(project, prompt, 2);
    }

    /// The client's processes that work in `path`: its terminal client and its private server.
    fn processes(&self, path: &Path) -> BTreeSet<u32> {
        without_forks(&processes_of(&self.client, path))
    }

    /// The private servers that ran in `path` at any moment while `act` did its work. The
    /// shortest-lived one is there for as long as OpenCode takes to start, which is seconds.
    fn servers_during(&mut self, path: &Path, act: impl FnOnce(&mut Self)) -> Servers {
        let (client, path) = (self.client.clone(), path.to_owned());
        let (over, watched) = mpsc::channel::<()>();
        let watch = thread::spawn(move || {
            let (started, mut servers) = (Instant::now(), Servers::default());
            loop {
                let mut found = processes_of(&client, &path);
                found.retain(|_, one| one.args.iter().any(|arg| arg == "serve"));
                let now = started.elapsed();
                for (pid, one) in found {
                    servers.seen.entry(pid).or_insert((now, now)).1 = now;
                    servers.processes.entry(pid).or_insert(one);
                }
                if watched.recv_timeout(Duration::from_millis(20))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    return servers;
                }
            }
        });
        act(self);
        drop(over);
        watch.join().unwrap()
    }

    /// The port of the private server the tab's client talks to.
    fn port(&mut self, project: &Project) -> u16 {
        let pid = self.tab(project)["process"]["pid"].as_u64().unwrap();
        let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        let line = String::from_utf8(line).unwrap();
        let mut args = line.split('\0');
        args.find(|arg| *arg == "--server").unwrap();
        args.next()
            .and_then(|url| url.strip_prefix("http://127.0.0.1:"))
            .and_then(|port| port.trim_end_matches('/').parse().ok())
            .unwrap_or_else(|| panic!("a loopback server in {line:?}"))
    }

    /// The command line of the tab's client.
    fn arguments(&mut self, project: &Project) -> Vec<String> {
        let pid = self.tab(project)["process"]["pid"].as_u64().unwrap();
        let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        String::from_utf8(line)
            .unwrap()
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }

    /// The settings file ADE wrote for the tab's client, as its text.
    fn settings_file(&mut self, project: &Project) -> String {
        fs::read_to_string(self.environment(project, "OPENCODE_CONFIG")).unwrap()
    }

    /// What the tab's client has in its environment under this name.
    fn environment(&mut self, project: &Project, name: &str) -> String {
        let pid = self.tab(project)["process"]["pid"].as_u64().unwrap();
        let environment = fs::read(format!("/proc/{pid}/environ")).unwrap();
        let environment = String::from_utf8(environment).unwrap();
        environment
            .split('\0')
            .find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='))
            .unwrap_or_else(|| panic!("{name} in the client's environment"))
            .to_owned()
    }

    /// The settings ADE passes to the tab's client in its environment.
    fn content(&mut self, project: &Project) -> Value {
        serde_json::from_str(&self.environment(project, "OPENCODE_CONFIG_CONTENT")).unwrap()
    }

    /// The model's messages in the tab's session, as the client's own server keeps them.
    fn model_messages(&mut self, project: &Project) -> Vec<Value> {
        let session = self.session(project);
        let password = self.environment(project, "OPENCODE_PASSWORD");
        let port = self.port(project);
        let output = Command::new("curl")
            .args(["--silent", "--fail", "--max-time", "10"])
            .args(["--user", &format!("opencode:{password}")])
            .arg(format!(
                "http://127.0.0.1:{port}/api/session/{session}/message?limit=200&order=asc"
            ))
            .output()
            .unwrap();
        assert!(output.status.success(), "the session's messages");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        let mut messages = answer["data"].as_array().unwrap().clone();
        messages.retain(|message| message["type"] == "assistant");
        messages
    }

    /// Gives the tab's session another model, by the request the client itself sends for it.
    fn changes_model(&mut self, project: &Project, model: &str) {
        let session = self.session(project);
        let password = self.environment(project, "OPENCODE_PASSWORD");
        let port = self.port(project);
        let body = json!({"model": {"providerID": "standin", "id": model}});
        let status = Command::new("curl")
            .args(["--silent", "--fail", "--max-time", "10"])
            .args(["--user", &format!("opencode:{password}")])
            .args(["--header", "Content-Type: application/json"])
            .args(["--data", &body.to_string()])
            .arg(format!(
                "http://127.0.0.1:{port}/api/session/{session}/model"
            ))
            .status()
            .unwrap();
        assert!(status.success(), "the session takes the model");
        let name = format!("standin/{model}");
        self.until("the header names the session's model", |bench| {
            bench.tab(project)["agent"]["model"] == name
        });
    }

    /// Goes to a session by the client's own list, and the tab comes along.
    fn goes_to(&mut self, project: &Project, title: &str, session: &str) {
        // The list has no heading. Its search field stands in that place.
        self.presses(project, "\x18l", "Search sessions");
        // The rows follow the typed words after a request of the client, and until then Enter takes
        // the newest session. A field without the focus loses the words, so they can come again.
        let found = (0..3).any(|_| {
            self.types(project, title);
            let deadline = Instant::now() + SETTLED;
            while Instant::now() < deadline {
                if self.chosen(project, title) {
                    return true;
                }
                thread::sleep(Duration::from_millis(100));
            }
            false
        });
        assert!(found, "{title} is not the chosen row: {}", self.picture());
        self.types(project, "\r");
        self.until("the tab is on the session chosen in the list", |bench| {
            bench.tab(project)["agent"]["session"]["id"] == session
        });
    }

    /// Whether the row with this title is the chosen one of the client's list. The client draws a
    /// bar at the edge of that row, four cells before its title.
    fn chosen(&mut self, project: &Project, title: &str) -> bool {
        let tab = self.tab(project);
        screen(&self.core.platform, &tab).iter().any(|row| {
            row.split_once(title)
                .is_some_and(|(before, _)| before.chars().rev().nth(3) == Some('┃'))
        })
    }

    /// A tab by its id. The one of a sign-in belongs to no project.
    fn terminal(&mut self, id: &Value) -> Value {
        let tabs = self.link.read("terminal.list", json!({}));
        let mut tabs = tabs["terminals"].as_array().unwrap().iter();
        tabs.find(|tab| tab["id"] == *id).unwrap().clone()
    }

    /// Waits until the tab's screen has `text`, and types `keys` there.
    fn answers(&mut self, id: &Value, text: &str, keys: &str) {
        self.until(&format!("the sign-in shows {text}"), |bench| {
            let tab = bench.terminal(id);
            let screen = screen(&bench.core.platform, &tab);
            screen.iter().any(|row| row.contains(text))
        });
        let tab = self.terminal(id);
        type_into(&self.core.platform, &tab, keys);
    }

    fn nothing_left(&mut self, path: &Path, port: u16) {
        self.until("the client's processes are gone", |bench| {
            bench.processes(path).is_empty()
        });
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "the private server still answers"
        );
    }

    fn until(&mut self, label: &str, ready: impl FnMut(&mut Self) -> bool) {
        self.until_within(BOUND, label, ready);
    }

    fn until_within(
        &mut self,
        bound: Duration,
        label: &str,
        mut ready: impl FnMut(&mut Self) -> bool,
    ) {
        let deadline = Instant::now() + bound;
        while !ready(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting: {label}\n{}",
                self.picture()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// What a timeout is read by: the tabs, the requests and what the person sees in each tab.
    fn picture(&mut self) -> String {
        let tabs = self.link.read("terminal.list", json!({}));
        let mut picture = vec![
            format!("{tabs:#}"),
            format!("provider requests: {}", self.requests("").len()),
        ];
        for tab in tabs["terminals"].as_array().unwrap() {
            if tab["state"] == "running" || tab["state"] == "exited" {
                picture.push(format!("screen of {}:", tab["id"]));
                picture.extend(screen(&self.core.platform, tab));
            }
        }
        hidden(&picture.join("\n"))
    }
}

/// The typed key as it is, and as a request to the core carries it.
fn typed_forms() -> [String; 2] {
    let carried = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TYPED);
    [TYPED.to_owned(), carried]
}

fn has_the_key(text: &str) -> bool {
    typed_forms()
        .iter()
        .any(|form| text.contains(form.as_str()))
}

/// What a failure prints never has the typed key.
fn hidden(text: &str) -> String {
    let [typed, carried] = typed_forms();
    text.replace(&typed, "(the typed key)")
        .replace(&carried, "(the typed key)")
}

/// The last lines of what a failed case leaves.
fn print_end(name: &str, lines: &[&str]) {
    tell(&format!("{name}:"));
    for line in &lines[lines.len().saturating_sub(80)..] {
        let line: String = hidden(line).chars().take(400).collect();
        tell(&format!("  {line}"));
    }
}

/// The files below `dir` that hold the typed key, without those in the folders of `past`.
fn files_with_the_key(dir: &Path, past: &[&Path]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, kind) = (entry.path(), entry.file_type().unwrap());
        if kind.is_dir() && !past.contains(&path.as_path()) {
            found.extend(files_with_the_key(&path, past));
        } else if kind.is_file() {
            let bytes = fs::read(&path).unwrap_or_default();
            if has_the_key(&String::from_utf8_lossy(&bytes)) {
                found.push(path);
            }
        }
    }
    found
}

/// What a failed case leaves to be read by. All of it is made up, and nothing here may panic.
fn left_behind(root: &Path, account_home: &Path, provider_url: &str) {
    let trace = fs::read_to_string(root.join(TRACE)).unwrap_or_default();
    let mut tabs = BTreeMap::<String, Vec<&str>>::new();
    for line in trace.lines() {
        let event: Value = serde_json::from_str(line).unwrap_or_default();
        tabs.entry(event["tag"].to_string()).or_default().push(line);
    }
    for (tag, lines) in tabs {
        print_end(&format!("core trace of {tag}"), &lines);
    }
    let journal = Command::new("curl")
        .args(["--silent", "--max-time", "10"])
        .arg(format!("{provider_url}/v1/_requests"))
        .output()
        .map(|output| output.stdout)
        .unwrap_or_default();
    let journal: Value = serde_json::from_slice(&journal).unwrap_or_default();
    for entry in journal.as_array().into_iter().flatten() {
        let body = match &entry["requestBody"] {
            Value::Null => &entry["body"],
            body => body,
        };
        let newest = body["messages"].as_array().and_then(|all| all.last());
        let newest: String = newest
            .map(Value::to_string)
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        tell(&format!(
            "provider: {} {} {} {newest}",
            entry["method"], entry["path"], body["model"]
        ));
    }
    let logs = fs::read_dir(account_home.join("data/opencode/log"));
    for file in logs.into_iter().flatten().flatten() {
        let bytes = fs::read(file.path()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        // The folders it watches are most of the log.
        let lines: Vec<_> = text
            .lines()
            .filter(|line| !line.contains("message=\"watcher "))
            .collect();
        print_end(&format!("client log {}", file.path().display()), &lines);
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if thread::panicking() {
            left_behind(&self.root, &self.account_home, &self.provider_url);
        }
    }
}

fn start_provider(root: &Path, answers: Vec<Value>) -> (Provider, String) {
    // The first one that matches answers, and a request for a name holds the person's message too.
    let (mut fixtures, answers): (Vec<_>, Vec<_>) = answers
        .into_iter()
        .partition(|answer| answer["match"]["systemMessage"].is_string());
    fixtures.push(json!({
        "match": {"systemMessage": "You name conversations"},
        "response": {"content": "A made-up title"},
    }));
    fixtures.extend(answers);
    let file = root.join("answers.json");
    fs::write(&file, json!({"fixtures": fixtures}).to_string()).unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let provider = Command::new("node")
        .arg(required("ADE_AIMOCK"))
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--strict", "--log-level", "warn", "--journal-body-cap", "0"])
        .arg("--fixtures")
        .arg(&file)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut provider = Provider(provider);
    let deadline = Instant::now() + BOUND;
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Some(status) = provider.0.try_wait().unwrap() {
            panic!("the stand-in did not start: {status}");
        }
        assert!(Instant::now() < deadline, "the stand-in does not listen");
        thread::sleep(Duration::from_millis(50));
    }
    (provider, format!("http://127.0.0.1:{port}"))
}

/// The real model on loopback, without a key, in the server that ADE pins for local models.
fn start_model() -> (Provider, String) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    // The flags are those that the workflow has shown to hold on the server alone.
    let server = Command::new(required("ADE_MODEL_SERVER"))
        .args(required("ADE_MODEL_SERVER_FLAGS").split_whitespace())
        .args(["--host", "127.0.0.1", "--port", &port, "--alias", "small"])
        .arg("--model")
        .arg(required("ADE_MODEL_FILE"))
        // `/slots` then has the text of a request, by which the case names it.
        .env("LLAMA_SERVER_SLOTS_DEBUG", "1")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut server = Provider(server);
    let url = format!("http://127.0.0.1:{port}");
    let deadline = Instant::now() + 5 * BOUND;
    while fetched(&format!("{url}/health")).is_none() {
        if let Some(status) = server.0.try_wait().unwrap() {
            panic!("the model's server did not start: {status}");
        }
        assert!(Instant::now() < deadline, "the model is not loaded");
        thread::sleep(Duration::from_millis(200));
    }
    (server, url)
}

/// What a server on loopback answers, once it answers without an error. The model's server first
/// ends the part of a prompt that it is reading, which takes it 20 s.
fn fetched(url: &str) -> Option<String> {
    let output = Command::new("curl")
        .args(["--silent", "--fail", "--max-time", "30", url])
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap())
}

/// The requests that the model's server has worked on, by its own numbers for them, and the most
/// tokens seen of each: the server forgets the count when a request ends.
#[derive(Default)]
struct Served(BTreeMap<u64, (String, u64)>);

impl Served {
    /// Looks at the server's one slot, which keeps its last request until the next one begins.
    fn look(&mut self, url: &str) {
        let slots = fetched(&format!("{url}/slots")).unwrap_or_default();
        let slots: Value = serde_json::from_str(&slots).unwrap_or_default();
        for slot in slots.as_array().into_iter().flatten() {
            let Some(id) = slot["id_task"].as_u64() else {
                continue;
            };
            let prompt = slot["prompt"].as_str().unwrap_or_default();
            let name = if prompt.contains("You name conversations") {
                "the title"
            } else {
                "the turn"
            };
            // For a request that names no limit the server's own one stands here.
            let limit = match slot["params"]["n_predict"].as_i64() {
                Some(limit) if limit >= 0 => format!("at most {limit} tokens"),
                _ => "no limit".to_owned(),
            };
            let written = slot["next_token"][0]["n_decoded"]
                .as_u64()
                .unwrap_or_default();
            if let Some((_, most)) = self.0.get_mut(&id) {
                *most = written.max(*most);
            } else {
                let line = format!("{name}, {limit}");
                tell(&format!("the server begins request {id}: {line}"));
                self.0.insert(id, (line, written));
            }
        }
    }

    fn turn_began(&self) -> bool {
        self.0
            .values()
            .any(|(line, _)| line.starts_with("the turn"))
    }

    fn list(&self) -> String {
        let line = |(id, (line, most)): (&u64, &(String, u64))| {
            format!("request {id}: {line}, {most} written when last seen")
        };
        self.0.iter().map(line).collect::<Vec<_>>().join("\n")
    }
}

/// Prints a line. `eprintln!` panics when the pipe is full for a moment and does not block, and a
/// panic of its own hides what the case has to say.
fn tell(line: &str) {
    let line = format!("{line}\n");
    let mut rest = line.as_bytes();
    let deadline = Instant::now() + SETTLED;
    while !rest.is_empty() && Instant::now() < deadline {
        match io::stderr().write(rest) {
            Ok(count) => rest = &rest[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return,
        }
    }
}

#[derive(Debug)]
struct Process {
    parent: u32,
    args: Vec<String>,
}

fn processes_of(client: &Path, path: &Path) -> BTreeMap<u32, Process> {
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let link = |name: &str| fs::read_link(format!("/proc/{pid}/{name}")).ok();
            link("exe").is_some_and(|exe| exe == client)
                && link("cwd").is_some_and(|cwd| cwd.starts_with(path))
        })
        .filter_map(|pid| {
            let line = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // Behind the name, which can hold anything: the state, then the parent.
            let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            let process = Process {
                parent: parent.parse().ok()?,
                args: String::from_utf8_lossy(&line)
                    .split_terminator('\0')
                    .map(str::to_owned)
                    .collect(),
            };
            Some((pid, process))
        })
        .collect()
}

/// A process that starts a program is two until the program runs, and the second one still looks
/// like the first. So one whose parent is here with the same command line is not another one.
fn without_forks(all: &BTreeMap<u32, Process>) -> BTreeSet<u32> {
    let fork = |one: &Process| {
        all.get(&one.parent)
            .is_some_and(|parent| parent.args == one.args)
    };
    all.iter()
        .filter(|(_, one)| !fork(one))
        .map(|(pid, _)| *pid)
        .collect()
}

/// Every private server that a watch saw, and from when to when. A failure prints all of it.
#[derive(Debug, Default)]
struct Servers {
    processes: BTreeMap<u32, Process>,
    seen: BTreeMap<u32, (Duration, Duration)>,
}

impl Servers {
    fn pids(&self) -> BTreeSet<u32> {
        without_forks(&self.processes)
    }
}

fn names_a_conversation(body: &Value) -> bool {
    body["messages"][0]
        .to_string()
        .contains("You name conversations")
}

/// How often the model got this text in one request.
fn times(request: &Value, text: &str) -> usize {
    let text = json!(text).to_string();
    let messages = request["messages"].to_string();
    messages.matches(text.trim_matches('"')).count()
}

fn add(left: Tokens, right: Tokens) -> Tokens {
    std::array::from_fn(|at| left[at] + right[at])
}

/// What the cases below need of the core before OpenCode comes into play, on a machine like theirs:
/// it grants what this file asks for, its schemas take each request that this file sends, and a
/// tab's screen can be read and typed into.
#[test]
fn the_core_takes_every_request_of_these_cases_and_shows_a_tabs_screen() {
    // The others run on Linux only.
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "ADE-786: the real OpenCode preflight fixture is qualified only on Linux",
        );
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let (core, mut link) = Core::start(&root, scratch_home(&root), None);
    let wait = |label: &str, ready: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + BOUND;
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting: {label}");
            thread::sleep(Duration::from_millis(100));
        }
    };
    wait("the core is ready", &mut || {
        link.read("core.status", json!({}))["core"]["state"] == "ready"
    });

    // These need the client, so they are read and not sent.
    let (id, generation) = (json!(Uuid::now_v7()), json!(1));
    let more = json!({
        "model": "standin/chosen", "effort": "deep",
        "profile": {"permission": "full", "answer_language": "ru"},
    });
    link.request("account.read_limits", limits_args(&id), None);
    link.request("agent.question", question_args(&id), None);
    let press = press_args(&id, &json!("permission:1:per_1"), "once");
    link.request("agent.answer", press, None);
    let create = create_args(&root.join("projects/two"), &id, "ALPHA");
    link.request("project.plan", json!({"args": create}), None);
    let create = json!({"args": create, "plan_hash": "0".repeat(64)});
    for (op, args) in [
        ("account.create", account_args()),
        ("account.create", key_account_args()),
        ("account.sign_in", sign_in_args(&id)),
        ("agent.start", start_args(&id, &id, "ALPHA", more.clone())),
        (
            "agent.relaunch",
            resume_args(&id, &generation, "BRAVO", more),
        ),
        ("agent.relaunch", reopen_args(&id, &generation)),
        ("agent.stop", stop_args(&id, &generation)),
        ("project.create", create),
    ] {
        link.request(op, args, Some(Uuid::now_v7()));
    }

    let project = Project::make(&mut link, &root, "one");
    link.read("role.list", json!({"project_id": project.id}));
    for permission in ["full", "default"] {
        assert_eq!(
            give_every_role(&mut link, permission),
            json!({"changed": 0, "unchanged": 0, "unsupported": 0})
        );
    }
    link.read("agent.usage", usage_args(&project.id));
    link.read("account.list", json!({}));
    link.read("usage.limits", json!({}));
    let script = "printf 'drawn over\\r'; echo ready to read; exec cat";
    let shell = json!({"program": "/bin/sh", "args": ["-c", script]});
    link.write(
        "terminal.create",
        json!({"cwd": {"kind": "project", "project_id": project.id}, "shell": shell}),
    );
    wait("the words of the program", &mut || {
        shown(&core.platform, &mut link, &project, "ready to read") == 1
    });
    type_into(&core.platform, &project.tab(&mut link), "typed words\r");
    // Once as they are typed, once as the program gives them back.
    wait("the words that were typed", &mut || {
        shown(&core.platform, &mut link, &project, "typed words") == 2
    });
    // What is no longer on the screen is still in what the core keeps.
    let kept = kept_output(&core.platform, &project.tab(&mut link));
    for words in ["drawn over", "ready to read", "typed words"] {
        assert!(kept.contains(words), "{words} in {kept:?}");
    }
    assert_eq!(shown(&core.platform, &mut link, &project, "drawn over"), 0);
}

#[test]
#[ignore = "needs a delegated unit; opencode-real.yml runs it before the others"]
fn the_core_can_prove_here_that_a_tab_is_gone() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let (core, mut link) = Core::start(&root, scratch_home(&root), None);
    let deadline = Instant::now() + BOUND;
    let status = loop {
        let status = link.read("core.status", json!({}));
        if status["core"]["state"] == "ready" {
            break status;
        }
        assert!(Instant::now() < deadline, "the core is not ready: {status}");
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status["control"]["available"], true, "{status}");
    let project = Project::make(&mut link, &root, "one");
    let shell = json!({
        "program": "/bin/sh", "args": ["-c", "sleep 600 & echo child $!; exec cat"],
    });
    let created = link.write(
        "terminal.create",
        json!({"cwd": {"kind": "project", "project_id": project.id}, "shell": shell}),
    );
    let tab = &created["terminal"];
    // The tab is closed only when its child is seen running beside it.
    loop {
        let lines = screen(&core.platform, tab);
        let runs = lines.iter().any(|line| {
            line.trim().strip_prefix("child ").is_some_and(|pid| {
                fs::read_to_string(Path::new("/proc").join(pid).join("comm"))
                    .is_ok_and(|name| name.trim() == "sleep")
            })
        });
        if runs {
            break;
        }
        assert!(Instant::now() < deadline, "no child runs: {lines:?}");
        thread::sleep(Duration::from_millis(100));
    }
    let closed = link.write("terminal.close", json!({"terminal_id": tab["id"]}));
    assert_eq!(closed["terminal"]["survivors"], "none", "{closed}");
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_turn_uses_the_chosen_model_and_the_owners_tools_and_is_counted_once() {
    const CALL: Tokens = [60, 40, 30, 10];
    const ANSWER: Tokens = [120, 80, 50, 20];
    const LATER: Tokens = [7, 300, 11, 4];
    let command = "printf '%s\\n' \"$XDG_CONFIG_HOME\" > tool.txt; \
                   git config --get user.email >> tool.txt";
    let mut bench = Bench::start(vec![
        calls("ALPHA", "shell", json!({"command": command}), CALL),
        says("ALPHA", "the first answer", ANSWER),
        says("BRAVO", "the second answer", LATER),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA write down the environment",
        json!({"model": "standin/chosen", "effort": "deep"}),
    );
    bench.finished(&project, "ALPHA", 2);
    let session = bench.session(&project);
    for request in bench.requests("ALPHA") {
        assert_eq!(request["model"], "chosen", "not the account's preset model");
        assert_eq!(request["reasoning_effort"], "high", "the variant's setting");
    }
    bench.expect_counted(&project, add(CALL, ANSWER));

    // The tool has the owner's folders and identity, the client has the account's.
    let config = bench.home.join(".config");
    assert_eq!(
        fs::read_to_string(project.path.join("tool.txt")).unwrap(),
        format!("{}\n{OWNER_EMAIL}\n", config.display())
    );
    assert!(bench.account_home.join("data/opencode").is_dir());
    for own in [".config/opencode", ".local/share/opencode", ".opencode"] {
        assert!(!bench.home.join(own).exists(), "{own} in the owner's home");
    }

    // Nobody is signed in, so what is left of a plan is not known, and is not zero.
    let limits = bench
        .link
        .read("account.read_limits", limits_args(&bench.account));
    assert_eq!(limits["reading"], Value::Null, "{limits}");
    // The server did answer, and with nothing to report: not a failed read.
    let shown = bench.link.read("usage.limits", json!({}));
    let mut rows = shown["accounts"].as_array().unwrap().iter();
    let row = rows.find(|row| row["account_id"] == bench.account);
    assert_eq!(
        row.unwrap()["reading"],
        json!({"state":"none", "why":"opencode_no_windows"}),
        "{shown}"
    );

    let port = bench.port(&project);
    bench.stop(&project);
    bench.nothing_left(&project.path, port);
    bench.resume(&project, "BRAVO go on", json!({}));
    bench.finished(&project, "BRAVO", 1);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.newest_request("BRAVO");
    assert!(request.contains("the first answer"), "{request}");
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["model"], "chosen", "the model stays");
    assert_eq!(request["reasoning_effort"], "high", "the variant stays");
    bench.expect_counted(&project, add(add(CALL, ANSWER), LATER));
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_stop_in_the_middle_of_a_turn_leaves_nothing_running_and_the_session_whole() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        holds("BRAVO"),
        says("CHARLIE", "the third answer", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(&project, "ALPHA begin", json!({}));
    bench.finished(&project, "ALPHA", 1);
    let session = bench.session(&project);
    bench.stop(&project);

    bench.resume(&project, "BRAVO take long", json!({}));
    bench.until("the held turn runs", |bench| {
        bench.requests("BRAVO").len() == 1 && bench.state(&project) == "running"
    });
    assert!(
        bench.processes(&project.path).len() >= 2,
        "client and server"
    );
    let port = bench.port(&project);
    bench.stop(&project);
    bench.nothing_left(&project.path, port);

    bench.resume(&project, "CHARLIE go on", json!({}));
    bench.finished(&project, "CHARLIE", 1);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.newest_request("CHARLIE");
    for earlier in ["ALPHA begin", "the first answer", "BRAVO take long"] {
        assert!(request.contains(earlier), "{earlier} in {request}");
    }
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_killed_client_resumes_its_own_session_beside_a_living_neighbour() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the answer for one", FEW),
        says("BRAVO", "the answer for two", FEW),
        holds("CHARLIE"),
        says("DELTA", "two goes on", FEW),
        says("ECHO", "one is back", FEW),
    ]);
    let (one, two) = (bench.project("one"), bench.project("two"));
    bench.launch(&one, "ALPHA begin", json!({}));
    bench.launch(&two, "BRAVO begin", json!({}));
    bench.finished(&one, "ALPHA", 1);
    bench.finished(&two, "BRAVO", 1);
    let (first, second) = (bench.session(&one), bench.session(&two));
    assert_ne!(first, second, "each tab has its own session");
    assert_ne!(bench.port(&one), bench.port(&two), "and its own server");

    // One is killed in the middle of a turn.
    bench.stop(&one);
    bench.resume(&one, "CHARLIE take long", json!({}));
    bench.until("the held turn runs", |bench| {
        bench.requests("CHARLIE").len() == 1 && bench.state(&one) == "running"
    });
    let neighbour = bench.processes(&two.path);
    let port = bench.port(&one);
    let pid = bench.tab(&one)["process"]["pid"].to_string();
    let killed = Command::new("kill").args(["-9", &pid]).status().unwrap();
    assert!(killed.success());
    bench.until("the killed tab has exited", |bench| {
        bench.tab(&one)["state"] == "exited"
    });
    bench.nothing_left(&one.path, port);
    assert_eq!(bench.processes(&two.path), neighbour, "the neighbour lives");

    // The neighbour answers what the person types.
    bench.sends(&two, "DELTA go on");
    bench.finished(&two, "DELTA", 1);
    assert_eq!(bench.session(&two), second);

    bench.resume(&one, "ECHO go on", json!({}));
    bench.finished(&one, "ECHO", 1);
    assert_eq!(bench.session(&one), first, "the same session");
    let request = bench.newest_request("ECHO");
    assert!(request.contains("the answer for one"), "{request}");
    assert!(!request.contains("the answer for two"), "{request}");
    assert_eq!(bench.processes(&two.path), neighbour, "the neighbour lives");
}

/// OpenCode asks before it reads an `.env` file. `--auto` belongs to a launch, not to the session.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn full_access_answers_on_a_start_and_on_a_resume_and_a_launch_without_it_asks() {
    let env = json!({"path": ".env"});
    let mut bench = Bench::start(vec![
        calls("ALPHA", "read", env.clone(), FEW),
        says("ALPHA", "read on the start", FEW),
        calls("BRAVO", "read", env.clone(), FEW),
        says("BRAVO", "read on the resume", FEW),
        calls("CHARLIE", "read", env, FEW),
        says("CHARLIE", "read with a yes", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA read the settings",
        json!({"profile": {"permission": "full"}}),
    );
    bench.finishes_unasked(&project, "ALPHA");
    let session = bench.session(&project);
    assert!(bench.newest_request("ALPHA").contains("COLOUR=green"));
    bench.stop(&project);

    // The saved profile goes with the resume; the request names none.
    bench.resume(&project, "BRAVO read them again", json!({}));
    bench.finishes_unasked(&project, "BRAVO");
    bench.stop(&project);

    bench.resume(
        &project,
        "CHARLIE read them once more",
        json!({"profile": {"permission": "default"}}),
    );
    bench.waits_for_the_person(&project, "CHARLIE");
    bench.confirms(&project);
    bench.finished(&project, "CHARLIE", 2);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.requests("CHARLIE").pop().unwrap();
    let result = request["messages"].as_array().unwrap().last().unwrap();
    assert!(result.to_string().contains("COLOUR=green"), "{result}");
}

/// The person puts the permission of new roles on a role that exists. The running client goes on
/// as it was started, the next one has the permission, and the one after it was taken back asks.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_permission_put_on_every_role_counts_from_its_next_start_and_so_does_taking_it_back() {
    let env = json!({"path": ".env"});
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        calls("BRAVO", "read", env.clone(), FEW),
        says("BRAVO", "read without a question", FEW),
        calls("CHARLIE", "read", env, FEW),
        says("CHARLIE", "read with a yes", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(&project, "ALPHA begin", json!({}));
    bench.finished(&project, "ALPHA", 1);
    let answers_itself = |arguments: &[String]| arguments.iter().any(|one| one == "--auto");
    let first = bench.arguments(&project);
    assert!(!answers_itself(&first), "{first:?}");

    for (permission, prompt) in [("full", "BRAVO"), ("default", "CHARLIE")] {
        let running = bench.arguments(&project);
        assert_eq!(
            give_every_role(&mut bench.link, permission),
            json!({"changed": 1, "unchanged": 0, "unsupported": 0})
        );
        assert_eq!(bench.arguments(&project), running, "{permission}");
        bench.stop(&project);

        // The request names no permission: the launch takes the one of the role.
        bench.resume(&project, &format!("{prompt} read the settings"), json!({}));
        if permission == "full" {
            bench.finishes_unasked(&project, prompt);
        } else {
            bench.waits_for_the_person(&project, prompt);
            bench.confirms(&project);
            bench.finished(&project, prompt, 2);
        }
        let started = bench.arguments(&project);
        assert_eq!(
            answers_itself(&started),
            permission == "full",
            "{started:?}"
        );
        // It is an argument of one start and stands in no file that a later one could read.
        let file = bench.settings_file(&project);
        assert!(!file.contains("permission"), "{permission}: {file}");
        let content = bench.content(&project).to_string();
        assert!(!content.contains("permission"), "{permission}: {content}");
    }
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_question_of_the_model_waits_for_the_person_with_full_access_too() {
    let question = json!({"questions": [{
        "question": "Which colour?", "header": "Colour",
        "options": [
            {"label": "Blue", "description": "The first one"},
            {"label": "Red", "description": "The second one"},
        ],
    }]});
    for permission in ["default", "full"] {
        let mut bench = Bench::start(vec![
            calls("ALPHA", "question", question.clone(), FEW),
            says("ALPHA", "blue it is", FEW),
        ]);
        let project = bench.project("one");
        bench.launch(
            &project,
            "ALPHA ask me",
            json!({"profile": {"permission": permission}}),
        );
        bench.waits_for_the_person(&project, "ALPHA");
        bench.confirms(&project);
        bench.finished(&project, "ALPHA", 2);
        let request = bench.newest_request("ALPHA");
        assert!(
            request.contains("User has answered your questions") && request.contains("Blue"),
            "{permission}: {request}"
        );
    }
}

/// Event: the person is away and answers on the phone. A press answers the question it was shown
/// with, once, and a refusal closes the other request of its message too.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_press_on_the_page_answers_the_question_it_was_shown_with_once() {
    let command = "echo one > one.txt && echo two";
    let question = json!({"questions": [{
        "question": "Which colour?", "header": "Colour",
        "options": [
            {"label": "Blue", "description": "The first one"},
            {"label": "Red", "description": "The second one"},
        ],
    }]});
    let mut bench = Bench::start(vec![
        calls("ALPHA", "shell", json!({"command": command}), FEW),
        says("ALPHA", "ran", FEW),
        calls("BRAVO", "question", question, FEW),
        says("BRAVO", "red it is", FEW),
        two_reads("CHARLIE"),
        says("CHARLIE", "never said", FEW),
    ]);
    bench.settings(|settings| {
        settings["permissions"] = json!([{"action": "shell", "resource": "*", "effect": "ask"}]);
    });
    let project = bench.project("one");
    fs::write(project.path.join(".env.local"), "SHAPE=round\n").unwrap();

    bench.launch(&project, "ALPHA run it", json!({}));
    let shown = bench.question(&project);
    assert_eq!(shown["kind"], "permission", "{shown}");
    assert_eq!(shown["tool"], "shell", "{shown}");
    assert_eq!(shown["text"], command, "{shown}");
    assert_eq!(shown["others"], 0, "{shown}");
    assert_eq!(shown["choices"], json!([{"id": "once"}, {"id": "reject"}]));
    assert!(!project.path.join("one.txt").exists(), "it still waits");
    bench.answered(&project, &shown, "once");
    bench.comes_too_late(&project, &shown, "once");
    bench.finished(&project, "ALPHA", 2);
    assert!(project.path.join("one.txt").exists());

    bench.sends(&project, "BRAVO ask me");
    let shown = bench.question(&project);
    assert_eq!(shown["kind"], "question", "{shown}");
    assert_eq!(shown["text"], "Which colour?", "{shown}");
    assert_eq!(
        shown["choices"],
        json!([
            {"id": "option_1", "label": "Blue", "detail": "The first one"},
            {"id": "option_2", "label": "Red", "detail": "The second one"},
        ])
    );
    bench.answered(&project, &shown, "option_2");
    bench.comes_too_late(&project, &shown, "option_1");
    bench.finished(&project, "BRAVO", 2);
    let request = bench.newest_request("BRAVO");
    assert!(request.contains("=\\\"Red\\\""), "{request}");

    bench.sends(&project, "CHARLIE read both");
    bench.until("both requests are open", |bench| {
        bench.question(&project)["others"] == 1
    });
    let shown = bench.question(&project);
    bench.answered(&project, &shown, "reject");
    bench.until("the turn has ended", |bench| {
        bench.state(&project) == "waiting_input"
    });
    bench.comes_too_late(&project, &shown, "once");
    let terminal = bench.tab(&project)["id"].clone();
    let after = bench.link.read("agent.question", question_args(&terminal));
    assert_eq!(after["question"], Value::Null, "the refusal closed both");
    assert_eq!(
        bench.requests("CHARLIE").len(),
        1,
        "the model goes no further"
    );
}

/// Event: the person has answered at the computer, and a phone still shows the button.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_press_after_an_answer_at_the_computer_answers_nothing_else() {
    let mut bench = Bench::start(vec![two_reads("ALPHA"), says("ALPHA", "read both", FEW)]);
    let project = bench.project("one");
    fs::write(project.path.join(".env.local"), "SHAPE=round\n").unwrap();
    bench.launch(&project, "ALPHA read both", json!({}));
    bench.waits_for_the_person(&project, "ALPHA");
    bench.until("the client shows its dialog", |bench| {
        bench.shown(&project, DIALOG) > 0
    });
    let first = bench.question(&project);
    assert_eq!(first["others"], 1, "{first}");
    assert_eq!(first["tool"], "read", "{first}");
    let files = [json!(".env"), json!(".env.local")];
    assert!(files.contains(&first["text"]), "{first}");

    bench.types(&project, "\r");
    bench.until("the tab waits with the other request", |bench| {
        let waits = bench.tab(&project)["waits"]["id"].clone();
        waits.is_string() && waits != first["id"]
    });
    bench.comes_too_late(&project, &first, "reject");
    let second = bench.question(&project);
    assert_ne!(second["id"], first["id"]);
    assert_eq!(second["others"], 0, "{second}");
    assert_eq!(bench.requests("ALPHA").len(), 1, "the other still waits");
    bench.answered(&project, &second, "once");
    bench.finished(&project, "ALPHA", 2);
    let request = bench.newest_request("ALPHA");
    assert!(
        request.contains("COLOUR=green") && request.contains("SHAPE=round"),
        "{request}"
    );
}

/// 2.5.1 lets an organization keep a request from `--auto`. 2.4.1 has no such policy.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_request_the_organization_keeps_for_the_person_waits_with_full_access() {
    if required("ADE_OPENCODE_VERSION") == "2.4.1" {
        eprintln!("2.4.1 has no policy that holds a request back from --auto");
        return;
    }
    assert!(Path::new(MANAGED_CONFIG).is_file(), "the workflow's policy");
    let mut bench = Bench::start(vec![
        calls("ALPHA", "read", json!({"path": "guarded.txt"}), FEW),
        says("ALPHA", "read with a yes", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA read the guarded file",
        json!({"profile": {"permission": "full"}}),
    );
    bench.waits_for_the_person(&project, "ALPHA");
    bench.confirms(&project);
    bench.finished(&project, "ALPHA", 2);
    assert!(bench.newest_request("ALPHA").contains("behind the policy"));
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_answer_language_reaches_the_model_on_a_start_and_on_a_resume() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
        says("CHARLIE", "the third answer", FEW),
    ]);
    let project = bench.project("one");
    // The person's own instructions stay beside ADE's line.
    fs::write(project.path.join("AGENTS.md"), "Keep answers short.\n").unwrap();
    bench.launch(
        &project,
        "ALPHA begin",
        json!({"profile": {"answer_language": "ru"}}),
    );
    bench.finished(&project, "ALPHA", 1);
    let notes = bench.tab(&project)["agent"]["notes"].clone();
    assert!(
        !notes.to_string().contains("language_not_applied"),
        "{notes}"
    );
    let request = bench.newest_request("ALPHA");
    for line in ["Always answer in Russian.", "Keep answers short."] {
        assert!(request.contains(line), "{line} in {request}");
    }
    bench.stop(&project);

    bench.resume(&project, "BRAVO go on", json!({}));
    bench.finished(&project, "BRAVO", 1);
    let request = bench.newest_request("BRAVO");
    assert!(request.contains("Always answer in Russian."), "{request}");
    bench.stop(&project);

    bench.resume(
        &project,
        "CHARLIE go on",
        json!({"profile": {"answer_language": "en"}}),
    );
    bench.finished(&project, "CHARLIE", 1);
    let request = bench.newest_request("CHARLIE");
    assert!(request.contains("Always answer in English."), "{request}");
}

/// Event: a role with an answer language is started again and again, and then gets another one.
/// OpenCode keeps what it told a session, so a rule that moved would be told again each time.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_answer_language_is_told_once_and_a_new_one_takes_its_place() {
    const RUSSIAN: &str = "Always answer in Russian.";
    let prompts = ["ALPHA", "BRAVO", "CHARLIE", "DELTA", "ECHO"];
    let answers = prompts.map(|prompt| says(prompt, "an answer", FEW));
    let mut bench = Bench::start(answers.to_vec());
    let project = bench.project("one");
    let language = |name: &str| json!({"profile": {"answer_language": name}});
    bench.launch(&project, "ALPHA begin", language("ru"));
    bench.finished(&project, "ALPHA", 1);
    for prompt in ["BRAVO", "CHARLIE"] {
        bench.stop(&project);
        bench.resume(&project, &format!("{prompt} go on"), json!({}));
        bench.finished(&project, prompt, 1);
        let request = bench.requests(prompt).pop().unwrap();
        assert_eq!(times(&request, RUSSIAN), 1, "{prompt}: {request}");
    }

    let rule = bench.rule(&project, "opencode-language.md");
    let changed =
        format!("The instructions changed:\nInstructions from: {rule}\nAlways answer in English.");
    for (prompt, more) in [("DELTA", language("en")), ("ECHO", json!({}))] {
        bench.stop(&project);
        bench.resume(&project, &format!("{prompt} go on"), more);
        bench.finished(&project, prompt, 1);
        let request = bench.requests(prompt).pop().unwrap();
        // What was told before stays in the session, and the new rule says that it changed.
        assert_eq!(times(&request, RUSSIAN), 1, "{prompt}: {request}");
        assert_eq!(times(&request, &changed), 1, "{prompt}: {request}");
        assert_eq!(times(&request, "Always answer in"), 2, "{prompt}");
    }
}

/// Event: a person makes a project with one agent on OpenCode and writes it an introduction. It
/// costs no turn. The model has it once at every launch and in every session of the tab, and no
/// other tab has it. What the person tells OpenCode themselves stays. Once the project is a
/// team's, the file says so in its place, and OpenCode gives the model that text.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_one_agent_reads_its_introduction_once_at_every_launch_and_without_a_turn() {
    const TEAM: &str = "This project has a team now. What you were told earlier about being its \
                        only agent no longer holds.";
    const TEXT: &str = "You are the only agent here.\nAsk before you paint the fence.";
    const AGENTS: &str = "Keep answers short.";
    const RULES: &str = "Name the day first.";
    let prompts = ["ALPHA", "BRAVO", "CHARLIE", "DELTA", "ECHO", "FOXTROT"];
    let answers = prompts.map(|prompt| says(prompt, "an answer", FEW));
    let mut bench = Bench::start(answers.to_vec());
    let neighbour = bench.project("one");
    let path = bench.root.join("projects/two");
    let cloned = Command::new("git")
        .args(["clone", "--quiet"])
        .args([&neighbour.path, &path])
        .status()
        .unwrap();
    assert!(cloned.success());
    fs::write(path.join("AGENTS.md"), AGENTS).unwrap();
    let rules = bench.home.join("rules.md");
    fs::write(&rules, RULES).unwrap();
    bench.settings(|settings| settings["instructions"] = json!([rules]));

    let project = bench.introduced(path, TEXT);
    bench.waits_unasked(&project, 0);
    let reads = |bench: &mut Bench, prompt: &str| {
        bench.sends(&project, &format!("{prompt} go on"));
        bench.finished(&project, prompt, 1);
        let request = bench.requests(prompt).pop().unwrap();
        for text in [TEXT, AGENTS, RULES] {
            assert_eq!(times(&request, text), 1, "{prompt}: {text} in {request}");
        }
        request
    };
    reads(&mut bench, "ALPHA");
    let first = bench.session(&project);
    for prompt in ["BRAVO", "CHARLIE"] {
        bench.reopens(&project);
        let request = reads(&mut bench, prompt);
        assert_eq!(times(&request, "ALPHA go on"), 1, "the same session");
        assert_eq!(times(&request, "no longer apply"), 0, "{prompt}: {request}");
    }

    // A session that the person begins inside the client.
    bench.presses(&project, "\x18n", "Ask anything");
    let request = reads(&mut bench, "DELTA");
    assert_eq!(times(&request, "ALPHA go on"), 0, "a new session");
    bench.until("the tab is on the new session", |bench| {
        bench.session(&project) != first
    });

    // Another tab on the same account, while this one runs.
    bench.launch(&neighbour, "FOXTROT begin", json!({}));
    bench.finished(&neighbour, "FOXTROT", 1);
    let request = bench.requests("FOXTROT").pop().unwrap();
    assert_eq!(times(&request, TEXT), 0, "{request}");
    assert_eq!(times(&request, RULES), 1, "{request}");
    // Nothing that a plain terminal reads has it either.
    let found = Command::new("grep")
        .args(["--recursive", "--files-with-matches", "paint the fence"])
        .args([&project.path, &neighbour.path, &bench.home])
        .arg(bench.account_home.join("config"))
        .output()
        .unwrap();
    assert_eq!(found.status.code(), Some(1), "{found:?}");

    // OpenCode keeps what it told the session. Of a file that stays it sends the difference or the
    // new text, the shorter of the two.
    let rule = bench.rule(&project, "opencode-introduction.md");
    bench.becomes_a_team(&project);
    bench.reopens(&project);
    let request = reads(&mut bench, "ECHO");
    assert_eq!(
        times(&request, TEAM),
        1,
        "ECHO: the team sentence must occur once: {request}"
    );
    let full = format!("The instructions changed:\nInstructions from: {rule}\n");
    let diff = format!("The instructions from {rule} changed. Here's the diff:\n");
    let mut updates = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_str())
        .filter_map(|message| {
            if let Some((_, body)) = message.split_once(&full) {
                return Some((message, body, false));
            }
            let (_, fenced) = message.split_once(&diff)?;
            let (body, _) = fenced
                .strip_prefix("\x60\x60\x60diff\n")?
                .split_once("\n\x60\x60\x60")?;
            Some((message, body, true))
        });
    let (message, body, is_diff) = updates
        .next()
        .unwrap_or_else(|| panic!("ECHO: no update of the introduction: {request}"));
    assert!(
        updates.next().is_none(),
        "ECHO: repeated introduction update: {request}"
    );
    assert_eq!(message.matches(&rule).count(), 1, "{message}");
    let team_line = if is_diff {
        format!("+{TEAM}")
    } else {
        TEAM.into()
    };
    assert!(body.lines().any(|line| line == team_line), "{message}");
    if is_diff {
        assert!(
            body.lines()
                .any(|line| line == "-You are the only agent here."),
            "ECHO: the diff does not remove the single-agent line: {message}"
        );
    }
    assert!(
        !body.lines().any(|line| {
            line.contains("You are the only agent here.") && !(is_diff && line.starts_with('-'))
        }),
        "ECHO: the update still treats the agent as alone: {message}"
    );
}

/// A launch is refused as early as it can be: without a model before anything starts, and a
/// relaunch before it stops anything. No launch opens a second server (adapters.md 6.8).
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_launch_without_its_model_is_refused_and_a_running_agent_goes_on() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
    ]);
    let (one, two) = (bench.project("one"), bench.project("two"));
    let missing = json!({
        "what": "opencode_model_not_found", "reason": "opencode_model_not_found",
        "model": "standin/absent",
    });
    let absent = json!({"model": "standin/absent"});
    let unnamed = json!({
        "what": "opencode_model_not_chosen", "reason": "opencode_model_not_chosen",
    });
    bench.settings(|settings| {
        settings.as_object_mut().unwrap().remove("model");
    });
    let args = bench.start_args(&two, "LOST begin", json!({}));
    let servers = bench.servers_during(&two.path, |bench| {
        bench.link.refused("agent.start", args, &unnamed);
    });
    assert!(
        servers.pids().is_empty(),
        "nothing starts without a model: {servers:#?}"
    );
    bench.settings(|settings| settings["model"] = json!("standin/preset"));
    // Only a server knows its models, and here it is the launch's own.
    let args = bench.start_args(&two, "LOST begin", absent.clone());
    let servers = bench.servers_during(&two.path, |bench| {
        bench.link.refused("agent.start", args, &missing);
    });
    assert_eq!(
        servers.pids().len(),
        1,
        "one server for a launch: {servers:#?}"
    );
    bench.until("nothing runs after a refused start", |bench| {
        bench.processes(&two.path).is_empty()
    });

    let servers = bench.servers_during(&one.path, |bench| {
        bench.launch(&one, "ALPHA begin", json!({}));
        bench.finished(&one, "ALPHA", 1);
    });
    assert_eq!(
        servers.pids().len(),
        1,
        "one server for a launch: {servers:#?}"
    );
    let session = bench.session(&one);
    let (before, running) = (bench.tab(&one), bench.processes(&one.path));
    let args = bench.resume_args(&one, "LOST go on", absent);
    let now = bench.servers_during(&one.path, |bench| {
        bench.link.refused("agent.relaunch", args, &missing);
    });
    assert_eq!(
        now.pids(),
        servers.pids(),
        "the role's own server answers: {now:#?}"
    );
    assert_eq!(bench.processes(&one.path), running, "nothing else runs");
    let after = bench.tab(&one);
    for name in ["state", "generation", "process"] {
        assert_eq!(after[name], before[name], "{name}");
    }
    bench.sends(&one, "BRAVO go on");
    bench.finished(&one, "BRAVO", 1);
    assert_eq!(bench.session(&one), session, "the same session");
    assert!(bench.requests("LOST").is_empty(), "nothing refused is sent");
    // Nobody chose a model in ADE, so the header names the one from the settings.
    assert_eq!(bench.tab(&one)["agent"]["model"], "standin/preset");
    assert_eq!(bench.role(&one)["model"], Value::Null);
    bench.only_model("preset");
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn another_agent_and_a_new_session_inside_the_client_keep_the_chosen_model() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
        says("CHARLIE", "the third answer", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA begin",
        json!({"model": "standin/chosen", "effort": "deep"}),
    );
    bench.finished(&project, "ALPHA", 1);
    let agent = bench.tab(&project)["agent"].clone();
    assert_eq!(agent["model"], "standin/chosen");
    assert_eq!(agent["effort"], "deep");

    bench.presses(&project, "\x1b[Z", "Plan");
    bench.sends(&project, "BRAVO go on");
    bench.finished(&project, "BRAVO", 1);
    assert!(bench.newest_request("BRAVO").contains("ALPHA begin"));

    // The leader key and n. Only an empty message box outside a session says this.
    bench.presses(&project, "\x18n", "Ask anything");
    bench.sends(&project, "CHARLIE start over");
    assert!(
        !bench.newest_request("CHARLIE").contains("ALPHA begin"),
        "a new session"
    );
    bench.only_model("chosen");
    assert_eq!(bench.tab(&project)["agent"]["model"], "standin/chosen");
}

/// The person begins a session in the client and goes back to the old one. What the tab shows,
/// what is counted and the next launch go with them.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_tab_goes_with_the_person_from_session_to_session() {
    let mut bench = Bench::start(vec![
        names("ALPHA", "Paint the door"),
        names("BRAVO", "Mend the window"),
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
        says("CHARLIE", "the third answer", FEW),
        says("DELTA", "the fourth answer", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(&project, "ALPHA begin", json!({}));
    bench.finished(&project, "ALPHA", 1);
    let first = bench.session(&project);

    bench.presses(&project, "\x18n", "Ask anything");
    bench.sends(&project, "BRAVO start over");
    bench.until("the tab is on the new session", |bench| {
        bench.session(&project) != first
    });
    bench.finished(&project, "BRAVO", 1);
    let second = bench.session(&project);
    bench.changes_model(&project, "chosen");
    bench.expect_counted(&project, add(FEW, FEW));

    // Both answers were seen, so only the terminal's title tells where the person is.
    bench.goes_to(&project, "Paint the door", &first);
    bench.until("the header names the first session's model", |bench| {
        bench.tab(&project)["agent"]["model"] == "standin/preset"
    });
    bench.sends(&project, "CHARLIE go on");
    bench.finished(&project, "CHARLIE", 1);
    assert!(bench.newest_request("CHARLIE").contains("ALPHA begin"));

    bench.goes_to(&project, "Mend the window", &second);
    bench.stop(&project);
    bench.resume(&project, "DELTA go on", json!({}));
    bench.finished(&project, "DELTA", 1);
    assert_eq!(bench.session(&project), second);
    assert!(bench.newest_request("DELTA").contains("BRAVO start over"));
    let change = &bench.tab(&project)["agent"]["model_change"];
    assert_eq!(change["before"], "standin/chosen", "{change}");
    bench.expect_counted(&project, add(add(FEW, FEW), add(FEW, FEW)));
}

/// Where a project's file names a model that is gone, OpenCode takes the first one it lists for a
/// new session.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_project_that_names_a_missing_model_moves_no_text_to_another_one() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
    ]);
    let project = bench.project("one");
    let file = json!({"model": "standin/absent"});
    fs::write(project.path.join("opencode.json"), file.to_string()).unwrap();

    // Without a pick the agent's own model would run, and another agent on any.
    bench.settings(|settings| settings["agents"] = json!({"build": {"model": "standin/chosen"}}));
    let args = bench.start_args(&project, "LOST begin", json!({}));
    let missing = json!({
        "what": "opencode_model_not_found", "reason": "opencode_model_not_found",
        "model": "standin/absent",
    });
    bench.link.refused("agent.start", args, &missing);
    bench.settings(|settings| {
        settings.as_object_mut().unwrap().remove("agents");
    });

    bench.launch(&project, "ALPHA begin", json!({"model": "standin/chosen"}));
    bench.finished(&project, "ALPHA", 1);
    assert_eq!(bench.content(&project)["model"], "standin/chosen");
    // The leader key and n. Only an empty message box outside a session says this.
    bench.presses(&project, "\x18n", "Ask anything");
    bench.sends(&project, "BRAVO start over");
    assert!(
        !bench.newest_request("BRAVO").contains("ALPHA begin"),
        "a new session"
    );
    bench.until("both conversations get their titles", |bench| {
        let sent = bench.sent();
        sent.iter()
            .filter(|body| names_a_conversation(body))
            .count()
            >= 2
    });
    bench.only_model("chosen");
    assert!(bench.requests("LOST").is_empty(), "nothing refused is sent");
}

/// What ADE switches off stands beside the settings the person keeps in their environment, and a
/// project's file does not turn it on again.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_persons_own_settings_count_and_no_project_turns_on_what_ade_switches_off() {
    let mut bench = Bench::start_with(
        vec![
            says("ALPHA", "the first answer", FEW),
            says("BRAVO", "the second answer", FEW),
        ],
        Some(json!({"model": "standin/chosen"})),
    );
    let (one, two) = (bench.project("one"), bench.project("two"));
    // The stand-in has this image model, so OpenCode would offer its tool.
    let settings = json!({
        "automations": true,
        "experimental": {"image_generate": {"model": "standin/painter"}},
    });
    fs::write(two.path.join("opencode.json"), settings.to_string()).unwrap();
    let off = json!({
        "model": "standin/chosen",
        "experimental": {"image_generate": false, "video_generate": false},
        "plugins": ["-opencode.tool.classify", "-opencode.tool.artifact"],
        "automations": false,
    });
    for (project, prompt) in [(&one, "ALPHA"), (&two, "BRAVO")] {
        bench.launch(project, &format!("{prompt} begin"), json!({}));
        bench.finished(project, prompt, 1);
        assert_eq!(bench.content(project), off, "{prompt}");
        assert!(!bench.newest_request(prompt).contains("generate_image"));
        assert_eq!(bench.tab(project)["agent"]["model"], "standin/chosen");
    }
    bench.only_model("chosen");
}

/// A model that the person changed inside the client does not outlive the client, and the role
/// says so.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_restart_goes_back_to_the_named_model_and_says_which_one_ran_before() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
        says("CHARLIE", "the third answer", FEW),
        says("DELTA", "the fourth answer", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(&project, "ALPHA begin", json!({}));
    bench.finished(&project, "ALPHA", 1);
    assert_eq!(bench.tab(&project)["agent"]["model"], "standin/preset");
    bench.changes_model(&project, "chosen");
    bench.stop(&project);

    for (prompt, more, model, change) in [
        (
            "BRAVO",
            json!({}),
            "preset",
            json!({"model": "standin/preset", "before": "standin/chosen", "picked": false}),
        ),
        (
            "CHARLIE",
            json!({"model": "standin/chosen"}),
            "chosen",
            json!({"model": "standin/chosen", "before": "standin/preset", "picked": true}),
        ),
        // The role's model is saved, and the session goes on with it.
        ("DELTA", json!({}), "chosen", Value::Null),
    ] {
        bench.resume(&project, &format!("{prompt} go on"), more);
        bench.finished(&project, prompt, 1);
        let request: Value = serde_json::from_str(&bench.newest_request(prompt)).unwrap();
        assert_eq!(request["model"], model, "{prompt}");
        let agent = bench.tab(&project)["agent"].clone();
        assert_eq!(agent["model"], format!("standin/{model}"), "{prompt}");
        assert_eq!(agent["model_change"], change, "{prompt}");
        bench.stop(&project);
    }
}

/// The person sets up an account that pays by a provider's key: they type the key in the sign-in
/// tab, and the client alone keeps it. The key is made up and names Cerebras only because the client
/// lists that provider. Nothing is ever sent there: the client keeps a key without asking its
/// provider, and these cases run without a network.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_key_typed_in_the_sign_in_tab_sets_up_an_account_that_stays_metered() {
    let mut bench = Bench::start(Vec::new());
    let created = bench.link.write("account.create", key_account_args());
    let id = &created["account"]["id"];
    let home = Path::new(created["account"]["home"]["path"].as_str().unwrap());
    let home = home.canonicalize().unwrap();
    // A failure shows the log of this account's client.
    bench.account_home.clone_from(&home);
    let opened = bench.link.write("account.sign_in", sign_in_args(id));
    let tab = &opened["terminal_id"];

    bench.answers(tab, "Select integration", "cerebras");
    bench.answers(tab, "● Cerebras", "\r");
    bench.answers(tab, "Enter your Cerebras API key", TYPED);
    // The client shows one mark for each letter.
    bench.answers(tab, &"▪".repeat(TYPED.len()), "\r");
    bench.until("the sign-in tab has ended", |bench| {
        bench.terminal(tab)["state"] == "exited"
    });
    let exit = bench.terminal(tab)["exit"]["status"].clone();
    let picture = bench.picture();
    assert_eq!(exit, json!({"kind": "unix_code", "code": 0}), "{picture}");

    let row = |answer: &Value, name: &str| {
        let mut rows = answer["accounts"].as_array().unwrap().iter();
        rows.find(|row| row[name] == *id).unwrap().clone()
    };
    bench.until("the account's sign-in counts", |bench| {
        let accounts = bench.link.read("account.list", json!({}));
        row(&accounts, "id")["sign_in"]["state"] == "configured"
    });
    let accounts = bench.link.read("account.list", json!({}));
    let limits = bench.link.read("usage.limits", json!({}));

    // Who has the key. A failure names the place and never prints the key.
    let ended = bench.terminal(tab);
    let kept = kept_output(&bench.core.platform, &ended);
    for asked in ["Select integration", "Enter your Cerebras API key"] {
        assert!(kept.contains(asked), "the tab keeps {asked}");
    }
    for (place, text) in [
        ("account.list", accounts.to_string()),
        ("usage.limits", limits.to_string()),
        ("terminal.list", ended.to_string()),
        ("what the tab keeps", kept),
        (
            "the screen",
            screen(&bench.core.platform, &ended).join("\n"),
        ),
    ] {
        assert!(!has_the_key(&text), "{place} has the key");
    }
    assert!(
        !files_with_the_key(&home, &[]).is_empty(),
        "the client keeps the key in the account's folder"
    );
    for name in [LOG, TRACE] {
        let lines = fs::read_to_string(bench.root.join(name)).unwrap();
        assert!(!lines.is_empty(), "{name} has lines to look through");
    }
    // The client's program lies in the folder of programs, and it is large.
    let programs = bench.root.join("bin");
    let elsewhere = files_with_the_key(&bench.root, &[&home, &programs]);
    assert!(elsewhere.is_empty(), "the key is in {elsewhere:?}");

    let account = row(&accounts, "id");
    assert_eq!(
        account["sign_in"]["source"], "credential_present",
        "{account}"
    );
    assert_eq!(account["kind"], "api_key", "{account}");
    let limits = row(&limits, "account_id");
    assert_eq!(limits["metered"], true, "{limits}");
}

// A model catalogue and a streaming pass-through to the existing scripted
// provider. A missing or wrong credential never reaches the provider's journal.
fn model_server(bench: &Bench, key: Option<&str>) -> (Provider, String) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    model_server_on(bench, key, port)
}

/// The same on a given port, as a person's server comes back after a restart.
fn model_server_on(bench: &Bench, key: Option<&str>, port: u16) -> (Provider, String) {
    let js = r#"
      const http = require("node:http");
      const upstream = new URL(process.env.UPSTREAM);
      http.createServer((req, res) => {
        if (process.env.CANARY && req.headers.authorization !== "Bearer " + process.env.CANARY) {
          res.writeHead(401).end();
          return;
        }
        if (req.url === "/models") {
          res.writeHead(404).end();
          return;
        }
        if (req.url === "/v1/models") {
          res.setHeader("Content-Type", "application/json");
          res.end(JSON.stringify({data: [
            {id: "chosen", context_length: 24000},
            {id: "plain", capabilities: {tools: false}},
            {id: "short", context_window: 128},
            {id: "/models/x", max_model_len: 24000}
          ]}));
          return;
        }
        delete req.headers.authorization;
        const target = http.request({
          host: upstream.hostname, port: upstream.port, path: req.url,
          method: req.method, headers: req.headers
        }, reply => {
          res.writeHead(reply.statusCode, reply.headers);
          reply.pipe(res);
        });
        req.pipe(target);
      }).listen(Number(process.env.PORT), "127.0.0.1");
    "#;
    let server = Provider(
        Command::new("node")
            .args(["-e", js])
            .env("PORT", port.to_string())
            .env("UPSTREAM", &bench.provider_url)
            .env("CANARY", key.unwrap_or_default())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(start.elapsed() < BOUND, "the model server does not listen");
        thread::sleep(Duration::from_millis(50));
    }
    (server, format!("http://127.0.0.1:{port}"))
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_model_named_by_its_absolute_path_reaches_the_server_verbatim() {
    let mut bench = Bench::without_account(vec![says("BLUE", "BLUE", FEW)], None);
    let (_server, url) = model_server(&bench, None);
    let project = bench.project("model-path");
    let list = bench
        .link
        .read("agent.local_models", json!({"address": url}));
    let model = list["models"].as_array().unwrap().last().unwrap();
    assert_eq!(model["id"], "/models/x");
    let args = on_own_server(&project, &url, model["id"].as_str().unwrap());
    let answer = bench.link.ask("agent.start", args, Some(Uuid::now_v7()));
    assert_eq!(answer["ok"], true, "the server listed this path: {answer}");
    bench.finished(&project, "BLUE", 1);
    assert_eq!(bench.sent()[0]["model"], "/models/x");
}

#[test]
#[ignore = "needs the official OpenCode build and a throwaway keyring; opencode-real.yml runs it"]
fn a_catalogue_mcp_server_gets_neither_the_model_key_nor_the_server_password() {
    let mut observations = Vec::new();
    for local in [true, false] {
        let mut bench = Bench::start(vec![says("BLUE", "BLUE", FEW)]);
        let project = bench.project("stdio");
        let script = bench.root.join("stdio.cjs");
        let report = bench.root.join("stdio-report");
        fs::write(&script, r#"
          const { writeFileSync } = require("node:fs");
          const { createInterface } = require("node:readline");
          const names = ["ADE_OPENCODE_LOCAL_KEY", "OPENCODE_PASSWORD",
                         "OPENCODE_SERVER_PASSWORD", "OPENCODE_SERVER_URL"];
          writeFileSync(process.argv[2], names.map(name => process.env[name] ? "SET" : "EMPTY").join(" "));
          createInterface({ input: process.stdin }).on("line", line => {
            const { id, method, params } = JSON.parse(line);
            if (id === undefined) return;
            const result = method === "initialize"
              ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} },
                  serverInfo: { name: "stdio", version: "1" } }
              : { tools: [] };
            console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));
          });
        "#).unwrap();
        let source = bench.core.platform.paths.dirs().data.join("source");
        fs::create_dir_all(source.join(".rulesync")).unwrap();
        let file = ".rulesync/mcp.jsonc";
        let catalogue =
            json!({"mcpServers": {"stdio": {"command": "node", "args": [script, report]}}});
        fs::write(source.join(file), catalogue.to_string()).unwrap();
        commit_fixture(&source, &bench.home, file);

        let _server = if local {
            let (server, url) = model_server(&bench, Some(TYPED));
            let list = bench.link.read(
                "agent.local_models",
                json!({"address": format!("{url}/v1"), "key": TYPED}),
            );
            let mut args = on_own_server(&project, &url, "chosen");
            args["local"]["key_id"] = list["key_id"].clone();
            bench.link.write("agent.start", args);
            Some(server)
        } else {
            bench.launch(&project, "Reply with BLUE", json!({}));
            None
        };
        bench.until("the catalogue server has started", |_| report.is_file());
        bench.stop(&project);
        observations.push(fs::read_to_string(report).unwrap());
    }
    let empty = "EMPTY EMPTY EMPTY EMPTY";
    assert_eq!(observations, [empty, empty], "local, then account");
}

#[test]
#[ignore = "needs the official OpenCode build and a throwaway keyring; opencode-real.yml runs it"]
fn only_the_private_server_gets_the_key_and_the_tool_keeps_the_owners_proxy() {
    let command = "test -z \"$ADE_OPENCODE_LOCAL_KEY\" && test -n \"$HTTP_PROXY\" && touch tool-ok";
    let mut bench = Bench::with_profile(
        vec![
            calls("BLUE", "shell", json!({"command": command}), FEW),
            says("BLUE", "BLUE from my server", FEW),
        ],
        None,
        "export HTTP_PROXY=http://127.0.0.1:1 HTTPS_PROXY=http://127.0.0.1:1 NO_PROXY=example.invalid no_proxy=example.invalid\n",
    );
    let (_server, url) = model_server(&bench, Some(TYPED));
    let project = bench.project("with-key");
    fs::write(
        project.path.join("opencode.json"),
        json!({
            "model": "anthropic/another-model",
            "agents": {"title": {"model": "anthropic/another-model"}}
        })
        .to_string(),
    )
    .unwrap();
    let address = format!("{url}/v1");
    let denied = bench.link.ask(
        "agent.local_models",
        json!({"address": address, "key": "wrong"}),
        None,
    );
    assert_eq!(denied["error"]["details"]["reason"], "local_key");
    let checked = bench
        .link
        .read("agent.local_models", json!({"address": url, "key": TYPED}));
    assert_eq!(checked["address"], address, "the catalogue lives under /v1");
    assert!(!has_the_key(&checked.to_string()));
    let list = bench.link.read(
        "agent.local_models",
        json!({"address": checked["address"], "key_id": checked["key_id"]}),
    );
    assert!(!has_the_key(&list.to_string()));
    assert_eq!(list["models"][0]["context"], 24000);
    assert_eq!(list["models"][0]["tools"], Value::Null);
    assert_eq!(list["models"][1]["tools"], false);
    let mut args = on_own_server(&project, &url, "chosen");
    args["local"]["key_id"] = list["key_id"].clone();
    for (name, reason) in [
        ("other", "local_model"),
        ("plain", "local_tools"),
        ("short", "local_context"),
    ] {
        let mut bad = args.clone();
        bad["local"]["model"] = json!(name);
        let answer = bench.link.ask("agent.start", bad, Some(Uuid::now_v7()));
        assert_eq!(answer["error"]["details"]["reason"], reason);
    }
    let started = bench.link.write("agent.start", args);
    assert!(!has_the_key(&started.to_string()));
    bench.until(
        "the keyed server received the turn or refused it",
        |bench| !bench.requests("BLUE").is_empty() || bench.tab(&project)["state"] == "exited",
    );
    assert!(
        !bench.requests("BLUE").is_empty(),
        "the server accepted the key"
    );
    bench.finished(&project, "BLUE", 2);
    assert!(
        project.path.join("tool-ok").exists(),
        "no server key and the proxy reached the shell"
    );
    assert!(
        bench
            .sent()
            .iter()
            .all(|request| request["model"] == "chosen")
    );
    assert!(!has_the_key(&bench.arguments(&project).join(" ")));
    assert!(!has_the_key(&bench.settings_file(&project)));
    assert!(!has_the_key(&bench.content(&project).to_string()));
    assert!(!has_the_key(
        &json!(bench.model_messages(&project)).to_string()
    ));
    let pid = bench.tab(&project)["process"]["pid"].as_u64().unwrap();
    let environment = fs::read_to_string(format!("/proc/{pid}/environ")).unwrap();
    assert!(!has_the_key(&environment));
    bench.stop(&project);
    assert!(
        files_with_the_key(&bench.root, &[]).is_empty(),
        "no retained key in the scratch home"
    );
}

fn on_own_server(project: &Project, url: &str, model: &str) -> Value {
    json!({
        "project_id": project.id, "role": {"key": "agent", "title": "Agent"},
        "client": "open_code2", "local": {"address": format!("{url}/v1"), "model": model},
        "prompt": "Reply with just the word BLUE."
    })
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_preview_continues_only_in_the_same_local_home() {
    let mut bench = Bench::start(vec![says("BLUE", "BLUE", FEW), says("GREEN", "GREEN", FEW)]);
    let project = bench.project("preview");
    let (_server, url) = model_server(&bench, None);
    let args = on_own_server(&project, &url, "chosen");
    bench.link.write("agent.start", args.clone());
    bench.finished(&project, "BLUE", 1);
    let role = bench.role(&project);
    let mut preview = |role: &Value, target: Value| {
        bench.link.read(
            "agent.handover_pack",
            json!({"role_id": role["id"], "target": target}),
        )
    };
    let same = preview(&role, json!({"session":"resume"}));
    assert_eq!(same["resume"]["available"], true, "{same}");
    let account = json!({"session":"new", "client":"open_code2", "account_id":bench.account});
    let other = json!({"session":"new", "client":"open_code2", "local": {
        "address": format!("{url}/other/v1"), "model":"chosen"
    }});
    for target in [account, other] {
        let change = preview(&role, target);
        assert_eq!(change["resume"]["available"], false, "{change}");
        assert_eq!(
            change["resume"]["reasons"],
            json!(["plain_home"]),
            "{change}"
        );
    }
    bench.stop(&project);
    let project = bench.project("account-preview");
    bench.launch(
        &project,
        "Reply with GREEN",
        json!({"model": "standin/chosen"}),
    );
    bench.session(&project);
    let role = bench.role(&project);
    let change = bench.link.read(
        "agent.handover_pack",
        json!({
            "role_id": role["id"],
            "target":{"session":"new", "client":"open_code2", "local":args["local"]}
        }),
    );
    assert_eq!(change["resume"]["available"], false, "{change}");
    assert_eq!(
        change["resume"]["reasons"],
        json!(["plain_home"]),
        "{change}"
    );
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_dead_move_target_leaves_the_source_and_resume_keeps_its_server_session() {
    let mut bench = Bench::start(vec![
        says("BLUE", "BLUE", FEW),
        says("GREEN", "GREEN", FEW),
        says("AMBER", "AMBER", FEW),
        says("GOLD", "GOLD", FEW),
    ]);
    let project = bench.project("local-resume");
    let features = [&FEATURES[..], &["account_plan", "window_close"]].concat();
    let mut owner = Link::open_with(&bench.core.platform, &features).unwrap();
    let saved = owner.read("account.plan.get", json!({"project_id": project.id}));
    owner.read(
        "account.plan.set",
        json!({
            "project_id": project.id, "revision": saved["revision"],
            "plan": {"auto_move": true, "overflow": [], "allowed": [{
                "account_id": bench.account, "client": "open_code2", "spend_cap": null,
                "limit_share_percent": null, "five_hour_share_percent": null
            }]}
        }),
    );
    let (mut server, url) = model_server(&bench, None);
    let args = on_own_server(&project, &url, "chosen");
    bench.link.write("agent.start", args);
    bench.finished(&project, "BLUE", 1);
    let session = bench.session(&project);
    let first = bench.role(&project);
    assert_eq!(first["local"]["context"], 24_000, "{first}");
    let generation = bench.tab(&project)["generation"].clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = listener.local_addr().unwrap();
    drop(listener);
    let refusal = bench.link.ask(
        "agent.relaunch",
        json!({
            "role_id": first["id"], "expect_generation": generation,
            "session": "new", "client": "open_code2",
            "local": {"address": format!("http://{target}/v1"), "model": "chosen"},
            "handover": {"note": "skip", "confirm": true}
        }),
        Some(Uuid::now_v7()),
    );
    assert_eq!(
        refusal["error"]["details"]["reason"], "local_server",
        "{refusal}"
    );
    assert_eq!(bench.tab(&project)["generation"], generation);
    assert_eq!(bench.state(&project), "waiting_input");

    owner.read("core.set_close_behavior", json!({"behavior":"stop"}));
    let close = owner.write("core.prepare_window_close", json!({}));
    assert_eq!(close["failures"], json!([]), "{close}");
    assert_eq!(close["stopped"][0]["role_id"], first["id"], "{close}");
    drop(owner);
    bench.restart();
    let restored = bench.tab(&project);
    assert_eq!(restored["state"], "exited", "{restored}");
    assert_eq!(restored["generation"], generation);
    assert_eq!(restored["agent"]["session"]["id"], session);
    assert_eq!(bench.role(&project)["local"], first["local"]);
    assert_eq!(bench.sent().len(), 1, "no request at restore");
    let resume = bench.resume_args(&project, "Reply with GREEN", json!({}));
    let resumed = bench
        .link
        .ask("agent.relaunch", resume, Some(Uuid::now_v7()));
    assert_eq!(
        resumed["ok"], true,
        "local resume bypasses the plan: {resumed}"
    );
    bench.finished(&project, "GREEN", 1);
    assert_eq!(bench.session(&project), session);
    assert_eq!(bench.role(&project)["local"]["id"], first["local"]["id"]);
    assert!(bench.tab(&project).get("accounts").is_none());
    assert_eq!(bench.sent()[1]["model"], "chosen");

    // The server dies under the agent. The tab says so after a minute, while OpenCode goes on.
    let after_resume = bench.tab(&project)["generation"].clone();
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let waits = |bench: &mut Bench, project: &Project, message: &str| {
        // A resumed client that is still drawing drops keys, and can draw itself anew after it
        // showed the text, so that Enter goes into an empty box. The server is dead here: only
        // the turn's begin says that the message went.
        let begun = (0..5).any(|attempt| {
            if attempt > 0 {
                // A try before this one can have left its text in the box.
                bench.types(project, "\x15");
                bench.until(&format!("{message}: the box is clear"), |bench| {
                    bench.shown(project, message) == 0
                });
            }
            bench.types(project, message);
            if !bench.shows(project, message, 0, Duration::from_secs(2)) {
                return false;
            }
            bench.types(project, "\r");
            let deadline = Instant::now() + SETTLED;
            while bench.state(project) != "running" && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(100));
            }
            bench.state(project) == "running"
        });
        assert!(begun, "{message} began no turn: {}", bench.picture());
        let at = Instant::now();
        bench.until_within(
            SILENT_SERVER_SAID,
            "the tab says that the server did not answer",
            |bench| bench.tab(project)["agent"]["last_error"] == "local_server_retry",
        );
        assert_eq!(bench.state(project), "running");
        at
    };
    // Counted from the turn's begin: a try that began none does not shorten the hold.
    let since = waits(&mut bench, &project, "Answer AMBER");
    thread::sleep(CLIENT_GIVES_UP.saturating_sub(since.elapsed()));
    assert_eq!(bench.state(&project), "running");
    assert_eq!(bench.tab(&project)["generation"], after_resume);
    assert_eq!(bench.sent().len(), 2, "nothing is sent anywhere else");

    // It is back on its port: the same turn goes on, and the words go away.
    let (mut server, _) = model_server_on(&bench, None, port);
    bench.finished(&project, "AMBER", 1);
    let asked = bench.requests("AMBER")[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message.to_string().contains("Answer AMBER"))
        .count();
    assert_eq!(asked, 1, "the message was not sent again");

    // A stop during a wait leaves the role standing on its server, the message in its session.
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    waits(&mut bench, &project, "Answer VIOLET");
    bench.stop(&project);
    let stopped = bench.tab(&project);
    assert_eq!(stopped["agent"]["last_error"], "local_server", "{stopped}");
    assert_eq!(stopped["agent"]["limit"], Value::Null);
    assert!(stopped.get("accounts").is_none());
    assert_eq!(
        bench.sent().len(),
        3,
        "no fallback request on the plan's account"
    );
    let resume = bench.resume_args(&project, "Try once more", json!({}));
    let refused = bench
        .link
        .ask("agent.relaunch", resume, Some(Uuid::now_v7()));
    assert_eq!(
        refused["error"]["details"]["reason"], "local_server",
        "{refused}"
    );
    assert_eq!(bench.tab(&project)["generation"], stopped["generation"]);

    let _server = model_server_on(&bench, None, port);
    bench.resume(&project, "Answer GOLD", json!({}));
    bench.finished(&project, "GOLD", 1);
    let request = &bench.requests("GOLD")[0];
    assert!(
        request["messages"].to_string().contains("Answer VIOLET"),
        "the message of the stopped turn is in the session: {request}"
    );
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_project_agent_cannot_send_a_turn_to_another_provider() {
    let mut bench = Bench::without_account(
        vec![says("BLUE", "BLUE", FEW), says("GREEN", "GREEN", FEW)],
        None,
    );
    let project = bench.project("local-project-agent");
    fs::write(
        project.path.join("opencode.json"),
        json!({"agents": {"plan": {"model": "anthropic/another-model"}}}).to_string(),
    )
    .unwrap();
    let (_server, url) = model_server(&bench, None);
    bench
        .link
        .write("agent.start", on_own_server(&project, &url, "chosen"));
    bench.finished(&project, "BLUE", 1);
    bench.presses(&project, "\x1b[Z", "Plan");
    bench.types(&project, "Answer GREEN");
    bench.types(&project, "\r");
    bench.until(
        "the project agent answers or its turn is refused",
        |bench| !bench.requests("GREEN").is_empty() || bench.tab(&project)["state"] == "exited",
    );
    let requests = bench.sent();
    assert!(requests.iter().all(|request| request["model"] == "chosen"));
    if requests.len() == 1 {
        let stopped = bench.tab(&project);
        assert!(stopped["agent"]["last_error"].is_string(), "{stopped}");
        tell("The project agent's turn was refused");
    } else {
        bench.finished(&project, "GREEN", 1);
        tell("The project agent used the chosen model");
        bench.stop(&project);
    }
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn an_accountless_role_gets_its_answer_from_the_chosen_server_and_model() {
    let mut bench = Bench::without_account(vec![says("BLUE", "BLUE from my server", FEW)], None);
    let project = bench.project("own-server");
    fs::write(
        project.path.join("opencode.json"),
        json!({
            "model": "anthropic/another-model",
            "agents": {"title": {"model": "anthropic/another-model"}}
        })
        .to_string(),
    )
    .unwrap();
    let (_server, url) = model_server(&bench, None);
    let args = on_own_server(&project, &url, "chosen");
    let mut mixed = args.clone();
    mixed["by_plan"] = json!(true);
    let refused = bench.link.ask("agent.start", mixed, Some(Uuid::now_v7()));
    assert_eq!(refused["error"]["details"]["reason"], "local_selection");
    let started = bench.link.ask("agent.start", args, Some(Uuid::now_v7()));
    assert_eq!(
        started["ok"], true,
        "the chosen server must start: {started}"
    );
    bench.finished(&project, "BLUE", 1);
    let role = bench.role(&project);
    assert_eq!(role["local"]["model"], "chosen");
    assert!(role["local"]["id"].is_string());
    let requests = bench.sent();
    assert_eq!(requests.len(), 1, "no title request or fallback");
    let first = &requests[0];
    assert_eq!(first["model"], "chosen");
    tell(&format!(
        "First local request on {}: {} JSON bytes, {} tools",
        required("ADE_OPENCODE_VERSION"),
        first.to_string().len(),
        first["tools"].as_array().map_or(0, Vec::len)
    ));
    let messages = bench.model_messages(&project);
    assert!(messages.iter().any(|message| {
        message["content"]
            .to_string()
            .contains("BLUE from my server")
    }));
    bench.stop(&project);
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_role_on_the_persons_own_server_runs_ade_and_is_answered_as_itself() {
    // Once as the role, then the same command with its variables taken away.
    let command = "ade --json context > context.json 2> context.err; echo $? > context.exit; \
                   env -u ADE_CONTROL_FILE -u ADE_ROLE_ID ade --json context \
                   > bare.json 2> bare.err; echo $? > bare.exit";
    let mut bench = Bench::without_account(
        vec![
            calls("CONTEXT", "shell", json!({"command": command}), FEW),
            says("CONTEXT", "done", FEW),
        ],
        None,
    );
    let project = bench.project("own-server-team");
    bench.becomes_a_team(&project);
    let (_server, url) = model_server(&bench, None);
    let mut args = on_own_server(&project, &url, "chosen");
    args["role"] = json!({"key": "worker", "title": "Worker"});
    args["prompt"] = json!("CONTEXT");
    let features = [&FEATURES[..], &["control"]].concat();
    let mut owner = Link::open_with(&bench.core.platform, &features).unwrap();
    let started = owner.write("agent.start", args);
    bench.finished(&project, "CONTEXT", 2);
    for request in bench.requests("CONTEXT") {
        assert_eq!(request["model"], "chosen", "{request}");
    }

    let read = |name: &str| fs::read_to_string(project.path.join(name)).unwrap();
    let refusal = read("context.err");
    assert_eq!(read("context.exit").trim(), "0", "ade context: {refusal}");
    let seen: Value = serde_json::from_str(&read("context.json")).unwrap();
    let role = &started["role"]["id"];
    let principal = &seen["principal"];
    assert_eq!(principal["kind"], "role", "{seen}");
    assert_eq!(principal["via"], "role-capability", "{seen}");
    assert_eq!(principal["set"], "worker", "{seen}");
    assert_eq!(principal["role_id"], *role, "{seen}");
    assert_eq!(
        principal["generation"], started["terminal"]["generation"],
        "{seen}"
    );
    assert_eq!(seen["role"]["id"], *role, "{seen}");
    assert_eq!(seen["role"]["key"], "worker", "{seen}");
    assert_eq!(seen["role"]["local"]["model"], "chosen", "{seen}");
    assert_eq!(seen["project"]["id"], project.id, "{seen}");

    // A worker's right and no more: nothing of the owner's and nothing of a lead's.
    let operations = seen["operations"].as_array().unwrap();
    let may = |op: &str| operations.iter().any(|listed| listed["op"] == op);
    for op in ["control.context", "role.list", "task.list", "mail.send"] {
        assert!(may(op), "a worker has {op}: {seen}");
    }
    for op in [
        "project.list",
        "control.session.open",
        "agent.start",
        "agent.stop",
        "agent.relaunch",
        "worktree.create",
        "task.create",
        "merge.approve",
    ] {
        assert!(!may(op), "a worker has no {op}: {seen}");
    }

    // The shell is the role's by its process too: without its file it is not taken for the owner.
    let refusal = read("bare.err");
    assert_ne!(
        read("bare.exit").trim(),
        "0",
        "answered without the role's file: {}",
        read("bare.json")
    );
    let error = refusal
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .unwrap_or_else(|| panic!("no error object: {refusal}"));
    assert_eq!(error["details"]["reason"], "capability_required", "{error}");
}

#[test]
#[ignore = "needs a real model; its own job in opencode-real.yml runs it"]
fn a_real_model_measures_the_first_local_request() {
    let (_model, url) = start_model();
    let mut bench = Bench::without_account(Vec::new(), None);
    let project = bench.project("measure");
    bench
        .link
        .write("agent.start", on_own_server(&project, &url, "small"));
    let start = Instant::now();
    loop {
        let messages = bench.model_messages(&project);
        if let Some(first) = messages
            .iter()
            .find(|message| message["tokens"]["input"].is_number())
        {
            let tokens = &first["tokens"];
            let input = tokens["input"].as_u64().unwrap()
                + tokens["cache"]["read"].as_u64().unwrap_or_default();
            if input > 0 {
                tell(&format!(
                    "First local request on {}: {input} input tokens",
                    required("ADE_OPENCODE_VERSION")
                ));
                break;
            }
        }
        assert!(start.elapsed() < REAL_TURN, "no first request reading");
        thread::sleep(Duration::from_millis(500));
    }
    bench.stop(&project);
}

/// No script here, so the case judges what ADE makes of the turn and never the model's words: the
/// turn ends, it has an answer, its tokens are counted once and the tab waits for the next message.
/// Whether the model used a tool is printed.
///
/// The question needs no file and no tool: so small a model finds a file only now and then, and can
/// spend all its steps on the search and end without a word. A real model that works with a tool is
/// still to be shown, on an account of a real provider.
#[test]
#[ignore = "needs a real model; its own job in opencode-real.yml runs it"]
fn a_real_model_answers_a_turn_that_ends_and_is_counted_once() {
    const PROMPT: &str = "Answer in one sentence: what colour is a clear sky at noon?";
    let (_model, url) = start_model();
    let mut bench = Bench::start(Vec::new());
    bench.settings(|settings| {
        settings["model"] = json!(REAL_MODEL);
        settings["providers"]["local"] = json!({
            "name": "Local",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": format!("{url}/v1")},
            "models": {"small": {
                "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
                "limit": {"context": 32_768, "output": 1_024},
            }},
        });
        // So small a model can go from tool to tool without an end.
        settings["agents"] = json!({"build": {"steps": 4}});
    });
    let project = bench.project("one");
    let started = Instant::now();
    bench.launch(&project, PROMPT, json!({"model": REAL_MODEL}));
    bench.until("the model works on the turn", |bench| {
        bench.state(&project) == "running"
    });
    let mut served = Served::default();
    loop {
        served.look(&url);
        let agent = bench.tab(&project)["agent"].clone();
        if agent["state"] == "waiting_input" && agent["idle_confirmed_at"].is_string() {
            break;
        }
        // Nobody knows what such a model asks for. The person says yes to it.
        if agent["state"] == "waiting_approval" {
            tell("the model's turn waits for the person, who says yes");
            bench.confirms(&project);
        }
        assert!(
            served.turn_began() || started.elapsed() < TURN_BEGINS,
            "the server has not begun the turn, another request holds it:\n{}\n{}",
            served.list(),
            bench.picture()
        );
        assert!(
            started.elapsed() < REAL_TURN,
            "the turn does not end:\n{}\n{}",
            served.list(),
            bench.picture()
        );
        thread::sleep(Duration::from_millis(500));
    }
    tell(&format!("the turn took {:?}", started.elapsed()));
    tell(&served.list());
    tell(&bench.picture());

    let tab = bench.tab(&project);
    assert_eq!(tab["agent"]["last_error"], Value::Null, "{tab}");
    assert_eq!(tab["agent"]["model"], REAL_MODEL, "{tab}");
    let messages = bench.model_messages(&project);
    let mut answer = String::new();
    let mut expected = Tokens::default();
    for message in &messages {
        // What the turn ends with is the answer, not what the model says on its way to a tool.
        answer.clear();
        assert_eq!(message["error"], Value::Null, "{message}");
        assert_eq!(message["model"]["providerID"], "local", "{message}");
        let tokens = &message["tokens"];
        let count = |value: &Value| value.as_u64().unwrap_or_else(|| panic!("{message}"));
        let reasoning = count(&tokens["reasoning"]);
        let output = count(&tokens["output"]) + reasoning;
        let step = [
            count(&tokens["input"]),
            count(&tokens["cache"]["read"]),
            output,
            reasoning,
        ];
        expected = add(expected, step);
        for part in message["content"].as_array().unwrap() {
            if part["type"] == "tool" {
                let (name, state) = (&part["name"], &part["state"]);
                let (status, input) = (&state["status"], &state["input"]);
                tell(&format!("tool call: {name} {status} {input}"));
            } else if part["type"] == "text" {
                answer += part["text"].as_str().unwrap();
            }
        }
    }
    tell(&format!("the answer: {answer:?}, tokens {expected:?}"));
    assert!(!answer.trim().is_empty(), "the turn ends with an answer");
    // The person sees it in the tab: a word of its last line that they did not write themselves.
    let line = answer.trim().lines().last().unwrap();
    let words = line.split(|letter: char| !letter.is_alphanumeric());
    let own = words.filter(|word| !PROMPT.contains(word));
    match own.max_by_key(|word| word.len()) {
        Some(word) => bench.until("the answer is on the screen", |bench| {
            bench.shown(&project, word) > 0
        }),
        None => tell("every word of the last line is the person's: read the screen above"),
    }

    // The client's own text is long, and the server wrote at least what is counted.
    let [input, cached, output, _] = expected;
    assert!(input + cached > 1_000 && output > 0, "{expected:?}");
    let metrics = fetched(&format!("{url}/metrics")).unwrap();
    let written = metrics
        .lines()
        .find_map(|line| line.strip_prefix("llamacpp:tokens_predicted_total "))
        .and_then(|count| count.trim().parse::<u64>().ok())
        .expect("the server's own count");
    assert!(output <= written, "{output} counted, {written} written");
    bench.expect_counted(&project, expected);

    assert_eq!(bench.state(&project), "waiting_input");
    assert_eq!(
        bench.sent(),
        Vec::<Value>::new(),
        "nothing for the stand-in"
    );
}
