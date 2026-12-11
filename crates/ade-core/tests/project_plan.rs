//! `project.plan` and the stored pieces of a new local project (ADE-102, projects.md 2.1, 4 and
//! 7.2), driven over the socket of the built core against fixture folders.

#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_core::{
    store::{Change, CreationRecord, Journal, Store, Substep},
    wire::{
        agents::AdapterAgentMode,
        projects::{CreateArgs, CreatePlan, CreationKind, CreationState},
    },
};
use ade_platform::{IpcStream, Platform, PlatformConfig};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(15);
const FAILED_ID: &str = "01a254c3-1000-7001-8001-5eed00000c01";
const BUSY_ID: &str = "01a254c3-1000-7002-8002-5eed00000c02";
const CANCELLED_ID: &str = "01a254c3-1000-7003-8003-5eed00000c03";

/// Where the core's projects root comes from.
enum Root {
    /// An existing folder named in config.toml.
    Existing,
    /// No setting: `~/project` of the scratch home, which does not exist.
    Default,
    /// A folder named in config.toml whose parent is missing too.
    NoParent,
}

struct PlanCore {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
    child: Child,
    platform: Platform,
    projects: PathBuf,
    home: PathBuf,
    _scratch: TempDir,
}

impl PlanCore {
    fn start() -> Option<Self> {
        Self::start_with(Root::Existing, |_, _| {})
    }

    fn start_with(root: Root, seed: impl FnOnce(&Path, &mut Store)) -> Option<Self> {
        if std::env::consts::OS != "linux" {
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let home = base.join("home");
        let xdg = base.join("xdg");
        let projects = match root {
            Root::Existing => base.join("projects"),
            Root::Default => home.join("project"),
            Root::NoParent => base.join("absent/deeper/projects"),
        };
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(base.clone()),
            instance_suffix: Some(suffix.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in [&home, &xdg, &base.join("config")] {
            platform.paths.ensure_private_dir(dir).unwrap();
        }
        if matches!(root, Root::Existing) {
            platform.paths.ensure_private_dir(&projects).unwrap();
        }
        match root {
            Root::Default => fs::write(base.join("config/config.toml"), "config_version = 1\n"),
            _ => fs::write(
                base.join("config/config.toml"),
                format!("config_version = 1\nprojects_root = {}\n", json!(projects)),
            ),
        }
        .unwrap();
        {
            platform
                .paths
                .ensure_private_dir(&platform.paths.dirs().state)
                .unwrap();
            let guard = platform.lifetime.acquire_instance().unwrap();
            let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            seed(&projects, &mut store);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(base.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(&base)
            .args(["--test-instance", &suffix])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", &xdg)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let stream = match runtime.block_on(platform.ipc.connect(BOUND)) {
            Ok(connection) => connection.stream,
            Err(error) => {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("test core did not bind its socket: {error}");
            }
        };
        let mut core = Self {
            stream,
            runtime,
            child,
            platform,
            projects,
            home,
            _scratch: scratch,
        };
        let welcome = core.exchange(json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "plan-test", "version": "1"},
            "features": ["agents", "accounts", "create_project"]
        }));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!("create_project")),
            "{welcome}"
        );
        core.until("core ready", |core| {
            let status = core.call("core.status", json!({}), None);
            status["result"]["core"]["state"] == "ready"
        });
        Some(core)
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

    /// `project.plan` that must succeed: the plan and its hash.
    fn plan(&mut self, args: Value) -> (Value, String) {
        let response = self.call("project.plan", json!({"args": args}), None);
        assert_eq!(response["ok"], true, "{response}");
        let plan = response["result"]["plan"].clone();
        let hash = response["result"]["plan_hash"].as_str().unwrap().to_owned();
        assert_eq!(hash, plan_hash(&plan), "{plan}");
        (plan, hash)
    }

    fn plan_continue(&mut self, id: &str) -> Value {
        self.call("project.plan", json!({"continue": id}), None)
    }

    fn register(&mut self, path: &Path, key: &str) -> Value {
        let response = self.mutate(
            "project.register",
            json!({"path": path, "key": key, "name": key}),
        );
        assert_eq!(response["ok"], true, "{response}");
        response["result"]["project"].clone()
    }

    fn until(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for PlanCore {
    fn drop(&mut self) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// RFC 8785 for the values of a plan: members by name, no spaces, no floats.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            let members: Vec<_> = keys
                .into_iter()
                .map(|key| format!("{}:{}", json!(key), canonical(&map[key])))
                .collect();
            format!("{{{}}}", members.join(","))
        }
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

/// The hash of projects.md 2.1: SHA-256 in hex of the plan without `problems`.
fn plan_hash(plan: &Value) -> String {
    let mut plan = plan.clone();
    plan.as_object_mut().unwrap().remove("problems").unwrap();
    Sha256::digest(canonical(&plan).as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn git(directory: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .current_dir(directory)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(arguments)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository with one commit on `main`.
fn repository(path: &Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-b", "main"]);
    git(path, &["commit", "--allow-empty", "-m", "first"]);
}

fn head(path: &Path) -> String {
    let output = Command::new("git")
        .current_dir(path)
        .args(["rev-parse", "HEAD"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn role(key: &str, client: &str, start: &str) -> Value {
    json!({"key": key, "title": key, "client": client, "start": start})
}

fn single(key: &str, code: Value) -> Value {
    json!({
        "name": "Fixture", "key": key, "code": code, "agent_mode": "single",
        "roles": [role("agent", "claude_code", "later")]
    })
}

fn team(key: &str) -> Value {
    json!({
        "name": "Fixture", "key": key, "code": {"kind": "new"}, "agent_mode": "team",
        "roles": [role("pm", "claude_code", "later"), role("lead", "claude_code", "later")]
    })
}

fn folder(path: &Path) -> Value {
    json!({"kind": "folder", "path": path})
}

fn problems(plan: &Value) -> Vec<&Value> {
    plan["problems"].as_array().unwrap().iter().collect()
}

fn codes(plan: &Value) -> Vec<&str> {
    problems(plan)
        .iter()
        .map(|problem| problem["code"].as_str().unwrap())
        .collect()
}

fn problem<'a>(plan: &'a Value, code: &str) -> &'a Value {
    problems(plan)
        .into_iter()
        .find(|problem| problem["code"] == code)
        .unwrap_or_else(|| panic!("no {code} problem in {}", plan["problems"]))
}

fn kinds(plan: &Value) -> Vec<String> {
    plan["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|write| write["what"].as_str().unwrap().to_owned())
        .collect()
}

fn state_of(plan: &Value, what: &str) -> String {
    plan["writes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|write| write["what"] == what)
        .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_clean_plan_lists_every_write_and_changes_nothing() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let (plan, hash) = core.plan(team("shop"));
    assert!(problems(&plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "none");
    assert_eq!(plan["kind"], "new");
    assert_eq!(plan["branch"], "main");
    assert_eq!(plan["root_missing"], false);
    assert_eq!(plan["root"]["canonical"], json!(core.projects));
    assert_eq!(
        plan["target"]["canonical"],
        json!(core.projects.join("shop"))
    );
    // The scratch home has no Git identity: the fixed one is shown.
    assert_eq!(
        plan["identity"],
        json!({"name": "ADE", "email": "ade@example.invalid"})
    );
    assert_eq!(
        kinds(&plan),
        ["dir", "git_init", "commit", "register", "role", "role"]
    );
    assert!(
        plan["writes"][2]["message"]
            .as_str()
            .unwrap()
            .ends_with("ADE-Create: <creation id>")
    );
    assert_eq!(plan["roles"][0]["account_id"], Value::Null);
    // The plan is a read: the same answers give the same hash, and nothing exists afterwards.
    let (_, again) = core.plan(team("shop"));
    assert_eq!(hash, again);
    assert!(!core.projects.join("shop").exists());
    let list = core.call("project.list", json!({}), None);
    assert_eq!(list["result"]["projects"], json!([]));
    assert_eq!(list["result"]["creations"], json!([]));
    // A prompt reaches the plan only as its hash.
    let mut with_prompt = team("shop");
    with_prompt["roles"][1]["prompt"] = json!("Write the first draft");
    let (plan, other) = core.plan(with_prompt);
    assert_ne!(hash, other);
    assert_eq!(
        plan["roles"][1]["prompt_sha256"],
        json!(
            Sha256::digest(b"Write the first draft")
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    );
    assert!(!plan.to_string().contains("first draft"));
}

#[test]
fn a_global_git_identity_is_the_author_of_the_first_commit() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    // `git config --global` reads the scratch home.
    fs::write(
        core.home.join(".gitconfig"),
        "[user]\n\tname = Ann Lee\n\temail = ann@example.com\n",
    )
    .unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(
        plan["identity"],
        json!({"name": "Ann Lee", "email": "ann@example.com"})
    );
}

#[test]
fn the_arguments_are_checked_and_every_problem_is_listed() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let mut args = single("shop-", json!({"kind": "new"}));
    args["name"] = json!("   ");
    args["roles"] = json!([role("worker", "claude_code", "later")]);
    let (plan, _) = core.plan(args);
    let pointers: Vec<_> = problems(&plan)
        .iter()
        .filter(|problem| problem["code"] == "invalid_argument")
        .map(|problem| problem["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(pointers, ["/key", "/name", "/roles"], "{plan}");
    assert_eq!(
        problem(&plan, "invalid_argument")["details"]["reason"],
        "edge_hyphen"
    );
    // A team needs its PM; duplicate role keys are refused.
    let mut args = team("shop");
    args["roles"] = json!([
        role("lead", "claude_code", "later"),
        role("lead", "codex", "later")
    ]);
    let (plan, _) = core.plan(args);
    let reasons: Vec<_> = problems(&plan)
        .iter()
        .map(|problem| problem["details"]["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, ["duplicate", "team_needs_pm"], "{plan}");
    // A path the platform cannot use is an error, not a problem.
    let relative = core.call(
        "project.plan",
        json!({"args": single("shop", json!({"kind": "folder", "path": "relative/dir"}))}),
        None,
    );
    assert_eq!(relative["ok"], true, "{relative}");
    assert_eq!(
        problem(&relative["result"]["plan"], "invalid_argument")["pointer"],
        "/code/path"
    );
    let unsupported = core.call(
        "project.plan",
        json!({"args": single("shop", json!({"kind": "folder", "path": "/a/./b"}))}),
        None,
    );
    assert_eq!(unsupported["ok"], false, "{unsupported}");
    assert_eq!(unsupported["error"]["code"], "path_unsupported");
    // A creation that was never stored cannot be continued.
    let missing = core.plan_continue("01a254c3-1000-7009-8009-5eed00000c09");
    assert_eq!(missing["error"]["code"], "not_found");
}

#[test]
fn a_taken_key_and_the_state_of_the_target_are_problems() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let existing = core.projects.join("taken");
    repository(&existing);
    let project = core.register(&existing, "taken");
    let (plan, _) = core.plan(team("taken"));
    assert_eq!(
        problem(&plan, "project_key_taken")["details"]["project_id"],
        project["id"]
    );
    // The key is free but its folder holds a repository that is a live project.
    let (plan, _) = core.plan(single("taken", folder(&existing)));
    let found = problem(&plan, "already_exists");
    assert_eq!(found["details"]["project_id"], project["id"], "{plan}");
    assert_eq!(found["details"]["id"], project["id"]);

    // An empty directory is taken as it is; anything inside it is refused.
    let target = core.projects.join("shop");
    fs::create_dir(&target).unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(plan["found"], "empty_dir");
    assert!(problems(&plan).is_empty(), "{plan}");
    fs::write(target.join("notes.txt"), "mine").unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(
        problem(&plan, "folder_not_empty")["details"]["path"],
        json!(target)
    );
    fs::remove_file(target.join("notes.txt")).unwrap();
    // Worktrees of an earlier project with the same key never mix in.
    let worktrees = core.projects.join(".worktrees/shop");
    fs::create_dir_all(worktrees.join("task")).unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(
        problem(&plan, "folder_not_empty")["details"]["path"],
        json!(worktrees)
    );
    fs::remove_dir_all(core.projects.join(".worktrees")).unwrap();
    fs::remove_dir(&target).unwrap();

    // A file or a link at the target is not a folder.
    fs::write(&target, "a file").unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(problem(&plan, "folder_taken")["details"]["kind"], "file");
    fs::remove_file(&target).unwrap();
    symlink(&existing, &target).unwrap();
    let (plan, _) = core.plan(team("shop"));
    assert_eq!(problem(&plan, "folder_taken")["details"]["kind"], "link");
    assert_eq!(
        problem(&plan, "folder_taken")["details"]["path"],
        json!(target)
    );
}

#[test]
fn a_folder_is_planned_with_the_evidence_the_register_step_checks_again() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let path = core.projects.join("legacy");
    repository(&path);
    let (plan, _) = core.plan(single("legacy", folder(&path)));
    assert!(problems(&plan).is_empty(), "{plan}");
    assert_eq!(plan["kind"], "folder");
    assert_eq!(plan["found"], "repository");
    assert_eq!(plan["branch"], "main");
    assert_eq!(plan["identity"], Value::Null);
    assert_eq!(kinds(&plan), ["register", "role"]);
    let evidence = &plan["repository"];
    assert_eq!(evidence["head"], head(&path));
    assert_eq!(evidence["top_level"], json!(path));
    assert_eq!(evidence["common_dir"], json!(path.join(".git")));
    assert!(evidence["top_level_file_id"].as_str().unwrap().len() > 2);
    // A commit moves HEAD and so the plan.
    let (_, before) = core.plan(single("legacy", folder(&path)));
    git(&path, &["commit", "--allow-empty", "-m", "second"]);
    let (moved, after) = core.plan(single("legacy", folder(&path)));
    assert_ne!(before, after);
    assert_eq!(moved["repository"]["head"], head(&path));
    // A detached HEAD has no branch.
    git(&path, &["checkout", "--detach"]);
    let (detached, _) = core.plan(single("legacy", folder(&path)));
    assert_eq!(detached["branch"], Value::Null);
    // Before the first commit there is a branch and no head.
    let fresh = core.projects.join("fresh");
    fs::create_dir(&fresh).unwrap();
    git(&fresh, &["init", "-b", "main"]);
    let (unborn, _) = core.plan(single("fresh", folder(&fresh)));
    assert_eq!(unborn["branch"], "main");
    assert_eq!(unborn["repository"]["head"], Value::Null);
    assert!(problems(&unborn).is_empty(), "{unborn}");
}

#[test]
fn the_refusals_of_register_are_problems_of_a_folder() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    // Outside the projects root, and missing.
    let outside = TempDir::new().unwrap();
    repository(outside.path());
    let (plan, _) = core.plan(single("outside", folder(outside.path())));
    assert!(codes(&plan).contains(&"path_outside_root"), "{plan}");
    assert_eq!(
        problem(&plan, "path_outside_root")["details"]["root"],
        json!(core.projects)
    );
    let missing = core.projects.join("missing");
    let (plan, _) = core.plan(single("missing", folder(&missing)));
    assert_eq!(codes(&plan), ["path_not_found"], "{plan}");
    // A folder that is no repository, and a linked worktree.
    let plain = core.projects.join("plain");
    fs::create_dir(&plain).unwrap();
    let (plan, _) = core.plan(single("plain", folder(&plain)));
    assert_eq!(
        problem(&plan, "not_a_repository")["details"]["reason"],
        "no_git"
    );
    let main = core.projects.join("main-tree");
    repository(&main);
    let linked = core.projects.join("linked");
    git(
        &main,
        &["worktree", "add", "-b", "other", linked.to_str().unwrap()],
    );
    let (plan, _) = core.plan(single("linked", folder(&linked)));
    assert!(codes(&plan).contains(&"not_main_worktree"), "{plan}");
    // Bare repositories are refused too.
    let bare = core.projects.join("bare");
    fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare"]);
    let (plan, _) = core.plan(single("bare", folder(&bare)));
    assert_eq!(
        problem(&plan, "not_a_repository")["details"]["reason"],
        "bare"
    );
}

#[test]
fn a_repository_registered_before_is_opened_and_never_created_over() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    // A removed registration is restored by opening the project, not by creating one.
    let gone = core.projects.join("gone");
    repository(&gone);
    let project = core.register(&gone, "gone");
    let removed = core.mutate("project.remove", json!({"project_id": project["id"]}));
    assert_eq!(removed["ok"], true, "{removed}");
    let (plan, _) = core.plan(single("gone", folder(&gone)));
    let found = problem(&plan, "registered_before");
    assert_eq!(found["details"]["project_id"], project["id"], "{plan}");
    assert_eq!(found["details"]["outcome"], "restore");
    // A new project at that folder is told the same.
    let (plan, _) = core.plan(single("gone", json!({"kind": "new"})));
    assert_eq!(
        problem(&plan, "registered_before")["details"]["outcome"],
        "restore",
        "{plan}"
    );
    // A registered repository the owner moved is relocated by opening it.
    let old = core.projects.join("old");
    repository(&old);
    let project = core.register(&old, "old");
    let moved = core.projects.join("moved");
    fs::rename(&old, &moved).unwrap();
    let (plan, _) = core.plan(single("moved", folder(&moved)));
    let found = problem(&plan, "registered_before");
    assert_eq!(found["details"]["project_id"], project["id"], "{plan}");
    assert_eq!(found["details"]["outcome"], "relocate");
}

fn seeded_plan(key: &str, root: &Path) -> CreatePlan {
    serde_json::from_value(json!({
        "root": {"display": root, "canonical": root},
        "target": {"display": root.join(key), "canonical": root.join(key)},
        "root_missing": false, "kind": "new", "found": "none", "branch": "main",
        "identity": {"name": "ADE", "email": "ade@example.invalid"},
        "key": key, "name": "Seeded", "agent_mode": "team",
        "roles": [
            {"key": "pm", "title": "pm", "client": "claude_code", "account_id": null, "start": "later"},
            {"key": "lead", "title": "lead", "client": "claude_code", "account_id": null, "start": "later"}
        ],
        "writes": [], "problems": []
    }))
    .unwrap()
}

fn seeded_args(key: &str) -> CreateArgs {
    serde_json::from_value(team(key)).unwrap()
}

fn seed_creation(
    store: &mut Store,
    root: &Path,
    id: &str,
    key: &str,
    state: CreationState,
    entered: &[&str],
) {
    let target = root.join(key).to_string_lossy().into_owned();
    let mut steps = Journal::default();
    for substep in entered {
        steps
            .substeps
            .insert((*substep).to_owned(), Substep::Entered);
    }
    let record = CreationRecord {
        id: id.to_owned(),
        op_id: id.to_owned(),
        key: key.to_owned(),
        name: "Seeded".to_owned(),
        kind: CreationKind::New,
        path: target.clone(),
        canonical_path: target,
        agent_mode: AdapterAgentMode::Team,
        plan: seeded_plan(key, root),
        plan_hash: "0".repeat(64),
        args: (state != CreationState::Cancelled).then(|| seeded_args(key)),
        steps,
        project_id: None,
        state,
        failure: None,
        left_paths: Vec::new(),
        created_at: 1,
        updated_at: 1,
        dismissed_at: None,
    };
    store.apply(&[Change::PutCreation(&record)]).unwrap();
}

fn seed_all(root: &Path, store: &mut Store) {
    seed_creation(
        store,
        root,
        FAILED_ID,
        "ours",
        CreationState::Failed,
        &["root", "dir", "init", "commit"],
    );
    seed_creation(
        store,
        root,
        BUSY_ID,
        "busy",
        CreationState::Running,
        &["dir"],
    );
    seed_creation(
        store,
        root,
        CANCELLED_ID,
        "cancelled",
        CreationState::Cancelled,
        &["dir", "init", "commit"],
    );
}

/// A repository whose only commit is the first commit of creation `id`.
fn leftover(path: &Path, id: &str) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-b", "main"]);
    git(
        path,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "Initial commit",
            "-m",
            &format!("ADE-Create: {id}"),
        ],
    );
}

#[test]
fn a_continue_recognises_its_own_leftovers_and_a_new_creation_never_takes_them() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_all) else {
        return;
    };
    let ours = core.projects.join("ours");
    leftover(&ours, FAILED_ID);
    let response = core.plan_continue(FAILED_ID);
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert!(problems(plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "own_leftover");
    assert_eq!(plan["creation_id"], FAILED_ID);
    assert_eq!(state_of(plan, "dir"), "done");
    assert_eq!(state_of(plan, "git_init"), "done");
    assert_eq!(state_of(plan, "commit"), "done");
    assert_eq!(state_of(plan, "register"), "pending");
    // The commit message shows the real creation id once the creation exists.
    assert_eq!(
        plan["writes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|write| write["what"] == "commit")
            .unwrap()["message"],
        format!("Initial commit\n\nADE-Create: {FAILED_ID}")
    );
    let hash = response["result"]["plan_hash"].as_str().unwrap().to_owned();
    assert_eq!(hash, plan_hash(plan));

    // The same folder is a plain foreign repository for a creation of its own.
    let (fresh, _) = core.plan(team("ours"));
    assert_eq!(
        codes(&fresh),
        ["folder_not_empty", "creation_in_progress"],
        "{fresh}"
    );
    assert_eq!(
        problem(&fresh, "creation_in_progress")["details"]["creation_id"],
        FAILED_ID
    );

    // A file the owner added is not ADE's: the continue is refused as any occupied folder is.
    fs::write(ours.join("notes.txt"), "mine").unwrap();
    let response = core.plan_continue(FAILED_ID);
    assert_eq!(
        problem(&response["result"]["plan"], "folder_not_empty")["details"]["path"],
        json!(ours)
    );
    fs::remove_file(ours.join("notes.txt")).unwrap();

    // Another commit than its own is not this creation's repository either.
    git(&ours, &["commit", "--allow-empty", "-m", "more"]);
    let response = core.plan_continue(FAILED_ID);
    assert!(codes(&response["result"]["plan"]).contains(&"folder_not_empty"));
    fs::remove_dir_all(&ours).unwrap();

    // A `.git` that Git or the machine left broken in an otherwise empty folder is ADE's own, and
    // `init` runs again; an empty folder is taken as it is.
    fs::create_dir_all(ours.join(".git")).unwrap();
    let response = core.plan_continue(FAILED_ID);
    let plan = &response["result"]["plan"];
    assert!(problems(plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "own_leftover");
    assert_eq!(state_of(plan, "dir"), "done");
    assert_eq!(state_of(plan, "git_init"), "pending");
    fs::remove_dir_all(&ours).unwrap();
    let response = core.plan_continue(FAILED_ID);
    assert_eq!(response["result"]["plan"]["found"], "none");
    assert!(problems(&response["result"]["plan"]).is_empty());

    // An unborn `main` after a whole `init`: the commit is still to make.
    fs::create_dir_all(&ours).unwrap();
    git(&ours, &["init", "-b", "main"]);
    let response = core.plan_continue(FAILED_ID);
    let plan = &response["result"]["plan"];
    assert_eq!(plan["found"], "own_leftover", "{plan}");
    assert_eq!(state_of(plan, "git_init"), "done");
    assert_eq!(state_of(plan, "commit"), "pending");
}

#[test]
fn another_creations_key_and_a_finished_or_unknown_creation_are_refused() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_all) else {
        return;
    };
    // A running creation holds its key and its target.
    let (plan, _) = core.plan(team("busy"));
    assert_eq!(
        problem(&plan, "creation_in_progress")["details"]["creation_id"],
        BUSY_ID
    );
    // A cancelled creation holds nothing, and a continue of it is refused.
    let (plan, _) = core.plan(team("cancelled"));
    assert!(!codes(&plan).contains(&"creation_in_progress"), "{plan}");
    let response = core.plan_continue(CANCELLED_ID);
    assert_eq!(
        response["error"]["code"], "creation_cancelled",
        "{response}"
    );
    let response = core.plan_continue(BUSY_ID);
    assert_eq!(response["error"]["code"], "creation_running", "{response}");

    // Creations show in project.list and not for a connection without the feature.
    let list = core.call("project.list", json!({}), None);
    let ids: Vec<_> = list["result"]["creations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|creation| creation["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [FAILED_ID, BUSY_ID, CANCELLED_ID].map(str::to_owned));
    let failed = &list["result"]["creations"][0];
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["steps"].as_array().unwrap().len(), 5);
    // The steps that come with the next card answer `unsupported` for now.
    let cancel = core.mutate("project.create_cancel", json!({"creation_id": FAILED_ID}));
    assert_eq!(cancel["error"]["code"], "unsupported", "{cancel}");
    let dismissed = core.call(
        "project.creation_dismiss",
        json!({"creation_id": FAILED_ID}),
        None,
    );
    assert_eq!(dismissed["error"]["code"], "unsupported", "{dismissed}");
}

#[test]
fn a_cancelled_creations_folder_is_an_ordinary_occupied_folder() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_all) else {
        return;
    };
    // The creation stopped before it registered the repository: nobody owns it, so it is foreign.
    let before = core.projects.join("cancelled");
    leftover(&before, CANCELLED_ID);
    let (plan, _) = core.plan(team("cancelled"));
    assert_eq!(codes(&plan), ["folder_not_empty"], "{plan}");
    // It registered the repository and the cancel removed the registration: open the project.
    let registered = core.register(&before, "cancelled");
    let removed = core.mutate("project.remove", json!({"project_id": registered["id"]}));
    assert_eq!(removed["ok"], true, "{removed}");
    let (plan, _) = core.plan(team("cancelled"));
    let found = problem(&plan, "registered_before");
    assert_eq!(found["details"]["project_id"], registered["id"], "{plan}");
    assert_eq!(found["details"]["outcome"], "restore");
}

#[test]
fn a_missing_projects_root_is_created_by_the_plan_and_needs_its_parent() {
    let Some(mut core) = PlanCore::start_with(Root::Default, |_, _| {}) else {
        return;
    };
    assert!(!core.projects.exists());
    let (plan, _) = core.plan(single("first", json!({"kind": "new"})));
    assert!(problems(&plan).is_empty(), "{plan}");
    assert_eq!(plan["root_missing"], true);
    assert_eq!(plan["found"], "none");
    assert_eq!(
        kinds(&plan),
        ["root", "dir", "git_init", "commit", "register", "role"]
    );
    assert_eq!(plan["writes"][0]["path"], json!(core.projects));
    assert!(!core.projects.exists(), "the plan must not create it");
    drop(core);

    // Nothing above the root is created: a root whose parent is missing is a problem.
    let Some(mut core) = PlanCore::start_with(Root::NoParent, |_, _| {}) else {
        return;
    };
    let (plan, _) = core.plan(single("first", json!({"kind": "new"})));
    assert_eq!(plan["root_missing"], true);
    assert_eq!(
        problem(&plan, "path_not_found")["details"]["path"],
        json!(core.projects.parent().unwrap())
    );
}

#[test]
fn a_start_that_cannot_be_made_is_a_problem_of_the_plan() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let mut args = single("shop", json!({"kind": "new"}));
    args["roles"][0]["start"] = json!("now");
    let (plan, _) = core.plan(args.clone());
    let none = problem(&plan, "no_account");
    assert_eq!(none["pointer"], "/roles/0/account_id");
    assert_eq!(none["details"]["client"], "claude_code");

    // An account whose home folder is gone is unusable, and the plan shows which one.
    let created = core.mutate(
        "account.create",
        json!({"client": "qwen_code", "label": "Fixture", "kind": "subscription"}),
    );
    assert_eq!(created["ok"], true, "{created}");
    let account = &created["result"]["account"];
    let home = PathBuf::from(account["home"]["canonical_path"].as_str().unwrap());
    args["roles"][0]["client"] = json!("qwen_code");
    args["roles"][0]["account_id"] = account["id"].clone();
    // The home exists, the client is not installed on the machine that runs this test.
    let (plan, _) = core.plan(args.clone());
    assert_eq!(
        problem(&plan, "client_not_installed")["details"]["client"],
        "qwen_code",
        "{plan}"
    );
    fs::remove_dir_all(&home).unwrap();
    let (plan, _) = core.plan(args.clone());
    let unusable = problem(&plan, "account_unusable");
    assert_eq!(unusable["details"]["account_id"], account["id"], "{plan}");
    assert_eq!(unusable["details"]["reason"], "home_missing");
    // A role that waits keeps the account it was given and resolves nothing.
    args["roles"][0]["start"] = json!("later");
    let (plan, _) = core.plan(args);
    assert!(problems(&plan).is_empty(), "{plan}");
    assert_eq!(plan["roles"][0]["account_id"], account["id"]);
}

#[test]
fn removing_a_role_that_never_started_removes_it_with_its_account_row() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    let path = core.projects.join("waiting");
    repository(&path);
    let project = core.register(&path, "waiting");
    let account = core.mutate(
        "account.create",
        json!({"client": "claude_code", "label": "Fixture", "kind": "subscription"}),
    );
    assert_eq!(account["ok"], true, "{account}");
    let account_id = account["result"]["account"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (role_id, other_id) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
    let database = core.platform.paths.dirs().state.join("ade.sqlite3");
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        for (id, key, prompt, standing) in [
            (
                &role_id,
                "design",
                Some("Draw the screens"),
                Some(r#"{"area":"design","reason":"account"}"#),
            ),
            (&other_id, "lead", None, None),
        ] {
            connection
                .execute(
                    "INSERT INTO roles (id, project_id, key, title, client, state, created_at,
                      updated_at, first_prompt, standing)
                     VALUES (?1, ?2, ?3, ?3, 'claude_code', 'never_started', 1, 1, ?4, ?5)",
                    rusqlite::params![id, project["id"].as_str().unwrap(), key, prompt, standing],
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO role_accounts VALUES (?1, 'claude_code', ?2)",
                rusqlite::params![role_id, account_id],
            )
            .unwrap();
    }
    let listed = core.call(
        "role.list",
        json!({"project_id": project["id"], "include_removed": false}),
        None,
    );
    assert_eq!(listed["ok"], true, "{listed}");
    let roles = listed["result"]["roles"].as_array().unwrap();
    let design = roles.iter().find(|role| role["key"] == "design").unwrap();
    assert_eq!(design["state"], "never_started");
    assert_eq!(
        design["standing"],
        json!({"area": "design", "reason": "account"})
    );
    assert_eq!(design["first_prompt_set"], true);
    // The prompt itself never leaves the core.
    assert!(!listed.to_string().contains("Draw the screens"));
    let lead = roles.iter().find(|role| role["key"] == "lead").unwrap();
    assert!(lead.get("first_prompt_set").is_none() && lead.get("standing").is_none());

    let removed = core.mutate("role.remove", json!({"role_id": role_id}));
    assert_eq!(removed["ok"], true, "{removed}");
    assert_eq!(removed["result"]["role_id"], role_id.as_str());
    let listed = core.call(
        "role.list",
        json!({"project_id": project["id"], "include_removed": false}),
        None,
    );
    let keys: Vec<_> = listed["result"]["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["key"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(keys, ["lead"]);
    let connection = rusqlite::Connection::open(&database).unwrap();
    let (removed_at, prompt): (Option<i64>, Option<String>) = connection
        .query_row(
            "SELECT removed_at, first_prompt FROM roles WHERE id = ?1",
            [&role_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(removed_at.is_some());
    assert_eq!(prompt, None);
    let rows: i64 = connection
        .query_row(
            "SELECT count(*) FROM role_accounts WHERE role_id = ?1",
            [&role_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    // A role that is gone cannot be removed again.
    let again = core.mutate("role.remove", json!({"role_id": role_id}));
    assert_eq!(again["ok"], false, "{again}");
}
