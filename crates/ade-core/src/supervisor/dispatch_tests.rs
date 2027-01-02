use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{
    BaseEnvironment, Environment, IpcStream, PlatformConfig, PlatformError, SHUTDOWN_BUDGET,
    ShellInfo, Shells, TraceSink,
    fake::{FakeConfig, FakeHandle, platform},
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::{
    store::{Change, ProjectRecord},
    wire::{
        common::Topic,
        projects::{ProjectOrigin, ProjectState},
        session::{SubscribeArgs, SubscriptionSnapshot},
    },
};

mod service_helpers {
    use crate as ade_core;
    include!("../../tests/service_helpers.rs");

    pub(super) async fn receive(stream: &mut dyn IpcStream) -> std::io::Result<Value> {
        let body = read_frame(stream).await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }
}

use service_helpers::Core;

#[path = "accept_tests.rs"]
mod accept;
#[path = "pty_socket_tests.rs"]
mod pty_socket;
#[path = "timer_tests.rs"]
mod timer;

const BOUND: Duration = Duration::from_secs(5);

pub(crate) struct FixtureShells {
    pub(crate) delegate: Arc<dyn Shells>,
    pub(crate) git: Option<(PathBuf, Environment)>,
    pub(crate) refresh_pause: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
}

impl Shells for FixtureShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.delegate.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.delegate.available()
    }

    fn claude_registry_policy_seen(&self) -> bool {
        self.delegate.claude_registry_policy_seen()
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        if refresh && let Some((entered, release)) = &self.refresh_pause {
            entered.send(()).unwrap();
            let _ = release.lock().unwrap().recv_timeout(BOUND * 3);
        }
        let mut base = self.delegate.base_environment(refresh)?;
        if let Some((_, env)) = &self.git {
            base.env = env.clone();
        }
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        if name != "git" {
            return self.delegate.resolve_program(name, env);
        }
        self.git
            .as_ref()
            .map(|(git, _)| git.clone())
            .ok_or(PlatformError::NotFound {
                what: "program",
                detail: "git".into(),
            })
    }
}

#[test]
fn reload_and_snapshot_share_the_core_cursor() {
    let scratch = tempfile::tempdir().unwrap();
    let (mut platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        git: None,
        refresh_pause: None,
    });
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        ipc::default_limits(),
        super::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let args = SubscribeArgs {
        topics: vec![Topic::Core],
        project_id: None,
        cursor: None,
        snapshot: Some(true),
    };
    let (connection, _) = service.hub.attach();

    thread::scope(|scope| {
        let (captured, wait_for_snapshot) = mpsc::channel();
        let (release, finish_snapshot) = mpsc::channel();
        let service_ref = &service;
        scope.spawn(move || {
            wait_for_snapshot.recv_timeout(BOUND).unwrap();
            // Force the reload into the snapshot/cursor gap whenever that gap is unlocked.
            if let Ok(state) = service_ref.state.try_lock() {
                drop(state);
                service_ref.reload_environment(true).unwrap();
                release.send(()).unwrap();
            } else {
                release.send(()).unwrap();
                service_ref.reload_environment(true).unwrap();
            }
        });
        service
            .subscribe_at_core_cut(connection, 1, &args, |state| {
                let core = state.clone();
                captured.send(()).unwrap();
                finish_snapshot.recv_timeout(BOUND).unwrap();
                Some(SubscriptionSnapshot {
                    core: Some(core),
                    machine_load: None,
                    projects: None,
                    worktrees: None,
                    terminals: None,
                    operations: None,
                    accounts: None,
                })
            })
            .unwrap();
    });

    let next_frame = || {
        let output = service.hub.next(connection).unwrap();
        serde_json::from_str::<Value>(output.text().unwrap()).unwrap()
    };
    let response = next_frame();
    let cut = response["result"]["cursor"]["ev"].as_u64().unwrap();
    let source = &response["result"]["snapshot"]["core"]["environment"]["source"];
    if cut == service.hub.head() {
        assert_eq!(source, "login_shell", "snapshot is older than its cursor");
    } else {
        assert_eq!(source, "inherited");
        let reload = next_frame();
        assert_eq!(reload["name"], "core.updated");
        assert_eq!(reload["sub"], response["result"]["sub"]);
        assert!(reload["ev"].as_u64().unwrap() > cut);
        assert_eq!(reload["data"]["environment"]["source"], "login_shell");
    }
}

#[test]
fn start_at_login_reads_and_updates_fake_lifetime() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    platform
        .lifetime
        .install(&scratch.path().join("ade-core"))
        .unwrap();
    let mut core = Core::start(platform, machine.another_instance());
    let mut stream = core.connect();
    core.greet(&mut *stream);
    let instance = core.wait_initialized(&mut *stream)["result"]["core"]["instance_id"].clone();

    assert_eq!(
        core.request(&mut *stream, 2, "core.autostart", json!({}))["result"],
        json!({"state": "off"})
    );
    assert_eq!(
        core.request(
            &mut *stream,
            3,
            "core.set_autostart",
            json!({"enabled": true})
        )["result"],
        json!({"state": "on"})
    );
    assert_eq!(
        core.client.lifetime.autostart().unwrap(),
        ade_platform::Autostart::On
    );
    assert_eq!(
        core.request(&mut *stream, 4, "core.autostart", json!({}))["result"],
        json!({"state": "on"})
    );
    assert_eq!(
        core.request(
            &mut *stream,
            5,
            "core.set_autostart",
            json!({"enabled": false})
        )["result"],
        json!({"state": "off"})
    );
    assert_eq!(
        core.client.lifetime.autostart().unwrap(),
        ade_platform::Autostart::Off
    );
    assert_eq!(
        core.request(&mut *stream, 6, "core.status", json!({}))["result"]["core"]["instance_id"],
        instance
    );
    assert_eq!(core.stop(&mut *stream)["code"], "shutting_down");
}

#[test]
fn start_at_login_refuses_to_disable_when_it_would_stop_the_core() {
    use ade_platform::{Autostart, IfCoreRunning};

    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    platform
        .lifetime
        .install(&scratch.path().join("ade-core"))
        .unwrap();
    platform
        .lifetime
        .set_autostart(true, IfCoreRunning::Keep)
        .unwrap();
    machine.set_faults(|faults| faults.autostart_off_conflicts_while_running = true);

    let mut core = Core::start(platform, machine.another_instance());
    let mut stream = core.connect();
    core.greet(&mut *stream);
    core.wait_initialized(&mut *stream);
    let refused = core.request(
        &mut *stream,
        2,
        "core.set_autostart",
        json!({"enabled": false}),
    );
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(
        refused["error"]["details"]["platform_code"], "autostart_would_stop_core",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["message"],
        "Turning off start at login would stop the running adehq core.",
        "{refused}"
    );
    assert!(core.client.lifetime.running().unwrap().is_some());
    assert_eq!(core.client.lifetime.autostart().unwrap(), Autostart::On);
    assert_eq!(core.stop(&mut *stream)["code"], "shutting_down");
}

#[test]
fn stop_rejects_new_requests_and_drains_an_active_request() {
    let scratch = tempfile::tempdir().unwrap();
    let (mut platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    let (entered, reloading) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        git: None,
        refresh_pause: Some((entered, Mutex::new(hold))),
    });
    let core = Core::start(platform, machine.another_instance());
    let mut active = core.connect();
    let mut control = core.connect();
    core.greet(&mut *active);
    core.greet(&mut *control);
    assert_eq!(
        core.wait_initialized(&mut *control)["result"]["core"]["state"],
        "ready"
    );
    assert_eq!(
        core.request(
            &mut *control,
            2,
            "events.subscribe",
            json!({"topics": ["core"]})
        )["ok"],
        true
    );

    core.write(
        &mut *active,
        &request(3, "core.reload_environment", json!({})),
    );
    reloading.recv_timeout(BOUND).unwrap();
    let lifetime = core.client.lifetime.clone();
    let stop = thread::spawn(move || lifetime.stop(SHUTDOWN_BUDGET));
    let stopping = core.read(&mut *control);
    assert_eq!(stopping["name"], "core.updated");
    assert_eq!(stopping["data"]["core"]["state"], "stopping");
    let mut late = request(4, "project.register", json!({"path": scratch.path()}));
    late["op_id"] = json!(Uuid::now_v7());
    core.write(&mut *control, &late);
    let denied = core.read(&mut *control);
    assert_eq!(
        denied["id"], 4,
        "stop must answer new requests while draining: {denied}"
    );
    assert_eq!(denied["error"]["code"], "shutting_down", "{denied}");
    assert_eq!(denied["error"]["admitted"], false);

    release.send(()).unwrap();
    let completed = core.read(&mut *active);
    assert_eq!(
        completed["id"], 3,
        "the active request must finish before bye: {completed}"
    );
    assert_eq!(completed["ok"], true, "{completed}");
    assert_eq!(core.read(&mut *active)["code"], "shutting_down");
    assert!(matches!(
        stop.join().unwrap().unwrap(),
        ade_platform::Stopped::Graceful
    ));
}

struct SocketGit {
    scratch: TempDir,
    platform: Platform,
    machine: FakeHandle,
    projects: PathBuf,
    environment: Environment,
}

impl SocketGit {
    fn new() -> Option<Self> {
        Self::with_trace_sinks(Vec::new())
    }

    fn with_trace_sinks(trace_sinks: Vec<Arc<dyn TraceSink>>) -> Option<Self> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the socket supervisor fixture needs native Git, PTY, and process supervision",
            );
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let mut config = FakeConfig::new(&root);
        config.trace_sinks = trace_sinks;
        let (mut platform, machine) = platform(config).unwrap();
        let projects = platform.paths.projects_root_default();
        fs::create_dir_all(&projects).unwrap();
        let suffix = &Uuid::now_v7().simple().to_string()[16..];
        let native = ade_platform::native(PlatformConfig {
            root_override: Some(root),
            instance_suffix: Some(suffix.into()),
            paths_override: Some(platform.paths.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        // Use the real Unix endpoint and Git with a controllable service lifetime.
        platform.ipc = native.ipc;
        platform.processes = native.processes;
        platform.pty = native.pty;
        platform.shells = native.shells;

        let mut environment = Environment::new();
        environment.set("HOME", platform.paths.home());
        environment.set("PATH", "/usr/bin:/bin");
        environment.set("GIT_CONFIG_NOSYSTEM", "1");
        environment.set("GIT_CONFIG_GLOBAL", "/dev/null");
        environment.set("GIT_AUTHOR_NAME", "ADE test");
        environment.set("GIT_AUTHOR_EMAIL", "ade@example.invalid");
        environment.set("GIT_COMMITTER_NAME", "ADE test");
        environment.set("GIT_COMMITTER_EMAIL", "ade@example.invalid");
        Some(Self {
            scratch,
            platform,
            machine,
            projects,
            environment,
        })
    }

    fn repository(&self, name: &str) -> PathBuf {
        let path = self.projects.join(name);
        fs::create_dir(&path).unwrap();
        for args in [
            &["init", "-b", "main"][..],
            &["commit", "--allow-empty", "-m", "dispatch fixture"][..],
        ] {
            let command = Command::new("/usr/bin/git")
                .args(args)
                .current_dir(&path)
                .env_clear()
                .envs(self.environment.iter())
                .output()
                .unwrap();
            assert!(command.status.success(), "{command:?}");
        }
        path
    }

    fn seed_project(&self, path: &Path, key: &str) -> String {
        let paths = self.platform.paths.as_ref();
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let canonical_path = paths.canonicalize(path).unwrap();
        let common_dir = paths.canonicalize(&path.join(".git")).unwrap();
        let id = Uuid::now_v7().to_string();
        store
            .apply(&[Change::PutProject(&ProjectRecord {
                id: id.clone(),
                key: key.into(),
                name: key.into(),
                path: path.to_str().unwrap().into(),
                file_id: paths.file_id(canonical_path.as_path()).unwrap(),
                common_dir_file_id: paths.file_id(common_dir.as_path()).unwrap(),
                canonical_path,
                common_dir,
                default_branch: Some("main".into()),
                state: ProjectState::Ok,
                origin: ProjectOrigin::Local,
                added_at: now(),
                updated_at: now(),
                removed_at: None,
            })])
            .unwrap();
        id
    }

    fn start(mut self, git: PathBuf) -> (Core, TempDir) {
        self.platform.shells = Arc::new(FixtureShells {
            delegate: self.platform.shells,
            git: Some((git, self.environment)),
            refresh_pause: None,
        });
        let mut client = self.machine.another_instance();
        client.ipc = self.platform.ipc.clone();
        let core = Core::start(self.platform, client);
        (core, self.scratch)
    }
}

fn ready(core: &Core) -> Box<dyn IpcStream> {
    let mut socket = core.connect();
    core.greet(&mut *socket);
    let ready = core.wait_initialized(&mut *socket);
    assert_eq!(ready["result"]["core"]["state"], "ready", "{ready}");
    assert_eq!(ready["result"]["git"]["available"], true, "{ready}");
    socket
}

fn request(id: u32, op: &str, args: Value) -> Value {
    json!({"t": "req", "id": id, "op": op, "args": args})
}

#[test]
fn blocked_git_leaves_other_projects_free_on_the_same_socket() {
    let Some(mut fixture) = SocketGit::new() else {
        return;
    };
    let first = fixture.repository("first");
    let second = fixture.repository("second");
    let first_id = fixture.seed_project(&first, "first");
    let second_id = fixture.seed_project(&second, "second");
    let git = fixture.scratch.path().join("git-dispatch-fixture");
    let armed = fixture.scratch.path().join("armed");
    let entered = fixture.scratch.path().join("entered");
    let release = fixture.scratch.path().join("release");
    ade_platform::fixture_fs::write_script(
        &git,
        r#"#!/bin/sh
if [ "$PWD" = "$ADE_DISPATCH_REPO" ] && [ -e "$ADE_DISPATCH_ARMED" ]; then
    case " $* " in
        *" worktree list "*)
            : > "$ADE_DISPATCH_ENTERED"
            for i in $(seq 1 600); do
                [ -e "$ADE_DISPATCH_RELEASE" ] && exec /usr/bin/git "$@"
                sleep 0.02
            done
            exit 1
            ;;
    esac
fi
exec /usr/bin/git "$@"
"#,
        0o700,
    )
    .unwrap();
    assert!(
        Command::new("/usr/bin/chmod")
            .args([OsStr::new("700"), git.as_os_str()])
            .status()
            .unwrap()
            .success()
    );
    for (key, path) in [
        ("ADE_DISPATCH_REPO", &first),
        ("ADE_DISPATCH_ARMED", &armed),
        ("ADE_DISPATCH_ENTERED", &entered),
        ("ADE_DISPATCH_RELEASE", &release),
    ] {
        fixture.environment.set(key, path);
    }
    let (mut core, _scratch) = fixture.start(git);
    let mut socket = ready(&core);
    fs::write(&armed, "").unwrap();
    core.write(
        &mut *socket,
        &request(2, "worktree.list", json!({"project_id": first_id})),
    );
    let deadline = Instant::now() + BOUND;
    while !entered.is_file() {
        assert!(
            Instant::now() < deadline,
            "project A never entered the Git command"
        );
        thread::sleep(Duration::from_millis(10));
    }
    core.write(
        &mut *socket,
        &request(3, "worktree.list", json!({"project_id": second_id})),
    );
    let observed = core.runtime.block_on(async {
        tokio::time::timeout(BOUND, service_helpers::receive(&mut *socket)).await
    });
    fs::write(&release, "").unwrap();
    let second = observed
        .expect("project B must finish while Git is still blocked on project A")
        .unwrap();
    assert_eq!(
        second["id"], 3,
        "project B must finish before releasing project A: {second}"
    );
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["result"]["worktrees"][0]["project_id"], second_id);
    let first = core.read(&mut *socket);
    assert_eq!(first["id"], 2);
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["result"]["worktrees"][0]["project_id"], first_id);
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}

#[test]
fn socket_register_commits_the_project_receipt_and_events() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("register");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut socket = ready(&core);
    assert_eq!(
        core.request(
            &mut *socket,
            2,
            "events.subscribe",
            json!({"topics": ["projects", "worktrees", "operations"]})
        )["ok"],
        true
    );
    let op_id = Uuid::now_v7();
    let mut register = request(3, "project.register", json!({"path": path}));
    register["op_id"] = json!(op_id);
    core.write(&mut *socket, &register);
    let added = core.read(&mut *socket);
    assert_eq!(added["name"], "project.added", "{added}");
    let project = &added["data"]["project"];
    assert_eq!(project["path"], json!(path));
    let worktree = core.read(&mut *socket);
    assert_eq!(worktree["name"], "worktree.added", "{worktree}");
    assert_eq!(worktree["data"]["worktree"]["project_id"], project["id"]);
    let updated = core.read(&mut *socket);
    assert_eq!(updated["name"], "project.updated", "{updated}");
    assert_eq!(updated["data"]["project"]["id"], project["id"]);
    let result = assert_receipt_and_replay(&core, &mut *socket, register);
    assert_eq!(result["project"]["id"], project["id"]);
    assert_eq!(result["outcome"], "registered");
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}

#[test]
fn socket_remove_commits_the_receipt_and_keeps_the_checkout() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("remove");
    let project_id = fixture.seed_project(&path, "remove");
    let head = fs::read(path.join(".git/refs/heads/main")).unwrap();
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut socket = ready(&core);
    assert_eq!(
        core.request(
            &mut *socket,
            2,
            "events.subscribe",
            json!({"topics": ["projects", "operations"]})
        )["ok"],
        true
    );
    let mut remove = request(3, "project.remove", json!({"project_id": project_id}));
    remove["op_id"] = json!(Uuid::now_v7());
    core.write(&mut *socket, &remove);
    let removed = core.read(&mut *socket);
    assert_eq!(removed["name"], "project.removed", "{removed}");
    assert_eq!(removed["data"]["project_id"], project_id);
    assert_eq!(
        assert_receipt_and_replay(&core, &mut *socket, remove),
        json!({"project_id": project_id})
    );
    let listed = core.request(&mut *socket, 6, "project.list", json!({}));
    assert_eq!(listed["result"]["projects"], json!([]));
    assert_eq!(fs::read(path.join(".git/refs/heads/main")).unwrap(), head);
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}

fn assert_receipt_and_replay(core: &Core, socket: &mut dyn IpcStream, mut request: Value) -> Value {
    let updated = core.read(socket);
    assert_eq!(updated["name"], "operation.updated", "{updated}");
    let operation = &updated["data"]["operation"];
    assert_eq!(operation["op_id"], request["op_id"]);
    assert_eq!(operation["state"], "succeeded");
    let reply = core.read(socket);
    assert_eq!(reply["id"], request["id"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["ev"].as_u64().unwrap() >= updated["ev"].as_u64().unwrap());
    assert_eq!(reply["result"], operation["result"]);

    let receipt = core.request(
        socket,
        4,
        "operation.get",
        json!({"op_id": request["op_id"]}),
    );
    assert_eq!(receipt["result"]["operation"], *operation);
    request["id"] = json!(5);
    core.write(socket, &request);
    let replay = core.read(socket);
    assert_eq!(
        replay["id"], 5,
        "retry must return a receipt without new events: {replay}"
    );
    assert_eq!(replay["result"], reply["result"]);
    reply["result"].clone()
}

#[test]
fn welcome_accounts_grants_are_for_a_negotiating_phone_and_exclude_roles() {
    use crate::wire::common::{AuthScheme, Principal, PrincipalKind, Scope};

    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        ipc::default_limits(),
        super::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: Some(Uuid::now_v7().to_string()),
        set: None,
        session: None,
    };
    let role = Principal {
        kind: PrincipalKind::Role,
        via: AuthScheme::RoleCapability,
        role_id: Some(Uuid::now_v7().to_string()),
        project_id: Some(Uuid::now_v7().to_string()),
        generation: Some(1),
        device_id: None,
        set: None,
        session: None,
    };
    let phone_welcome = ipc::welcome(&service, &phone, false, true);
    assert_eq!(phone_welcome.features, ["accounts"]);
    assert_eq!(phone_welcome.grants[0].scope, Scope::All);
    for op in crate::wire::accounts::OPS {
        let needs_limit_policy = matches!(
            *op,
            crate::accounts::limit_policy::GET | crate::accounts::limit_policy::SET
        );
        assert_eq!(
            phone_welcome.grants[0]
                .ops
                .iter()
                .any(|granted| granted == op),
            !needs_limit_policy,
            "{op}"
        );
        assert!(!ipc::granted(&role, op), "{op}");
    }
    for welcome in [
        ipc::welcome(&service, &role, false, true),
        ipc::welcome(&service, &phone, false, false),
    ] {
        assert!(welcome.features.is_empty());
        assert!(
            welcome
                .grants
                .iter()
                .flat_map(|grant| &grant.ops)
                .all(|op| { !op.starts_with("account.") })
        );
    }
}
