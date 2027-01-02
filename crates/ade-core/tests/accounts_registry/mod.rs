use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    codex,
    store::AccountRecord,
    wire::accounts::{Account, AccountKind, AccountLimitReading, LimitVerdict, ResolvedBy},
};
use ade_platform::{
    BaseEnvironment, Environment, IpcStream, LaunchSpec, Platform, PlatformError, PtyChild,
    PtyOutput, PtySize, PtySystem, ShellInfo, Shells,
    fake::{Event, FakeConfig, FakeHandle, ProcCtx, platform},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

use super::service_helpers::{Core, hello};

mod catalogue_sources;
mod claude_introduction;
mod claude_models;
mod claude_question;
mod failed_answers;
mod home_moves;
mod profile_binding;
mod profile_recovery_ipc;
mod profile_status;
mod usage;

const CLAUDE_OVERRIDES: [&str; 7] = [
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];
const CODEX_OVERRIDES: [&str; 2] = ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];
/// `agy usage --json` as recorded on 2026-12-11 (ADE-106), and two failures derived from the
/// vendor's headless page (`tests/fixtures/antigravity/README.md`).
const AGY_USAGE_RECORDED: &str = include_str!("../fixtures/antigravity/usage/recorded.json");
const AGY_USAGE_AUTH_REQUIRED: &str =
    include_str!("../fixtures/antigravity/usage/derived-auth-required.json");
const AGY_USAGE_OTHER_ERROR: &str =
    include_str!("../fixtures/antigravity/usage/derived-other-error.json");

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

struct Fixture {
    core: Core,
    control: Box<dyn IpcStream>,
    home: PathBuf,
    data: PathBuf,
    state: PathBuf,
    launches: Arc<Mutex<Vec<Launch>>>,
    claude_probes: Arc<Mutex<Vec<Environment>>>,
    claude_status: Arc<Mutex<ClaudeStatus>>,
    environment: Environment,
    machine: FakeHandle,
    _root: TempDir,
}

#[derive(Default)]
enum ClaudeStatus {
    #[default]
    FromHome,
    SignedOut,
    Expired,
    OtherDirectory(PathBuf),
}

struct Launch {
    program: PathBuf,
    cwd: PathBuf,
    env: Environment,
    args: Vec<std::ffi::OsString>,
}

struct CapturePty {
    delegate: Arc<dyn PtySystem>,
    launches: Arc<Mutex<Vec<Launch>>>,
}

impl PtySystem for CapturePty {
    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        self.launches.lock().unwrap().push(Launch {
            program: spec.program.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            args: spec.args.clone(),
        });
        self.delegate.spawn(spec, size, output)
    }
}

impl Fixture {
    fn new() -> Self {
        Self::without_program("")
    }

    fn without_program(missing: &str) -> Self {
        Self::start(missing, false)
    }

    fn start(missing: &str, claude_sign_in: bool) -> Self {
        Self::with_login(missing, claude_sign_in, false)
    }

    fn with_login(missing: &str, claude_sign_in: bool, hold_login: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let home = platform.paths.home().to_owned();
        let data = platform.paths.dirs().data.clone();
        let state = platform.paths.dirs().state.clone();
        fs::create_dir_all(&home).unwrap();
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("bash"), b"").unwrap();
        machine.register_program(
            bin.join("bash"),
            Arc::new(|ctx, _| {
                let _ = ctx.next_event(true, std::time::Duration::from_secs(15));
            }),
        );
        let launches = Arc::new(Mutex::new(Vec::new()));
        let mut environment = Environment::new();
        environment.set("HOME", home.as_os_str());
        environment.set("XDG_CONFIG_HOME", home.join("fixture-config").as_os_str());
        environment.set("QWEN_HOME", home.join(".qwen-second").as_os_str());
        environment.set("CODEX_HOME", home.join(".codex").as_os_str());
        for name in CODEX_OVERRIDES {
            environment.set(name, "synthetic-value");
        }
        environment.set("OPENAI_API_KEY", "synthetic-openai-value");
        environment.set("PATH", bin.as_os_str());
        if claude_sign_in {
            environment.set("CLAUDE_CONFIG_DIR", home.join("unrelated").as_os_str());
            for name in CLAUDE_OVERRIDES {
                environment.set(name, "synthetic-value");
            }
        }
        let claude_probes = Arc::new(Mutex::new(Vec::new()));
        let claude_status = Arc::new(Mutex::new(ClaudeStatus::default()));
        for (program, version) in [
            ("claude", "2.1.340"),
            ("codex", "0.175.0"),
            ("qwen", "0.29.7"),
            ("agy", "1.5.27"),
        ] {
            if program == missing {
                continue;
            }
            let default_claude = home.join(".claude");
            let probes = claude_probes.clone();
            let status_mode = claude_status.clone();
            let logged_in = AtomicBool::new(false);
            let executable = bin.join(program);
            fs::write(&executable, b"").unwrap();
            machine.register_program(
                executable,
                Arc::new(move |ctx, args| {
                    if args == ["--version"] {
                        ctx.write_out(format!("{program} {version}\n").as_bytes())
                            .unwrap();
                    } else if program == "codex" && args == ["app-server"] {
                        codex_request(&ctx);
                        codex_reply(&ctx, json!({"account":null,"requiresOpenaiAuth":false}));
                    } else if program == "claude" && args == ["auth", "status"] {
                        let env = ctx.environment();
                        probes.lock().unwrap().push(env.clone());
                        let config = env
                            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                            .map_or(default_claude.as_path(), Path::new);
                        let api_key = env.get(OsStr::new("ANTHROPIC_API_KEY")).is_some();
                        let mode = status_mode.lock().unwrap();
                        let reported = match &*mode {
                            ClaudeStatus::OtherDirectory(path) => path.as_path(),
                            _ => config,
                        };
                        let logged_in = !matches!(*mode, ClaudeStatus::SignedOut)
                            && (config == default_claude || logged_in.load(Ordering::SeqCst));
                        let method = match (claude_sign_in, api_key, logged_in) {
                            (false, _, _) => "none",
                            (true, true, _) => "api_key",
                            (true, false, true) => "claude.ai",
                            (true, false, false) => "none",
                        };
                        let mut status = json!({
                            "configDirectory": reported,
                            "authMethod": method,
                            "email": "discard-this-field@example.invalid",
                            "other": "discard-this-field",
                        });
                        if matches!(*mode, ClaudeStatus::Expired) {
                            status["loginExpiresAt"] = json!("1970-01-01T00:00:00Z");
                        }
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                        let code = if claude_sign_in {
                            u32::from(method == "none")
                        } else {
                            2
                        };
                        ctx.exit(code);
                    } else if program == "claude" && crate::claude_answers::asked(&args) {
                        let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let default = config
                            .is_none_or(|config| Path::new(config) == default_claude.as_path());
                        let signed_out =
                            matches!(*status_mode.lock().unwrap(), ClaudeStatus::SignedOut);
                        if claude_sign_in
                            && !signed_out
                            && (default || logged_in.load(Ordering::SeqCst))
                        {
                            // The cases here are about the sign-in, which numbers prove.
                            crate::claude_answers::numbers(&ctx);
                        } else {
                            crate::claude_answers::nobody(&ctx);
                        }
                    } else if program == "claude" && args == ["auth", "login"] && claude_sign_in {
                        if hold_login {
                            let _ = ctx.next_event(true, std::time::Duration::from_secs(15));
                        }
                        logged_in.store(true, Ordering::SeqCst);
                    } else if program == "agy" && args == ["usage", "--json"] {
                        // Like an account the vendor's page says has no usage command: the
                        // state stays unknown unless a test installs its own `agy`.
                        ctx.write_out(AGY_USAGE_OTHER_ERROR.as_bytes()).unwrap();
                        ctx.exit(1);
                    } else {
                        panic!("Unexpected fake executable arguments");
                    }
                }),
            );
        }
        let (core, control) = Self::launch_core(platform, &machine, &environment, &launches);
        Self {
            core,
            control,
            home,
            data,
            state,
            launches,
            claude_probes,
            claude_status,
            environment,
            machine,
            _root: root,
        }
    }

    fn launch_core(
        mut platform: Platform,
        machine: &FakeHandle,
        environment: &Environment,
        launches: &Arc<Mutex<Vec<Launch>>>,
    ) -> (Core, Box<dyn IpcStream>) {
        platform.pty = Arc::new(CapturePty {
            delegate: platform.pty.clone(),
            launches: launches.clone(),
        });
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells.clone(),
            environment: environment.clone(),
        });
        let core = Core::start(platform, machine.another_instance());
        let mut control = Self::connect_accounts(&core);
        let ready = core.wait_initialized(&mut *control);
        assert_eq!(ready["result"]["core"]["state"], "ready", "{ready}");
        (core, control)
    }

    fn connect_accounts(core: &Core) -> Box<dyn IpcStream> {
        let mut control = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["accounts"]);
        core.write(&mut *control, &greeting);
        let welcome = core.read(&mut *control);
        assert_eq!(welcome["features"], json!(["accounts"]), "{welcome}");
        control
    }

    fn restart(&mut self) {
        assert_eq!(self.core.stop(&mut *self.control)["code"], "shutting_down");
        (self.core, self.control) = Self::launch_core(
            self.machine.another_instance(),
            &self.machine,
            &self.environment,
            &self.launches,
        );
    }

    fn db(&self) -> Connection {
        let db = Connection::open(self.state.join("ade.sqlite3")).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        db
    }

    fn dir(&self, path: &str) -> PathBuf {
        let path = self.home.join(path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.core.request(&mut *self.control, 10, op, args)
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        self.write_id(op, args, Uuid::now_v7())
    }

    fn write_id(&mut self, op: &str, args: Value, op_id: Uuid) -> Value {
        self.core.write(
            &mut *self.control,
            &json!({"t":"req","id":10,"op":op,"op_id":op_id,"args":args}),
        );
        let frame = self.core.read(&mut *self.control);
        assert_eq!(frame["id"], 10, "{frame}");
        frame
    }

    fn register(&mut self, client: &str, path: &Path) -> Value {
        let registered = ok(self.write("account.register", register_args(client, path)));
        let accounts = ok(self.read("account.list", json!({"client": client})));
        accounts["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == registered["account"]["id"])
            .unwrap()
            .clone()
    }

    fn check_claude_status(&mut self, account: &Value, status: ClaudeStatus) -> Value {
        *self.claude_status.lock().unwrap() = status;
        ok(self.read("account.check_sign_in", json!({"account_id":account["id"]})))["account"]
            ["sign_in"]
            .clone()
    }

    fn watch(&self, topics: &[&str]) -> (Box<dyn IpcStream>, Value) {
        let mut connection = Self::connect_accounts(&self.core);
        let response = self.core.request(
            &mut *connection,
            1,
            "events.subscribe",
            json!({"topics": topics,"snapshot":true}),
        );
        (connection, ok(response))
    }

    fn finish_shell(&self, tab: &Value) {
        let (mut exits, _) = self.watch(&["terminals"]);
        let mut controller = self.core.connect();
        self.core.greet(&mut *controller);
        let attached = ok(self.core.request(
            &mut *controller,
            11,
            "terminal.attach",
            json!({
                "terminal_id":tab["id"],"mode":"control",
                "resume":{"epoch":tab["output_epoch"],"seq":tab["seq_head"]},
            }),
        ));
        assert_eq!(attached["mode_used"], "replay");
        ok(self.core.request(
            &mut *controller,
            12,
            "terminal.signal",
            json!({
                "stream":attached["stream"],"expect_generation":tab["generation"],"signal":"KILL",
            }),
        ));
        assert!((0..8).any(|_| {
            let event = self.core.read(&mut *exits);
            event["name"] == "terminal.exited" && event["data"]["terminal_id"] == tab["id"]
        }));
    }

    fn fake_codex(&self, run: impl Fn(ProcCtx, Vec<String>) + Send + Sync + 'static) {
        self.machine
            .register_program(self._root.path().join("bin/codex"), Arc::new(run));
    }

    /// A `qwen` that answers `--version` and runs `run` for any other call.
    fn fake_qwen(&self, run: impl Fn(ProcCtx, Vec<String>) + Send + Sync + 'static) {
        self.machine.register_program(
            self._root.path().join("bin/qwen"),
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"qwen 0.29.9\n").unwrap();
                } else {
                    run(ctx, args);
                }
            }),
        );
    }

    /// An `agy` of `version` that runs `run` for any call but `--version`.
    fn fake_agy(
        &self,
        version: &'static str,
        run: impl Fn(ProcCtx, Vec<String>) + Send + Sync + 'static,
    ) {
        self.machine.register_program(
            self._root.path().join("bin/agy"),
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(format!("{version}\n").as_bytes()).unwrap();
                } else {
                    run(ctx, args);
                }
            }),
        );
    }

    /// The account's home as the core canonicalized it.
    fn canonical_home(&self, account: &Value) -> PathBuf {
        PathBuf::from(account["home"]["canonical_path"].as_str().unwrap())
    }
}

fn codex_line(ctx: &ProcCtx, buffer: &mut Vec<u8>) -> Value {
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            return serde_json::from_slice(&line).unwrap();
        }
        let event = ctx.next_event(true, Duration::from_secs(5)).unwrap();
        let Event::Input(bytes) = event else {
            panic!("Expected an app-server request, received {event:?}");
        };
        buffer.extend(bytes);
    }
}

fn codex_request(ctx: &ProcCtx) -> Value {
    let mut buffer = Vec::new();
    let initialize = codex_line(ctx, &mut buffer);
    assert_eq!(initialize["method"], "initialize");
    assert_eq!(initialize["id"], 0);
    assert_eq!(initialize["params"]["clientInfo"]["name"], "ade");
    ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n")
        .unwrap();
    let initialized = codex_line(ctx, &mut buffer);
    assert_eq!(initialized["method"], "initialized");
    assert!(initialized.get("id").is_none());
    let request = codex_line(ctx, &mut buffer);
    assert_eq!(request["id"], 1);
    assert!(buffer.is_empty());
    request
}

fn codex_reply(ctx: &ProcCtx, result: Value) {
    ctx.write_out(b"{\"method\":\"account/updated\",\"params\":{}}\n")
        .unwrap();
    let _ = ctx.write_out(format!("{}\n", json!({"id":1,"result":result})).as_bytes());
}

fn register_args(client: &str, path: &Path) -> Value {
    json!({"client":client,"path":path,"kind":"subscription"})
}

fn ok(frame: Value) -> Value {
    assert_eq!(frame["ok"], true, "{frame}");
    frame["result"].clone()
}

fn opencode_starts() -> bool {
    ade_core::wire::accounts::AccountClient::OpenCode2
        .definition()
        .launch_available
}

fn refusal(frame: Value, code: &str) -> Value {
    assert_eq!(frame["ok"], false, "{frame}");
    assert_eq!(frame["error"]["code"], code, "{frame}");
    assert_eq!(frame["error"]["admitted"], false, "{frame}");
    frame["error"]["details"].clone()
}

/// Where OpenCode does not start, nothing of it can be set up, and every refusal says why. Where it
/// does, its account is a folder of its own, never the person's, and ADE installs nothing for it.
#[test]
fn opencode_is_set_up_only_where_it_starts_and_leaves_plain_terminal_xdg_alone() {
    let mut fx = Fixture::new();
    let starts = opencode_starts();
    let own = fx.dir("fixture-config/opencode");
    let home = fx.dir("opencode-of-its-own");
    let resolve = json!({"client":"open_code2"});
    for (result, code, reason) in [
        (
            fx.write("account.register", register_args("open_code2", &own)),
            "invalid_argument",
            json!("own_home"),
        ),
        (
            fx.read("account.resolve", resolve.clone()),
            "no_account",
            Value::Null,
        ),
        (
            fx.write("account.install", json!({"client":"open_code2"})),
            "unsupported",
            json!("client"),
        ),
    ] {
        let (code, reason) = if starts {
            (code, reason)
        } else {
            ("unsupported", json!("qualification_pending"))
        };
        assert_eq!(refusal(result, code)["reason"], reason);
    }
    let registered = fx.write("account.register", register_args("open_code2", &home));
    if starts {
        let account = ok(registered)["account"].clone();
        let resolved = ok(fx.read("account.resolve", resolve));
        assert_eq!(resolved["account"]["id"], account["id"]);
    } else {
        let refused = refusal(registered, "unsupported");
        assert_eq!(refused["reason"], "qualification_pending");
    }
    assert!(fx.launches.lock().unwrap().is_empty());
    ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":home},
        "env":[{"name":"XDG_STATE_HOME","value":"/ordinary-shell-state"}]}),
    ));
    let launches = fx.launches.lock().unwrap();
    let env = &launches.last().unwrap().env;
    assert_eq!(
        env.get(OsStr::new("XDG_CONFIG_HOME")),
        Some(fx.home.join("fixture-config").as_os_str())
    );
    assert_eq!(
        env.get(OsStr::new("XDG_STATE_HOME")),
        Some(OsStr::new("/ordinary-shell-state"))
    );
}

/// Event: the person has installed OpenCode, works in it, and opens the accounts. Their own folder is
/// no account of ADE's and is not offered. On macOS and Windows the row stays off, so no form has it.
#[test]
fn an_installed_opencode_is_found_only_where_it_starts() {
    let mut fx = Fixture::new();
    let program = fx._root.path().join("bin/opencode2");
    fs::write(&program, b"").unwrap();
    let own = fx.dir("fixture-config/opencode");
    fs::write(own.join("opencode.json"), "{}").unwrap();
    let detected = ok(fx.read("account.detect", json!({})));
    let row = &detected["clients"][4];
    assert_eq!(row["client"], "open_code2");
    if opencode_starts() {
        assert_eq!(row["installed"], true, "{row}");
        assert_eq!(row["program"], json!(program), "{row}");
        assert!(row["launch_available"].is_null(), "{row}");
    } else {
        assert_eq!(row["installed"], false, "{row}");
        assert!(row["program"].is_null(), "{row}");
        assert_eq!(row["launch_available"], false, "{row}");
    }
    let candidates = detected["candidates"].as_array().unwrap();
    assert!(candidates.iter().all(|row| row["client"] != "open_code2"));
}

#[test]
fn rulesync_can_use_an_xdg_neighbor_but_cannot_use_an_opencode_client_directory() {
    let mut fx = Fixture::new();
    let home = fx.dir(".qwen");
    let sibling = fx.dir("fixture-config/rulesync");
    let rules = fx.dir("fixture-config/rulesync/.rulesync/rules");
    fs::write(
        sibling.join("rulesync.jsonc"),
        r#"{"targets":["qwencode"],"features":["rules"]}"#,
    )
    .unwrap();
    fs::write(rules.join("team.md"), "fixture source").unwrap();
    let mut args = register_args("qwen_code", &home);
    args["projection"] = json!("none");
    let account = ok(fx.write("account.register", args))["account"].clone();
    let id = account_id(&account);
    let options = ok(fx.read("account.generator.get", json!({"account_id":id})));
    assert!(
        options["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .any(|path| Path::new(path) == sibling)
    );
    for relative in [
        "fixture-config/opencode",
        ".local/share/opencode",
        ".cache/opencode",
        ".local/state/opencode",
    ] {
        let directory = fx.dir(relative);
        assert_eq!(
            refusal(
                fx.read(
                    "account.generator.get",
                    json!({"account_id":id,"source":directory})
                ),
                "invalid_argument"
            )["reason"],
            "rulesync_source_inside_account"
        );
    }
}

fn account_id(account: &Value) -> &str {
    account["id"].as_str().unwrap()
}

fn tree_hash(home: &Path) -> [u8; 32] {
    fn add(root: &Path, path: &Path, digest: &mut Sha256) {
        let mut entries = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            digest.update(relative.len().to_le_bytes());
            digest.update(relative);
            if path.is_dir() {
                digest.update([0]);
                add(root, &path, digest);
            } else {
                let contents = fs::read(path).unwrap();
                digest.update([1]);
                digest.update(contents.len().to_le_bytes());
                digest.update(contents);
            }
        }
    }
    let mut digest = Sha256::new();
    add(home, home, &mut digest);
    digest.finalize().into()
}

#[test]
fn detects_only_documented_fixture_homes_and_leaves_their_tree_unchanged() {
    let mut fx = Fixture::new();
    let claude = fx.dir(".claude");
    let codex = fx.dir(".codex");
    let qwen = fx.dir(".qwen");
    let override_home = fx.dir(".qwen-second");
    let agy = fx.dir(".gemini/antigravity-cli");
    fx.dir(".qwen-unlisted");
    fs::write(
        claude.join("CLAUDE.md"),
        "# Local rules\n<!-- Generated by Rulesync -->\nPrivate fixture line",
    )
    .unwrap();
    fs::write(codex.join("auth.json"), "fixture bytes").unwrap();
    fs::write(qwen.join("oauth_creds.json"), "fixture bytes").unwrap();
    fs::write(claude.join(".credentials.json"), "fixture bytes").unwrap();
    fs::write(agy.join("settings.json"), r#"{"useG1Credits":false}"#).unwrap();
    let config = fx.dir("fixture-config/rulesync");
    fs::write(
        config.join("rulesync.jsonc"),
        "{\n  // Apply rules to home directories.\n  \"global\": true, /* Keep the trailing comma. */\n}\n",
    )
    .unwrap();
    let registered = fx.register("claude_code", &claude);
    let (mut version_events, _) = fx.watch(&["accounts"]);
    let before = tree_hash(&fx.home);
    let result = ok(fx.read("account.detect", json!({})));
    assert_eq!(tree_hash(&fx.home), before);
    let clients = result["clients"].as_array().unwrap();
    assert_eq!(clients.len(), 5);
    let expected_versions = [
        ("claude_code", "2.1.340"),
        ("codex", "0.175.0"),
        ("qwen_code", "0.29.7"),
        ("antigravity", "1.5.27"),
    ];
    for (row, (client, version)) in clients.iter().zip(expected_versions) {
        assert_eq!(row["client"], client);
        assert!(row["version"].is_null() || row["version"] == version);
        assert_eq!(row["installed"], true);
        assert!(Path::new(row["program"].as_str().unwrap()).is_absolute());
        assert_eq!(row["multi_account"], client != "antigravity");
    }
    let opencode = &clients[4];
    assert_eq!(opencode["client"], "open_code2");
    let starts = opencode_starts();
    assert_eq!(
        opencode["launch_available"],
        if starts { Value::Null } else { json!(false) }
    );
    assert_eq!(opencode["installed"], false);
    assert_eq!(opencode["multi_account"], true);
    assert_eq!(
        opencode["default_home"],
        json!(config.parent().unwrap().join("opencode"))
    );
    assert!(opencode["program"].is_null() && opencode["version"].is_null());
    assert!(opencode["home_variable"].is_null());
    let variables = json!([
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME"
    ]);
    assert_eq!(
        opencode["home_variables"],
        if starts { Value::Null } else { variables }
    );
    let mut updates = std::collections::BTreeMap::new();
    for _ in expected_versions {
        let event = fx.core.read(&mut *version_events);
        assert_eq!(event["name"], "account.client_version.updated");
        let data = &event["data"];
        let client = data["client"].as_str().unwrap();
        let row = clients.iter().find(|row| row["client"] == client).unwrap();
        assert_eq!(data["program"], row["program"]);
        assert!(
            updates
                .insert(client.to_owned(), data["version"].clone())
                .is_none()
        );
    }
    let cached = ok(fx.read("account.detect", json!({})));
    for (row, (client, version)) in cached["clients"]
        .as_array()
        .unwrap()
        .iter()
        .zip(expected_versions)
    {
        assert_eq!(row["client"], client);
        assert_eq!(row["version"], version);
        assert_eq!(updates[client], version);
    }
    assert!(clients[3]["home_variable"].is_null());
    let candidates = result["candidates"].as_array().unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|c| c["path"].clone())
            .collect::<Vec<_>>(),
        [claude, codex, qwen, override_home, agy].map(|path| json!(path))
    );
    assert_eq!(candidates[0]["account_id"], registered["id"]);
    assert_eq!(candidates[3]["found_by"], "environment");
    assert_eq!(
        candidates[0]["generator"]["evidence"],
        json!([
            "CLAUDE.md: <!-- Generated by Rulesync -->",
            "Rulesync configuration: global = true"
        ])
    );
    assert!(
        candidates
            .iter()
            .all(|row| row["exists"] == true && row.get("sign_in").is_none())
    );
    assert!(!result.to_string().contains("Private fixture line"));
}

/// The marker lines say more than a hint of fence lines alone (the case above); any other sign of
/// the detector says more than they do.
#[test]
fn a_hooks_lock_beside_the_fence_line_keeps_the_signs_of_the_detector() {
    let mut fx = Fixture::new();
    let claude = fx.dir(".claude");
    for (name, text) in [
        ("CLAUDE.md", "<!-- Generated by Rulesync -->\n"),
        ("settings.json", "{}"),
        (".rulesync-hooks-lock.json", "{}"),
    ] {
        fs::write(claude.join(name), text).unwrap();
    }
    let config = fx.dir("fixture-config/rulesync");
    fs::write(config.join("rulesync.jsonc"), r#"{"global": true}"#).unwrap();
    let result = ok(fx.read("account.detect", json!({})));
    let candidates = result["candidates"].as_array().unwrap();
    let found = candidates
        .iter()
        .find(|row| row["path"] == json!(claude))
        .unwrap();
    assert_eq!(
        found["generator"],
        json!({
            "name": "rulesync",
            "evidence": [
                "CLAUDE.md holds the Rulesync fence line",
                ".rulesync-hooks-lock.json beside settings.json"
            ]
        })
    );
}

#[test]
fn registration_checks_paths_uniqueness_and_antigravity_home() {
    let mut fx = Fixture::new();
    let claude = fx.dir(".claude");
    let other = fx.dir("more");
    let default_agy = fx.dir(".gemini/antigravity-cli");
    let file = fx.home.join("file");
    fs::write(&file, b"fixture").unwrap();

    refusal(
        fx.write(
            "account.register",
            register_args("claude_code", Path::new("relative")),
        ),
        "invalid_argument",
    );
    refusal(
        fx.write(
            "account.register",
            register_args("claude_code", &fx.home.join("missing")),
        ),
        "path_not_found",
    );
    refusal(
        fx.write("account.register", register_args("claude_code", &file)),
        "home_not_a_directory",
    );
    let first = fx.register("claude_code", &claude);
    assert_eq!(first["label"], "claude 1");
    assert_eq!(first["home"]["location"], "client_default");
    assert_eq!(first["home"]["origin"], "adopted");
    assert_eq!(first["is_default"], true);
    assert_eq!(first["sign_in"]["state"], "unknown");
    assert_eq!(first["overage"], "unknown");
    assert_eq!(first["projection"], "none");
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("claude_code", &claude)),
            "already_exists"
        )["id"],
        first["id"]
    );
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("codex", &claude)),
            "home_taken"
        )["account_id"],
        first["id"]
    );
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("antigravity", &other)),
            "invalid_argument"
        )["reason"],
        "home_fixed"
    );
    let agy = fx.register("antigravity", &default_agy);
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("antigravity", &other)),
            "single_account_client"
        )["account_id"],
        agy["id"]
    );
    let listed = ok(fx.read("account.list", json!({"client":"claude_code"})));
    assert_eq!(listed["accounts"], json!([first]));
}

#[test]
fn projection_handover_and_metering_are_explicit() {
    let mut fx = Fixture::new();
    let folder = fx.dir("adopted");
    let before = tree_hash(&folder);
    let mut args = register_args("codex", &folder);
    args["projection"] = json!("ade");
    let denied = refusal(
        fx.write("account.register", args.clone()),
        "projection_needs_confirm",
    );
    assert_eq!(denied["path"], json!(folder));
    args["confirm_sole_writer"] = json!(true);
    args["overage"] = json!("none");
    let registered = ok(fx.write("account.register", args));
    let id = account_id(&registered["account"]);
    let account: Account = serde_json::from_value(registered["account"].clone()).unwrap();
    assert!(!account.is_metered());
    assert_eq!(
        account.home.location,
        ade_core::wire::accounts::HomeLocation::Elsewhere
    );
    let db = fx.db();
    let confirmation = || {
        db.query_row(
            "SELECT sole_writer_confirmed_at FROM accounts WHERE id = ?1",
            [id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
    };
    assert!(confirmation().is_some());
    let external = ok(fx.read(
        "account.update",
        json!({"account_id":id,"label":"Fixture renamed","projection":"external","kind":"api_key"}),
    ));
    assert_eq!(external["account"]["label"], "Fixture renamed");
    assert!(confirmation().is_none());
    assert!(
        serde_json::from_value::<Account>(external["account"].clone())
            .unwrap()
            .is_metered()
    );
    let denied = refusal(
        fx.read(
            "account.update",
            json!({"account_id":id,"projection":"ade","confirm_sole_writer":false}),
        ),
        "projection_needs_confirm",
    );
    assert_eq!(denied["account_id"], id);
    let confirmed = ok(fx.read(
        "account.update",
        json!({"account_id":id,"projection":"ade","confirm_sole_writer":true,"overage":"possible"}),
    ));
    assert_eq!(confirmed["account"]["projection"], "ade");
    assert!(confirmation().is_some());
    assert_eq!(tree_hash(&folder), before);
}

#[test]
fn create_and_default_changes_publish_committed_accounts() {
    let mut fx = Fixture::new();
    let (mut watch, snapshot) = fx.watch(&["accounts"]);
    assert_eq!(snapshot["snapshot"]["accounts"], json!([]));
    assert_eq!(
        refusal(
            fx.write(
                "account.create",
                json!({"client":"antigravity","label":"Fixed","kind":"subscription"})
            ),
            "invalid_argument"
        )["reason"],
        "home_fixed"
    );
    let first = ok(fx.write(
        "account.create",
        json!({"client":"codex","label":"First","kind":"subscription"}),
    ))["account"]
        .clone();
    let id = account_id(&first);
    assert_eq!(first["is_default"], true);
    assert_eq!(first["projection"], "ade");
    assert_eq!(first["home"]["origin"], "created");
    assert_eq!(first["home"]["location"], "ade");
    let path = fx.data.join("accounts").join("codex").join(id);
    assert_eq!(first["home"]["path"], json!(path));
    // The home holds only the two links to the shared Codex store (accounts.md 2.4).
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect::<Vec<_>>(),
        ["archived_sessions", "sessions"]
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.file_type().unwrap().is_symlink())
    );
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.added");
    let checked = fx.core.read(&mut *watch);
    assert_eq!(checked["name"], "account.updated");
    assert_eq!(checked["data"]["account"]["id"], id);
    assert!(checked["data"]["account"]["sign_in"]["checked_at"].is_string());
    let second = ok(fx.write(
        "account.create",
        json!({"client":"codex","label":"Second","kind":"subscription"}),
    ))["account"]
        .clone();
    let second_id = account_id(&second);
    assert_eq!(second["is_default"], false);
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.added");
    let checked = fx.core.read(&mut *watch);
    assert_eq!(checked["name"], "account.updated");
    assert_eq!(checked["data"]["account"]["id"], second_id);
    assert!(checked["data"]["account"]["sign_in"]["checked_at"].is_string());
    let result = ok(fx.read("account.set_default", json!({"account_id":second_id})));
    assert_eq!(result["previous_default_id"], id);
    assert_eq!(result["account"]["is_default"], true);
    let unset = fx.core.read(&mut *watch);
    let set = fx.core.read(&mut *watch);
    assert_eq!(unset["name"], "account.updated");
    assert_eq!(unset["data"]["account"]["id"], id);
    assert_eq!(unset["data"]["account"]["is_default"], false);
    assert_eq!(set["data"]["account"], result["account"]);
    refusal(
        fx.read("account.set_default", json!({"account_id":Uuid::now_v7()})),
        "not_found",
    );
    refusal(
        fx.read(
            "account.update",
            json!({"account_id":Uuid::now_v7(),"label":"Missing"}),
        ),
        "not_found",
    );
}

#[test]
fn receipts_restore_the_same_id_and_removing_a_default_leaves_none() {
    let mut fx = Fixture::new();
    let first_path = fx.dir(".codex");
    let second_path = fx.dir("codex-second");
    fs::write(first_path.join("history.fixture"), b"history").unwrap();
    let digest = tree_hash(&first_path);
    let op = Uuid::now_v7();
    let args = register_args("codex", &first_path);
    let first = ok(fx.write_id("account.register", args.clone(), op));
    assert_eq!(ok(fx.write_id("account.register", args, op)), first);
    refusal(
        fx.write_id("account.register", register_args("codex", &second_path), op),
        "op_id_conflict",
    );
    let second = fx.register("codex", &second_path);
    let id = account_id(&first["account"]);
    let remove = Uuid::now_v7();
    let removed = ok(fx.write_id("account.remove", json!({"account_id":id}), remove));
    assert_eq!(removed["account_id"], id);
    assert_eq!(
        ok(fx.write_id("account.remove", json!({"account_id":id}), remove)),
        removed
    );
    refusal(
        fx.write("account.remove", json!({"account_id":id})),
        "not_found",
    );
    let no_default = refusal(
        fx.read("account.resolve", json!({"client":"codex"})),
        "no_account",
    );
    assert_eq!(no_default["client"], "codex");
    let restored = ok(fx.write("account.register", register_args("codex", &first_path)));
    assert_eq!(restored["outcome"], "restored");
    assert_eq!(restored["account"]["id"], id);
    assert_eq!(restored["account"]["is_default"], false);
    assert_eq!(tree_hash(&first_path), digest);
    let mut args = register_args("claude_code", &fx.dir("claude-other"));
    args["make_default"] = json!(true);
    assert_eq!(
        ok(fx.write("account.register", args))["account"]["is_default"],
        true
    );
    assert_ne!(second["id"], restored["account"]["id"]);
}

/// ADE-631: a client with accounts and no default is told from one that has none. Otherwise the
/// window sends the person to add an account that is there.
#[test]
fn a_client_without_a_default_says_whether_it_has_accounts() {
    let mut fx = Fixture::new();
    let args = json!({"client":"codex"});
    let other = fx.dir("claude-other");
    fx.register("claude_code", &other);
    let none = refusal(fx.read("account.resolve", args.clone()), "no_account");
    assert_eq!(none, json!({"client":"codex"}));

    let first_path = fx.dir(".codex");
    let second_path = fx.dir("codex-second");
    let first = fx.register("codex", &first_path);
    let second = fx.register("codex", &second_path);
    ok(fx.write("account.remove", json!({"account_id":first["id"]})));
    let unset = refusal(fx.read("account.resolve", args.clone()), "no_account");
    assert_eq!(unset, json!({"client":"codex","reason":"no_default"}));

    ok(fx.write("account.remove", json!({"account_id":second["id"]})));
    let gone = refusal(fx.read("account.resolve", args), "no_account");
    assert_eq!(gone, none);
}

struct SelectionFixture {
    fx: Fixture,
    default: Value,
    project: Value,
    role: Value,
    explicit: Value,
    other_client: Value,
    project_id: String,
    role_id: String,
    role_path: PathBuf,
}

fn selection_fixture() -> SelectionFixture {
    let mut fx = Fixture::without_program("agy");
    let default_path = fx.dir(".claude");
    let project_path = fx.dir("project-claude");
    let role_path = fx.dir("role-claude");
    let explicit_path = fx.dir("explicit-claude");
    let default = fx.register("claude_code", &default_path);
    let project = fx.register("claude_code", &project_path);
    let role = fx.register("claude_code", &role_path);
    let explicit = fx.register("claude_code", &explicit_path);
    let other_client = fx.register("codex", &fx.dir(".codex"));
    let db = fx.db();
    let (project_id, role_id) = project_and_role(&db);
    db.execute(
        "INSERT INTO project_accounts (project_id, account_id, position, spend_cap) VALUES (?1, ?2, 0, NULL)",
        params![project_id, account_id(&other_client)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts (project_id, account_id, position, spend_cap) VALUES (?1, ?2, 1, NULL)",
        params![project_id, account_id(&project)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts (project_id, account_id, position, spend_cap) VALUES (?1, ?2, 2, NULL)",
        params![project_id, account_id(&role)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_accounts (role_id, client, account_id) VALUES (?1, 'claude_code', ?2)",
        params![role_id, account_id(&role)],
    )
    .unwrap();
    SelectionFixture {
        fx,
        default,
        project,
        role,
        explicit,
        other_client,
        project_id,
        role_id,
        role_path,
    }
}

fn assert_account_rule(fx: &mut Fixture, args: Value, account: &Value, source: &str) {
    let resolved = ok(fx.read("account.resolve", args));
    assert_eq!(resolved["binding"]["resolved_by"], source);
    assert_eq!(resolved["binding"]["account_id"], account["id"]);
    assert_eq!(resolved["account"], *account);
}

#[test]
fn resolution_explicit_beats_role_and_project() {
    let mut f = selection_fixture();
    assert_account_rule(
        &mut f.fx,
        json!({
            "client":"claude_code","project_id":f.project_id,"role_id":f.role_id,"account_id":f.explicit["id"],
        }),
        &f.explicit,
        "explicit",
    );
}

#[test]
fn resolution_role_beats_project() {
    let mut f = selection_fixture();
    assert_account_rule(
        &mut f.fx,
        json!({
            "client":"claude_code","project_id":f.project_id,"role_id":f.role_id,
        }),
        &f.role,
        "role",
    );
}

#[test]
fn resolution_project_beats_default_and_skips_other_clients() {
    let mut f = selection_fixture();
    assert_account_rule(
        &mut f.fx,
        json!({
            "client":"claude_code","project_id":f.project_id,
        }),
        &f.project,
        "project",
    );
}

#[test]
fn resolution_can_use_the_client_default() {
    let mut f = selection_fixture();
    assert_account_rule(
        &mut f.fx,
        json!({"client":"claude_code"}),
        &f.default,
        "client_default",
    );
}

#[test]
fn resolution_never_falls_through_to_the_next_rule_for_an_unusable_account() {
    let SelectionFixture {
        mut fx,
        role,
        role_path,
        project_id,
        role_id,
        other_client,
        ..
    } = selection_fixture();
    let db = fx.db();
    refusal(
        fx.read(
            "account.resolve",
            json!({"client":"claude_code","account_id":Uuid::now_v7()}),
        ),
        "not_found",
    );
    refusal(
        fx.read(
            "account.resolve",
            json!({"client":"claude_code","account_id":other_client["id"]}),
        ),
        "invalid_argument",
    );
    let original_file_id = fx.core.client.paths.file_id(&role_path).unwrap();
    let parked_home = role_path.with_file_name(format!("role-home-{}", Uuid::now_v7()));
    fs::rename(&role_path, &parked_home).unwrap();
    assert!(!role_path.try_exists().unwrap());
    let selected = json!({"client":"claude_code","project_id":project_id,"role_id":role_id});
    assert_eq!(
        refusal(
            fx.read("account.resolve", selected.clone()),
            "account_unusable"
        ),
        json!({"account_id":role["id"],"reason":"home_missing"})
    );
    fs::write(&role_path, b"not a directory").unwrap();
    assert_eq!(
        refusal(
            fx.read("account.resolve", selected.clone()),
            "account_unusable"
        )["reason"],
        "home_missing"
    );
    let accounts = ok(fx.read("account.list", json!({})));
    assert_eq!(
        accounts["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == role["id"])
            .unwrap()["home"]["state"],
        "not_a_directory"
    );
    fs::remove_file(&role_path).unwrap();
    fs::rename(&parked_home, &role_path).unwrap();
    assert_eq!(
        fx.core.client.paths.file_id(&role_path).unwrap(),
        original_file_id
    );
    for state in ["signed_out", "expired"] {
        db.execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2",
            params![state, account_id(&role)],
        )
        .unwrap();
        assert_eq!(
            refusal(
                fx.read("account.resolve", selected.clone()),
                "account_unusable"
            )["reason"],
            state
        );
    }
    let agy_path = fx.dir(".gemini/antigravity-cli");
    let agy = fx.register("antigravity", &agy_path);
    assert_eq!(
        refusal(
            fx.read("account.resolve", json!({"client":"antigravity"})),
            "account_unusable"
        ),
        json!({"account_id":agy["id"],"reason":"client_not_installed"})
    );
}

#[test]
fn removal_rejects_a_live_binding_and_clears_project_and_role_preferences() {
    let mut fx = Fixture::new();
    let path = fx.dir("removable");
    let account = fx.register("claude_code", &path);
    let id = account_id(&account);
    let db = fx.db();
    let (project, role) = project_and_role(&db);
    let terminal = Uuid::now_v7().to_string();
    db.execute("INSERT INTO terminals         (id, project_id, cwd, cwd_canonical, shell_program, shell_args, env_names, cols, rows, state, generation, position, created_at, updated_at)         VALUES (?1, ?2, '/fixture', '/fixture', '/fixture/shell', '[]', '[]', 80, 24, 'running', 1, 0, 1, 1)",params![terminal, project]).unwrap();
    db.execute(
        "INSERT INTO terminal_accounts VALUES (?1, 'claude_code', ?2, 'client_default')",
        params![terminal, id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts (project_id, account_id, position, spend_cap) VALUES (?1, ?2, 0, NULL)",
        params![project, id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_accounts (role_id, client, account_id) VALUES (?1, 'claude_code', ?2)",
        params![role, id],
    )
    .unwrap();
    assert_eq!(
        refusal(
            fx.write("account.remove", json!({"account_id":id})),
            "conflict"
        ),
        json!({"state":"in_use","terminal_ids":[terminal]})
    );
    db.execute(
        "UPDATE terminals SET state = 'exited' WHERE id = ?1",
        [&terminal],
    )
    .unwrap();
    let (mut watch, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.remove", json!({"account_id":id})));
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.removed");
    let event = fx.core.read(&mut *watch);
    assert_eq!(event["name"], "account.project.updated");
    assert_eq!(
        event["data"]["settings"],
        json!({"project_id":project,"auto_move":true,"allowed":[]})
    );
    let count: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM project_accounts), (SELECT count(*) FROM role_accounts)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, (0, 0));
    assert!(path.is_dir());
}

#[test]
fn accounts_feature_gates_requests_topics_and_receipts() {
    let mut fx = Fixture::new();
    let mut plain = fx.core.connect();
    assert_eq!(fx.core.greet(&mut *plain)["features"], json!([]));
    refusal(
        fx.core.request(&mut *plain, 2, "account.list", json!({})),
        "unknown_op",
    );
    let refused = refusal(
        fx.core.request(
            &mut *plain,
            3,
            "events.subscribe",
            json!({"topics":["accounts"]}),
        ),
        "invalid_argument",
    );
    assert_eq!(refused["pointer"], "/args/topics/0");
    let subscription = ok(fx.core.request(
        &mut *plain,
        4,
        "events.subscribe",
        json!({"topics":["operations"],"snapshot":true}),
    ));
    assert_eq!(subscription["snapshot"]["operations"], json!([]));
    let op_id = Uuid::now_v7();
    let path = fx.dir(".claude");
    let registered = ok(fx.write_id(
        "account.register",
        register_args("claude_code", &path),
        op_id,
    ));
    assert_eq!(
        ok(fx.read("operation.get", json!({"op_id":op_id})))["operation"]["result"],
        registered
    );
    refusal(
        fx.core
            .request(&mut *plain, 5, "operation.get", json!({"op_id":op_id})),
        "not_found",
    );
}

fn project_and_role(db: &Connection) -> (String, String) {
    let project = Uuid::now_v7().to_string();
    let role = Uuid::now_v7().to_string();
    db.execute("INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id, state, added_at, updated_at)         VALUES (?1, 'fixture', 'Fixture', '/fixture', '/fixture', '1:1', '/fixture/.git', '1:2', 'ok', 1, 1)", [&project]).unwrap();
    db.execute("INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)         VALUES (?1, ?2, 'fixture', 'Fixture', 'claude_code', 'never_started', 1, 1)",params![role,project]).unwrap();
    (project, role)
}

struct StatuslineSession {
    terminal: String,
    start: Value,
    payload: Value,
}

impl StatuslineSession {
    fn new(fx: &mut Fixture, cwd: &Path, home: &Path, id: &str, role: &str) -> Self {
        let tab = ok(fx.write("terminal.create", json!({"cwd":{"kind":"path","path":cwd}})));
        let terminal = tab["terminal"]["id"].as_str().unwrap();
        let db = fx.db();
        let launch_account = LaunchAccount {
            account_id: id.into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: fx.home.join("bin/claude"),
            home: Some(home.to_path_buf()),
            client_version: Some("2.1.341".into()),
        };
        let plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: terminal,
                generation: 1,
                role_id: role,
                cwd,
                owner_home: &fx.home,
                account: &launch_account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Fixture",
                forwarder: Path::new(env!("CARGO_BIN_EXE_ade-core")),
                generation_dir: &cwd.join("generation"),
            },
            Environment::new(),
            1,
        )
        .unwrap();
        let mut launch = plan.recorded;
        launch["adapter"] = serde_json::to_value(&plan.generation).unwrap();
        db.execute(
            "UPDATE terminals SET role_id = ?1 WHERE id = ?2",
            params![role, terminal],
        )
        .unwrap();
        db.execute(
            "UPDATE generations SET launch = ?2 WHERE terminal_id = ?1 AND n = 1",
            params![terminal, launch.to_string()],
        )
        .unwrap();
        let recorded: Value =
            serde_json::from_str(include_str!("../fixtures/claude/recorded.json")).unwrap();
        let mut start = recorded["SessionStart"].clone();
        start["session_id"] = json!(plan.generation.binding.session.id);
        let mut payload = recorded["statusline"].clone();
        payload["session_id"] = start["session_id"].clone();
        Self {
            terminal: terminal.into(),
            start,
            payload,
        }
    }

    fn confirm(&self, fx: &Fixture, adapter: &mut dyn IpcStream) {
        self.send(
            fx,
            adapter,
            "claude_hook",
            Some("SessionStart"),
            &self.start,
        );
    }

    fn report(&self, fx: &Fixture, adapter: &mut dyn IpcStream) {
        self.send(fx, adapter, "claude_statusline", None, &self.payload);
    }

    fn send(
        &self,
        fx: &Fixture,
        adapter: &mut dyn IpcStream,
        source: &str,
        event: Option<&str>,
        payload: &Value,
    ) {
        fx.core.write(
            adapter,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":self.terminal,"generation":1,"source":source,"event":event,
                "payload":payload,"truncated":false,"payload_bytes":payload.to_string().len(),
            }}),
        );
    }
}

fn connect_statusline(fx: &Fixture) -> Box<dyn IpcStream> {
    let mut adapter = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    fx.core.write(&mut *adapter, &greeting);
    assert_eq!(
        fx.core.read(&mut *adapter)["features"],
        json!(["agents", "accounts"])
    );
    adapter
}

fn statusline_reading(fx: &Fixture, adapter: &mut dyn IpcStream, id: &str) -> Value {
    ok(fx.core.request(
        adapter,
        11,
        "account.read_limits",
        json!({"account_id": id}),
    ))["reading"]
        .clone()
}

fn statusline_event(fx: &Fixture, events: &mut dyn IpcStream, id: &str) -> Value {
    let event = fx.core.read(events);
    assert_eq!(event["name"], "account.updated");
    assert_eq!(event["data"]["account"]["id"], id);
    event["data"]["account"].clone()
}

#[test]
fn admitted_claude_statuslines_publish_account_verdicts() {
    let mut fx = Fixture::new();
    let cwd = fx.dir("statusline-work");
    let home = fx.dir("statusline-account");
    let registered = fx.register("claude_code", &home);
    let id = account_id(&registered);
    let (_, role) = project_and_role(&fx.db());
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, id, &role);
    let mut adapter = connect_statusline(&fx);
    session.confirm(&fx, &mut *adapter);
    let (mut events, _) = fx.watch(&["accounts"]);

    session.report(&fx, &mut *adapter);
    assert_eq!(statusline_reading(&fx, &mut *adapter, id), Value::Null);

    // The stock recording precedes the first API response. These quota rows
    // follow the documented status-line shape and use synthetic values.
    let cases = [
        (
            "threshold",
            json!({"five_hour":{"used_percentage":90,"resets_at":4102444800_i64}}),
            "room",
        ),
        (
            "over threshold",
            json!({"five_hour":{"used_percentage":20},"seven_day":{"used_percentage":91}}),
            "full",
        ),
        (
            "reached and partial",
            json!({"five_hour":{"used_percentage":100},"seven_day":{}}),
            "full",
        ),
        (
            "missing percent",
            json!({"five_hour":{"used_percentage":20},"seven_day":{}}),
            "unknown",
        ),
        (
            "unreadable sibling",
            json!({"five_hour":{"used_percentage":20},"seven_day":"invalid"}),
            "unknown",
        ),
        (
            "past reset",
            json!({"five_hour":{"used_percentage":20,"resets_at":1}}),
            "unknown",
        ),
        (
            "bad reset",
            json!({"five_hour":{"used_percentage":20,"resets_at":"invalid"}}),
            "unknown",
        ),
    ];
    let mut duration = 20;
    let actual = cases.each_ref().map(|(case, windows, _)| {
        if *case == "missing percent" {
            // Each parser shape is independent of the preceding full window.
            fx.db()
                .execute("DELETE FROM account_readings WHERE account_id = ?1", [id])
                .unwrap();
        }
        session.payload["cost"]["total_api_duration_ms"] = json!(duration);
        duration += 1;
        session.payload["rate_limits"] = windows.clone();
        session.report(&fx, &mut *adapter);
        (
            *case,
            statusline_event(&fx, &mut *events, id)["limits"]["verdict"].clone(),
        )
    });
    let expected = cases
        .each_ref()
        .map(|(case, _, verdict)| (*case, json!(verdict)));

    session.payload["cost"]["total_api_duration_ms"] = json!(duration);
    session.payload["rate_limits"] = json!({
        "spend_limit":{"used_percentage":105.5,"resets_at":4102444800_i64,"used_usd":12}
    });
    session.report(&fx, &mut *adapter);
    let capped = statusline_event(&fx, &mut *events, id)["limits"].clone();
    let expected_gateway = json!([{
        "name":"spend_limit","used_percent":100,"resets_at":"2100-01-01T00:00:00.000Z",
        "window_minutes":null,"reached":true
    }]);
    assert_eq!((actual, &capped["windows"]), (expected, &expected_gateway));
    assert_eq!(capped["source"], "claude_statusline");
    assert_eq!(capped["verdict"], "full");

    session.payload["session_id"] = json!(Uuid::now_v7());
    session.payload["prompt_id"] = json!("foreign-prompt");
    session.payload["rate_limits"]["spend_limit"]["used_percentage"] = json!(12);
    session.report(&fx, &mut *adapter);
    assert_eq!(statusline_reading(&fx, &mut *adapter, id), capped);
}

#[test]
fn idle_claude_statuslines_leave_readings_from_both_sessions_intact() {
    let mut fx = Fixture::new();
    let home = fx.dir("shared-claude-account");
    let cwd = fx.dir("shared-claude-work");
    let registered = fx.register("claude_code", &home);
    let id = account_id(&registered);
    let db = fx.db();
    let (project, first_role) = project_and_role(&db);
    let second_role = Uuid::now_v7().to_string();
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
         VALUES (?1, ?2, 'second', 'Second', 'claude_code', 'never_started', 1, 1)",
        params![second_role, project],
    )
    .unwrap();
    let mut first = StatuslineSession::new(&mut fx, &cwd, &home, id, &first_role);
    let mut second = StatuslineSession::new(&mut fx, &cwd, &home, id, &second_role);
    let mut adapter = connect_statusline(&fx);
    first.confirm(&fx, &mut *adapter);
    second.confirm(&fx, &mut *adapter);
    let (mut events, _) = fx.watch(&["accounts"]);

    first.payload["rate_limits"] = json!({"five_hour":{"used_percentage":30}});
    first.report(&fx, &mut *adapter);
    let original = statusline_event(&fx, &mut *events, id);
    assert_eq!(original["limits"]["verdict"], "room");

    first.payload["rate_limits"]["five_hour"]["used_percentage"] = json!(45);
    first.report(&fx, &mut *adapter);
    let after_first_idle = statusline_reading(&fx, &mut *adapter, id);

    // Use a fresh subscription so an unexpected earlier update cannot
    // masquerade as the update from the second session.
    let (mut events, _) = fx.watch(&["accounts"]);
    second.payload["rate_limits"] = json!({"five_hour":{"used_percentage":95}});
    second.report(&fx, &mut *adapter);
    let newer = statusline_event(&fx, &mut *events, id);
    assert_eq!(newer["limits"]["verdict"], "full");

    first.report(&fx, &mut *adapter);
    let after_second_idle = statusline_reading(&fx, &mut *adapter, id);
    assert_eq!(
        (after_first_idle, after_second_idle),
        (original["limits"].clone(), newer["limits"].clone()),
        "idle reports must preserve the reading, including read_at, for either session"
    );
    let account = ok(fx.core.request(
        &mut *events,
        2,
        "account.list",
        json!({"client":"claude_code"}),
    ));
    assert_eq!(account["accounts"], json!([newer]));
}

#[test]
fn claude_statuslines_require_session_confirmation() {
    let mut fx = Fixture::new();
    let cwd = fx.dir("pending-claude-work");
    let home = fx.dir("pending-claude-account");
    let registered = fx.register("claude_code", &home);
    let id = account_id(&registered);
    let (_, role) = project_and_role(&fx.db());
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, id, &role);
    let mut adapter = connect_statusline(&fx);
    let (mut events, _) = fx.watch(&["accounts"]);

    session.payload["rate_limits"] = json!({"five_hour":{"used_percentage":95}});
    session.report(&fx, &mut *adapter);
    assert_eq!(statusline_reading(&fx, &mut *adapter, id), Value::Null);

    session.confirm(&fx, &mut *adapter);
    session.payload["prompt_id"] = json!("next-prompt");
    session.report(&fx, &mut *adapter);
    assert_eq!(
        statusline_event(&fx, &mut *events, id)["limits"]["verdict"],
        "full"
    );
}

#[test]
fn claude_statuslines_without_rate_limits_preserve_the_reading() {
    let mut fx = Fixture::new();
    let cwd = fx.dir("claude-no-rate-limits-work");
    let home = fx.dir("claude-no-rate-limits-account");
    let registered = fx.register("claude_code", &home);
    let id = account_id(&registered);
    let (_, role) = project_and_role(&fx.db());
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, id, &role);
    let mut adapter = connect_statusline(&fx);
    let (mut events, _) = fx.watch(&["accounts"]);

    session.confirm(&fx, &mut *adapter);
    session.payload["rate_limits"] = json!({"five_hour":{"used_percentage":30}});
    session.report(&fx, &mut *adapter);
    let account = statusline_event(&fx, &mut *events, id);
    session.payload["prompt_id"] = json!("next-prompt");
    session
        .payload
        .as_object_mut()
        .unwrap()
        .remove("rate_limits");
    session.report(&fx, &mut *adapter);
    let absent = statusline_reading(&fx, &mut *adapter, id);
    session.payload["cost"]["total_api_duration_ms"] = json!(42);
    session.payload["rate_limits"] = json!({});
    session.report(&fx, &mut *adapter);
    let empty = statusline_reading(&fx, &mut *adapter, id);
    assert_eq!(
        (absent, empty),
        (account["limits"].clone(), account["limits"].clone())
    );
    let list = ok(fx.core.request(
        &mut *events,
        2,
        "account.list",
        json!({"client":"claude_code"}),
    ));
    assert_eq!(list["accounts"], json!([account]));
}

#[test]
fn move_reading_can_age_out_before_the_window_resets() {
    let reading: AccountLimitReading = serde_json::from_value(json!({
        "source":"claude_statusline","read_at":"2027-01-15T08:00:00.000Z","verdict":"room",
        "windows":[{"name":"five_hour","used_percent":20,"resets_at":"2027-01-15T08:10:00.000Z",
            "window_minutes":null,"reached":false}]
    }))
    .unwrap();
    let at = chrono::DateTime::parse_from_rfc3339(&reading.read_at)
        .unwrap()
        .timestamp_millis();
    let fresh_ms = 300_000;
    assert_eq!(
        reading.verdict_at(at + fresh_ms, Some(fresh_ms)),
        LimitVerdict::Room
    );
    assert_eq!(
        reading.verdict_at(at + fresh_ms + 1, None),
        LimitVerdict::Room
    );
    assert_eq!(
        reading.verdict_at(at + fresh_ms + 1, Some(fresh_ms)),
        LimitVerdict::Unknown
    );
}

#[test]
fn claude_sign_in_and_bound_shell_use_the_selected_home() {
    let mut fx = Fixture::start("", true);
    let default = fx.dir(".claude");
    let selected = fx.dir("selected-claude");
    let canonical = fx.core.client.paths.canonicalize(&selected).unwrap();
    let other = fx.register("claude_code", &default);
    let account = fx.register("claude_code", &selected);
    let id = account_id(&account);
    let rows = ok(fx.read("account.list", json!({"client":"claude_code"})));
    assert_eq!(rows["accounts"][0]["sign_in"]["state"], "signed_in");
    assert_eq!(rows["accounts"][1]["sign_in"]["state"], "signed_out");
    let binding = json!({"client":"claude_code","account_id":id,"resolved_by":"explicit"});
    let cwd = json!({"kind":"path","path":selected});
    refusal(
        fx.write("terminal.create", json!({"cwd":cwd, "accounts":[binding]})),
        "account_unusable",
    );

    let mut setup = register_args("claude_code", &fx.dir("console"));
    setup["kind"] = json!("api_key");
    let api_key = ok(fx.write("account.register", setup))["account"].clone();
    assert_eq!(
        refusal(
            fx.write("account.sign_in", json!({"account_id":api_key["id"]})),
            "invalid_argument"
        )["reason"],
        "owner_setup"
    );
    assert!(fx.launches.lock().unwrap().is_empty());

    let (mut events, _) = fx.watch(&["accounts"]);
    let op_id = Uuid::now_v7();
    let login_args = json!({"account_id":id});
    let login = ok(fx.write_id("account.sign_in", login_args.clone(), op_id));
    assert_eq!(
        ok(fx.write_id("account.sign_in", login_args.clone(), op_id)),
        login
    );
    assert_eq!(
        fx.core.read(&mut *events)["data"]["account"]["sign_in"]["state"],
        "signed_in"
    );
    let status = ok(fx.read("account.check_sign_in", login_args));
    assert_eq!(status["account"]["sign_in"]["state"], "signed_in");
    assert_eq!(status["account"]["sign_in"]["method"], "claude.ai");
    assert!(status["account"]["sign_in"]["identity"].is_null());
    assert!(!status.to_string().contains("discard-this-field"));

    let create_id = Uuid::now_v7();
    let tab = ok(fx.write_id(
        "terminal.create",
        json!({
            "cwd":cwd,
            "accounts":[binding],
            "env":[{"name":"ADE56_FIXTURE","value":"caller-value"}],
        }),
        create_id,
    ))["terminal"]
        .clone();
    assert_eq!(tab["accounts"], json!([binding]));
    {
        let launches = fx.launches.lock().unwrap();
        assert_eq!(launches.len(), 2);
        assert_eq!(launches[0].program.file_name(), Some(OsStr::new("claude")));
        assert_eq!(launches[0].args, ["auth", "login"]);
        assert_eq!(launches[0].cwd, canonical.as_path());
        for launch in launches.iter() {
            assert_eq!(
                launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
                Some(canonical.as_path().as_os_str())
            );
            for variable in CLAUDE_OVERRIDES {
                assert!(launch.env.get(OsStr::new(variable)).is_none(), "{variable}");
            }
        }
        assert_eq!(
            launches[1].env.get(OsStr::new("ADE56_FIXTURE")),
            Some(OsStr::new("caller-value"))
        );
    }
    assert_eq!(
        refusal(
            fx.write(
                "terminal.create",
                json!({
                    "cwd":cwd,"env":[{"name":"claude_config_dir","value":"different"}]
                })
            ),
            "invalid_argument"
        )["reason"],
        "account_variable"
    );

    fx.finish_shell(&tab);
    let replacement =
        json!({"client":"claude_code","account_id":other["id"],"resolved_by":"explicit"});
    let respawn = ok(fx.write(
        "terminal.respawn",
        json!({
            "terminal_id":tab["id"],"expect_generation":1,"accounts":[replacement]
        }),
    ));
    assert_eq!(respawn["terminal"]["generation"], 2);
    assert_eq!(respawn["terminal"]["accounts"], json!([replacement]));
    assert!(
        fx.launches
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .env
            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
            .is_none()
    );

    let mut plain = fx.core.connect();
    fx.core.greet(&mut *plain);
    let receipt = ok(fx
        .core
        .request(&mut *plain, 14, "operation.get", json!({"op_id":create_id})));
    assert!(
        receipt["operation"]["result"]["terminal"]
            .get("accounts")
            .is_none()
    );
    let list = ok(fx.core.request(&mut *plain, 15, "terminal.list", json!({})));
    for terminal in list["terminals"].as_array().unwrap() {
        assert!(terminal.get("accounts").is_none());
    }
}

#[test]
fn codex_catalogue_is_available_after_restart_without_account_detection() {
    let mut fx = Fixture::new();
    let home = fx.dir(".codex");
    let mut cache: Value = serde_json::from_str(include_str!(
        "../fixtures/model_catalog/codex-models-cache.json"
    ))
    .unwrap();
    cache["fetched_at"] = json!("2026-12-10T15:37:00Z");
    fs::write(home.join("models_cache.json"), cache.to_string()).unwrap();

    let version_probes = Arc::new(AtomicUsize::new(0));
    let probes = Arc::clone(&version_probes);
    fx.fake_codex(move |ctx, args| match args.as_slice() {
        [command] if command == "--version" => {
            probes.fetch_add(1, Ordering::SeqCst);
            ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
        }
        [command] if command == "app-server" => {
            assert_eq!(codex_request(&ctx)["method"], "account/read");
            codex_reply(
                &ctx,
                json!({"account":{"type":"chatgpt","planType":"pro"},"requiresOpenaiAuth":true}),
            );
        }
        _ => panic!("Unexpected Codex command {args:?}"),
    });
    let account = fx.register("codex", &home);
    let status = ok(fx.read(
        "account.check_sign_in",
        json!({"account_id": account["id"]}),
    ));
    assert_eq!(status["account"]["sign_in"]["state"], "signed_in");
    fx.restart();
    assert_eq!(version_probes.load(Ordering::SeqCst), 0);

    let mut picker = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fx.core.write(&mut *picker, &greeting);
    assert_eq!(fx.core.read(&mut *picker)["features"], greeting["features"]);
    for id in [1, 2] {
        let options = ok(fx.core.request(
            &mut *picker,
            id,
            "account.model_options",
            json!({"client":"codex","account_id":account["id"]}),
        ));
        assert_eq!(options["catalog"]["source"], "vendor_cache");
        assert_eq!(options["catalog"]["fetched_at"], "2026-12-10T15:37:00.000Z");
        assert_eq!(options["catalog"]["status"], "stale");
        assert_eq!(options["catalog"]["refreshable"], false);
        let models = options["models"].as_array().unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0]["id"], "gpt-6.2-sol");
        assert_eq!(models[2]["id"], "subscription-only-fixture");
        assert_eq!(version_probes.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn codex_sign_in_and_bound_shell_use_the_selected_home() {
    let mut fx = Fixture::new();
    let default_home = fx.dir(".codex");
    let selected = fx.dir("selected-codex");
    let canonical = fx.core.client.paths.canonicalize(&selected).unwrap();
    let default = fx.register("codex", &default_home);
    let home = canonical.as_path().to_owned();
    let signed_in = AtomicBool::new(false);
    fx.fake_codex(move |ctx, args| {
        let is_selected = ctx.environment().get(OsStr::new("CODEX_HOME")) == Some(home.as_os_str());
        match args.as_slice() {
            [command] if command == "login" => {
                signed_in.store(is_selected, Ordering::SeqCst);
            }
            [command] if command == "app-server" => {
                let request = codex_request(&ctx);
                if request["method"] == "account/rateLimits/read" {
                    assert_eq!(request, json!({"id":1,"method":"account/rateLimits/read"}));
                    assert!(is_selected && signed_in.load(Ordering::SeqCst));
                    let recorded = include_str!("../fixtures/limits-parity/codex-rate-limits.json");
                    codex_reply(&ctx, serde_json::from_str(recorded).unwrap());
                    return;
                }
                assert_eq!(
                    request,
                    json!({"id":1,"method":"account/read","params":{"refreshToken":false}}),
                );
                let account = if is_selected && signed_in.load(Ordering::SeqCst) {
                    json!({"type":"chatgpt","email":"fixture@example.invalid","planType":"pro","extra":"discard-me"})
                } else {
                    Value::Null
                };
                codex_reply(&ctx, json!({"account":account,"requiresOpenaiAuth":true}));
            }
            _ => panic!("Unexpected Codex command {args:?}"),
        }
    });
    let account = fx.register("codex", &selected);
    assert_eq!(account["sign_in"]["state"], "signed_out");
    let (mut events, _) = fx.watch(&["accounts"]);
    let login_args = json!({"account_id":account["id"]});
    let login = ok(fx.write("account.sign_in", login_args.clone()));
    let event = fx.core.read(&mut *events);
    assert_eq!(event["name"], "account.updated");
    assert_eq!(event["data"]["account"]["id"], account["id"]);
    assert_eq!(event["data"]["account"]["sign_in"]["state"], "signed_in");
    let status = ok(fx.read("account.check_sign_in", login_args));
    let status = &status["account"]["sign_in"];
    assert_eq!(status["state"], "signed_in");
    assert_eq!(status["method"], "chatgpt");
    assert_eq!(status["identity"], "fixture@example.invalid");
    assert_eq!(status["plan"], "pro");
    assert!(!status.to_string().contains("discard-me"));

    let binding = json!({"client":"codex","account_id":account["id"],"resolved_by":"explicit"});
    let cwd = json!({"kind":"path","path":fx.home});
    let tab = ok(fx.write("terminal.create", json!({"cwd":cwd,"accounts":[binding]})));
    assert_eq!(tab["terminal"]["accounts"], json!([binding]));
    let default_binding =
        json!({"client":"codex","account_id":default["id"],"resolved_by":"explicit"});
    ok(fx.write(
        "terminal.create",
        json!({"cwd":cwd,"accounts":[default_binding]}),
    ));
    {
        let launches = fx.launches.lock().unwrap();
        assert_eq!(launches[0].program.file_name(), Some(OsStr::new("codex")));
        assert_eq!(launches[0].args, ["login"]);
        assert_eq!(launches[0].cwd, canonical.as_path());
        for launch in &launches[..2] {
            assert_eq!(
                launch.env.get(OsStr::new("CODEX_HOME")),
                Some(canonical.as_path().as_os_str())
            );
        }
        assert!(launches[2].env.get(OsStr::new("CODEX_HOME")).is_none());
        for launch in launches.iter() {
            for variable in CODEX_OVERRIDES {
                assert!(launch.env.get(OsStr::new(variable)).is_none(), "{variable}");
            }
            assert_eq!(
                launch.env.get(OsStr::new("OPENAI_API_KEY")),
                Some(OsStr::new("synthetic-openai-value")),
            );
        }
    }
    assert_eq!(
        refusal(
            fx.write(
                "terminal.respawn",
                json!({"terminal_id":login["terminal_id"],"expect_generation":1})
            ),
            "conflict"
        )["state"],
        "sign_in_tab"
    );
}

#[test]
fn codex_api_key_launches_keep_owner_overrides_for_both_home_locations() {
    let mut fx = Fixture::new();
    for path in ["keyed-codex", ".codex"] {
        let home = fx.dir(path);
        let canonical = fx.core.client.paths.canonicalize(&home).unwrap();
        let mut args = register_args("codex", &home);
        args["kind"] = json!("api_key");
        let account = ok(fx.write("account.register", args))["account"].clone();
        let binding = json!({
            "client":"codex","account_id":account["id"],"resolved_by":"explicit"
        });
        let launch = ok(fx.write(
            "terminal.create",
            json!({"cwd":{"kind":"path","path":home},"accounts":[binding]}),
        ));
        assert_eq!(launch["terminal"]["accounts"], json!([binding]));
        let launches = fx.launches.lock().unwrap();
        let env = &launches.last().unwrap().env;
        assert_eq!(
            env.get(OsStr::new("CODEX_HOME")),
            (path != ".codex").then_some(canonical.as_path().as_os_str()),
        );
        for variable in CODEX_OVERRIDES {
            assert_eq!(
                env.get(OsStr::new(variable)),
                Some(OsStr::new("synthetic-value")),
                "{variable}",
            );
        }
    }
}

#[test]
fn terminal_env_refuses_caller_codex_overrides() {
    let mut fx = Fixture::new();
    let cwd = json!({"kind":"path","path":fx.home});
    let replies = ["CODEX_API_KEY", "codex_access_token"].map(|name| {
        fx.write(
            "terminal.create",
            json!({"cwd":cwd,"env":[{"name":name,"value":"synthetic-value"}]}),
        )
    });
    for reply in replies {
        assert_eq!(
            refusal(reply, "invalid_argument"),
            json!({"pointer":"/args/env","reason":"account_variable"}),
        );
    }
    assert!(fx.launches.lock().unwrap().is_empty());
    ok(fx.write(
        "terminal.create",
        json!({"cwd":cwd,"env":[{"name":"OPENAI_API_KEY","value":"synthetic-caller-value"}]}),
    ));
    let launches = fx.launches.lock().unwrap();
    assert_eq!(
        launches
            .last()
            .unwrap()
            .env
            .get(OsStr::new("OPENAI_API_KEY")),
        Some(OsStr::new("synthetic-caller-value")),
    );
}

#[test]
fn codex_limits_read_uses_a_fresh_exchange_and_maps_buckets() {
    let mut fx = Fixture::new();
    let home = fx.dir("limits-codex");
    let account: Account = serde_json::from_value(fx.register("codex", &home)).unwrap();
    let platform = &fx.core.client;
    let row = AccountRecord {
        account,
        charges: Default::default(),
        limit_failure: None,
        canonical: platform.paths.canonicalize(&home).unwrap(),
        file_id: platform.paths.file_id(&home).unwrap(),
        sole_writer_confirmed_at: None,
        created_at: 0,
        updated_at: 0,
        removed_at: None,
        profile_retired: false,
    };
    let selected = row.canonical.as_path().to_owned();
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(ctx.environment().get(OsStr::new("CODEX_HOME")), Some(selected.as_os_str()));
        for variable in CODEX_OVERRIDES {
            assert!(ctx.environment().get(OsStr::new(variable)).is_none(), "{variable}");
        }
        assert_eq!(
            ctx.environment().get(OsStr::new("OPENAI_API_KEY")),
            Some(OsStr::new("synthetic-openai-value")),
        );
        assert_eq!(codex_request(&ctx), json!({"id":1,"method":"account/rateLimits/read"}));
        let primary = json!({
            "limitId":"codex", "primary":{"usedPercent":25,"windowDurationMins":300,"resetsAt":1893456000},
        });
        codex_reply(&ctx, json!({
            "rateLimits":primary,
            "rateLimitsByLimitId":{
                "codex":primary,
                "other":{"limitId":"other","secondary":{"usedPercent":95},"rateLimitReachedType":"example"}
            },
            "rateLimitResetCredits":{"availableCount":99},
        }));
    });
    let mut platform = fx.machine.another_instance();
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells.clone(),
        environment: fx.environment.clone(),
    });
    let windows = codex::read_limits(&platform, &row, Duration::from_secs(2)).unwrap();
    assert_eq!(
        serde_json::to_value(windows).unwrap(),
        json!([
            {"name":"codex.primary","used_percent":25,"resets_at":"2030-01-01T00:00:00.000Z","window_minutes":300,"reached":false},
            {"name":"other.secondary","used_percent":95,"resets_at":null,"window_minutes":null,"reached":true},
        ])
    );
}

fn claude_usage_control_args(args: &[String]) -> bool {
    matches!(args, [.., flag, format] if flag == "--input-format" && format == "stream-json")
}

const CLAUDE_USAGE: &str = include_str!("../fixtures/claude/get-usage.jsonl");

/// Gives a recorded answer to the question. The client keeps its numbers beside it, as of now.
fn claude_usage_answer(ctx: &ProcCtx, capture: &str) {
    let answer = capture
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["response"]["request_id"] == "ade-usage")
        .unwrap();
    let kept = json!({
        "fetchedAtMs": chrono::Utc::now().timestamp_millis(),
        "utilization": answer["response"]["response"]["rate_limits"],
    });
    crate::claude_answers::keep(ctx, kept);
    ctx.write_out(capture.as_bytes()).unwrap();
}

/// The same answer of an account of an organisation.
fn claude_team_answer(ctx: &ProcCtx) {
    let plan = "\"subscription_type\":\"pro\"";
    assert!(CLAUDE_USAGE.contains(plan));
    let team = CLAUDE_USAGE.replace(plan, "\"subscription_type\":\"team\"");
    claude_usage_answer(ctx, &team);
}

#[test]
fn idle_claude_limits_read_uses_the_account_home_and_caches_the_capture() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir("claude-usage-account");
    let managed_home = fx.dir("claude-managed-usage-account");
    let selected = fx.core.client.paths.canonicalize(&home).unwrap();
    let managed = fx.core.client.paths.canonicalize(&managed_home).unwrap();
    let probes = Arc::new(AtomicUsize::new(0));
    let calls = probes.clone();
    let registrations = crate::claude_answers::Registrations::default();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            let env = ctx.environment();
            let config = Path::new(env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
            assert!(config == selected.as_path() || config == managed.as_path());
            for name in CLAUDE_OVERRIDES {
                assert!(env.get(OsStr::new(name)).is_none(), "{name}");
            }
            if args == ["auth", "status"] || args == ["--safe-mode", "auth", "status"] {
                registrations.status(&ctx);
                let plan = if config == managed.as_path() { "team" } else { "pro" };
                ctx.write_out(
                    json!({"configDirectory": config, "authMethod": "claude.ai", "subscriptionType": plan})
                        .to_string()
                        .as_bytes(),
                )
                .unwrap();
            } else if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["mcp", "serve"] {
                crate::claude_answers::answer(&ctx);
            } else {
                assert_eq!(
                    args,
                    [
                        "--safe-mode",
                        "--setting-sources",
                        "",
                        "--settings",
                        r#"{"disableAllHooks":true}"#,
                        "--strict-mcp-config",
                        "--tools",
                        "",
                        "--print",
                        "--output-format",
                        "stream-json",
                        "--verbose",
                        "--no-session-persistence",
                        "--input-format",
                        "stream-json",
                    ]
                );
                assert_eq!(
                    env.get(OsStr::new("CLAUDE_CODE_DISABLE_TERMINAL_TITLE")),
                    Some(OsStr::new("1"))
                );
                if crate::claude_answers::request(&ctx).is_none() {
                    return;
                }
                if config == managed.as_path() {
                    claude_team_answer(&ctx);
                    return;
                }
                if !registrations.open(&ctx) {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
                claude_usage_answer(&ctx, CLAUDE_USAGE);
            }
        }),
    );
    let account = fx.register("claude_code", &home);
    let managed = fx.register("claude_code", &managed_home);
    let managed_args = json!({"account_id":managed["id"]});
    assert_eq!(
        ok(fx.read("account.read_limits", managed_args)),
        json!({"account_id":managed["id"],"reading":null}),
    );
    assert_eq!(probes.load(Ordering::SeqCst), 0);
    let (mut events, _) = fx.watch(&["accounts"]);
    let args = json!({"account_id":account["id"]});
    let result = ok(fx.read("account.read_limits", args.clone()));
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        assert_eq!(result["reading"]["source"], "claude_usage_control");
        assert_eq!(result["reading"]["verdict"], "room");
        assert_eq!(result["reading"]["windows"][0]["used_percent"], 25);
        assert_eq!(
            result["reading"]["windows"][2]["name"],
            "seven_day_scoped.1"
        );
        let event = fx.core.read(&mut *events);
        assert_eq!(event["name"], "account.updated");
        assert_eq!(event["data"]["account"]["limits"], result["reading"]);
        assert_eq!(ok(fx.read("account.read_limits", args)), result);
        assert_eq!(probes.load(Ordering::SeqCst), 1);
    } else {
        assert_eq!(result, json!({"account_id":account["id"],"reading":null}));
        assert_eq!(probes.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn idle_claude_model_call_blocks_only_that_account_and_version_after_restart() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no Claude probe, and the native fixture is qualified only on Linux",
        );
        return;
    }
    let mut fx = Fixture::start("", true);
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        "reading_min_interval_ms = 1\n",
    )
    .unwrap();
    fx.restart();
    let first_home = fx.dir("claude-usage-model-call");
    let second_home = fx.dir("claude-usage-other-account");
    let first_probes = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&first_probes);
    let first_config = first_home.clone();
    let registrations = crate::claude_answers::Registrations::default();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            let env = ctx.environment();
            let config = Path::new(env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] || args == ["--safe-mode", "auth", "status"] {
                registrations.status(&ctx);
                ctx.write_out(
                    json!({"configDirectory": config, "authMethod": "claude.ai", "subscriptionType": "pro"})
                        .to_string()
                        .as_bytes(),
                )
                .unwrap();
            } else {
                assert!(claude_usage_control_args(&args), "{args:?}");
                if crate::claude_answers::request(&ctx).is_none() {
                    return;
                }
                if config == first_config && !registrations.open(&ctx) {
                    calls.fetch_add(1, Ordering::SeqCst);
                    ctx.write_out(b"{\"type\":\"assistant\",\"message\":{\"model\":\"fixture-model\"}}\n")
                        .unwrap();
                    ctx.exit(1);
                } else {
                    claude_usage_answer(&ctx, CLAUDE_USAGE);
                }
            }
        }),
    );
    let first = fx.register("claude_code", &first_home);
    let second = fx.register("claude_code", &second_home);
    let first_args = json!({"account_id": first["id"]});
    let unknown = json!({"account_id": first["id"], "reading": null});
    let initial = ok(fx.read("account.read_limits", first_args.clone()));
    let attempted_at = Instant::now();
    assert_eq!(initial, unknown);
    assert_eq!(first_probes.load(Ordering::SeqCst), 1);

    fx.restart();
    std::thread::sleep(Duration::from_millis(1).saturating_sub(attempted_at.elapsed()));
    assert_eq!(
        ok(fx.read("account.read_limits", first_args.clone())),
        unknown
    );
    assert_eq!(
        first_probes.load(Ordering::SeqCst),
        1,
        "replay asked again after model-call evidence"
    );
    let other = ok(fx.read("account.read_limits", json!({"account_id": second["id"]})));
    assert_eq!(other["reading"]["verdict"], "room");

    // Simulate a block from an earlier qualified version without changing the CLI.
    let id = first["id"].as_str().unwrap();
    // Expire the cached failure so this attempt must inspect the installed version.
    assert_eq!(
        fx.db()
            .execute(
                "UPDATE account_readings SET read_at = 0 WHERE account_id = ?1",
                [id]
            )
            .unwrap(),
        1
    );
    assert_eq!(
        fx.db()
            .execute(
                "UPDATE claude_usage_probe_blocks SET cli_version = '2.1.340'
             WHERE account_id = ?1 AND cli_version = '2.1.341'",
                [id],
            )
            .unwrap(),
        1
    );
    assert_eq!(ok(fx.read("account.read_limits", first_args)), unknown);
    assert_eq!(first_probes.load(Ordering::SeqCst), 2);
}

#[test]
fn idle_claude_incomplete_and_api_retry_probes_stay_blocked_after_restart() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no Claude probe, and the native fixture is qualified only on Linux",
        );
        return;
    }
    let mut fx = Fixture::start("", true);
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        "reading_min_interval_ms = 1\nvendor_command_timeout_ms = 1000\n",
    )
    .unwrap();
    fx.restart();
    let probes = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&probes);
    let registrations = crate::claude_answers::Registrations::default();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            let env = ctx.environment();
            let config = Path::new(env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] || args == ["--safe-mode", "auth", "status"] {
                registrations.status(&ctx);
                ctx.write_out(
                    json!({"configDirectory": config, "authMethod": "claude.ai", "subscriptionType": "pro"})
                        .to_string()
                        .as_bytes(),
                )
                .unwrap();
            } else {
                assert!(claude_usage_control_args(&args), "{args:?}");
                if crate::claude_answers::request(&ctx).is_none() {
                    return;
                }
                if registrations.open(&ctx) {
                    claude_usage_answer(&ctx, CLAUDE_USAGE);
                    return;
                }
                calls.fetch_add(1, Ordering::SeqCst);
                match config.file_name().and_then(OsStr::to_str).unwrap() {
                    // Longer than the core waits here. It lets the client end by itself.
                    "claude-usage-deadline" => {
                        let _ = ctx.next_event(false, Duration::from_secs(2));
                    }
                    "claude-usage-cap" => {
                        ctx.write_out(&vec![b' '; 1024 * 1024 + 1]).unwrap();
                    }
                    "claude-usage-signal" => ctx.die_by(ade_platform::Signal::Terminate),
                    "claude-usage-api-retry" => {
                        ctx.write_out(b"{\"type\":\"system\",\"subtype\":\"api_retry\"}\n")
                            .unwrap();
                        ctx.exit(1);
                    }
                    name => panic!("unexpected test account {name}"),
                }
            }
        }),
    );
    let mut accounts = Vec::new();
    for name in [
        "claude-usage-deadline",
        "claude-usage-cap",
        "claude-usage-signal",
        "claude-usage-api-retry",
    ] {
        let home = fx.dir(name);
        let id = fx.register("claude_code", &home)["id"].clone();
        let result = ok(fx.read("account.read_limits", json!({"account_id": id})));
        assert_eq!(result, json!({"account_id": id, "reading": null}), "{name}");
        accounts.push((name, id));
        assert_eq!(probes.load(Ordering::SeqCst), accounts.len(), "{name}");
    }

    let last_probe = Instant::now();
    fx.restart();
    std::thread::sleep(Duration::from_millis(1).saturating_sub(last_probe.elapsed()));
    let mut asked = accounts.len();
    for (name, id) in &accounts {
        // Only the call of a model stops the question for good. The other three can go well later.
        asked += usize::from(*name != "claude-usage-api-retry");
        let result = ok(fx.read("account.read_limits", json!({"account_id": id})));
        assert_eq!(result, json!({"account_id": id, "reading": null}), "{name}");
        assert_eq!(probes.load(Ordering::SeqCst), asked, "{name}");
    }
}

#[test]
fn read_limits_caches_per_account_and_publishes_the_persisted_reading() {
    let mut fx = Fixture::new();
    let home = fx.dir("codex-first-limits");
    let second_home = fx.dir("codex-second-limits");
    let first = fx.register("codex", &home);
    let second = fx.register("codex", &second_home);
    let home = fx.core.client.paths.canonicalize(&home).unwrap();
    let second_home = fx.core.client.paths.canonicalize(&second_home).unwrap();
    let claude_home = fx.dir("claude-idle-limits");
    let claude = fx.register("claude_code", &claude_home);
    let probes = Arc::new(AtomicUsize::new(0));
    let calls = probes.clone();
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(
            codex_request(&ctx),
            json!({"id":1,"method":"account/rateLimits/read"})
        );
        calls.fetch_add(1, Ordering::SeqCst);
        let selected = ctx.environment().get(OsStr::new("CODEX_HOME"));
        let primary = if selected == Some(home.as_path().as_os_str()) {
            json!({"usedPercent":25,"windowDurationMins":300,"resetsAt":4102444800_i64})
        } else {
            assert_eq!(selected, Some(second_home.as_path().as_os_str()));
            json!({"usedPercent":"unreadable"})
        };
        codex_reply(
            &ctx,
            json!({"rateLimits":{"limitId":"codex","primary":primary}}),
        );
    });
    let (mut events, _) = fx.watch(&["accounts"]);
    let first_args = json!({"account_id":first["id"]});
    let reading = ok(fx.read("account.read_limits", first_args.clone()));
    assert_eq!(reading["account_id"], first["id"]);
    assert_eq!(reading["reading"]["source"], "codex_app_server");
    assert_eq!(reading["reading"]["verdict"], "room");
    assert_eq!(reading["reading"]["windows"][0]["used_percent"], 25);
    let event = fx.core.read(&mut *events);
    assert_eq!(event["name"], "account.updated");
    assert_eq!(event["data"]["account"]["id"], first["id"]);
    assert_eq!(event["data"]["account"]["limits"], reading["reading"]);
    assert_eq!(
        ok(fx.read("account.read_limits", first_args.clone())),
        reading
    );

    let second_args = json!({"account_id":second["id"]});
    let failed = ok(fx.read("account.read_limits", second_args.clone()));
    assert_eq!(failed["account_id"], second["id"]);
    assert_eq!(failed["reading"]["verdict"], "unknown");
    assert_eq!(failed["reading"]["windows"], json!([]));
    assert_eq!(ok(fx.read("account.read_limits", second_args)), failed);
    let idle = ok(fx.read("account.read_limits", json!({"account_id":claude["id"]})));
    assert_eq!(idle, json!({"account_id":claude["id"], "reading":null}));
    assert_eq!(probes.load(Ordering::SeqCst), 2);

    drop(events);
    fx.restart();
    assert_eq!(ok(fx.read("account.read_limits", first_args)), reading);
    let listed = ok(fx.read("account.list", json!({"client":"codex"})));
    let account = listed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["id"] == first["id"])
        .unwrap();
    assert_eq!(account["limits"], reading["reading"]);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[test]
fn codex_probe_times_out_and_stops_a_server_that_never_reads_stdin() {
    let mut fx = Fixture::new();
    let config = &fx.core.client.paths.dirs().config;
    fs::write(
        config.join("config.toml"),
        "vendor_command_timeout_ms = 500\n",
    )
    .unwrap();
    fx.restart();
    let home = fx.dir("hung-codex");
    let account = fx.register("codex", &home);
    let process = Arc::new(Mutex::new(None));
    let child = Arc::clone(&process);
    fx.fake_codex(move |ctx, _| {
        *child.lock().unwrap() = Some(ctx.pid());
        let _ = ctx.next_event(false, Duration::from_secs(30));
    });
    let start = Instant::now();
    let status = ok(fx.read("account.check_sign_in", json!({"account_id":account["id"]})));
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "hung Codex exceeded the probe deadline"
    );
    assert_eq!(status["account"]["sign_in"]["state"], "unknown");
    let pid = process.lock().unwrap().unwrap();
    assert!(
        fx.machine.identity_of(pid).is_none(),
        "Codex survived probe cleanup"
    );
}

#[test]
fn codex_probe_rejects_an_oversized_stdout_line_before_the_answer() {
    let mut fx = Fixture::new();
    let home = fx.dir("flooding-codex");
    let account = fx.register("codex", &home);
    fx.fake_codex(|ctx, _| {
        codex_request(&ctx);
        if ctx.write_out(&vec![b' '; 1024 * 1024]).is_ok() {
            codex_reply(
                &ctx,
                json!({"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}),
            );
        }
    });
    let status = ok(fx.read("account.check_sign_in", json!({"account_id":account["id"]})));
    assert_eq!(status["account"]["sign_in"]["state"], "unknown");
}

#[test]
fn omitted_respawn_keeps_an_implicit_account_skipped_until_a_new_create() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir(".claude");
    *fx.claude_status.lock().unwrap() = ClaudeStatus::SignedOut;
    let account = fx.register("claude_code", &home);
    let create = json!({"cwd":{"kind":"path","path":home}});
    let tab = ok(fx.write("terminal.create", create.clone()))["terminal"].clone();
    assert!(tab.get("accounts").is_none());
    fx.finish_shell(&tab);
    assert_eq!(
        fx.check_claude_status(&account, ClaudeStatus::FromHome)["state"],
        "signed_in"
    );
    let respawn = ok(fx.write(
        "terminal.respawn",
        json!({"terminal_id":tab["id"],"expect_generation":1}),
    ));
    assert!(respawn["terminal"].get("accounts").is_none(), "{respawn}");
    let new_tab = ok(fx.write("terminal.create", create));
    assert_eq!(
        new_tab["terminal"]["accounts"][0]["account_id"],
        account["id"]
    );
}

#[test]
fn omitted_respawn_skips_a_removed_implicit_account() {
    let mut fx = Fixture::new();
    let home = fx.dir(".codex");
    let account = fx.register("codex", &home);
    let tab = ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":home}}),
    ))["terminal"]
        .clone();
    assert_eq!(tab["accounts"][0]["account_id"], account["id"]);
    fx.finish_shell(&tab);
    ok(fx.write("account.remove", json!({"account_id":account["id"]})));
    let respawn = ok(fx.write(
        "terminal.respawn",
        json!({"terminal_id":tab["id"],"expect_generation":1}),
    ));
    assert_eq!(respawn["terminal"]["generation"], 2);
    assert!(respawn["terminal"].get("accounts").is_none(), "{respawn}");
}

#[test]
fn terminal_paths_refuse_explicit_homes_that_disappear_and_skip_implicit_ones() {
    let mut fx = Fixture::new();
    let home = fx.dir("missing-home");
    let account = fx.register("codex", &home);
    fs::remove_dir(&home).unwrap();
    assert_terminal_account_unusable(&mut fx, &account, "home_missing");
}

#[test]
fn terminal_paths_refuse_explicit_clients_that_are_missing_and_skip_implicit_ones() {
    let mut fx = Fixture::without_program("codex");
    let home = fx.dir(".codex");
    let account = fx.register("codex", &home);
    assert_terminal_account_unusable(&mut fx, &account, "client_not_installed");
}

fn assert_terminal_account_unusable(fx: &mut Fixture, account: &Value, reason: &str) {
    let cwd = json!({"kind":"path","path":fx.home});
    let binding = json!({"client":"codex","account_id":account["id"],"resolved_by":"explicit"});
    let details = json!({"account_id":account["id"],"reason":reason});
    assert_eq!(
        refusal(
            fx.write("terminal.create", json!({"cwd":cwd,"accounts":[binding]})),
            "account_unusable"
        ),
        details,
    );
    assert_eq!(
        refusal(
            fx.write("account.sign_in", json!({"account_id":account["id"]})),
            "account_unusable"
        ),
        details,
    );
    let tab = ok(fx.write("terminal.create", json!({"cwd":cwd})));
    assert!(tab["terminal"].get("accounts").is_none(), "{tab}");
}

#[test]
fn implicit_shell_skips_its_signed_out_claude_default() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir("selected-claude");
    let account = fx.register("claude_code", &home);
    assert_eq!(account["is_default"], true);
    assert_eq!(account["sign_in"]["state"], "signed_out");

    let cwd = json!({"kind":"path","path":home});
    let implicit = ok(fx.write("terminal.create", json!({"cwd":cwd})));
    assert!(implicit["terminal"].get("accounts").is_none(), "{implicit}");
    let explicit = json!([{
        "client":"claude_code","account_id":account["id"],"resolved_by":"explicit"
    }]);
    assert_eq!(
        refusal(
            fx.write("terminal.create", json!({"cwd":cwd,"accounts":explicit})),
            "account_unusable",
        )["reason"],
        "signed_out",
    );
    let launches = fx.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        launches[0].env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(fx.home.join("unrelated").as_os_str()),
    );
}

#[test]
fn respawn_skips_a_default_binding_that_became_signed_out() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir(".claude");
    let account = fx.register("claude_code", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in");
    let tab = ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":home}}),
    ))["terminal"]
        .clone();
    assert_eq!(
        tab["accounts"],
        json!([{"client":"claude_code","account_id":account["id"],"resolved_by":"client_default"}])
    );

    fx.finish_shell(&tab);
    let status = fx.check_claude_status(&account, ClaudeStatus::SignedOut);
    assert_eq!(status["state"], "signed_out");
    let respawn = ok(fx.write(
        "terminal.respawn",
        json!({"terminal_id":tab["id"],"expect_generation":1}),
    ));
    assert_eq!(respawn["terminal"]["generation"], 2);
    assert!(respawn["terminal"].get("accounts").is_none(), "{respawn}");
    let launches = fx.launches.lock().unwrap();
    assert_eq!(
        launches
            .last()
            .unwrap()
            .env
            .get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(fx.home.join("unrelated").as_os_str()),
    );
}

#[test]
fn respawn_after_core_restart_skips_an_expired_default_binding() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir(".claude");
    let account = fx.register("claude_code", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in");
    let tab = ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":home}}),
    ))["terminal"]
        .clone();
    assert_eq!(
        tab["accounts"],
        json!([{"client":"claude_code","account_id":account["id"],"resolved_by":"client_default"}])
    );

    fx.restart();
    let lost = ok(fx.read("terminal.list", json!({})))["terminals"][0].clone();
    assert_eq!(lost["id"], tab["id"]);
    assert_eq!(lost["state"], "lost");
    assert_eq!(lost["accounts"], tab["accounts"]);
    let status = fx.check_claude_status(&account, ClaudeStatus::Expired);
    assert_eq!(status["state"], "expired");
    let respawn = ok(fx.write(
        "terminal.respawn",
        json!({"terminal_id":lost["id"],"expect_generation":lost["generation"]}),
    ));
    assert_eq!(respawn["terminal"]["generation"], 2);
    assert!(respawn["terminal"].get("accounts").is_none(), "{respawn}");
    let current = ok(fx.read("terminal.list", json!({})))["terminals"][0].clone();
    assert_eq!(current["id"], tab["id"]);
    assert!(current.get("accounts").is_none(), "{current}");
}

#[test]
fn partial_explicit_array_skips_a_signed_out_implicit_client() {
    let mut fx = Fixture::start("", true);
    let claude_home = fx.dir("selected-claude");
    let claude = fx.register("claude_code", &claude_home);
    assert_eq!(claude["is_default"], true);
    assert_eq!(claude["sign_in"]["state"], "signed_out");
    let codex_home = fx.dir("selected-codex");
    let codex = fx.register("codex", &codex_home);
    let binding = json!({"client":"codex","account_id":codex["id"],"resolved_by":"explicit"});
    let opened = ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":codex_home},"accounts":[binding]}),
    ));
    assert_eq!(opened["terminal"]["accounts"], json!([binding]));
    let canonical = fx.core.client.paths.canonicalize(&codex_home).unwrap();
    let launches = fx.launches.lock().unwrap();
    let env = &launches.last().unwrap().env;
    assert_eq!(
        env.get(OsStr::new("CODEX_HOME")),
        Some(canonical.as_path().as_os_str())
    );
    assert_eq!(
        env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(fx.home.join("unrelated").as_os_str()),
    );
}

#[test]
fn respawn_refuses_an_unusable_explicit_binding() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir(".claude");
    let account = fx.register("claude_code", &home);
    let binding = json!({
        "client":"claude_code","account_id":account["id"],"resolved_by":"explicit"
    });
    let tab = ok(fx.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":home},"accounts":[binding]}),
    ))["terminal"]
        .clone();
    assert_eq!(tab["accounts"], json!([binding]));
    fx.finish_shell(&tab);
    let status = fx.check_claude_status(&account, ClaudeStatus::SignedOut);
    assert_eq!(status["state"], "signed_out");

    let retained = json!({"terminal_id":tab["id"],"expect_generation":1});
    let mut replaced = retained.clone();
    replaced["accounts"] = json!([binding]);
    replaced["accounts"][0]["resolved_by"] = json!("client_default");
    for args in [retained, replaced] {
        assert_eq!(
            refusal(fx.write("terminal.respawn", args), "account_unusable"),
            json!({"account_id":account["id"],"reason":"signed_out"}),
        );
    }
    assert_eq!(fx.launches.lock().unwrap().len(), 1);
}

#[test]
fn claude_status_probe_selects_the_home_and_strips_subscription_overrides() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir("selected-claude");
    let canonical = fx.core.client.paths.canonicalize(&home).unwrap();
    let account = fx.register("claude_code", &home);
    fx.claude_probes.lock().unwrap().clear();

    let status = ok(fx.read("account.check_sign_in", json!({"account_id":account["id"]})));
    assert_eq!(status["account"]["sign_in"]["state"], "signed_out");
    let probes = fx.claude_probes.lock().unwrap();
    assert_eq!(probes.len(), 1);
    assert_eq!(
        probes[0].get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(canonical.as_path().as_os_str()),
    );
    for variable in CLAUDE_OVERRIDES {
        assert!(probes[0].get(OsStr::new(variable)).is_none(), "{variable}");
    }
}

#[test]
fn claude_status_for_another_config_directory_is_unknown() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir(".claude");
    let other = fx.dir("other-claude");
    *fx.claude_status.lock().unwrap() = ClaudeStatus::OtherDirectory(other);
    let account = fx.register("claude_code", &home);
    assert_eq!(account["sign_in"]["state"], "unknown");
    assert!(account["sign_in"]["method"].is_null());
    assert!(account["sign_in"]["checked_at"].is_string());
    assert_eq!(fx.claude_probes.lock().unwrap().len(), 1);
}

#[test]
fn claude_sign_in_tab_cannot_be_respawned() {
    let mut fx = Fixture::start("", true);
    let home = fx.dir("selected-claude");
    let account = fx.register("claude_code", &home);
    let (mut events, _) = fx.watch(&["terminals"]);
    let login = ok(fx.write("account.sign_in", json!({"account_id":account["id"]})));
    let terminal_id = login["terminal_id"].as_str().unwrap();
    assert!((0..8).any(|_| {
        let event = fx.core.read(&mut *events);
        event["name"] == "terminal.exited" && event["data"]["terminal_id"] == terminal_id
    }));
    assert_eq!(
        refusal(
            fx.write(
                "terminal.respawn",
                json!({"terminal_id":terminal_id,"expect_generation":1,"accounts":[]}),
            ),
            "conflict",
        )["state"],
        "sign_in_tab",
    );
    assert_eq!(fx.launches.lock().unwrap().len(), 1);
}

#[test]
fn claude_api_key_launches_keep_owner_overrides_for_both_home_locations() {
    let mut fx = Fixture::start("", true);
    for path in ["keyed-claude", ".claude"] {
        let home = fx.dir(path);
        let canonical = fx.core.client.paths.canonicalize(&home).unwrap();
        let mut args = register_args("claude_code", &home);
        args["kind"] = json!("api_key");
        let account = ok(fx.write("account.register", args))["account"].clone();
        let binding = json!({
            "client":"claude_code","account_id":account["id"],"resolved_by":"explicit"
        });
        let launch = ok(fx.write(
            "terminal.create",
            json!({"cwd":{"kind":"path","path":home},"accounts":[binding]}),
        ));
        assert_eq!(launch["terminal"]["accounts"], json!([binding]));
        let launches = fx.launches.lock().unwrap();
        let env = &launches.last().unwrap().env;
        assert_eq!(
            env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
            (path != ".claude").then_some(canonical.as_path().as_os_str()),
        );
        for variable in CLAUDE_OVERRIDES {
            assert_eq!(
                env.get(OsStr::new(variable)),
                Some(OsStr::new("synthetic-value")),
                "{variable}",
            );
        }
    }
}

#[test]
fn a_running_claude_sign_in_tab_refuses_a_second_operation_for_its_account() {
    let mut fx = Fixture::with_login("", true, true);
    let home = fx.dir("selected-claude");
    let account = fx.register("claude_code", &home);
    let args = json!({"account_id":account["id"]});
    let first = ok(fx.write("account.sign_in", args.clone()));
    let details = refusal(fx.write("account.sign_in", args), "conflict");
    assert_eq!(details["state"], "sign_in_running");
    assert_eq!(details["terminal_id"], first["terminal_id"]);
    assert_eq!(fx.launches.lock().unwrap().len(), 1);
}

#[test]
fn first_live_account_is_default_after_removing_the_last_account() {
    let mut fx = Fixture::new();
    let home = fx.dir("first-claude");
    let first = fx.register("claude_code", &home);
    let id = account_id(&first);
    ok(fx.write("account.remove", json!({"account_id":id})));
    let restored = ok(fx.write("account.register", register_args("claude_code", &home)));
    let (outcome, account) = (&restored["outcome"], &restored["account"]);
    assert_eq!(outcome, "restored");
    assert_eq!(account["id"], id);
    assert_eq!(account["is_default"], true);
    ok(fx.write("account.remove", json!({"account_id":id})));
    let created = ok(fx.write(
        "account.create",
        json!({
            "client":"claude_code", "label":"Fresh Claude", "kind":"subscription"
        }),
    ));
    assert_eq!(created["account"]["is_default"], true);
}

#[test]
fn resolution_rejects_unknown_and_removed_roles() {
    let mut fx = Fixture::new();
    let home = fx.dir(".claude");
    fx.register("claude_code", &home);
    let db = fx.db();
    let (project, role) = project_and_role(&db);
    assert_eq!(
        refusal(
            fx.read(
                "account.resolve",
                json!({
                    "client":"claude_code","role_id":Uuid::now_v7(),"project_id":project,
                })
            ),
            "not_found"
        )["kind"],
        "role"
    );
    db.execute("UPDATE roles SET removed_at = 2 WHERE id = ?1", [&role])
        .unwrap();
    assert_eq!(
        refusal(
            fx.read(
                "account.resolve",
                json!({
                    "client":"claude_code","role_id":role,"project_id":project,
                })
            ),
            "not_found"
        )["kind"],
        "role"
    );
}

#[test]
fn project_settings_keep_order_share_and_caps_across_core_restart() {
    let mut fx = Fixture::new();
    let first = fx.register("codex", &fx.dir(".codex"));
    let preferred = fx.register("codex", &fx.dir("other-codex"));
    let (project, _) = project_and_role(&fx.db());
    let get = json!({"project_id":project});
    let empty = json!({"project_id":project,"auto_move":false,"allowed":[]});
    assert_eq!(
        ok(fx.read("account.project.get", get.clone()))["settings"],
        json!({"project_id":project,"auto_move":true,"allowed":[]})
    );
    let settings = json!({
        "project_id":project,
        "auto_move":false,
        "limit_share_percent":50,
        "allowed":[
            {"account_id":preferred["id"],"client":"codex",
             "spend_cap":{"amount_minor":1250,"currency":"USD","period":"month"}},
            {"account_id":first["id"],"client":"codex","spend_cap":null},
        ],
    });
    let (mut events, _) = fx.watch(&["accounts"]);
    assert_eq!(
        ok(fx.read("account.project.set", settings.clone()))["settings"],
        settings
    );
    let event = fx.core.read(&mut *events);
    assert_eq!(event["name"], "account.project.updated");
    assert_eq!(event["data"]["settings"], settings);
    fx.restart();
    assert_eq!(
        ok(fx.read("account.project.get", get.clone()))["settings"],
        settings
    );
    // ADE-75: a start with the project's share refuses while the share is
    // unknown (accounts.md 4.4), so the preferred account gets a low reading.
    let reading = json!({
        "source":"codex_app_server","read_at":"2026-01-01T00:00:00.000Z","verdict":"room",
        "windows":[{"name":"primary","used_percent":10,"resets_at":"2100-01-01T00:00:00.000Z",
                    "window_minutes":300,"reached":false}],
    });
    fx.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)",
            params![preferred["id"].as_str().unwrap(), reading.to_string()],
        )
        .unwrap();
    let selected = ok(fx.read(
        "account.resolve",
        json!({"client":"codex","project_id":project}),
    ));
    assert_eq!(selected["binding"]["account_id"], preferred["id"]);
    assert_eq!(selected["binding"]["resolved_by"], "project");
    assert_eq!(
        ok(fx.read("account.project.set", empty.clone()))["settings"],
        empty
    );
    let selected = ok(fx.read(
        "account.resolve",
        json!({"client":"codex","project_id":project}),
    ));
    assert_eq!(selected["binding"]["account_id"], first["id"]);
    assert_eq!(selected["binding"]["resolved_by"], "client_default");
}

#[test]
fn project_settings_refuse_unknown_accounts() {
    let mut fx = Fixture::new();
    let (project, _) = project_and_role(&fx.db());
    let unknown = Uuid::now_v7().to_string();
    assert_eq!(
        refusal(
            fx.read(
                "account.project.set",
                json!({
                    "project_id":project,"auto_move":false,
                    "allowed":[{"account_id":unknown,"spend_cap":null}],
                })
            ),
            "not_found"
        )["kind"],
        "account"
    );
}

#[test]
fn project_settings_refuse_duplicate_accounts() {
    let mut fx = Fixture::new();
    let account = fx.register("codex", &fx.dir(".codex"));
    let (project, _) = project_and_role(&fx.db());
    let entry = json!({"account_id":account["id"],"spend_cap":null});
    assert_eq!(
        refusal(
            fx.read(
                "account.project.set",
                json!({"project_id":project,"auto_move":false,"allowed":[entry, entry]}),
            ),
            "invalid_argument"
        ),
        json!({"pointer":"/args/allowed/1/account_id","reason":"duplicate_account"}),
    );
    assert_eq!(
        ok(fx.read("account.project.get", json!({"project_id":project})))["settings"]["allowed"],
        json!([])
    );
}

#[test]
fn project_settings_refuse_wrong_clients() {
    let mut fx = Fixture::new();
    let account = fx.register("codex", &fx.dir(".codex"));
    let (project, _) = project_and_role(&fx.db());
    assert_eq!(
        refusal(fx.read("account.project.set", json!({
            "project_id":project,"auto_move":false,
            "allowed":[{"account_id":account["id"],"client":"claude_code","spend_cap":null}],
        })), "invalid_argument"),
        json!({"pointer":"/args/allowed/0/client","reason":"client_mismatch"}),
    );
    assert_eq!(
        ok(fx.read("account.project.get", json!({"project_id":project})))["settings"]["allowed"],
        json!([])
    );
}

#[test]
fn project_settings_persist_automatic_moves_without_a_spend_cap() {
    let mut fx = Fixture::new();
    let (project, _) = project_and_role(&fx.db());
    let settings = json!({"project_id":project,"auto_move":true,"allowed":[]});
    assert_eq!(
        ok(fx.read("account.project.set", settings.clone()))["settings"],
        settings
    );
    fx.restart();
    assert_eq!(
        ok(fx.read("account.project.get", json!({"project_id":project})))["settings"],
        settings,
    );
}

#[test]
fn project_settings_refuse_out_of_range_shares() {
    let mut fx = Fixture::new();
    let (project, _) = project_and_role(&fx.db());
    for percent in [101, -1] {
        assert_eq!(
            refusal(fx.read("account.project.set", json!({
                "project_id":project,"auto_move":false,"limit_share_percent":percent,"allowed":[],
            })), "invalid_argument")["pointer"],
            "/args/limit_share_percent",
        );
    }
}

#[test]
fn subscription_update_refuses_out_of_range_ceilings() {
    let mut fx = Fixture::new();
    let account = fx.register("codex", &fx.dir(".codex"));
    for percent in [101, -1] {
        assert_eq!(
            refusal(
                fx.read(
                    "account.update",
                    json!({
                        "account_id":account["id"],"limit_ceiling_percent":percent,
                    })
                ),
                "invalid_argument"
            )["pointer"],
            "/args/limit_ceiling_percent",
        );
    }
}

/// Use of a Qwen Code subscription is never known (accounts.md 4.4): no ceiling is set anew there
/// and a share does not hold its start, while a share of 0 and a ceiling that stands still do.
#[test]
fn a_qwen_subscription_takes_no_new_ceiling_and_only_a_zero_share_holds_it() {
    let mut fx = Fixture::new();
    let account = fx.register("qwen_code", &fx.dir(".qwen"));
    let id = account_id(&account).to_owned();
    let (project, _) = project_and_role(&fx.db());
    let start = json!({"client":"qwen_code","account_id":id,"project_id":project});
    let share = |percent: u8| {
        json!({
            "project_id":project,"auto_move":false,"limit_share_percent":percent,
            "allowed":[{"account_id":id,"client":"qwen_code","spend_cap":null}],
        })
    };
    let ceiling = |percent: Option<u8>| json!({"account_id":id,"limit_ceiling_percent":percent});
    let refused = |frame| refusal(frame, "account_unusable")["reason"].clone();

    assert_eq!(
        refusal(
            fx.read("account.update", ceiling(Some(70))),
            "invalid_argument"
        ),
        json!({"pointer":"/args/limit_ceiling_percent","reason":"not_measured"}),
    );
    ok(fx.read("account.project.set", share(50)));
    ok(fx.read("account.resolve", start.clone()));
    let shown = ok(fx.read("account.project.get", json!({"project_id":project})));
    assert_eq!(shown["shares"][0]["state"], "none", "{shown}");
    ok(fx.read("account.project.set", share(0)));
    assert_eq!(
        refused(fx.read("account.resolve", start.clone())),
        "share_reached"
    );

    // A pause can be set, and a ceiling from before this rule stays until the person removes it.
    ok(fx.read("account.project.set", share(50)));
    ok(fx.read("account.update", ceiling(Some(0))));
    assert_eq!(
        refused(fx.read("account.resolve", start.clone())),
        "ceiling_reached"
    );
    fx.db()
        .execute(
            "UPDATE accounts SET limit_ceiling_percent = 70 WHERE id = ?1",
            [&id],
        )
        .unwrap();
    assert_eq!(
        refused(fx.read("account.resolve", start.clone())),
        "ceiling_unknown"
    );
    ok(fx.read("account.update", ceiling(Some(70))));
    ok(fx.read("account.update", ceiling(None)));
    ok(fx.read("account.resolve", start));
}
#[test]
fn subscription_ceiling_survives_restart_and_can_be_cleared() {
    let mut fx = Fixture::new();
    let account = fx.register("codex", &fx.dir(".codex"));
    let id = &account["id"];
    let update = ok(fx.read(
        "account.update",
        json!({"account_id":id,"limit_ceiling_percent":90}),
    ));
    assert_eq!(update["account"]["limit_ceiling_percent"], 90);
    fx.restart();
    let account = ok(fx.read("account.list", json!({"client":"codex"})));
    assert_eq!(account["accounts"][0]["limit_ceiling_percent"], 90);
    let renamed = ok(fx.read("account.update", json!({"account_id":id,"label":"Renamed"})));
    assert_eq!(renamed["account"]["limit_ceiling_percent"], 90);
    let cleared = ok(fx.read(
        "account.update",
        json!({"account_id":id,"limit_ceiling_percent":null}),
    ));
    assert!(cleared["account"].get("limit_ceiling_percent").is_none());
    ok(fx.read(
        "account.update",
        json!({"account_id":id,"limit_ceiling_percent":0}),
    ));
    let api = ok(fx.read("account.update", json!({"account_id":id,"kind":"api_key"})));
    assert!(api["account"].get("limit_ceiling_percent").is_none());
    assert_eq!(
        refusal(
            fx.read(
                "account.update",
                json!({"account_id":id,"limit_ceiling_percent":50})
            ),
            "invalid_argument"
        )["reason"],
        "subscription_required",
    );
}

#[test]
fn resolver_reports_no_account_for_the_requested_client() {
    let mut fx = Fixture::new();
    fx.register("codex", &fx.dir(".codex"));
    assert_eq!(
        refusal(
            fx.read("account.resolve", json!({"client":"claude_code"})),
            "no_account"
        ),
        json!({"client":"claude_code"}),
    );
}

#[test]
fn resolution_rejects_a_role_from_another_project_even_with_an_explicit_account() {
    let mut fx = Fixture::new();
    let home = fx.dir(".claude");
    let account = fx.register("claude_code", &home);
    let db = fx.db();
    let (_, role) = project_and_role(&db);
    let other_project = Uuid::now_v7().to_string();
    db.execute("INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id, state, added_at, updated_at) VALUES (?1, 'other', 'Other', '/other', '/other', '2:1', '/other/.git', '2:2', 'ok', 1, 1)", [&other_project]).unwrap();
    assert_eq!(
        refusal(
            fx.read(
                "account.resolve",
                json!({
                    "client":"claude_code","role_id":role,"project_id":other_project,"account_id":account["id"],
                })
            ),
            "invalid_argument"
        )["reason"],
        "project_mismatch"
    );
}

fn fixture_claude_home(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join(".claude.json"), "fixture bytes").unwrap();
    fs::write(path.join(".credentials.json"), "fixture bytes").unwrap();
}

#[test]
fn detect_offers_homes_with_a_sign_in_found_by_the_scan_and_leaves_them_untouched() {
    let mut fx = Fixture::new();
    // The scan reads names only: a profile folder of another tool, nowhere the
    // documented places point at, with a sign-in and with none.
    let work = fx
        .home
        .join("fixture-config")
        .join("other-tool")
        .join("profiles")
        .join("work");
    fixture_claude_home(&work);
    let bare = fx.dir("fixture-config/other-tool/profiles/bare");
    fs::write(bare.join(".claude.json"), "fixture bytes").unwrap();
    let before = tree_hash(&fx.home);

    let result = ok(fx.read("account.detect", json!({})));

    assert_eq!(tree_hash(&fx.home), before);
    assert_eq!(result["scan_partial"], false);
    let scanned: Vec<_> = result["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["found_by"] == "scan")
        .collect();
    assert_eq!(scanned.len(), 1, "{result}");
    assert_eq!(scanned[0]["client"], "claude_code");
    assert_eq!(scanned[0]["path"], json!(work));
    assert_eq!(scanned[0]["exists"], true);
    assert!(scanned[0]["account_id"].is_null());

    // Registered in place, the same home shows its account on the next scan.
    let registered = fx.register("claude_code", &work);
    let again = ok(fx.read("account.detect", json!({})));
    let scanned = again["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["found_by"] == "scan")
        .unwrap();
    assert_eq!(scanned["account_id"], registered["id"]);
    assert_eq!(registered["home"]["location"], "elsewhere");
    assert_eq!(registered["home"]["origin"], "adopted");
}

#[test]
fn detect_lists_a_home_once_when_the_scan_and_a_documented_place_agree() {
    let mut fx = Fixture::new();
    let default = fx.dir(".codex");
    fs::write(default.join("auth.json"), "fixture bytes").unwrap();
    fs::write(default.join("config.toml"), "fixture bytes").unwrap();

    let result = ok(fx.read("account.detect", json!({})));

    let paths: Vec<_> = result["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["client"] == "codex")
        .map(|row| (row["path"].clone(), row["found_by"].clone()))
        .collect();
    assert_eq!(paths, [(json!(default), json!("client_default"))]);
}

#[test]
fn probe_home_asks_the_client_about_a_folder_and_stores_nothing() {
    let mut fx = Fixture::start("", true);
    let default = fx.dir(".claude");

    let result = ok(fx.read(
        "account.probe_home",
        json!({"client": "claude_code", "path": default}),
    ));

    let sign_in = &result["sign_in"];
    assert_eq!(sign_in["state"], "signed_in");
    assert_eq!(sign_in["method"], "claude.ai");
    // The identity is shown for the choice and never stored (1.5).
    assert_eq!(sign_in["identity"], "discard-this-field@example.invalid");
    let accounts = ok(fx.read("account.list", json!({})));
    assert_eq!(accounts["accounts"], json!([]));

    refusal(
        fx.read(
            "account.probe_home",
            json!({"client": "qwen_code", "path": default}),
        ),
        "unsupported",
    );
    refusal(
        fx.read(
            "account.probe_home",
            json!({"client": "claude_code", "path": "relative"}),
        ),
        "invalid_argument",
    );
    refusal(
        fx.read(
            "account.probe_home",
            json!({"client": "claude_code", "path": fx.home.join("missing")}),
        ),
        "path_not_found",
    );
}

#[test]
fn detect_reuses_the_last_scan_until_a_rescan_is_asked_for() {
    let mut fx = Fixture::new();
    let first = fx
        .home
        .join("fixture-config")
        .join("other-tool")
        .join("first");
    fixture_claude_home(&first);
    let scanned = |result: &Value| -> Vec<Value> {
        result["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["found_by"] == "scan")
            .map(|row| row["path"].clone())
            .collect()
    };
    assert_eq!(
        scanned(&ok(fx.read("account.detect", json!({})))),
        [json!(first)]
    );

    let second = fx
        .home
        .join("fixture-config")
        .join("other-tool")
        .join("second");
    fixture_claude_home(&second);

    // The walk is reused for ten minutes: the new home is not seen yet.
    assert_eq!(
        scanned(&ok(fx.read("account.detect", json!({})))),
        [json!(first)]
    );
    let forced = ok(fx.read("account.detect", json!({"rescan": true})));
    let mut paths = scanned(&forced);
    paths.sort_by_key(|path| path.to_string());
    assert_eq!(paths, [json!(first), json!(second)]);
    // And the new walk is what later requests reuse.
    assert_eq!(scanned(&ok(fx.read("account.detect", json!({})))).len(), 2);
}

#[test]
fn probe_home_only_asks_about_a_home_detect_offered() {
    let mut fx = Fixture::start("", true);
    let offered = fx.home.join("fixture-config/other-tool/work");
    fixture_claude_home(&offered);
    let stranger = fx.dir("not-offered");
    fs::write(stranger.join("marker"), "x").unwrap();

    // Before any scan the folder is not a candidate.
    let details = refusal(
        fx.read(
            "account.probe_home",
            json!({"client": "claude_code", "path": offered}),
        ),
        "invalid_argument",
    );
    assert_eq!(details["reason"], "not_a_candidate");

    ok(fx.read("account.detect", json!({})));
    let probed = ok(fx.read(
        "account.probe_home",
        json!({"client": "claude_code", "path": offered}),
    ));
    assert_eq!(probed["sign_in"]["state"], "signed_out");

    // A folder no scan found is refused, and so is a scanned Claude home
    // asked about as a Codex home.
    for (client, path) in [("claude_code", &stranger), ("codex", &offered)] {
        let details = refusal(
            fx.read(
                "account.probe_home",
                json!({"client": client, "path": path}),
            ),
            "invalid_argument",
        );
        assert_eq!(details["reason"], "not_a_candidate");
    }
}

#[test]
fn detect_does_not_follow_a_configuration_folder_that_is_a_link() {
    let fx = Fixture::new();
    // A dotfiles setup: the configuration folder is a link to another place
    // outside the home, and a home with a sign-in sits behind it.
    let elsewhere = fx.home.parent().unwrap().join("linked-config");
    fixture_claude_home(&elsewhere.join("other-tool/work"));
    ade_platform::fixture_fs::link_directory(&elsewhere, &fx.home.join("fixture-config")).unwrap();
    let mut fx = fx;

    let result = ok(fx.read("account.detect", json!({})));

    assert!(
        result["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["found_by"] != "scan"),
        "{result}"
    );
}

// ADE-92 (S10-j): Qwen Code accounts (accounts.md 1.5, 1.8, 2.4, 3.2).

fn qwen_binding(account: &Value) -> Value {
    json!({"client":"qwen_code","account_id":account["id"],"resolved_by":"explicit"})
}

fn create_qwen(fx: &mut Fixture, label: &str) -> Value {
    ok(fx.write(
        "account.create",
        json!({"client":"qwen_code","label":label,"kind":"subscription"}),
    ))["account"]
        .clone()
}

#[test]
fn qwen_sign_in_is_read_from_the_credential_file_without_opening_it() {
    let mut fx = Fixture::new();
    let empty = fx.dir("qwen-empty");
    let without = fx.register("qwen_code", &empty);
    assert_eq!(without["sign_in"]["state"], "unknown");
    assert_eq!(without["sign_in"]["source"], "none");
    assert!(without["sign_in"]["checked_at"].is_string());

    let signed = fx.dir("qwen-signed");
    fs::write(signed.join("oauth_creds.json"), "synthetic-not-read").unwrap();
    let with = fx.register("qwen_code", &signed);
    let sign_in = &with["sign_in"];
    assert_eq!(sign_in["state"], "configured");
    assert_eq!(sign_in["source"], "credential_present");
    for field in ["method", "identity", "plan", "expires_at"] {
        assert!(sign_in[field].is_null(), "{field}: {sign_in}");
    }
    assert!(!with.to_string().contains("synthetic-not-read"));

    // The client has no status command to ask (1.5): both checks stay unavailable.
    let args = json!({"account_id":with["id"]});
    let details = refusal(fx.read("account.check_sign_in", args), "unsupported");
    assert_eq!(details["what"], "account.check_sign_in");
    let details = refusal(
        fx.read(
            "account.probe_home",
            json!({"client":"qwen_code","path":signed}),
        ),
        "unsupported",
    );
    assert_eq!(details["what"], "account.probe_home");
}

#[test]
fn created_qwen_homes_share_one_runtime_directory_that_adopted_homes_do_not_get() {
    let mut fx = Fixture::new();
    // An owner who exports the variable keeps it for the homes ADE did not create.
    fx.environment.set("QWEN_RUNTIME_DIR", "/owner/runtime");
    fx.restart();
    let first = create_qwen(&mut fx, "Qwen one");
    let second = create_qwen(&mut fx, "Qwen two");
    let runtime = fx.data.join("accounts").join("qwen_code-runtime");
    assert!(runtime.is_dir());
    let canonical_runtime = fx.core.client.paths.canonicalize(&runtime).unwrap();
    // The runtime directory is beside the homes, never inside one, and below ADE's folder.
    let accounts_dir = fx
        .core
        .client
        .paths
        .canonicalize(&fx.data.join("accounts"))
        .unwrap();
    assert!(
        canonical_runtime
            .as_path()
            .starts_with(accounts_dir.as_path())
    );
    for account in [&first, &second] {
        let home = fx.canonical_home(account);
        assert!(home.starts_with(accounts_dir.as_path().join("qwen_code")));
        assert!(!canonical_runtime.as_path().starts_with(&home));
        assert!(!home.starts_with(canonical_runtime.as_path()));
    }
    let adopted_home = fx.dir("qwen-adopted");
    let adopted = fx.register("qwen_code", &adopted_home);

    let cwd = json!({"kind":"path","path":fx.home});
    for account in [&first, &second, &adopted] {
        let tab = ok(fx.write(
            "terminal.create",
            json!({"cwd":cwd,"accounts":[qwen_binding(account)]}),
        ));
        assert_eq!(tab["terminal"]["accounts"], json!([qwen_binding(account)]));
    }
    {
        let launches = fx.launches.lock().unwrap();
        assert_eq!(launches.len(), 3);
        for (launch, account) in launches.iter().zip([&first, &second, &adopted]) {
            assert_eq!(
                launch.env.get(OsStr::new("QWEN_HOME")),
                Some(fx.canonical_home(account).as_os_str()),
            );
        }
        for launch in &launches[..2] {
            assert_eq!(
                launch.env.get(OsStr::new("QWEN_RUNTIME_DIR")),
                Some(canonical_runtime.as_path().as_os_str()),
            );
        }
        assert_eq!(
            launches[2].env.get(OsStr::new("QWEN_RUNTIME_DIR")),
            Some(OsStr::new("/owner/runtime")),
        );
    }

    // A caller cannot split a created home's history from the shared directory (3.2).
    assert_eq!(
        refusal(
            fx.write(
                "terminal.create",
                json!({"cwd":cwd,"env":[{"name":"QWEN_RUNTIME_DIR","value":"/elsewhere"}]})
            ),
            "invalid_argument"
        )["reason"],
        "account_variable"
    );
}

#[test]
fn a_created_qwen_home_without_its_runtime_directory_refuses_to_launch() {
    let mut fx = Fixture::new();
    let account = create_qwen(&mut fx, "Qwen one");
    // The shared directory cannot be made: a file stands where it belongs.
    let runtime = fx.data.join("accounts").join("qwen_code-runtime");
    fs::remove_dir(&runtime).unwrap();
    fs::write(&runtime, b"").unwrap();
    let cwd = json!({"kind":"path","path":fx.home});
    let details = json!({"account_id":account["id"],"reason":"runtime_unavailable"});
    assert_eq!(
        refusal(
            fx.write(
                "terminal.create",
                json!({"cwd":cwd,"accounts":[qwen_binding(&account)]})
            ),
            "account_unusable"
        ),
        details,
    );
    assert_eq!(
        refusal(
            fx.write("account.sign_in", json!({"account_id":account["id"]})),
            "account_unusable"
        ),
        details,
    );
    // An implicit binding is skipped as any unusable one is: the tab opens without it.
    let tab = ok(fx.write("terminal.create", json!({"cwd":cwd})));
    assert!(tab["terminal"].get("accounts").is_none(), "{tab}");
    assert!(
        fx.launches
            .lock()
            .unwrap()
            .iter()
            .all(|launch| { launch.env.get(OsStr::new("QWEN_RUNTIME_DIR")).is_none() })
    );
}

#[test]
fn the_qwen_sign_in_tab_runs_qwen_in_the_home_and_the_folder_is_read_when_it_ends() {
    let mut fx = Fixture::new();
    // The owner types /auth in the tab; the sign-in leaves the credential file in the home.
    fx.fake_qwen(|ctx, args| {
        assert!(args.is_empty(), "{args:?}");
        let home = ctx
            .environment()
            .get(OsStr::new("QWEN_HOME"))
            .unwrap()
            .to_owned();
        fs::write(
            Path::new(&home).join("oauth_creds.json"),
            "synthetic-not-read",
        )
        .unwrap();
    });
    let account = create_qwen(&mut fx, "Qwen one");
    assert_eq!(account["sign_in"]["state"], "unknown");
    let (mut events, _) = fx.watch(&["accounts"]);
    let login = ok(fx.write("account.sign_in", json!({"account_id":account["id"]})));
    let updated = (0..8)
        .map(|_| fx.core.read(&mut *events))
        .find(|event| {
            event["name"] == "account.updated"
                && event["data"]["account"]["sign_in"]["state"] == "configured"
        })
        .expect("the check after the tab publishes the account");
    assert_eq!(updated["data"]["account"]["id"], account["id"]);
    assert_eq!(
        updated["data"]["account"]["sign_in"]["source"],
        "credential_present"
    );
    {
        let launches = fx.launches.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].program.file_name(), Some(OsStr::new("qwen")));
        assert!(launches[0].args.is_empty());
        assert_eq!(launches[0].cwd, fx.canonical_home(&account));
        assert_eq!(
            launches[0].env.get(OsStr::new("QWEN_HOME")),
            Some(fx.canonical_home(&account).as_os_str()),
        );
        // A created home's tab carries the shared runtime directory too.
        let runtime = fx
            .core
            .client
            .paths
            .canonicalize(&fx.data.join("accounts").join("qwen_code-runtime"))
            .unwrap();
        assert_eq!(
            launches[0].env.get(OsStr::new("QWEN_RUNTIME_DIR")),
            Some(runtime.as_path().as_os_str()),
        );
    }
    assert_eq!(
        refusal(
            fx.write(
                "terminal.respawn",
                json!({"terminal_id":login["terminal_id"],"expect_generation":1})
            ),
            "conflict"
        )["state"],
        "sign_in_tab"
    );
    // A key account has no tab: the owner follows the vendor's steps (1.8).
    ok(fx.read(
        "account.update",
        json!({"account_id":account["id"],"kind":"api_key"}),
    ));
    assert_eq!(
        refusal(
            fx.write("account.sign_in", json!({"account_id":account["id"]})),
            "invalid_argument"
        )["reason"],
        "owner_setup"
    );
}

// ADE-95 (S10-o): the shared Codex store of ADE-created homes (accounts.md 2.4, 3.2, 5.5).

fn codex_binding(account: &Value) -> Value {
    json!({"client":"codex","account_id":account["id"],"resolved_by":"explicit"})
}

fn create_codex(fx: &mut Fixture, label: &str) -> Value {
    ok(fx.write(
        "account.create",
        json!({"client":"codex","label":label,"kind":"subscription"}),
    ))["account"]
        .clone()
}

#[test]
fn created_codex_homes_share_one_store_that_adopted_homes_do_not_get() {
    let mut fx = Fixture::new();
    // An owner who exports the variable keeps it for the homes ADE did not create.
    fx.environment.set("CODEX_SQLITE_HOME", "/owner/sqlite");
    fx.restart();
    let first = create_codex(&mut fx, "Codex one");
    let second = create_codex(&mut fx, "Codex two");
    let store = fx.data.join("accounts").join("codex-shared");
    let canonical = |path: &Path| fx.core.client.paths.canonicalize(path).unwrap();
    let canonical_store = canonical(&store);
    // The store is beside the homes and below ADE's accounts folder, never inside a home.
    let accounts_dir = canonical(&fx.data.join("accounts"));
    assert!(
        canonical_store
            .as_path()
            .starts_with(accounts_dir.as_path())
    );
    for folder in ["sessions", "archived_sessions", "sqlite"] {
        assert!(store.join(folder).is_dir(), "{folder}");
    }
    for account in [&first, &second] {
        let home = fx.canonical_home(account);
        assert!(home.starts_with(accounts_dir.as_path().join("codex")));
        assert!(!canonical_store.as_path().starts_with(&home));
        for folder in ["sessions", "archived_sessions"] {
            let link = home.join(folder);
            assert!(
                fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                canonical(&link).as_path(),
                canonical_store.as_path().join(folder)
            );
        }
    }
    // A history written through one home is the file the other home reads.
    let rollout = Path::new("2026/12/11/rollout-fixture.jsonl");
    let written = fx.canonical_home(&first).join("sessions").join(rollout);
    fs::create_dir_all(written.parent().unwrap()).unwrap();
    fs::write(&written, b"one\ntwo\n").unwrap();
    assert_eq!(
        fs::read(fx.canonical_home(&second).join("sessions").join(rollout)).unwrap(),
        b"one\ntwo\n"
    );

    let adopted_home = fx.dir("codex-adopted");
    let adopted = fx.register("codex", &adopted_home);
    let cwd = json!({"kind":"path","path":fx.home});
    let before = fx.launches.lock().unwrap().len();
    for account in [&first, &second, &adopted] {
        let tab = ok(fx.write(
            "terminal.create",
            json!({"cwd":cwd,"accounts":[codex_binding(account)]}),
        ));
        assert_eq!(tab["terminal"]["accounts"], json!([codex_binding(account)]));
    }
    {
        let launches = fx.launches.lock().unwrap();
        let launches: Vec<_> = launches[before..].iter().collect();
        assert_eq!(launches.len(), 3);
        for (launch, account) in launches.iter().zip([&first, &second, &adopted]) {
            assert_eq!(
                launch.env.get(OsStr::new("CODEX_HOME")),
                Some(fx.canonical_home(account).as_os_str()),
            );
        }
        for launch in &launches[..2] {
            assert_eq!(
                launch.env.get(OsStr::new("CODEX_SQLITE_HOME")),
                Some(canonical_store.as_path().join("sqlite").as_os_str()),
            );
        }
        assert_eq!(
            launches[2].env.get(OsStr::new("CODEX_SQLITE_HOME")),
            Some(OsStr::new("/owner/sqlite")),
        );
    }

    // A caller cannot split a created home's database from the shared one (3.2).
    assert_eq!(
        refusal(
            fx.write(
                "terminal.create",
                json!({"cwd":cwd,"env":[{"name":"CODEX_SQLITE_HOME","value":"/elsewhere"}]})
            ),
            "invalid_argument"
        )["reason"],
        "account_variable"
    );
}

#[test]
fn a_created_codex_home_without_its_store_refuses_to_launch() {
    let mut fx = Fixture::new();
    let account = create_codex(&mut fx, "Codex one");
    // The shared database folder cannot be made: a file stands where it belongs.
    let sqlite = fx.data.join("accounts").join("codex-shared").join("sqlite");
    fs::remove_dir(&sqlite).unwrap();
    fs::write(&sqlite, b"").unwrap();
    let cwd = json!({"kind":"path","path":fx.home});
    let details = json!({"account_id":account["id"],"reason":"store_unavailable"});
    assert_eq!(
        refusal(
            fx.write(
                "terminal.create",
                json!({"cwd":cwd,"accounts":[codex_binding(&account)]})
            ),
            "account_unusable"
        ),
        details,
    );
    assert_eq!(
        refusal(
            fx.write("account.sign_in", json!({"account_id":account["id"]})),
            "account_unusable"
        ),
        details,
    );
}

#[test]
fn a_created_codex_home_made_before_the_store_launches_as_it_did() {
    let mut fx = Fixture::new();
    fx.environment.set("CODEX_SQLITE_HOME", "/owner/sqlite");
    fx.restart();
    let account = create_codex(&mut fx, "Codex old");
    // A home of an earlier ADE has real session folders, no links and no place on the store's
    // list of homes.
    let home = fx.canonical_home(&account);
    for folder in ["sessions", "archived_sessions"] {
        remove_link(&home.join(folder)).unwrap();
        fs::create_dir(home.join(folder)).unwrap();
    }
    let listed = fx
        .data
        .join("accounts")
        .join("codex-shared")
        .join("homes")
        .join(account["id"].as_str().unwrap());
    assert!(listed.is_dir());
    fs::remove_dir(&listed).unwrap();
    let cwd = json!({"kind":"path","path":fx.home});
    let before = fx.launches.lock().unwrap().len();
    ok(fx.write(
        "terminal.create",
        json!({"cwd":cwd,"accounts":[codex_binding(&account)]}),
    ));
    let launches = fx.launches.lock().unwrap();
    let launch = launches[before..]
        .iter()
        .find(|launch| launch.env.get(OsStr::new("CODEX_HOME")).is_some())
        .expect("the shell tab's launch names the home");
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_SQLITE_HOME")),
        Some(OsStr::new("/owner/sqlite")),
    );
}

/// ADE-95 review B5: a home made with the store's links that has lost one is damaged, not old: it
/// is refused and never starts on a database of its own.
#[test]
fn a_created_codex_home_with_a_missing_dangling_or_replaced_link_refuses_to_launch() {
    for damage in ["dangling", "missing", "replaced"] {
        let mut fx = Fixture::new();
        let account = create_codex(&mut fx, "Codex one");
        let home = fx.canonical_home(&account);
        match damage {
            // The shared folder is gone and the link still points at it.
            "dangling" => {
                fs::remove_dir(fx.data.join("accounts/codex-shared/sessions")).unwrap();
            }
            "missing" => remove_link(&home.join("archived_sessions")).unwrap(),
            _ => {
                remove_link(&home.join("sessions")).unwrap();
                fs::create_dir(home.join("sessions")).unwrap();
            }
        }
        let cwd = json!({"kind":"path","path":fx.home});
        let details = json!({"account_id":account["id"],"reason":"store_unavailable"});
        let before = fx.launches.lock().unwrap().len();
        assert_eq!(
            refusal(
                fx.write(
                    "terminal.create",
                    json!({"cwd":cwd,"accounts":[codex_binding(&account)]})
                ),
                "account_unusable"
            ),
            details,
            "{damage}"
        );
        assert_eq!(
            refusal(
                fx.write("account.sign_in", json!({"account_id":account["id"]})),
                "account_unusable"
            ),
            details,
            "{damage}"
        );
        assert_eq!(fx.launches.lock().unwrap().len(), before, "{damage}");
    }
}

/// ADE-95 review 2 B1: a list entry lost in a restore does not turn a home with its links into an
/// old one, and a list that cannot be read is not read as "not listed".
#[test]
fn a_created_codex_home_that_lost_its_list_entry_is_still_a_store_home() {
    let mut fx = Fixture::new();
    let account = create_codex(&mut fx, "Codex one");
    let store = fx.data.join("accounts").join("codex-shared");
    let canonical_store = fx.core.client.paths.canonicalize(&store).unwrap();
    let homes = store.join("homes");
    fs::remove_dir(homes.join(account["id"].as_str().unwrap())).unwrap();
    let cwd = json!({"kind":"path","path":fx.home});
    let launch = |fx: &mut Fixture| {
        fx.write(
            "terminal.create",
            json!({"cwd":cwd,"accounts":[codex_binding(&account)]}),
        )
    };
    // The links are intact: the launch still gets the shared database.
    let before = fx.launches.lock().unwrap().len();
    ok(launch(&mut fx));
    {
        let launches = fx.launches.lock().unwrap();
        let launch = launches[before..]
            .iter()
            .find(|launch| launch.env.get(OsStr::new("CODEX_HOME")).is_some())
            .expect("the shell tab's launch names the home");
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_SQLITE_HOME")),
            Some(canonical_store.as_path().join("sqlite").as_os_str()),
        );
    }
    // A link broken as well: refused, not launched on a database of its own.
    let details = json!({"account_id":account["id"],"reason":"store_unavailable"});
    let home = fx.canonical_home(&account);
    remove_link(&home.join("archived_sessions")).unwrap();
    let before = fx.launches.lock().unwrap().len();
    assert_eq!(refusal(launch(&mut fx), "account_unusable"), details);
    assert_eq!(fx.launches.lock().unwrap().len(), before);
    // A list that cannot be read at all (a file stands where its folder belongs) is refused too.
    remove_link(&home.join("sessions")).unwrap();
    fs::create_dir(home.join("sessions")).unwrap();
    fs::create_dir(home.join("archived_sessions")).unwrap();
    fs::remove_dir(&homes).unwrap();
    fs::write(&homes, b"").unwrap();
    assert_eq!(refusal(launch(&mut fx), "account_unusable"), details);
}

/// What the fake `agy usage --json` answers: its exit code and its stdout.
type AgyAnswer = Arc<Mutex<(u32, String)>>;

fn agy_answer(code: u32, body: &str) -> AgyAnswer {
    Arc::new(Mutex::new((code, body.to_owned())))
}

fn agy_answering(fx: &Fixture, version: &'static str, answer: &AgyAnswer) -> Arc<AtomicUsize> {
    let runs = Arc::new(AtomicUsize::new(0));
    let (counted, answer) = (runs.clone(), answer.clone());
    fx.fake_agy(version, move |ctx, args| {
        assert_eq!(args, ["usage", "--json"]);
        counted.fetch_add(1, Ordering::SeqCst);
        // The base environment, minus what sends the CLI to a key or to Cloud credentials.
        for variable in ["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL", "AGY_ADC_AUTH"] {
            assert!(
                ctx.environment().get(OsStr::new(variable)).is_none(),
                "{variable}"
            );
        }
        let (code, body) = answer.lock().unwrap().clone();
        ctx.write_out(body.as_bytes()).unwrap();
        ctx.exit(code);
    });
    runs
}

fn listed_account(fx: &mut Fixture, id: &Value) -> Value {
    let listed = ok(fx.read("account.list", json!({"client":"antigravity"})));
    listed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["id"] == *id)
        .unwrap()
        .clone()
}

#[test]
fn antigravity_registration_fills_sign_in_and_limits_from_one_recorded_run() {
    let mut fx = Fixture::new();
    fx.environment
        .set("GEMINI_API_KEY", "synthetic-gemini-value");
    fx.environment.set("AGY_ADC_AUTH", "true");
    fx.restart();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    let runs = agy_answering(&fx, "agy 1.5.28", &answer);

    let account = fx.register("antigravity", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in", "{account}");
    assert_eq!(account["sign_in"]["source"], "vendor_status");
    for kept_nothing in ["method", "identity", "plan", "expires_at"] {
        assert!(account["sign_in"][kept_nothing].is_null(), "{kept_nothing}");
    }
    assert_eq!(account["overage"], "unknown");
    // Review B2: the same run filled the limits.
    let reading = &account["limits"];
    assert_eq!(reading["source"], "agy_usage", "{account}");
    // The Gemini weekly limit is 99.3 percent used.
    assert_eq!(reading["verdict"], "full");
    let windows = reading["windows"].as_array().unwrap();
    assert_eq!(
        windows
            .iter()
            .map(|window| window["name"].clone())
            .collect::<Vec<_>>(),
        [
            "Gemini Models.weekly",
            "Gemini Models.5h",
            "Claude and GPT models.weekly",
            "Claude and GPT models.5h",
        ]
    );
    assert_eq!(windows[0]["used_percent"], 99.3);
    assert_eq!(windows[0]["window_minutes"], 10_080);
    assert_eq!(windows[1]["window_minutes"], 300);
    assert_eq!(windows[0]["resets_at"], "2026-12-12T21:52:04.000Z");
    assert_eq!(windows[0]["reached"], false);
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    // A read inside the minimum interval is served from the stored reading: no second run.
    let args = json!({"account_id":account["id"]});
    assert_eq!(
        ok(fx.read("account.read_limits", args))["reading"],
        *reading
    );
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[test]
fn antigravity_sign_in_refresh_replaces_the_reading_and_drops_it_without_a_report() {
    let mut fx = Fixture::new();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    agy_answering(&fx, "agy 1.5.28", &answer);
    let account = fx.register("antigravity", &home);
    let args = json!({"account_id":account["id"]});
    let check = |fx: &mut Fixture, code: u32, body: &str| {
        *answer.lock().unwrap() = (code, body.to_owned());
        ok(fx.read("account.check_sign_in", args.clone()))["account"].clone()
    };
    assert_eq!(account["limits"]["windows"][0]["used_percent"], 99.3);

    // Another Google account signed in under the same home reports other quotas, and no
    // identity tells the two apart: the new reading replaces the old one.
    let other = AGY_USAGE_RECORDED.replace("0.007009710650891066", "0.5");
    let refreshed = check(&mut fx, 0, &other);
    assert_eq!(refreshed["sign_in"]["state"], "signed_in");
    assert!(refreshed["sign_in"]["identity"].is_null());
    assert_eq!(refreshed["limits"]["windows"][0]["used_percent"], 50.0);
    assert_eq!(
        listed_account(&mut fx, &account["id"])["limits"],
        refreshed["limits"]
    );

    // The derived `authentication required` error leaves the sign-in unknown without a reading.
    for (code, body) in [(1, AGY_USAGE_AUTH_REQUIRED), (0, AGY_USAGE_AUTH_REQUIRED)] {
        check(&mut fx, 0, &other);
        let account = check(&mut fx, code, body);
        assert_eq!(account["sign_in"]["state"], "unknown", "{code} {body}");
        assert_eq!(account["sign_in"]["source"], "none");
        assert!(account["limits"].is_null(), "{code} {body}");
    }
    // An unknown sign-in does not block a launch, and a read keeps no reading either.
    let resolved = ok(fx.read("account.resolve", json!({"client":"antigravity"})));
    assert_eq!(
        resolved["binding"]["account_id"], account["id"],
        "{resolved}"
    );
    let read = ok(fx.read("account.read_limits", json!({"account_id":account["id"]})));
    assert!(read["reading"].is_null(), "{read}");
}

#[test]
fn antigravity_older_than_the_usage_command_stays_unknown_and_is_not_asked() {
    let mut fx = Fixture::new();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    let runs = agy_answering(&fx, "agy 1.5.21", &answer);
    let account = fx.register("antigravity", &home);
    assert_eq!(account["sign_in"]["state"], "unknown");
    let read = ok(fx.read("account.read_limits", json!({"account_id":account["id"]})));
    assert!(read["reading"].is_null(), "{read}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[test]
fn antigravity_credits_setting_keeps_the_overage_possible_until_it_is_off() {
    let mut fx = Fixture::new();
    let home = fx.dir(".gemini/antigravity-cli");
    fs::write(
        home.join("settings.json"),
        r#"{"useG1Credits":true,"modelProvider":"","apiKey":"never-read"}"#,
    )
    .unwrap();
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    agy_answering(&fx, "agy 1.5.28", &answer);
    // An owner's `none` does not outlast the evidence against it.
    let mut args = register_args("antigravity", &home);
    args["overage"] = json!("none");
    let registered = ok(fx.write("account.register", args));
    let id = registered["account"]["id"].clone();
    assert_eq!(listed_account(&mut fx, &id)["overage"], "possible");

    // Review B3: saving `none` in the editor with the setting still on keeps `possible`.
    let saved = ok(fx.read(
        "account.update",
        json!({"account_id":id,"overage":"none","label":"Edited"}),
    ));
    assert_eq!(saved["account"]["overage"], "possible");
    assert_eq!(saved["account"]["label"], "Edited");
    assert_eq!(listed_account(&mut fx, &id)["overage"], "possible");
    let checked = ok(fx.read("account.check_sign_in", json!({"account_id":id})));
    assert_eq!(checked["account"]["overage"], "possible");

    // With the setting off the owner's answer is accepted and stands, whatever the file says
    // when it cannot be read as the setting being on.
    for settings in [
        r#"{"useG1Credits":false}"#,
        "{}",
        "not json",
        r#"{"useG1Credits":"true"}"#,
    ] {
        fs::write(home.join("settings.json"), settings).unwrap();
        let saved = ok(fx.read("account.update", json!({"account_id":id,"overage":"none"})));
        assert_eq!(saved["account"]["overage"], "none", "{settings}");
        let checked = ok(fx.read("account.check_sign_in", json!({"account_id":id})));
        assert_eq!(checked["account"]["overage"], "none", "{settings}");
        ok(fx.read(
            "account.update",
            json!({"account_id":id,"overage":"possible"}),
        ));
    }
}

#[test]
fn generator_keep_leaves_every_target_to_rulesync_and_ade_writes_nothing() {
    let mut fx = Fixture::new();
    let home = fx.dir(".qwen");
    let rules = fx.dir(".qwen/rules");
    let source = fx.dir("fixture-config/rulesync/.rulesync/rules");
    fs::write(
        source
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("rulesync.jsonc"),
        r#"{"targets":["qwencode"],"features":["rules"]}"#,
    )
    .unwrap();
    fs::write(source.join("team.md"), "fixture source").unwrap();
    let target = rules.join("team.md");
    fs::write(&target, "only the user's generator writes here").unwrap();
    let before = tree_hash(&fx.home);

    let mut args = register_args("qwen_code", &home);
    args["projection"] = json!("none");
    let account = ok(fx.write("account.register", args))["account"].clone();
    let id = account_id(&account);
    assert_eq!(account["projection"], "external");
    let options = ok(fx.read("account.generator.get", json!({"account_id":id})));
    assert!(!options["sources"].as_array().unwrap().is_empty());
    let signs = options["signs"].as_array().unwrap();
    assert!(!signs.is_empty());
    assert_eq!(signs.len(), options["evidence"].as_array().unwrap().len());
    for sign in signs {
        assert_eq!(
            sign,
            &json!({"kind": "source", "folder": options["sources"][0]})
        );
    }
    assert_eq!(options["layer_on"], false);
    assert_eq!(tree_hash(&fx.home), before);
    assert!(!fx.data.join("projection").join(id).exists());
    let result = refusal(
        fx.read(
            "account.update",
            json!({
                "account_id":id,"projection":"ade","confirm_sole_writer":true
            }),
        ),
        "projection_needs_confirm",
    );
    assert_eq!(result["account_id"], id);
    assert_eq!(tree_hash(&fx.home), before);
}

#[test]
fn projection_choices_depend_on_generator_evidence() {
    let mut fx = Fixture::new();
    let plain = fx.dir("plain-home");
    let hinted = fx.dir(".claude");
    fs::write(hinted.join("CLAUDE.md"), "<!-- Generated by Rulesync -->\n").unwrap();
    let before = tree_hash(&hinted);

    let mut args = register_args("claude_code", &plain);
    args["projection"] = json!("external");
    let plain_account = ok(fx.write("account.register", args));
    let plain_id = account_id(&plain_account["account"]);
    assert_eq!(plain_account["account"]["projection"], "external");
    let stopped = ok(fx.read(
        "account.update",
        json!({"account_id":plain_id,"projection":"none"}),
    ));
    assert_eq!(stopped["account"]["projection"], "none");

    let hinted_account = ok(fx.write("account.register", register_args("claude_code", &hinted)));
    let hinted_id = account_id(&hinted_account["account"]);
    assert_eq!(hinted_account["account"]["projection"], "external");
    for projection in ["none", "ade"] {
        let denied = refusal(
            fx.read(
                "account.update",
                json!({"account_id":hinted_id,"projection":projection,"confirm_sole_writer":true}),
            ),
            "projection_needs_confirm",
        );
        assert_eq!(denied["account_id"], hinted_id);
    }
    assert_eq!(tree_hash(&hinted), before);
}

/// Remove the link a created Codex home keeps to a shared folder. Windows removes a link to a
/// folder as a folder; elsewhere a link is removed as a file.
fn remove_link(link: &Path) -> std::io::Result<()> {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        fs::remove_dir(link)
    } else {
        fs::remove_file(link)
    }
}

#[test]
fn old_account_editors_change_only_the_project_action_at_the_effective_percentage() {
    let mut fx = Fixture::new();
    let account = fx.register("codex", &fx.dir(".codex"));
    let (project, _) = project_and_role(&fx.db());
    let project_arg = json!({"project_id": project});

    let connect = |fx: &Fixture, features: Value| {
        let mut greeting = hello();
        greeting["features"] = features;
        let mut control = fx.core.connect();
        fx.core.write(&mut *control, &greeting);
        let welcome = fx.core.read(&mut *control);
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        control
    };
    let mut modern = connect(
        &fx,
        json!(["accounts", "account_plan", "account_limit_policy"]),
    );
    let default = ok(fx
        .core
        .request(&mut *modern, 11, "account.limit_policy.get", json!({})));
    let common = json!({"used_percent": 87, "action": "move"});
    ok(fx.core.request(
        &mut *modern,
        12,
        "account.limit_policy.set",
        json!({
            "expected_revision": default["revision"], "policy": common
        }),
    ));

    let initial = ok(fx.read("account.project.get", project_arg.clone()))["settings"].clone();
    ok(fx.read("account.project.set", initial.clone()));
    let inherited = ok(fx.core.request(
        &mut *modern,
        13,
        "account.limit_policy.get",
        project_arg.clone(),
    ));
    assert_eq!(inherited["effective"], common);
    assert!(inherited["override"].is_null(), "{inherited}");

    let mut settings = initial;
    settings["auto_move"] = json!(false);
    settings["allowed"] = json!([{
        "account_id": account["id"], "client": "codex", "spend_cap": null
    }]);
    let refused = fx
        .core
        .request(&mut *modern, 14, "account.project.set", settings.clone());
    assert_eq!(refused["error"]["details"]["pointer"], "/args/auto_move");
    assert_eq!(
        ok(fx.read("account.project.set", settings.clone()))["settings"],
        settings
    );
    let waiting = ok(fx.core.request(
        &mut *modern,
        15,
        "account.limit_policy.get",
        project_arg.clone(),
    ));
    assert_eq!(
        waiting["effective"],
        json!({"used_percent": 87, "action": "wait_for_reset"})
    );
    assert_eq!(waiting["override"], waiting["effective"]);

    let mut legacy_plan = connect(&fx, json!(["accounts", "account_plan"]));
    let current = ok(fx.core.request(
        &mut *legacy_plan,
        16,
        "account.plan.get",
        project_arg.clone(),
    ));
    let mut plan = current["plan"].clone();
    plan["auto_move"] = json!(true);
    let change = json!({"project_id": project, "revision": current["revision"], "plan": plan});
    let refused = fx
        .core
        .request(&mut *modern, 17, "account.plan.set", change.clone());
    assert_eq!(
        refused["error"]["details"]["pointer"],
        "/args/plan/auto_move"
    );
    let saved = ok(fx
        .core
        .request(&mut *legacy_plan, 18, "account.plan.set", change.clone()));
    assert_eq!(saved["plan"]["auto_move"], true, "{saved}");
    let mut stale = change;
    stale["plan"]["auto_move"] = json!(false);
    let refused = fx
        .core
        .request(&mut *legacy_plan, 19, "account.plan.set", stale);
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "account_plan_changed",
        "{refused}"
    );
    assert_eq!(refused["error"]["details"]["revision"], saved["revision"]);
    let moving = ok(fx
        .core
        .request(&mut *modern, 20, "account.limit_policy.get", project_arg));
    assert_eq!(moving["effective"], common);
    assert_eq!(moving["override"], common);
}

#[test]
fn generator_finds_the_same_rulesync_source_in_mixed_windows_spelling() {
    let mut fx = Fixture::new();
    let home = fx.dir(".qwen");
    let parent = fx.dir("owner-sources");
    let source = parent.join("team");
    let rules = source.join(".rulesync").join("rules");
    fs::create_dir_all(&rules).unwrap();
    fs::write(
        source.join("rulesync.jsonc"),
        r#"{"targets":["qwencode"],"features":["rules"]}"#,
    )
    .unwrap();
    fs::write(rules.join("team.md"), "fixture source").unwrap();
    let mut args = register_args("qwen_code", &home);
    args["projection"] = json!("none");
    let account = ok(fx.write("account.register", args))["account"].clone();
    let id = account_id(&account);
    let mixed = |folder: &Path| {
        let parent = folder.parent().unwrap().canonicalize().unwrap();
        format!(
            "{}/{}",
            parent.display(),
            folder.file_name().unwrap().display()
        )
    };

    let nested = home.join("inside");
    fs::create_dir(&nested).unwrap();
    for path in [nested.to_string_lossy().into_owned(), mixed(&nested)] {
        assert_eq!(
            refusal(
                fx.read(
                    "account.generator.get",
                    json!({"account_id":id,"source":path})
                ),
                "invalid_argument",
            )["reason"],
            "rulesync_source_inside_account"
        );
    }

    let native = ok(fx.read(
        "account.generator.get",
        json!({"account_id":id,"source":source}),
    ));
    assert!(native["layer"].is_object(), "{native}");
    let selected = ok(fx.read(
        "account.generator.get",
        json!({"account_id":id,"source":mixed(&source)}),
    ));
    assert_eq!(selected["layer"], native["layer"]);
}
