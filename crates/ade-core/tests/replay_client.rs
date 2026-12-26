use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use ade_core::store::Store;
use ade_platform::{
    BaseEnvironment, BootId, Environment, IpcStream, LaunchSpec, OutputEnd, Platform,
    PlatformConfig, PlatformError, PtyChild, PtyOutput, PtySize, PtySystem, Settled, ShellInfo,
    Shells,
    fake::{self, FakeConfig, FakeHandle},
    portable::names::PRODUCT_DIR_LOWER,
    quote_hook_argument,
};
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

struct ReplayShells(Arc<dyn Shells>);

impl Shells for ReplayShells {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        self.0.base_environment(refresh)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        if name == "claude" {
            Ok(PathBuf::from(REPLAY))
        } else {
            self.0.resolve_program(name, env)
        }
    }

    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.0.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.0.available()
    }
}

struct ReplayPty {
    native: Platform,
    root: PathBuf,
    scenario: PathBuf,
    output: Arc<Mutex<Vec<u8>>>,
}

impl PtySystem for ReplayPty {
    fn spawn(
        &self,
        planned: &LaunchSpec,
        size: PtySize,
        sink: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        let mut spec = planned.clone();
        spec.env.set("XDG_RUNTIME_DIR", self.root.join("xdg"));
        spec.env.set("ADE_REPLAY_SCENARIO", &self.scenario);

        // The core runs in the test process. Route the generated hooks through the real binary.
        let settings = spec
            .args
            .windows(2)
            .find_map(|pair| (pair[0] == "--settings").then(|| Path::new(&pair[1])))
            .unwrap();
        let test_exe = std::env::current_exe().unwrap();
        let from = quote_hook_argument(test_exe.to_str().unwrap());
        let to = quote_hook_argument(FORWARDER);
        let mut settings_json: Value =
            serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
        let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
        let replace_forwarder = |hook: &mut Value| {
            if windows {
                // The exec form: the entry names the forwarder alone, its words are in `args`.
                assert!(hook["args"].is_array());
                assert_eq!(hook["command"], test_exe.to_str().unwrap());
                hook["command"] = json!(FORWARDER);
                return;
            }
            let command = hook["command"].as_str().unwrap();
            let args = command.strip_prefix(&from).unwrap();
            hook["command"] = json!(format!("{to}{args}"));
        };
        for event in settings_json["hooks"].as_object_mut().unwrap().values_mut() {
            replace_forwarder(&mut event[0]["hooks"][0]);
        }
        if windows {
            // The status line is one string for a shell, with no `args`: ADE names the forwarder
            // by a path or the bare launcher name. ADE may also register none (the owner's stays).
            // A missing line is right only when no path of its own was usable for this forwarder;
            // a plain path overlay without the line is refused, and so is a `null`.
            let test_exe = test_exe.to_str().unwrap();
            let path_possible = ade_core::claude::status_line_programs(test_exe).len() > 1;
            assert!(
                settings_json.get("statusLine").is_some() || !path_possible,
                "a plain or short path was usable, so the status line must be there"
            );
            assert!(
                settings_json
                    .get("statusLine")
                    .is_none_or(|line| !line.is_null())
            );
            if let Some(line) = settings_json.get_mut("statusLine") {
                assert!(
                    line["command"]
                        .as_str()
                        .is_some_and(|command| command.ends_with(" --ade-hook claude_statusline"))
                );
                assert!(line.get("args").is_none());
                line["command"] = json!(format!(
                    "{} --ade-hook claude_statusline",
                    FORWARDER.replace('\\', "/")
                ));
            }
        } else {
            replace_forwarder(&mut settings_json["statusLine"]);
        }
        fs::write(settings, serde_json::to_vec(&settings_json).unwrap()).unwrap();

        self.native.pty.spawn(
            &spec,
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
    role: String,
    project: String,
    db: Connection,
    machine: FakeHandle,
    pty: Arc<ReplayPty>,
    repo: PathBuf,
    cwd: PathBuf,
    base: String,
    _scratch: TempDir,
}

impl Run {
    fn start(scenario: &str, prompt: Option<&'static str>) -> Option<Self> {
        Self::start_with_brief(scenario, prompt, None)
    }

    /// `brief` is the role's stored first prompt, written before the first start (core-ipc 15.4).
    fn start_with_brief(
        scenario: &str,
        prompt: Option<&'static str>,
        brief: Option<&str>,
    ) -> Option<Self> {
        // The real forwarder reaches the native Linux socket and the client runs in the native PTY.
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the native replay fixture needs a qualified socket, child process, and PTY",
            );
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (platform, machine) = fake::platform(FakeConfig::new(&root)).unwrap();
        let suffix = Uuid::now_v7().simple().to_string();
        let native = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix[16..].into()),
            paths_override: Some(platform.paths.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        machine.set_user(native.processes.current_user());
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
                "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at,first_prompt)
                 VALUES (?1,?2,'agent','Agent','claude_code','never_started',1,1,?3)",
                params![role, project, brief],
            )
            .unwrap();
            db
        };
        let version = Command::new(REPLAY).arg("--version").output().unwrap();
        assert!(version.status.success());
        let home = root.join("replay-home");
        fs::create_dir(&home).unwrap();
        let status = json!({"configDirectory":home,"authMethod":"claude.ai"}).to_string();
        machine.register_program(
            REPLAY,
            Arc::new(move |process, args| {
                if args == ["auth", "status"] {
                    process.write_out(status.as_bytes()).unwrap();
                } else {
                    process.write_out(&version.stdout).unwrap();
                }
            }),
        );
        let pty = Arc::new(ReplayPty {
            native,
            root,
            scenario: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("replay/scenarios")
                .join(scenario),
            output: Arc::new(Mutex::new(Vec::new())),
        });
        let core = replay_core(&machine, &pty);
        let mut legacy = core.connect();
        assert_eq!(core.greet(&mut *legacy)["features"], json!([]));
        drop(legacy);
        let mut stream = connect(&core);
        core.write(
            &mut *stream,
            &json!({"t":"req","id":2,"op":"account.register","op_id":Uuid::now_v7(),"args":{
                "client":"claude_code","kind":"subscription","path":home,"label":"Replay"
            }}),
        );
        let account = core.read(&mut *stream);
        assert_eq!(account["ok"], true, "{account}");
        let mut args = json!({
            "project_id":project,"role":{"key":"agent","title":"Agent"},
            "client":"claude_code","account_id":account["result"]["account"]["id"],
            "model":MODEL,"effort":EFFORT
        });
        if let Some(prompt) = prompt {
            args["prompt"] = json!(prompt);
        }
        core.write(
            &mut *stream,
            &json!({"t":"req","id":2,"op":"agent.start","op_id":Uuid::now_v7(),"args":args}),
        );
        let created = core.read(&mut *stream);
        assert_eq!(created["ok"], true, "{created}");
        let terminal = created["result"]["terminal"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            db.query_row(
                "SELECT role_id FROM terminals WHERE id = ?1",
                [&terminal],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            role
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM generations
                 WHERE terminal_id = ?1 AND n = 1 AND launch IS NOT NULL",
                [&terminal],
                |row| row.get::<_, u32>(0),
            )
            .unwrap(),
            1
        );
        Some(Self {
            stream,
            core,
            terminal,
            role,
            project,
            db,
            machine,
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
        assert_eq!(
            terminal["agent"]["session"]["resumable"],
            terminal["survivors"] == "none"
        );
        terminal
    }

    /// ADE-83: the recorded replay transcript reads back as the dialogue.
    fn dialogue(&mut self, session: &str, prompt: &str) {
        let response = self.core.request(
            &mut *self.stream,
            6,
            "dialogue.read",
            json!({"terminal_id": self.terminal}),
        );
        assert_eq!(response["ok"], true, "{response}");
        let result = &response["result"];
        assert_eq!(result["state"], "available", "{response}");
        assert_eq!(result["client"], "claude_code");
        assert_eq!(result["session_id"], session);
        assert_eq!(result["older"], false);
        let items = result["items"].as_array().unwrap();
        let says = |role: &str| {
            items
                .iter()
                .filter(|item| item["kind"] == "message" && item["role"] == role)
                .count()
        };
        assert!(
            items
                .iter()
                .any(|item| item["role"] == "user" && item["text"] == prompt),
            "the prompt is in the dialogue: {response}"
        );
        assert!(
            says("assistant") > 0,
            "the replay's reply is in the dialogue"
        );
        assert!(result["end"].as_u64().unwrap() <= result["size"].as_u64().unwrap());
        // A read after the end follows: nothing new.
        let follow = self.core.request(
            &mut *self.stream,
            7,
            "dialogue.read",
            json!({"terminal_id": self.terminal, "after": result["end"]}),
        );
        assert_eq!(follow["result"]["items"], json!([]), "{follow}");
    }

    fn usage(&mut self, session: &str, expected: (i64, i64, i64, i64)) {
        let totals: (i64, i64, i64, i64) = self.db.query_row(
            "SELECT SUM(input_tokens), SUM(cache_read_tokens), SUM(cache_write_tokens), SUM(output_tokens)
             FROM usage_buckets WHERE terminal_id = ?1 AND session_id = ?2 AND model = ?3",
            params![self.terminal, session, MODEL],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
        assert_eq!(totals, expected, "scenario usage");
        let response = self.core.request(
            &mut *self.stream,
            5,
            "agent.usage",
            json!({
                "from": "1970-01-01T00:00:00.000Z", "role_id": self.role,
            }),
        );
        assert_eq!(response["ok"], true, "{response}");
        assert!(response["result"]["next"].is_null());
        let buckets = response["result"]["buckets"].as_array().unwrap();
        let sum = |field| {
            buckets
                .iter()
                .map(|bucket| bucket["tokens"][field].as_i64().unwrap())
                .sum::<i64>()
        };
        assert!(
            buckets
                .iter()
                .all(|bucket| bucket["session_id"] == session && bucket["model"] == MODEL)
        );
        assert_eq!(
            (
                sum("input_tokens"),
                sum("cache_read_tokens"),
                sum("cache_write_tokens"),
                sum("output_tokens")
            ),
            expected,
            "scenario usage through IPC"
        );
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

    fn resume(&mut self, ended: &Value) {
        if ended["survivors"] == "possible" {
            // ADE-58 N1: on the real PTY, before any reboot evidence, the ended generation still
            // holds the lease, so Resume is refused before anything is admitted (adapters.md I4).
            self.core.write(
                &mut *self.stream,
                &json!({"t":"req","id":6,"op":"agent.relaunch","op_id":Uuid::now_v7(),"args":{
                    "role_id":self.role,"expect_generation":1,"session":"resume"
                }}),
            );
            let refused = self.core.read(&mut *self.stream);
            assert_eq!(refused["ok"], false, "{refused}");
            assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
            assert_eq!(
                refused["error"]["details"]["reason"], "lease_held",
                "{refused}"
            );
            assert_eq!(refused["error"]["admitted"], false, "{refused}");
            // Session containment keeps the lease until recovery has reboot evidence.
            self.core.stop(&mut *self.stream);
            self.machine
                .set_boot(BootId::parse("replay-fixture-reboot"));
            self.core = replay_core(&self.machine, &self.pty);
            self.stream = connect(&self.core);
        }
        self.core.write(
            &mut *self.stream,
            &json!({"t":"req","id":4,"op":"agent.relaunch","op_id":Uuid::now_v7(),"args":{
                "role_id":self.role,"expect_generation":1,"session":"resume"
            }}),
        );
        let result = self.core.read(&mut *self.stream);
        assert_eq!(result["ok"], true, "{result}");
    }

    fn stop(mut self) {
        self.core.stop(&mut *self.stream);
    }
}

fn replay_core(machine: &FakeHandle, pty: &Arc<ReplayPty>) -> Core {
    let mut platform = machine.another_instance();
    let mut client = machine.another_instance();
    platform.ipc = pty.native.ipc.clone();
    client.ipc = pty.native.ipc.clone();
    platform.shells = Arc::new(ReplayShells(platform.shells));
    platform.pty = pty.clone();
    Core::start(platform, client)
}

fn connect(core: &Core) -> Box<dyn IpcStream> {
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], greeting["features"]);
    assert_eq!(
        core.wait_initialized(&mut *stream)["result"]["core"]["state"],
        "ready"
    );
    stream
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
    run.dialogue(&session, PROMPT);
    assert!(run.output().contains(PROMPT));
    let commit = run.commit(
        "Document sandbox greeting",
        "greeting.txt",
        "Hello from the sandbox.\n",
    );
    run.resume(&ended);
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
fn the_first_prompt_launches_the_first_start_stays_as_the_brief_and_goes_with_the_role() {
    // The request brings no prompt of its own, so the stored one is the launch prompt.
    let Some(mut run) = Run::start_with_brief("ordinary.json", None, Some(PROMPT)) else {
        return;
    };
    run.working();
    run.wait("approval request", |terminal| {
        terminal["agent"]["state"] == "waiting_approval"
    });
    run.wait("work after approval", |terminal| {
        terminal["agent"]["state"] == "running"
    });
    run.idle();
    run.exited();
    assert!(run.output().contains(PROMPT));
    let stored = |run: &Run| -> (Option<i64>, Option<String>) {
        run.db
            .query_row(
                "SELECT removed_at, first_prompt FROM roles WHERE id = ?1",
                [&run.role],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    // The started role keeps its brief, and role.list says so without sending the text.
    assert_eq!(stored(&run), (None, Some(PROMPT.to_owned())));
    let listed = run.core.request(
        &mut *run.stream,
        7,
        "role.list",
        json!({"project_id": run.project}),
    );
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["result"]["roles"][0]["first_prompt_set"], true);
    assert!(!listed.to_string().contains(PROMPT));

    run.core.write(
        &mut *run.stream,
        &json!({"t":"req","id":8,"op":"role.remove","op_id":Uuid::now_v7(),"args":{"role_id":run.role}}),
    );
    let removed = run.core.read(&mut *run.stream);
    assert_eq!(removed["ok"], true, "{removed}");
    let (removed_at, prompt) = stored(&run);
    assert!(removed_at.is_some());
    assert_eq!(prompt, None);
    run.stop();
}

#[test]
fn a_handover_with_a_resume_or_a_prompt_is_refused_before_admission() {
    let Some(mut run) = Run::start("ordinary.json", Some(PROMPT)) else {
        return;
    };
    run.working();
    let relaunch = |run: &mut Run, id: u32, extra: Value| {
        let mut args = json!({
            "role_id": run.role, "expect_generation": 1, "handover": {"note": "skip"}
        });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        run.core.write(
            &mut *run.stream,
            &json!({"t":"req","id":id,"op":"agent.relaunch","op_id":Uuid::now_v7(),"args":args}),
        );
        run.core.read(&mut *run.stream)
    };
    for (id, extra, reason) in [
        (10, json!({"session": "resume"}), "handover_with_resume"),
        (
            11,
            json!({"session": "new", "prompt": "Do it"}),
            "prompt_with_handover",
        ),
        (
            12,
            json!({"session": "resume", "prompt": "Do it"}),
            "handover_with_resume",
        ),
    ] {
        let refused = relaunch(&mut run, id, extra);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        assert_eq!(refused["error"]["details"]["reason"], reason, "{refused}");
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
    }
    let stale = relaunch(
        &mut run,
        13,
        json!({"session": "new", "expect_generation": 2}),
    );
    assert_eq!(stale["error"]["code"], "generation_mismatch", "{stale}");
    assert_eq!(stale["error"]["admitted"], false, "{stale}");

    let handover = Uuid::now_v7().to_string();
    let preview = run.core.request(
        &mut *run.stream,
        14,
        "agent.handover_pack",
        json!({"role_id": run.role, "target": {"session": "new"}}),
    );
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["result"]["estimate"], true, "{preview}");
    assert!(!run.cwd.join(".adehq").exists());
    assert!(!run.pty.root.join("state/handovers").exists());
    let read = run.core.request(
        &mut *run.stream,
        15,
        "agent.handover_pack",
        json!({"role_id": Uuid::now_v7().to_string(), "handover_id": handover}),
    );
    assert_eq!(read["error"]["code"], "not_found", "{read}");
    run.core.write(
        &mut *run.stream,
        &json!({"t":"req","id":16,"op":"agent.handover_confirm","op_id":Uuid::now_v7(),"args":{
            "role_id": run.role, "handover_id": handover, "action": "cancel"
        }}),
    );
    let confirm = run.core.read(&mut *run.stream);
    assert_eq!(confirm["error"]["code"], "not_found", "{confirm}");

    // Nothing was admitted or stored, and the agent still runs its first generation.
    let count =
        |run: &Run, sql: &str| -> i64 { run.db.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        count(
            &run,
            "SELECT count(*) FROM operations WHERE op IN ('agent.relaunch', 'agent.handover_confirm')"
        ),
        0
    );
    assert_eq!(count(&run, "SELECT count(*) FROM role_handovers"), 0);
    let terminal = run.wait("the first generation still running", |terminal| {
        terminal["generation"] == 1 && terminal["agent"]["state"] != "ended"
    });
    assert!(terminal["agent"].get("handover").is_none());

    // Once the role has a handover row, role.list shows its newest one, as the store has it.
    let listed = run.core.request(
        &mut *run.stream,
        17,
        "role.list",
        json!({"project_id": run.project}),
    );
    assert!(
        listed["result"]["roles"][0].get("handover").is_none(),
        "{listed}"
    );
    let request = json!({
        "from": {"client": "claude_code", "model": "opus", "effort": null, "account_id": null, "session_id": "s1"},
        "to": {"client": "codex", "model": null, "effort": null, "account_id": null},
        "note": "request", "note_timeout_ms": 300000, "confirm": true, "owner_note_set": false
    });
    run.db
        .execute(
            "INSERT INTO role_handovers (id, role_id, terminal_id, op_id, kind, from_generation, phase,
              phase_started_at, request, note, pack_dir, created_at)
             VALUES (?1, ?2, ?3, ?4, 'other_client', 1, 'confirming', 1000, ?5,
              '{\"state\":\"received\",\"reason\":null,\"bytes\":9}', '/pack', 900)",
            params![
                handover,
                run.role,
                run.terminal,
                Uuid::now_v7().to_string(),
                request.to_string()
            ],
        )
        .unwrap();
    let listed = run.core.request(
        &mut *run.stream,
        18,
        "role.list",
        json!({"project_id": run.project}),
    );
    let shown = &listed["result"]["roles"][0]["handover"];
    assert_eq!(shown["id"], handover.as_str(), "{listed}");
    assert_eq!(shown["phase"], "confirming");
    assert_eq!(shown["running"], "none");
    assert_eq!(shown["input_held"], false);
    assert_eq!(shown["from"]["generation"], 1);
    assert_eq!(shown["to"]["client"], "codex");
    assert_eq!(shown["note"]["bytes"], 9);
    assert_eq!(shown["parts"], json!([]));
    run.db
        .execute("DELETE FROM role_handovers WHERE id = ?1", [&handover])
        .unwrap();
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
