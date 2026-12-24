//! Manual Codex moves through account.move with a fake interactive client and app-server.

use ade_core::homes::{codex_hooks, manifest::ManifestStore};
use ade_platform::fake::{Event, ProcCtx};
use chrono::{SecondsFormat, Utc};

use super::*;

const SESSION_ID: &str = "00000000-0000-7000-8000-000000000137";
const LAUNCH_HOOKS: [&str; 3] = ["session_start", "permission_request", "user_prompt_submit"];

#[cfg(feature = "test-loopback")]
struct CodexProcesses {
    machine: Arc<FakeHandle>,
    program: PathBuf,
    interactive: Arc<Mutex<Vec<u32>>>,
}

#[cfg(feature = "test-loopback")]
impl ade_core::homes::codex_process::Procs for CodexProcesses {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        (self.interactive.lock().unwrap().contains(&pid) && self.machine.identity_of(pid).is_some())
            .then(|| self.program.clone())
    }

    fn children(&self, _: u32) -> Vec<u32> {
        Vec::new()
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        self.machine.identity_of(pid)?.started.parse().ok()
    }
}

struct MoveFixture {
    fixture: Fixture,
    source: Value,
    target: Value,
    started: Value,
    launches: mpsc::Receiver<(Environment, Vec<String>)>,
    target_method: Arc<Mutex<Option<&'static str>>>,
}

impl MoveFixture {
    fn new(source_used: u8, old_source: bool, old_target: bool) -> Self {
        Self::with_native_target(source_used, old_source, old_target, true)
    }

    fn with_native_target(
        source_used: u8,
        old_source: bool,
        old_target: bool,
        native_target: bool,
    ) -> Self {
        Self::build(
            source_used,
            (old_source, old_target),
            native_target,
            "codex-cli 0.177.0",
        )
    }

    /// Both accounts at a reached limit of the source, with a Codex that prints `version`.
    fn on(version: &'static str) -> Self {
        Self::build(100, (false, false), true, version)
    }

    fn build(
        source_used: u8,
        (old_source, old_target): (bool, bool),
        #[cfg_attr(not(feature = "test-loopback"), allow(unused_variables))] native_target: bool,
        version: &'static str,
    ) -> Self {
        let configure = |config: &mut FakeConfig| {
            let dir = config.root.join("ade/config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("config.toml"), "move_confirm_ms = 1000\n").unwrap();
        };
        #[cfg(feature = "test-loopback")]
        let interactive = Arc::new(Mutex::new(Vec::new()));
        #[cfg(feature = "test-loopback")]
        let mut fixture = Fixture::with_core(FakeContainment::Cgroup, None, configure, None, {
            let interactive = interactive.clone();
            move |platform, machine, bin| {
                let processes = Arc::new(CodexProcesses {
                    machine: machine.clone(),
                    program: bin.join("codex"),
                    interactive,
                });
                Core::start_with(platform, machine.another_instance(), move |platform| {
                    ade_core::supervisor::run_with_codex_processes(platform, processes)
                })
            }
        });
        #[cfg(not(feature = "test-loopback"))]
        let mut fixture = Fixture::with_config(FakeContainment::Cgroup, None, configure);
        let program = fixture.bin.join("codex");
        fs::create_dir_all(&fixture.bin).unwrap();
        // The default build uses a script marker so the launch probe skips the
        // native process lookup for the fake PID.
        let launcher = if cfg!(feature = "test-loopback") {
            ""
        } else {
            "#!/bin/sh\n"
        };
        fs::write(&program, launcher).unwrap();
        let (send, launches) = mpsc::channel();
        let source_home = Arc::new(Mutex::new(None::<PathBuf>));
        let target_method = Arc::new(Mutex::new(Some("chatgpt")));
        let homes = source_home.clone();
        let method = target_method.clone();
        fixture.machine.register_program(
            &program,
            Arc::new(move |ctx, args| {
                let home = ctx
                    .environment()
                    .get(OsStr::new("CODEX_HOME"))
                    .map(PathBuf::from);
                let source = home.is_some() && home == *homes.lock().unwrap();
                if args == ["--version"] {
                    ctx.write_out(format!("{version}\n").as_bytes()).unwrap();
                } else if args.last().is_some_and(|last| last == "app-server") {
                    let method = if source {
                        Some("chatgpt")
                    } else {
                        *method.lock().unwrap()
                    };
                    let used = if source { source_used } else { 25 };
                    serve(&ctx, used, method, home.as_deref());
                } else {
                    if !source && let Some(home) = &*homes.lock().unwrap() {
                        let _ = fs::rename(home.join(FALLS_SILENT), home.join(SAYS_NOTHING));
                    }
                    #[cfg(feature = "test-loopback")]
                    if source || native_target {
                        interactive.lock().unwrap().push(ctx.pid());
                    }
                    send.send((ctx.environment().clone(), args)).unwrap();
                    if version.ends_with("asks") {
                        ask_about_hooks(&ctx, &home.unwrap());
                    }
                    let _ = ctx.sleep(Duration::from_secs(60));
                }
            }),
        );
        let source = create(&mut fixture, "Codex source", old_source);
        let target = create(&mut fixture, "Codex target", old_target);
        *source_home.lock().unwrap() = Some(home(&source));
        let mut args = fixture.start_args();
        args["client"] = json!("codex");
        args["account_id"] = source["id"].clone();
        let started = ok(fixture.write("agent.start", args));
        Self {
            fixture,
            source,
            target,
            started,
            launches,
            target_method,
        }
    }

    fn rollout(&self, event: Value) {
        let dir = home(&self.source).join("sessions/2026/12/12");
        fs::create_dir_all(&dir).unwrap();
        let meta =
            json!({"type":"session_meta","payload":{"id":SESSION_ID,"model_provider":"openai"}});
        let row = json!({
            "type":"event_msg","timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            "payload":event,
        });
        fs::write(
            dir.join(format!("rollout-2026-12-12T00-00-00-{SESSION_ID}.jsonl")),
            format!("{meta}\n{row}\n"),
        )
        .unwrap();
    }

    fn tab(&self) -> &Value {
        &self.started["terminal"]["id"]
    }

    // Seed the durable SessionStart binding only for the source, which has already run a turn.
    fn verified(&mut self) {
        // The monitor and launch probe can both save the pending binding. Wait for
        // their commits before seeding the binding through another connection.
        poll("Codex startup state to be recorded", || {
            let agent = &self.fixture.listed()[0]["agent"];
            let hooks_pending = agent["notes"]
                .as_array()
                .is_some_and(|notes| notes.iter().any(|note| note == "hooks_pending"));
            (agent["state"] == "unknown" && hooks_pending).then_some(())
        });
        let at = (Utc::now() - chrono::TimeDelta::seconds(5))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let session = json!({
            "client":"codex","id":SESSION_ID,"bound_by":"launch","bound_at":at,
            "verification":"verified","resumable":false,
        });
        let mut db = self.fixture.db();
        let tx = db.transaction().unwrap();
        assert_eq!(
            tx.execute(
                "UPDATE generations SET launch = json_set(launch,
                '$.adapter.binding.session', json(?2),
                '$.adapter.leased_sessions', json(?3))
             WHERE terminal_id = ?1 AND n = 1",
                params![
                    self.tab().as_str(),
                    session.to_string(),
                    json!([SESSION_ID]).to_string()
                ],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            tx.execute(
                "UPDATE roles SET session = ?2 WHERE id = ?1",
                params![self.started["role"]["id"].as_str(), session.to_string()],
            )
            .unwrap(),
            1
        );
        tx.commit().unwrap();
        poll("verified Codex session binding", || {
            let session = &self.fixture.listed()[0]["agent"]["session"];
            (session["id"] == SESSION_ID && session["verification"] == "verified").then_some(())
        });
    }

    fn request(&mut self) -> Value {
        self.fixture.write(
            "account.move",
            json!({
                "terminal_id":self.started["terminal"]["id"],"expect_generation":1,
                "to_account_id":self.target["id"],
            }),
        )
    }

    fn refused(&mut self, reason: &str) {
        let details = failed(self.request(), "move_not_supported", false);
        assert_eq!(details["reason"], reason);
        self.still_running();
    }

    fn still_running(&mut self) {
        self.launches.recv_timeout(BOUND).unwrap();
        assert!(self.launches.try_recv().is_err());
        let tabs = self.fixture.listed();
        assert_eq!(tabs[0]["state"], "running");
        assert_eq!(tabs[0]["generation"], 1);
        assert_eq!(tabs[0]["accounts"][0]["account_id"], self.source["id"]);
        let moves: i64 = self
            .fixture
            .db()
            .query_row("SELECT COUNT(*) FROM account_moves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(moves, 0);
    }

    fn at_limit(&mut self) {
        self.verified();
        self.rollout(json!({
            "type":"task_complete","turn_id":"fixture-turn",
            "error":{"message":"Fixture limit","codex_error_info":"usage_limit_exceeded"},
        }));
    }

    fn write_hook_approval(&self, enabled: Option<bool>) {
        let home = home(&self.target);
        let hooks = home.join("hooks.json");
        let data = &self.fixture.core.client.paths.dirs().data;
        fs::write(&hooks, codex_hooks::ade_document(data).to_string()).unwrap();
        let key = format!("{}:session_start:0:0", hooks.display());
        let mut config = toml_edit::DocumentMut::new();
        let trust = &mut config["hooks"]["state"][&key];
        trust["trusted_hash"] = toml_edit::value("fixture approval");
        if let Some(enabled) = enabled {
            trust["enabled"] = toml_edit::value(enabled);
        }
        fs::write(home.join("config.toml"), config.to_string()).unwrap();
    }

    #[cfg(feature = "test-loopback")]
    fn allow(&mut self, accounts: &[&Value]) {
        let allowed: Vec<_> = accounts
            .iter()
            .map(|account| json!({"account_id":account["id"],"spend_cap":null}))
            .collect();
        ok(self.fixture.read(
            "account.project.set",
            json!({"project_id":self.fixture.project,"auto_move":true,"allowed":allowed}),
        ));
    }

    fn assert_no_manifest(&self) {
        let paths = &self.fixture.core.client.paths;
        let manifests = ManifestStore::new(paths.dirs().data.join("projection"), paths.clone());
        let account_id = self.target["id"].as_str().unwrap();
        assert!(manifests.active(account_id).unwrap().is_none());
    }

    #[cfg(feature = "test-loopback")]
    fn settled(&mut self, started: &Value) -> Value {
        poll("settled Codex move", || {
            let row = ok(self
                .fixture
                .read("account.move.get", json!({"move_id":started["move_id"]})))["move"]
                .clone();
            matches!(row["state"].as_str(), Some("done" | "failed")).then_some(row)
        })
    }
}

fn create(fixture: &mut Fixture, label: &str, old: bool) -> Value {
    let row = ok(fixture.write(
        "account.create",
        json!({
            "client":"codex","kind":"subscription","overage":"none","label":label,
        }),
    ))["account"]
        .clone();
    if old {
        for folder in ["sessions", "archived_sessions"] {
            let link = home(&row).join(folder);
            fs::remove_dir(&link)
                .or_else(|_| fs::remove_file(&link))
                .unwrap();
            fs::create_dir(&link).unwrap();
        }
        let shared = fixture
            .core
            .client
            .paths
            .dirs()
            .data
            .join("accounts/codex-shared/homes");
        fs::remove_dir(shared.join(row["id"].as_str().unwrap())).unwrap();
    }
    row
}

fn home(account: &Value) -> PathBuf {
    PathBuf::from(account["home"]["canonical_path"].as_str().unwrap())
}

/// What Codex saves when the person trusts ADE's launch hooks.
fn approve_launch_hooks(account: &Value, labels: &[&str], enabled: Option<bool>) {
    let source = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        r"C:\<session-flags>\config.toml"
    } else {
        "/<session-flags>/config.toml"
    };
    let mut config = toml_edit::DocumentMut::new();
    for label in labels {
        let trust = &mut config["hooks"]["state"][&format!("{source}:{label}:0:0")];
        trust["trusted_hash"] = toml_edit::value("fixture approval");
        if let Some(enabled) = enabled {
            trust["enabled"] = toml_edit::value(enabled);
        }
    }
    fs::write(home(account).join("config.toml"), config.to_string()).unwrap();
}

/// In the account's folder: this Codex ends before it says anything about its settings.
const SAYS_NOTHING: &str = "codex-says-nothing";
/// In the source's folder: its Codex does so from the start of the target on.
const FALLS_SILENT: &str = "codex-falls-silent";

/// The approval policy in the account's own settings, null with none set.
fn approval_policy(home: &Path) -> Value {
    let settings = fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    let settings = settings.parse::<toml_edit::DocumentMut>().unwrap();
    json!(settings.get("approval_policy").and_then(|set| set.as_str()))
}

fn serve(ctx: &ProcCtx, used: u8, method: Option<&str>, home: Option<&Path>) {
    let mut buffer = Vec::new();
    if line(ctx, &mut buffer).is_none() {
        return;
    }
    let _ = ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n");
    let (Some(_), Some(request)) = (line(ctx, &mut buffer), line(ctx, &mut buffer)) else {
        return;
    };
    let result = match request["method"].as_str() {
        Some("account/read") => {
            let Some(method) = method else {
                return;
            };
            json!({"requiresOpenaiAuth":true,"account":{"type":method,"planType":"plus"}})
        }
        Some("account/rateLimits/read") => json!({"rateLimits":{"limitId":"codex","primary":{
            "usedPercent":used,"windowDurationMins":300,"resetsAt":Utc::now().timestamp() + 3600,
        }}}),
        Some("config/read") if home.is_some_and(|home| !home.join(SAYS_NOTHING).exists()) => {
            json!({"config":{"approval_policy":home.map(approval_policy),"approvals_reviewer":null}})
        }
        _ => return,
    };
    let _ = ctx.write_out(format!("{}\n", json!({"id":1,"result":result})).as_bytes());
}

/// The status record Codex sends while its hook review is open, until the config has an approval.
fn ask_about_hooks(ctx: &ProcCtx, home: &Path) {
    ctx.write_out(b"\x1b]7501;state=blocked:app=codex:kind=permission:id=startup/hooks\x1b\\")
        .unwrap();
    while !fs::read_to_string(home.join("config.toml"))
        .is_ok_and(|config| config.contains("trusted_hash"))
    {
        if !matches!(ctx.sleep(Duration::from_millis(10)), Ok(None)) {
            return;
        }
    }
    let _ = ctx.write_out(b"\x1b]7501;state=clear:id=startup/hooks\x1b\\");
}

fn line(ctx: &ProcCtx, buffer: &mut Vec<u8>) -> Option<Value> {
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let bytes: Vec<_> = buffer.drain(..=end).collect();
            return serde_json::from_slice(&bytes).ok();
        }
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => buffer.extend(bytes),
            _ => return None,
        }
    }
}

fn poll<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + BOUND;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[cfg(feature = "test-loopback")]
fn a_verified_codex_limit_prompt_moves_automatically() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.write_hook_approval(None);
    let (source_env, _) = setup.launches.recv_timeout(BOUND).unwrap();
    let shell_key = OsStr::new("OPENAI_API_KEY");
    assert!(source_env.get(shell_key).is_some());
    let project = Path::new(setup.started["terminal"]["cwd"].as_str().unwrap());
    fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let outside_config = project.parent().unwrap().join(".codex");
    fs::create_dir_all(&outside_config).unwrap();
    fs::write(
        outside_config.join("config.toml"),
        "model_provider = 'outside-project'\n",
    )
    .unwrap();
    let path = home(&setup.target).join("config.toml");
    let mut config = fs::read_to_string(&path)
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    config["profiles"]["unused"]["model_provider"] = toml_edit::value("unused-provider");
    fs::write(path, config.to_string()).unwrap();
    ok(setup.fixture.read(
        "account.project.set",
        json!({
            "project_id":setup.fixture.project,"auto_move":true,
            "allowed":[{"account_id":setup.target["id"],"spend_cap":null}],
        }),
    ));
    setup.at_limit();
    let id = poll("automatic Codex move", || {
        setup
            .fixture
            .db()
            .query_row(
                "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .map(Value::from)
    });
    let moved = setup.settled(&json!({"move_id":id}));
    assert_eq!(moved["to_account_id"], setup.target["id"]);
    assert_eq!(moved["evidence"]["signal"], "codex_usage_limit_exceeded");
    assert_eq!(moved["outcome"], "moved");
    let (env, args) = setup.launches.recv_timeout(BOUND).unwrap();
    assert!(env.get(shell_key).is_none());
    assert!(
        args.windows(2)
            .any(|pair| pair == ["-c", "model_provider=\"openai\""])
    );
}

#[test]
#[cfg(feature = "test-loopback")]
fn automatic_codex_move_skips_a_custom_billing_provider() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.write_hook_approval(None);
    let path = home(&setup.target).join("config.toml");
    let mut config = fs::read_to_string(&path)
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    config["model_provider"] = toml_edit::value("fixture-provider");
    config["model_providers"]["fixture-provider"]["env_key"] =
        toml_edit::value("FIXTURE_PROVIDER_KEY");
    config["model_providers"]["fixture-provider"]["requires_openai_auth"] = toml_edit::value(true);
    fs::write(path, config.to_string()).unwrap();
    ok(setup.fixture.read("account.project.set", json!({
        "project_id":setup.fixture.project,"auto_move":true,"allowed":[{"account_id":setup.target["id"],"spend_cap":null}],
    })));
    setup.at_limit();
    let skipped = poll("automatic move blocked", || {
        setup
            .fixture
            .db()
            .query_row("SELECT skipped FROM account_move_blocks", [], |row| {
                row.get::<_, String>(0)
            })
            .ok()
    });
    assert_eq!(
        serde_json::from_str::<Value>(&skipped).unwrap(),
        json!([
            {"account_id":setup.target["id"],"reason":"billing_route_unknown"},
        ])
    );
    setup.still_running();
}

#[test]
#[cfg(feature = "test-loopback")]
fn a_codex_move_completes_before_the_first_turn_on_the_target() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    let first = setup.launches.recv_timeout(BOUND).unwrap();
    let started = ok(setup.request())["move"].clone();
    assert_eq!(started["trigger"], "manual");
    assert_eq!(started["vendor_session_id"], SESSION_ID);
    assert_eq!(started["evidence"]["signal"], "codex_usage_limit_exceeded");
    assert_eq!(
        started["evidence"]["reading"]["windows"][0]["used_percent"],
        100
    );
    let (env, args) = setup.launches.recv_timeout(BOUND).unwrap();
    assert!(
        args.windows(2).any(|pair| pair == ["resume", SESSION_ID]),
        "{args:?}"
    );
    assert_eq!(
        env.get(OsStr::new("CODEX_HOME")),
        Some(home(&setup.target).as_os_str())
    );
    let sqlite = OsStr::new("CODEX_SQLITE_HOME");
    assert!(env.get(sqlite).is_some());
    assert_eq!(env.get(sqlite), first.0.get(sqlite));
    assert!(env.get(OsStr::new("OPENAI_API_KEY")).is_some());
    let done = setup.settled(&started);
    assert_eq!(done["outcome"], "moved", "{done}");
    assert!(done["carried"].is_null());
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["id"], setup.started["terminal"]["id"]);
    assert_eq!(tab["state"], "running");
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["agent"]["session"]["verification"], "pending");
    assert_eq!(tab["accounts"][0]["account_id"], setup.target["id"]);
    assert_eq!(tab["agent"]["session"]["id"], SESSION_ID);
}

/// Event: the Codex of either account hangs or is being updated when the person moves the agent. The
/// move is refused while the agent still works, since a move that fails has to go back to the
/// source, and the next one goes on with the rights the role has now.
#[test]
#[cfg(feature = "test-loopback")]
fn a_codex_move_leaves_the_agent_running_when_codex_says_nothing_about_its_settings() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    setup.launches.recv_timeout(BOUND).unwrap();
    for account in [home(&setup.target), home(&setup.source)] {
        let silent = account.join(SAYS_NOTHING);
        fs::write(&silent, "").unwrap();
        let started = ok(setup.request())["move"].clone();
        let refused = setup.settled(&started);
        assert_eq!(refused["state"], "failed", "{refused}");
        assert_eq!(
            refused["failure"]["details"],
            json!({"what":"permission_resume_unread","client":"codex"}),
            "{refused}"
        );
        let tab = &setup.fixture.listed()[0];
        assert_eq!(tab["state"], "running", "{tab}");
        assert_eq!(tab["generation"], 1, "{tab}");
        assert!(setup.launches.try_recv().is_err());
        fs::remove_file(silent).unwrap();
    }

    let started = ok(setup.request())["move"].clone();
    let (_, args) = setup.launches.recv_timeout(BOUND).unwrap();
    for setting in [
        "approval_policy=on-request",
        "sandbox_workspace_write.writable_roots=[]",
    ] {
        assert!(
            args.windows(2).any(|pair| pair == ["-c", setting]),
            "{args:?}"
        );
    }
    assert_eq!(setup.settled(&started)["outcome"], "moved");
}

/// The launch's own environment passes the check that the form's preview passed.
#[test]
#[cfg(feature = "test-loopback")]
fn a_codex_move_shown_as_paid_by_the_subscription_goes_on() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    let mut args = json!({
        "terminal_id":setup.started["terminal"]["id"],"expect_generation":1,
        "to_account_id":setup.target["id"],
    });
    let preview = ok(setup.fixture.read("account.move.preview", args.clone()));
    assert_eq!(preview["billing_route_verified"], true);
    args["expect_billing_route_verified"] = json!(true);
    let started = ok(setup.fixture.write("account.move", args))["move"].clone();
    let done = setup.settled(&started);
    assert_eq!(done["outcome"], "moved", "{done}");
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["accounts"][0]["account_id"], setup.target["id"]);
}

#[test]
#[cfg(feature = "test-loopback")]
fn a_codex_move_without_a_native_target_restores_the_source_before_its_first_turn() {
    let mut setup = MoveFixture::with_native_target(100, false, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    let started = ok(setup.request())["move"].clone();
    let done = setup.settled(&started);
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["outcome"], "rolled_back", "{done}");
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["state"], "running");
    assert_eq!(tab["generation"], 3);
    assert_eq!(tab["accounts"][0]["account_id"], setup.source["id"]);
    assert_eq!(tab["agent"]["session"]["id"], SESSION_ID);
    assert_eq!(tab["agent"]["session"]["verification"], "pending");
}

/// Event: the source's own settings mark the folder untrusted. Its session could not be resumed there
/// again, which is no reason to keep the agent from the target.
#[test]
#[cfg(feature = "test-loopback")]
fn a_codex_move_leaves_a_source_that_could_not_resume_the_session() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    let path = home(&setup.source).join("config.toml");
    let mut config = fs::read_to_string(&path)
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    let folder = setup.started["terminal"]["cwd"].as_str().unwrap();
    config["projects"][folder]["trust_level"] = toml_edit::value("untrusted");
    fs::write(path, config.to_string()).unwrap();
    let started = ok(setup.request())["move"].clone();
    let done = setup.settled(&started);
    assert_eq!(done["outcome"], "moved", "{done}");
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["accounts"][0]["account_id"], setup.target["id"]);
}

/// Event: the target answers and then does not start, and the source's Codex is being updated or
/// hangs by then. The agent is back on its account all the same, with the rights of that account and
/// not with those of the target.
#[test]
#[cfg(feature = "test-loopback")]
fn a_failed_codex_move_goes_back_to_a_source_whose_codex_says_nothing_any_more() {
    let mut setup = MoveFixture::with_native_target(100, false, false, false);
    setup.at_limit();
    setup.write_hook_approval(None);
    setup.launches.recv_timeout(BOUND).unwrap();
    let source = home(&setup.source);
    fs::write(source.join(FALLS_SILENT), "").unwrap();
    let settings = home(&setup.target).join("config.toml");
    let hooks = fs::read_to_string(&settings).unwrap();
    let own = format!("approval_policy = \"untrusted\"\n{hooks}");
    fs::write(settings, own).unwrap();
    let started = ok(setup.request())["move"].clone();
    let done = setup.settled(&started);
    assert!(source.join(SAYS_NOTHING).exists());
    assert_eq!(done["outcome"], "rolled_back", "{done}");
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["state"], "running", "{tab}");
    assert_eq!(tab["generation"], 3, "{tab}");
    assert_eq!(tab["accounts"][0]["account_id"], setup.source["id"]);
    for (account, policy) in [
        (&setup.target, "approval_policy=untrusted"),
        (&setup.source, "approval_policy=on-request"),
    ] {
        let (env, args) = setup.launches.recv_timeout(BOUND).unwrap();
        let used = env.get(OsStr::new("CODEX_HOME"));
        assert_eq!(used, Some(home(account).as_os_str()));
        for pair in [["resume", SESSION_ID], ["-c", policy]] {
            assert!(args.windows(2).any(|args| args == pair), "{args:?}");
        }
    }
}

#[test]
fn a_codex_target_is_admitted_after_approval_in_codex_config_without_a_manifest() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.assert_no_manifest();
    setup.refused("codex_trust_pending");
    setup.write_hook_approval(None);
    let started = ok(setup.request());
    assert_eq!(started["move"]["to_account_id"], setup.target["id"]);
    setup.assert_no_manifest();
}

#[test]
fn a_created_account_carries_the_launch_hooks_from_codex_0_178() {
    for (version, carried) in [
        ("codex-cli 0.177.0", false),
        ("codex-cli 0.178.0", true),
        ("codex-cli 0.181.2", true),
        ("no version here", false),
    ] {
        let setup = MoveFixture::on(version);
        let (_, args) = setup.launches.recv_timeout(BOUND).unwrap();
        for event in ["SessionStart", "PermissionRequest", "UserPromptSubmit"] {
            let flag = format!("hooks.{event}=");
            assert_eq!(
                args.windows(2)
                    .any(|pair| pair[0] == "-c" && pair[1].starts_with(&flag)),
                carried,
                "{version} {event}: {args:?}"
            );
        }
        // The approval stays the person's: no launch passes one or goes around it.
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("trusted_hash") || arg.contains("bypass-hook-trust")),
            "{args:?}"
        );
    }
}

#[test]
fn a_codex_target_is_admitted_after_the_approval_of_its_launch_hook() {
    let mut setup = MoveFixture::on("codex-cli 0.178.0");
    setup.at_limit();
    setup.refused("codex_trust_pending");
    // Only SessionStart confirms a session, so a move by hand asks for no other approval.
    approve_launch_hooks(&setup.target, &LAUNCH_HOOKS[..1], None);
    let started = ok(setup.request());
    assert_eq!(started["move"]["to_account_id"], setup.target["id"]);
}

#[test]
fn a_launch_hook_that_is_switched_off_or_unknown_to_codex_admits_no_move() {
    for (version, enabled) in [
        ("codex-cli 0.178.0", Some(false)),
        ("codex-cli 0.177.0", None),
    ] {
        let mut setup = MoveFixture::on(version);
        setup.at_limit();
        approve_launch_hooks(&setup.target, &LAUNCH_HOOKS, enabled);
        setup.refused("codex_trust_pending");
    }
}

#[test]
#[cfg(feature = "test-loopback")]
fn an_automatic_move_passes_over_an_account_where_codex_would_ask() {
    let mut setup = MoveFixture::on("codex-cli 0.178.0");
    // Enough for a move by hand, and Codex still asks about its launch hooks at the start.
    setup.write_hook_approval(None);
    let next = create(&mut setup.fixture, "Codex next", false);
    approve_launch_hooks(&next, &LAUNCH_HOOKS, None);
    let target = setup.target.clone();
    setup.allow(&[&target, &next]);
    setup.at_limit();
    let to = poll("automatic Codex move", || {
        setup
            .fixture
            .db()
            .query_row(
                "SELECT to_account_id FROM account_moves WHERE trigger = 'limit_prompt'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
    });
    assert_eq!(next["id"], to);
}

#[test]
#[cfg(feature = "test-loopback")]
fn an_automatic_move_without_an_approved_account_names_the_missing_approval() {
    for version in ["codex-cli 0.177.0", "codex-cli 0.178.0"] {
        let mut setup = MoveFixture::on(version);
        let target = setup.target.clone();
        setup.allow(&[&target]);
        setup.at_limit();
        let skipped = poll("automatic move blocked", || {
            setup
                .fixture
                .db()
                .query_row("SELECT skipped FROM account_move_blocks", [], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
        });
        assert_eq!(
            serde_json::from_str::<Value>(&skipped).unwrap(),
            json!([{"account_id":target["id"],"reason":"codex_trust_pending"}]),
            "{version}"
        );
        setup.still_running();
    }
}

#[test]
#[cfg(feature = "test-loopback")]
fn a_role_waits_for_the_person_while_codex_asks_and_stops_saying_so_after_the_approval() {
    let mut setup = MoveFixture::on("codex-cli 0.178.0 asks");
    let agent = |setup: &mut MoveFixture| {
        let agent = setup.fixture.listed()[0]["agent"].clone();
        let pending = agent["notes"]
            .as_array()
            .is_some_and(|notes| notes.iter().any(|note| note == "hooks_pending"));
        (agent["state"].as_str().unwrap().to_owned(), pending)
    };
    poll("the open question", || {
        (agent(&mut setup) == ("waiting_approval".into(), true)).then_some(())
    });
    approve_launch_hooks(&setup.source, &LAUNCH_HOOKS, None);
    poll("the answered question", || {
        (agent(&mut setup) == ("unknown".into(), false)).then_some(())
    });
    assert_eq!(
        setup.fixture.listed()[0]["agent"]["session"]["verification"],
        "pending"
    );
}

#[test]
fn the_question_is_announced_only_where_codex_will_ask() {
    let setup = MoveFixture::on("codex-cli 0.178.0");
    approve_launch_hooks(&setup.target, &LAUNCH_HOOKS, None);
    let mut picker = setup.fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    setup.fixture.core.write(&mut *picker, &greeting);
    assert_eq!(
        setup.fixture.core.read(&mut *picker)["features"],
        greeting["features"]
    );
    for (id, account, asked) in [
        (1, &setup.source, json!(true)),
        (2, &setup.target, Value::Null),
    ] {
        let options = ok(setup.fixture.core.request(
            &mut *picker,
            id,
            "account.model_options",
            json!({"client":"codex","account_id":account["id"]}),
        ));
        assert_eq!(options["codex_hooks_question"], asked);
    }
}

#[test]
fn a_codex_target_with_a_disabled_session_start_hook_is_refused() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    setup.write_hook_approval(Some(false));
    setup.refused("codex_trust_pending");
}

#[test]
fn old_codex_homes_are_refused_on_both_sides() {
    for (old_source, old_target) in [(true, false), (false, true)] {
        let mut setup = MoveFixture::new(100, old_source, old_target);
        setup.at_limit();
        setup.refused("plain_home");
    }
}

#[test]
fn a_codex_completion_needs_both_a_usage_limit_and_a_full_account_reading() {
    let mut no_error = MoveFixture::new(100, false, false);
    no_error.verified();
    no_error.rollout(json!({"type":"task_complete","turn_id":"fixture-turn"}));
    no_error.refused("not_at_limit");

    let mut room = MoveFixture::new(30, false, false);
    room.at_limit();
    room.write_hook_approval(None);
    room.refused("not_at_limit");
}

#[test]
fn a_codex_turn_in_progress_cannot_move() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.verified();
    setup.rollout(json!({"type":"task_started","turn_id":"fixture-turn"}));
    setup.refused("not_idle");
}

#[test]
fn a_verified_codex_binding_without_a_rollout_is_not_resumable_or_movable() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.verified();
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["agent"]["session"]["verification"], "verified");
    assert_eq!(tab["agent"]["session"]["resumable"], false);
    setup.refused("not_at_limit");
}

#[test]
fn a_codex_target_without_live_chatgpt_sign_in_is_refused_as_metered() {
    for method in [Some("apiKey"), None] {
        let mut setup = MoveFixture::new(100, false, false);
        setup.at_limit();
        setup.write_hook_approval(None);
        *setup.target_method.lock().unwrap() = method;
        let reply = setup.request();
        assert_eq!(
            reply["error"]["code"], "metered_target",
            "target sign-in method {method:?}: {reply}"
        );
        assert_eq!(
            reply["error"]["admitted"], false,
            "target sign-in method {method:?}: {reply}"
        );
        setup.still_running();
    }
}

#[test]
fn a_verified_codex_relaunch_refuses_another_account_before_admission() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.verified();
    setup.rollout(json!({"type":"task_started"}));
    let reply = setup.fixture.write(
        "agent.relaunch",
        json!({
            "role_id":setup.started["role"]["id"],"expect_generation":1,
            "session":"resume","account_id":setup.target["id"]
        }),
    );
    assert_eq!(reply["error"]["code"], "move_not_supported", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "client_not_yet");
    assert_eq!(reply["error"]["admitted"], false);
    assert!(reply["error"]["details"].get("move_id").is_none());
    setup.still_running();
}

/// recovery.md, account at admission (ADE-274): an unattended recovery
/// launches Codex on the billing route its check proved, as an automatic move
/// does: the shell's API key fallback stripped and the checked provider pinned.
#[test]
#[cfg(feature = "test-loopback")]
fn an_unattended_codex_recovery_launches_on_the_checked_subscription_route() {
    let mut setup = MoveFixture::new(10, false, false);
    let (source_env, _) = setup.launches.recv_timeout(BOUND).unwrap();
    let shell_key = OsStr::new("OPENAI_API_KEY");
    assert!(source_env.get(shell_key).is_some());
    setup.at_limit();
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    let role = setup.started["role"]["id"].clone();
    ok(setup.fixture.read(
        "role.recovery.set",
        json!({"role_id":role,"on_reboot":true,"on_reset":true,"on_crash":true,
               "authority":"ade","expect_revision":0}),
    ));
    let started = setup.started.clone();
    setup.fixture.recover(&started, true, || {});
    let (env, args) = setup
        .launches
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    assert!(
        args.windows(2).any(|pair| pair == ["resume", SESSION_ID]),
        "{args:?}"
    );
    assert!(env.get(shell_key).is_none());
    // The launch puts its folder-trust override first; the pin is a `-c`
    // pair of its own and the only provider override, so none replaces it.
    assert!(
        args.windows(2)
            .any(|pair| pair == ["-c", "model_provider=\"openai\""]),
        "{args:?}"
    );
    let providers: Vec<&String> = args
        .iter()
        .filter(|arg| arg.starts_with("model_provider="))
        .collect();
    assert_eq!(providers, ["model_provider=\"openai\""], "{args:?}");
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["accounts"][0]["account_id"], setup.source["id"]);
}
