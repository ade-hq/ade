use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    store::Store,
    wire::{accounts::ResolvedBy, agents::AdapterSession},
};
use ade_platform::{
    IpcStream, LaunchSpec, OutputEnd, Platform, PlatformConfig, PlatformError, PtyChild, PtyOutput,
    PtySize, PtySystem, Settled,
    fake::{self, FakeConfig},
    portable::names::PRODUCT_DIR_LOWER,
};
use chrono::Utc;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

mod service_helpers;
use service_helpers::{Core, hello};

const REPLAY: &str = env!("CARGO_BIN_EXE_ade-replay");
const FORWARDER: &str = env!("CARGO_BIN_EXE_ade-core");
const PROMPT: &str = "--sandbox launch prompt";
const MODEL: &str = "replay-sonnet";
const EFFORT: &str = "medium";

struct ReplayPty {
    native: Platform,
    root: PathBuf,
    db: PathBuf,
    role: String,
    scenario: PathBuf,
    version: String,
    initial_prompt: Option<&'static str>,
    resume: Mutex<Option<AdapterSession>>,
    output: Arc<Mutex<Vec<u8>>>,
}

// Make the ADE-53 plan at plain-tab spawn admission. ADE-58 will own this
// attachment in production. Only the test supplies the role/launch metadata.
impl PtySystem for ReplayPty {
    fn spawn(
        &self,
        plain: &LaunchSpec,
        size: PtySize,
        sink: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        let terminal = plain
            .env
            .get(OsStr::new("ADE_TERMINAL_ID"))
            .unwrap()
            .to_str()
            .unwrap();
        let generation: u64 = plain
            .env
            .get(OsStr::new("ADE_GENERATION"))
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let dir = self.root.join("generations").join(generation.to_string());
        self.native.paths.ensure_private_dir(&dir).unwrap();
        let account = LaunchAccount {
            account_id: None,
            resolved_by: ResolvedBy::ClientDefault,
            kind: None,
            program: plain.program.clone(),
            home: Some(self.root.join("replay-home")),
            client_version: Some(self.version.clone()),
        };
        let mut env = plain.env.clone();
        env.set("XDG_RUNTIME_DIR", self.root.join("xdg"));
        env.set("ADE_REPLAY_SCENARIO", &self.scenario);
        let resume = self.resume.lock().unwrap().take();
        let plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: terminal,
                role_id: &self.role,
                generation,
                cwd: &plain.cwd,
                owner_home: self.native.paths.home(),
                account: &account,
                resume: resume.as_ref(),
                model: Some(MODEL),
                effort: Some(EFFORT),
                prompt: if resume.is_some() {
                    None
                } else {
                    self.initial_prompt
                },
                title: "Sandbox agent",
                forwarder: Path::new(FORWARDER),
                generation_dir: &dir,
            },
            env,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        plan.write_settings(&self.native, &dir).unwrap();
        let mut recorded = plan.recorded;
        recorded["adapter"] = serde_json::to_value(&plan.generation).unwrap();
        let mut db = database(&self.db);
        let tx = db.transaction().unwrap();
        assert_eq!(
            tx.execute(
                "UPDATE terminals SET role_id = ?1 WHERE id = ?2",
                params![self.role, terminal]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            tx.execute(
                "UPDATE generations SET launch = ?3 WHERE terminal_id = ?1 AND n = ?2",
                params![
                    terminal,
                    i64::try_from(generation).unwrap(),
                    recorded.to_string()
                ],
            )
            .unwrap(),
            1
        );
        tx.commit().unwrap();
        self.native.pty.spawn(
            &plan.spec,
            size,
            Arc::new(TerminalOutput {
                sink,
                bytes: self.output.clone(),
            }),
        )
    }
}

struct TerminalOutput {
    sink: Arc<dyn PtyOutput>,
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl PtyOutput for TerminalOutput {
    fn bytes(&self, chunk: &[u8]) {
        self.bytes.lock().unwrap().extend_from_slice(chunk);
        self.sink.bytes(chunk);
    }

    fn settled(&self, result: Settled) {
        self.sink.settled(result);
    }

    fn closed(&self, end: OutputEnd) {
        self.sink.closed(end);
    }
}

struct Run {
    stream: Box<dyn IpcStream>,
    core: Core,
    terminal: String,
    project: String,
    db: Connection,
    pty: Arc<ReplayPty>,
    repo: PathBuf,
    cwd: PathBuf,
    base: String,
    _scratch: TempDir,
}

impl Run {
    fn start(scenario: &str, prompt: Option<&'static str>) -> Option<Self> {
        // The real forwarder reaches the native Linux socket and the client runs in the native PTY.
        if std::env::consts::OS != "linux" {
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&root)).unwrap();
        let mut client = machine.another_instance();
        let suffix = Uuid::now_v7().simple().to_string();
        let native = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix[16..].into()),
            paths_override: Some(platform.paths.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        machine.set_user(native.processes.current_user());
        platform.ipc = native.ipc.clone();
        client.ipc = native.ipc.clone();
        let xdg = root.join("xdg");
        platform.paths.ensure_private_dir(&xdg).unwrap();
        assert!(
            Command::new("ln")
                .arg("-s")
                .arg(&platform.paths.dirs().runtime)
                .arg(xdg.join(PRODUCT_DIR_LOWER))
                .status()
                .unwrap()
                .success()
        );

        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--initial-branch=main"]);
        fs::write(repo.join("README.md"), "# Sandbox\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", "Create sandbox"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let cwd = root.join("checkout");
        git(
            &repo,
            &["worktree", "add", "-b", "scenario", cwd.to_str().unwrap()],
        );
        let path = platform.paths.dirs().state.join("ade.sqlite3");
        let project = Uuid::now_v7().to_string();
        let role = Uuid::now_v7().to_string();
        let db = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = database(&path);
            db.execute(
                "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,default_branch,state,added_at,updated_at)
                 VALUES (?1,'replay','Replay',?2,?2,'1:2',?3,'1:3','scenario','ok',1,1)",
                params![project, cwd.to_str(), repo.join(".git").to_str()],
            ).unwrap();
            db.execute(
                "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
                 VALUES (?1,?2,'agent','Agent','claude_code','never_started',1,1)",
                params![role, project],
            )
            .unwrap();
            db
        };
        let version = Command::new(REPLAY).arg("--version").output().unwrap();
        assert!(version.status.success());
        let pty = Arc::new(ReplayPty {
            native,
            root,
            db: path,
            role,
            scenario: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("replay/scenarios")
                .join(scenario),
            version: String::from_utf8(version.stdout).unwrap(),
            initial_prompt: prompt,
            resume: Mutex::new(None),
            output: Arc::new(Mutex::new(Vec::new())),
        });
        platform.pty = pty.clone();
        let core = Core::start(platform, client);
        let mut legacy = core.connect();
        assert_eq!(core.greet(&mut *legacy)["features"], json!([]));
        drop(legacy);
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents"]);
        core.write(&mut *stream, &greeting);
        assert_eq!(core.read(&mut *stream)["features"], json!(["agents"]));
        assert_eq!(
            core.wait_initialized(&mut *stream)["result"]["core"]["state"],
            "ready"
        );
        core.write(
            &mut *stream,
            &json!({"t":"req","id":2,"op":"terminal.create","op_id":Uuid::now_v7(),"args":{
                "cwd":{"kind":"project","project_id":project},"shell":{"program":REPLAY}
            }}),
        );
        let created = core.read(&mut *stream);
        assert_eq!(created["ok"], true, "{created}");
        let terminal = created["result"]["terminal"]["id"].as_str().unwrap().into();
        Some(Self {
            stream,
            core,
            terminal,
            project,
            db,
            pty,
            repo,
            cwd,
            base,
            _scratch: scratch,
        })
    }

    fn wait(&mut self, what: &str, test: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let reply = self.core.request(
                &mut *self.stream,
                3,
                "terminal.list",
                json!({"project_id":self.project}),
            );
            assert_eq!(reply["ok"], true, "{reply}");
            let terminal = &reply["result"]["terminals"][0];
            assert_eq!(terminal["id"], self.terminal);
            if test(terminal) {
                return terminal.clone();
            }
            assert!(
                terminal["state"] != "exited" && Instant::now() < deadline,
                "waiting for {what}; terminal: {terminal}; PTY: {}",
                self.output(),
            );
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn working(&mut self) -> String {
        let terminal = self.wait("verified session working", |terminal| {
            terminal["agent"]["state"] == "running"
                && terminal["agent"]["session"]["verification"] == "verified"
        });
        assert_eq!(terminal["agent"]["model"], MODEL);
        assert_eq!(terminal["agent"]["effort"], EFFORT);
        terminal["agent"]["session"]["id"].as_str().unwrap().into()
    }

    fn idle(&mut self) {
        self.wait("confirmed idle", |terminal| {
            terminal["agent"]["state"] == "waiting_input"
                && terminal["agent"]["idle_confirmed_at"].is_string()
        });
    }

    fn exited(&mut self) -> Value {
        let terminal = self.wait("normal replay exit", |terminal| {
            terminal["state"] == "exited"
        });
        assert_eq!(terminal["agent"]["state"], "ended");
        assert_eq!(terminal["exit"]["status"]["code"], 0, "{}", self.output());
        terminal
    }

    fn usage(&self, session: &str, expected: (i64, i64, i64, i64)) {
        // ADE-53 persists usage. The public agent.usage projection lands in S2-6.
        let totals: (i64, i64, i64, i64) = self.db.query_row(
            "SELECT SUM(input_tokens), SUM(cache_read_tokens), SUM(cache_write_tokens), SUM(output_tokens)
             FROM usage_buckets WHERE terminal_id = ?1 AND session_id = ?2 AND model = ?3",
            params![self.terminal, session, MODEL],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
        assert_eq!(totals, expected, "scenario usage");
    }

    fn commit(&self, message: &str, path: &str, content: &str) -> String {
        assert_eq!(git(&self.repo, &["rev-parse", "HEAD"]), self.base);
        assert_eq!(git(&self.cwd, &["rev-parse", "HEAD^"]), self.base);
        assert_eq!(git(&self.cwd, &["log", "-1", "--format=%s"]), message);
        assert_eq!(
            git(
                &self.cwd,
                &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]
            ),
            path
        );
        assert_eq!(fs::read_to_string(self.cwd.join(path)).unwrap(), content);
        assert_eq!(
            git(&self.cwd, &["show", &format!("HEAD:{path}")]),
            content.trim_end()
        );
        git(&self.cwd, &["rev-parse", "HEAD"])
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.pty.output.lock().unwrap()).into_owned()
    }

    fn resume(&mut self, session: AdapterSession) {
        *self.pty.resume.lock().unwrap() = Some(session);
        self.core.write(
            &mut *self.stream,
            &json!({"t":"req","id":4,"op":"terminal.respawn","op_id":Uuid::now_v7(),"args":{
                "terminal_id":self.terminal,"expect_generation":1
            }}),
        );
        let result = self.core.read(&mut *self.stream);
        assert_eq!(result["ok"], true, "{result}");
    }

    fn stop(mut self) {
        self.core.stop(&mut *self.stream);
    }
}

fn database(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.busy_timeout(Duration::from_secs(2)).unwrap();
    db
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Replay test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

#[test]
fn ordinary_replay_binds_works_waits_for_approval_reaches_idle_and_resumes() {
    let Some(mut run) = Run::start("ordinary.json", Some(PROMPT)) else {
        return;
    };
    let session = run.working();
    let approval = run.wait("approval request", |terminal| {
        terminal["agent"]["state"] == "waiting_approval"
    });
    assert_eq!(approval["agent"]["session"]["resumable"], true);
    run.wait("work after approval", |terminal| {
        terminal["agent"]["state"] == "running"
    });
    run.wait("Stop before idle confirmation", |terminal| {
        terminal["agent"]["state"] == "waiting_input"
            && terminal["agent"]["idle_confirmed_at"].is_null()
    });
    run.idle();
    let ended = run.exited();
    assert_eq!(ended["agent"]["session"]["verification"], "verified");
    run.usage(&session, (32, 4, 3, 5));
    assert!(run.output().contains(PROMPT));
    let commit = run.commit(
        "Document sandbox greeting",
        "greeting.txt",
        "Hello from the sandbox.\n",
    );
    run.resume(serde_json::from_value(ended["agent"]["session"].clone()).unwrap());
    let resumed = run.wait("verified resume", |terminal| {
        terminal["generation"] == 2 && terminal["agent"]["session"]["verification"] == "verified"
    });
    assert_eq!(resumed["agent"]["session"]["id"], session);
    assert_eq!(resumed["agent"]["session_mode"], "resume");
    run.exited();
    assert!(run.output().contains("Scenario already complete"));
    run.usage(&session, (32, 4, 3, 5));
    assert_eq!(git(&run.cwd, &["rev-parse", "HEAD"]), commit);
    run.stop();
}

#[test]
fn review_replay_finishes_both_rounds() {
    let Some(mut run) = Run::start("review.json", None) else {
        return;
    };
    let session = run.working();
    run.idle();
    run.working();
    run.idle();
    run.exited();
    assert!(run.output().contains("Review finding:"));
    assert!(run.output().contains("Second review:"));
    run.usage(&session, (70, 24, 2, 22));
    run.commit(
        "Add export header",
        "export.csv",
        "name,status\nsample,ready\n",
    );
    run.stop();
}

#[test]
fn ci_replay_prints_red_before_green() {
    let Some(mut run) = Run::start("ci.json", None) else {
        return;
    };
    let session = run.working();
    run.idle();
    run.exited();
    let output = run.output();
    let red = output.find("Mock CI: FAIL").expect("missing red CI result");
    let green = output
        .find("Mock CI: PASS")
        .expect("missing green CI result");
    assert!(red < green, "{output}");
    run.usage(&session, (61, 12, 6, 17));
    run.commit("Fix greeting punctuation", "greeting.txt", "Hello!\n");
    run.stop();
}

#[test]
fn limit_replay_reports_a_usage_limit_with_a_reset_time() {
    let Some(mut run) = Run::start("limit.json", None) else {
        return;
    };
    let session = run.working();
    let terminal = run.wait("usage limit with reset time", |terminal| {
        terminal["agent"]["state"] == "at_limit"
            && terminal["agent"]["limit"]["kind"] == "usage_limit"
            && terminal["agent"]["limit"]["resets_at"].is_string()
    });
    assert!(terminal["agent"]["idle_confirmed_at"].is_null());
    run.exited();
    assert!(run.output().contains("Simulated usage limit reached"));
    run.usage(&session, (22, 2, 3, 8));
    assert_eq!(git(&run.cwd, &["rev-parse", "HEAD"]), run.base);
    run.stop();
}
