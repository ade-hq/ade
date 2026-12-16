//! IPC and SQLite coverage with fake agent processes and a real fixture repository.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use ade_platform::{
    BaseEnvironment, BootId, Environment, ExactSurvivor, IpcStream, KillOutcome, LaunchSpec,
    PipedChild, PipedStdio, Platform, PlatformError, ProcessIdentity, ProcessSupervisor, PtyChild,
    PtyInput, PtyOutput, PtySize, PtySystem, RecordedTree, ShellInfo, Shells, Survivors, UserId,
    fake::{self, Event, FakeConfig, FakeHandle, ProcCtx},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

mod service_helpers;
use service_helpers::{Core, hello};

const BOUND: Duration = Duration::from_secs(3);

struct ShellPath {
    inner: Arc<dyn Shells>,
    bin: PathBuf,
}

impl Shells for ShellPath {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.inner.base_environment(refresh)?;
        base.env.set("PATH", &self.bin);
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.inner.resolve_program(name, env)
    }

    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.inner.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.inner.available()
    }
}

struct FixtureProcesses(Arc<dyn ProcessSupervisor>);

impl ProcessSupervisor for FixtureProcesses {
    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        if spec.program.file_name() == Some(OsStr::new("git")) {
            let mut spec = spec.clone();
            spec.env.set("ADE_FIXTURE_GIT_CWD", &spec.cwd);
            return self.0.spawn_piped(&spec, stdio);
        }
        self.0.spawn_piped(spec, stdio)
    }

    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError> {
        self.0.find_survivors(recorded)
    }

    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        self.0.kill_survivor(survivor)
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        self.0.current()
    }

    fn boot_id(&self) -> BootId {
        self.0.boot_id()
    }

    fn current_user(&self) -> UserId {
        self.0.current_user()
    }
}

struct Launch {
    generation: u64,
    client: &'static str,
    args: Vec<String>,
    input: mpsc::Receiver<(Instant, Vec<u8>)>,
}

struct FixturePty {
    inner: Arc<dyn PtySystem>,
    fail: Arc<AtomicBool>,
    backpressure: Arc<InputBackpressure>,
}

#[derive(Default)]
struct InputBackpressure {
    block: AtomicBool,
    writing: AtomicBool,
}

struct FixtureInput {
    inner: Box<dyn PtyInput>,
    backpressure: Arc<InputBackpressure>,
}

impl PtyInput for FixtureInput {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        if self.backpressure.block.load(Ordering::Acquire) {
            self.backpressure.writing.store(true, Ordering::Release);
            thread::sleep(wait);
            return Ok(0);
        }
        self.inner.write(bytes, wait)
    }
}

impl PtySystem for FixturePty {
    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        if self.fail.load(Ordering::Acquire) {
            return Err(PlatformError::NotFound {
                what: "fixture PTY program",
                detail: String::new(),
            });
        }
        let mut child = self.inner.spawn(spec, size, output)?;
        child.input = Box::new(FixtureInput {
            inner: child.input,
            backpressure: self.backpressure.clone(),
        });
        Ok(child)
    }
}

struct Fixture {
    core: Core,
    stream: Box<dyn IpcStream>,
    machine: FakeHandle,
    bin: PathBuf,
    root: PathBuf,
    state: PathBuf,
    db: Connection,
    launch: mpsc::Receiver<Launch>,
    fail_spawn: Arc<AtomicBool>,
    backpressure: Arc<InputBackpressure>,
    project: Value,
    _temp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(temp.path())).unwrap();
        let fail_spawn = Arc::new(AtomicBool::new(false));
        let backpressure = Arc::new(InputBackpressure::default());
        platform.pty = Arc::new(FixturePty {
            inner: platform.pty,
            fail: fail_spawn.clone(),
            backpressure: backpressure.clone(),
        });
        let root = platform.paths.home().join("project/handover");
        let state = platform.paths.dirs().state.clone();
        fs::create_dir_all(&root).unwrap();
        assert!(git(&root, &["init", "-b", "main"]).status.success());
        assert!(
            git(&root, &["commit", "--allow-empty", "-m", "fixture"])
                .status
                .success()
        );
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("git"), b"").unwrap();
        let git_root = root.clone();
        machine.register_program(
            bin.join("git"),
            Arc::new(move |ctx, args| {
                let root = ctx
                    .environment()
                    .get(OsStr::new("ADE_FIXTURE_GIT_CWD"))
                    .map_or(git_root.as_path(), Path::new);
                let output = git(root, &args.iter().map(String::as_str).collect::<Vec<_>>());
                let _ = ctx.write_out(&output.stdout);
                ctx.exit(output.status.code().unwrap_or(1) as u32);
            }),
        );
        let (send, launch) = mpsc::channel();
        for name in ["claude", "codex"] {
            let executable = bin.join(name);
            fs::write(&executable, b"").unwrap();
            let send = send.clone();
            machine.register_program(
                executable,
                Arc::new(move |ctx, args| {
                    if args == ["--version"] {
                        let version = if name == "claude" {
                            "2.1.341 (Claude Code)\n"
                        } else {
                            "codex-cli 0.175.0\n"
                        };
                        ctx.write_out(version.as_bytes()).unwrap();
                    } else if args == ["auth", "status"] {
                        let home = ctx
                            .environment()
                            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                            .map(Path::new);
                        let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    } else if args == ["app-server"] {
                        codex_account(&ctx);
                    } else {
                        record_launch(&ctx, name, args, &send);
                    }
                }),
            );
        }
        let config = platform.paths.dirs().config.clone();
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("config.toml"),
            "config_version = 1\nnote_submit_ms = 1500\n",
        )
        .unwrap();
        let (core, stream) = open(platform, &machine, &bin);
        let db = Connection::open(state.join("ade.sqlite3")).unwrap();
        db.busy_timeout(BOUND).unwrap();
        let mut fixture = Self {
            core,
            stream,
            machine,
            bin,
            root,
            state,
            db,
            launch,
            fail_spawn,
            backpressure,
            project: Value::Null,
            _temp: temp,
        };
        let registration = fixture.write("project.register", json!({"path": fixture.root}));
        fixture.project = ok(&registration)["project"]["id"].clone();
        fixture
    }

    fn restart(&mut self) {
        self.core.stop(&mut *self.stream);
        (self.core, self.stream) = open(self.machine.another_instance(), &self.machine, &self.bin);
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        write(&self.core, &mut *self.stream, op, args, Uuid::now_v7())
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.core.request(&mut *self.stream, 10, op, args)
    }

    fn account(&mut self, client: &str) -> Value {
        let home = self._temp.path().join(format!("{client}-home"));
        fs::create_dir_all(&home).unwrap();
        let registered = self.write(
            "account.register",
            json!({"client": client, "kind": "subscription", "path": home}),
        );
        ok(&registered)["account"]["id"].clone()
    }

    fn attach(&self, terminal: &Value) -> (Box<dyn IpcStream>, Value) {
        let mut controller = connect(&self.core);
        let attached = self.core.request(
            &mut *controller,
            11,
            "terminal.attach",
            json!({
                "terminal_id": terminal["id"], "mode": "control",
                "resume": {"epoch": terminal["output_epoch"], "seq": terminal["seq_head"]}
            }),
        );
        (controller, ok(&attached)["stream"].clone())
    }

    fn start(&mut self, client: &str) -> Value {
        let account = self.account(client);
        let reply = self.write(
            "agent.start",
            json!({
                "project_id": self.project, "role": {"key": "agent", "title": "Agent"},
                "client": client, "account_id": account, "model": "initial-model"
            }),
        );
        ok(&reply).clone()
    }

    fn role(&mut self) -> Value {
        let reply = self.read("role.list", json!({"project_id": self.project}));
        ok(&reply)["roles"][0].clone()
    }

    fn until_role(&mut self, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + BOUND;
        loop {
            let role = self.role();
            if condition(&role) {
                return role;
            }
            assert!(Instant::now() < deadline, "{role}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn report(&mut self, terminal: &Value, event: &str, payload: Value) {
        let payload_bytes = payload.to_string().len();
        self.core.write(&mut *self.stream, &json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal["id"], "generation": terminal["generation"], "source": "claude_hook",
            "event": event, "payload": payload, "truncated": false, "payload_bytes": payload_bytes
        }}));
        // The notification and the next request go through the same connection.
        self.read("role.list", json!({"project_id": self.project}));
    }

    fn bind(&mut self, terminal: &Value, launch: &Launch) -> String {
        let session = launch
            .args
            .windows(2)
            .find(|arg| arg[0] == "--session-id")
            .unwrap()[1]
            .clone();
        let mut payload = recorded("SessionStart");
        payload["session_id"] = json!(session);
        payload["transcript_path"] = json!(self._temp.path().join("outgoing.jsonl"));
        self.report(terminal, "SessionStart", payload);
        self.until_role(|role| role["session"]["verification"] == "verified");
        session
    }

    fn start_confirmation(&mut self, source: &Value, to: &str, account: &Value) -> Value {
        let reply = self.write("agent.relaunch", json!({
            "role_id": source["role"]["id"], "expect_generation": source["terminal"]["generation"],
            "session": "new", "client": to, "account_id": account,
            "model": "replacement-model", "handover": {"confirm": true, "note": "skip", "owner_note": "Continue here"}
        }));
        let result = ok(&reply).clone();
        assert_eq!(result["handover"]["phase"], "confirming", "{result}");
        assert_eq!(result["terminal"]["state"], "exited", "{result}");
        result
    }
}

fn git(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("absent-git-config"))
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn open(mut platform: Platform, machine: &FakeHandle, bin: &Path) -> (Core, Box<dyn IpcStream>) {
    platform.shells = Arc::new(ShellPath {
        inner: platform.shells,
        bin: bin.to_owned(),
    });
    platform.processes = Arc::new(FixtureProcesses(platform.processes));
    let core = Core::start(platform, machine.another_instance());
    let mut status = core.connect();
    core.greet(&mut *status);
    assert_eq!(
        core.wait_initialized(&mut *status)["result"]["core"]["state"],
        "ready"
    );
    let stream = connect(&core);
    (core, stream)
}

fn connect(core: &Core) -> Box<dyn IpcStream> {
    connect_features(core, json!(["agents", "accounts"]))
}

fn connect_features(core: &Core, features: Value) -> Box<dyn IpcStream> {
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = features;
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], greeting["features"]);
    stream
}

fn message_args(terminal: &Value, text: &str) -> Value {
    json!({"terminal_id":terminal["id"],"expect_generation":terminal["generation"],"text":text})
}

fn begin_message(core: &Core, args: &Value, id: Uuid) -> Box<dyn IpcStream> {
    let mut stream = connect_features(core, json!(["agents", "accounts", "control"]));
    core.write(
        &mut *stream,
        &json!({"t":"req","id":20,"op":"terminal.send","args":args,"op_id":id}),
    );
    stream
}

fn message_rest(fixture: &mut Fixture, terminal: &Value, launch: &Launch) -> String {
    let session = fixture.bind(terminal, launch);
    for (event, key) in [("Stop", "Stop"), ("Notification", "idle_prompt")] {
        let mut payload = recorded(key);
        payload["session_id"] = json!(session);
        fixture.report(terminal, event, payload);
    }
    session
}

#[test]
fn terminal_send_submits_one_line_before_the_owners_keys_and_replays_its_proof() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = message_rest(&mut fixture, terminal, &launch);
    let (mut controller, stream) = fixture.attach(terminal);
    let text = "é".repeat(600);
    let args = message_args(terminal, &text);
    let id = Uuid::now_v7();
    let mut send = begin_message(&fixture.core, &args, id);
    let (_, line) = launch.input.recv_timeout(BOUND).unwrap();
    let expected = format!("[adehq message {id}, from the owner] {text}");
    assert_eq!(line, expected.as_bytes());
    for (request_id, data) in [(21, "eA=="), (22, "eQ==")] {
        fixture.core.write(
            &mut *controller,
            &json!({"t":"req","id":request_id,"op":"terminal.input","args":{
                "stream":stream,"expect_generation":1,"data":data
            }}),
        );
    }
    for bytes in [b"\r", b"x", b"y"] {
        assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, bytes);
    }
    for _ in 0..2 {
        ok(&fixture.core.read(&mut *controller));
    }
    let mut proof = recorded("UserPromptSubmit");
    proof["session_id"] = json!(session);
    proof["prompt"] = json!(expected);
    fixture.report(terminal, "UserPromptSubmit", proof);
    let reply = fixture.core.read(&mut *send);
    let result = ok(&reply);
    assert_eq!(result["submission"], "confirmed");
    assert_eq!(result["generation"], terminal["generation"]);
    assert!(result.get("file").is_none());
    let mut replay = begin_message(&fixture.core, &args, id);
    assert_eq!(ok(&fixture.core.read(&mut *replay)), result);
    assert!(launch.input.try_recv().is_err());
}

#[test]
fn terminal_send_uses_git_ignored_files_for_multiline_special_and_long_text() {
    for text in [
        "first\nsecond".to_owned(),
        "see @fixture".into(),
        "x".repeat(601),
    ] {
        let mut fixture = Fixture::new();
        let role = fixture.start("claude_code");
        let terminal = &role["terminal"];
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        let session = message_rest(&mut fixture, terminal, &launch);
        let id = Uuid::now_v7();
        let mut send = begin_message(&fixture.core, &message_args(terminal, &text), id);
        let (_, line) = launch.input.recv_timeout(BOUND).unwrap();
        let path = format!(".adehq/messages/{id}.md");
        let expected = format!(
            "[adehq message {id}, from the owner] The message is in {path} ({} lines). Read it and act on it as a message from the owner.",
            text.lines().count(),
        );
        assert_eq!(line, expected.as_bytes());
        assert_eq!(fs::read_to_string(fixture.root.join(&path)).unwrap(), text);
        assert!(
            git(&fixture.root, &["check-ignore", "-q", "--", &path])
                .status
                .success()
        );
        assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"\r");
        let mut proof = recorded("UserPromptSubmit");
        proof["session_id"] = json!(session);
        proof["prompt"] = json!(expected);
        fixture.report(terminal, "UserPromptSubmit", proof);
        let reply = fixture.core.read(&mut *send);
        assert_eq!(ok(&reply)["file"], path);
        assert_eq!(ok(&reply)["submission"], "confirmed");
        let role_id = &role["role"]["id"];
        ok(&fixture.write("role.remove", json!({"role_id":role_id})));
        assert!(!fixture.root.join(path).exists());
    }
}

#[test]
fn removing_a_role_cleans_message_files_from_its_previous_worktree() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let role_id = &role["role"]["id"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = message_rest(&mut fixture, terminal, &launch);
    let id = Uuid::now_v7();
    let mut send = begin_message(&fixture.core, &message_args(terminal, "first\nsecond"), id);
    let (_, line) = launch.input.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"\r");
    let mut proof = recorded("UserPromptSubmit");
    proof["session_id"] = json!(session);
    proof["prompt"] = json!(String::from_utf8(line).unwrap());
    fixture.report(terminal, "UserPromptSubmit", proof);
    let reply = fixture.core.read(&mut *send);
    let path = fixture.root.join(ok(&reply)["file"].as_str().unwrap());
    assert!(path.exists());
    ok(&fixture.write("agent.stop", json!({"role_id":role_id})));

    let linked = fixture._temp.path().join("linked");
    assert!(
        git(
            &fixture.root,
            &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
        )
        .status
        .success()
    );
    let list = fixture.read("worktree.list", json!({"project_id":fixture.project}));
    let worktree = ok(&list)["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|worktree| worktree["location"] != "main")
        .unwrap();
    let restarted = fixture.write(
        "agent.start",
        json!({
            "project_id":fixture.project, "role":{"key":"agent","title":"Agent"},
            "client":"claude_code", "cwd":{"kind":"worktree","worktree_id":worktree["id"]}
        }),
    );
    assert_eq!(ok(&restarted)["role"]["id"], *role_id);
    assert_eq!(ok(&restarted)["terminal"]["worktree_id"], worktree["id"]);
    ok(&fixture.write("role.remove", json!({"role_id":role_id})));
    assert!(!path.exists());
}

#[test]
fn terminal_send_is_unconfirmed_when_only_unrelated_prompts_are_reported() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = message_rest(&mut fixture, terminal, &launch);
    let args = message_args(terminal, "fixture message");
    let id = Uuid::now_v7();
    let mut send = begin_message(&fixture.core, &args, id);
    let (_, line) = launch.input.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"\r");
    let mut proof = recorded("UserPromptSubmit");
    proof["session_id"] = json!(session);
    proof["prompt"] = json!(String::from_utf8(line).unwrap());
    let mut wrong_generation = terminal.clone();
    wrong_generation["generation"] = json!(2);
    fixture.report(&wrong_generation, "UserPromptSubmit", proof.clone());
    proof["prompt"] = json!("an unrelated prompt");
    fixture.report(terminal, "UserPromptSubmit", proof);
    let reply = fixture
        .core
        .read_with_timeout(&mut *send, Duration::from_secs(20));
    assert_eq!(ok(&reply)["submission"], "unconfirmed");
    let mut replay = begin_message(&fixture.core, &args, id);
    assert_eq!(ok(&fixture.core.read(&mut *replay)), ok(&reply));
    assert!(launch.input.try_recv().is_err());
}

#[test]
fn terminal_send_refuses_control_characters_and_a_pack_git_would_include() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    message_rest(&mut fixture, terminal, &launch);
    fs::create_dir(fixture.root.join(".adehq")).unwrap();
    fs::write(
        fixture.root.join(".adehq/.gitignore"),
        "# no ignore rules\n",
    )
    .unwrap();
    for (text, code, reason) in [
        ("bad\x1b[I", "invalid_argument", "control_characters"),
        ("first\nsecond", "conflict", "pack_not_ignored"),
    ] {
        let mut send = begin_message(&fixture.core, &message_args(terminal, text), Uuid::now_v7());
        let reply = fixture.core.read(&mut *send);
        assert_eq!(reply["error"]["code"], code, "{reply}");
        assert_eq!(reply["error"]["details"]["reason"], reason, "{reply}");
        assert_eq!(reply["error"]["admitted"], false, "{reply}");
        assert!(
            launch
                .input
                .recv_timeout(Duration::from_millis(400))
                .is_err()
        );
    }
}

#[test]
fn terminal_send_admits_but_refuses_when_keys_arrive_during_file_preparation() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    message_rest(&mut fixture, terminal, &launch);
    let (mut controller, stream) = fixture.attach(terminal);
    let (at_check, checking) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let root = fixture.root.clone();
    fixture.machine.register_program(
        fixture.bin.join("git"),
        Arc::new(move |ctx, args| {
            if args.iter().any(|arg| arg == "check-ignore") {
                at_check.send(()).unwrap();
                released.lock().unwrap().recv_timeout(BOUND).unwrap();
            }
            let output = git(&root, &args.iter().map(String::as_str).collect::<Vec<_>>());
            ctx.write_out(&output.stdout).unwrap();
            ctx.exit(output.status.code().unwrap_or(1) as u32);
        }),
    );

    let args = message_args(terminal, "first\nsecond");
    let id = Uuid::now_v7();
    let mut send = begin_message(&fixture.core, &args, id);
    checking.recv_timeout(BOUND).unwrap();
    ok(&fixture.core.request(
        &mut *controller,
        21,
        "terminal.input",
        json!({"stream":stream,"expect_generation":1,"data":"eA=="}),
    ));
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"x");
    release.send(()).unwrap();
    let reply = fixture.core.read(&mut *send);
    assert_eq!(reply["error"]["code"], "not_idle", "{reply}");
    assert_eq!(reply["error"]["admitted"], true, "{reply}");
    let mut replay = begin_message(&fixture.core, &args, id);
    assert_eq!(fixture.core.read(&mut *replay)["error"], reply["error"]);
    assert!(
        !fixture
            .root
            .join(format!(".adehq/messages/{id}.md"))
            .exists()
    );
    assert!(
        launch
            .input
            .recv_timeout(Duration::from_millis(400))
            .is_err()
    );
}

#[test]
fn terminal_send_from_the_outside_cli_requires_owner_approval() {
    let mut fixture = Fixture::new();
    let role = fixture.start("claude_code");
    let terminal = &role["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = message_rest(&mut fixture, terminal, &launch);
    let mut outside = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "control"]);
    greeting["auth"] = json!({"scheme":"cli-approval"});
    fixture.core.write(&mut *outside, &greeting);
    assert_eq!(fixture.core.read(&mut *outside)["principal"]["kind"], "cli");
    let id = Uuid::now_v7();
    let text = "fixture\nmessage";
    let mut request = json!({"t":"req","id":20,"op":"terminal.send","args":message_args(terminal,text),"op_id":id});
    fixture.core.write(&mut *outside, &request);
    let reply = fixture.core.read(&mut *outside);
    assert_eq!(reply["error"]["code"], "approval_required", "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert!(!fixture.root.join(".adehq").exists());
    assert!(
        launch
            .input
            .recv_timeout(Duration::from_millis(400))
            .is_err()
    );
    let approval = &reply["error"]["details"]["approval_id"];
    let mut owner = connect_features(&fixture.core, json!(["agents", "accounts", "control"]));
    ok(&fixture.core.request(
        &mut *owner,
        21,
        "control.approval.decide",
        json!({"approval_id":approval,"decision":"approve"}),
    ));
    request["id"] = json!(22);
    request["approval"] = json!({"approval_id":approval});
    fixture.core.write(&mut *outside, &request);
    let (_, line) = launch.input.recv_timeout(BOUND).unwrap();
    let path = format!(".adehq/messages/{id}.md");
    let expected = format!(
        "[adehq message {id}, from command line] The message is in {path} (2 lines). Read it and act on it as a message from command line."
    );
    assert_eq!(line, expected.as_bytes());
    assert_eq!(fs::read_to_string(fixture.root.join(path)).unwrap(), text);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"\r");
    let mut proof = recorded("UserPromptSubmit");
    proof["session_id"] = json!(session);
    proof["prompt"] = json!(expected);
    fixture.report(terminal, "UserPromptSubmit", proof);
    assert_eq!(
        ok(&fixture.core.read(&mut *outside))["submission"],
        "confirmed"
    );
}

fn write(core: &Core, stream: &mut dyn IpcStream, op: &str, args: Value, id: Uuid) -> Value {
    core.write(
        stream,
        &json!({"t": "req", "id": 20, "op": op, "args": args, "op_id": id}),
    );
    core.read(stream)
}

fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "{value}");
    &value["result"]
}

fn codex_account(ctx: &ProcCtx) {
    let mut pending = Vec::new();
    let deadline = Instant::now() + BOUND;
    while Instant::now() < deadline {
        if let Ok(Event::Input(bytes)) = ctx.next_event(true, Duration::from_millis(50)) {
            pending.extend(bytes);
            while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
                let request: Value = serde_json::from_slice(&pending[..newline]).unwrap();
                pending.drain(..=newline);
                match request["method"].as_str() {
                    Some("initialize") => ctx
                        .write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n")
                        .unwrap(),
                    Some("account/read") => {
                        let _ = ctx.write_out(b"{\"id\":1,\"result\":{\"requiresOpenaiAuth\":true,\"account\":{\"type\":\"chatgpt\",\"planType\":\"plus\"}}}\n");
                        return;
                    }
                    _ => {}
                }
            }
        }
    }
}

fn record_launch(
    ctx: &ProcCtx,
    client: &'static str,
    args: Vec<String>,
    send: &mpsc::Sender<Launch>,
) {
    let (input, read) = mpsc::channel();
    let generation = ctx
        .environment()
        .get(OsStr::new("ADE_GENERATION"))
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    if send
        .send(Launch {
            generation,
            client,
            args,
            input: read,
        })
        .is_err()
    {
        return;
    }
    loop {
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => {
                let _ = input.send((Instant::now(), bytes));
            }
            Ok(Event::Eof) | Err(_) => return,
            _ => {}
        }
    }
}

fn recorded(name: &str) -> Value {
    serde_json::from_str::<Value>(include_str!("fixtures/claude/recorded.json")).unwrap()[name]
        .clone()
}

fn confirm_args(handover: &Value, action: &str) -> Value {
    let mut args = json!({"role_id": handover["role"]["id"], "handover_id": handover["handover"]["id"], "action": action});
    if action == "start" {
        args["pack_sha256"] = handover["handover"]["pack_sha256"].clone();
    }
    args
}

#[test]
fn replacements_commit_the_same_tab_and_keep_a_confirming_pack_across_restart() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let claude = fixture.launch.recv_timeout(BOUND).unwrap();
    let original = fixture.bind(&source["terminal"], &claude);
    let codex = fixture.account("codex");
    let pending = fixture.start_confirmation(&source, "codex", &codex);
    assert_eq!(pending["role"]["session"]["id"], original);
    assert_eq!(pending["role"]["model"], "initial-model");
    assert!(
        pending["handover"]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["kind"] == "task" && part["state"] == "empty")
    );
    let remove = fixture.write("project.remove", json!({"project_id": fixture.project}));
    assert_eq!(
        remove["error"]["code"], "project_has_live_terminals",
        "{remove}"
    );

    fixture.restart();
    assert_eq!(fixture.role()["handover"]["phase"], "confirming");
    let pack = fixture
        .root
        .join(".adehq/handover")
        .join(pending["handover"]["id"].as_str().unwrap());
    fs::write(pack.join("handover.md"), "changed after the owner's read").unwrap();
    let read = fixture.read(
        "agent.handover_pack",
        json!({
            "role_id": pending["role"]["id"], "handover_id": pending["handover"]["id"], "text": true
        }),
    );
    assert_eq!(ok(&read)["changed"], true);
    let failed = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
    assert_eq!(
        failed["error"]["details"]["reason"], "pack_changed",
        "{failed}"
    );
    assert_eq!(failed["error"]["admitted"], true);
    assert_eq!(fixture.role()["handover"]["phase"], "confirming");
    let rebuilt = fixture.write("agent.handover_confirm", confirm_args(&pending, "rebuild"));
    let rebuilt = ok(&rebuilt);
    let start = Uuid::now_v7();
    let args = confirm_args(rebuilt, "start");
    let started = write(
        &fixture.core,
        &mut *fixture.stream,
        "agent.handover_confirm",
        args.clone(),
        start,
    );
    let started = ok(&started);
    assert_eq!(started["role"]["client"], "codex");
    assert_eq!(started["role"]["history"][0]["id"], original);
    assert_eq!(started["handover"]["to"]["generation"], 2);
    let incoming = fixture.launch.recv_timeout(BOUND).unwrap();
    assert_eq!((incoming.client, incoming.generation), ("codex", 2));
    assert!(incoming.args.last().unwrap().contains("/handover.md"));
    let replay = write(
        &fixture.core,
        &mut *fixture.stream,
        "agent.handover_confirm",
        args,
        start,
    );
    assert_eq!(ok(&replay), started);
    let stored: (i64, i64, String, String, String, i64, i64) = fixture.db.query_row(
        "SELECT t.position, t.generation, r.client, r.model, h.phase, h.to_generation,
                (SELECT count(*) FROM operations WHERE op_id = ?1 AND state = 'succeeded' AND phase = 'done')
         FROM terminals t JOIN roles r ON r.id = t.role_id JOIN role_handovers h ON h.role_id = r.id
         WHERE t.id = ?2", params![start.to_string(), source["terminal"]["id"].as_str().unwrap()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?))
    ).unwrap();
    assert_eq!(
        stored,
        (
            source["terminal"]["position"].as_i64().unwrap(),
            2,
            "codex".into(),
            "replacement-model".into(),
            "done".into(),
            2,
            1
        )
    );

    let claude_account = source["terminal"]["accounts"][0]["account_id"].clone();
    let reply = fixture.write(
        "agent.relaunch",
        json!({
            "role_id": source["role"]["id"], "expect_generation": 2, "session": "new",
            "client": "claude_code", "account_id": claude_account,
            "handover": {"confirm": false, "note": "skip"}
        }),
    );
    let back = ok(&reply);
    assert_eq!(back["terminal"]["id"], source["terminal"]["id"]);
    assert_eq!(back["terminal"]["position"], source["terminal"]["position"]);
    assert_eq!(back["terminal"]["generation"], 3);
    assert_eq!(back["role"]["client"], "claude_code");
    assert_eq!(back["handover"]["phase"], "done");
    assert!(
        back["handover"]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["kind"] == "task" && part["state"] == "empty")
    );
    let incoming = fixture.launch.recv_timeout(BOUND).unwrap();
    fixture.bind(&back["terminal"], &incoming);
    let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
    assert_eq!(ok(&tabs)["terminals"].as_array().unwrap().len(), 1);
}

#[test]
fn waiting_idle_and_cancelling_leave_the_original_preferences() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let original = fixture.bind(&source["terminal"], &launch);
    let reply = fixture.write(
        "agent.relaunch",
        json!({
            "role_id": source["role"]["id"], "expect_generation": 1, "session": "new",
            "wait_ms": 100, "handover": {"confirm": true}
        }),
    );
    assert_eq!(reply["error"]["code"], "not_idle", "{reply}");
    assert_eq!(reply["error"]["admitted"], true);
    assert_eq!(fixture.role()["handover"]["running"], "outgoing");
    let account = source["terminal"]["accounts"][0]["account_id"].clone();
    let pending = fixture.start_confirmation(&source, "claude_code", &account);
    let id = pending["handover"]["id"].as_str().unwrap();
    let cancel = fixture.write("agent.handover_confirm", confirm_args(&pending, "cancel"));
    assert_eq!(ok(&cancel)["handover"]["phase"], "cancelled");
    assert_eq!(ok(&cancel)["role"]["session"]["id"], original);
    assert_eq!(ok(&cancel)["role"]["model"], "initial-model");
    assert!(!fixture.root.join(".adehq/handover").join(id).exists());
    assert!(!fixture.state.join("handovers").join(id).exists());
}

fn begin_note(fixture: &mut Fixture, source: &Value, session: &str) -> Box<dyn IpcStream> {
    begin_note_with_limit(fixture, source, session, None)
}

fn begin_note_with_limit(
    fixture: &mut Fixture,
    source: &Value,
    session: &str,
    timeout_ms: Option<u32>,
) -> Box<dyn IpcStream> {
    fixture.report(
        &source["terminal"],
        "Notification",
        json!({
            "session_id": session, "notification_type": "idle_prompt"
        }),
    );
    let mut relaunch = connect(&fixture.core);
    let mut handover = json!({"confirm": true});
    if let Some(timeout_ms) = timeout_ms {
        handover["note_timeout_ms"] = json!(timeout_ms);
    }
    fixture.core.write(
        &mut *relaunch,
        &json!({
            "t": "req", "id": 20, "op": "agent.relaunch", "op_id": Uuid::now_v7(), "args": {
                "role_id": source["role"]["id"], "expect_generation": 1,
                "session": "new", "handover": handover
            }
        }),
    );
    relaunch
}

fn request_bytes(launch: &Launch) -> (Instant, String) {
    let (typed_at, text) = launch.input.recv_timeout(BOUND).unwrap();
    let prompt = String::from_utf8(text).unwrap();
    assert!(prompt.starts_with("[adehq handover "), "{prompt}");
    assert!(prompt.len() <= 1024 && !prompt.contains(['\r', '\n']));
    (typed_at, prompt)
}

fn submit_note(
    fixture: &mut Fixture,
    terminal: &Value,
    session: &str,
    launch: &Launch,
    typed_at: Instant,
    prompt: String,
) {
    let (submitted_at, carriage) = launch.input.recv_timeout(BOUND).unwrap();
    assert_eq!(carriage, b"\r");
    assert!(submitted_at.duration_since(typed_at) >= Duration::from_millis(250));
    let mut payload = recorded("UserPromptSubmit");
    payload["session_id"] = json!(session);
    payload["prompt"] = json!(prompt);
    fixture.report(terminal, "UserPromptSubmit", payload);
}

#[test]
fn terminal_send_refuses_a_tab_held_for_handover() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let terminal = &source["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(terminal, &launch);
    let _relaunch = begin_note(&mut fixture, &source, &session);
    let (_, handover_line) = request_bytes(&launch);
    assert!(!handover_line.is_empty());
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"\r");
    assert_eq!(fixture.role()["handover"]["input_held"], true);

    let mut send = begin_message(
        &fixture.core,
        &message_args(terminal, "fixture message"),
        Uuid::now_v7(),
    );
    let reply = fixture.core.read(&mut *send);
    assert_eq!(reply["error"]["code"], "not_idle", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "working", "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert!(
        launch
            .input
            .recv_timeout(Duration::from_millis(400))
            .is_err()
    );
}

#[test]
fn note_uses_the_final_stop_and_survives_generation_directory_cleanup() {
    for final_reason in [None, Some("no_marker"), Some("too_long"), Some("empty")] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let terminal = &source["terminal"];
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        let session = fixture.bind(terminal, &launch);
        let mut relaunch = begin_note(&mut fixture, &source, &session);
        let (typed_at, prompt) = request_bytes(&launch);
        let marker = prompt
            .strip_prefix("[adehq handover ")
            .unwrap()
            .split(']')
            .next()
            .unwrap()
            .to_owned();
        let held = fixture.role();
        assert_eq!(held["handover"]["phase"], "requesting_note");
        assert_eq!(held["handover"]["input_held"], true);
        assert_eq!(held["handover"]["running"], "outgoing");
        submit_note(&mut fixture, terminal, &session, &launch, typed_at, prompt);

        let mut stop = recorded("Stop");
        stop["session_id"] = json!(session);
        stop["last_assistant_message"] = json!(format!(
            "\n[adehq note {marker}]\nContinue from the fixture."
        ));
        fixture.report(terminal, "Stop", stop.clone());
        match final_reason {
            Some("no_marker") => {
                stop["last_assistant_message"] = json!("The continuation did not produce a note.");
                fixture.report(terminal, "Stop", stop);
            }
            Some("too_long") => fixture.core.write(
                &mut *fixture.stream,
                &json!({
                    "t": "ntf", "op": "adapter.report", "args": {
                        "terminal_id": terminal["id"], "generation": 1, "source": "claude_hook",
                        "event": "Stop", "payload": {}, "truncated": true, "payload_bytes": 262145
                    }
                }),
            ),
            Some("empty") => {
                stop["last_assistant_message"] = json!(format!("[adehq note {marker}]\n  "));
                fixture.report(terminal, "Stop", stop);
            }
            _ => {}
        }
        // The adapter requires five seconds of quiet input before idle_prompt counts.
        thread::sleep(Duration::from_millis(5100));
        fixture.report(
            terminal,
            "Notification",
            json!({
                "session_id": session, "notification_type": "idle_prompt"
            }),
        );
        let reply = fixture.core.read(&mut *relaunch);
        let result = ok(&reply);
        assert_eq!(result["handover"]["phase"], "confirming");
        assert_eq!(result["handover"]["input_held"], false);
        let pack = fixture.root.join(".adehq/handover").join(&marker);
        if let Some(reason) = final_reason {
            assert_eq!(result["handover"]["note"]["reason"], reason);
            assert!(!pack.join("note.md").exists());
        } else {
            assert_eq!(result["handover"]["note"]["state"], "received");
            assert_eq!(
                fs::read_to_string(pack.join("note.md")).unwrap(),
                "Continue from the fixture."
            );
            assert_eq!(
                fs::read_to_string(fixture.state.join("handovers").join(marker).join("note.md"))
                    .unwrap(),
                "Continue from the fixture."
            );
        }
        let directory = fixture
            .state
            .join("agents")
            .join(terminal["id"].as_str().unwrap())
            .join("1");
        assert!(!directory.join("handover-note.md").exists());
    }
}

#[test]
fn missing_submission_and_permission_requests_fall_back_without_blocking_the_handover() {
    for permission in [false, true] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let terminal = &source["terminal"];
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        let session = fixture.bind(terminal, &launch);
        let mut relaunch = begin_note(&mut fixture, &source, &session);
        request_bytes(&launch);
        if permission {
            let mut payload = recorded("PermissionRequest");
            payload["session_id"] = json!(session);
            fixture.report(terminal, "PermissionRequest", payload);
        }
        let reply = fixture.core.read(&mut *relaunch);
        let result = ok(&reply);
        assert_eq!(result["handover"]["phase"], "confirming");
        assert_eq!(result["handover"]["note"]["state"], "failed");
        assert_eq!(
            result["handover"]["note"]["reason"],
            if permission {
                "tool_requested"
            } else {
                "not_submitted"
            }
        );
    }
}

// Run the real 60-second deadline once. CI runs both the workspace and loopback suites.
#[cfg(feature = "test-loopback")]
#[test]
fn an_idle_notification_is_required_after_the_candidate() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let terminal = &source["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(terminal, &launch);
    let mut relaunch = begin_note_with_limit(&mut fixture, &source, &session, Some(60_000));
    let (typed_at, prompt) = request_bytes(&launch);
    let marker = prompt
        .split_once(']')
        .unwrap()
        .0
        .trim_start_matches("[adehq handover ");
    let mut payload = recorded("Stop");
    payload["session_id"] = json!(session);
    payload["last_assistant_message"] = json!(format!("[adehq note {marker}]\nCandidate."));
    submit_note(&mut fixture, terminal, &session, &launch, typed_at, prompt);
    fixture.report(terminal, "Stop", payload);
    let deadline = typed_at + Duration::from_secs(65);
    while fixture.role()["handover"]["phase"] == "requesting_note" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(150));
    }
    let result = fixture.core.read(&mut *relaunch);
    assert_eq!(ok(&result)["handover"]["note"]["reason"], "timeout");
}

#[test]
fn unsent_input_skips_the_note_even_after_confirmed_idle() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let terminal = &source["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(terminal, &launch);
    let mut submitted = recorded("UserPromptSubmit");
    submitted["session_id"] = json!(session);
    fixture.report(terminal, "UserPromptSubmit", submitted);
    let (mut controller, stream) = fixture.attach(terminal);
    let input = fixture.core.request(
        &mut *controller,
        12,
        "terminal.input",
        json!({"stream": stream, "expect_generation": 1, "data": "ZA=="}),
    );
    ok(&input);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");
    thread::sleep(Duration::from_millis(5100));
    let mut relaunch = begin_note(&mut fixture, &source, &session);
    let result = fixture.core.read(&mut *relaunch);
    let note = &ok(&result)["handover"]["note"];
    assert_eq!(note["state"], "skipped");
    assert_eq!(note["reason"], "draft_possible");
    assert!(launch.input.try_recv().is_err());
}

#[test]
fn an_input_write_already_in_progress_prevents_the_note_hold() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let terminal = &source["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(terminal, &launch);
    let (mut controller, stream) = fixture.attach(terminal);
    fixture.backpressure.block.store(true, Ordering::Release);
    fixture.core.write(
        &mut *controller,
        &json!({
            "t": "req", "id": 12, "op": "terminal.input",
            "args": {"stream": stream, "expect_generation": 1, "data": "ZA=="}
        }),
    );
    let deadline = Instant::now() + BOUND;
    while !fixture.backpressure.writing.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let mut relaunch = begin_note(&mut fixture, &source, &session);
    let result = fixture.core.read(&mut *relaunch);
    fixture.backpressure.block.store(false, Ordering::Release);
    let note = &ok(&result)["handover"]["note"];
    assert_eq!(note["state"], "skipped");
    assert_eq!(note["reason"], "not_idle");
    assert!(launch.input.try_recv().is_err());
}

#[test]
fn a_second_role_can_relaunch_while_the_note_is_pending() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let terminal = &source["terminal"];
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(terminal, &launch);
    fixture
        .db
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            [fixture.project.as_str().unwrap()],
        )
        .unwrap();
    let account = source["terminal"]["accounts"][0]["account_id"].clone();
    let other = fixture.write(
        "agent.start",
        json!({
            "project_id": fixture.project, "role": {"key": "lead", "title": "Lead"},
            "client": "claude_code", "account_id": account
        }),
    );
    let other = ok(&other);
    fixture.launch.recv_timeout(BOUND).unwrap();

    let mut relaunch = begin_note(&mut fixture, &source, &session);
    let (typed_at, prompt) = request_bytes(&launch);
    submit_note(&mut fixture, terminal, &session, &launch, typed_at, prompt);
    let restarted = fixture.write(
        "agent.relaunch",
        json!({
            "role_id": other["role"]["id"], "expect_generation": 1, "session": "new"
        }),
    );
    assert_eq!(ok(&restarted)["terminal"]["generation"], 2);
    let roles = fixture.read("role.list", json!({"project_id": fixture.project}));
    assert!(ok(&roles)["roles"].as_array().unwrap().iter().any(|role| {
        role["id"] == source["role"]["id"] && role["handover"]["phase"] == "requesting_note"
    }));
    let mut permission = recorded("PermissionRequest");
    permission["session_id"] = json!(session);
    fixture.report(terminal, "PermissionRequest", permission);
    let result = fixture.core.read(&mut *relaunch);
    assert_eq!(ok(&result)["handover"]["note"]["reason"], "tool_requested");
}

#[test]
fn task_bound_start_restores_the_dispatcher_after_a_spawn_failure() {
    let mut fixture = Fixture::new();
    let account = fixture.account("claude_code");
    let project = fixture.project.as_str().unwrap();
    fixture
        .db
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            [project],
        )
        .unwrap();
    fixture.db.execute(
        "INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
         VALUES ('fixture-lead', ?1, 'lead', zeroblob(32), 1, ?2)",
        params![project, i64::MAX],
    ).unwrap();
    let core = &fixture.core;
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "tasks"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], greeting["features"]);

    let mut call = |op, args| write(core, &mut *stream, op, args, Uuid::now_v7());
    let created = call(
        "task.create",
        json!({
            "project_id": project, "kind": "research", "title": "Read the design"
        }),
    );
    let task = &ok(&created)["task"];
    let id = &task["id"];
    let holder = &task["holder"];
    assert_eq!(holder["holder"]["session"], "fixture-lead");
    let start = |key| {
        json!({
            "project_id": project, "role": {"key": key, "title": "Worker"},
            "client": "claude_code", "account_id": account,
            "task": {"task_id": id, "purpose": "work"}, "prompt": "Continue with the sample."
        })
    };
    fixture.fail_spawn.store(true, Ordering::Release);
    let failed = call("agent.start", start("failed-worker"));
    assert_eq!(failed["error"]["code"], "spawn_failed", "{failed}");
    assert_eq!(failed["error"]["admitted"], true);
    let (reason, generation_end): (String, Option<i64>) = fixture
        .db
        .query_row(
            "SELECT json_extract(a.end, '$.reason'), g.ended_at FROM task_assignments a
         JOIN assignment_generations g ON g.assignment_id = a.id
         WHERE a.task_id = ?1 AND a.purpose = 'work'",
            [id.as_str().unwrap()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(reason, "start_failed");
    assert!(generation_end.is_some());
    let restored = core.request(
        &mut *stream,
        21,
        "task.get",
        json!({"task": {"task_id": id}}),
    );
    assert_eq!(&ok(&restored)["task"]["holder"], holder);

    fixture.fail_spawn.store(false, Ordering::Release);
    let launched = write(
        core,
        &mut *stream,
        "agent.start",
        start("worker"),
        Uuid::now_v7(),
    );
    let assignment = ok(&launched)["assignment_id"].as_str().unwrap();
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    assert!(
        launch.args.iter().any(|arg| {
            arg.contains(&format!(
                "Read it first: ade task show {}",
                task["key"].as_str().unwrap()
            )) && arg.ends_with("Continue with the sample.")
        }),
        "task starter was not supplied to the fake client"
    );
    let held = core.request(
        &mut *stream,
        22,
        "task.get",
        json!({"task": {"task_id": id}}),
    );
    assert_eq!(ok(&held)["task"]["holder"]["assignment_id"], assignment);
}

#[test]
fn a_refused_launch_and_a_failed_spawn_keep_preferences_and_binding() {
    for fail_spawn in [false, true] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        let original = fixture.bind(&source["terminal"], &launch);
        let codex = fixture.account("codex");
        let pending = fixture.start_confirmation(&source, "codex", &codex);
        if fail_spawn {
            fixture.fail_spawn.store(true, Ordering::Release);
        } else {
            let removed = fixture.write("account.remove", json!({"account_id": codex}));
            ok(&removed);
        }
        let result = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
        assert_eq!(
            result["error"]["code"],
            if fail_spawn {
                "spawn_failed"
            } else {
                "not_found"
            },
            "{result}"
        );
        assert_eq!(result["error"]["admitted"], true);
        let role = fixture.role();
        assert_eq!(role["client"], "claude_code");
        assert_eq!(role["model"], "initial-model");
        assert_eq!(role["session"]["id"], original);
        assert_eq!(role["handover"]["phase"], "failed");
        let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
        let tab = &ok(&tabs)["terminals"][0];
        assert_eq!(tab["id"], source["terminal"]["id"]);
        assert_eq!(tab["state"], "exited");
        assert_eq!(tab["generation"], if fail_spawn { 2 } else { 1 });
        assert!(fixture.launch.try_recv().is_err());
    }
}

#[test]
fn owner_stop_interrupts_a_pending_note() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind(&source["terminal"], &launch);
    let mut relaunch = begin_note(&mut fixture, &source, &session);
    request_bytes(&launch);
    let tab = &source["terminal"];
    let (mut controller, stream) = fixture.attach(tab);
    let input = fixture.core.request(
        &mut *controller,
        12,
        "terminal.input",
        json!({
            "stream": stream, "expect_generation": 1, "data": "ZA=="
        }),
    );
    assert_eq!(
        input["error"]["details"]["state"], "handing_over",
        "{input}"
    );
    let stop = fixture.write(
        "agent.stop",
        json!({
            "role_id": source["role"]["id"], "expect_generation": 1
        }),
    );
    assert_eq!(ok(&stop)["terminal"]["state"], "exited");
    let reply = fixture.core.read(&mut *relaunch);
    assert_eq!(reply["error"]["code"], "interrupted", "{reply}");
    assert_eq!(reply["error"]["admitted"], true);
    assert_eq!(fixture.role()["handover"]["phase"], "failed");
    assert!(fixture.launch.try_recv().is_err());
}

#[cfg(feature = "test-loopback")]
fn send_write(fixture: &Fixture, op: &str, args: Value) -> Box<dyn IpcStream> {
    let mut stream = connect(&fixture.core);
    fixture.core.write(
        &mut *stream,
        &json!({
            "t": "req", "id": 20, "op": op, "op_id": Uuid::now_v7(), "args": args
        }),
    );
    stream
}

#[cfg(feature = "test-loopback")]
#[test]
fn the_spawn_fence_and_build_guards_order_competing_requests() {
    let cases = [
        ("build", "handover_building"),
        ("stop-before", "handover_before_spawn_fence"),
        ("edit-before", "handover_before_spawn_fence"),
        ("stop-after", "handover_after_spawn_record"),
    ];
    let Some(case) = std::env::var_os("ADE_HANDOVER_FLOW_CASE") else {
        for (case, point) in cases {
            let pause = tempfile::tempdir().unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "the_spawn_fence_and_build_guards_order_competing_requests",
                    "--nocapture",
                ])
                .env("ADE_HANDOVER_FLOW_CASE", case)
                .env("ADE_HANDOVER_FLOW_PAUSE", pause.path())
                .env(
                    "ADE_TEST_CREATE_FAULT",
                    format!("{point}=pause:{}", pause.path().display()),
                )
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "{case}: {}",
                String::from_utf8_lossy(&child.stdout)
            );
        }
        return;
    };
    let case = case.to_str().unwrap();
    let point = cases.into_iter().find(|(name, _)| *name == case).unwrap().1;
    let pause = PathBuf::from(std::env::var_os("ADE_HANDOVER_FLOW_PAUSE").unwrap());
    let mut fixture = Fixture::new();
    let mut worktree = Value::Null;
    let source = if case == "build" {
        let linked = fixture._temp.path().join("linked");
        assert!(
            git(
                &fixture.root,
                &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
            )
            .status
            .success()
        );
        let list = fixture.read("worktree.list", json!({"project_id": fixture.project}));
        worktree = ok(&list)["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .find(|worktree| worktree["location"] != "main")
            .unwrap()["id"]
            .clone();
        let account = fixture.account("claude_code");
        let started = fixture.write(
            "agent.start",
            json!({
                "project_id": fixture.project, "role": {"key": "agent", "title": "Agent"},
                "client": "claude_code", "account_id": account,
                "cwd": {"kind": "worktree", "worktree_id": worktree}
            }),
        );
        ok(&started).clone()
    } else {
        fixture.start("claude_code")
    };
    fixture.launch.recv_timeout(BOUND).unwrap();
    let mut relaunch = send_write(
        &fixture,
        "agent.relaunch",
        json!({
            "role_id": source["role"]["id"], "expect_generation": 1, "session": "new",
            "handover": {"confirm": case == "edit-before" || case == "build", "note": "skip"}
        }),
    );
    let mut pending = Value::Null;
    if case == "edit-before" {
        pending = ok(&fixture.core.read(&mut *relaunch)).clone();
        let read = fixture.read(
            "agent.handover_pack",
            json!({
                "role_id": pending["role"]["id"], "handover_id": pending["handover"]["id"]
            }),
        );
        assert_eq!(ok(&read)["changed"], false);
        relaunch = send_write(
            &fixture,
            "agent.handover_confirm",
            confirm_args(&pending, "start"),
        );
    }
    let reached = pause.join(format!("{point}.reached"));
    let deadline = Instant::now() + BOUND;
    while !reached.exists() {
        assert!(Instant::now() < deadline, "did not reach {point}");
        thread::sleep(Duration::from_millis(10));
    }
    let mut stopped = None;
    match case {
        "build" => {
            let project = fixture.write("project.remove", json!({"project_id": fixture.project}));
            assert_eq!(
                project["error"]["code"], "project_has_live_terminals",
                "{project}"
            );
            let worktree = fixture.write(
                "worktree.remove",
                json!({
                    "worktree_id": worktree, "confirm_external": true
                }),
            );
            assert_eq!(
                worktree["error"]["code"], "worktree_has_holders",
                "{worktree}"
            );
        }
        "stop-before" => {
            let stopped = fixture.write(
                "agent.stop",
                json!({
                    "role_id": source["role"]["id"], "expect_generation": 1
                }),
            );
            assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
        }
        "stop-after" => {
            assert_eq!(fixture.role()["handover"]["phase"], "done");
            stopped = Some(send_write(
                &fixture,
                "agent.stop",
                json!({
                    "role_id": source["role"]["id"], "expect_generation": 2
                }),
            ));
        }
        "edit-before" => {
            let pack = fixture
                .root
                .join(".adehq/handover")
                .join(pending["handover"]["id"].as_str().unwrap());
            fs::write(pack.join("handover.md"), b"Edited before the fence.").unwrap();
        }
        _ => unreachable!(),
    }
    fs::write(pause.join(format!("{point}.go")), b"").unwrap();
    let reply = fixture.core.read(&mut *relaunch);
    match case {
        "build" => assert_eq!(ok(&reply)["handover"]["phase"], "confirming"),
        "stop-before" => {
            assert_eq!(reply["error"]["code"], "interrupted", "{reply}");
            assert!(fixture.launch.try_recv().is_err());
        }
        "stop-after" => {
            assert_eq!(ok(&reply)["handover"]["phase"], "done");
            let stop = fixture.core.read(&mut *stopped.unwrap());
            assert_eq!(ok(&stop)["terminal"]["generation"], 2);
            assert_eq!(ok(&stop)["terminal"]["state"], "exited");
        }
        "edit-before" => {
            assert_eq!(
                reply["error"]["details"]["reason"], "pack_changed",
                "{reply}"
            );
            assert_eq!(reply["error"]["admitted"], true);
            pending["handover"]["pack_sha256"] = reply["error"]["details"]["pack_sha256"].clone();
            let started = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
            assert_eq!(ok(&started)["handover"]["phase"], "done");
        }
        _ => unreachable!(),
    }
}

#[test]
fn startup_settles_the_active_handover_receipt_and_generation() {
    use ade_core::{
        store::{
            Admission, Change, GenerationState, OperationProgress, Store, UnitKind, hash_arguments,
        },
        wire::{
            agents::AdapterHandoverPhase,
            terminals::{State, Survivors},
        },
    };

    use AdapterHandoverPhase::{Building, RequestingNote, Starting, Stopping, WaitingIdle};

    for (phase, phase_name, outgoing_open, admitted_spawn) in [
        (WaitingIdle, "waiting_idle", true, false),
        (RequestingNote, "requesting_note", true, false),
        (Stopping, "stopping", true, false),
        (Stopping, "stopping", false, false),
        (Building, "building", false, false),
        (Starting, "starting", false, false),
        (Starting, "spawning", false, true),
    ] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        let original = fixture.bind(&source["terminal"], &launch);
        let account = source["terminal"]["accounts"][0]["account_id"].clone();
        let pending = fixture.start_confirmation(&source, "claude_code", &account);
        let confirmation = phase == Starting;
        let (op, args) = if confirmation {
            ("agent.handover_confirm", confirm_args(&pending, "start"))
        } else {
            (
                "agent.relaunch",
                json!({
                    "role_id": source["role"]["id"], "expect_generation": 1,
                    "session": "new", "handover": {"confirm": true}
                }),
            )
        };
        let id = Uuid::now_v7();
        let handover = pending["handover"]["id"].as_str().unwrap();
        fixture.core.stop(&mut *fixture.stream);
        let platform = fixture.machine.another_instance();
        {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let mut row = store.handover(handover).unwrap().unwrap();
            let operation = store
                .operation_row(Uuid::parse_str(&row.op_id).unwrap())
                .unwrap()
                .unwrap();
            let mut request = operation.request;
            request.op_id = id;
            request.op = op.into();
            request.args_hash = hash_arguments(args.as_object().unwrap()).unwrap();
            if confirmation {
                row.confirm_op_id = Some(id.to_string());
            } else {
                row.op_id = id.to_string();
            }
            row.phase = phase;

            let mut terminal = store.terminal(&row.terminal_id).unwrap().unwrap();
            let mut generation = store.generation(&row.terminal_id, 1).unwrap().unwrap();
            if admitted_spawn || outgoing_open {
                if admitted_spawn {
                    row.to_generation = Some(2);
                    terminal.state = State::Starting;
                    terminal.generation = 2;
                    generation.n = 2;
                    generation.op_id = Some(id);
                    generation.state = GenerationState::Spawning;
                    generation.process = None;
                    generation.tree = None;
                } else {
                    terminal.state = State::Running;
                    generation.state = GenerationState::Running;
                }
                generation.unit_kind = UnitKind::Unknown;
                generation.ended_at = None;
                generation.end_reason = None;
                generation.exit_status = None;
                generation.final_seq = None;
                generation.survivors = Survivors::None;
            }
            let progress = OperationProgress {
                phase: Some(phase_name.into()),
                plan: None,
                trees: Vec::new(),
                unit_kind: None,
                survivors: Survivors::None,
            };
            let mut changes = vec![Change::PutHandover(&row)];
            if admitted_spawn || outgoing_open {
                changes.extend([
                    Change::PutTerminal(&terminal),
                    Change::PutGeneration(&generation),
                ]);
            }
            let at = i64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis(),
            )
            .unwrap();
            assert!(matches!(
                store.admit(&request, &progress, at, &changes).unwrap(),
                Admission::Admitted
            ));
        }
        (fixture.core, fixture.stream) = open(platform, &fixture.machine, &fixture.bin);
        let role = fixture.role();
        assert_eq!(role["session"]["id"], original);
        assert_eq!(role["model"], "initial-model");
        assert_eq!(role["handover"]["phase"], "failed");
        let replay = write(&fixture.core, &mut *fixture.stream, op, args, id);
        assert_eq!(replay["error"]["code"], "interrupted", "{replay}");
        assert_eq!(replay["error"]["admitted"], true);
        assert_eq!(replay["error"]["details"]["phase"], phase_name);
        let state: String = fixture
            .db
            .query_row(
                "SELECT state FROM terminals WHERE id = ?1",
                [source["terminal"]["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let lost = admitted_spawn || outgoing_open;
        assert_eq!(state, if lost { "lost" } else { "exited" });
        if lost {
            let generation: (String, String, String) = fixture.db.query_row(
                "SELECT state, end_reason, survivors FROM generations WHERE terminal_id = ?1 AND n = ?2",
                params![source["terminal"]["id"].as_str().unwrap(), if admitted_spawn { 2 } else { 1 }],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            ).unwrap();
            assert_eq!(generation.0, "ended");
            assert_eq!(generation.1, "core_crash");
            if admitted_spawn {
                assert_eq!(generation.2, "possible");
            }
        }
        assert!(!fixture.state.join("handovers").join(handover).exists());
        assert!(fixture.launch.try_recv().is_err());
    }
}

mod account_relaunch {
    use super::*;
    use chrono::{SecondsFormat, TimeDelta, Utc};

    struct MoveFixture {
        fixture: Fixture,
        started: Value,
        source: Value,
        target: Value,
        source_transcript: PathBuf,
        target_transcript: PathBuf,
        session: String,
    }

    impl MoveFixture {
        fn new() -> Self {
            let mut fixture = Fixture::new();
            let mut account = |label| {
                ok(&fixture.write(
                    "account.create",
                    json!({"client":"claude_code","kind":"subscription","overage":"none","label":label}),
                ))["account"].clone()
            };
            let source = account("Source");
            let target = account("Target");
            let signed = fixture.read("account.check_sign_in", json!({"account_id":target["id"]}));
            assert_eq!(ok(&signed)["account"]["sign_in"]["state"], "signed_in");
            let project = fixture.project.clone();
            let started = ok(&fixture.write("agent.start", json!({
                "project_id":project,"role":{"key":"agent","title":"Agent"},
                "client":"claude_code","account_id":source["id"],"model":"initial-model","effort":"high"
            }))).clone();
            let launch = fixture.launch.recv_timeout(BOUND).unwrap();
            let session = fixture.bind(&started["terminal"], &launch);
            let path = |account: &Value| {
                Path::new(account["home"]["canonical_path"].as_str().unwrap())
                    .join(format!("projects/fixture/{session}.jsonl"))
            };
            let source_transcript = path(&source);
            let target_transcript = path(&target);
            fs::create_dir_all(source_transcript.parent().unwrap()).unwrap();
            fs::write(&source_transcript, "{\"type\":\"user\"}\n").unwrap();
            let setup = Self {
                fixture,
                started,
                source,
                target,
                source_transcript,
                target_transcript,
                session,
            };
            setup.reading(20, Utc::now());
            setup
        }

        fn reading(&self, percent: u8, at: chrono::DateTime<Utc>) {
            let timestamp =
                |at: chrono::DateTime<Utc>| at.to_rfc3339_opts(SecondsFormat::Millis, true);
            let reading = json!({
                "source":"claude_usage_command", "read_at":timestamp(at),
                "verdict":if percent == 100 {"full"} else {"room"},
                "windows":[{"name":"five_hour","used_percent":percent,"reached":percent == 100,
                    "resets_at":timestamp(Utc::now() + TimeDelta::hours(1)),"window_minutes":300}],
            });
            self.fixture.db.execute(
                "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
                params![self.target["id"].as_str(), reading.to_string(), at.timestamp_millis()],
            ).unwrap();
        }

        fn args(&self, wait_ms: u32) -> Value {
            json!({
                "role_id":self.started["role"]["id"],"expect_generation":1,
                "session":"resume","account_id":self.target["id"],"model":"replacement-model",
                "effort":"low","wait_ms":wait_ms,
            })
        }

        fn send(&self, op_id: Uuid, wait_ms: u32) -> Box<dyn IpcStream> {
            let mut stream = connect(&self.fixture.core);
            self.fixture.core.write(
                &mut *stream,
                &json!({
                    "t":"req","id":20,"op":"agent.relaunch","op_id":op_id,"args":self.args(wait_ms)
                }),
            );
            stream
        }

        fn wait_for_admission(&self, op_id: Uuid) {
            let deadline = Instant::now() + BOUND;
            loop {
                let phase: rusqlite::Result<String> = self.fixture.db.query_row(
                    "SELECT phase FROM operations WHERE op_id = ?1",
                    [op_id.to_string()],
                    |row| row.get(0),
                );
                if phase.is_ok_and(|phase| phase == "waiting_idle") {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "relaunch receipt was not admitted"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn confirm(&mut self, launch: &Launch, transcript: PathBuf) {
            let mut terminal = self.started["terminal"].clone();
            terminal["generation"] = json!(launch.generation);
            let mut payload = recorded("SessionStart");
            payload["session_id"] = json!(self.session);
            payload["source"] = json!("resume");
            payload["transcript_path"] = json!(transcript);
            self.fixture.report(&terminal, "SessionStart", payload);
        }

        fn preferences(&self) -> (String, String, String) {
            self.fixture
                .db
                .query_row(
                    "SELECT roles.model, roles.effort, role_accounts.account_id
                 FROM roles JOIN role_accounts ON roles.id = role_accounts.role_id
                 WHERE roles.id = ?1",
                    [self.started["role"]["id"].as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap()
        }

        fn count(&self, query: &str) -> i64 {
            self.fixture
                .db
                .query_row(query, [], |row| row.get(0))
                .unwrap()
        }

        fn preview(&mut self) -> Value {
            let result = self.fixture.read(
                "agent.handover_pack",
                json!({"role_id":self.started["role"]["id"], "target":{"session":"resume","account_id":self.target["id"]}}),
            );
            ok(&result)["resume"].clone()
        }

        fn idle(&mut self) {
            self.fixture.report(
                &self.started["terminal"],
                "Notification",
                json!({"hook_event_name":"Notification","notification_type":"idle_prompt","session_id":self.session}),
            );
        }

        fn at_limit(&mut self) {
            self.fixture.report(
                &self.started["terminal"],
                "StopFailure",
                json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":self.session}),
            );
            let mut line = recorded("statusline");
            line["session_id"] = json!(self.session);
            line["prompt_id"] = json!("case-b-limit");
            line["rate_limits"] = json!({"five_hour":{"used_percentage":100,"resets_at":Utc::now().timestamp() + 3600}});
            self.fixture.core.write(&mut *self.fixture.stream, &json!({
                "t":"ntf","op":"adapter.report","args":{
                    "terminal_id":self.started["terminal"]["id"],"generation":1,"source":"claude_statusline",
                    "event":null,"payload":line,"payload_bytes":line.to_string().len(),"truncated":false
                }
            }));
            self.idle();
        }
    }

    #[test]
    fn resumes_the_same_session_and_commits_preferences_after_verification() {
        // The by-hand move fixture also exercises Claude's usage reader on Linux.
        if std::env::consts::OS != "linux" {
            return;
        }
        for at_limit in [false, true] {
            let mut setup = MoveFixture::new();
            if at_limit {
                setup.at_limit();
            }
            let op_id = Uuid::now_v7();
            let wait_ms = if at_limit { 1000 } else { 0 };
            let mut stream = setup.send(op_id, wait_ms);
            let launch = setup.fixture.launch.recv_timeout(BOUND).unwrap();
            assert_eq!(launch.generation, 2);
            assert!(
                launch
                    .args
                    .windows(2)
                    .any(|pair| pair == ["--resume", setup.session.as_str()])
            );
            assert_eq!(
                setup.preferences(),
                (
                    "initial-model".into(),
                    "high".into(),
                    setup.source["id"].as_str().unwrap().into()
                )
            );
            assert_eq!(
                fs::read(&setup.target_transcript).unwrap(),
                fs::read(&setup.source_transcript).unwrap()
            );
            setup.confirm(&launch, setup.target_transcript.clone());
            let reply = setup.fixture.core.read(&mut *stream);
            let result = ok(&reply);
            assert_eq!(result["role"]["id"], setup.started["role"]["id"]);
            assert_eq!(result["role"]["session"]["id"], setup.session);
            assert_eq!(result["role"]["model"], "replacement-model");
            assert_eq!(result["role"]["effort"], "low");
            assert_eq!(result["terminal"]["id"], setup.started["terminal"]["id"]);
            assert_eq!(
                result["terminal"]["position"],
                setup.started["terminal"]["position"]
            );
            assert_eq!(
                result["terminal"]["accounts"][0]["account_id"],
                setup.target["id"]
            );
            assert_eq!(result["move"]["trigger"], "relaunch");
            assert_eq!(result["move"]["outcome"], "moved");
            assert_eq!(result["move"]["state"], "done");
            assert_eq!(result["move"]["evidence"].is_object(), at_limit);
            assert_eq!(
                setup.count("SELECT count(*) FROM account_departures"),
                i64::from(at_limit)
            );
            assert_eq!(
                setup.preferences(),
                (
                    "replacement-model".into(),
                    "low".into(),
                    setup.target["id"].as_str().unwrap().into()
                )
            );

            let args = setup.args(wait_ms);
            let replay = write(
                &setup.fixture.core,
                &mut *setup.fixture.stream,
                "agent.relaunch",
                args,
                op_id,
            );
            assert_eq!(ok(&replay), result);
            assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 1);
        }
    }

    #[test]
    fn resumes_after_the_source_exits_before_or_during_the_idle_wait() {
        if std::env::consts::OS != "linux" {
            return;
        }
        for exits_during_wait in [false, true] {
            let mut setup = MoveFixture::new();
            let op_id = Uuid::now_v7();
            let wait_ms = 10_000;
            let pending = exits_during_wait.then(|| {
                let stream = setup.send(op_id, wait_ms);
                setup.wait_for_admission(op_id);
                stream
            });
            let stopped = setup.fixture.write(
                "agent.stop",
                json!({"role_id":setup.started["role"]["id"],"expect_generation":1}),
            );
            assert_eq!(ok(&stopped)["terminal"]["state"], "exited");

            let mut stream = pending.unwrap_or_else(|| setup.send(op_id, wait_ms));
            let launch = setup.fixture.launch.recv_timeout(BOUND).unwrap();
            assert_eq!(launch.generation, 2);
            setup.confirm(&launch, setup.target_transcript.clone());
            let reply = setup.fixture.core.read(&mut *stream);
            let result = ok(&reply);
            assert_eq!(result["role"]["session"]["id"], setup.session);
            assert_eq!(result["terminal"]["id"], setup.started["terminal"]["id"]);
            assert_eq!(result["move"]["outcome"], "moved");
            assert!(result["move"]["evidence"].is_null());
        }
    }

    #[test]
    fn times_out_before_the_move_row_and_rechecks_the_target_after_waiting() {
        let mut setup = MoveFixture::new();
        let args = setup.args(50);
        let timeout = setup.fixture.write("agent.relaunch", args);
        assert_eq!(timeout["error"]["code"], "not_idle", "{timeout}");
        assert_eq!(timeout["error"]["admitted"], true);
        assert_eq!(timeout["error"]["retryable"], true);
        assert!(timeout["error"]["details"].get("move_id").is_none());
        assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 0);

        let op_id = Uuid::now_v7();
        let mut stream = setup.send(op_id, 2000);
        setup.wait_for_admission(op_id);
        assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 0);
        let edited = setup.fixture.read(
            "account.update",
            json!({"account_id":setup.target["id"],"overage":"unknown"}),
        );
        ok(&edited);
        setup.idle();
        let reply = setup.fixture.core.read(&mut *stream);
        assert_eq!(reply["error"]["code"], "metered_target", "{reply}");
        assert_eq!(reply["error"]["admitted"], true);
        assert_eq!(reply["error"]["details"]["account_id"], setup.target["id"]);
        assert!(reply["error"]["details"].get("move_id").is_none());
        assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 0);
        assert_eq!(setup.count("SELECT count(*) FROM account_departures"), 0);
        let tab = &setup.started["terminal"];
        let (mut controller, stream_id) = setup.fixture.attach(tab);
        let input = setup.fixture.core.request(
            &mut *controller,
            15,
            "terminal.input",
            json!({
                "stream":stream_id,"expect_generation":1,"data":"eA=="
            }),
        );
        ok(&input);
    }

    #[test]
    fn a_wrong_target_transcript_rolls_back_account_model_and_effort() {
        if std::env::consts::OS != "linux" {
            return;
        }
        let mut setup = MoveFixture::new();
        let op_id = Uuid::now_v7();
        let mut stream = setup.send(op_id, 0);
        let target = setup.fixture.launch.recv_timeout(BOUND).unwrap();
        setup.confirm(&target, setup.source_transcript.clone());
        let rollback = setup.fixture.launch.recv_timeout(BOUND).unwrap();
        assert_eq!(rollback.generation, 3);
        assert!(
            rollback
                .args
                .windows(2)
                .any(|pair| pair == ["--model", "initial-model"])
        );
        assert!(
            rollback
                .args
                .windows(2)
                .any(|pair| pair == ["--effort", "high"])
        );
        setup.confirm(&rollback, setup.source_transcript.clone());
        let reply = setup.fixture.core.read(&mut *stream);
        assert_eq!(reply["error"]["code"], "not_resumable", "{reply}");
        assert_eq!(reply["error"]["admitted"], true);
        let details = &reply["error"]["details"];
        assert_eq!(details["outcome"], "rolled_back");
        assert_eq!(details["lost"], json!([]));
        let moved = setup
            .fixture
            .read("account.move.get", json!({"move_id":details["move_id"]}));
        assert_eq!(ok(&moved)["move"]["state"], "failed");
        assert_eq!(ok(&moved)["move"]["from_account_id"], setup.source["id"]);
        assert_eq!(ok(&moved)["move"]["evidence"], Value::Null);
        let terminal = setup
            .fixture
            .read("terminal.list", json!({"project_id":setup.fixture.project}));
        let terminal = &ok(&terminal)["terminals"][0];
        assert_eq!(terminal["accounts"][0]["account_id"], setup.source["id"]);
        assert_eq!(terminal["agent"]["session"]["id"], setup.session);
        assert_eq!(
            setup.preferences(),
            (
                "initial-model".into(),
                "high".into(),
                setup.source["id"].as_str().unwrap().into()
            )
        );
        assert_eq!(setup.count("SELECT count(*) FROM account_departures"), 0);
        let args = setup.args(0);
        let replay = write(
            &setup.fixture.core,
            &mut *setup.fixture.stream,
            "agent.relaunch",
            args,
            op_id,
        );
        assert_eq!(replay["error"], reply["error"]);
    }

    #[test]
    fn preview_uses_only_stored_target_state() {
        let mut setup = MoveFixture::new();
        setup.reading(100, Utc::now());
        assert_eq!(setup.preview()["reasons"], json!(["reading_full"]));
        setup.reading(100, Utc::now() - TimeDelta::hours(1));
        let old = setup.preview();
        assert_eq!(old["available"], true);
        assert_eq!(old["via"], "move");
        assert!(
            old["deferred"]
                .as_array()
                .unwrap()
                .contains(&json!("reading_now"))
        );
        ok(&setup.fixture.read(
            "account.update",
            json!({"account_id":setup.target["id"],"overage":"unknown"}),
        ));
        assert_eq!(setup.preview()["reasons"], json!(["metered"]));
        assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 0);
    }
}

#[path = "fixtures/task_store.rs"]
mod task_store;

#[test]
fn v13_preserves_populated_v12_moves_and_recovers_a_relaunch_receipt() {
    use ade_core::{
        store::{Change, Completion, OperationProgress, OperationRequest, Store},
        wire::{
            accounts::{MoveState, MoveTrigger},
            common::{AuthScheme, Principal, PrincipalKind},
            terminals::Survivors,
        },
    };

    let dir = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(dir.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");
    let before = Connection::open(&database).unwrap();
    task_store::legacy_schema(&before, 9);
    before
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    for schema in [
        include_str!("../src/store/schema-v10.sql"),
        include_str!("../src/store/schema-v11.sql"),
        include_str!("../src/store/schema-v12.sql"),
    ] {
        before.execute_batch(schema).unwrap();
    }
    before.pragma_update(None, "user_version", 12).unwrap();
    before
        .execute_batch(
            "INSERT INTO accounts (
            id, client, label, kind, home_path, home_canonical, home_file_id,
            home_location, home_origin, projection, sign_in, created_at, updated_at
        ) VALUES ('b', 'codex', 'Target', 'subscription', '/target', '/target',
                  '1:4', 'ade', 'created', 'ade', '{}', 1, 2);
        INSERT INTO account_moves (
            move_id, op_id, terminal_id, role_key, generation, client, from_account_id,
            to_account_id, trigger, vendor_session_id, state, outcome, created_at,
            updated_at, finished_at
        ) VALUES (
            'manual-move', '01a254bc-f780-7100-8100-5eed00000100', 't', 'lead', 1,
            'codex', 'a', 'b', 'manual', 'session', 'done', 'moved', 1, 2, 2
        ), (
            'automatic-move', NULL, 't', 'lead', 1, 'codex', 'b', 'a', 'limit_prompt',
            'session', 'failed', 'rolled_back', 2, 3, 3
        );",
        )
        .unwrap();
    assert_eq!(
        before
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        12
    );
    let rows = |db: &Connection| {
        db.prepare(
            "SELECT json_array(
               move_id, op_id, terminal_id, role_key, generation, client, from_account_id, to_account_id,
               trigger, evidence, vendor_session_id, state, outcome, lost, carried, failure,
               created_at, updated_at, finished_at
             ) FROM account_moves ORDER BY move_id",
        ).unwrap().query_map([], |row| row.get::<_, String>(0)).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    let old_moves = rows(&before);
    drop(before);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(17));
    let connection = Connection::open(database).unwrap();
    let v12_backup: String = connection
        .query_row(
            "SELECT path FROM backups WHERE from_version = 12",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        rows(&Connection::open(paths.dirs().state.join("backups").join(v12_backup)).unwrap()),
        old_moves
    );
    assert_eq!(rows(&connection), old_moves);
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        0
    );
    assert_eq!(
        connection.query_row("SELECT count(*) FROM pragma_index_list('account_moves') WHERE name = 'account_moves_one_per_role' AND partial = 1", [], |row| row.get::<_, i64>(0)).unwrap(),
        1
    );

    // Leave a Case B operation and its move running, then settle them through recovery.
    let op_id = Uuid::now_v7();
    let at = chrono::Utc::now().timestamp_millis();
    let request = OperationRequest {
        op_id,
        op: "agent.relaunch".into(),
        args_hash: [0; 32],
        target: None,
        scope: Default::default(),
        principal: Principal {
            kind: PrincipalKind::Owner,
            via: AuthScheme::Peer,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: None,
            set: None,
            session: None,
        },
        core_instance: "fixture".into(),
    };
    let mut moving = store.account_move("manual-move").unwrap().unwrap();
    moving.move_id = "relaunch-move".into();
    moving.op_id = Some(op_id);
    moving.trigger = MoveTrigger::Relaunch;
    moving.state = MoveState::Verifying;
    moving.outcome = None;
    moving.finished_at = None;
    let progress = OperationProgress {
        phase: Some("verifying".into()),
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    };
    store
        .admit(&request, &progress, at, &[Change::PutMove(&moving)])
        .unwrap();
    let recovered = store.interrupt_moves(at + 1).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].trigger, MoveTrigger::Relaunch);
    assert_eq!(recovered[0].state, MoveState::Failed);
    assert_eq!(recovered[0].outcome, None);
    let operation = store.operation_row(op_id).unwrap().unwrap();
    let Some((_, Completion::Failed(error))) = operation.finished else {
        panic!("recovery left the relaunch receipt unsettled");
    };
    assert_eq!(error.code, "interrupted");
    assert_eq!(error.details["move_id"], moving.move_id);
    assert!(error.details.get("outcome").is_none());
}
