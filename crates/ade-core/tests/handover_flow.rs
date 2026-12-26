//! IPC and SQLite coverage with fake agent processes and a real fixture repository.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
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

#[path = "fixtures/claude/question.rs"]
mod claude_answers;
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
    blocked: AtomicBool,
    writing: AtomicBool,
}

struct FixtureInput {
    inner: Box<dyn PtyInput>,
    backpressure: Arc<InputBackpressure>,
}

impl PtyInput for FixtureInput {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        if self.backpressure.blocked.load(Ordering::Acquire) {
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

#[test]
fn a_local_target_preview_checks_the_same_platform_as_discovery() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let address = "http://127.0.0.1:1/v1";
    let discovery = fixture.read("agent.local_models", json!({"address": address}));
    let preview = fixture.read(
        "agent.handover_pack",
        json!({
            "role_id": source["role"]["id"],
            "target": {"session": "new", "client": "open_code2",
                       "local": {"address": address, "model": "work"}}
        }),
    );
    if discovery["error"]["details"]["reason"] == "local_platform" {
        assert_eq!(preview["error"], discovery["error"], "{preview}");
    } else {
        assert_eq!(
            discovery["error"]["details"]["reason"], "local_server",
            "{discovery}"
        );
        assert_eq!(ok(&preview)["estimate"], true, "{preview}");
    }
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
                    } else if claude_answers::asked(&args) {
                        claude_answers::answer(&ctx);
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

    /// Where Codex's own installer puts it. `account.resolve` looks there too (accounts.md 2.7), and
    /// a start does not: the folder is not on PATH.
    fn vendors_codex(&self) -> PathBuf {
        let home = self.root.ancestors().nth(2).unwrap();
        home.join(".local/bin/codex")
    }

    fn handovers(&self) -> i64 {
        let count = "SELECT count(*) FROM role_handovers";
        self.db.query_row(count, [], |row| row.get(0)).unwrap()
    }

    /// What keeps an account from starting. The check of its sign-in that its registration asked for
    /// has ended first, or its answer would come over this one.
    fn cannot_start(&mut self, account: &Value, cause: &str) {
        let checked =
            ok(&self.read("account.check_sign_in", json!({"account_id": account})))["account"]
                .clone();
        assert_eq!(checked["sign_in"]["state"], "signed_in", "{checked}");
        let id = account.as_str().unwrap();
        match cause {
            "signed_out" => {
                let update = "UPDATE accounts SET
                    sign_in = json_set(sign_in, '$.state', 'signed_out') WHERE id = ?1";
                assert_eq!(self.db.execute(update, [id]).unwrap(), 1);
            }
            "home_missing" => {
                fs::remove_dir_all(self._temp.path().join("codex-home")).unwrap();
            }
            "client_not_installed" => {
                let away = self._temp.path().join("removed/codex");
                self.machine.move_program(self.bin.join("codex"), away);
            }
            "off_path" => {
                let away = self.vendors_codex();
                self.machine.move_program(self.bin.join("codex"), away);
            }
            "ceiling_reached" => {
                let now = chrono::Utc::now();
                let reading = json!({
                    "source": "codex_app_server", "read_at": now.to_rfc3339(), "verdict": "room",
                    "windows": [{"name": "codex.primary", "used_percent": 95,
                        "resets_at": (now + chrono::TimeDelta::hours(1)).to_rfc3339(),
                        "window_minutes": 300, "reached": false}]
                });
                self.db
                    .execute(
                        "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at)
                         VALUES (?1, ?2, ?3)",
                        params![id, reading.to_string(), now.timestamp_millis()],
                    )
                    .unwrap();
                let ceiling = json!({"account_id": account, "limit_ceiling_percent": 90});
                ok(&self.read("account.update", ceiling));
            }
            other => panic!("no such cause: {other}"),
        }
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
        self.bind_claude(terminal, launch, None)
    }

    fn bind_claude(&mut self, terminal: &Value, launch: &Launch, text: Option<&str>) -> String {
        let session = launch
            .args
            .windows(2)
            .find(|arg| arg[0] == "--session-id")
            .unwrap()[1]
            .clone();
        let mut payload = recorded("SessionStart");
        payload["session_id"] = json!(session);
        let path = if let Some(text) = text {
            let folder = self._temp.path().join("claude_code-home/projects/fixture");
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(format!("{session}.jsonl"));
            let line = json!({"type":"user","message":{"content":text}});
            fs::write(&path, format!("{line}\n")).unwrap();
            path
        } else {
            self._temp.path().join("outgoing.jsonl")
        };
        payload["transcript_path"] = json!(path);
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
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], greeting["features"]);
    stream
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

/// The end of the first message of a team's role in Claude Code's terminal (tasks.md 2.3).
const OPEN_WAIT: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";
const EXCERPT: &str = "Continue from the fixture transcript.";
/// What Claude Code begins a turn with when a background command of the agent has ended.
const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

fn outgoing_fixture(fixture: &mut Fixture) -> (Value, Launch, String) {
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let session = fixture.bind_claude(&source["terminal"], &launch, Some(EXCERPT));
    (source, launch, session)
}

fn excerpt_handover_args(source: &Value) -> Value {
    json!({
        "role_id": source["role"]["id"], "expect_generation": 1,
        "session": "new", "handover": {"confirm": true, "note": "request"}
    })
}

fn assert_excerpt(fixture: &Fixture, result: &Value) {
    assert_eq!(result["handover"]["phase"], "confirming");
    assert_eq!(result["handover"]["input_held"], false);
    assert_eq!(result["handover"]["note"]["state"], "skipped");
    assert_eq!(result["handover"]["note"]["reason"], "no_note_transport");
    let pack = fixture
        .root
        .join(".adehq/handover")
        .join(result["handover"]["id"].as_str().unwrap());
    assert!(!pack.join("note.md").exists());
    assert!(
        fs::read_to_string(pack.join("transcript.md"))
            .unwrap()
            .contains(EXCERPT)
    );
}

fn confirm_idle(fixture: &mut Fixture, terminal: &Value, session: &str) {
    fixture.report(
        terminal,
        "Notification",
        json!({"session_id": session, "notification_type": "idle_prompt"}),
    );
    let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
    let tab = &ok(&tabs)["terminals"][0];
    assert_eq!(tab["id"], terminal["id"]);
    assert!(tab["agent"]["idle_confirmed_at"].is_string(), "{tab}");
}

#[test]
fn handover_uses_the_excerpt_without_typing_in_idle_active_draft_or_dialog_tabs() {
    for case in ["idle", "active", "draft", "dialog"] {
        let mut fixture = Fixture::new();
        let (source, launch, session) = outgoing_fixture(&mut fixture);
        let terminal = &source["terminal"];
        if matches!(case, "idle" | "draft") {
            fixture.report(terminal, "Stop", json!({"session_id":session}));
            confirm_idle(&mut fixture, terminal, &session);
        } else {
            fixture.report(terminal, "UserPromptSubmit", json!({"session_id":session}));
            if case == "dialog" {
                fixture.report(terminal, "PermissionRequest", json!({"session_id":session}));
            }
        }
        if case == "draft" {
            let (mut controller, stream) = fixture.attach(terminal);
            let input = fixture.core.request(
                &mut *controller,
                12,
                "terminal.input",
                json!({"stream": stream, "expect_generation": 1, "data": "ZA=="}),
            );
            ok(&input);
            assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");
        }

        let preview = fixture.read(
            "agent.handover_pack",
            json!({
                "role_id":source["role"]["id"],"target":{"session":"new"}
            }),
        );
        let note = &ok(&preview)["note"];
        assert_eq!(note["possible_after_wait"], false, "{case}");
        assert_eq!(note["eligible_now"], false, "{case}");
        assert_eq!(note["reason"], "no_note_transport", "{case}");
        assert_eq!(note["reason_now"], "no_note_transport", "{case}");
        let mut args = excerpt_handover_args(&source);
        if case == "idle" {
            args["wait_ms"] = json!(2_000);
        }
        let reply = fixture.write("agent.relaunch", args);
        let pending = ok(&reply);
        assert_excerpt(&fixture, pending);
        assert_eq!(
            launch.input.recv_timeout(BOUND),
            Err(mpsc::RecvTimeoutError::Disconnected),
            "{case}"
        );
        let started = fixture.write("agent.handover_confirm", confirm_args(pending, "start"));
        assert_eq!(ok(&started)["handover"]["phase"], "done", "{case}");
        assert_eq!(fixture.launch.recv_timeout(BOUND).unwrap().generation, 2);
    }
}

fn assert_waited_stop_refused(fixture: &mut Fixture, source: &Value) {
    let mut args = excerpt_handover_args(source);
    args["wait_ms"] = json!(200);
    let reply = fixture.write("agent.relaunch", args);
    assert_eq!(reply["error"]["code"], "not_idle", "{reply}");
    assert_eq!(reply["error"]["admitted"], true);
    let handover = &fixture.role()["handover"];
    assert_eq!(handover["phase"], "failed");
    assert_eq!(handover["failure"]["phase"], "waiting_idle");
    assert_eq!(handover["input_held"], false);
    assert_eq!(handover["running"], "outgoing");
    let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
    let terminal = &ok(&tabs)["terminals"][0];
    assert_eq!(terminal["id"], source["terminal"]["id"]);
    assert_eq!(terminal["generation"], 1);
    assert_eq!(terminal["state"], "running");
    assert!(matches!(
        fixture.launch.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
}

#[test]
fn a_draft_prevents_the_stop_hold_even_after_confirmed_idle() {
    let mut fixture = Fixture::new();
    let (source, launch, session) = outgoing_fixture(&mut fixture);
    let terminal = &source["terminal"];
    fixture.report(terminal, "Stop", json!({"session_id": session}));
    confirm_idle(&mut fixture, terminal, &session);

    let (mut controller, stream) = fixture.attach(terminal);
    let input = fixture.core.request(
        &mut *controller,
        12,
        "terminal.input",
        json!({"stream": stream, "expect_generation": 1, "data": "ZA=="}),
    );
    assert_eq!(ok(&input)["written"], 1);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");

    // Claude's idle hook can be accepted again after its five-second input guard,
    // even though there has been no prompt submission or turn end since the draft.
    thread::sleep(Duration::from_millis(5_100));
    confirm_idle(&mut fixture, terminal, &session);
    assert_waited_stop_refused(&mut fixture, &source);
    let more = fixture.core.request(
        &mut *controller,
        13,
        "terminal.input",
        json!({"stream": stream, "expect_generation": 1, "data": "ZQ=="}),
    );
    assert_eq!(ok(&more)["written"], 1);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"e");
    assert_eq!(launch.input.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn a_draft_prevents_the_stop_hold_after_a_turn_that_the_client_began() {
    let mut fixture = Fixture::new();
    let (source, launch, session) = outgoing_fixture(&mut fixture);
    let terminal = &source["terminal"];
    fixture.report(terminal, "Stop", json!({"session_id": session}));

    let (mut controller, stream) = fixture.attach(terminal);
    let input = fixture.core.request(
        &mut *controller,
        12,
        "terminal.input",
        json!({"stream": stream, "expect_generation": 1, "data": "ZA=="}),
    );
    assert_eq!(ok(&input)["written"], 1);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");

    fixture.report(
        terminal,
        "UserPromptSubmit",
        json!({"session_id": session, "prompt": NOTICE}),
    );
    fixture.report(terminal, "Stop", json!({"session_id": session}));
    // Claude's idle report counts five seconds after the last input.
    thread::sleep(Duration::from_millis(5_100));
    confirm_idle(&mut fixture, terminal, &session);
    assert_waited_stop_refused(&mut fixture, &source);
}

#[test]
fn an_input_write_in_flight_prevents_the_waited_stop_hold() {
    let mut fixture = Fixture::new();
    let (source, launch, session) = outgoing_fixture(&mut fixture);
    let terminal = &source["terminal"];
    fixture.report(terminal, "Stop", json!({"session_id": session}));
    confirm_idle(&mut fixture, terminal, &session);

    let (mut controller, stream) = fixture.attach(terminal);
    fixture.backpressure.blocked.store(true, Ordering::Release);
    fixture.core.write(
        &mut *controller,
        &json!({
            "t": "req", "id": 12, "op": "terminal.input",
            "args": {"stream": stream, "expect_generation": 1, "data": "ZA=="}
        }),
    );
    let deadline = Instant::now() + BOUND;
    while !fixture.backpressure.writing.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "the owner write did not reach the PTY"
        );
        thread::sleep(Duration::from_millis(5));
    }
    confirm_idle(&mut fixture, terminal, &session);
    assert_waited_stop_refused(&mut fixture, &source);
    assert_eq!(launch.input.try_recv(), Err(mpsc::TryRecvError::Empty));

    fixture.backpressure.blocked.store(false, Ordering::Release);
    let input = fixture.core.read(&mut *controller);
    assert_eq!(input["id"], 12);
    assert_eq!(ok(&input)["written"], 1);
    assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");
    assert_eq!(launch.input.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[cfg(feature = "test-loopback")]
#[test]
fn mail_and_handover_write_no_bytes_during_the_stop_hold() {
    let point = "handover_stopping";
    let Some(pause) = std::env::var_os("ADE_HANDOVER_HOLD_PAUSE") else {
        let pause = tempfile::tempdir().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "mail_and_handover_write_no_bytes_during_the_stop_hold",
                "--nocapture",
            ])
            .env("ADE_HANDOVER_HOLD_PAUSE", pause.path())
            .env(
                "ADE_TEST_CREATE_FAULT",
                format!("{point}=pause:{}", pause.path().display()),
            )
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        return;
    };
    let pause = PathBuf::from(pause);
    let mut fixture = Fixture::new();
    fixture
        .db
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            [fixture.project.as_str().unwrap()],
        )
        .unwrap();
    let (source, launch, session) = outgoing_fixture(&mut fixture);
    fixture.report(
        &source["terminal"],
        "Notification",
        json!({
            "session_id": session, "notification_type": "idle_prompt"
        }),
    );
    let other = fixture.write(
        "agent.start",
        json!({
            "project_id": fixture.project, "role": {"key": "lead", "title": "Lead"},
            "client": "claude_code", "account_id": source["terminal"]["accounts"][0]["account_id"]
        }),
    );
    let other = ok(&other);
    fixture.launch.recv_timeout(BOUND).unwrap();

    let mut relaunch = send_write(&fixture, "agent.relaunch", excerpt_handover_args(&source));
    let deadline = Instant::now() + BOUND;
    while !pause.join(format!("{point}.reached")).exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    let roles = fixture.read("role.list", json!({"project_id": fixture.project}));
    let held = ok(&roles)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["id"] == source["role"]["id"])
        .unwrap();
    assert_eq!(held["handover"]["phase"], "stopping");
    assert_eq!(held["handover"]["input_held"], true);
    let (mut controller, stream) = fixture.attach(&source["terminal"]);
    let blocked = fixture.core.request(
        &mut *controller,
        12,
        "terminal.input",
        json!({"stream":stream,"expect_generation":1,"data":"ZA=="}),
    );
    assert_eq!(blocked["error"]["details"]["state"], "handing_over");

    let mut mail = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "tasks"]);
    fixture.core.write(&mut *mail, &greeting);
    assert_eq!(
        fixture.core.read(&mut *mail)["features"],
        greeting["features"]
    );
    let sent = write(
        &fixture.core,
        &mut *mail,
        "mail.send",
        json!({
            "project_id":fixture.project,"to":{"kind":"role","role_id":source["role"]["id"]},
            "text":"Still in the mailbox"
        }),
        Uuid::now_v7(),
    );
    assert_eq!(ok(&sent)["message"]["delivery"]["state"], "queued");
    assert_eq!(ok(&sent)["message"]["delivery"]["reach"], "on_read");

    let restarted = fixture.write(
        "agent.relaunch",
        json!({
            "role_id": other["role"]["id"], "expect_generation": 1, "session": "new"
        }),
    );
    assert_eq!(ok(&restarted)["terminal"]["generation"], 2);
    // Mail's queue scan on older cores runs every 500 ms.
    assert_eq!(
        launch.input.recv_timeout(Duration::from_millis(1_500)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    fs::write(pause.join(format!("{point}.go")), b"").unwrap();
    let result = fixture.core.read(&mut *relaunch);
    assert_excerpt(&fixture, ok(&result));
    assert_eq!(
        launch.input.recv_timeout(BOUND),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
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
            )) && arg.ends_with(&format!("Continue with the sample.\n{OPEN_WAIT}"))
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

/// The message of a launch without a process reached nobody (adapters.md 5.1).
#[test]
fn a_failed_spawn_with_a_message_tells_of_no_unreported_session() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    let original = fixture.bind(&source["terminal"], &launch);
    let stopped = fixture.write(
        "agent.stop",
        json!({"role_id": source["role"]["id"], "expect_generation": 1, "grace_ms": 0}),
    );
    ok(&stopped);
    fixture.fail_spawn.store(true, Ordering::Release);
    let failed = fixture.write(
        "agent.relaunch",
        json!({
            "role_id": source["role"]["id"], "expect_generation": 1, "session": "new",
            "prompt": "Continue with the sample."
        }),
    );
    assert_eq!(failed["error"]["code"], "spawn_failed", "{failed}");
    let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
    let tab = &ok(&tabs)["terminals"][0];
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["agent"]["session"]["id"], original);
    let notes = tab["agent"]["notes"].as_array().unwrap();
    assert!(!notes.contains(&json!("ended_unreported")), "{notes:?}");
    assert_eq!(fixture.role()["history"], json!([]));
}

/// The request's language goes to the successor and is saved with it, not before.
#[test]
fn a_handover_brings_its_language_with_the_successor() {
    const ASKED: &str = "Answer the user in English.";
    for fail_spawn in [false, true] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        fixture.bind(&source["terminal"], &launch);
        let role = source["role"]["id"].clone();
        let set = fixture.read(
            "role.set_profile",
            json!({"role_id": role, "answer_language": "ru"}),
        );
        let ru = json!({"answer_language": "ru"});
        assert_eq!(ok(&set)["role"]["profile"], ru);

        let codex = fixture.account("codex");
        let reply = fixture.write(
            "agent.relaunch",
            json!({
                "role_id": role, "expect_generation": 1, "session": "new", "client": "codex",
                "account_id": codex, "profile": {"answer_language": "en"},
                "handover": {"confirm": true, "note": "skip"}
            }),
        );
        let pending = ok(&reply).clone();
        assert_eq!(pending["handover"]["phase"], "confirming", "{pending}");
        assert_eq!(fixture.role()["profile"], ru);
        assert_eq!(
            fixture.role()["handover"]["to"]["profile"],
            json!({"answer_language": "en"})
        );

        fixture.fail_spawn.store(fail_spawn, Ordering::Release);
        let result = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
        if fail_spawn {
            assert_eq!(result["error"]["code"], "spawn_failed", "{result}");
            assert_eq!(fixture.role()["profile"], ru);
            continue;
        }
        let en = json!({"answer_language": "en"});
        assert_eq!(ok(&result)["role"]["profile"], en);
        let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
        assert_eq!(ok(&tabs)["terminals"][0]["agent"]["profile"], en);
        assert_eq!(fixture.role()["profile"], en);
        let incoming = fixture.launch.recv_timeout(BOUND).unwrap();
        let asked = incoming.args.iter().filter(|arg| arg.contains(ASKED));
        assert_eq!(asked.count(), 1, "{:?}", incoming.args);
    }
}

/// The new agent gets the role's full access the way its own client takes it.
#[test]
fn a_handover_carries_the_saved_full_access_to_the_other_client() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    fixture.bind(&source["terminal"], &launch);
    let full = json!({"role_id": source["role"]["id"], "permission": "full"});
    ok(&fixture.read("role.set_profile", full));
    let codex = fixture.account("codex");
    let pending = fixture.start_confirmation(&source, "codex", &codex);
    let result = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
    let profile = json!({"answer_language": null, "permission": "full"});
    assert_eq!(ok(&result)["role"]["profile"], profile);
    let incoming = fixture.launch.recv_timeout(BOUND).unwrap();
    assert_eq!(incoming.client, "codex");
    // Codex reads `-c` before a subcommand or the prompt; other launch settings stand there too.
    let args = &incoming.args;
    let mut options = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest
        .next()
        .filter(|arg| *arg != "--" && arg.starts_with('-'))
    {
        match arg.as_str() {
            "-c" => options.push(rest.next().expect("a value after -c").as_str()),
            "--model" => _ = rest.next(),
            _ => {}
        }
    }
    for (key, pair) in [
        ("approval_policy", "approval_policy=\"never\""),
        ("sandbox_mode", "sandbox_mode=\"danger-full-access\""),
    ] {
        let before = options.iter().filter(|option| **option == pair).count();
        assert_eq!(before, 1, "{pair} before a subcommand or prompt: {args:#?}");
        // No second value of the same key anywhere, which could win over this one.
        let named = args.iter().filter(|arg| arg.contains(key)).count();
        assert_eq!(named, 1, "{key} once: {args:#?}");
    }
}

/// Event: the Claude Code settings of the account that takes over forbid full access. Known in
/// time, the old agent keeps running; changed later, the handover fails and nothing starts.
#[test]
fn a_handover_to_claude_settings_that_forbid_full_access_is_refused() {
    for late in [false, true] {
        let mut fixture = Fixture::new();
        let source = fixture.start("claude_code");
        let launch = fixture.launch.recv_timeout(BOUND).unwrap();
        fixture.bind(&source["terminal"], &launch);
        let role = &source["role"]["id"];
        let full = json!({"role_id": role, "permission": "full"});
        ok(&fixture.read("role.set_profile", full));
        let account = source["terminal"]["accounts"][0]["account_id"].clone();
        let settings = fixture._temp.path().join("claude_code-home/settings.json");
        let forbid = r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#;
        let refused = if late {
            let pending = fixture.start_confirmation(&source, "claude_code", &account);
            fs::write(&settings, forbid).unwrap();
            fixture.write("agent.handover_confirm", confirm_args(&pending, "start"))
        } else {
            fs::write(&settings, forbid).unwrap();
            fixture.write(
                "agent.relaunch",
                json!({
                    "role_id": role, "expect_generation": 1, "session": "new",
                    "client": "claude_code", "account_id": account,
                    "handover": {"confirm": true, "note": "skip"}
                }),
            )
        };
        assert_eq!(refused["error"]["code"], "unsupported", "{refused}");
        let blocked = json!({"what": "permission_profile_blocked", "client": "claude_code"});
        assert_eq!(refused["error"]["details"], blocked, "{refused}");
        let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
        let tab = &ok(&tabs)["terminals"][0];
        assert_eq!(tab["generation"], 1, "{tab}");
        if late {
            assert_eq!(tab["state"], "exited", "{tab}");
            // The record keeps the cause's code, and its client is the one it was to start.
            let handover = fixture.role()["handover"].clone();
            assert_eq!(handover["phase"], "failed", "{handover}");
            let failure = &handover["failure"];
            assert_eq!(failure["code"], "unsupported", "{failure}");
            assert_eq!(failure["what"], blocked["what"], "{failure}");
            assert_eq!(failure["reason"], blocked["what"], "{failure}");
            assert_eq!(handover["to"]["client"], blocked["client"], "{handover}");
        } else {
            assert_eq!(tab["state"], "running", "{tab}");
        }
        assert!(fixture.launch.try_recv().is_err());
    }
}

#[test]
fn a_failed_spawn_keeps_its_reason_and_an_old_record_reads_without_one() {
    let mut fixture = Fixture::new();
    let source = fixture.start("claude_code");
    let launch = fixture.launch.recv_timeout(BOUND).unwrap();
    fixture.bind(&source["terminal"], &launch);
    let codex = fixture.account("codex");
    let pending = fixture.start_confirmation(&source, "codex", &codex);
    fixture.fail_spawn.store(true, Ordering::Release);
    let result = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
    assert_eq!(result["error"]["code"], "spawn_failed", "{result}");

    let failure = json!({
        "code": "spawn_failed", "phase": "starting", "reason": "not_found",
        "message": "The terminal could not start"
    });
    let handover = fixture.role()["handover"].clone();
    assert_eq!(handover["failure"], failure);
    assert_eq!(handover["running"], "none");
    let id = handover["id"].as_str().unwrap();
    let stored: String = fixture
        .db
        .query_row(
            "SELECT failure FROM role_handovers WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), failure);

    // A record from before the two fields, and one from a build with more.
    let old = json!({"code": "spawn_failed", "phase": "starting"});
    let mut newer = failure.clone();
    newer["later"] = json!("field");
    for (stored, read) in [(&old, &old), (&newer, &failure)] {
        fixture
            .db
            .execute(
                "UPDATE role_handovers SET failure = ?2 WHERE id = ?1",
                params![id, stored.to_string()],
            )
            .unwrap();
        assert_eq!(&fixture.role()["handover"]["failure"], read);
    }
}

#[test]
fn a_handover_that_fails_before_the_stop_says_the_agent_still_runs() {
    let mut fixture = Fixture::new();
    let (source, _launch, _) = outgoing_fixture(&mut fixture);
    let mut args = excerpt_handover_args(&source);
    args["wait_ms"] = json!(10_000);
    let mut relaunch = send_write(&fixture, "agent.relaunch", args);
    fixture.until_role(|role| role["handover"]["phase"] == "waiting_idle");
    let set = fixture.read(
        "role.set_sandbox",
        json!({"role_id": source["role"]["id"], "sandbox": "worktree"}),
    );
    ok(&set);
    let reply = fixture.core.read(&mut *relaunch);
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    assert_eq!(reply["error"]["admitted"], true);

    let handover = &fixture.role()["handover"];
    assert_eq!(handover["phase"], "failed");
    assert_eq!(
        handover["failure"],
        json!({
            "code": "conflict", "phase": "waiting_idle",
            "message": "The worktree sandbox preference changed"
        })
    );
    assert_eq!(handover["running"], "outgoing");
    let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
    assert_eq!(ok(&tabs)["terminals"][0]["generation"], 1);
    assert_eq!(ok(&tabs)["terminals"][0]["state"], "running");
}

/// Event: a person hands a working agent over to an account they named, and that account cannot
/// start. The agent goes on, and the refusal names the cause as it does for a plain restart.
#[test]
fn a_handover_to_a_named_account_that_cannot_start_stops_nothing() {
    for cause in [
        "signed_out",
        "home_missing",
        "client_not_installed",
        "off_path",
        "ceiling_reached",
    ] {
        let mut fixture = Fixture::new();
        let (source, launch, session) = outgoing_fixture(&mut fixture);
        let codex = fixture.account("codex");
        fixture.cannot_start(&codex, cause);

        let mut press = json!({
            "role_id": source["role"]["id"], "expect_generation": 1, "session": "new",
            "client": "codex", "account_id": codex
        });
        let restart = fixture.write("agent.relaunch", press.clone());
        press["handover"] = json!({"confirm": true, "note": "skip"});
        let handover = fixture.write("agent.relaunch", press);
        let error = &handover["error"];
        if ["client_not_installed", "off_path"].contains(&cause) {
            assert_eq!(error["code"], "client_not_installed", "{handover}");
        } else {
            assert_eq!(error["code"], "account_unusable", "{handover}");
            assert_eq!(error["details"]["reason"], cause, "{handover}");
        }
        assert_eq!(error, &restart["error"], "{cause}");
        assert_eq!(error["admitted"], false, "{handover}");
        assert_eq!(fixture.handovers(), 0, "{cause}");

        let role = fixture.role();
        assert_eq!(role["client"], "claude_code", "{role}");
        assert!(role["handover"].is_null(), "{role}");
        let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
        let tab = &ok(&tabs)["terminals"][0];
        assert_eq!(tab["generation"], 1, "{cause}: {tab}");
        assert_eq!(tab["state"], "running", "{cause}: {tab}");
        assert!(fixture.launch.try_recv().is_err(), "{cause}");

        // The same process takes the next message and works on in the same session.
        let terminal = &source["terminal"];
        let (mut controller, stream) = fixture.attach(terminal);
        let input = fixture.core.request(
            &mut *controller,
            12,
            "terminal.input",
            json!({"stream": stream, "expect_generation": 1, "data": "ZA=="}),
        );
        ok(&input);
        assert_eq!(launch.input.recv_timeout(BOUND).unwrap().1, b"d");
        for (event, state) in [("UserPromptSubmit", "running"), ("Stop", "waiting_input")] {
            fixture.report(terminal, event, json!({"session_id": session}));
            let tabs = fixture.read("terminal.list", json!({"project_id": fixture.project}));
            let agent = &ok(&tabs)["terminals"][0]["agent"];
            assert_eq!(agent["state"], state, "{cause}: {agent}");
            assert_eq!(agent["session"]["id"], session, "{cause}: {agent}");
        }
    }
}

#[test]
fn owner_stop_interrupts_a_handover_waiting_for_idle() {
    let mut fixture = Fixture::new();
    let (source, launch, _) = outgoing_fixture(&mut fixture);
    let mut args = excerpt_handover_args(&source);
    args["wait_ms"] = json!(10_000);
    let mut relaunch = send_write(&fixture, "agent.relaunch", args);
    let deadline = Instant::now() + BOUND;
    while fixture.role()["handover"]["phase"] != "waiting_idle" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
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
    assert_eq!(
        launch.input.recv_timeout(BOUND),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(fixture.launch.try_recv().is_err());
}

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
    fn ordinary_resume_refuses_a_new_paid_default_without_stopping_the_agent() {
        let mut setup = MoveFixture::new();
        let role_id = setup.started["role"]["id"].as_str().unwrap();
        let terminal_id = setup.started["terminal"]["id"].as_str().unwrap();
        let target = setup.target["id"].as_str().unwrap();
        // A role can keep a session on its original account while its next start uses the default.
        setup
            .fixture
            .db
            .execute("DELETE FROM role_accounts WHERE role_id = ?1", [role_id])
            .unwrap();
        ok(&setup.fixture.read(
            "account.update",
            json!({"account_id":target,"kind":"api_key"}),
        ));
        ok(&setup
            .fixture
            .read("account.set_default", json!({"account_id":target})));
        let resolved = setup.fixture.read(
            "account.resolve",
            json!({"client":"claude_code","project_id":setup.fixture.project,"role_id":role_id}),
        );
        assert_eq!(ok(&resolved)["binding"]["account_id"], target);
        assert_eq!(ok(&resolved)["binding"]["resolved_by"], "client_default");

        let reply = setup.fixture.write(
            "agent.relaunch",
            json!({"role_id":role_id,"expect_generation":1,"session":"resume"}),
        );
        assert_eq!(reply["error"]["code"], "metered_target", "{reply}");
        assert_eq!(reply["error"]["admitted"], false);
        assert_eq!(reply["error"]["details"]["account_id"], target);
        let (state, generation): (String, i64) = setup
            .fixture
            .db
            .query_row(
                "SELECT state, generation FROM terminals WHERE id = ?1",
                [terminal_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((state.as_str(), generation), ("running", 1));
        assert!(setup.fixture.launch.try_recv().is_err());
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
    fn a_waited_move_leaves_a_begun_line_and_goes_on_once_it_is_sent() {
        if std::env::consts::OS != "linux" {
            return;
        }
        let mut setup = MoveFixture::new();
        let tab = setup.started["terminal"].clone();
        let session = setup.session.clone();
        let (mut controller, stream_id) = setup.fixture.attach(&tab);
        let mut types = |setup: &MoveFixture, data: &str| {
            let input = setup.fixture.core.request(
                &mut *controller,
                15,
                "terminal.input",
                json!({"stream":stream_id,"expect_generation":1,"data":data}),
            );
            ok(&input);
        };
        let turn = |setup: &mut MoveFixture, prompt: &str| {
            let prompt = json!({"session_id":session,"prompt":prompt});
            setup.fixture.report(&tab, "UserPromptSubmit", prompt);
            setup
                .fixture
                .report(&tab, "Stop", json!({"session_id":session}));
            // Claude's idle report counts five seconds after the last input.
            thread::sleep(Duration::from_millis(5_100));
            setup.idle();
        };

        types(&setup, "eA==");
        turn(&mut setup, NOTICE);
        let args = setup.args(200);
        let refused = setup.fixture.write("agent.relaunch", args);
        assert_eq!(refused["error"]["code"], "not_idle", "{refused}");
        assert_eq!(refused["error"]["details"]["reason"], "draft_possible");
        assert_eq!(setup.count("SELECT count(*) FROM account_moves"), 0);

        // Enter.
        types(&setup, "DQ==");
        turn(&mut setup, "x");
        let mut stream = setup.send(Uuid::now_v7(), 2_000);
        let launch = setup.fixture.launch.recv_timeout(BOUND).unwrap();
        setup.confirm(&launch, setup.target_transcript.clone());
        let reply = setup.fixture.core.read(&mut *stream);
        assert_eq!(ok(&reply)["move"]["outcome"], "moved");
        assert_eq!(ok(&reply)["move"]["lost"], json!([]));
    }

    /// Types one letter, reports what follows it, and returns what a move lost when it was rolled
    /// back.
    fn lost_after_typing(setup: &mut MoveFixture, reports: &[(&str, Value)]) -> Value {
        let tab = setup.started["terminal"].clone();
        let (mut controller, stream_id) = setup.fixture.attach(&tab);
        thread::sleep(Duration::from_millis(5));
        let input = setup.fixture.core.request(
            &mut *controller,
            15,
            "terminal.input",
            json!({"stream":stream_id,"expect_generation":1,"data":"eA=="}),
        );
        ok(&input);
        for (event, payload) in reports {
            setup.fixture.report(&tab, event, payload.clone());
        }

        let mut stream = setup.send(Uuid::now_v7(), 0);
        let target = setup.fixture.launch.recv_timeout(BOUND).unwrap();
        setup.confirm(&target, setup.source_transcript.clone());
        let rollback = setup.fixture.launch.recv_timeout(BOUND).unwrap();
        setup.confirm(&rollback, setup.source_transcript.clone());
        let reply = setup.fixture.core.read(&mut *stream);
        let details = &reply["error"]["details"];
        assert_eq!(details["outcome"], "rolled_back", "{reply}");
        details["lost"].clone()
    }

    #[test]
    fn a_rolled_back_move_names_the_draft_that_a_turn_of_the_clients_own_followed() {
        if std::env::consts::OS != "linux" {
            return;
        }
        let mut setup = MoveFixture::new();
        let notice = json!({"session_id":setup.session,"prompt":NOTICE});
        let end = json!({"session_id":setup.session});
        let reports = [("UserPromptSubmit", notice), ("Stop", end)];
        let lost = lost_after_typing(&mut setup, &reports);
        assert_eq!(lost, json!(["prompt_input"]));
    }

    #[test]
    fn a_rolled_back_move_names_a_line_typed_while_the_last_turn_ran() {
        if std::env::consts::OS != "linux" {
            return;
        }
        let mut setup = MoveFixture::new();
        let tab = setup.started["terminal"].clone();
        let prompt = json!({"session_id":setup.session,"prompt":"Fix the build"});
        setup.fixture.report(&tab, "UserPromptSubmit", prompt);
        let end = json!({"session_id":setup.session});
        let lost = lost_after_typing(&mut setup, &[("Stop", end)]);
        assert_eq!(lost, json!(["prompt_input"]));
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
    assert_eq!(status.schema_version, Some(38));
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

/// Event: Codex dropped off PATH, the person's replacement was refused, and they repaired PATH.
#[test]
fn a_refused_handover_leaves_nothing_in_the_way_of_the_next_one() {
    let mut fixture = Fixture::new();
    let (source, _launch, _) = outgoing_fixture(&mut fixture);
    let codex = fixture.account("codex");
    fixture.cannot_start(&codex, "off_path");
    let press = json!({
        "role_id": source["role"]["id"], "expect_generation": 1, "session": "new",
        "client": "codex", "account_id": codex, "handover": {"confirm": true, "note": "skip"}
    });
    let refused = fixture.write("agent.relaunch", press);
    let code = &refused["error"]["code"];
    assert_eq!(code, "client_not_installed", "{refused}");

    let repaired = fixture.bin.join("codex");
    fixture
        .machine
        .move_program(fixture.vendors_codex(), repaired);
    let pending = fixture.start_confirmation(&source, "codex", &codex);
    let started = fixture.write("agent.handover_confirm", confirm_args(&pending, "start"));
    assert_eq!(ok(&started)["role"]["client"], "codex", "{started}");
    let incoming = fixture.launch.recv_timeout(BOUND).unwrap();
    assert_eq!((incoming.client, incoming.generation), ("codex", 2));
}

mod stop_first {
    use super::*;

    const WAIT_MS: u32 = 4_000;
    const STOP_BOUND: Duration = Duration::from_secs(2);

    fn send(fixture: &Fixture, op: &str, op_id: Uuid, args: Value) -> Box<dyn IpcStream> {
        let mut stream = connect(&fixture.core);
        fixture.core.write(
            &mut *stream,
            &json!({"t":"req", "id":20, "op":op, "op_id":op_id, "args":args}),
        );
        stream
    }

    fn operation(fixture: &mut Fixture, id: Uuid) -> Value {
        fixture.read("operation.get", json!({"op_id":id}))
    }

    fn stop_during_wait(handover: bool, same_role: bool) {
        let mut fixture = Fixture::new();
        if !same_role {
            let mut owner = fixture.core.connect();
            let mut greeting = hello();
            greeting["features"] = json!(["agents", "accounts", "control"]);
            fixture.core.write(&mut *owner, &greeting);
            let welcome = fixture.core.read(&mut *owner);
            assert_eq!(welcome["features"], greeting["features"], "{welcome}");
            let team = fixture.core.request(
                &mut *owner,
                10,
                "project.set_agent_mode",
                json!({"project_id":fixture.project, "mode":"team"}),
            );
            assert_eq!(ok(&team)["project"]["agent_mode"], "team");
        }
        let (source, _launch, session) = outgoing_fixture(&mut fixture);
        fixture.report(
            &source["terminal"],
            "UserPromptSubmit",
            json!({"session_id":session}),
        );
        let stop_target = if same_role {
            source.clone()
        } else {
            let reply = fixture.write(
                "agent.start",
                json!({
                    "project_id":fixture.project, "role":{"key":"peer","title":"Peer"},
                    "client":"claude_code",
                    "account_id":source["terminal"]["accounts"][0]["account_id"],
                    "model":"initial-model"
                }),
            );
            let started = ok(&reply).clone();
            assert_ne!(started["role"]["id"], source["role"]["id"]);
            let _peer = fixture.launch.recv_timeout(BOUND).expect("peer launched");
            started
        };
        let project = json!({"project_id":fixture.project});
        let tabs = fixture.read("terminal.list", project.clone());
        assert!(
            ok(&tabs)["terminals"]
                .as_array()
                .expect("terminal list")
                .iter()
                .any(|tab| tab["id"] == source["terminal"]["id"]
                    && tab["state"] == "running"
                    && tab["agent"]["state"] == "running"),
            "{tabs}"
        );

        let mut args = json!({
            "role_id":source["role"]["id"], "expect_generation":1,
            "session":"new", "wait_ms":WAIT_MS
        });
        if handover {
            args["handover"] = json!({"confirm":true,"note":"skip"});
        }
        let relaunch_id = Uuid::now_v7();
        let mut relaunch = send(&fixture, "agent.relaunch", relaunch_id, args);
        let deadline = Instant::now() + BOUND;
        let admitted = loop {
            let receipt = operation(&mut fixture, relaunch_id);
            if receipt["ok"] == true {
                break receipt;
            }
            assert!(Instant::now() < deadline, "relaunch admission: {receipt}");
            thread::sleep(Duration::from_millis(10));
        };
        let phase = if handover {
            "waiting_idle"
        } else {
            "relaunching"
        };
        assert_eq!(ok(&admitted)["operation"]["state"], "running", "{admitted}");
        assert_eq!(ok(&admitted)["operation"]["phase"], phase, "{admitted}");

        let stop_id = Uuid::now_v7();
        let started_at = Instant::now();
        let mut stop = send(
            &fixture,
            "agent.stop",
            stop_id,
            json!({"role_id":stop_target["role"]["id"], "expect_generation":1, "grace_ms":0}),
        );
        thread::sleep(Duration::from_millis(250));
        let stop_snapshot = operation(&mut fixture, stop_id);
        let relaunch_snapshot = operation(&mut fixture, relaunch_id);
        let sample_ms = started_at.elapsed().as_millis();
        let stopped = fixture.core.read_with_timeout(&mut *stop, BOUND + BOUND);
        let elapsed = started_at.elapsed();
        let at_stop = operation(&mut fixture, relaunch_id);
        let replaced = fixture
            .core
            .read_with_timeout(&mut *relaunch, BOUND + BOUND);
        let code = replaced["error"]["code"].as_str();
        let message = replaced["error"]["message"].as_str();
        let stop_status = if stop_snapshot["ok"] == true {
            &stop_snapshot["result"]["operation"]["state"]
        } else {
            &stop_snapshot["error"]["code"]
        };
        eprintln!(
            "ADE-949 measured handover={handover} same_role={same_role} elapsed_ms={} \
             sample_ms={sample_ms} stop_status={stop_status} relaunch_state={} relaunch_phase={} \
             relaunch_at_stop={} stop_ok={} relaunch_code={code:?} relaunch_message={message:?}",
            elapsed.as_millis(),
            relaunch_snapshot["result"]["operation"]["state"],
            relaunch_snapshot["result"]["operation"]["phase"],
            at_stop["result"]["operation"]["state"],
            stopped["ok"],
        );

        assert_eq!(ok(&stopped)["terminal"]["state"], "exited", "{stopped}");
        assert_eq!(ok(&stopped)["terminal"]["generation"], 1, "{stopped}");
        assert!(
            elapsed < STOP_BOUND,
            "Stop took {elapsed:?} while relaunch waited"
        );
        if same_role {
            assert_eq!(code, Some("interrupted"), "{replaced}");
        } else {
            assert_eq!(ok(&at_stop)["operation"]["state"], "running", "{at_stop}");
            assert_eq!(code, Some("not_idle"), "{replaced}");
        }
        let tabs = fixture.read("terminal.list", project);
        let source_tab = ok(&tabs)["terminals"]
            .as_array()
            .expect("terminal list")
            .iter()
            .find(|tab| tab["id"] == source["terminal"]["id"])
            .expect("source tab");
        assert_eq!(source_tab["generation"], 1, "{source_tab}");
        assert_eq!(
            source_tab["state"],
            if same_role { "exited" } else { "running" }
        );
        assert!(
            fixture.launch.try_recv().is_err(),
            "an unexpected process started"
        );
    }

    #[test]
    fn stops_the_restarting_role() {
        stop_during_wait(false, true);
    }

    #[test]
    fn stops_another_role_during_restart() {
        stop_during_wait(false, false);
    }

    #[test]
    fn stops_the_replacing_role() {
        stop_during_wait(true, true);
    }

    #[test]
    fn stops_another_role_during_replacement() {
        stop_during_wait(true, false);
    }
}
