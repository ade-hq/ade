//! `project.create` and its companions (ADE-113, projects.md 2.2 to 2.5 and 7), driven over the
//! socket of the built core with a temporary projects root and a fixture `claude` that counts its
//! launches. A crash is the core stopping at one of its fault points (`ADE_TEST_CREATE_FAULT`,
//! test build only) or being killed from outside.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{HostOs, IpcStream, Platform, PlatformConfig, host_os};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

#[path = "fixtures/claude/question.rs"]
mod claude_answers;
#[path = "fixtures/create_strictness.rs"]
mod create_strictness;
#[path = "fixtures/project_clone_https.rs"]
mod project_clone_https;
#[path = "fixtures/task_store.rs"]
mod task_store;

use project_clone_https::HttpsGit;

const BOUND: Duration = Duration::from_secs(20);
const CREATE_FEATURES: &[&str] = &["agents", "accounts", "create_project"];
const MEMORY_CREATE_SCOPE: &str = "ADE_MEMORY_CREATE_TEST_SCOPE";

/// How a scratch core is set up.
#[derive(Default, Clone)]
struct Setup {
    /// No `projects_root` setting: `~/project` of the scratch home, which does not exist yet.
    default_root: bool,
    /// This fixture runs on every native desktop OS.
    native_fixture: bool,
    /// Lines of the login shell's profile files (the core reads its Git environment from them).
    profile: Option<String>,
    /// The owner's global Git config.
    gitconfig: Option<String>,
    /// Git variables supplied by the Windows fixture owner.
    owner_git_paths: Option<[PathBuf; 2]>,
}

struct Client {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
}

impl Client {
    fn connect(platform: &Platform) -> Self {
        Self::connect_with(platform, CREATE_FEATURES)
    }

    fn connect_with(platform: &Platform, features: &[&str]) -> Self {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let stream = runtime
            .block_on(platform.ipc.connect(BOUND))
            .expect("the core's socket")
            .stream;
        let mut client = Self { stream, runtime };
        let welcome = client
            .exchange(&json!({
                "t": "hello", "protocol": {"versions": [1]},
                "client": {"name": "create-test", "version": "1"},
                "features": features
            }))
            .expect("welcome");
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        let offered = welcome["features"].as_array().unwrap();
        for feature in features {
            assert!(offered.contains(&json!(feature)), "{welcome}");
        }
        client
    }

    fn exchange(&mut self, frame: &Value) -> Result<Value, String> {
        let body = serde_json::to_vec(frame).unwrap();
        let size = u32::try_from(body.len() + 1).unwrap();
        self.runtime.block_on(async {
            timeout(BOUND, async {
                let stream = &mut self.stream;
                stream.write_u32(size).await.map_err(|e| e.to_string())?;
                stream.write_u8(0).await.map_err(|e| e.to_string())?;
                stream.write_all(&body).await.map_err(|e| e.to_string())?;
                let size = stream.read_u32().await.map_err(|e| e.to_string())? as usize;
                if !(2..=4_194_305).contains(&size) {
                    return Err("frame size".to_owned());
                }
                stream.read_u8().await.map_err(|e| e.to_string())?;
                let mut reply = vec![0; size - 1];
                stream
                    .read_exact(&mut reply)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::from_slice(&reply).map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|_| Err("timeout".to_owned()))
        })
    }

    /// A request; an error is a connection that broke, not a refusal.
    fn try_call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Result<Value, String> {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if let Some(op_id) = op_id {
            frame["op_id"] = json!(op_id);
        }
        let response = self.exchange(&frame)?;
        assert_eq!(response["id"], 1, "{response}");
        Ok(response)
    }

    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        self.try_call(op, args, op_id)
            .unwrap_or_else(|failure| panic!("{op}: {failure}"))
    }

    fn mutate(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, Some(Uuid::now_v7()))
    }
}

fn windows_creation_fixture_command(base: &Path, suffix: &str, fault: Option<&str>) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", "run_windows_creation_fixture"])
        .env("ADE_TEST_CREATE_ROOT", base)
        .env("ADE_TEST_CREATE_INSTANCE", suffix)
        .env_remove("ADE_TEST_CREATE_FAULT")
        .env_remove("ADE_TEST_PLAIN_OWNER_GIT")
        .stdin(Stdio::null());
    if let Some(fault) = fault {
        command.env("ADE_TEST_CREATE_FAULT", fault);
    }
    command
}

#[test]
#[ignore = "run by the Windows creation fixture as its core process"]
fn run_windows_creation_fixture() {
    use std::{ffi::OsStr, sync::Arc};

    use ade_core::supervisor::{LoopbackOptions, run_test_instance};
    use ade_platform::{BaseEnvironment, Environment, PlatformError, ShellInfo, Shells};

    struct FixtureShells {
        native: Arc<dyn Shells>,
        env: Environment,
    }

    impl Shells for FixtureShells {
        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.native.default_shell()
        }

        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.native.available()
        }

        fn base_environment(&self, _: bool) -> Result<BaseEnvironment, PlatformError> {
            Ok(BaseEnvironment {
                env: self.env.clone(),
                source: ade_platform::EnvSource::Inherited,
                warnings: Vec::new(),
            })
        }

        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<PathBuf, PlatformError> {
            self.native.resolve_program(name, env)
        }
    }

    let base = PathBuf::from(std::env::var_os("ADE_TEST_CREATE_ROOT").expect("fixture core root"));
    let suffix = std::env::var("ADE_TEST_CREATE_INSTANCE").expect("fixture core instance");
    let mut platform = native(&base, &suffix);
    let home = platform.paths.canonicalize(platform.paths.home()).unwrap();
    let mut env = platform.shells.base_environment(false).unwrap().env;
    // The hosted Git executable can be on the test process PATH.
    for key in ["PATH", "PATHEXT"] {
        if let Some(value) = std::env::var_os(key) {
            env.set(key, value);
        }
    }
    env.set("HOME", home.as_path().as_os_str());
    env.set("USERPROFILE", home.as_path().as_os_str());
    env.set("XDG_CONFIG_HOME", home.as_path().join(".config"));
    let owner_env = base.join("owner-git-paths.json");
    if owner_env.is_file() {
        let [git_dir, objects]: [PathBuf; 2] =
            serde_json::from_slice(&fs::read(owner_env).unwrap()).unwrap();
        env.set("GIT_DIR", git_dir);
        env.set("GIT_OBJECT_DIRECTORY", objects);
    }
    if std::env::var_os("ADE_TEST_PLAIN_OWNER_GIT").is_some() {
        let git = platform
            .shells
            .resolve_program(OsStr::new("git"), &env)
            .unwrap();
        plain_owner_git(&git, &base.join("projects"), &env);
        return;
    }
    platform.shells = Arc::new(FixtureShells {
        native: platform.shells,
        env,
    });

    let loopback = LoopbackOptions {
        test_root: base.clone(),
        port_file: base.join("port.json"),
        origin: "http://127.0.0.1".to_owned(),
    };
    run_test_instance(platform, loopback, suffix, None).unwrap();
}

struct Core {
    base: PathBuf,
    home: PathBuf,
    xdg: PathBuf,
    projects: PathBuf,
    suffix: String,
    state: PathBuf,
    platform: Platform,
    child: Option<Child>,
    main: Client,
    _scratch: TempDir,
}

fn native(base: &Path, suffix: &str) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(base.to_owned()),
        instance_suffix: Some(suffix.to_owned()),
        ..PlatformConfig::default()
    })
    .unwrap()
}

impl Core {
    fn start() -> Option<Self> {
        Self::start_with(&Setup::default(), None)
    }

    fn start_with(setup: &Setup, fault: Option<&str>) -> Option<Self> {
        if host_os() != HostOs::Linux && !setup.native_fixture {
            ade_platform::fixture_fs::left_out(
                "the default project creation fixture is only qualified on Linux",
            );
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let home = base.join("home");
        let xdg = base.join("xdg");
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = native(&base, &suffix);
        let projects = if setup.default_root {
            home.join("project")
        } else {
            base.join("projects")
        };
        for dir in [
            &home,
            &xdg,
            &base.join("config"),
            &base.join("claude-state"),
        ] {
            platform.paths.ensure_private_dir(dir).unwrap();
        }
        if !setup.default_root {
            platform.paths.ensure_private_dir(&projects).unwrap();
            fs::write(
                base.join("config/config.toml"),
                format!("config_version = 1\nprojects_root = {}\n", json!(projects)),
            )
            .unwrap();
        } else {
            fs::write(base.join("config/config.toml"), "config_version = 1\n").unwrap();
        }
        // The core finds a client on the login shell's PATH: the fixture lives in ~/.local/bin.
        let profile = format!(
            "{}export PATH=\"$HOME/.local/bin:$PATH\"\n",
            setup.profile.as_deref().unwrap_or_default()
        );
        for name in [".bash_profile", ".profile", ".zprofile"] {
            fs::write(home.join(name), &profile).unwrap();
        }
        let fish = home.join(".config/fish");
        fs::create_dir_all(&fish).unwrap();
        fs::write(
            fish.join("config.fish"),
            "fish_add_path --prepend $HOME/.local/bin\n",
        )
        .unwrap();
        if let Some(config) = &setup.gitconfig {
            fs::write(home.join(".gitconfig"), config).unwrap();
        }
        if let Some(paths) = &setup.owner_git_paths {
            fs::write(
                base.join("owner-git-paths.json"),
                serde_json::to_vec(paths).unwrap(),
            )
            .unwrap();
        }
        let state = platform.paths.dirs().state.clone();
        let child = Self::spawn(&base, &home, &xdg, &suffix, fault);
        let main = Client::connect_when_up(&platform, &child);
        let mut core = Self {
            base,
            home,
            xdg,
            projects,
            suffix,
            state,
            platform,
            child: Some(child),
            main,
            _scratch: scratch,
        };
        core.ready();
        Some(core)
    }

    fn spawn(base: &Path, home: &Path, xdg: &Path, suffix: &str, fault: Option<&str>) -> Child {
        if host_os() == HostOs::Windows {
            return windows_creation_fixture_command(base, suffix, fault)
                .spawn()
                .unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_ade-core"));
        command
            .args(["--service", "--test-loopback"])
            .arg(base.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(base)
            .args(["--test-instance", suffix])
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", xdg)
            .env_remove("ADE_TEST_CREATE_FAULT")
            .stdin(Stdio::null());
        // The memory cases run in a delegated scope. The native core needs
        // its user bus address to verify delegation and offer control.
        if std::env::var_os(MEMORY_CREATE_SCOPE).is_none() {
            command.env_remove("DBUS_SESSION_BUS_ADDRESS");
        }
        if let Some(fault) = fault {
            command.env("ADE_TEST_CREATE_FAULT", fault);
        }
        command.spawn().unwrap()
    }

    fn ready(&mut self) {
        self.until("core ready", |core| {
            core.main
                .try_call("core.status", json!({}), None)
                .is_ok_and(|status| status["result"]["core"]["state"] == "ready")
        });
    }

    /// The core stops as a power cut would, and starts again (optionally with a fault point).
    fn crash_and_restart(&mut self, fault: Option<&str>) {
        let mut child = self.child.take().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        self.restart(fault);
    }

    /// The core is killed and stays down, so that its store can be edited.
    fn kill(&mut self) {
        let mut child = self.child.take().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }

    /// The core has stopped by itself (a fault point); wait for it and start it again.
    fn wait_for_crash_and_restart(&mut self, fault: Option<&str>) {
        let mut child = self.child.take().unwrap();
        let deadline = Instant::now() + BOUND;
        while child.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "the core did not stop at its fault point"
            );
            thread::sleep(Duration::from_millis(50));
        }
        self.restart(fault);
    }

    fn restart(&mut self, fault: Option<&str>) {
        // A core that stopped without cleaning up leaves its port file, which a new core will not
        // overwrite.
        let _ = fs::remove_file(self.base.join("port.json"));
        let child = Self::spawn(&self.base, &self.home, &self.xdg, &self.suffix, fault);
        self.main = Client::connect_when_up(&self.platform, &child);
        self.child = Some(child);
        self.ready();
    }

    fn until(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn call(&mut self, op: &str, args: Value) -> Value {
        self.main.call(op, args, None)
    }

    fn mutate(&mut self, op: &str, args: Value) -> Value {
        self.main.mutate(op, args)
    }

    fn database(&self) -> Connection {
        Connection::open_with_flags(
            self.state.join("ade.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
    }

    /// A second connection, for a request that waits while another one is answered.
    fn another(&self) -> Client {
        Client::connect(&native(&self.base, &self.suffix))
    }

    fn launches(&self) -> usize {
        fs::read_to_string(self.base.join("claude-state/launches"))
            .map_or(0, |text| text.lines().count())
    }

    /// A registered Claude account whose client is the counting fixture.
    fn account(&mut self, label: &str) -> String {
        let created = self.mutate(
            "account.create",
            json!({"client": "claude_code", "label": label, "kind": "subscription"}),
        );
        assert_eq!(created["ok"], true, "{created}");
        let id = created["result"]["account"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let bin = self.home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        let client = bin.join("claude");
        let state = self.base.join("claude-state");
        ade_platform::fixture_fs::write_script(
            &client,
            &format!(
                "#!/bin/sh\n\
                 state='{state}'\n\
                 if [ \"$1\" = --version ]; then echo '2.1.341 (Claude Code)'; exit 0; fi\n\
                 name=$(basename \"$CLAUDE_CONFIG_DIR\")\n\
                 if [ \"$1\" = auth ]; then\n\
                 \x20 if [ -e \"$state/signedout-$name\" ]; then\n\
                 \x20   printf '{{\"configDirectory\":\"%s\",\"authMethod\":\"none\"}}' \"$CLAUDE_CONFIG_DIR\"\n\
                 \x20   exit 1\n\
                 \x20 fi\n\
                 \x20 printf '{{\"configDirectory\":\"%s\",\"authMethod\":\"claude.ai\"}}' \"$CLAUDE_CONFIG_DIR\"\n\
                 \x20 exit 0\n\
                 fi\n\
                 if [ \"$1\" = --safe-mode ] && [ -e \"$state/signedout-$name\" ]; then\n\
                 \x20 read -r request\n\
                 \x20 printf '%s\\n' '{nobody}'\n\
                 \x20 exit 0\n\
                 fi\n\
                 {question}\
                 printf '%s\\n' \"$@\" >> \"$state/arguments\"\n\
                 echo launched >> \"$state/launches\"\n\
                 exec sleep 600\n",
                state = state.display(),
                nobody = claude_answers::nobody_line(),
                question = claude_answers::script()
            ),
            0o755,
        )
        .unwrap();
        assert!(
            Command::new("chmod")
                .arg("755")
                .arg(&client)
                .status()
                .unwrap()
                .success()
        );
        self.check_sign_in(&id);
        id
    }

    fn check_sign_in(&mut self, account: &str) {
        let signed = self.call("account.check_sign_in", json!({"account_id": account}));
        assert_eq!(signed["ok"], true, "{signed}");
    }

    /// The account's home folder name, which the fixture client's sign-out marker is named after.
    fn sign_out(&self, account: &str) {
        let database = self.database();
        let home: String = database
            .query_row(
                "SELECT home_path FROM accounts WHERE id = ?1",
                [account],
                |row| row.get(0),
            )
            .unwrap_or_default();
        let name = Path::new(&home)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        fs::write(
            self.base
                .join("claude-state")
                .join(format!("signedout-{name}")),
            b"",
        )
        .unwrap();
    }

    fn plan(&mut self, args: &Value) -> (Value, String) {
        let response = self.call("project.plan", json!({"args": args}));
        assert_eq!(response["ok"], true, "{response}");
        (
            response["result"]["plan"].clone(),
            response["result"]["plan_hash"].as_str().unwrap().to_owned(),
        )
    }

    fn plan_continue(&mut self, id: &str) -> (Value, String) {
        let response = self.call("project.plan", json!({"continue": id}));
        assert_eq!(response["ok"], true, "{response}");
        (
            response["result"]["plan"].clone(),
            response["result"]["plan_hash"].as_str().unwrap().to_owned(),
        )
    }

    /// Plan the answers and approve the plan as it stands.
    fn create(&mut self, args: &Value) -> Value {
        let (plan, hash) = self.plan(args);
        assert_eq!(plan["problems"], json!([]), "{plan}");
        self.mutate("project.create", json!({"args": args, "plan_hash": hash}))
    }

    fn continue_creation(&mut self, id: &str) -> Value {
        let (plan, hash) = self.plan_continue(id);
        assert_eq!(plan["problems"], json!([]), "{plan}");
        self.mutate("project.create", json!({"continue": id, "plan_hash": hash}))
    }

    fn list(&mut self) -> Value {
        let list = self.call("project.list", json!({}));
        assert_eq!(list["ok"], true, "{list}");
        list["result"].clone()
    }

    fn creations(&mut self) -> Vec<Value> {
        self.list()["creations"].as_array().unwrap().clone()
    }

    fn creation(&mut self, id: &str) -> Option<Value> {
        self.creations()
            .into_iter()
            .find(|creation| creation["id"] == id)
    }

    fn projects(&mut self) -> Vec<Value> {
        self.list()["projects"].as_array().unwrap().clone()
    }

    fn roles(&mut self, project: &str) -> Vec<Value> {
        let roles = self.call("role.list", json!({"project_id": project}));
        assert_eq!(roles["ok"], true, "{roles}");
        roles["result"]["roles"].as_array().unwrap().clone()
    }

    fn terminals(&mut self, project: &str) -> Vec<Value> {
        let terminals = self.call("terminal.list", json!({"project_id": project}));
        assert_eq!(terminals["ok"], true, "{terminals}");
        terminals["result"]["terminals"].as_array().unwrap().clone()
    }

    fn operations(&self, op: &str) -> i64 {
        self.database()
            .query_row(
                "SELECT count(*) FROM operations WHERE op = ?1",
                [op],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn role_account(&self, role_id: &str) -> Option<String> {
        self.database()
            .query_row(
                "SELECT account_id FROM role_accounts WHERE role_id = ?1",
                [role_id],
                |row| row.get(0),
            )
            .ok()
    }
}

impl Client {
    /// The core was just started: its socket appears a moment later.
    fn connect_when_up(platform: &Platform, child: &Child) -> Self {
        let _ = child;
        Self::connect(platform)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if let Some(mut child) = self.child.take() {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

fn role(key: &str, start: &str, account: Option<&str>) -> Value {
    let mut role = json!({"key": key, "title": key, "client": "claude_code", "start": start});
    if let Some(account) = account {
        role["account_id"] = json!(account);
    }
    role
}

fn team(key: &str, account: Option<&str>) -> Value {
    json!({
        "name": "Created", "key": key, "code": {"kind": "new"}, "agent_mode": "team",
        "roles": [role("pm", "now", account), role("lead", "later", account)]
    })
}

fn single_later(key: &str) -> Value {
    json!({
        "name": "Created", "key": key, "code": {"kind": "new"}, "agent_mode": "single",
        "roles": [role("agent", "later", None)]
    })
}

fn clone_args(key: &str, url: &str) -> Value {
    let mut args = single_later(key);
    args["code"] = json!({"kind": "clone", "url": url});
    args
}

fn https_git() -> (TempDir, HttpsGit, String) {
    let scratch = tempfile::tempdir().unwrap();
    let repo = scratch.path().join("source");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--initial-branch=fixture"]);
    fs::write(repo.join("readme.txt"), b"cloned over HTTPS\n").unwrap();
    git(&repo, &["add", "readme.txt"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "Fixture",
        ],
    );
    git(&repo, &["update-server-info"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let server = HttpsGit::start(scratch.path(), repo.join(".git"));
    (scratch, server, commit)
}

fn clone_setup(server: &HttpsGit, askpass: Option<&Path>) -> Setup {
    let mut gitconfig = if host_os() == HostOs::Windows {
        format!(
            "[http]\n\tsslCAInfo = {}\n\tschannelUseSSLCAInfo = true\n\tproxy =\n[core]\n\tautocrlf = false\n[credential]\n\tuseHttpPath = true\n",
            json!(server.cert),
        )
    } else {
        format!(
            "[http]\n\tsslCAInfo = {}\n\tproxy =\n[credential]\n\tuseHttpPath = true\n",
            server.cert.display(),
        )
    };
    if let Some(askpass) = askpass {
        if host_os() == HostOs::Windows {
            gitconfig.push_str(&format!("[core]\n\taskPass = {}\n", json!(askpass)));
        } else {
            gitconfig.push_str(&format!("[core]\n\taskPass = {}\n", askpass.display()));
        }
    }
    Setup {
        default_root: true,
        native_fixture: true,
        owner_git_paths: None,
        gitconfig: Some(gitconfig),
        // Windows covers Git core.askPass; the Unix profile supplies GIT_ASKPASS.
        profile: askpass.map(|path| {
            format!(
                "export GIT_ASKPASS='{}' SSH_ASKPASS='{}'\n",
                path.display(),
                path.display(),
            )
        }),
    }
}

#[test]
fn populated_store_preserves_creations_and_admits_the_clone_kind() {
    const PREVIOUS: u32 = 13;
    const CURRENT: u32 = 53;
    let root = tempfile::tempdir().unwrap();
    let (platform, _) =
        ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");

    let read_creations = |connection: &Connection| {
        let mut statement = connection
            .prepare("SELECT * FROM project_creations ORDER BY id")
            .unwrap();
        let columns = statement.column_count();
        statement
            .query_map([], |row| {
                (0..columns)
                    .map(|column| row.get::<_, rusqlite::types::Value>(column))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let set_clone_kind = "UPDATE project_creations SET kind = 'clone' WHERE id = 'creation'";
    let before = Connection::open(&database).unwrap();
    task_store::legacy_schema(&before, 9);
    before
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    for schema in [
        include_str!("../src/store/schema-v10.sql"),
        include_str!("../src/store/schema-v11.sql"),
        include_str!("../src/store/schema-v12.sql"),
        include_str!("../src/store/schema-v13.sql"),
    ] {
        before.execute_batch(schema).unwrap();
    }
    before
        .pragma_update(None, "user_version", PREVIOUS)
        .unwrap();
    before
        .execute_batch(
            "INSERT INTO project_creations (
            id, op_id, key, name, kind, path, canonical_path, agent_mode, plan, plan_hash,
            args, steps, project_id, state, failure, left_paths, created_at, updated_at
         ) VALUES ('picked', 'latest', 'shop', 'Shop', 'folder', '/shop', '/shop', 'team',
            '{}', 'picked-hash', '{}', '{}', 'p', 'failed', '{}', '[\"/shop\"]', 3, 4);",
        )
        .unwrap();
    assert_eq!(
        before
            .execute(set_clone_kind, [])
            .unwrap_err()
            .sqlite_error()
            .unwrap()
            .extended_code,
        rusqlite::ffi::SQLITE_CONSTRAINT_CHECK,
    );
    let expected = read_creations(&before);
    assert_eq!(expected.len(), 2);
    drop(before);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = ade_core::store::Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(u64::from(CURRENT)));
    let after = Connection::open(&database).unwrap();
    let backup_name: String = after
        .query_row(
            "SELECT path FROM backups WHERE from_version = ?1 AND to_version = ?2",
            rusqlite::params![PREVIOUS, PREVIOUS + 1],
            |row| row.get(0),
        )
        .unwrap();
    let backup = Connection::open_with_flags(
        paths.dirs().state.join("backups").join(backup_name),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let backup_version: u32 = backup
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(backup_version, PREVIOUS);
    assert_eq!(read_creations(&backup), expected);

    assert_eq!(read_creations(&after), expected);
    assert_eq!(after.execute(set_clone_kind, []).unwrap(), 1);
    assert_eq!(
        after
            .execute(
                "UPDATE project_creations SET state = 'failed' WHERE id = 'creation'",
                []
            )
            .unwrap_err()
            .sqlite_error()
            .unwrap()
            .extended_code,
        rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE,
    );
    let backups = |connection: &Connection| {
        connection
            .query_row("SELECT COUNT(*) FROM backups", [], |row| {
                row.get::<_, u32>(0)
            })
            .unwrap()
    };
    assert_eq!(backups(&after), CURRENT - PREVIOUS);
    drop(store);
    let reopened = ade_core::store::Store::open(paths, &guard).unwrap();
    assert_eq!(reopened.status().unwrap().last_backup, status.last_backup);
    assert_eq!(backups(&after), CURRENT - PREVIOUS);
}

#[test]
fn clone_plan_accepts_ssh_and_refuses_credentials_without_a_receipt_or_folder() {
    let Some(mut core) = Core::start() else {
        return;
    };
    for url in [
        "ssh://git@git.example.org:2222/team/repo.git",
        "git@git.example.org:team/repo.git",
    ] {
        let (plan, _) = core.plan(&clone_args("accepted", url));
        assert_eq!(plan["problems"], json!([]));
        assert_eq!(plan["clone_url"], url);
    }
    let sample = Uuid::now_v7().simple().to_string();
    for url in [
        format!("https://{sample}@git.example.org/team/repo.git"),
        format!("https://git.example.org/team/repo.git?access_token={sample}"),
        format!("ssh://git:{sample}@git.example.org/team/repo.git"),
        format!("git@git.example.org:team/repo.git#{sample}"),
        format!("http://git.example.org/{sample}.git"),
    ] {
        let args = clone_args("rejected", &url);
        let (plan, hash) = core.plan(&args);
        assert_eq!(plan["problems"][0]["pointer"], "/code/url");
        assert!(plan.get("clone_url").is_none());
        assert!(!plan.to_string().contains(&sample));
        let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
        assert_eq!(error_code(&response), "invalid_argument");
        assert!(!response.to_string().contains(&sample));
    }
    assert!(!core.projects.join("rejected").exists());
    assert!(core.creations().is_empty());
    assert_eq!(core.operations("project.create"), 0);
    for filename in ["ade.sqlite3", "ade.sqlite3-wal"] {
        let path = core.state.join(filename);
        if path.exists() {
            let bytes = fs::read(path).unwrap();
            assert!(
                !bytes
                    .windows(sample.len())
                    .any(|chunk| chunk == sample.as_bytes())
            );
        }
    }
}

#[test]
fn clone_over_https_keeps_the_remote_branch_and_commit() {
    let (_scratch, server, commit) = https_git();
    let mut core = Core::start_with(&clone_setup(&server, None), None).unwrap();
    let url = server.url("sample.git");
    let args = clone_args("copied", &url);
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]));
    assert_eq!(plan["clone_url"], url);
    assert_eq!(plan["branch"], Value::Null);
    assert_eq!(plan["writes"][2]["what"], "clone");
    assert!(!core.projects.exists());
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["result"]["creation"]["state"], "done");
    assert_eq!(response["result"]["project"]["default_branch"], "fixture");
    let target = core.projects.join("copied");
    assert_eq!(git(&target, &["rev-parse", "HEAD"]).trim(), commit);
    assert_eq!(
        git(
            &target,
            &["config", "--local", "--get", "remote.origin.url"]
        )
        .trim(),
        url
    );
    assert_eq!(
        fs::read(target.join("readme.txt")).unwrap(),
        b"cloned over HTTPS\n"
    );
}

#[test]
fn clone_authentication_fails_without_running_askpass_and_stderr_keeps_only_the_host() {
    let (scratch, server, _) = https_git();
    let ran = scratch.path().join("askpass-ran");
    let askpass = if host_os() == HostOs::Windows {
        windows_askpass(scratch.path(), &ran)
    } else {
        let askpass = scratch.path().join("askpass");
        ade_platform::fixture_fs::write_script(
            &askpass,
            &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display()),
            0o700,
        )
        .unwrap();
        assert!(
            Command::new("chmod")
                .arg("700")
                .arg(&askpass)
                .status()
                .unwrap()
                .success()
        );
        askpass
    };
    let mut core = Core::start_with(&clone_setup(&server, Some(&askpass)), None).unwrap();

    let response = core.create(&clone_args("private", &server.url("private.git")));
    assert_eq!(error_code(&response), "git_failed", "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], "clone_auth_required",
        "{response}"
    );
    assert_eq!(response["error"]["details"]["exit_code"], 128);
    assert!(!ran.exists());

    let response = core.create(&clone_args("missing", &server.url("missing.git")));
    assert_eq!(error_code(&response), "git_failed", "{response}");
    let tail = response["error"]["details"]["stderr_tail"]
        .as_str()
        .unwrap();
    assert!(tail.contains("127.0.0.1"));
    assert!(!tail.contains("https://") && !tail.contains("missing.git"));
    assert!(core.projects().is_empty());
}

#[test]
fn clone_timeouts_offer_terminal_and_folder_recovery() {
    let (_scratch, server, _) = https_git();
    let setup = clone_setup(&server, None);
    let args = clone_args("stalled", &server.url("stalled.git"));
    for (fault, code) in [
        ("clone_low_speed=fail", "git_failed"),
        ("clone_deadline=fail", "timeout"),
    ] {
        let mut core = Core::start_with(&setup, Some(fault)).unwrap();
        let response = core.create(&args);
        assert_eq!(error_code(&response), code, "{response}");
        let error = &response["error"];
        assert_eq!(
            error["message"],
            "Clone in a terminal tab, then choose that folder"
        );
        let details = &error["details"];
        if code == "git_failed" {
            assert_eq!(details["reason"], "clone_timeout");
            assert_eq!(details["exit_code"], 128);
            let tail = details["stderr_tail"].as_str().unwrap();
            assert!(tail.contains("127.0.0.1"), "{tail}");
            assert!(!tail.contains("stalled.git"), "{tail}");
        } else {
            assert_eq!(details["phase"], "clone");
            assert_eq!(details["after_ms"], 1000);
        }
        let creation = failed_creation(&mut core);
        assert_eq!(creation["failure"]["step"], "repository");
        assert_eq!(creation["failure"]["error"]["code"], code);
        assert_eq!(
            creation["failure"]["next"],
            json!(["retry", "open_as_folder"])
        );
        assert!(core.projects().is_empty());
    }
}

#[test]
fn a_clone_interrupted_after_checkout_is_adopted_without_another_fetch() {
    let (_scratch, server, commit) = https_git();
    let mut core =
        Core::start_with(&clone_setup(&server, None), Some("after_clone=crash")).unwrap();
    let args = clone_args("interrupted", &server.url("sample.git"));
    let (_, hash) = core.plan(&args);
    let response = core.main.try_call(
        "project.create",
        json!({"args": args, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(
        response.is_err(),
        "the core should stop before journaling the clone, got {response:?}"
    );
    core.wait_for_crash_and_restart(None);
    let failed = failed_creation(&mut core);
    assert_eq!(failed["kind"], "clone");
    assert_eq!(failed["failure"]["step"], "repository");
    assert_eq!(failed["failure"]["error"]["code"], "interrupted");
    assert!(
        failed["failure"]["error"]["details"]
            .get("survivors")
            .is_none()
    );
    let id = failed["id"].as_str().unwrap();
    let target = core.projects.join("interrupted");
    assert_eq!(git(&target, &["rev-parse", "HEAD"]).trim(), commit);
    drop(server);

    let owner_file = target.join("local.txt");
    fs::write(&owner_file, b"local work").unwrap();
    let (plan, _) = core.plan_continue(id);
    assert_eq!(plan["problems"][0]["code"], "folder_not_empty");
    assert_eq!(fs::read(&owner_file).unwrap(), b"local work");
    fs::remove_file(owner_file).unwrap();
    let (plan, _) = core.plan_continue(id);
    assert_eq!(plan["found"], "own_leftover");
    assert!(
        plan["writes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|write| write["what"] == "clone" && write["state"] == "done")
    );
    let done = core.continue_creation(id);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["result"]["creation"]["state"], "done");
    assert_eq!(core.projects().len(), 1);
    assert_eq!(git(&target, &["rev-parse", "HEAD"]).trim(), commit);
}

/// Git for the test's own setup and checks. A commit would start a detached `git maintenance run
/// --auto`, which takes and drops `.git/objects/maintenance.lock` some milliseconds later: a
/// background writer of its own in the folders whose bytes these tests compare. It is switched off
/// here; the core's Git calls are not touched. `GIT_OPTIONAL_LOCKS` stays unset so that a control
/// run of `git status` behaves as an owner's would.
fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(directory)
        .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
        .args(arguments)
        .env_remove("GIT_OPTIONAL_LOCKS")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn commit_count(directory: &Path) -> usize {
    git(directory, &["rev-list", "--count", "--all"])
        .trim()
        .parse()
        .unwrap()
}

/// Every file under a folder with its contents, hashed: the byte-identical check.
fn digest(path: &Path) -> String {
    fn walk(path: &Path, hasher: &mut Sha256) {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for entry in entries {
            hasher.update(entry.to_string_lossy().as_bytes());
            if entry.is_dir() {
                walk(&entry, hasher);
            } else {
                hasher.update(fs::read(&entry).unwrap());
            }
        }
    }
    let mut hasher = Sha256::new();
    walk(path, &mut hasher);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every entry of the folder with the hash of its bytes, for naming what differs when `digest`
/// does. The assertions compare `digest`; this only fills their failure message.
fn snapshot(path: &Path) -> std::collections::BTreeMap<PathBuf, String> {
    fn walk(path: &Path, seen: &mut std::collections::BTreeMap<PathBuf, String>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap().path();
            if entry.is_dir() {
                seen.insert(entry.clone(), "directory".to_owned());
                walk(&entry, seen);
            } else {
                let mut hasher = Sha256::new();
                hasher.update(fs::read(&entry).unwrap());
                seen.insert(
                    entry,
                    hasher
                        .finalize()
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect(),
                );
            }
        }
    }
    let mut seen = std::collections::BTreeMap::new();
    walk(path, &mut seen);
    seen
}

/// The paths of the folder that were added, removed or changed since `before`.
fn changed_paths(path: &Path, before: &std::collections::BTreeMap<PathBuf, String>) -> String {
    let now = snapshot(path);
    let mut lines = Vec::new();
    for (entry, hash) in &now {
        match before.get(entry) {
            None => lines.push(format!("added {}", entry.display())),
            Some(old) if old != hash => lines.push(format!("changed {}", entry.display())),
            Some(_) => {}
        }
    }
    for entry in before.keys().filter(|entry| !now.contains_key(*entry)) {
        lines.push(format!("removed {}", entry.display()));
    }
    lines.join("; ")
}

fn error_code(response: &Value) -> &str {
    assert_eq!(response["ok"], false, "{response}");
    response["error"]["code"].as_str().unwrap()
}

/// Only an entry of the folder whose name does not start with `.git`.
fn entries(path: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_new_project_is_created_in_a_missing_root_with_one_commit_and_one_launch() {
    let setup = Setup {
        default_root: true,
        ..Setup::default()
    };
    let Some(mut core) = Core::start_with(&setup, None) else {
        return;
    };
    assert!(!core.projects.exists(), "the default root is missing");
    let account = core.account("Main");
    let response = core.create(&team("first", Some(&account)));
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    let id = creation["id"].as_str().unwrap().to_owned();
    let target = core.projects.join("first");
    assert!(target.join(".git").is_dir());
    assert_eq!(entries(&target), [".git"]);
    assert_eq!(commit_count(&target), 1);
    let message = git(&target, &["log", "-1", "--format=%B"]);
    assert!(
        message
            .lines()
            .any(|line| line == format!("ADE-Create: {id}")),
        "{message}"
    );
    assert_eq!(
        git(&target, &["log", "-1", "--format=%an <%ae>"]).trim(),
        "ADE <ade@example.invalid>"
    );
    assert_eq!(
        git(&target, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "main"
    );
    // Registered as a team, one project, the PM started once, the lead waiting with its account.
    let project = response["result"]["project"].clone();
    assert_eq!(project["agent_mode"], "team", "{project}");
    assert!(project.get("creation").is_none(), "{project}");
    let listed = core.projects();
    assert_eq!(listed.len(), 1);
    let project_id = project["id"].as_str().unwrap();
    let roles = core.roles(project_id);
    assert_eq!(roles.len(), 2, "{roles:?}");
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    let lead = roles.iter().find(|role| role["key"] == "lead").unwrap();
    assert_ne!(pm["state"], "never_started", "{pm}");
    assert_eq!(lead["state"], "never_started", "{lead}");
    assert_eq!(
        core.role_account(lead["id"].as_str().unwrap()).as_deref(),
        Some(account.as_str())
    );
    until_launches(&mut core, 1);
    assert_eq!(core.terminals(project_id).len(), 1);
    // The same request again returns the stored answer and starts nothing.
    assert!(core.creations().is_empty(), "a done creation is not listed");
}

#[test]
fn a_waiting_role_keeps_the_wizards_server_without_an_account() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let mut args = single_later("own-server");
    let choice = json!({"address": "http://nas:11434/v1", "model": "work"});
    args["roles"][0]["client"] = json!("open_code2");
    args["roles"][0]["local"] = choice.clone();
    let response = core.create(&args);
    assert_eq!(response["ok"], true, "{response}");
    let project = response["result"]["project"]["id"].as_str().unwrap();
    let roles = core.roles(project);
    assert_eq!(roles[0]["local"]["address"], choice["address"]);
    assert_eq!(roles[0]["local"]["model"], choice["model"]);
    assert_eq!(roles[0]["state"], "never_started");
    assert!(
        core.role_account(roles[0]["id"].as_str().unwrap())
            .is_none()
    );
    assert!(core.terminals(project).is_empty());
}

/// The first start and the waiting roles take the owner's setting for new roles, one on OpenCode
/// too.
#[test]
fn a_created_project_gives_its_roles_the_permission_of_the_setting() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let full = json!({"id": "new_roles_permission", "value": "full"});
    assert_eq!(core.call("settings.set", full)["ok"], true);
    let mut args = team("first", Some(&account));
    let mut open = role("open", "later", None);
    open["client"] = json!("open_code2");
    args["roles"].as_array_mut().unwrap().push(open);
    let response = core.create(&args);
    assert_eq!(response["ok"], true, "{response}");
    let project = response["result"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let roles = core.roles(&project);
    let permission = |key: &str| {
        let role = roles.iter().find(|role| role["key"] == key).unwrap();
        role["profile"]["permission"].clone()
    };
    assert_eq!(permission("pm"), "full", "{roles:?}");
    assert_eq!(permission("lead"), "full", "{roles:?}");
    assert_eq!(permission("open"), "full", "{roles:?}");
    until_launches(&mut core, 1);
    let arguments = fs::read_to_string(core.base.join("claude-state/arguments")).unwrap();
    assert!(
        arguments.contains("--permission-mode\nbypassPermissions\n"),
        "{arguments}"
    );
}

fn until_launches(core: &mut Core, wanted: usize) {
    core.until("the fixture client's launch", |core| {
        core.launches() == wanted
    });
}

#[test]
fn a_plan_that_changed_or_a_folder_with_a_file_writes_nothing() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let args = single_later("raced");
    let (_, hash) = core.plan(&args);
    let target = core.projects.join("raced");
    // An empty folder appears between the plan and the «Да»: the plan changed.
    fs::create_dir(&target).unwrap();
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "plan_changed", "{response}");
    assert_eq!(response["error"]["admitted"], false);
    assert_eq!(response["error"]["details"]["plan"]["found"], "empty_dir");
    assert!(entries(&target).is_empty());
    // A file in it is a refusal before the hash is compared.
    fs::write(target.join("notes.txt"), b"mine").unwrap();
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "folder_not_empty", "{response}");
    assert_eq!(entries(&target), ["notes.txt"]);
    assert!(core.projects().is_empty());
    assert!(core.creations().is_empty());
    assert_eq!(core.operations("project.create"), 0);
}

/// The creation that a crash left, found in the list.
fn failed_creation(core: &mut Core) -> Value {
    let mut found = None;
    core.until("the creation to be failed", |core| {
        found = core
            .creations()
            .into_iter()
            .find(|creation| creation["state"] == "failed");
        found.is_some()
    });
    found.unwrap()
}

fn assert_one_of_everything(core: &mut Core, key: &str) {
    let target = core.projects.join(key);
    assert_eq!(entries(&target), [".git"]);
    assert_eq!(commit_count(&target), 1);
    let projects = core.projects();
    assert_eq!(projects.len(), 1, "{projects:?}");
    let roles = core.roles(projects[0]["id"].as_str().unwrap());
    assert_eq!(roles.len(), 2, "{roles:?}");
    assert_eq!(core.launches(), 1, "exactly one launch of the PM");
}

#[test]
fn a_crash_at_each_git_and_register_point_continues_to_one_of_everything() {
    for (index, point) in [
        "init_entered",
        "after_init",
        "after_commit",
        "after_register",
    ]
    .into_iter()
    .enumerate()
    {
        let Some(mut core) = Core::start_with(&Setup::default(), Some(&format!("{point}=crash")))
        else {
            return;
        };
        let account = core.account("Main");
        let key = format!("crash-{index}");
        let args = team(&key, Some(&account));
        let (plan, hash) = core.plan(&args);
        assert_eq!(plan["problems"], json!([]), "{point}: {plan}");
        // The core stops inside this request.
        let broken = core.main.try_call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        );
        assert!(broken.is_err(), "{point}: the core answered {broken:?}");
        core.wait_for_crash_and_restart(None);
        let failed = failed_creation(&mut core);
        assert_eq!(
            failed["failure"]["error"]["code"], "interrupted",
            "{point}: {failed}"
        );
        let id = failed["id"].as_str().unwrap().to_owned();
        let response = core.continue_creation(&id);
        assert_eq!(response["ok"], true, "{point}: {response}");
        assert_eq!(response["result"]["creation"]["state"], "done", "{point}");
        assert_one_of_everything(&mut core, &key);
    }
}

#[test]
fn a_crash_after_the_starts_admission_leaves_no_launch_and_a_lost_tab() {
    let Some(mut core) = Core::start_with(&Setup::default(), Some("start_admitted=crash")) else {
        return;
    };
    let account = core.account("Main");
    let args = team("lost-start", Some(&account));
    let (_, hash) = core.plan(&args);
    let broken = core.main.try_call(
        "project.create",
        json!({"args": args, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(broken.is_err(), "{broken:?}");
    core.wait_for_crash_and_restart(None);
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    let response = core.continue_creation(&id);
    assert_eq!(response["ok"], true, "{response}");
    let project = response["result"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The start was admitted, so it is never sent again: no launch, and the tab is lost until the
    // owner restarts it by hand.
    assert_eq!(core.launches(), 0);
    let tabs = core.terminals(&project);
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert_eq!(tabs[0]["state"], "lost", "{tabs:?}");
    // The creation says the same: the start was made and the tab is lost.
    let items = start_items(&response["result"]["creation"]);
    assert_eq!(items, [("pm".to_owned(), "started_lost".to_owned())]);
}

fn start_items(creation: &Value) -> Vec<(String, String)> {
    creation["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == "start")
        .and_then(|step| step["items"].as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        item["key"].as_str().unwrap().to_owned(),
                        item["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_crash_after_the_fixture_counted_its_launch_continues_to_exactly_one_launch() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("before_final=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let account = core.account("Main");
    let args = team("counted", Some(&account));
    let (_, hash) = core.plan(&args);
    let mut other = core.another();
    let sender = thread::spawn(move || {
        let _ = other.try_call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        );
    });
    core.until("the last point of the create", |_| {
        pause.path().join("before_final.reached").exists()
    });
    until_launches(&mut core, 1);
    core.crash_and_restart(None);
    let _ = sender.join();
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    let response = core.continue_creation(&id);
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(core.launches(), 1);
    let project = response["result"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tabs = core.terminals(&project);
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert!(
        matches!(
            tabs[0]["state"].as_str(),
            Some("lost" | "running" | "starting")
        ),
        "{tabs:?}"
    );
}

/// The introductions a wizard sends (projects.md 1.1): the PM's goes out with its one launch, also
/// when the request is repeated, and the lead's waits in the store for its own first start.
#[test]
fn a_repeated_creation_sends_each_first_message_once() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let mut args = team("told", Some(&account));
    args["roles"][0]["prompt"] = json!("You are the PM");
    args["roles"][1]["prompt"] = json!("You are the lead");
    let (_, hash) = core.plan(&args);
    let request = json!({"args": args, "plan_hash": hash});
    let op_id = Uuid::now_v7();
    let first = core
        .main
        .call("project.create", request.clone(), Some(op_id));
    assert_eq!(first["ok"], true, "{first}");
    until_launches(&mut core, 1);
    let again = core.main.call("project.create", request, Some(op_id));
    assert_eq!(
        again["result"]["creation"]["id"], first["result"]["creation"]["id"],
        "{again}"
    );
    assert_eq!(core.launches(), 1);
    let project = first["result"]["project"]["id"].as_str().unwrap();
    assert_eq!(core.terminals(project).len(), 1);
    let database = core.database();
    let launches: Vec<String> = database
        .prepare("SELECT launch FROM generations WHERE launch IS NOT NULL")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_eq!(launches[0].matches("<prompt>").count(), 1, "{launches:?}");
    let waiting: String = database
        .query_row(
            "SELECT first_prompt FROM roles WHERE key = 'lead' AND state = 'never_started'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(waiting, "You are the lead");
}

/// The introduction a wizard sends for a project's one agent (projects.md 1.2), through the whole
/// creation: approved by its hash, kept with the role, and given to the client as instructions and
/// no first message.
#[test]
fn a_creation_with_one_agent_gives_the_client_its_introduction() {
    const TEXT: &str = "You are the only agent.\nСпроси в этом терминале, \"если\" надо.";
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let mut args = single_later("alone");
    args["roles"][0] = role("agent", "now", Some(&account));
    let (_, bare) = core.plan(&args);
    args["roles"][0]["introduction"] = json!(TEXT);
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    assert_ne!(hash, bare, "the approval covers the text");
    assert_eq!(
        plan["roles"][0]["introduction_sha256"],
        json!(hex::encode(Sha256::digest(TEXT))),
        "{plan}"
    );
    assert!(!plan.to_string().contains("only agent"), "{plan}");
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["result"]["creation"]["state"], "done");
    until_launches(&mut core, 1);

    let arguments = fs::read_to_string(core.base.join("claude-state/arguments")).unwrap();
    assert!(
        arguments.contains(&format!("--append-system-prompt\n{TEXT}\n")),
        "{arguments}"
    );
    assert_eq!(arguments.matches(TEXT).count(), 1, "{arguments}");
    let (stored, prompt): (Option<String>, Option<String>) = core
        .database()
        .query_row(
            "SELECT introduction, first_prompt FROM roles WHERE key = 'agent'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored.as_deref(), Some(TEXT));
    assert_eq!(prompt, None);
    let launch: String = core
        .database()
        .query_row(
            "SELECT launch FROM generations WHERE launch IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(launch.matches("<introduction>").count(), 1, "{launch}");
    assert!(!launch.contains("<prompt>"), "{launch}");
    assert!(!launch.contains("only agent"), "{launch}");
}

/// The owner's Git environment: `GIT_DIR` and `GIT_OBJECT_DIRECTORY` in the login profile, a global
/// config that signs every commit and names a hooks folder whose hooks leave a marker.
struct Owner {
    foreign: TempDir,
    setup: Setup,
}

impl Owner {
    fn new() -> Self {
        let foreign = tempfile::tempdir().unwrap();
        let marker = foreign.path().join("hook-ran");
        let hooks = foreign.path().join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        for name in [
            "pre-commit",
            "commit-msg",
            "post-commit",
            "prepare-commit-msg",
        ] {
            let hook = hooks.join(name);
            if host_os() == HostOs::Windows {
                fs::write(&hook, "#!/bin/sh\n: > \"$(dirname \"$0\")/../hook-ran\"\n").unwrap();
            } else {
                ade_platform::fixture_fs::write_script(
                    &hook,
                    &format!("#!/bin/sh\n: > '{}'\n", marker.display()),
                    0o755,
                )
                .unwrap();
                Command::new("chmod")
                    .arg("755")
                    .arg(&hook)
                    .status()
                    .unwrap();
            }
        }
        let git_dir = foreign.path().join("elsewhere.git");
        let objects = foreign.path().join("objects");
        let hooks = if host_os() == HostOs::Windows {
            json!(hooks).to_string()
        } else {
            hooks.display().to_string()
        };
        let setup = Setup {
            native_fixture: true,
            owner_git_paths: (host_os() == HostOs::Windows)
                .then(|| [git_dir.clone(), objects.clone()]),
            profile: Some(format!(
                "export GIT_DIR='{}'\nexport GIT_OBJECT_DIRECTORY='{}'\n",
                git_dir.display(),
                objects.display()
            )),
            gitconfig: Some(format!(
                "[user]\n\tname = Owner\n\temail = owner@example.com\n\tsigningkey = nothing\n[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = /bin/false\n[core]\n\thooksPath = {}\n[init]\n\tdefaultBranch = trunk\n",
                hooks
            )),
            ..Setup::default()
        };
        Self { foreign, setup }
    }

    fn marker(&self) -> PathBuf {
        self.foreign.path().join("hook-ran")
    }

    fn git_dir(&self) -> PathBuf {
        self.foreign.path().join("elsewhere.git")
    }

    fn objects(&self) -> PathBuf {
        self.foreign.path().join("objects")
    }
}

fn plain_owner_git(program: &Path, worktree: &Path, env: &ade_platform::Environment) {
    let git = |args: &[&str]| {
        let output = Command::new(program)
            .current_dir(worktree)
            .env_clear()
            .envs(env.iter())
            // The owner sets GIT_DIR, so plain Git needs its intended checkout explicitly.
            .args(["--work-tree", "."])
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "Git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init"]);
    git(&[
        "commit",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "owner fixture",
    ]);
    assert_eq!(git(&["symbolic-ref", "--short", "HEAD"]).trim(), "trunk");
    assert_eq!(
        git(&["log", "-1", "--format=%an <%ae>"]).trim(),
        "Owner <owner@example.com>"
    );
}

#[test]
fn plain_git_honours_the_windows_owner_fixture() {
    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the owner Git fixture exercises Git for Windows");
        return;
    }
    let owner = Owner::new();
    let core = Core::start_with(&owner.setup, None).expect("Windows owner fixture core");
    assert!(!owner.marker().exists());
    assert!(!owner.git_dir().exists());
    assert!(!owner.objects().exists());

    let status = windows_creation_fixture_command(&core.base, &core.suffix, None)
        .env("ADE_TEST_PLAIN_OWNER_GIT", "1")
        .status()
        .unwrap();
    assert!(status.success(), "the owner Git control failed: {status}");
    assert!(owner.marker().is_file(), "Git did not run the owner's hook");
    assert!(owner.git_dir().join("refs/heads/trunk").is_file());
    assert!(
        fs::read_dir(owner.objects()).unwrap().any(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name();
            name.len() == 2 && entry.file_type().unwrap().is_dir()
        }),
        "Git did not write the owner's object directory"
    );
    assert!(!core.projects.join(".git").exists());
}

#[test]
fn an_owners_git_settings_never_reach_the_first_commit() {
    let owner = Owner::new();
    let (marker, git_dir, objects) = (owner.marker(), owner.git_dir(), owner.objects());
    let setup = owner.setup.clone();
    let Some(mut core) = Core::start_with(&setup, None) else {
        return;
    };
    let args = single_later("isolated");
    let (_, hash) = core.plan(&args);
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    // The creation and its registration read the repository the way ADE made it.
    assert_eq!(response["ok"], true, "{response}");
    let target = core.projects.join("isolated");
    assert!(target.join(".git").is_dir(), "{response}");
    assert_eq!(commit_count(&target), 1);
    assert_eq!(
        git(&target, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "main"
    );
    assert_eq!(
        git(&target, &["log", "-1", "--format=%an <%ae>"]).trim(),
        "Owner <owner@example.com>"
    );
    let commit = git(&target, &["cat-file", "-p", "HEAD"]);
    assert!(!commit.contains("gpgsig"), "{commit}");
    assert!(!marker.exists(), "a hook of the owner ran");
    assert!(!git_dir.exists(), "GIT_DIR was followed");
    assert!(!objects.exists(), "GIT_OBJECT_DIRECTORY was followed");
}

/// A core that stops at the end of the registration until the test lets it go, which is the
/// moment between the approval and the start when an account can sign out.
fn start_pausing_after_register() -> Option<(Core, TempDir)> {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("after_register=pause:{}", pause.path().display());
    Core::start_with(&Setup::default(), Some(&fault)).map(|core| (core, pause))
}

/// A core that pauses at the registration's end and at the named points too, all in one folder.
fn start_pausing(more: &[&str]) -> Option<(Core, TempDir)> {
    let pause = tempfile::tempdir().unwrap();
    let mut points = vec![format!("after_register=pause:{}", pause.path().display())];
    points.extend(
        more.iter()
            .map(|point| format!("{point}=pause:{}", pause.path().display())),
    );
    Core::start_with(&Setup::default(), Some(&points.join(","))).map(|core| (core, pause))
}

/// A creation that stopped at its start because the account signed out, with its roles written.
fn failed_at_start(core: &mut Core, pause: &Path, key: &str) -> (String, String, Value) {
    let account = core.account("Main");
    let args = team(key, Some(&account));
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let sent = args.clone();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": sent, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the registration to end", |_| {
        pause.join("after_register.reached").exists()
    });
    // The account signs out after the approval; the core learns it at the next check.
    core.sign_out(&account);
    let _ = core.call("account.check_sign_in", json!({"account_id": account}));
    fs::write(pause.join("after_register.go"), b"").unwrap();
    let response = create.join().unwrap();
    assert_eq!(error_code(&response), "account_unusable", "{response}");
    assert_eq!(response["error"]["admitted"], true);
    let creation = failed_creation(core);
    assert_eq!(creation["failure"]["step"], "start", "{creation}");
    let next = creation["failure"]["next"].as_array().unwrap();
    assert!(next.contains(&json!("choose_account")), "{creation}");
    assert_eq!(core.launches(), 0);
    (creation["id"].as_str().unwrap().to_owned(), account, args)
}

#[test]
fn another_account_starts_the_pm_under_a_new_approval_and_replaces_the_account_row() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let (id, first, _) = failed_at_start(&mut core, pause.path(), "choose");
    let second = core.account("Second");
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let pm = core
        .roles(&project)
        .into_iter()
        .find(|role| role["key"] == "pm")
        .unwrap();
    let pm_id = pm["id"].as_str().unwrap().to_owned();
    assert_eq!(core.role_account(&pm_id).as_deref(), Some(first.as_str()));
    let response = core.call(
        "project.plan",
        json!({"continue": id, "choose": {"key": "pm", "account_id": second}}),
    );
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let hash = response["result"]["plan_hash"].as_str().unwrap().to_owned();
    // A hash of another plan is refused.
    let stale = core.mutate(
        "project.create_choose_account",
        json!({"creation_id": id, "key": "pm", "account_id": second, "plan_hash": "0".repeat(64)}),
    );
    assert_eq!(error_code(&stale), "plan_changed", "{stale}");
    let chosen = core.mutate(
        "project.create_choose_account",
        json!({"creation_id": id, "key": "pm", "account_id": second, "plan_hash": hash}),
    );
    assert_eq!(chosen["ok"], true, "{chosen}");
    assert_eq!(chosen["result"]["creation"]["state"], "done");
    until_launches(&mut core, 1);
    assert_eq!(core.role_account(&pm_id).as_deref(), Some(second.as_str()));
}

#[test]
fn a_crash_after_the_choice_is_admitted_starts_the_pm_on_the_chosen_account_without_asking() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let (id, _, _) = failed_at_start(&mut core, pause.path(), "choice-crash");
    let second = core.account("Second");
    let response = core.call(
        "project.plan",
        json!({"continue": id, "choose": {"key": "pm", "account_id": second}}),
    );
    let hash = response["result"]["plan_hash"].as_str().unwrap().to_owned();
    core.crash_and_restart(Some("choice_admitted=crash"));
    let broken = core.main.try_call(
        "project.create_choose_account",
        json!({"creation_id": id, "key": "pm", "account_id": second, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(broken.is_err(), "{broken:?}");
    core.wait_for_crash_and_restart(None);
    let failed = failed_creation(&mut core);
    assert_eq!(failed["id"], id.as_str());
    // A continue plans from the stored values: the chosen account, no new question.
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let pm = plan["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["key"] == "pm")
        .unwrap();
    assert_eq!(pm["account_id"], second.as_str(), "{plan}");
    let response = core.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    assert_eq!(response["ok"], true, "{response}");
    until_launches(&mut core, 1);
}

#[test]
fn cancel_removes_the_roles_and_the_registration_and_keeps_the_folder() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let (id, _, _) = failed_at_start(&mut core, pause.path(), "cancelled");
    let project = core.projects()[0].clone();
    let project_id = project["id"].as_str().unwrap().to_owned();
    let target = core.projects.join("cancelled");
    let response = core.mutate("project.create_cancel", json!({"creation_id": id}));
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "cancelled", "{creation}");
    assert_eq!(
        creation["left"],
        json!([target.to_string_lossy()]),
        "{creation}"
    );
    assert!(core.projects().is_empty());
    assert!(target.join(".git").is_dir());
    assert_eq!(commit_count(&target), 1);
    // The cancelled creation stays listed until it is dismissed.
    assert_eq!(core.creation(&id).unwrap()["state"], "cancelled");
    // A new creation with the same key finds the folder and writes nothing: «Открыть проект».
    let args = single_later("cancelled");
    let (plan, _) = core.plan(&args);
    let problem = &plan["problems"][0];
    assert_eq!(problem["code"], "registered_before", "{plan}");
    assert_eq!(problem["details"]["project_id"], project_id.as_str());
    let (_, hash) = core.plan(&args);
    let refused = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&refused), "registered_before", "{refused}");
    assert_eq!(entries(&target), [".git"]);
    // `project.register` restores the removed registration with its old id.
    let restored = core.mutate(
        "project.register",
        json!({"path": target, "key": "cancelled", "name": "Created"}),
    );
    assert_eq!(restored["ok"], true, "{restored}");
    assert_eq!(restored["result"]["outcome"], "restored");
    assert_eq!(restored["result"]["project"]["id"], project_id.as_str());
    // Cancelling it again returns the stored result; dismissing hides the row.
    let again = core.mutate("project.create_cancel", json!({"creation_id": id}));
    assert_eq!(again["result"]["creation"]["state"], "cancelled", "{again}");
    let dismissed = core.call("project.creation_dismiss", json!({"creation_id": id}));
    assert_eq!(dismissed["ok"], true, "{dismissed}");
    assert!(core.creation(&id).is_none());
    let twice = core.call("project.creation_dismiss", json!({"creation_id": id}));
    assert_eq!(twice["ok"], true, "{twice}");
}

#[test]
fn a_cancel_after_done_is_refused() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let response = core.create(&single_later("finished"));
    assert_eq!(response["ok"], true, "{response}");
    let id = response["result"]["creation"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cancel = core.mutate("project.create_cancel", json!({"creation_id": id}));
    assert_eq!(error_code(&cancel), "creation_finished", "{cancel}");
    let dismiss = core.call("project.creation_dismiss", json!({"creation_id": id}));
    assert_eq!(error_code(&dismiss), "creation_finished", "{dismiss}");
    assert_eq!(core.projects().len(), 1);
}

#[test]
fn a_cancel_during_the_last_start_wins_and_removes_the_pm() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("before_final=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let account = core.account("Main");
    let args = team("last-start", Some(&account));
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the last point of the create", |_| {
        pause.path().join("before_final.reached").exists()
    });
    let id = core.creations()[0]["id"].as_str().unwrap().to_owned();
    let mut canceller = core.another();
    let cancel_id = id.clone();
    let cancel = thread::spawn(move || {
        canceller.call(
            "project.create_cancel",
            json!({"creation_id": cancel_id}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the creation to be cancelling", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelling")
    });
    fs::write(pause.path().join("before_final.go"), b"").unwrap();
    let created = create.join().unwrap();
    assert_eq!(error_code(&created), "creation_cancelled", "{created}");
    assert_eq!(created["error"]["admitted"], true);
    let cancelled = cancel.join().unwrap();
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(cancelled["result"]["creation"]["state"], "cancelled");
    assert!(core.projects().is_empty());
    assert!(core.terminals_all_closed());
    assert!(core.projects.join("last-start/.git").is_dir());
}

impl Core {
    /// Every terminal row of the store is closed.
    fn terminals_all_closed(&self) -> bool {
        self.database()
            .query_row(
                "SELECT count(*) FROM terminals WHERE state <> 'closed'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            == 0
    }
}

#[test]
fn a_restarted_cancel_does_not_remove_the_pm_again() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("before_final=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let account = core.account("Main");
    let args = team("restart-cancel", Some(&account));
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let create = thread::spawn(move || {
        let _ = creator.try_call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        );
    });
    core.until("the last point of the create", |_| {
        pause.path().join("before_final.reached").exists()
    });
    until_launches(&mut core, 1);
    core.crash_and_restart(Some("after_role_remove=crash"));
    let _ = create.join();
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    // The core stops after the PM's removal committed and before the undo item's mark.
    let broken = core.main.try_call(
        "project.create_cancel",
        json!({"creation_id": id}),
        Some(Uuid::now_v7()),
    );
    assert!(broken.is_err(), "{broken:?}");
    core.wait_for_crash_and_restart(None);
    core.until("the restarted cancel to end", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelled")
    });
    // The lead went first and the PM after the restart: two removals, none of them twice.
    assert_eq!(core.operations("role.remove"), 2);
    assert!(core.projects().is_empty());
}

#[test]
fn a_folder_whose_head_moved_after_the_approval_registers_nothing() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("register_check=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let folder = core.projects.join("existing");
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    git(
        &folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let args = json!({
        "name": "Existing", "key": "existing", "code": {"kind": "folder", "path": folder},
        "agent_mode": "single", "roles": [role("agent", "later", None)]
    });
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the register check", |_| {
        pause.path().join("register_check.reached").exists()
    });
    git(
        &folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "second",
        ],
    );
    fs::write(pause.path().join("register_check.go"), b"").unwrap();
    let response = create.join().unwrap();
    assert_eq!(error_code(&response), "plan_changed", "{response}");
    assert!(core.projects().is_empty());
    let creation = failed_creation(&mut core);
    assert_eq!(creation["failure"]["step"], "register", "{creation}");
    assert_eq!(commit_count(&folder), 2);
}

#[test]
fn a_folder_whose_head_moves_inside_the_registration_turn_registers_nothing() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("register_turn=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let folder = core.projects.join("turned");
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    git(
        &folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let args = json!({
        "name": "Existing", "key": "turned", "code": {"kind": "folder", "path": folder},
        "agent_mode": "single", "roles": [role("agent", "later", None)]
    });
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the registration turn", |_| {
        pause.path().join("register_turn.reached").exists()
    });
    git(
        &folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "second",
        ],
    );
    fs::write(pause.path().join("register_turn.go"), b"").unwrap();
    let response = create.join().unwrap();
    assert_eq!(error_code(&response), "plan_changed", "{response}");
    assert!(core.projects().is_empty());
    let creation = failed_creation(&mut core);
    assert_eq!(creation["failure"]["step"], "register", "{creation}");
    assert_eq!(commit_count(&folder), 2);
}

#[test]
fn a_folder_is_registered_in_place_and_left_byte_identical() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let folder = core.projects.join("kept");
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    git(
        &folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    fs::write(folder.join("README.md"), b"mine").unwrap();
    let before = digest(&folder);
    let seen = snapshot(&folder);
    let args = json!({
        "name": "Kept", "key": "kept", "code": {"kind": "folder", "path": folder},
        "agent_mode": "single", "roles": [role("agent", "later", None)]
    });
    let response = core.create(&args);
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["result"]["creation"]["state"], "done");
    assert_eq!(
        digest(&folder),
        before,
        "paths that differ: {}",
        changed_paths(&folder, &seen)
    );
    assert_eq!(core.projects().len(), 1);
}

/// A tracked file whose stat differs from the index's entry and whose mtime equals the index's
/// own: Git treats the entry as racily clean, so a plain `git status` re-reads the file and
/// rewrites `.git/index`.
fn racy_repository(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "-b", "main"]);
    let tracked = folder.join("tracked.txt");
    fs::write(&tracked, b"mine").unwrap();
    let file = fs::OpenOptions::new().write(true).open(&tracked).unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(10))
        .unwrap();
    git(folder, &["add", "tracked.txt"]);
    git(
        folder,
        &[
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.com",
            "commit",
            "-m",
            "first",
        ],
    );
    let index = fs::metadata(folder.join(".git").join("index"))
        .unwrap()
        .modified()
        .unwrap();
    file.set_modified(index).unwrap();
    fs::write(folder.join("README.md"), b"mine").unwrap();
}

#[test]
fn a_racy_index_is_left_byte_identical_by_the_plan_the_registration_and_a_status_listing() {
    let Some(mut core) = Core::start() else {
        return;
    };
    // The control: the same folder under a plain `git status` gets a new `.git/index`, so the
    // condition is live and this test cannot pass for want of it.
    let control = core.projects.join("control");
    racy_repository(&control);
    let index = control.join(".git").join("index");
    let untouched = fs::read(&index).unwrap();
    git(&control, &["status", "--porcelain"]);
    assert_ne!(
        fs::read(&index).unwrap(),
        untouched,
        "a plain git status no longer rewrites a racy index: the fixture does not force the race"
    );

    let folder = core.projects.join("racy");
    racy_repository(&folder);
    let before = digest(&folder);
    let seen = snapshot(&folder);
    let unchanged = |what: &str| {
        assert_eq!(
            digest(&folder),
            before,
            "{what} wrote into the folder; paths that differ: {}",
            changed_paths(&folder, &seen)
        );
    };
    let args = json!({
        "name": "Racy", "key": "racy", "code": {"kind": "folder", "path": folder},
        "agent_mode": "single", "roles": [role("agent", "later", None)]
    });
    let (plan, _) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    unchanged("the plan");
    let response = core.create(&args);
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["result"]["creation"]["state"], "done");
    unchanged("the registration");
    // Neither the plan nor the registration runs a command that refreshes the index; a listing
    // with `status` does (`git status` on the checkout). It is the call that fails without
    // `GIT_OPTIONAL_LOCKS=0`: the control above is the same command on the same fixture.
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let listed = core.call(
        "worktree.list",
        json!({"project_id": project, "status": true}),
    );
    assert_eq!(listed["ok"], true, "{listed}");
    let listed_status = &listed["result"]["worktrees"][0]["status"];
    assert!(
        listed_status.is_object(),
        "no status was computed: {listed}"
    );
    unchanged("a worktree listing with status");
    assert_eq!(core.projects().len(), 1);
}

#[test]
fn a_creation_that_is_not_done_blocks_its_key_until_it_is_dismissed() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let (id, _, _) = failed_at_start(&mut core, pause.path(), "blocked");
    let other = json!({
        "name": "Other", "key": "other", "code": {"kind": "folder", "path": core.projects.join("blocked")},
        "agent_mode": "single", "roles": [role("agent", "later", None)]
    });
    let (plan, _) = core.plan(&other);
    assert!(
        plan["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem["code"] == "creation_in_progress"),
        "{plan}"
    );
    // A creation that runs or is being cancelled cannot be dismissed; a failed one can.
    let dismissed = core.call("project.creation_dismiss", json!({"creation_id": id}));
    assert_eq!(dismissed["ok"], true, "{dismissed}");
    assert!(core.creation(&id).is_none());
    let (plan, _) = core.plan(&other);
    assert!(
        !plan["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem["code"] == "creation_in_progress"),
        "{plan}"
    );
}

#[test]
fn a_continue_under_the_owners_git_environment_makes_no_second_commit() {
    for (index, point) in ["after_init", "after_commit"].into_iter().enumerate() {
        let owner = Owner::new();
        let Some(mut core) = Core::start_with(&owner.setup, Some(&format!("{point}=crash"))) else {
            return;
        };
        let key = format!("owned-{index}");
        let args = single_later(&key);
        let (_, hash) = core.plan(&args);
        let broken = core.main.try_call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        );
        assert!(broken.is_err(), "{point}: {broken:?}");
        core.wait_for_crash_and_restart(None);
        let failed = failed_creation(&mut core);
        let id = failed["id"].as_str().unwrap().to_owned();
        let response = core.continue_creation(&id);
        assert_eq!(response["ok"], true, "{point}: {response}");
        assert_eq!(response["result"]["creation"]["state"], "done", "{point}");
        let target = core.projects.join(&key);
        assert_eq!(commit_count(&target), 1, "{point}");
        assert!(!owner.marker().exists(), "{point}: a hook ran");
        assert!(!owner.git_dir().exists(), "{point}: GIT_DIR was followed");
    }
}

#[test]
fn the_fence_of_a_git_launch_in_flight_follows_its_flag() {
    let Some(mut core) = Core::start_with(&Setup::default(), Some("git_intent=crash")) else {
        return;
    };
    let args = single_later("in-flight");
    let (_, hash) = core.plan(&args);
    let broken = core.main.try_call(
        "project.create",
        json!({"args": args, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(broken.is_err(), "{broken:?}");
    core.wait_for_crash_and_restart(None);
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    let flagged = failed["failure"]["error"]["details"]["survivors"] == "possible";
    // The preview shows the fence exactly when the creation carries the flag, and the continue
    // goes on exactly when it does not (the boot did not change, so a flag can stay).
    let (plan, hash) = core.plan_continue(&id);
    let held = plan["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|problem| problem["code"] == "creation_in_progress");
    assert_eq!(held, flagged, "{plan}");
    let response = core.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    if flagged {
        assert_eq!(error_code(&response), "creation_in_progress", "{response}");
    } else {
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(commit_count(&core.projects.join("in-flight")), 1);
    }
}

#[test]
fn a_crash_while_a_running_pm_is_being_removed_resumes_the_cancel() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!(
        "before_final=pause:{},remove_admitted=crash",
        pause.path().display()
    );
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let account = core.account("Main");
    let args = team("remove-crash", Some(&account));
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let create = thread::spawn(move || {
        let _ = creator.try_call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        );
    });
    core.until("the last point of the create", |_| {
        pause.path().join("before_final.reached").exists()
    });
    until_launches(&mut core, 1);
    let id = core.creations()[0]["id"].as_str().unwrap().to_owned();
    let mut canceller = core.another();
    let cancelled_id = id.clone();
    let cancel = thread::spawn(move || {
        let _ = canceller.try_call(
            "project.create_cancel",
            json!({"creation_id": cancelled_id}),
            Some(Uuid::now_v7()),
        );
    });
    core.until("the creation to be cancelling", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelling")
    });
    fs::write(pause.path().join("before_final.go"), b"").unwrap();
    // The core stops after the PM's removal was admitted and before it stopped anything.
    core.wait_for_crash_and_restart(None);
    let _ = create.join();
    let _ = cancel.join();
    core.until("the resumed cancel to end", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelled")
    });
    assert!(core.projects().is_empty());
    assert!(core.terminals_all_closed());
    assert_eq!(core.launches(), 1);
}

#[test]
fn a_cancel_that_commits_while_a_choice_waits_to_be_admitted_is_not_overwritten() {
    let Some((mut core, pause)) = start_pausing(&["before_admit"]) else {
        return;
    };
    let (id, _, _) = failed_at_start(&mut core, pause.path(), "overlap");
    let second = core.account("Second");
    let planned = core.call(
        "project.plan",
        json!({"continue": id, "choose": {"key": "pm", "account_id": second}}),
    );
    let hash = planned["result"]["plan_hash"].as_str().unwrap().to_owned();
    let mut chooser = core.another();
    let choice_id = id.clone();
    let choice = thread::spawn(move || {
        chooser.call(
            "project.create_choose_account",
            json!({"creation_id": choice_id, "key": "pm", "account_id": second, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the choice to wait for its admission", |_| {
        pause.path().join("before_admit.reached").exists()
    });
    let mut canceller = core.another();
    let cancelled_id = id.clone();
    let cancel = thread::spawn(move || {
        canceller.call(
            "project.create_cancel",
            json!({"creation_id": cancelled_id}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the creation to be cancelling", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelling")
    });
    fs::write(pause.path().join("before_admit.go"), b"").unwrap();
    // The choice is refused and the cancel ends: the admitted cancel was not overwritten.
    let choice = choice.join().unwrap();
    assert_eq!(error_code(&choice), "creation_running", "{choice}");
    let cancel = cancel.join().unwrap();
    assert_eq!(
        cancel["result"]["creation"]["state"], "cancelled",
        "{cancel}"
    );
    assert!(core.projects().is_empty());
    assert_eq!(core.launches(), 0);
}

#[test]
fn a_failed_spawn_keeps_its_error_and_the_restart_path_and_is_never_sent_again() {
    let Some(mut core) = Core::start_with(&Setup::default(), Some("spawn=fail")) else {
        return;
    };
    let account = core.account("Main");
    let args = team("spawn-fail", Some(&account));
    let (_, hash) = core.plan(&args);
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "spawn_failed", "{response}");
    assert_eq!(response["error"]["admitted"], true);
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    assert_eq!(failed["failure"]["step"], "start", "{failed}");
    assert_eq!(failed["failure"]["next"], json!(["restart"]), "{failed}");
    assert_eq!(
        start_items(&failed),
        [("pm".to_owned(), "failed".to_owned())]
    );
    core.crash_and_restart(None);
    // A continue does not send the start again and keeps the error and the Restart path.
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let again = core.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    assert_eq!(error_code(&again), "spawn_failed", "{again}");
    let failed = core.creation(&id).unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["failure"]["next"], json!(["restart"]), "{failed}");
    assert_eq!(
        start_items(&failed),
        [("pm".to_owned(), "failed".to_owned())]
    );
    assert_eq!(core.launches(), 0);
}

#[test]
fn removing_a_project_fails_its_unfinished_creation_with_removed_set() {
    let Some((mut core, pause)) = start_pausing(&[]) else {
        return;
    };
    let (id, _, _) = failed_at_start(&mut core, pause.path(), "removed");
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let removed = core.mutate("project.remove", json!({"project_id": project}));
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(core.projects().is_empty());
    let creation = core.creation(&id).unwrap();
    assert_eq!(creation["state"], "failed", "{creation}");
    assert_eq!(
        creation["failure"]["error"]["details"]["removed"], true,
        "{creation}"
    );
}

#[test]
fn a_cancel_that_commits_while_the_fence_is_being_cleared_wins() {
    let pause = tempfile::tempdir().unwrap();
    let Some(mut core) = Core::start_with(&Setup::default(), Some("git_intent=crash")) else {
        return;
    };
    let args = single_later("fence-cancel");
    let (_, hash) = core.plan(&args);
    let broken = core.main.try_call(
        "project.create",
        json!({"args": args, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(broken.is_err(), "{broken:?}");
    core.wait_for_crash_and_restart(Some("startup_clear=fail"));
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    // The Git step's launch names a boot that is not this one, so its processes are proven gone;
    // the creation and its operation carry the flag, as a crash that could not prove it leaves them.
    core.kill();
    {
        let database = Connection::open(core.state.join("ade.sqlite3")).unwrap();
        let plan = json!({
            "kind": "project_create", "sequence": 1,
            "launch": {"tag": "git:seeded:1", "cwd": "/", "boot": "another-boot"}
        });
        database
            .execute(
                "UPDATE operations SET survivors = 'possible', plan = ?2 WHERE op_id = ?1",
                rusqlite::params![id, plan.to_string()],
            )
            .unwrap();
        database
            .execute(
                "UPDATE project_creations SET failure = json_set(failure, '$.error.details.survivors', 'possible') WHERE id = ?1",
                [&id],
            )
            .unwrap();
    }
    core.restart(Some(&format!(
        "startup_clear=fail,fence_clear=pause:{}",
        pause.path().display()
    )));
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let mut continuer = core.another();
    let continued = id.clone();
    let carry_on = thread::spawn(move || {
        continuer.call(
            "project.create",
            json!({"continue": continued, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the continue to clear the fence", |_| {
        pause.path().join("fence_clear.reached").exists()
    });
    let mut canceller = core.another();
    let cancelled_id = id.clone();
    let cancel = thread::spawn(move || {
        canceller.call(
            "project.create_cancel",
            json!({"creation_id": cancelled_id}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the creation to be cancelling", |core| {
        core.creation(&id)
            .is_some_and(|creation| creation["state"] == "cancelling")
    });
    fs::write(pause.path().join("fence_clear.go"), b"").unwrap();
    let carried = carry_on.join().unwrap();
    assert_eq!(carried["ok"], false, "{carried}");
    let cancel = cancel.join().unwrap();
    assert_eq!(
        cancel["result"]["creation"]["state"], "cancelled",
        "{cancel}"
    );
    assert_eq!(core.creation(&id).unwrap()["state"], "cancelled");
    assert!(core.projects().is_empty());
}

#[test]
fn a_restart_in_flight_that_fails_never_turns_the_creation_done() {
    let pause = tempfile::tempdir().unwrap();
    let Some(mut core) = Core::start_with(&Setup::default(), Some("spawn=fail")) else {
        return;
    };
    let account = core.account("Main");
    let args = team("restart-flight", Some(&account));
    let (_, hash) = core.plan(&args);
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "spawn_failed", "{response}");
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let pm = core
        .roles(&project)
        .into_iter()
        .find(|role| role["key"] == "pm")
        .unwrap();
    let role_id = pm["id"].as_str().unwrap().to_owned();
    // The owner's Restart is admitted (its generation is written) and has not spawned yet.
    core.crash_and_restart(Some(&format!(
        "spawn=fail,start_admitted=pause:{}",
        pause.path().display()
    )));
    let mut owner = core.another();
    let relaunch = thread::spawn(move || {
        owner.call(
            "agent.relaunch",
            json!({"role_id": role_id, "expect_generation": 1, "session": "new"}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the restart to be admitted", |_| {
        pause.path().join("start_admitted.reached").exists()
    });
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let during = core.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    assert_eq!(error_code(&during), "spawn_failed", "{during}");
    assert_eq!(core.creation(&id).unwrap()["state"], "failed");
    fs::write(pause.path().join("start_admitted.go"), b"").unwrap();
    let relaunched = relaunch.join().unwrap();
    assert_eq!(relaunched["ok"], false, "{relaunched}");
    // The restart failed too: the creation still shows the error and the Restart path.
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let after = core.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    assert_eq!(error_code(&after), "spawn_failed", "{after}");
    let creation = core.creation(&id).unwrap();
    assert_eq!(creation["state"], "failed", "{creation}");
    assert_eq!(
        creation["failure"]["next"],
        json!(["restart"]),
        "{creation}"
    );
    assert_eq!(core.launches(), 0);
}

#[test]
fn a_removal_between_the_plan_and_the_retry_or_before_the_end_is_never_overwritten() {
    // A queued retry: the project is removed while the continue waits to be admitted.
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("spawn=fail,before_admit=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let account = core.account("Main");
    let args = team("queued-retry", Some(&account));
    let (_, hash) = core.plan(&args);
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "spawn_failed", "{response}");
    let failed = failed_creation(&mut core);
    let id = failed["id"].as_str().unwrap().to_owned();
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let (plan, hash) = core.plan_continue(&id);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let mut retrier = core.another();
    let retried = id.clone();
    let retry = thread::spawn(move || {
        retrier.call(
            "project.create",
            json!({"continue": retried, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the retry to wait for its admission", |_| {
        pause.path().join("before_admit.reached").exists()
    });
    let removed = core.mutate("project.remove", json!({"project_id": project}));
    assert_eq!(removed["ok"], true, "{removed}");
    fs::write(pause.path().join("before_admit.go"), b"").unwrap();
    let retry = retry.join().unwrap();
    assert_eq!(retry["ok"], false, "{retry}");
    let creation = core.creation(&id).unwrap();
    assert_eq!(creation["state"], "failed", "{creation}");
    assert_eq!(
        creation["failure"]["error"]["details"]["removed"], true,
        "{creation}"
    );
    assert!(core.projects().is_empty());
}

#[test]
fn a_removal_before_the_final_write_leaves_the_creation_failed() {
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("before_final=pause:{}", pause.path().display());
    let Some(mut core) = Core::start_with(&Setup::default(), Some(&fault)) else {
        return;
    };
    let args = single_later("removed-late");
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the last point of the create", |_| {
        pause.path().join("before_final.reached").exists()
    });
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let removed = core.mutate("project.remove", json!({"project_id": project}));
    assert_eq!(removed["ok"], true, "{removed}");
    fs::write(pause.path().join("before_final.go"), b"").unwrap();
    let created = create.join().unwrap();
    assert_eq!(created["ok"], false, "{created}");
    let creations = core.creations();
    assert_eq!(creations.len(), 1, "{creations:?}");
    assert_eq!(creations[0]["state"], "failed", "{creations:?}");
    assert_eq!(
        creations[0]["failure"]["error"]["details"]["removed"], true,
        "{creations:?}"
    );
    assert!(core.projects().is_empty());
}

/// Event: a new person connects one subscription, answers nothing about extra charges, and makes a
/// project whose first agent starts at once. The project works on all subscriptions.
#[test]
fn the_wizards_first_agent_starts_on_the_only_unchecked_subscription() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let overage: String = core
        .database()
        .query_row("SELECT overage FROM accounts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(overage, "unknown");

    let response = core.create(&team("first", None));
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    until_launches(&mut core, 1);
    let project = response["result"]["project"]["id"].as_str().unwrap();
    let (all, listed): (i64, i64) = core
        .database()
        .query_row(
            "SELECT all_accounts, (SELECT count(*) FROM project_accounts WHERE project_id = ?1)
             FROM project_account_settings WHERE project_id = ?1",
            [project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((all, listed), (1, 0));
    let roles = core.roles(project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    assert_eq!(
        core.role_account(pm["id"].as_str().unwrap()).as_deref(),
        Some(account.as_str())
    );
}

/// Event: the same with a paid key as the program's default. No launch goes to the key.
#[test]
fn the_wizards_first_agent_never_starts_on_a_paid_default_beside_a_subscription() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let home = core.home.join("paid-home");
    fs::create_dir_all(&home).unwrap();
    let key = core.mutate(
        "account.register",
        json!({"client": "claude_code", "kind": "api_key", "path": home, "label": "Paid"}),
    );
    assert_eq!(key["ok"], true, "{key}");
    let key = key["result"]["account"]["id"].as_str().unwrap().to_owned();
    let default = core.call("account.set_default", json!({"account_id": key}));
    assert_eq!(default["ok"], true, "{default}");

    let response = core.create(&team("paid", None));
    assert_eq!(response["ok"], true, "{response}");
    until_launches(&mut core, 1);
    let project = response["result"]["project"]["id"].as_str().unwrap();
    let roles = core.roles(project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    assert_eq!(
        core.role_account(pm["id"].as_str().unwrap()).as_deref(),
        Some(account.as_str())
    );
}

/// Event: the same person has chosen all accounts for new projects themselves.
#[test]
fn the_wizards_first_agent_starts_by_a_template_of_all_accounts() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let writer = Connection::open(core.state.join("ade.sqlite3")).unwrap();
    writer
        .busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let overage: String = writer
        .query_row("SELECT overage FROM accounts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(overage, "unknown");
    let all = json!({"accounts": "all", "auto_move": true, "allowed": [], "overflow": []});
    writer
        .execute(
            "UPDATE account_plan_default SET plan = ?1, revision = revision + 1",
            [all.to_string()],
        )
        .unwrap();
    drop(writer);

    let response = core.create(&team("first", None));
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    until_launches(&mut core, 1);
    let project = response["result"]["project"]["id"].as_str().unwrap();
    let all: i64 = core
        .database()
        .query_row(
            "SELECT all_accounts FROM project_account_settings WHERE project_id = ?1",
            [project],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(all, 1);
    let roles = core.roles(project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    assert_eq!(
        core.role_account(pm["id"].as_str().unwrap()).as_deref(),
        Some(account.as_str())
    );
}

/// What is stored of the account: extra charges, the way of signing in, and how many accounts have
/// given a number.
fn stands(core: &Core, account: &str) -> (String, String, i64) {
    let row = "SELECT overage, json_extract(sign_in, '$.method'),
                      (SELECT count(*) FROM account_readings
                       WHERE json_extract(reading, '$.numbered') = 1
                          OR json_array_length(reading, '$.windows') > 0)
               FROM accounts WHERE id = ?1";
    (core.database())
        .query_row(row, [account], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
}

/// Event: a new person connects one subscription on its plan's own sign-in and says that it has no
/// extra charges, and the service has given no number of its limits yet. Nothing stands in the way of
/// their first project: its plan names the account by itself, and the PM starts there.
#[test]
fn the_wizards_first_agent_starts_on_the_only_subscription_without_a_number() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let none = json!({"account_id": account, "overage": "none"});
    let updated = core.call("account.update", none);
    assert_eq!(updated["ok"], true, "{updated}");
    // The fixture gives numbers to the first question alone, which was the check of the account.
    let writer = Connection::open(core.state.join("ade.sqlite3")).unwrap();
    writer
        .busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let forget = "DELETE FROM account_readings WHERE account_id = ?1";
    writer.execute(forget, [&account]).unwrap();
    drop(writer);
    let unread = ("none".to_owned(), "claude.ai".to_owned(), 0);
    assert_eq!(stands(&core, &account), unread);

    let first = team("unread", None);
    let (plan, _) = core.plan(&first);
    println!("the plan of the first project: {plan}");
    assert_eq!(plan["problems"], json!([]), "{plan}");
    assert_eq!(plan["roles"][0]["account_id"], json!(account), "{plan}");

    let response = core.create(&first);
    println!("the first project: {response}");
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    until_launches(&mut core, 1);
    let project = response["result"]["project"]["id"].as_str().unwrap();
    let roles = core.roles(project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    assert_eq!(
        core.role_account(pm["id"].as_str().unwrap()).as_deref(),
        Some(account.as_str())
    );
    assert_eq!(stands(&core, &account), unread);
}

/// Event: the only subscription is signed in with a token, which adehq takes only when the person
/// names the account. The plan of the first project says which one that is.
#[test]
fn the_wizard_names_the_account_that_only_the_person_starts() {
    let Some(mut core) = Core::start() else {
        return;
    };
    let account = core.account("Main");
    let writer = Connection::open(core.state.join("ade.sqlite3")).unwrap();
    writer
        .busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let token = "UPDATE accounts SET overage = 'none', sign_in = json_patch(sign_in,
                 json_object('state', 'signed_in', 'method', 'oauth_token')) WHERE id = ?1";
    assert_eq!(writer.execute(token, [&account]).unwrap(), 1);
    // The check of the account got the numbers that the fixture gives to the first question.
    let forget = "DELETE FROM account_readings WHERE account_id = ?1";
    writer.execute(forget, [&account]).unwrap();
    drop(writer);
    let unread = ("none".to_owned(), "oauth_token".to_owned(), 0);
    assert_eq!(stands(&core, &account), unread);

    let (plan, _) = core.plan(&team("token", None));
    let problems = plan["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "{plan}");
    assert_eq!(problems[0]["code"], "no_account", "{plan}");
    assert_eq!(problems[0]["details"]["by_hand"], json!(account), "{plan}");

    let (named, _) = core.plan(&team("token", Some(&account)));
    assert_eq!(named["problems"], json!([]), "{named}");
    assert_eq!(stands(&core, &account), unread);
}

fn in_memory_create_scope(test: &str) -> bool {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the memory creation case delegates a cgroup to the test child through Linux systemd",
        );
        return false;
    }
    if std::env::var_os(MEMORY_CREATE_SCOPE).is_some() {
        return true;
    }
    let uid = Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success(), "could not read runner uid");
    let runtime = format!("/run/user/{}", String::from_utf8_lossy(&uid.stdout).trim());
    let status = Command::new("systemd-run")
        .args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
            "--",
        ])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={runtime}/bus"),
        )
        .env(MEMORY_CREATE_SCOPE, "1")
        .status()
        .unwrap();
    assert!(status.success(), "delegated memory creation case: {status}");
    false
}

fn memory_creation_client(platform: &Platform) -> Client {
    let mut features = CREATE_FEATURES.to_vec();
    features.extend(["control", "project_memory_discovery"]);
    Client::connect_with(platform, &features)
}

fn interrupted_memory_creation(core: &mut Core, args: &Value) -> (Value, String) {
    core.main = memory_creation_client(&core.platform);
    let (plan, hash) = core.plan(args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    assert!(!plan["memory_files"].as_array().unwrap().is_empty());
    let lost = core.main.try_call(
        "project.create",
        json!({"args": args, "plan_hash": hash}),
        Some(Uuid::now_v7()),
    );
    assert!(lost.is_err(), "the core answered before interruption");
    core.wait_for_crash_and_restart(None);
    core.main = memory_creation_client(&core.platform);
    let failed = failed_creation(core);
    assert_eq!(failed["failure"]["error"]["code"], "interrupted");
    (plan, failed["id"].as_str().unwrap().to_owned())
}

fn memory_journal(core: &Core, id: &str) -> Value {
    let steps: String = core
        .database()
        .query_row(
            "SELECT steps FROM project_creations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&steps).unwrap()
}

#[test]
fn creation_approves_memory_contents_and_connects_only_supported_roles_before_launch() {
    if !in_memory_create_scope(
        "creation_approves_memory_contents_and_connects_only_supported_roles_before_launch",
    ) {
        return;
    }
    let mut core = Core::start().unwrap();
    let mut without_memory =
        std::mem::replace(&mut core.main, memory_creation_client(&core.platform));
    let account = core.account("Memory fixture");
    let mut args = team("memory-new", Some(&account));
    args["set_up_memory"] = json!(true);
    args["roles"][1]["client"] = json!("codex");
    args["roles"][1]
        .as_object_mut()
        .unwrap()
        .remove("account_id");
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]));
    let expected = [
        (
            "team/TEAM.md",
            "# Team rules\n\nRecord project-wide working agreements here.\n",
            "rules",
            None,
        ),
        (
            "team/pm/CORRECTIONS.md",
            "# Corrections\n\nAppend the owner's corrections and the rule to follow next time.\n",
            "corrections",
            Some("pm"),
        ),
        (
            "team/pm/SESSION-STATE.md",
            "# Current work\n\n## Done\n\n## In progress\n\n## Next\n",
            "restart",
            Some("pm"),
        ),
    ];
    let files = plan["memory_files"].as_array().unwrap();
    assert_eq!(files.len(), expected.len());
    for (file, (path, contents, kind, role)) in files.iter().zip(expected) {
        assert_eq!(file["path"], path);
        assert_eq!(file["contents"], contents);
        assert_eq!(file["kind"], kind);
        assert_eq!(file["role_key"].as_str(), role);
    }
    let target = core.projects.join("memory-new");
    assert!(!target.exists(), "plan must be read-only");
    for (op, response) in [
        (
            "project.plan",
            without_memory.call("project.plan", json!({"args": args}), None),
        ),
        (
            "project.create",
            without_memory.mutate("project.create", json!({"args": args, "plan_hash": hash})),
        ),
    ] {
        assert_eq!(
            (
                &response["error"]["code"],
                &response["error"]["details"]["pointer"]
            ),
            (
                &json!("invalid_argument"),
                &json!("/args/args/set_up_memory")
            ),
            "{op}: {response}"
        );
    }
    assert!(
        !target.exists(),
        "unnegotiated setup must have no side effect"
    );
    let mut declined = args.clone();
    declined["set_up_memory"] = json!(false);
    let (off, off_hash) = core.plan(&declined);
    assert!(off.get("memory_files").is_none());
    assert_ne!(off_hash, hash);
    let refused = core.mutate(
        "project.create",
        json!({"args": declined, "plan_hash": hash}),
    );
    assert_eq!(refused["error"]["code"], "plan_changed");
    assert!(!target.exists(), "a changed consent has no side effect");

    let created = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(created["ok"], true, "creation failed");
    let project = created["result"]["project"]["id"].as_str().unwrap();
    for (path, contents, _, _) in expected {
        assert_eq!(fs::read_to_string(target.join(path)).unwrap(), contents);
    }
    assert_eq!(commit_count(&target), 1);
    assert!(git(&target, &["ls-files"]).is_empty());
    assert_eq!(
        git(
            &target,
            &["status", "--porcelain=v1", "--untracked-files=all"]
        )
        .lines()
        .collect::<Vec<_>>(),
        [
            "?? team/TEAM.md",
            "?? team/pm/CORRECTIONS.md",
            "?? team/pm/SESSION-STATE.md"
        ]
    );
    let roles = core.roles(project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
    let lead = roles.iter().find(|role| role["key"] == "lead").unwrap();
    assert_eq!(pm["control"]["idle_compaction"], true);
    assert_eq!(pm["control"]["corrections_path"], "team/pm/CORRECTIONS.md");
    assert_eq!(pm["control"]["restart_path"], "team/pm/SESSION-STATE.md");
    assert_eq!(lead["control"]["idle_compaction"], Value::Null);
    assert_eq!(lead["control"]["restart_path"], Value::Null);
    assert_eq!(lead["control"]["corrections_path"], Value::Null);
    until_launches(&mut core, 1);
    let arguments = fs::read_to_string(core.base.join("claude-state/arguments")).unwrap();
    assert!(arguments.contains("Append the owner's corrections to "));
    assert!(arguments.contains(&*target.join("team/pm/CORRECTIONS.md").to_string_lossy()));
    assert!(arguments.contains(&*target.join("team/pm/SESSION-STATE.md").to_string_lossy()));
}

#[test]
fn existing_checkout_reports_memory_without_creating_or_connecting_it() {
    if !in_memory_create_scope("existing_checkout_reports_memory_without_creating_or_connecting_it")
    {
        return;
    }
    let mut core = Core::start().unwrap();
    core.main = memory_creation_client(&core.platform);
    let root = core.projects.join("memory-existing");
    fs::create_dir_all(root.join("team")).unwrap();
    git(&root, &["init", "--initial-branch=main"]);
    fs::write(root.join("team/TEAM.md"), "Synthetic team policy\n").unwrap();
    let before = git(
        &root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    );
    let mut args = single_later("memory-existing");
    args["code"] = json!({"kind":"folder","path":root});
    args["set_up_memory"] = json!(true);
    let (plan, _) = core.plan(&args);
    assert!(plan.get("memory_files").is_none());
    let result = core.create(&args);
    assert_eq!(result["ok"], true);
    assert_eq!(
        git(
            &root,
            &["status", "--porcelain=v1", "--untracked-files=all"]
        ),
        before
    );
    assert_eq!(
        fs::read_to_string(root.join("team/TEAM.md")).unwrap(),
        "Synthetic team policy\n"
    );
    assert!(!root.join("team/agent").exists());
    let project = &result["result"]["project"]["id"];
    let roles = core.roles(project.as_str().unwrap());
    assert_eq!(roles[0]["control"]["idle_compaction"], Value::Null);
    assert_eq!(roles[0]["control"]["corrections_path"], Value::Null);
    assert_eq!(roles[0]["control"]["restart_path"], Value::Null);
}

#[test]
fn retry_keeps_an_edited_memory_file_and_accepts_the_original_bytes() {
    if !in_memory_create_scope("retry_keeps_an_edited_memory_file_and_accepts_the_original_bytes") {
        return;
    }
    let mut core = Core::start_with(&Setup::default(), Some("memory_file_written=crash")).unwrap();
    let mut args = single_later("memory-retry");
    args["set_up_memory"] = json!(true);
    let (approved, id) = interrupted_memory_creation(&mut core, &args);
    let file = &approved["memory_files"][0];
    let path = file["path"].as_str().unwrap();
    let contents = file["contents"].as_str().unwrap();
    let local = core.projects.join("memory-retry").join(path);
    assert_eq!(fs::read_to_string(&local).unwrap(), contents);
    let substep = format!("memory:{path}");
    assert_eq!(
        memory_journal(&core, &id)["substeps"][substep.as_str()],
        "entered"
    );

    let edited = "The owner edited this file before retry.";
    fs::write(&local, edited).unwrap();
    let refused = core.continue_creation(&id);
    assert_eq!(error_code(&refused), "os_error", "{refused}");
    assert_eq!(refused["error"]["details"]["path"], path);
    assert_eq!(core.creation(&id).unwrap()["state"], "failed");
    assert!(
        memory_journal(&core, &id)["substeps"]
            .get("memory:connected")
            .is_none()
    );
    assert_eq!(fs::read_to_string(&local).unwrap(), edited);

    fs::write(&local, contents).unwrap();
    let resumed = core.continue_creation(&id);
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(resumed["result"]["creation"]["state"], "done");
    assert_eq!(
        memory_journal(&core, &id)["substeps"]["memory:connected"],
        "done"
    );
    assert_eq!(fs::read_to_string(&local).unwrap(), contents);
}

#[test]
fn preexisting_empty_target_and_clone_get_no_memory_files() {
    if !in_memory_create_scope("preexisting_empty_target_and_clone_get_no_memory_files") {
        return;
    }
    let (_scratch, server, commit) = https_git();
    let mut core = Core::start_with(&clone_setup(&server, None), None).unwrap();
    core.main = memory_creation_client(&core.platform);
    let empty = core.projects.join("memory-empty");
    fs::create_dir_all(&empty).unwrap();
    let mut args = single_later("memory-empty");
    args["set_up_memory"] = json!(true);
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["found"], "empty_dir");
    assert_eq!(plan["problems"], json!([]), "{plan}");
    assert!(plan.get("memory_files").is_none());
    let created = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(entries(&empty), [".git"]);

    let mut args = clone_args("memory-clone", &server.url("sample.git"));
    args["set_up_memory"] = json!(true);
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["kind"], "clone");
    assert_eq!(plan["problems"], json!([]), "{plan}");
    assert!(plan.get("memory_files").is_none());
    let cloned = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(cloned["ok"], true, "{cloned}");
    let target = core.projects.join("memory-clone");
    assert_eq!(git(&target, &["rev-parse", "HEAD"]).trim(), commit);
    assert_eq!(entries(&target), [".git", "readme.txt"]);
}

#[test]
fn memory_connection_preserves_owner_settings_and_removed_roles_after_restart() {
    if !in_memory_create_scope(
        "memory_connection_preserves_owner_settings_and_removed_roles_after_restart",
    ) {
        return;
    }
    let mut core =
        Core::start_with(&Setup::default(), Some("before_memory_connect=crash")).unwrap();
    let mut args = team("memory-owner", None);
    args["roles"][0]["start"] = json!("later");
    args["set_up_memory"] = json!(true);
    let (approved, id) = interrupted_memory_creation(&mut core, &args);
    let root = core.projects.join("memory-owner");
    for file in approved["memory_files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        assert_eq!(
            fs::read_to_string(root.join(path)).unwrap(),
            file["contents"].as_str().unwrap()
        );
    }
    assert!(
        memory_journal(&core, &id)["substeps"]
            .get("memory:connected")
            .is_none()
    );
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let roles = core.roles(&project);
    let pm = &roles.iter().find(|role| role["key"] == "pm").unwrap()["id"];
    let lead = &roles.iter().find(|role| role["key"] == "lead").unwrap()["id"];
    let owner_rule = "OWNER-RULE.md";
    let owner_decisions = "OWNER-DECISIONS.md";
    let owner_corrections = "OWNER-CORRECTIONS.md";
    for path in [owner_rule, owner_decisions, owner_corrections] {
        fs::write(root.join(path), "Owner settings fixture").unwrap();
    }
    for (setting, value) in [
        ("compaction_rule_paths", json!([owner_rule])),
        ("compaction_decisions_path", json!(owner_decisions)),
    ] {
        let saved = core.call(
            "settings.set",
            json!({"project_id": project, "id": setting, "value": value}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
    }
    let saved = core.call(
        "role.set_control",
        json!({"role_id": pm, "corrections_path": owner_corrections}),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    let removed = core.mutate("role.remove", json!({"role_id": lead}));
    assert_eq!(removed["ok"], true, "{removed}");
    core.crash_and_restart(None);
    core.main = memory_creation_client(&core.platform);

    let resumed = core.continue_creation(&id);
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(resumed["result"]["creation"]["state"], "done");
    assert_eq!(
        memory_journal(&core, &id)["substeps"]["memory:connected"],
        "done"
    );
    for (setting, value) in [
        ("compaction_rule_paths", json!([owner_rule, "team/TEAM.md"])),
        ("compaction_decisions_path", json!(owner_decisions)),
    ] {
        let saved = core.call(
            "settings.get",
            json!({"project_id": project, "id": setting}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["result"]["value"], value);
    }
    let live = core.roles(&project);
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0]["id"], *pm);
    assert_eq!(live[0]["control"]["corrections_path"], owner_corrections);
    assert_eq!(live[0]["control"]["restart_path"], Value::Null);
    assert_eq!(live[0]["control"]["idle_compaction"], Value::Null);
    let sources: i64 = core.database().query_row(
        "SELECT count(*) FROM project_memory_sources WHERE project_id = ?1 AND role_id IS NOT NULL",
        [&project],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(sources, 0, "no generated provenance for skipped roles");
}

#[test]
fn continue_without_memory_feature_uses_the_stored_paths_and_contents() {
    if !in_memory_create_scope("continue_without_memory_feature_uses_the_stored_paths_and_contents")
    {
        return;
    }
    let mut core = Core::start_with(&Setup::default(), Some("after_register=crash")).unwrap();
    let mut args = single_later("memory-continue");
    args["set_up_memory"] = json!(true);
    let (approved, id) = interrupted_memory_creation(&mut core, &args);
    let target = core.projects.join("memory-continue");
    assert!(!target.join("team").exists());

    // Model approval by an earlier version with a different path and template.
    let mut files = approved["memory_files"].clone();
    files[0]["path"] = json!("team/APPROVED-RULES.md");
    files[0]["contents"] = json!("# Approved rules\n\nAn earlier template.\n");
    core.kill();
    Connection::open(core.state.join("ade.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE project_creations SET plan = json_set(plan, '$.memory_files', json(?2))
             WHERE id = ?1",
            (&id, files.to_string()),
        )
        .unwrap();
    core.restart(None);
    let mut without_memory =
        std::mem::replace(&mut core.main, memory_creation_client(&core.platform));
    let (full, hash) = core.plan_continue(&id);
    assert_eq!(full["memory_files"], files);
    let shown = without_memory.call("project.plan", json!({"continue": id}), None);
    assert_eq!(shown["ok"], true, "{shown}");
    assert!(shown["result"]["plan"].get("memory_files").is_none());
    assert_eq!(shown["result"]["plan_hash"], hash);

    let changed = without_memory.mutate(
        "project.create",
        json!({"continue": id, "plan_hash": "0".repeat(64)}),
    );
    assert_eq!(error_code(&changed), "plan_changed", "{changed}");
    assert!(changed["error"]["details"]["plan"].is_object());
    assert!(
        changed["error"]["details"]["plan"]
            .get("memory_files")
            .is_none()
    );
    assert_eq!(changed["error"]["details"]["plan_hash"], hash);
    assert!(!target.join("team").exists());

    let resumed =
        without_memory.mutate("project.create", json!({"continue": id, "plan_hash": hash}));
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(resumed["result"]["creation"]["state"], "done");
    assert!(!resumed.to_string().contains("memory_files"));
    for file in files.as_array().unwrap() {
        assert_eq!(
            fs::read_to_string(target.join(file["path"].as_str().unwrap())).unwrap(),
            file["contents"].as_str().unwrap()
        );
    }
    assert!(!target.join("team/TEAM.md").exists());
}

#[test]
fn a_moved_registration_rolls_back_memory_connection_and_fails_the_creation() {
    if !in_memory_create_scope(
        "a_moved_registration_rolls_back_memory_connection_and_fails_the_creation",
    ) {
        return;
    }
    let pause = tempfile::tempdir().unwrap();
    let fault = format!("before_memory_connect=pause:{}", pause.path().display());
    let mut core = Core::start_with(&Setup::default(), Some(&fault)).unwrap();
    core.main = memory_creation_client(&core.platform);
    let mut args = single_later("memory-moved");
    args["set_up_memory"] = json!(true);
    let (_, hash) = core.plan(&args);
    let mut creator = memory_creation_client(&core.platform);
    let create = thread::spawn(move || {
        creator.mutate("project.create", json!({"args": args, "plan_hash": hash}))
    });
    core.until("the memory files to be written", |_| {
        pause.path().join("before_memory_connect.reached").exists()
    });
    let running = &core.creations()[0];
    assert_eq!(running["state"], "running");
    let id = running["id"].as_str().unwrap();
    let project_id = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let moved = core.projects.join("different-registration");
    fs::create_dir(&moved).unwrap();
    // Change the registered identity while keeping the originally opened folder in place.
    let changed = Connection::open(core.state.join("ade.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE projects SET canonical_path = ?2 WHERE id = ?1",
            (&project_id, moved.to_str().unwrap()),
        )
        .unwrap();
    assert_eq!(changed, 1);
    fs::write(pause.path().join("before_memory_connect.go"), b"").unwrap();
    let refused = create.join().unwrap();
    assert_eq!(error_code(&refused), "conflict", "{refused}");
    assert_eq!(refused["error"]["details"]["project_id"], project_id);
    core.crash_and_restart(None);
    let failed = core.creation(id).unwrap();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"]["step"], "roles");
    assert!(
        memory_journal(&core, id)["substeps"]
            .get("memory:connected")
            .is_none()
    );
    let sources: i64 = core
        .database()
        .query_row(
            "SELECT count(*) FROM project_memory_sources WHERE project_id = ?1",
            [&project_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sources, 0);
}

// A Start now role that the person removes before its first launch (ADE-1191).

const REMOVED_PM_PROMPT: &str = "The brief of the PM that the creation saved.";
const WAITING_LEAD_PROMPT: &str = "The brief of the lead that waits.";
const OTHER_NOW_PROMPT: &str = "The brief of the second role that starts now.";
const PERSONS_PM_PROMPT: &str = "The brief the person gave their own PM.";

/// A team creation with every role saved and no start admitted.
struct BeforeFirstLaunch {
    core: Core,
    account: String,
    creation: String,
    project: String,
    pm: String,
    lead: String,
    qa: String,
}

/// The account signs out after the approval, so the start of the PM is refused. The core then stops
/// and starts again, and the account signs in again: a continue has nothing else in its way.
fn stopped_before_the_first_launch(key: &str) -> Option<BeforeFirstLaunch> {
    let (mut core, pause) = start_pausing_after_register()?;
    let account = core.account("Main");
    let mut args = team(key, Some(&account));
    args["roles"][0]["prompt"] = json!(REMOVED_PM_PROMPT);
    args["roles"][1]["prompt"] = json!(WAITING_LEAD_PROMPT);
    let mut qa = role("qa", "now", Some(&account));
    qa["prompt"] = json!(OTHER_NOW_PROMPT);
    args["roles"].as_array_mut().unwrap().push(qa);
    let (plan, hash) = core.plan(&args);
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the registration to end", |_| {
        pause.path().join("after_register.reached").exists()
    });
    core.sign_out(&account);
    let _ = core.call("account.check_sign_in", json!({"account_id": account}));
    fs::write(pause.path().join("after_register.go"), b"").unwrap();
    let response = create.join().unwrap();
    assert_eq!(error_code(&response), "account_unusable", "{response}");
    let failed = failed_creation(&mut core);
    assert_eq!(failed["failure"]["step"], "start", "{failed}");
    let creation = failed["id"].as_str().unwrap().to_owned();
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();

    // The state under test: three saved roles, none with a tab, a generation or a launch.
    let roles = core.roles(&project);
    assert_eq!(roles.len(), 3, "{roles:?}");
    for saved in &roles {
        assert_eq!(saved["state"], "never_started", "{saved}");
        assert_eq!(saved["terminal_id"], Value::Null, "{saved}");
    }
    let id_of = |key: &str| {
        roles.iter().find(|saved| saved["key"] == key).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (pm, lead, qa) = (id_of("pm"), id_of("lead"), id_of("qa"));
    assert!(launched_roles(&core).is_empty());
    assert_eq!(core.launches(), 0);

    core.crash_and_restart(None);
    core.sign_in(&account);
    Some(BeforeFirstLaunch {
        core,
        account,
        creation,
        project,
        pm,
        lead,
        qa,
    })
}

impl BeforeFirstLaunch {
    fn remove_pm(&mut self) {
        let removed = self.core.mutate("role.remove", json!({"role_id": self.pm}));
        assert_eq!(removed["ok"], true, "{removed}");
        assert_eq!(
            saved_roles(&self.core, "pm"),
            [(self.pm.clone(), true, None)]
        );
    }

    /// The person's own role under the removed key. Returns its id once its one launch is counted.
    fn person_starts_a_pm(&mut self) -> String {
        let started = self.core.mutate(
            "agent.start",
            json!({
                "project_id": self.project, "role": {"key": "pm", "title": "My own PM"},
                "client": "claude_code", "account_id": self.account,
                "prompt": PERSONS_PM_PROMPT
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        let mine = started["result"]["role"]["id"].as_str().unwrap().to_owned();
        assert_ne!(mine, self.pm);
        until_launches(&mut self.core, 1);
        mine
    }
}

impl Core {
    /// Undo `sign_out`.
    fn sign_in(&mut self, account: &str) {
        let state = self.base.join("claude-state");
        for name in entries(&state) {
            if name.starts_with("signedout-") {
                fs::remove_file(state.join(name)).unwrap();
            }
        }
        self.check_sign_in(account);
    }
}

/// Key and role id of every launch the store admitted.
fn launched_roles(core: &Core) -> Vec<(String, String)> {
    core.database()
        .prepare(
            "SELECT r.key, r.id FROM generations g JOIN terminals t ON t.id = g.terminal_id
             JOIN roles r ON r.id = t.role_id ORDER BY r.key, r.id, g.n",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn launch_of(key: &str, id: &str) -> (String, String) {
    (key.to_owned(), id.to_owned())
}

/// Every role ever saved under the key, oldest first: id, whether removed, and the stored prompt.
fn saved_roles(core: &Core, key: &str) -> Vec<(String, bool, Option<String>)> {
    core.database()
        .prepare(
            "SELECT id, removed_at IS NOT NULL, first_prompt FROM roles WHERE key = ?1 ORDER BY id",
        )
        .unwrap()
        .query_map([key], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// What the person set on a role, as the client sees it.
fn as_the_person_made_it(core: &mut Core, project: &str, id: &str) -> Value {
    let roles = core.roles(project);
    let found = roles.iter().find(|role| role["id"] == id).unwrap();
    json!([
        found["key"],
        found["title"],
        found["client"],
        found["model"],
        found["effort"],
        found["terminal_id"]
    ])
}

/// How often each brief reached a client: the removed PM's, the person's PM's, qa's and the lead's.
fn briefs_sent(core: &Core) -> [usize; 4] {
    let arguments =
        fs::read_to_string(core.base.join("claude-state/arguments")).unwrap_or_default();
    [
        REMOVED_PM_PROMPT,
        PERSONS_PM_PROMPT,
        OTHER_NOW_PROMPT,
        WAITING_LEAD_PROMPT,
    ]
    .map(|brief| arguments.matches(brief).count())
}

fn assert_the_lead_waits(core: &mut Core, project: &str, lead: &str) {
    assert_eq!(
        saved_roles(core, "lead"),
        [(lead.to_owned(), false, Some(WAITING_LEAD_PROMPT.to_owned()))]
    );
    let roles = core.roles(project);
    let waiting = roles.iter().find(|role| role["id"] == lead).unwrap();
    assert_eq!(waiting["state"], "never_started", "{waiting}");
}

/// The creation's page must not say that the removed role was started. The wire has no item state
/// for a removed role yet, so the positive report is not asserted here.
fn assert_the_removed_pm_is_not_reported_started(creation: &Value) {
    let items = start_items(creation);
    assert!(
        items.contains(&("qa".to_owned(), "started".to_owned())),
        "{creation}"
    );
    assert!(
        !items
            .iter()
            .any(|(key, state)| key == "pm" && state.starts_with("started")),
        "{creation}"
    );
}

#[test]
fn a_removed_start_now_role_stays_removed_when_the_creation_continues() {
    let Some(mut stopped) = stopped_before_the_first_launch("removed-pm") else {
        return;
    };
    stopped.remove_pm();
    let response = stopped.core.continue_creation(&stopped.creation);
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    let BeforeFirstLaunch {
        core,
        project,
        pm,
        lead,
        qa,
        ..
    } = &mut stopped;
    assert_eq!(
        saved_roles(core, "pm"),
        [(pm.clone(), true, None)],
        "a continue must not make the removed role again"
    );
    assert_eq!(launched_roles(core), [launch_of("qa", qa)]);
    until_launches(core, 1);
    assert_eq!(briefs_sent(core), [0, 0, 1, 0]);
    assert_eq!(core.role_account(pm), None);
    assert_eq!(core.terminals(project).len(), 1);
    assert_the_lead_waits(core, project, lead);
    assert_the_removed_pm_is_not_reported_started(creation);
}

#[test]
fn an_interrupted_start_now_role_starts_with_its_prompt_when_the_creation_continues() {
    let Some(mut stopped) = stopped_before_the_first_launch("kept-pm") else {
        return;
    };
    let response = stopped.core.continue_creation(&stopped.creation);
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    let BeforeFirstLaunch {
        core,
        account,
        project,
        pm,
        lead,
        qa,
        ..
    } = &mut stopped;
    assert_eq!(
        saved_roles(core, "pm"),
        [(pm.clone(), false, Some(REMOVED_PM_PROMPT.to_owned()))]
    );
    assert_eq!(
        launched_roles(core),
        [launch_of("pm", pm), launch_of("qa", qa)]
    );
    until_launches(core, 2);
    assert_eq!(briefs_sent(core), [1, 0, 1, 0]);
    assert_eq!(core.role_account(pm).as_deref(), Some(account.as_str()));
    assert_eq!(core.terminals(project).len(), 2);
    assert_the_lead_waits(core, project, lead);
    assert_eq!(
        start_items(creation),
        [
            ("pm".to_owned(), "started".to_owned()),
            ("qa".to_owned(), "started".to_owned())
        ]
    );
}

#[test]
fn a_persons_running_role_with_a_removed_key_is_left_as_it_is_by_a_continue() {
    let Some(mut stopped) = stopped_before_the_first_launch("own-running-pm") else {
        return;
    };
    stopped.remove_pm();
    let mine = stopped.person_starts_a_pm();
    let before = as_the_person_made_it(&mut stopped.core, &stopped.project, &mine);
    let saved_before = saved_roles(&stopped.core, "pm");
    let response = stopped.core.continue_creation(&stopped.creation);
    let BeforeFirstLaunch {
        core,
        project,
        pm,
        lead,
        qa,
        ..
    } = &mut stopped;
    // The person's role first, then the outcome of the creation.
    assert_eq!(as_the_person_made_it(core, project, &mine), before);
    assert_eq!(saved_roles(core, "pm"), saved_before);
    assert_eq!(
        launched_roles(core)
            .into_iter()
            .filter(|(key, _)| key == "pm")
            .collect::<Vec<_>>(),
        [launch_of("pm", &mine)]
    );
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    assert_eq!(
        launched_roles(core),
        [launch_of("pm", &mine), launch_of("qa", qa)]
    );
    until_launches(core, 2);
    assert_eq!(briefs_sent(core), [0, 1, 1, 0]);
    assert_eq!(core.role_account(pm), None);
    assert_eq!(core.terminals(project).len(), 2);
    assert_the_lead_waits(core, project, lead);
    assert_the_removed_pm_is_not_reported_started(creation);
}

#[test]
fn a_persons_stopped_role_with_a_removed_key_is_not_started_by_a_continue() {
    let Some(mut stopped) = stopped_before_the_first_launch("own-stopped-pm") else {
        return;
    };
    stopped.remove_pm();
    let mine = stopped.person_starts_a_pm();
    let halted = stopped.core.mutate(
        "agent.stop",
        json!({"role_id": mine, "expect_generation": 1, "stop_now": true}),
    );
    assert_eq!(halted["ok"], true, "{halted}");
    let project = stopped.project.clone();
    stopped.core.until("the person's role to end", |core| {
        core.roles(&project)
            .iter()
            .any(|role| role["id"] == mine.as_str() && role["state"] == "ended")
    });
    let before = as_the_person_made_it(&mut stopped.core, &project, &mine);
    let saved_before = saved_roles(&stopped.core, "pm");
    let response = stopped.core.continue_creation(&stopped.creation);
    assert_eq!(response["ok"], true, "{response}");
    let creation = &response["result"]["creation"];
    assert_eq!(creation["state"], "done", "{creation}");
    let BeforeFirstLaunch {
        core, pm, lead, qa, ..
    } = &mut stopped;
    assert_eq!(
        launched_roles(core),
        [launch_of("pm", &mine), launch_of("qa", qa)],
        "a continue must not start the person's role"
    );
    until_launches(core, 2);
    assert_eq!(briefs_sent(core), [0, 1, 1, 0]);
    assert_eq!(as_the_person_made_it(core, &project, &mine), before);
    assert_eq!(saved_roles(core, "pm"), saved_before);
    let roles = core.roles(&project);
    let own = roles
        .iter()
        .find(|role| role["id"] == mine.as_str())
        .unwrap();
    assert_eq!(own["state"], "ended", "{own}");
    assert_eq!(core.role_account(pm), None);
    assert_the_lead_waits(core, &project, lead);
    assert_the_removed_pm_is_not_reported_started(creation);
}

#[test]
fn removing_the_role_of_a_refused_start_offers_retry_and_the_creation_completes() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let account = core.account("Main");
    let args = team("refused-removed", Some(&account));
    let (_, hash) = core.plan(&args);
    let mut creator = core.another();
    let create = thread::spawn(move || {
        creator.call(
            "project.create",
            json!({"args": args, "plan_hash": hash}),
            Some(Uuid::now_v7()),
        )
    });
    core.until("the registration to end", |_| {
        pause.path().join("after_register.reached").exists()
    });
    // The account's folder goes after the approval: the refusal offers only another account.
    let folder: String = core
        .database()
        .query_row(
            "SELECT home_path FROM accounts WHERE id = ?1",
            [&account],
            |row| row.get(0),
        )
        .unwrap();
    fs::remove_dir_all(folder).unwrap();
    fs::write(pause.path().join("after_register.go"), b"").unwrap();
    let response = create.join().unwrap();
    assert_eq!(error_code(&response), "account_unusable", "{response}");
    let failed = failed_creation(&mut core);
    assert_eq!(failed["failure"]["step"], "start", "{failed}");
    assert_eq!(
        failed["failure"]["next"],
        json!(["choose_account"]),
        "{failed}"
    );
    let creation = failed["id"].as_str().unwrap().to_owned();
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let id_of = |roles: &[Value], key: &str| {
        roles.iter().find(|role| role["key"] == key).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let roles = core.roles(&project);
    let (pm, lead) = (id_of(&roles, "pm"), id_of(&roles, "lead"));

    let removed = core.mutate("role.remove", json!({"role_id": pm}));
    assert_eq!(removed["ok"], true, "{removed}");
    let failed = core.creation(&creation).unwrap();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"]["next"], json!(["retry"]), "{failed}");

    // The continue asks nothing of the removed role's unusable account.
    let response = core.continue_creation(&creation);
    assert_eq!(response["ok"], true, "{response}");
    let done = &response["result"]["creation"];
    assert_eq!(done["state"], "done", "{done}");
    assert!(start_items(done).is_empty(), "{done}");
    assert_eq!(saved_roles(&core, "pm"), [(pm, true, None)]);
    assert!(launched_roles(&core).is_empty());
    assert_eq!(core.launches(), 0);
    assert_eq!(
        saved_roles(&core, "lead"),
        [(lead, false, None)],
        "the lead still waits"
    );
}

#[test]
fn a_saved_role_the_person_started_is_not_launched_again_by_a_continue() {
    for (key, stop) in [("hand-running", false), ("hand-stopped", true)] {
        let Some(mut stopped) = stopped_before_the_first_launch(key) else {
            return;
        };
        let started = stopped.core.mutate(
            "agent.start",
            json!({
                "project_id": stopped.project, "role": {"key": "pm", "title": "pm"},
                "client": "claude_code", "account_id": stopped.account
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(started["result"]["role"]["id"], stopped.pm.as_str());
        until_launches(&mut stopped.core, 1);
        let project = stopped.project.clone();
        if stop {
            let halted = stopped.core.mutate(
                "agent.stop",
                json!({"role_id": stopped.pm, "expect_generation": 1, "stop_now": true}),
            );
            assert_eq!(halted["ok"], true, "{halted}");
            let pm = stopped.pm.clone();
            stopped.core.until("the saved role to end", |core| {
                core.roles(&project)
                    .iter()
                    .any(|role| role["id"] == pm.as_str() && role["state"] == "ended")
            });
        }
        let response = stopped.core.continue_creation(&stopped.creation);
        assert_eq!(response["ok"], true, "{response}");
        let creation = &response["result"]["creation"];
        assert_eq!(creation["state"], "done", "{creation}");
        let BeforeFirstLaunch {
            core, pm, lead, qa, ..
        } = &mut stopped;
        // One generation of the saved role: the person's.
        assert_eq!(
            launched_roles(core),
            [launch_of("pm", pm), launch_of("qa", qa)],
            "{key}"
        );
        until_launches(core, 2);
        assert_eq!(briefs_sent(core), [1, 0, 1, 0], "{key}");
        assert_eq!(
            start_items(creation),
            [
                ("pm".to_owned(), "started".to_owned()),
                ("qa".to_owned(), "started".to_owned())
            ]
        );
        let roles = core.roles(&project);
        let own = roles.iter().find(|role| role["id"] == pm.as_str()).unwrap();
        assert_eq!(own["state"] == "ended", stop, "{own}");
        assert_the_lead_waits(core, &project, lead);
    }
}

#[test]
fn starting_the_role_of_a_refused_start_offers_retry_and_the_creation_completes() {
    let Some((mut core, pause)) = start_pausing_after_register() else {
        return;
    };
    let (creation, account, _) = failed_at_start(&mut core, pause.path(), "refused-started");
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let roles = core.roles(&project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    core.sign_in(&account);

    let started = core.mutate(
        "agent.start",
        json!({
            "project_id": project, "role": {"key": "pm", "title": "pm"},
            "client": "claude_code", "account_id": account
        }),
    );
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["result"]["role"]["id"], pm.as_str());
    let failed = core.creation(&creation).unwrap();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"]["next"], json!(["retry"]), "{failed}");
    until_launches(&mut core, 1);

    let response = core.continue_creation(&creation);
    assert_eq!(response["ok"], true, "{response}");
    let done = &response["result"]["creation"];
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(start_items(done), [("pm".to_owned(), "started".to_owned())]);
    assert_eq!(launched_roles(&core), [launch_of("pm", &pm)]);
    assert_eq!(core.launches(), 1);
}

#[test]
fn removing_the_role_of_a_failed_spawn_offers_retry_and_no_role_is_made() {
    let Some(mut core) = Core::start_with(&Setup::default(), Some("spawn=fail")) else {
        return;
    };
    let account = core.account("Main");
    let args = team("spawn-removed", Some(&account));
    let (_, hash) = core.plan(&args);
    let response = core.mutate("project.create", json!({"args": args, "plan_hash": hash}));
    assert_eq!(error_code(&response), "spawn_failed", "{response}");
    let failed = failed_creation(&mut core);
    assert_eq!(failed["failure"]["next"], json!(["restart"]), "{failed}");
    let creation = failed["id"].as_str().unwrap().to_owned();
    let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
    let roles = core.roles(&project);
    let pm = roles.iter().find(|role| role["key"] == "pm").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let removed = core.mutate("role.remove", json!({"role_id": pm}));
    assert_eq!(removed["ok"], true, "{removed}");
    let failed = core.creation(&creation).unwrap();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"]["next"], json!(["retry"]), "{failed}");

    let response = core.continue_creation(&creation);
    assert_eq!(response["ok"], true, "{response}");
    let done = &response["result"]["creation"];
    assert_eq!(done["state"], "done", "{done}");
    assert!(start_items(done).is_empty(), "{done}");
    let saved = saved_roles(&core, "pm");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!((&saved[0].0, saved[0].1), (&pm, true));
    // The one generation is the failed spawn's.
    assert_eq!(launched_roles(&core), [launch_of("pm", &pm)]);
    assert_eq!(core.launches(), 0);
}

#[test]
fn a_choice_waiting_for_admission_writes_nothing_for_a_role_the_person_started_or_removed() {
    for (key, remove) in [("choice-started", false), ("choice-removed", true)] {
        let Some((mut core, pause)) = start_pausing(&["before_admit"]) else {
            return;
        };
        let (id, first, _) = failed_at_start(&mut core, pause.path(), key);
        let second = core.account("Second");
        let project = core.projects()[0]["id"].as_str().unwrap().to_owned();
        let roles = core.roles(&project);
        let pm = roles.iter().find(|role| role["key"] == "pm").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let planned = core.call(
            "project.plan",
            json!({"continue": id, "choose": {"key": "pm", "account_id": second}}),
        );
        assert_eq!(planned["ok"], true, "{planned}");
        let hash = planned["result"]["plan_hash"].as_str().unwrap().to_owned();
        let mut chooser = core.another();
        let choose =
            json!({"creation_id": id, "key": "pm", "account_id": second, "plan_hash": hash});
        let choice = thread::spawn(move || {
            chooser.call(
                "project.create_choose_account",
                choose,
                Some(Uuid::now_v7()),
            )
        });
        core.until("the choice to wait for its admission", |_| {
            pause.path().join("before_admit.reached").exists()
        });

        // The person acts on the saved role between the plan and the admission.
        core.sign_in(&first);
        if remove {
            let removed = core.mutate("role.remove", json!({"role_id": pm}));
            assert_eq!(removed["ok"], true, "{removed}");
        } else {
            let started = core.mutate(
                "agent.start",
                json!({
                    "project_id": project, "role": {"key": "pm", "title": "pm"},
                    "client": "claude_code", "account_id": first
                }),
            );
            assert_eq!(started["ok"], true, "{started}");
            assert_eq!(started["result"]["role"]["id"], pm.as_str());
            until_launches(&mut core, 1);
        }
        // The creation with its journal, the payer and the role, as the person's action left them.
        let written = |core: &Core| {
            let creation: (String, String, String, i64) = core
                .database()
                .query_row(
                    "SELECT op_id, steps, failure, updated_at FROM project_creations WHERE id = ?1",
                    [&id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap();
            (creation, core.role_account(&pm), saved_roles(core, "pm"))
        };
        let before = written(&core);
        assert_eq!(before.1, (!remove).then(|| first.clone()), "{key}");

        fs::write(pause.path().join("before_admit.go"), b"").unwrap();
        let refused = choice.join().unwrap();
        assert_eq!(error_code(&refused), "invalid_argument", "{refused}");
        assert_eq!(refused["error"]["details"]["pointer"], "/choose/key");
        assert_eq!(refused["error"]["details"]["reason"], "no_such_start");
        assert_eq!(refused["error"]["admitted"], false);
        assert_eq!(written(&core), before, "{key}");

        let failed = core.creation(&id).unwrap();
        assert_eq!(failed["failure"]["next"], json!(["retry"]), "{failed}");
        let response = core.continue_creation(&id);
        assert_eq!(response["ok"], true, "{response}");
        let done = &response["result"]["creation"];
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(core.role_account(&pm), before.1, "{key}");
        assert_eq!(saved_roles(&core, "pm"), [(pm.clone(), remove, None)]);
        if remove {
            assert!(start_items(done).is_empty(), "{done}");
            assert!(launched_roles(&core).is_empty());
            assert_eq!(core.launches(), 0);
        } else {
            assert_eq!(start_items(done), [("pm".to_owned(), "started".to_owned())]);
            assert_eq!(launched_roles(&core), [launch_of("pm", &pm)]);
            assert_eq!(core.launches(), 1);
        }
    }
}

fn windows_askpass(directory: &Path, marker: &Path) -> PathBuf {
    let script = directory.join("askpass.cmd");
    fs::write(
        &script,
        format!(
            "@echo off\r\necho called> \"{}\"\r\nexit /b 1\r\n",
            marker.display()
        ),
    )
    .unwrap();
    script
}

#[test]
fn a_windows_askpass_marks_when_git_invokes_it() {
    use std::io::Write;

    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the askpass fixture uses a Windows .cmd script");
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let marker = scratch.path().join("askpass-ran");
    let script = windows_askpass(scratch.path(), &marker);
    let mut child = Command::new("git")
        .current_dir(scratch.path())
        .args(["-c", "credential.helper=", "-c"])
        .arg(format!("core.askPass={}", script.display()))
        .args(["credential", "fill"])
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", scratch.path().join("absent-config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=fixture.invalid\n\n")
        .unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(fs::read_to_string(marker).unwrap().trim(), "called");
}
