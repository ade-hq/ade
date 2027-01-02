//! Role mutations through the real dispatcher with deterministic containment.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_core::store::Store;
use ade_platform::{
    BaseEnvironment, BootId, Environment, IpcStream, Platform, PlatformError, ShellInfo, Shells,
    fake::{FakeConfig, FakeContainment, FakeHandle, platform, unix_mode},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::service_helpers::{Core, hello};

#[path = "../codex/role_tabs.rs"]
mod codex;

#[path = "../qwen/role_tabs.rs"]
mod qwen;

#[path = "control_approvals.rs"]
mod control_approvals;

#[path = "limit_gates.rs"]
mod limit_gates;

#[path = "move_by_hand.rs"]
mod move_by_hand;

#[path = "memory.rs"]
mod memory;

#[path = "window_close.rs"]
mod window_close;

#[path = "role_recovery.rs"]
mod role_recovery;

const BOUND: Duration = Duration::from_secs(4);

type ResolveHook = dyn Fn(&OsStr, &Environment) + Send + Sync;

struct FixtureShells {
    delegate: Arc<dyn Shells>,
    bin: PathBuf,
    before_resolve: Option<Arc<ResolveHook>>,
}

impl Shells for FixtureShells {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.delegate.base_environment(refresh)?;
        base.env.set("PATH", &self.bin);
        base.env.set("CODEX_API_KEY", "fixture-env");
        base.env.set("CODEX_ACCESS_TOKEN", "fixture-env");
        base.env.set("OPENAI_API_KEY", "fixture-env");
        // A login shell that carries the sign-in mark of accounts.md 1.8 must not make any tab a
        // sign-in tab: only `account.sign_in` marks one.
        base.env.set("ADE_ACCOUNT_SIGN_IN", "inherited");
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        if let Some(before_resolve) = &self.before_resolve {
            before_resolve(name, env);
        }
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
    connection: Box<dyn IpcStream>,
    machine: Arc<FakeHandle>,
    project: String,
    state: PathBuf,
    account_home: PathBuf,
    bin: PathBuf,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn new(containment: FakeContainment) -> Self {
        Self::with_stop_record(containment, None)
    }

    fn with_stop_record(containment: FakeContainment, stop_record: Option<Value>) -> Self {
        Self::with_config(containment, stop_record, |_| {})
    }

    fn with_config(
        containment: FakeContainment,
        stop_record: Option<Value>,
        configure: impl FnOnce(&mut FakeConfig),
    ) -> Self {
        Self::with_resolve_hook(containment, stop_record, configure, None)
    }

    fn with_resolve_hook(
        containment: FakeContainment,
        stop_record: Option<Value>,
        configure: impl FnOnce(&mut FakeConfig),
        before_resolve: Option<Arc<ResolveHook>>,
    ) -> Self {
        Self::with_core(
            containment,
            stop_record,
            configure,
            before_resolve,
            |platform, machine, _| Core::start(platform, machine.another_instance()),
        )
    }

    fn with_core(
        containment: FakeContainment,
        stop_record: Option<Value>,
        configure: impl FnOnce(&mut FakeConfig),
        before_resolve: Option<Arc<ResolveHook>>,
        start: impl FnOnce(Platform, &Arc<FakeHandle>, &Path) -> Core,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let mut config = FakeConfig::new(root_path);
        config.containment = containment;
        configure(&mut config);
        let (platform, machine) = platform(config).unwrap();
        let machine = Arc::new(machine);
        let state = platform.paths.dirs().state.clone();
        let account_home = platform.paths.home().join(".claude");
        fs::create_dir_all(account_home.join("projects/fixture")).unwrap();
        let cwd = platform.paths.projects_root_default().join("fixture");
        let git = cwd.join(".git");
        fs::create_dir_all(&git).unwrap();
        let paths = platform.paths.as_ref();
        let cwd = paths.canonicalize(&cwd).unwrap();
        let git = paths.canonicalize(&git).unwrap();
        let project = Uuid::now_v7().to_string();
        {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(paths, &guard).unwrap();
            let db = Connection::open(state.join("ade.sqlite3")).unwrap();
            db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
                VALUES (?1,'fixture','Fixture',?2,?2,?3,?4,?5,'ok',1,1)",
                params![project, cwd.as_str(), paths.file_id(cwd.as_path()).unwrap().as_str(), git.as_str(),
                    paths.file_id(git.as_path()).unwrap().as_str()]).unwrap();
        }
        let bin = root.path().canonicalize().unwrap().join("bin");
        let status_home = account_home.clone();
        let natural_exit = root.path().join("fixture-natural-exit");
        machine.register_program(
            bin.join("claude"),
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let status = json!({"configDirectory":status_home,"authMethod":"claude.ai"});
                    process.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if crate::claude_answers::asked(&args) {
                    crate::claude_answers::answer(&process);
                    return;
                }
                if stop_record.is_some() {
                    process.catch_signals();
                }
                process.write_out(b"ADE role fixture\n").unwrap();
                if natural_exit.is_file() {
                    use ade_platform::fake::Event;
                    while let Ok(event) = process.next_event(true, BOUND) {
                        match event {
                            Event::Input(bytes) if bytes == b"exit fixture\n" => return,
                            Event::Eof => return,
                            _ => {}
                        }
                    }
                    return;
                }
                let signal = process.sleep(Duration::from_secs(60));
                if let Some(record) = &stop_record
                    && matches!(signal, Ok(Some(_)))
                    && let Some(id) = args.windows(2).find(|pair| pair[0] == "--session-id")
                {
                    let path = status_home
                        .join("projects/fixture")
                        .join(&id[1])
                        .with_extension("jsonl");
                    super::usage::append(&path, record.clone());
                }
            }),
        );
        machine.register_program(
            bin.join("bash"),
            Arc::new(|process, _| {
                let _ = process.sleep(Duration::from_secs(60));
            }),
        );
        let (core, connection) = connect_with_core(platform, &machine, &bin, before_resolve, start);
        Self {
            core,
            connection,
            machine,
            project,
            state,
            account_home,
            bin,
            _root: root,
        }
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.core.request(&mut *self.connection, 10, op, args)
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        self.write_id(op, args, Uuid::now_v7())
    }

    fn write_id(&mut self, op: &str, args: Value, op_id: Uuid) -> Value {
        self.core.write(
            &mut *self.connection,
            &json!({"t":"req","id":10,"op":op,"op_id":op_id,"args":args}),
        );
        let reply = self.core.read(&mut *self.connection);
        assert_eq!(reply["id"], 10, "{reply}");
        reply
    }

    fn account(&mut self) -> Value {
        let path = self.account_home.clone();
        let account = ok(self.write(
            "account.register",
            json!({
                "client":"claude_code","path":path,"kind":"subscription","label":"Fixture",
            }),
        ))["account"]["id"]
            .clone();
        ok(self.read("account.set_default", json!({"account_id":account})));
        account
    }

    fn start_args(&self) -> Value {
        json!({"project_id":self.project,"role":{"key":"agent","title":"Fixture role"},"client":"claude_code"})
    }

    fn start(&mut self) -> Value {
        let args = self.start_args();
        ok(self.write("agent.start", args))
    }

    fn relaunch(&mut self, result: &Value, mode: &str, extras: Value) -> Value {
        let mut args = target(result);
        args["session"] = json!(mode);
        args.as_object_mut()
            .unwrap()
            .extend(extras.as_object().unwrap().clone());
        self.write("agent.relaunch", args)
    }

    fn listed(&mut self) -> Vec<Value> {
        let project = self.project.clone();
        ok(self.read("terminal.list", json!({"project_id":project})))["terminals"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn transcript(&self, result: &Value) -> PathBuf {
        let id = result["terminal"]["agent"]["session"]["id"]
            .as_str()
            .unwrap();
        self.account_home
            .join("projects/fixture")
            .join(format!("{id}.jsonl"))
    }

    fn verify(&mut self, result: &Value, source: &str) {
        let transcript = self.transcript(result);
        if !transcript.exists() {
            fs::write(&transcript, "").unwrap();
        }
        self.verify_with_transcript_state(result, source, true);
    }

    fn verify_with_transcript_state(&mut self, result: &Value, source: &str, resumable: bool) {
        let terminal = &result["terminal"];
        let id = terminal["agent"]["session"]["id"].as_str().unwrap();
        let transcript = self.transcript(result);
        let payload = json!({"session_id":id,"source":source,"transcript_path":transcript});
        self.core.write(&mut *self.connection, &json!({
            "t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_hook",
                "event":"SessionStart","payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
            },
        }));
        let bound = Instant::now() + BOUND;
        loop {
            if self.listed().iter().any(|tab| {
                tab["id"] == terminal["id"]
                    && tab["agent"]["session"]["verification"] == "verified"
                    && tab["agent"]["session"]["resumable"] == resumable
            }) {
                return;
            }
            assert!(Instant::now() < bound, "role did not verify {payload}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_identity(&mut self, first: &Value, expected: &Value) {
        let tabs = self.listed();
        let roles: Vec<_> = tabs
            .iter()
            .filter(|tab| tab.get("agent").is_some())
            .collect();
        assert_eq!(roles.len(), 1, "{tabs:?}");
        for key in ["id", "position", "title"] {
            assert_eq!(roles[0][key], first["terminal"][key], "{key}: {tabs:?}");
            assert_eq!(
                expected["terminal"][key], first["terminal"][key],
                "{key}: {expected}"
            );
        }
        assert_eq!(roles[0]["generation"], expected["terminal"]["generation"]);
        assert_eq!(roles[0]["agent"]["role_id"], first["role"]["id"]);
    }

    fn settings(&self, result: &Value) -> PathBuf {
        self.state
            .join("agents")
            .join(result["terminal"]["id"].as_str().unwrap())
            .join(result["terminal"]["generation"].to_string())
            .join("claude-settings.json")
    }

    fn db(&self) -> Connection {
        let db = Connection::open(self.state.join("ade.sqlite3")).unwrap();
        db.busy_timeout(BOUND).unwrap();
        db
    }

    /// Recreate the durable running record a stopped process leaves on an abrupt exit.
    /// The real recovery path reads it when a new core starts.
    fn recover(&mut self, result: &Value, reboot: bool, before_start: impl FnOnce()) {
        self.core.stop(&mut *self.connection);
        let terminal = result["terminal"]["id"].as_str().unwrap();
        let n = result["terminal"]["generation"].as_i64().unwrap();
        let db = self.db();
        db.execute(
            "UPDATE terminals SET state='running' WHERE id=?1",
            [terminal],
        )
        .unwrap();
        db.execute("UPDATE generations SET state='running', ended_at=NULL, end_reason=NULL, final_seq=NULL,
                    launch=json_set(launch,'$.adapter.binding.state','waiting_input')
                    WHERE terminal_id=?1 AND n=?2", params![terminal,n]).unwrap();
        if reboot {
            self.machine.set_boot(BootId::parse("fixture-reboot"));
        }
        before_start();
        let platform = self.machine.another_instance();
        (self.core, self.connection) = connect(platform, &self.machine, &self.bin);
    }
}

fn connect(
    platform: Platform,
    machine: &Arc<FakeHandle>,
    bin: &Path,
) -> (Core, Box<dyn IpcStream>) {
    connect_with_core(platform, machine, bin, None, |platform, machine, _| {
        Core::start(platform, machine.another_instance())
    })
}

fn connect_with_core(
    mut platform: Platform,
    machine: &Arc<FakeHandle>,
    bin: &Path,
    before_resolve: Option<Arc<ResolveHook>>,
    start: impl FnOnce(Platform, &Arc<FakeHandle>, &Path) -> Core,
) -> (Core, Box<dyn IpcStream>) {
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        bin: bin.to_owned(),
        before_resolve,
    });
    let core = start(platform, machine, bin);
    let mut connection = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "window_close"]);
    core.write(&mut *connection, &greeting);
    assert_eq!(
        core.read(&mut *connection)["features"],
        greeting["features"]
    );
    let ready = core.wait_initialized(&mut *connection);
    assert_eq!(ready["result"]["core"]["state"], "ready", "{ready}");
    (core, connection)
}

fn ok(reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

fn failed(reply: Value, code: &str, admitted: bool) -> Value {
    assert_eq!(reply["error"]["code"], code, "{reply}");
    assert_eq!(reply["error"]["admitted"], admitted, "{reply}");
    reply["error"]["details"].clone()
}

fn target(result: &Value) -> Value {
    json!({"role_id":result["role"]["id"],"expect_generation":result["terminal"]["generation"]})
}

#[test]
fn a_role_launch_requires_a_registered_account() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let args = fixture.start_args();
    failed(fixture.write("agent.start", args), "no_account", false);
    assert!(fixture.listed().is_empty());
    assert_eq!(ok(fixture.read("role.list", json!({})))["roles"], json!([]));
}

#[cfg(feature = "test-loopback")]
#[test]
fn a_slow_managed_claude_registry_does_not_block_stopping_another_role() {
    use ade_core::supervisor::run_with_claude_registry;
    use ade_platform::{HostOs, host_os};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    if host_os() != HostOs::Linux || !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        ade_platform::fixture_fs::left_out(
            "ADE-903: this fixture needs a qualified managed Claude package and a native Linux launcher",
        );
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let registry = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let mut fixture = Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |_| {},
        None,
        |platform, machine, _| {
            Core::start_with(platform, machine.another_instance(), move |platform| {
                run_with_claude_registry(platform, registry)
            })
        },
    );
    fixture
        .db()
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            params![fixture.project],
        )
        .unwrap();
    fixture.account();
    let running = fixture.start();
    let mut starting = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    fixture.core.write(&mut *starting, &greeting);
    assert_eq!(
        fixture.core.read(&mut *starting)["features"],
        greeting["features"]
    );
    fixture.core.write(
        &mut *starting,
        &json!({"t":"req","id":11,"op":"agent.start","op_id":Uuid::now_v7(),"args":{
            "project_id":fixture.project,"client":"claude_code","managed":true,
            "role":{"key":"worker","title":"Managed Claude"},
        }}),
    );
    let mut registry_request = fixture.core.runtime.block_on(async {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        tokio::time::timeout(BOUND, async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
            assert!(
                line.starts_with("GET /@anthropic-ai%2fclaude-code/"),
                "{line}"
            );
            loop {
                line.clear();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream.into_inner()
        })
        .await
        .expect("managed start reached the fixture registry")
    });

    // Withhold the registry response until a separate request stops the running role.
    // With the old lock order, the bounded IPC read in Fixture::write times out.
    let stopped = ok(fixture.write("agent.stop", target(&running)));
    assert_eq!(stopped["terminal"]["state"], "exited");
    fixture.core.runtime.block_on(async {
        registry_request
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    });
    let details = failed(fixture.core.read(&mut *starting), "unavailable", false);
    assert_eq!(details["reason"], "package_unavailable");
    assert_eq!(details["failure"]["code"], "download");
}

#[test]
fn explicit_restart_account_becomes_the_next_launchs_role_preference() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let default = fixture.account();
    let chosen_home = fixture.account_home.with_file_name("other-claude");
    fs::create_dir(&chosen_home).unwrap();
    let chosen = ok(fixture.write(
        "account.register",
        json!({
            "client":"claude_code","path":chosen_home,"kind":"subscription","label":"Other",
        }),
    ))["account"]["id"]
        .clone();
    let first = fixture.start();
    assert_eq!(first["terminal"]["accounts"][0]["account_id"], default);
    let explicit = ok(fixture.relaunch(&first, "new", json!({"account_id":chosen})));
    assert_eq!(explicit["terminal"]["accounts"][0]["account_id"], chosen);
    assert_eq!(
        explicit["terminal"]["accounts"][0]["resolved_by"],
        "explicit"
    );
    let next = ok(fixture.relaunch(&explicit, "new", json!({})));
    assert_eq!(next["terminal"]["accounts"][0]["account_id"], chosen);
    assert_eq!(next["terminal"]["accounts"][0]["resolved_by"], "role");
}

#[test]
fn restart_keeps_the_tab_and_records_session_history() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let account = fixture.account();
    let project = fixture.project.clone();
    ok(fixture.write(
        "terminal.create",
        json!({"cwd":{"kind":"project","project_id":project}}),
    ));
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let args = fixture.start_args();
    failed(fixture.write("agent.start", args), "role_running", false);

    let result = fixture.relaunch(&first, "new", json!({}));
    let restarted = ok(result);
    fixture.assert_identity(&first, &restarted);
    assert_eq!(restarted["terminal"]["generation"], 2);
    assert_ne!(
        restarted["terminal"]["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    fixture.verify(&restarted, "startup");

    let replacement = ok(fixture.relaunch(
        &restarted,
        "new",
        json!({"client":"claude_code","model":"fixture-model","account_id":account}),
    ));
    fixture.assert_identity(&first, &replacement);
    assert_eq!(replacement["terminal"]["generation"], 3);
    assert_eq!(replacement["role"]["model"], "fixture-model");
    assert_eq!(
        replacement["terminal"]["accounts"][0]["resolved_by"],
        "explicit"
    );
    assert_eq!(
        replacement["terminal"]["accounts"][0]["account_id"],
        account
    );
    assert_eq!(
        replacement["role"]["history"][0]["id"],
        restarted["terminal"]["agent"]["session"]["id"]
    );
    assert_eq!(
        replacement["role"]["history"][1]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
}

#[test]
fn claude_statusline_model_follows_the_session_without_pinning_the_restart() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = &first["terminal"];

    for model in ["claude-haiku-5-5", "claude-sonnet-5-6"] {
        let payload = json!({
            "session_id": terminal["agent"]["session"]["id"],
            "model": {"id": model},
            "effort": {"level": "high"}
        });
        fixture.core.write(&mut *fixture.connection, &json!({
            "t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_statusline",
                "event":null,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
            },
        }));
        let bound = Instant::now() + BOUND;
        loop {
            let tabs = fixture.listed();
            let binding = &tabs[0]["agent"];
            if binding["observed_model"] == model {
                assert_eq!(binding.get("model"), Some(&Value::Null));
                assert_eq!(binding["effort"], "high");
                break;
            }
            assert!(
                Instant::now() < bound,
                "missing observed {model}: {binding}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    let restarted = ok(fixture.relaunch(&first, "new", json!({})));
    assert_eq!(restarted["role"].get("model"), Some(&Value::Null));
    assert_eq!(
        restarted["terminal"]["agent"].get("model"),
        Some(&Value::Null)
    );
    assert!(
        restarted["terminal"]["agent"]
            .get("observed_model")
            .is_none()
    );
}

#[test]
fn restart_distinguishes_omitted_settings_from_explicit_defaults() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let mut args = fixture.start_args();
    args["model"] = json!("fixture-model");
    args["effort"] = json!("high");
    let first = ok(fixture.write("agent.start", args));
    let kept = ok(fixture.relaunch(&first, "new", json!({})));
    assert_eq!(kept["role"]["model"], "fixture-model");
    assert_eq!(kept["role"]["effort"], "high");
    assert_eq!(kept["terminal"]["agent"]["model"], "fixture-model");
    assert_eq!(kept["terminal"]["agent"]["effort"], "high");

    let reset = ok(fixture.relaunch(&kept, "new", json!({"model": null, "effort": null})));
    assert_eq!(reset["role"].get("model"), Some(&Value::Null));
    assert_eq!(reset["role"].get("effort"), Some(&Value::Null));
    assert_eq!(reset["terminal"]["agent"].get("model"), Some(&Value::Null));
    assert_eq!(reset["terminal"]["agent"].get("effort"), Some(&Value::Null));
    let restarted = ok(fixture.relaunch(&reset, "new", json!({})));
    assert_eq!(restarted["role"].get("model"), Some(&Value::Null));
    assert_eq!(restarted["role"].get("effort"), Some(&Value::Null));
}

#[test]
fn model_options_follows_account_selection_without_starting_an_agent() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    fs::write(
        fixture.account_home.join("settings.json"),
        r#"{"model":"default-fixture"}"#,
    )
    .unwrap();
    let other_home = fixture.account_home.with_file_name("other-claude");
    fs::create_dir(&other_home).unwrap();
    fs::write(
        other_home.join("settings.json"),
        r#"{"model":"other-fixture"}"#,
    )
    .unwrap();
    let other = ok(fixture.write(
        "account.register",
        json!({
            "client":"claude_code","path":other_home,"kind":"subscription","label":"Other"
        }),
    ))["account"]["id"]
        .clone();

    let legacy = ok(fixture.read("account.model_options", json!({"client":"claude_code"})));
    assert_eq!(
        legacy,
        json!({"default_model":"default-fixture","models":[],"efforts":legacy["efforts"]})
    );
    assert!(
        legacy["efforts"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    );
    let legacy_other = ok(fixture.read(
        "account.model_options",
        json!({"client":"claude_code","account_id":other}),
    ));
    assert_eq!(
        legacy_other,
        json!({"default_model":"other-fixture","models":[],"efforts":legacy["efforts"]})
    );
    let refresh = json!({ "client": "claude_code", "account_id": other, "mode": "force" });
    let unnegotiated = fixture.read("account.model_options_refresh", refresh.clone());
    assert_eq!(unnegotiated["error"]["code"], "unknown_op");
    let mut conn = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fixture.core.write(&mut *conn, &greeting);
    assert_eq!(
        fixture.core.read(&mut *conn)["features"],
        greeting["features"]
    );
    let selected = ok(fixture.core.request(
        &mut *conn,
        10,
        "account.model_options",
        json!({ "client": "claude_code", "account_id": other }),
    ));
    assert_eq!(selected["default_model"], "other-fixture");
    let catalog = &selected["catalog"];
    assert_eq!(catalog["account_id"], other);
    assert_eq!(catalog["account_kind"], "subscription");
    assert_eq!(catalog["source"], "documented");
    assert_eq!(catalog["published_on"], Value::Null);
    assert_eq!(catalog["status"], "ready");
    assert_eq!(catalog["error"], Value::Null);
    assert_eq!(catalog["refreshable"], false);
    assert_eq!(catalog["fetched_at"], Value::Null);
    assert_eq!(catalog["stale_at"], Value::Null);
    assert_eq!(
        selected["models"],
        json!(
            ["opus", "sonnet", "haiku", "fable"]
                .map(|id| json!({"id": id, "output_micros_per_mtok": null, "efforts": null}))
        )
    );
    assert_eq!(selected["efforts"], legacy["efforts"]);
    assert_eq!(
        ok(fixture
            .core
            .request(&mut *conn, 11, "account.model_options_refresh", refresh)),
        selected,
    );
    assert_eq!(
        ok(fixture.core.request(
            &mut *conn,
            12,
            "account.model_options_refresh",
            json!({"client":"claude_code","account_id":other,"mode":"if_stale"}),
        )),
        selected,
    );
    let missing = ok(fixture.core.request(
        &mut *conn,
        13,
        "account.model_options",
        json!({"client":"antigravity"}),
    ));
    assert_eq!(missing["models"], json!([]));
    assert_eq!(missing["catalog"]["account_id"], Value::Null);
    assert_eq!(
        ok(fixture.read("account.model_options", json!({"client":"antigravity"}))),
        json!({"default_model":null,"models":[],"efforts":missing["efforts"]}),
    );
    assert!(fixture.listed().is_empty());
}

#[test]
fn codex_model_options_exclude_hidden_and_pricing_only_models() {
    struct CatalogueShells(Arc<dyn Shells>);

    impl Shells for CatalogueShells {
        fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
            let mut base = self.0.base_environment(refresh)?;
            for key in ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"] {
                base.env.remove(OsStr::new(key));
            }
            Ok(base)
        }

        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<PathBuf, PlatformError> {
            self.0.resolve_program(name, env)
        }

        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.0.default_shell()
        }

        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.0.available()
        }
    }

    let mut fixture = Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |_| {},
        None,
        |mut platform, machine, bin| {
            platform.shells = Arc::new(CatalogueShells(platform.shells));
            fs::create_dir_all(bin).unwrap();
            let program = bin.join("codex");
            fs::write(&program, b"fixture executable").unwrap();
            machine.register_program(
                program,
                Arc::new(|ctx, args| {
                    if args == ["--version"] {
                        ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
                    }
                }),
            );
            Core::start(platform, machine.another_instance())
        },
    );
    let home = fixture.account_home.with_file_name(".codex");
    fs::create_dir(&home).unwrap();
    let catalogue = json!({
        "client_version": "0.178.0",
        "identity": "synthetic-api-scope",
        "fetched_at": "2026-12-10T15:37:00Z",
        "models": [
        {"slug":"gpt-6.2-sol","visibility":"list","supported_in_api":true,
         "supported_reasoning_levels":[{"effort":"xhigh"},{"effort":"persistent"}]},
        {"slug":"hidden-fixture","visibility":"hide","supported_in_api":true},
        {"slug":"a-second-visible-fixture","visibility":"list","supported_in_api":true},
        {"slug":"subscription-only-fixture","visibility":"list","supported_in_api":false},
    ]});
    fs::write(home.join("models_cache.json"), catalogue.to_string()).unwrap();
    let registered = ok(fixture.write(
        "account.register",
        json!({"client":"codex","path":home,"kind":"api_key"}),
    ));
    fixture.db().execute(
        "UPDATE accounts SET sign_in=json_set(sign_in, '$.state', 'signed_in', '$.method', 'apiKey') WHERE id=?1",
        [registered["account"]["id"].as_str().unwrap()],
    ).unwrap();
    let options = ok(fixture.read("account.model_options", json!({"client":"codex"})));
    let models = options["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["id"], "gpt-6.2-sol");
    assert_eq!(models[0]["efforts"], json!(["xhigh", "persistent"]));
    assert_eq!(models[1]["id"], "a-second-visible-fixture");

    fs::write(
        home.join("config.toml"),
        "model_catalog_json = 'catalogue.json'\nmodel = 'custom-fixture'\n",
    )
    .unwrap();
    fs::write(
        home.join("catalogue.json"),
        r#"{"models":[{"slug":"custom-fixture","visibility":"list","supported_in_api":true}]}"#,
    )
    .unwrap();
    let options = ok(fixture.read("account.model_options", json!({"client":"codex"})));
    assert_eq!(options["default_model"], "custom-fixture");
    assert_eq!(options["models"].as_array().unwrap().len(), 1);
    assert_eq!(options["models"][0]["id"], "custom-fixture");
}

#[test]
fn dialogue_waits_for_the_first_message_in_a_verified_claude_session() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify_with_transcript_state(&first, "startup", false);
    let transcript = fixture.transcript(&first);
    assert!(!transcript.exists());
    let args = json!({"terminal_id": first["terminal"]["id"]});
    let empty = ok(fixture.read("dialogue.read", args.clone()));
    assert_eq!(empty["state"], "available");
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["size"], 0);
    let line = json!({"type":"user","message":{"content":"First message"}});
    fs::write(transcript, format!("{line}\n")).unwrap();
    let visible = ok(fixture.read("dialogue.read", args));
    assert_eq!(visible["items"][0]["text"], "First message");
}

#[test]
fn removing_a_role_closes_only_its_tab() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let project = fixture.project.clone();
    let shell = ok(fixture.write(
        "terminal.create",
        json!({"cwd":{"kind":"project","project_id":project}}),
    ));
    let role = fixture.start();
    let before = fixture.listed().len();
    ok(fixture.write("role.remove", json!({"role_id":role["role"]["id"]})));
    assert_eq!(fixture.listed().len(), before - 1);
    assert_eq!(fixture.listed()[0]["id"], shell["terminal"]["id"]);
    assert_eq!(ok(fixture.read("role.list", json!({})))["roles"], json!([]));
}

#[test]
fn replacing_the_vendor_keeps_the_tab_and_the_prior_binding() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let stopped = ok(fixture.write("agent.stop", target(&first)));
    let previous = "01940000-0000-7000-8000-000000000001";
    // Stand in for a role created by the later Codex adapter.
    fixture.db().execute(
        "UPDATE roles SET client='codex', session=json_set(session, '$.client', 'codex', '$.id', ?1) WHERE id=?2",
        params![previous, first["role"]["id"].as_str().unwrap()],
    ).unwrap();
    let replacement = ok(fixture.relaunch(&stopped, "new", json!({"client":"claude_code"})));
    fixture.assert_identity(&first, &replacement);
    assert_eq!(replacement["role"]["client"], "claude_code");
    assert_eq!(replacement["role"]["history"][0]["client"], "codex");
    assert_eq!(replacement["role"]["history"][0]["id"], previous);
}

#[test]
fn role_settings_are_private() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    let settings = fixture.settings(&first);
    assert!(settings.is_file());
    if let Some(mode) = unix_mode(&settings) {
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn role_settings_are_removed_after_proven_exit() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    let settings = fixture.settings(&first);
    ok(fixture.write("agent.stop", target(&first)));
    assert!(!settings.parent().unwrap().exists());
}

#[test]
fn generic_terminal_mutations_refuse_role_tabs() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    for op in ["terminal.close", "terminal.respawn"] {
        failed(
            fixture.write(
                op,
                json!({
                    "terminal_id":first["terminal"]["id"],"expect_generation":1,
                }),
            ),
            "role_tab",
            false,
        );
    }
    let mut legacy = fixture.core.connect();
    fixture.core.greet(&mut *legacy);
    let listed = ok(fixture
        .core
        .request(&mut *legacy, 12, "terminal.list", json!({})));
    assert!(listed["terminals"][0].get("agent").is_none());
    fixture.core.write(
        &mut *legacy,
        &json!({
            "t":"req","id":13,"op":"terminal.close","op_id":Uuid::now_v7(),
            "args":{"terminal_id":first["terminal"]["id"],"expect_generation":1}
        }),
    );
    failed(fixture.core.read(&mut *legacy), "conflict", false);
}

#[test]
fn resume_after_clean_stop_reuses_the_tab() {
    let mut fixture = Fixture::with_stop_record(
        FakeContainment::Cgroup,
        Some(super::usage::row("on-stop", 11)),
    );
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let stop_id = Uuid::now_v7();
    let stopped = ok(fixture.write_id("agent.stop", target(&first), stop_id));
    assert_eq!(stopped["terminal"]["state"], "exited");
    assert_eq!(stopped["terminal"]["survivors"], "none");
    assert_eq!(
        stopped["terminal"]["agent"]["usage"]["input_tokens"], 11,
        "stop did not drain the last response before replying"
    );
    assert_eq!(
        ok(fixture.write_id("agent.stop", target(&first), stop_id)),
        stopped
    );

    let resumed = ok(fixture.relaunch(&stopped, "resume", json!({})));
    fixture.assert_identity(&first, &resumed);
    assert_eq!(resumed["terminal"]["generation"], 2);
    assert_eq!(
        resumed["terminal"]["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    fixture.verify(&resumed, "resume");
    let role = first["role"]["id"].clone();
    let usage = ok(fixture.read(
        "agent.usage",
        json!({"from":"2026-12-09T08:00:00.000Z","role_id":role}),
    ));
    assert_eq!(usage["buckets"].as_array().unwrap().len(), 1);
    assert_eq!(usage["buckets"][0]["account_id"], account);
    assert_eq!(usage["buckets"][0]["generation"], 1);
    assert!(fixture.listed()[0]["agent"]["usage"].is_null());
}

#[test]
fn a_usage_only_change_publishes_role_and_terminal_totals() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let mut subscriber = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents"]);
    fixture.core.write(&mut *subscriber, &greeting);
    assert_eq!(fixture.core.read(&mut *subscriber)["t"], "welcome");
    let subscribed = fixture.core.request(
        &mut *subscriber,
        20,
        "events.subscribe",
        json!({"topics":["roles"],"project_id":fixture.project}),
    );
    assert_eq!(subscribed["ok"], true, "{subscribed}");

    super::usage::append(
        &fixture.transcript(&first),
        super::usage::row("live-usage", 23),
    );
    let event = fixture.core.read(&mut *subscriber);
    assert_eq!(event["name"], "role.updated", "{event}");
    assert_eq!(event["data"]["role"]["state"], "waiting_input");
    let expected = json!({"input_tokens":23,"cache_read_tokens":4,"cache_write_tokens":3,"output_tokens":5,"reasoning_tokens":null});
    assert_eq!(
        event["data"]["role"]["usage"], expected,
        "role.updated omitted current generation totals"
    );
    assert_eq!(fixture.listed()[0]["agent"]["usage"], expected);
    assert_eq!(
        ok(fixture.read("role.list", json!({})))["roles"][0]["usage"],
        expected
    );
}

#[test]
fn usage_pages_by_the_full_key_inside_the_requested_scope_and_hours() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let role = Uuid::now_v7().to_string();
    let terminal = Uuid::now_v7().to_string();
    let other_terminal = Uuid::now_v7().to_string();
    let other_role = Uuid::now_v7().to_string();
    let other_project = Uuid::now_v7().to_string();
    let hour = chrono::DateTime::parse_from_rfc3339("2026-12-09T08:00:00.000Z")
        .unwrap()
        .timestamp_millis();
    let db = fixture.db();
    db.execute(
        "WITH RECURSIVE records(n) AS (VALUES (0) UNION ALL SELECT n + 1 FROM records WHERE n < 10000)
         INSERT INTO usage_buckets
           (terminal_id,generation,session_id,model,hour,project_id,role_id,client,
            input_tokens,cache_read_tokens,cache_write_tokens,output_tokens,source)
         SELECT ?1, 1 + n/1000, CASE WHEN n/100%10 = 0 THEN '' ELSE printf('session-%d', n/100%10) END,
            CASE WHEN n%100 = 0 THEN '' ELSE printf('model-%02d', n%100) END,
            ?2, ?3, ?4, 'claude_code', n, 0, 0, 0, 'transcript' FROM records",
        params![terminal, hour, fixture.project, role],
    ).unwrap();
    for (project, role, hour, generation) in [
        (&fixture.project, &other_role, hour, 1),
        (&other_project, &role, hour, 2),
        (&fixture.project, &role, hour + 3_600_000, 3),
        (&fixture.project, &role, hour - 3_600_000, 4),
    ] {
        db.execute(
            "INSERT INTO usage_buckets (terminal_id,generation,hour,project_id,role_id,client,
                 input_tokens,cache_read_tokens,cache_write_tokens,output_tokens,source)
             VALUES (?1,?2,?3,?4,?5,'claude_code',90000,0,0,0,'transcript')",
            params![other_terminal, generation, hour, project, role],
        )
        .unwrap();
    }
    let mut args = json!({"project_id":fixture.project,"role_id":role,
        "from":"2026-12-09T08:00:00.000Z","to":"2026-12-09T09:00:00.000Z"});
    let mut counts = Vec::new();
    for page_number in 0..3 {
        let page = ok(fixture.read("agent.usage", args.clone()));
        let buckets = page["buckets"].as_array().unwrap();
        assert!(buckets.len() <= 10_000);
        if page_number == 0 {
            assert!(page["next"].is_object(), "the first page needs a cursor");
            assert!(buckets[0]["model"].is_null() && buckets[0]["session_id"].is_null());
        }
        counts.extend(
            buckets
                .iter()
                .map(|b| b["tokens"]["input_tokens"].as_u64().unwrap()),
        );
        let last = buckets.last().unwrap();
        if page["next"].is_null() {
            break;
        }
        assert_eq!(
            page["next"],
            json!({"hour":last["hour"],"terminal_id":last["terminal_id"],
            "generation":last["generation"],"session_id":last["session_id"].as_str().unwrap_or_default(),
            "model":last["model"].as_str().unwrap_or_default()})
        );
        args["after"] = page["next"].clone();
    }
    assert_eq!(
        counts.len(),
        10_001,
        "paging crossed the scope or lost buckets"
    );
    assert!(
        counts.into_iter().eq(0..=10_000),
        "same-hour paging repeated or reordered buckets"
    );

    let unscoped = ok(fixture.read("agent.usage", json!({"from":"2026-12-09T09:00:00.000Z"})));
    assert_eq!(unscoped["buckets"].as_array().unwrap().len(), 1);
    assert_eq!(unscoped["buckets"][0]["terminal_id"], other_terminal);
    assert!(unscoped["next"].is_null());
}

#[test]
fn resume_rechecks_the_lease_after_stopping_the_generation() {
    let mut fixture = Fixture::new(FakeContainment::Session);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let failed_resume = fixture.relaunch(&first, "resume", json!({}));
    assert_eq!(
        failed(failed_resume, "not_resumable", true),
        json!({"reason":"lease_held"})
    );
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["id"], first["terminal"]["id"]);
    assert_eq!(tab["state"], "exited");
    assert_eq!(tab["generation"], 1);
    assert_eq!(tab["survivors"], "possible");
    assert_eq!(tab["agent"]["session"]["resumable"], false);
    assert!(
        tab["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("lease_held"))
    );
    assert!(fixture.settings(&first).is_file());
    let retry = fixture.relaunch(&first, "resume", json!({}));
    assert_eq!(
        failed(retry, "not_resumable", false),
        json!({"reason":"lease_held"})
    );
    let new = ok(fixture.relaunch(&first, "new", json!({})));
    fixture.verify(&new, "startup");
    fixture.assert_identity(&first, &new);
}

#[test]
fn wait_timeout_leaves_the_running_generation_untouched() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let timeout = fixture.relaunch(&first, "new", json!({"wait_ms":25}));
    failed(timeout, "not_idle", true);
    fixture.assert_identity(&first, &first);
    assert_eq!(fixture.listed()[0]["state"], "running");
}

#[test]
fn crash_recovers_the_role_tab_and_keeps_the_unproven_lease() {
    let mut fixture = Fixture::new(FakeContainment::Session);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fixture.recover(&first, false, || {});
    let tab = fixture.listed().remove(0);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    assert_eq!(tab["state"], "lost");
    assert_eq!(tab["exit"]["reason"], "core_crash");
    assert_eq!(
        tab["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    assert_eq!(tab["agent"]["session"]["resumable"], false);
    assert_eq!(tab["survivors"], "possible");
    let resume = fixture.relaunch(&first, "resume", json!({}));
    assert_eq!(
        failed(resume, "not_resumable", false),
        json!({"reason":"lease_held"})
    );
}

#[test]
fn reboot_recovers_the_role_tab_and_releases_the_lease() {
    let mut fixture = Fixture::new(FakeContainment::Session);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let transcript = fixture.transcript(&first);
    fixture.recover(&first, true, || {
        super::usage::append(&transcript, super::usage::row("unobserved-tail", 11))
    });
    let tab = fixture.listed().remove(0);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    assert_eq!(tab["state"], "lost");
    assert_eq!(tab["exit"]["reason"], "reboot");
    assert_eq!(tab["agent"]["session"]["resumable"], true);
    assert_eq!(tab["survivors"], "none");
    assert!(
        tab["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("usage_unreadable"))
    );
    let resumed = ok(fixture.relaunch(&first, "resume", json!({})));
    fixture.assert_identity(&first, &resumed);
    fixture.verify(&resumed, "resume");
    assert!(
        !fixture.listed()[0]["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("usage_unreadable")),
        "a lost tail belongs to the generation that lost it"
    );
}

#[path = "wait.rs"]
mod wait;

#[path = "mail.rs"]
mod mail;

#[test]
fn folder_trust_updates_only_the_project_and_worktree_in_the_selected_claude_home() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account_home = fixture.account_home.with_file_name("isolated-claude");
    fs::create_dir_all(fixture.account_home.join("projects/fixture")).unwrap();
    fixture.account();
    let trust = fixture.account_home.join(".claude.json");
    let source = "{\r\n    \"projects\": { \"/unrelated\": {\"hasTrustDialogAccepted\":false} },\r\n    \"fixture\": [1, 2]\r\n}\r\n";
    fs::write(&trust, source).unwrap();
    let first = fixture.start();
    let project = first["terminal"]["cwd"].as_str().unwrap();
    let first_text = fs::read_to_string(&trust).unwrap();
    let first_config: Value = serde_json::from_str(&first_text).unwrap();
    assert_eq!(
        first_config["projects"][project]["hasTrustDialogAccepted"],
        true
    );
    assert!(first_text.contains("\"/unrelated\": {\"hasTrustDialogAccepted\":false}"));
    assert!(first_text.ends_with(",\r\n    \"fixture\": [1, 2]\r\n}\r\n"));
    fixture.verify(&first, "startup");
    assert_eq!(fixture.listed()[0]["agent"]["state"], "waiting_input");
    let stopped = ok(fixture.write("agent.stop", target(&first)));
    let restarted = ok(fixture.relaunch(&stopped, "new", json!({})));
    assert_eq!(fs::read_to_string(&trust).unwrap(), first_text);
    ok(fixture.write("agent.stop", target(&restarted)));

    let worktree = fixture
        .account_home
        .parent()
        .unwrap()
        .join(".worktrees/fixture/branch");
    fs::create_dir_all(&worktree).unwrap();
    let worktree_id = Uuid::now_v7().to_string();
    let machine = fixture.machine.another_instance();
    let canonical = machine.paths.canonicalize(&worktree).unwrap();
    fixture.db().execute(
        "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, state, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?3, 'sibling', 'ade', 'ready', 1, 1)",
        params![worktree_id, fixture.project, canonical.as_str()],
    ).unwrap();
    let mut args = fixture.start_args();
    args["cwd"] = json!({"kind":"worktree","worktree_id":worktree_id});
    let worktree_role = ok(fixture.write("agent.start", args));
    assert_eq!(worktree_role["terminal"]["cwd"], canonical.as_str());
    let after_worktree = fs::read_to_string(&trust).unwrap();
    let config: Value = serde_json::from_str(&after_worktree).unwrap();
    assert_eq!(
        config["projects"][canonical.as_str()]["hasTrustDialogAccepted"],
        true
    );
    assert_eq!(
        config["projects"][project],
        first_config["projects"][project]
    );

    let outside = fixture.account_home.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    ok(fixture.write(
        "terminal.create",
        json!({"cwd":{"kind":"path","path":outside}}),
    ));
    assert_eq!(fs::read_to_string(&trust).unwrap(), after_worktree);
    assert!(
        !fixture
            .account_home
            .parent()
            .unwrap()
            .join(".claude.json")
            .exists()
    );
}

#[test]
fn folder_trust_off_persists_and_a_claude_exit_without_session_end_is_recorded() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    assert_eq!(
        ok(fixture.read("core.status", json!({})))["skip_folder_trust"],
        true
    );
    assert_eq!(
        ok(fixture.read("core.set_folder_trust", json!({"skip_folder_trust":false})))["skip_folder_trust"],
        false
    );
    fixture.core.stop(&mut *fixture.connection);
    let (core, connection) = connect(
        fixture.machine.another_instance(),
        &fixture.machine,
        &fixture.bin,
    );
    fixture.core = core;
    fixture.connection = connection;
    assert_eq!(
        ok(fixture.read("core.status", json!({})))["skip_folder_trust"],
        false
    );

    let trust = fixture.account_home.with_file_name(".claude.json");
    // The question at the registration left one here. This client was never told to trust a folder.
    let _ = fs::remove_file(&trust);
    let (sent, prompt) = std::sync::mpsc::channel();
    let config = trust.clone();
    fixture.machine.register_program(
        fixture.bin.join("claude"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                return;
            }
            let untrusted = !config.exists();
            sent.send(untrusted).unwrap();
            if untrusted {
                process
                    .write_out(b"Trust this folder?\nHook cancelled\n")
                    .unwrap();
                process.exit(23);
            }
        }),
    );
    let start = fixture.start();
    assert!(
        prompt.recv_timeout(BOUND).unwrap(),
        "ADE suppressed the fake trust prompt"
    );
    assert!(!trust.exists());
    let terminal = start["terminal"]["id"].as_str().unwrap();
    let deadline = Instant::now() + BOUND;
    let exited = loop {
        if let Some(tab) = fixture
            .listed()
            .into_iter()
            .find(|tab| tab["id"] == terminal && tab["state"] == "exited")
        {
            break tab;
        }
        assert!(Instant::now() < deadline, "PTY exit was not recorded");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(exited["agent"]["state"], "ended");
    assert_eq!(exited["exit"]["reason"], "exited");
    assert_eq!(exited["exit"]["status"]["code"], 23);
    let ended: (String, i64) = fixture
        .db()
        .query_row(
            "SELECT end_reason, ended_at FROM generations WHERE terminal_id=?1 AND n=1",
            [terminal],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(ended.0, "exited");
    assert!(ended.1 > 0);
}

#[test]
fn antigravity_role_trust_merges_into_its_launch_settings() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let home = fixture
        .account_home
        .parent()
        .unwrap()
        .join(".gemini/antigravity-cli");
    fs::create_dir_all(&home).unwrap();
    let settings = home.join("settings.json");
    let other_workspace = home.join("other-workspace");
    let original = json!({"trustedWorkspaces":[other_workspace],"fixture":42});
    fs::write(&settings, original.to_string()).unwrap();
    let program = fixture.bin.join("agy");
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(&program, "").unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    fixture.machine.register_program(
        program,
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                process
                    .write_out(include_bytes!("../antigravity/usage/recorded.json"))
                    .unwrap();
            } else if let Some(pair) = args.windows(2).find(|pair| pair[0] == "--settings") {
                send.send(fs::read_to_string(&pair[1]).unwrap()).unwrap();
                let _ = process.sleep(Duration::from_secs(60));
            }
        }),
    );
    let account = ok(fixture.write(
        "account.register",
        json!({
            "client":"antigravity","path":home,"kind":"subscription","label":"Fixture",
        }),
    ))["account"]["id"]
        .clone();
    let mut args = fixture.start_args();
    args["client"] = json!("antigravity");
    args["account_id"] = account;
    let role = ok(fixture.write("agent.start", args));
    let launch: Value = serde_json::from_str(&receive.recv_timeout(BOUND).unwrap()).unwrap();
    assert_eq!(
        launch["trustedWorkspaces"],
        json!([other_workspace, role["terminal"]["cwd"]])
    );
    assert!(launch["statusLine"].is_object());
    assert_eq!(fs::read_to_string(settings).unwrap(), original.to_string());
}

/// Event: the person's Antigravity is older than the versions that ADE can resume, or an update took
/// it back, and they resume a working agent. Nothing of the agent stops (ADE-644).
#[test]
fn an_antigravity_too_old_to_resume_leaves_the_agent_running() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let home = fixture
        .account_home
        .parent()
        .unwrap()
        .join(".gemini/antigravity-cli");
    fs::create_dir_all(&home).unwrap();
    let program = fixture.bin.join("agy");
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(&program, "").unwrap();
    let version = Arc::new(Mutex::new("1.5.32"));
    let (send, launches) = std::sync::mpsc::channel();
    fixture.machine.register_program(program, {
        let version = version.clone();
        Arc::new(move |process, args| {
            if args == ["--version"] {
                let version = *version.lock().unwrap();
                process
                    .write_out(format!("{version}\n").as_bytes())
                    .unwrap();
            } else if args == ["usage", "--json"] {
                process
                    .write_out(include_bytes!("../antigravity/usage/recorded.json"))
                    .unwrap();
            } else {
                send.send(args).unwrap();
                let _ = process.sleep(Duration::from_secs(60));
            }
        })
    });
    let account = json!({"client":"antigravity","path":home,"kind":"subscription"});
    let account = ok(fixture.write("account.register", account))["account"]["id"].clone();
    let mut args = fixture.start_args();
    args["client"] = json!("antigravity");
    args["account_id"] = account;
    let first = ok(fixture.write("agent.start", args));
    let launch: Vec<String> = launches.recv_timeout(BOUND).unwrap();
    assert!(launch.contains(&"--add-dir".into()), "{launch:?}");

    // The session is proven and has its record, so nothing but the version stands in the way.
    let id = Uuid::now_v7().to_string();
    let logs = home.join("brain").join(&id).join(".system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("transcript.jsonl"), "").unwrap();
    let payload = json!({"conversationId": id, "rootConversationId": id});
    let report = json!({
        "terminal_id":first["terminal"]["id"],"generation":1,"source":"antigravity_hook",
        "event":"SessionStart","payload_bytes":payload.to_string().len(),"payload":payload,
        "truncated":false,
    });
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"ntf","op":"adapter.report","args":report}),
    );
    let bound = Instant::now() + BOUND;
    while fixture.listed()[0]["agent"]["session"]["resumable"] != true {
        assert!(Instant::now() < bound, "{:?}", fixture.listed());
        std::thread::sleep(Duration::from_millis(10));
    }

    *version.lock().unwrap() = "1.5.31";
    let refused = fixture.relaunch(&first, "resume", json!({}));
    assert_eq!(
        refused["error"]["message"],
        "The session was not resumed: the Antigravity version is too old or unknown. Update \
         Antigravity and start a new session."
    );
    assert_eq!(
        failed(refused, "not_resumable", false),
        json!({"reason":"client_too_old","client":"antigravity"})
    );
    let tab = fixture.listed().remove(0);
    assert_eq!(
        (&tab["state"], &tab["generation"]),
        (&json!("running"), &json!(1))
    );
    assert!(launches.try_recv().is_err(), "nothing else was started");

    // A new session starts, without what an old client cannot take, and says that it is old.
    let new = ok(fixture.relaunch(&first, "new", json!({})));
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert!(!launch.contains(&"--add-dir".into()), "{launch:?}");
    let notes = new["terminal"]["agent"]["notes"].as_array().unwrap();
    assert!(notes.contains(&json!("unsupported_version")), "{notes:?}");

    // After the update the same agent gets everything again.
    *version.lock().unwrap() = "1.5.32";
    ok(fixture.relaunch(&new, "new", json!({})));
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert!(launch.contains(&"--add-dir".into()), "{launch:?}");
}

/// Event: the person's Claude Code is older than the versions that ADE can resume or its version
/// could not be read, or they switched its hooks off, and they restart a working agent (ADE-654).
#[test]
fn a_claude_that_cannot_resume_says_why_and_leaves_the_agent_running() {
    for (version, settings, reason, message) in [
        (
            "2.1.233",
            "{}",
            "client_too_old",
            "The session was not resumed: the Claude Code version is too old or unknown. Update \
             Claude Code and try again.",
        ),
        (
            "2.1.341",
            r#"{"disableAllHooks": true}"#,
            "hooks_disabled",
            "The session was not resumed: hooks are switched off in the Claude Code settings, and \
             without them adehq cannot see what the agent does. Switch them on and try again.",
        ),
    ] {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        fixture.account();
        let first = fixture.start();
        fixture.verify(&first, "startup");
        answers_version(&fixture, "claude", version);
        fs::write(fixture.account_home.join("settings.json"), settings).unwrap();
        let refused = fixture.relaunch(&first, "resume", json!({}));
        assert_eq!(refused["error"]["message"], message);
        assert_eq!(
            failed(refused, "not_resumable", false),
            json!({"reason":reason,"client":"claude_code"})
        );
        let tab = fixture.listed().remove(0);
        assert_eq!(
            (&tab["state"], &tab["generation"]),
            (&json!("running"), &json!(1))
        );
    }
}

/// From now on the client answers `--version` with this one.
fn answers_version(fixture: &Fixture, client: &str, version: &'static str) {
    fixture.machine.register_program(
        fixture.bin.join(client),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process
                    .write_out(format!("{version}\n").as_bytes())
                    .unwrap();
            } else if args == ["usage", "--json"] {
                process
                    .write_out(include_bytes!("../antigravity/usage/recorded.json"))
                    .unwrap();
            } else {
                let _ = process.sleep(Duration::from_secs(60));
            }
        }),
    );
}

/// Event: the person has an older Antigravity and uses it with a key or with Google Cloud, and
/// starts an agent on their subscription (ADE-654).
#[test]
fn an_old_antigravity_that_its_settings_lead_off_the_subscription_says_so() {
    let provider = json!({"modelProvider":"gemini"});
    let cloud = json!({"userSettings":{"enableAdc":true}});
    for (settings, config, routes) in [
        (&provider, &json!({}), json!(["model_provider"])),
        (&json!({}), &cloud, json!(["google_cloud"])),
        (&provider, &cloud, json!(["model_provider", "google_cloud"])),
    ] {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        let gemini = fixture.account_home.parent().unwrap().join(".gemini");
        let home = gemini.join("antigravity-cli");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(gemini.join("config")).unwrap();
        fs::write(home.join("settings.json"), settings.to_string()).unwrap();
        fs::write(gemini.join("config/config.json"), config.to_string()).unwrap();
        fs::create_dir_all(&fixture.bin).unwrap();
        fs::write(fixture.bin.join("agy"), "").unwrap();
        answers_version(&fixture, "agy", "1.5.31");
        let account = json!({"client":"antigravity","path":home,"kind":"subscription"});
        let account = ok(fixture.write("account.register", account))["account"]["id"].clone();
        let mut args = fixture.start_args();
        args["client"] = json!("antigravity");
        args["account_id"] = account;
        let refused = fixture.write("agent.start", args);
        assert_eq!(
            failed(refused, "unsupported", false),
            json!({
                "what":"billing_route","reason":"billing_route","client":"antigravity",
                "routes":routes,"min_version":"1.5.32",
            })
        );
        assert!(fixture.listed().is_empty(), "no tab is left behind");
    }
}
