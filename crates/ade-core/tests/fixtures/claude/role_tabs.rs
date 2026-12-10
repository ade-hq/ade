//! Role mutations through the real dispatcher with deterministic containment.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use ade_core::store::Store;
use ade_platform::{
    BaseEnvironment, BootId, IpcStream, Platform, PlatformError, ShellInfo, Shells,
    fake::{FakeConfig, FakeContainment, FakeHandle, platform, unix_mode},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::service_helpers::{Core, hello};

const BOUND: Duration = Duration::from_secs(4);

struct FixtureShells {
    delegate: Arc<dyn Shells>,
    bin: PathBuf,
}

impl Shells for FixtureShells {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.delegate.base_environment(refresh)?;
        base.env.set("PATH", &self.bin);
        Ok(base)
    }

    fn resolve_program(
        &self,
        name: &OsStr,
        env: &ade_platform::Environment,
    ) -> Result<PathBuf, PlatformError> {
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
    machine: FakeHandle,
    project: String,
    state: PathBuf,
    account_home: PathBuf,
    bin: PathBuf,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn new(containment: FakeContainment) -> Self {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let mut config = FakeConfig::new(root_path);
        config.containment = containment;
        let (platform, machine) = platform(config).unwrap();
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
                process.write_out(b"ADE role fixture\n").unwrap();
                let _ = process.sleep(Duration::from_secs(60));
            }),
        );
        machine.register_program(
            bin.join("bash"),
            Arc::new(|process, _| {
                let _ = process.sleep(Duration::from_secs(60));
            }),
        );
        let (core, connection) = connect(platform, &machine, &bin);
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

    fn verify(&mut self, result: &Value, source: &str) {
        let terminal = &result["terminal"];
        let id = terminal["agent"]["session"]["id"].as_str().unwrap();
        let transcript = self
            .account_home
            .join("projects/fixture")
            .join(format!("{id}.jsonl"));
        if !transcript.exists() {
            fs::write(&transcript, "").unwrap();
        }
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
                tab["id"] == terminal["id"] && tab["agent"]["session"]["resumable"] == true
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
    fn recover(&mut self, result: &Value, reboot: bool) {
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
        let platform = self.machine.another_instance();
        (self.core, self.connection) = connect(platform, &self.machine, &self.bin);
    }
}

fn connect(mut platform: Platform, machine: &FakeHandle, bin: &Path) -> (Core, Box<dyn IpcStream>) {
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        bin: bin.to_owned(),
    });
    let core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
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
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let stop_id = Uuid::now_v7();
    let stopped = ok(fixture.write_id("agent.stop", target(&first), stop_id));
    assert_eq!(stopped["terminal"]["state"], "exited");
    assert_eq!(stopped["terminal"]["survivors"], "none");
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
    fixture.recover(&first, false);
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
    fixture.recover(&first, true);
    let tab = fixture.listed().remove(0);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    assert_eq!(tab["state"], "lost");
    assert_eq!(tab["exit"]["reason"], "reboot");
    assert_eq!(tab["agent"]["session"]["resumable"], true);
    assert_eq!(tab["survivors"], "none");
    let resumed = ok(fixture.relaunch(&first, "resume", json!({})));
    fixture.assert_identity(&first, &resumed);
}
