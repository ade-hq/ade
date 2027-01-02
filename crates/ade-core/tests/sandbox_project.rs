//! The bundled replay sidecar through the real Linux core, role IPC and PTYs.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{IpcStream, Platform, PlatformConfig};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(15);
const CORE: &str = env!("CARGO_BIN_EXE_ade-core");
const REPLAY: &str = env!("CARGO_BIN_EXE_ade-replay");
const CHECKOUT: &str = "ade-sandbox";
const SIBLINGS: &str = ".worktrees/ade-sandbox";

struct SandboxCore {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
    child: Child,
    platform: Platform,
    projects: PathBuf,
    /// The core's program and the suffix of its instance.
    launch: (PathBuf, String),
    _scratch: TempDir,
}

fn spawn(program: &Path, root: &Path, suffix: &str) -> Child {
    let home = root.join("home");
    Command::new(program)
        .args(["--service", "--test-loopback"])
        .arg(root.join("port.json"))
        .args(["--test-origin", "http://127.0.0.1", "--test-root"])
        .arg(root)
        .args(["--test-instance", suffix])
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_RUNTIME_DIR", root.join("xdg"))
        .env("ADE_PLATFORM_TRACE", root.join("trace.jsonl"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn connect(runtime: &Runtime, platform: &Platform, child: &mut Child) -> Box<dyn IpcStream> {
    match runtime.block_on(platform.ipc.connect(BOUND)) {
        Ok(connection) => connection.stream,
        Err(error) => {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("test core did not bind its socket: {error}");
        }
    }
}

impl SandboxCore {
    fn start() -> Option<Self> {
        Self::start_with_projects(None)
    }

    fn start_with_projects(projects: Option<&Path>) -> Option<Self> {
        Self::start_program(Path::new(CORE), projects)
    }

    fn start_program(program: &Path, projects: Option<&Path>) -> Option<Self> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the worktree sandbox uses Linux namespaces and bubblewrap",
            );
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let projects = projects.map_or_else(|| root.join("projects"), Path::to_path_buf);
        let home = root.join("home");
        let xdg = root.join("xdg");
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in [&projects, &home, &xdg, &root.join("config")] {
            platform.paths.ensure_private_dir(dir).unwrap();
        }
        fs::write(
            root.join("config/config.toml"),
            format!("config_version = 1\nprojects_root = {}\n", json!(projects)),
        )
        .unwrap();
        let mut child = spawn(program, &root, &suffix);
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let stream = connect(&runtime, &platform, &mut child);
        let mut core = Self {
            stream,
            runtime,
            child,
            platform,
            projects,
            launch: (program.to_path_buf(), suffix),
            _scratch: scratch,
        };
        core.greet();
        Some(core)
    }

    fn greet(&mut self) {
        let welcome = self.exchange(json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "sandbox-test", "version": "1"},
            "features": ["agents", "accounts", "sandbox"]
        }));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!("sandbox"))
        );
        self.until("core ready", |core| {
            let status = core.call("core.status", json!({}), None);
            status["result"]["core"]["state"] == "ready"
        });
    }

    fn database(&self) -> rusqlite::Connection {
        let state = &self.platform.paths.dirs().state;
        rusqlite::Connection::open(state.join("ade.sqlite3")).unwrap()
    }

    /// The computer restarts: the core stops, and starts again under another boot id after
    /// `meanwhile` has had its database. Only a restart proves that nothing of the old tabs runs.
    fn restart(&mut self, meanwhile: impl FnOnce(&rusqlite::Connection)) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        self.until("the core's end", |core| {
            core.child.try_wait().unwrap().is_some()
        });
        let root = self._scratch.path().canonicalize().unwrap();
        let _ = fs::remove_file(root.join("port.json"));
        let db = self.database();
        meanwhile(&db);
        let boot = Uuid::now_v7().to_string();
        assert!(
            db.execute("UPDATE generations SET boot = ?1", [boot])
                .unwrap()
                > 0
        );
        drop(db);
        let (program, suffix) = &self.launch;
        self.child = spawn(program, &root, suffix);
        self.stream = connect(&self.runtime, &self.platform, &mut self.child);
        self.greet();
    }

    fn exchange(&mut self, frame: Value) -> Value {
        let body = serde_json::to_vec(&frame).unwrap();
        let size = u32::try_from(body.len() + 1).unwrap();
        self.runtime.block_on(async {
            timeout(BOUND, async {
                let stream = &mut self.stream;
                stream.write_u32(size).await.unwrap();
                stream.write_u8(0).await.unwrap();
                stream.write_all(&body).await.unwrap();
                let size = stream.read_u32().await.unwrap() as usize;
                assert!((2..=4_194_305).contains(&size));
                assert_eq!(stream.read_u8().await.unwrap(), 0);
                let mut reply = vec![0; size - 1];
                stream.read_exact(&mut reply).await.unwrap();
                serde_json::from_slice(&reply).unwrap()
            })
            .await
            .expect("bounded local IPC")
        })
    }

    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if let Some(op_id) = op_id {
            frame["op_id"] = json!(op_id);
        }
        let response = self.exchange(frame);
        assert_eq!(response["id"], 1, "{response}");
        response
    }

    fn mutate(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, Some(Uuid::now_v7()))
    }

    fn create(&mut self) -> Value {
        let response = self.mutate("project.create_sandbox", json!({}));
        assert_eq!(response["ok"], true, "{response}");
        response["result"]["project"].clone()
    }

    fn remove(&mut self, project: &Value) -> Value {
        self.mutate(
            "project.remove_sandbox",
            json!({
                "project_id": project["id"],
                "confirm_path": project["path"],
            }),
        )
    }

    /// The events in the core's trace file so far whose `field` is `name`. The platform's own
    /// stages are named in `stage`; the core's are all `core` there and named in `marker`.
    fn traced(&self, field: &str, name: &str) -> Vec<Value> {
        fs::read_to_string(self._scratch.path().join("trace.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|event| event[field] == name)
            .collect()
    }

    fn until(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for SandboxCore {
    fn drop(&mut self) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[test]
fn creates_five_account_free_roles_and_removes_the_project() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let op_id = Uuid::now_v7();
    let created = core.call("project.create_sandbox", json!({}), Some(op_id));
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(created["result"]["project"]["sandbox"], true);
    let project = &created["result"]["project"];
    assert_eq!(
        project["canonical_path"],
        json!(core.projects.join(CHECKOUT))
    );
    assert_eq!(
        core.call("project.create_sandbox", json!({}), Some(op_id))["result"],
        created["result"]
    );
    let checkout = core.projects.join(CHECKOUT);
    assert!(checkout.join("index.html").is_file());
    assert!(checkout.join("TASKS.md").is_file());
    let trees = core.projects.join(SIBLINGS);
    for task in ["task-counter", "task-styles"] {
        assert!(trees.join(task).join(".git").is_file());
    }

    let args = json!({"project_id": project["id"]});
    let roles = core.call("role.list", args.clone(), None);
    let mut keys = roles["result"]["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["key"].as_str().unwrap())
        .collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(keys, ["lead", "pm", "reviewer", "worker-1", "worker-2"]);
    core.until("five verified working replay tabs", |core| {
        let response = core.call("terminal.list", args.clone(), None);
        let rows = response["result"]["terminals"].as_array().unwrap();
        assert_eq!(rows.len(), 5, "{response}");
        rows.iter().all(|tab| {
            assert!(tab.get("accounts").is_none(), "{tab}");
            assert_eq!(tab["agent"]["model"], "ade-replay");
            tab["state"] == "running"
                && tab["agent"]["session"]["verification"] == "verified"
                && tab["agent"]["state"] == "running"
        })
    });
    let accounts = core.call("account.list", json!({}), None);
    assert_eq!(accounts["result"]["accounts"], json!([]));

    let removed = core.remove(project);
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(!checkout.exists());
    assert!(!trees.exists());
    let projects = core.call("project.list", json!({}), None);
    assert_eq!(projects["result"]["projects"], json!([]));
    let roles = core.call("role.list", json!({}), None);
    assert_eq!(roles["result"]["roles"], json!([]));
    let tabs = core.call("terminal.list", json!({}), None);
    assert_eq!(tabs["result"]["terminals"], json!([]));
}

#[test]
fn refuses_a_different_repository_at_the_sandbox_path() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let checkout = core.projects.join(CHECKOUT);
    let original = core.projects.join("original");
    fs::rename(&checkout, &original).unwrap();
    init(&checkout);
    let protected = checkout.join("keep.txt");
    fs::write(&protected, "independent repository").unwrap();

    let response = core.remove(&project);
    assert_eq!(
        response["error"]["code"], "repository_identity_mismatch",
        "{response}"
    );
    assert_eq!(
        fs::read_to_string(protected).unwrap(),
        "independent repository"
    );
    assert!(original.join("index.html").is_file());
    assert!(core.projects.join(SIBLINGS).is_dir());
    fs::remove_dir_all(checkout).unwrap();
    fs::rename(original, core.projects.join(CHECKOUT)).unwrap();
    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

#[test]
fn an_ordinary_project_cannot_launch_the_team_or_use_sandbox_removal() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let checkout = core.projects.join(CHECKOUT);
    init(&checkout);
    let added = core.mutate("project.register", json!({"path": checkout}));
    assert_eq!(added["ok"], true, "{added}");
    let project = &added["result"]["project"];
    assert!(project.get("sandbox").is_none());

    let start = core.mutate(
        "agent.start",
        json!({
            "project_id": project["id"],
            "role": {"key": "pm", "title": "PM"},
            "client": "claude_code",
            "model": "ade-replay"
        }),
    );
    assert_eq!(start["error"]["code"], "single_agent_project", "{start}");
    let response = core.remove(project);
    assert_eq!(
        response["error"]["code"], "repository_identity_mismatch",
        "{response}"
    );
    assert!(checkout.join(".git").is_dir());
}

#[test]
fn retries_removal_after_the_checkout_loses_its_git_marker() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let checkout = core.projects.join(CHECKOUT);
    let blocked = checkout.join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("file"), "sandbox data").unwrap();
    chmod(&blocked, "000");
    let interrupted = core.remove(&project);
    let tombstone = core.projects.join(format!(
        ".ade-sandbox-removing-{}",
        project["id"].as_str().unwrap()
    ));
    let leftover = if tombstone.is_dir() {
        &tombstone
    } else {
        &checkout
    };
    chmod(&leftover.join("blocked"), "700");
    assert_eq!(interrupted["error"]["code"], "os_error", "{interrupted}");
    let git = leftover.join(".git");
    if git.is_dir() {
        fs::remove_dir_all(git).unwrap();
    }

    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(!tombstone.exists());
    assert!(!checkout.exists());
    assert!(!core.projects.join(SIBLINGS).exists());
    assert_eq!(
        core.call("project.list", json!({}), None)["result"]["projects"],
        json!([])
    );
}

/// What the core stored of the demo project and what ADE's file about its folders says, as if an
/// earlier start of the computer had given the disk another number. `also` changes the file further.
fn renumber(db: &rusqlite::Connection, file: &Path, also: impl FnOnce(&mut Value)) {
    for (table, column) in [
        ("projects", "file_id"),
        ("projects", "common_dir_file_id"),
        ("worktrees", "file_id"),
    ] {
        let sql = format!(
            "UPDATE {table} SET {column} = 'other-disk' || substr({column}, instr({column}, ':'))"
        );
        assert!(db.execute(&sql, []).unwrap() > 0);
    }
    let mut owned: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    for id in [
        "/checkout",
        "/git_dir",
        "/sibling",
        "/workers/0/dir",
        "/workers/1/dir",
    ] {
        let id = owned.pointer_mut(id).unwrap();
        let (_, object) = id.as_str().unwrap().split_once(':').unwrap();
        *id = json!(format!("other-disk:{object}"));
    }
    also(&mut owned);
    fs::write(file, owned.to_string()).unwrap();
}

/// The file id that the core has stored for the demo project's folder.
fn stored_id(core: &SandboxCore) -> String {
    core.database()
        .query_row("SELECT file_id FROM projects", [], |row| row.get(0))
        .unwrap()
}

/// Event: the computer restarts, and the disk with the projects gets another number.
#[test]
fn a_demo_project_on_a_renumbered_disk_starts_and_goes() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let role = verified_tab(&mut core, &project, None)["agent"]["role_id"].clone();
    let checkout = core.projects.join(CHECKOUT);
    let marker = checkout.join(".git/ade-sandbox.json");
    core.restart(|db| renumber(db, &marker, |_| ()));

    let present = core.platform.paths.file_id(&checkout).unwrap();
    assert_eq!(stored_id(&core), present.as_str(), "it was renewed");
    let opened = core.create();
    assert_eq!(opened["id"], project["id"]);
    assert_eq!(opened["state"], "ok", "{opened}");
    let args = json!({"project_id": project["id"]});
    core.until("an agent that starts again", |core| {
        let tabs = core.call("terminal.list", args.clone(), None);
        let tabs = tabs["result"]["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["agent"]["role_id"] == role);
        tab.is_some_and(|tab| start_again(core, tab)["ok"] == true)
    });
    verified_tab(&mut core, &project, Some(&role));

    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(!checkout.exists());
    assert!(!core.projects.join(SIBLINGS).exists());
}

/// The restart comes in the middle of the removal: the folder is moved aside and its marker is gone.
#[test]
fn a_demo_project_half_removed_before_a_restart_goes_from_a_renumbered_disk() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let blocked = core.projects.join(CHECKOUT).join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("file"), "sandbox data").unwrap();
    chmod(&blocked, "000");
    let interrupted = core.remove(&project);
    let name = format!(".ade-sandbox-removing-{}", project["id"].as_str().unwrap());
    let aside = core.projects.join(&name);
    chmod(&aside.join("blocked"), "700");
    assert_eq!(interrupted["error"]["code"], "os_error", "{interrupted}");
    let _ = fs::remove_dir_all(aside.join(".git"));
    let state = &core.platform.paths.dirs().state;
    let journal = state.join(format!("{name}.json"));
    core.restart(|db| renumber(db, &journal, |_| ()));

    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(!aside.exists());
    assert!(!journal.exists());
}

/// Event: another disk is mounted at the projects folder, with the demo project of another ADE whose
/// folders have the same object numbers.
#[test]
fn a_demo_project_of_another_ade_with_the_same_object_numbers_is_not_touched() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let checkout = core.projects.join(CHECKOUT);
    let marker = checkout.join(".git/ade-sandbox.json");
    core.restart(|db| {
        renumber(db, &marker, |owned| {
            owned["project_id"] = json!(Uuid::now_v7());
        });
    });

    assert!(stored_id(&core).starts_with("other-disk:"));
    let opened = core.mutate("project.create_sandbox", json!({}));
    let removed = core.remove(&project);
    for refused in [opened, removed] {
        assert_eq!(
            refused["error"]["code"], "repository_identity_mismatch",
            "{refused}"
        );
    }
    assert!(checkout.join("index.html").is_file());
    for task in ["task-counter", "task-styles"] {
        let folder = core.projects.join(SIBLINGS).join(task);
        assert!(folder.join(".git").is_file());
    }
}

#[test]
fn adopts_the_marked_folders_of_an_unregistered_sandbox() {
    let projects = tempfile::tempdir().unwrap();
    let projects = projects.path().canonicalize().unwrap();
    let Some(mut original) = SandboxCore::start_with_projects(Some(&projects)) else {
        return;
    };
    let seeded = original.create();
    drop(original);

    // Keep the seeded folders and their file IDs, but start with an empty registry.
    let mut core = SandboxCore::start_with_projects(Some(&projects)).unwrap();
    assert_eq!(
        core.call("project.list", json!({}), None)["result"]["projects"],
        json!([])
    );
    let recovered = core.create();
    assert_eq!(recovered["id"], seeded["id"]);
    assert_eq!(recovered["sandbox"], true);
    let removed = core.remove(&recovered);
    assert_eq!(removed["ok"], true, "{removed}");
}

#[test]
fn names_unmarked_sandbox_folders_and_leaves_them_untouched() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let checkout = core.projects.join(CHECKOUT);
    let sibling = core.projects.join(SIBLINGS);
    init(&checkout);
    fs::create_dir_all(&sibling).unwrap();
    let files = [checkout.join("keep"), sibling.join("keep")];
    for file in &files {
        fs::write(file, "keep this").unwrap();
    }

    let response = core.mutate("project.create_sandbox", json!({}));
    for path in [&checkout, &sibling] {
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(path.to_str().unwrap())),
            "{response}"
        );
    }
    assert_eq!(response["error"]["code"], "already_exists", "{response}");
    assert_eq!(
        response["error"]["details"]["paths"],
        json!([checkout, sibling])
    );
    for file in files {
        assert_eq!(fs::read_to_string(file).unwrap(), "keep this");
    }
}

#[test]
fn refuses_worktree_create_for_the_sandbox() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let project = core.create();
    let response = core.mutate(
        "worktree.create",
        json!({
            "project_id": project["id"],
            "task": "extra",
            "branch": {"mode": "new", "name": "extra"},
            "base": {"ref": "HEAD"},
        }),
    );
    assert_eq!(response["error"]["code"], "unsupported", "{response}");
    assert_eq!(
        response["error"]["details"]["what"], "sandbox_worktree_create",
        "{response}"
    );
    assert!(!core.projects.join(SIBLINGS).join("extra").exists());
    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

/// S3-H5 review B2: with a default Claude Code account in the registry, a
/// same-client handover in the sandbox still starts its replacement without an
/// account, as the replay launch does, instead of failing at the spawn fence.
#[test]
fn a_sandbox_handover_starts_its_replacement_without_the_default_account() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    let account = core.mutate(
        "account.create",
        json!({"client": "claude_code", "kind": "subscription", "overage": "none", "label": "Default"}),
    );
    assert_eq!(account["ok"], true, "{account}");
    assert_eq!(
        account["result"]["account"]["is_default"], true,
        "{account}"
    );
    let project = core.create();
    let args = json!({"project_id": project["id"]});
    let mut tab = Value::Null;
    core.until("a verified replay tab", |core| {
        let response = core.call("terminal.list", args.clone(), None);
        let found = response["result"]["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row["state"] == "running" && row["agent"]["session"]["verification"] == "verified"
            })
            .cloned();
        found.map(|row| tab = row).is_some()
    });
    let role_id = tab["agent"]["role_id"].clone();
    let generation = tab["generation"].as_u64().unwrap();

    let preview = core.call(
        "agent.handover_pack",
        json!({"role_id": role_id, "target": {"session": "new"}}),
        None,
    );
    assert_eq!(preview["ok"], true, "{preview}");

    let reply = core.mutate(
        "agent.relaunch",
        json!({
            "role_id": role_id, "expect_generation": generation, "session": "new",
            "wait_ms": 0, "handover": {"note": "skip", "confirm": false}
        }),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let result = &reply["result"];
    assert_eq!(result["handover"]["phase"], "done", "{reply}");
    assert_eq!(result["handover"]["to"]["client"], "claude_code", "{reply}");
    assert_eq!(
        result["handover"]["to"]["account_id"],
        Value::Null,
        "{reply}"
    );
    assert_eq!(result["terminal"]["id"], tab["id"], "{reply}");
    assert_eq!(result["terminal"]["generation"], generation + 1, "{reply}");
    assert!(result["terminal"].get("accounts").is_none(), "{reply}");

    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

/// A replay takes full access the way Claude Code would, and the settings of the person's own
/// Claude Code are nothing to it.
#[test]
fn a_replay_launches_with_full_access_whatever_the_persons_settings_forbid() {
    let Some(mut core) = SandboxCore::start() else {
        return;
    };
    // The core's own HOME: `paths.home()` here is the home of the person who runs the tests.
    let settings = core._scratch.path().join("home/.claude");
    fs::create_dir_all(&settings).unwrap();
    let forbid = r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#;
    fs::write(settings.join("settings.json"), forbid).unwrap();
    let project = core.create();
    let tab = verified_tab(&mut core, &project, None);
    let flag = ["--permission-mode", "bypassPermissions"];
    let first = replay_args(&core, &tab);
    assert!(!first.iter().any(|arg| flag.contains(&&**arg)), "{first:?}");
    let reply = core.mutate(
        "agent.relaunch",
        json!({
            "role_id": tab["agent"]["role_id"], "expect_generation": tab["generation"],
            "session": "new", "profile": {"permission": "full"},
        }),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let profile = json!({"answer_language": null, "permission": "full"});
    assert_eq!(reply["result"]["role"]["profile"], profile, "{reply}");
    // A verified session proves that the replay takes the words, its command line that it got them.
    let next = verified_tab(&mut core, &project, Some(&tab["agent"]["role_id"]));
    assert_eq!(
        next["generation"],
        reply["result"]["terminal"]["generation"]
    );
    let args = replay_args(&core, &next);
    let pairs = args.windows(2).filter(|pair| *pair == flag).count();
    assert_eq!(pairs, 1, "{args:?}");
    let written = fs::read_to_string(launch_settings(&core, &next)).unwrap();
    let written: Value = serde_json::from_str(&written).unwrap();
    assert_eq!(written["skipDangerousModePermissionPrompt"], true);

    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

/// The settings file ADE writes for the tab's present generation.
fn launch_settings(core: &SandboxCore, tab: &Value) -> PathBuf {
    let agents = core.platform.paths.dirs().state.join("agents");
    agents
        .join(tab["id"].as_str().unwrap())
        .join(tab["generation"].to_string())
        .join("claude-settings.json")
}

/// The command line the system holds for the tab's running replay, found by its own settings file.
fn replay_args(core: &SandboxCore, tab: &Value) -> Vec<String> {
    let settings = launch_settings(core, tab);
    let settings = settings.to_str().unwrap();
    let mut found: Vec<Vec<String>> = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| fs::read(entry.ok()?.path().join("cmdline")).ok())
        .map(|line| {
            let line = String::from_utf8_lossy(&line).into_owned();
            line.split_terminator('\0').map(str::to_owned).collect()
        })
        .filter(|args: &Vec<String>| {
            args.first()
                .is_some_and(|program| program.ends_with("ade-replay"))
                && args.windows(2).any(|pair| pair == ["--settings", settings])
        })
        .collect();
    // A helper that the replay starts shows the replay's own line until it runs its program.
    found.dedup();
    assert_eq!(found.len(), 1, "one replay with {settings}: {found:?}");
    found.remove(0)
}

/// The two programs of a package in a folder of their own.
struct Installed(TempDir);

impl Installed {
    /// The folder and the core that runs from it; None where these cases do not run.
    fn start() -> Option<(Self, SandboxCore)> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the installed sandbox fixture needs Linux namespaces, bubblewrap, and procfs",
            );
            return None;
        }
        let installed = Self(tempfile::tempdir().unwrap());
        installed.put(CORE, "ade-core");
        installed.put(REPLAY, "ade-replay");
        let core = SandboxCore::start_program(&installed.core(), None)?;
        Some((installed, core))
    }

    fn core(&self) -> PathBuf {
        self.0.path().canonicalize().unwrap().join("ade-core")
    }

    /// As a package manager does it: the whole file under another name, then a rename over the old
    /// one. `cp` writes it, so no other test's child can inherit the open file and make it busy.
    fn put(&self, program: &str, name: &str) {
        let staged = self.0.path().join(format!("{name}.new"));
        let copied = Command::new("cp").arg(program).arg(&staged).status();
        assert!(copied.unwrap().success());
        fs::rename(staged, self.0.path().join(name)).unwrap();
    }
}

fn verified_tab(core: &mut SandboxCore, project: &Value, role: Option<&Value>) -> Value {
    let args = json!({"project_id": project["id"]});
    let mut tab = Value::Null;
    core.until("a verified replay tab", |core| {
        let response = core.call("terminal.list", args.clone(), None);
        let rows = response["result"]["terminals"].as_array().unwrap();
        let found = rows.iter().find(|row| {
            row["state"] == "running"
                && row["agent"]["session"]["verification"] == "verified"
                && role.is_none_or(|role| row["agent"]["role_id"] == *role)
        });
        found.map(|row| tab = row.clone()).is_some()
    });
    tab
}

fn start_again(core: &mut SandboxCore, tab: &Value) -> Value {
    core.mutate(
        "agent.relaunch",
        json!({
            "role_id": tab["agent"]["role_id"],
            "expect_generation": tab["generation"],
            "session": "new",
        }),
    )
}

/// ADE-503: a package update replaces the running core's file. An agent started after it gets
/// hooks that name the new file, and only their report verifies its session.
#[test]
fn an_agent_started_after_the_cores_file_was_replaced_reports() {
    let Some((installed, mut core)) = Installed::start() else {
        return;
    };
    let project = core.create();
    let before = verified_tab(&mut core, &project, None);

    installed.put(CORE, "ade-core");
    let running = fs::read_link(format!("/proc/{}/exe", core.child.id())).unwrap();
    assert_ne!(running, installed.core(), "the file was not replaced");

    let started = start_again(&mut core, &before);
    assert_eq!(started["ok"], true, "{started}");
    let after = verified_tab(&mut core, &project, Some(&before["agent"]["role_id"]));
    assert_eq!(
        after["generation"].as_u64(),
        before["generation"]
            .as_u64()
            .map(|generation| generation + 1),
        "{after}"
    );
    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

/// ADE-503: a file that has passed is not asked again, so a start after a stop does not depend on a
/// second answer in time; another file is asked.
#[test]
fn two_starts_after_one_replacement_ask_the_new_file_once() {
    let Some((installed, mut core)) = Installed::start() else {
        return;
    };
    let project = core.create();
    let mut tab = verified_tab(&mut core, &project, None);
    let role = tab["agent"]["role_id"].clone();

    for (replace, asked) in [(true, 1), (false, 1), (true, 2)] {
        if replace {
            installed.put(CORE, "ade-core");
        }
        let started = start_again(&mut core, &tab);
        assert_eq!(started["ok"], true, "{started}");
        tab = started["result"]["terminal"].clone();
        // The spawn is traced after the question, so once it is in the file the count is final.
        let spawn = format!("{}:{}", tab["id"].as_str().unwrap(), tab["generation"]);
        core.until("the start in the trace", |core| {
            core.traced("stage", "spawn_begin")
                .iter()
                .any(|event| event["tag"] == spawn)
        });
        let questions = core.traced("marker", "forwarder.replaced_asked");
        assert_eq!(questions.len(), asked, "{questions:?}");
        tab = verified_tab(&mut core, &project, Some(&role));
    }
    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

/// ADE-503: the new file is a program whose reports do not reach the running core. The start is
/// refused with the reason the window has words for, before the agent that runs is stopped.
#[test]
fn an_agent_does_not_start_when_the_replaced_file_cannot_report() {
    let Some((installed, mut core)) = Installed::start() else {
        return;
    };
    let project = core.create();
    let before = verified_tab(&mut core, &project, None);

    installed.put(REPLAY, "ade-core");
    let refused = start_again(&mut core, &before);
    assert_eq!(refused["error"]["code"], "unavailable", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "core_replaced",
        "{refused}"
    );
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    let still = verified_tab(&mut core, &project, Some(&before["agent"]["role_id"]));
    assert_eq!(still["generation"], before["generation"], "{still}");

    // A file that can report again is enough; the core did not restart.
    installed.put(CORE, "ade-core");
    let started = start_again(&mut core, &before);
    assert_eq!(started["ok"], true, "{started}");
    let removed = core.remove(&project);
    assert_eq!(removed["ok"], true, "{removed}");
}

#[test]
fn sandbox_operations_are_outside_the_base_operation_enum() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../contracts/core-ipc/common.schema.json"
    ))
    .unwrap();
    let operations = schema["$defs"]["OpName"]["enum"].as_array().unwrap();
    for operation in ["project.create_sandbox", "project.remove_sandbox"] {
        assert!(!operations.contains(&json!(operation)), "{operation}");
    }
}

fn chmod(path: &Path, mode: &str) {
    assert!(
        Command::new("chmod")
            .arg(mode)
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
}

fn init(path: &Path) {
    assert!(
        Command::new("git")
            .args(["init", "--quiet", "--template=", "-b", "main"])
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
}
