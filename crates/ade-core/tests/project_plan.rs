//! `project.plan` and the stored pieces of a new local project (ADE-102, projects.md 2.1, 4 and
//! 7.2), driven over the socket of the built core against fixture folders.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_core::{
    store::{Change, CreationRecord, Journal, ProjectRecord, Store, Substep},
    wire::{
        agents::AdapterAgentMode,
        projects::{
            CreateArgs, CreatePlan, CreationFailure, CreationKind, CreationState, ProjectOrigin,
            ProjectState,
        },
    },
};
use ade_platform::{IpcStream, Platform, PlatformConfig};
use boon::{Compiler, SchemaIndex, Schemas as CompiledSchemas, SchemeUrlLoader};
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

const SCHEMA_ROOT: &str = "https://ade.invalid/core-ipc/v1/";

/// The schemas of `contracts/core-ipc`: every reply of the built core to a creation operation is
/// valid against the schema the examples are (core-ipc 2.9), not only the codes it carries.
struct Replies {
    compiler: Compiler,
    compiled: CompiledSchemas,
}

impl Replies {
    fn new() -> Self {
        let mut compiler = Compiler::new();
        compiler.use_loader(Box::new(SchemeUrlLoader::new()));
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/core-ipc");
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            if name.ends_with(".schema.json") {
                let schema: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                compiler
                    .add_resource(&format!("{SCHEMA_ROOT}{name}"), schema)
                    .unwrap();
            }
        }
        Self {
            compiler,
            compiled: CompiledSchemas::new(),
        }
    }

    fn schema(&mut self, reference: &str) -> SchemaIndex {
        self.compiler
            .compile(&format!("{SCHEMA_ROOT}{reference}"), &mut self.compiled)
            .unwrap_or_else(|error| panic!("{reference}: {error}"))
    }

    /// Check a reply of `op` that has a response schema; others are not checked here.
    fn check(&mut self, op: &str, response: &Value) {
        let creation = matches!(
            op,
            "project.plan"
                | "project.create"
                | "project.create_choose_account"
                | "project.create_cancel"
                | "project.creation_dismiss"
        );
        let reference = if response["ok"] == false {
            creation.then_some("envelope.schema.json#/$defs/error_response_v1")
        } else {
            match op {
                "project.plan" => Some("projects.schema.json#/$defs/plan_response"),
                "project.list" => Some("projects.schema.json#/$defs/list_response"),
                _ => None,
            }
        };
        if let Some(reference) = reference {
            let schema = self.schema(reference);
            self.compiled
                .validate(response, schema)
                .unwrap_or_else(|error| {
                    panic!("{op} reply breaks {reference}: {error:#}\n{response}")
                });
        }
    }
}

struct PlanCore {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
    child: Child,
    platform: Platform,
    projects: PathBuf,
    home: PathBuf,
    replies: Replies,
    _scratch: TempDir,
}

impl PlanCore {
    fn start() -> Option<Self> {
        Self::start_with(Root::Existing, |_, _, _| {})
    }

    fn start_with(root: Root, seed: impl FnOnce(&Path, &mut Store, &Platform)) -> Option<Self> {
        Self::start_full(root, true, seed)
    }

    /// A core whose login shell finds no Git: the profile files of the scratch home empty the PATH.
    fn start_without_git(seed: impl FnOnce(&Path, &mut Store, &Platform)) -> Option<Self> {
        Self::start_full(Root::Existing, false, seed)
    }

    fn start_full(
        root: Root,
        git: bool,
        seed: impl FnOnce(&Path, &mut Store, &Platform),
    ) -> Option<Self> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the project planning fixture needs native Git and sockets qualified on this host",
            );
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
            seed(&projects, &mut store, &platform);
        }
        if !git {
            for name in [".bash_profile", ".profile", ".zprofile"] {
                fs::write(home.join(name), "export PATH=/nonexistent\n").unwrap();
            }
            let fish = home.join(".config/fish");
            fs::create_dir_all(&fish).unwrap();
            fs::write(fish.join("config.fish"), "set -gx PATH /nonexistent\n").unwrap();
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
            replies: Replies::new(),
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
        self.replies.check(op, &response);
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
    // A role key that is no slug stays in the draft and in its problem; no write names it.
    let mut args = team("shop");
    args["roles"] = json!([
        role("pm", "claude_code", "later"),
        role("Lead ", "claude_code", "later")
    ]);
    let (plan, _) = core.plan(args);
    assert_eq!(plan["roles"][1]["key"], "Lead ", "{plan}");
    assert_eq!(
        problem(&plan, "invalid_argument")["pointer"],
        "/roles/1/key",
        "{plan}"
    );
    let write_keys: Vec<_> = plan["writes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|write| write["key"].as_str())
        .collect();
    assert_eq!(write_keys, ["pm"], "{plan}");
    // A path the platform cannot use is an error, not a problem.
    let relative = core.call(
        "project.plan",
        json!({"args": single("shop", json!({"kind": "folder", "path": "relative/dir"}))}),
        None,
    );
    // The plan shows an absolute canonical path, so a relative one is no argument to plan.
    assert_eq!(relative["ok"], false, "{relative}");
    assert_eq!(relative["error"]["code"], "invalid_argument");
    assert_eq!(relative["error"]["details"]["pointer"], "/code/path");
    assert_eq!(relative["error"]["details"]["reason"], "not_absolute");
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
    ade_platform::fixture_fs::link_directory(&existing, &target).unwrap();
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
        // A failed creation says what failed (the schema of a creation requires it).
        failure: (state == CreationState::Failed).then(|| {
            serde_json::from_value::<CreationFailure>(failure("repository", json!({}))).unwrap()
        }),
        left_paths: Vec::new(),
        created_at: 1,
        updated_at: 1,
        dismissed_at: None,
    };
    store.apply(&[Change::PutCreation(&record)]).unwrap();
}

fn seed_all(root: &Path, store: &mut Store, _: &Platform) {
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
    // `creation_cancelled` is the answer of a mutation that stopped at a cancel; a read gets an
    // argument error.
    let response = core.plan_continue(CANCELLED_ID);
    assert_eq!(response["error"]["code"], "invalid_argument", "{response}");
    assert_eq!(response["error"]["details"]["pointer"], "/continue");
    assert_eq!(response["error"]["details"]["reason"], "creation_cancelled");
    let response = core.plan_continue(BUSY_ID);
    assert_eq!(response["error"]["code"], "creation_running", "{response}");
    assert_eq!(response["error"]["retryable"], true, "{response}");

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
    // The steps of S5a-1b are real now: the seeded failed creation is cancelled, and a cancelled
    // one can be dismissed.
    let cancel = core.mutate("project.create_cancel", json!({"creation_id": FAILED_ID}));
    assert_eq!(
        cancel["result"]["creation"]["state"], "cancelled",
        "{cancel}"
    );
    let dismissed = core.call(
        "project.creation_dismiss",
        json!({"creation_id": FAILED_ID}),
        None,
    );
    assert_eq!(dismissed["ok"], true, "{dismissed}");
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
    let Some(mut core) = PlanCore::start_with(Root::Default, |_, _, _| {}) else {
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
    let Some(mut core) = PlanCore::start_with(Root::NoParent, |_, _, _| {}) else {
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
                "INSERT INTO role_accounts (role_id, client, account_id) VALUES (?1, 'claude_code', ?2)",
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

const REG_NEW_ID: &str = "01a254c3-1000-7011-8011-5eed00000c11";
const REG_FOLDER_ID: &str = "01a254c3-1000-7012-8012-5eed00000c12";
const REFUSED_ID: &str = "01a254c3-1000-7013-8013-5eed00000c13";
const LOST_ID: &str = "01a254c3-1000-7014-8014-5eed00000c14";
const ANCESTRY_ID: &str = "01a254c3-1000-7015-8015-5eed00000c15";
const SURVIVORS_ID: &str = "01a254c3-1000-7016-8016-5eed00000c16";
const NO_GIT_ID: &str = "01a254c3-1000-7017-8017-5eed00000c17";
const REFUSED_CHILD: &str = "01a254c3-1000-7021-8021-5eed00000d21";
const LOST_CHILD: &str = "01a254c3-1000-7022-8022-5eed00000d22";

fn project_id(n: u8) -> String {
    format!("01a254bc-f780-7001-8001-5eed000000{n:02}")
}

/// A live project the way `project.register` stores it, for a repository that exists.
fn put_project(store: &mut Store, platform: &Platform, id: &str, key: &str, dir: &Path) {
    let common = dir.join(".git");
    let record = ProjectRecord {
        id: id.to_owned(),
        key: key.to_owned(),
        name: key.to_owned(),
        path: dir.to_string_lossy().into_owned(),
        canonical_path: platform.paths.canonicalize(dir).unwrap(),
        file_id: platform.paths.file_id(dir).unwrap(),
        common_dir: platform.paths.canonicalize(&common).unwrap(),
        common_dir_file_id: platform.paths.file_id(&common).unwrap(),
        default_branch: Some("main".into()),
        state: ProjectState::Ok,
        origin: ProjectOrigin::Local,
        added_at: 1,
        updated_at: 1,
        removed_at: None,
    };
    store.apply(&[Change::PutProject(&record)]).unwrap();
}

fn journal(
    done: &[&str],
    entered: &[&str],
    commit: Option<&str>,
    children: &[(&str, &str)],
) -> Journal {
    let mut steps = Journal::default();
    for substep in done {
        steps.substeps.insert((*substep).to_owned(), Substep::Done);
    }
    for substep in entered {
        steps
            .substeps
            .insert((*substep).to_owned(), Substep::Entered);
    }
    steps.commit = commit.map(str::to_owned);
    for (substep, child) in children {
        steps
            .children
            .insert((*substep).to_owned(), (*child).to_owned());
    }
    steps
}

struct Seed<'a> {
    id: &'a str,
    key: &'a str,
    kind: CreationKind,
    path: &'a Path,
    steps: Journal,
    project_id: Option<String>,
    args: CreateArgs,
    plan: CreatePlan,
    failure: Option<Value>,
}

fn seed_record(store: &mut Store, seed: Seed<'_>) {
    let target = seed.path.to_string_lossy().into_owned();
    let record = CreationRecord {
        id: seed.id.to_owned(),
        op_id: seed.id.to_owned(),
        key: seed.key.to_owned(),
        name: "Seeded".to_owned(),
        kind: seed.kind,
        path: target.clone(),
        canonical_path: target,
        agent_mode: seed.args.agent_mode,
        plan: seed.plan,
        plan_hash: "0".repeat(64),
        args: Some(seed.args),
        steps: seed.steps,
        project_id: seed.project_id,
        state: CreationState::Failed,
        failure: seed
            .failure
            .map(|failure| serde_json::from_value::<CreationFailure>(failure).unwrap()),
        left_paths: Vec::new(),
        created_at: 1,
        updated_at: 1,
        dismissed_at: None,
    };
    store.apply(&[Change::PutCreation(&record)]).unwrap();
}

/// The failure of a start that was refused before it was admitted, or that was admitted and lost.
fn failure(step: &str, details: Value) -> Value {
    json!({
        "step": step,
        "error": {
            "code": "interrupted", "message": "The core stopped", "retryable": false,
            "admitted": true, "details": details
        },
        "next": ["retry"]
    })
}

fn folder_plan(key: &str, dir: &Path, commit: &str) -> CreatePlan {
    serde_json::from_value(json!({
        "root": {"display": dir.parent().unwrap(), "canonical": dir.parent().unwrap()},
        "target": {"display": dir, "canonical": dir},
        "root_missing": false, "kind": "folder", "found": "repository", "branch": "main",
        "repository": {
            "top_level": dir, "top_level_file_id": "1:1",
            "common_dir": dir.join(".git"), "common_dir_file_id": "1:2", "head": commit
        },
        "key": key, "name": "Seeded", "agent_mode": "single",
        "roles": [{"key": "agent", "title": "agent", "client": "claude_code", "account_id": null, "start": "later"}],
        "writes": [], "problems": []
    }))
    .unwrap()
}

fn args_of(value: Value) -> CreateArgs {
    serde_json::from_value(value).unwrap()
}

/// Creations that registered their project: a new project and a folder.
fn seed_registered(root: &Path, store: &mut Store, platform: &Platform) {
    let dir = root.join("regd");
    leftover(&dir, REG_NEW_ID);
    let commit = head(&dir);
    put_project(store, platform, &project_id(11), "regd", &dir);
    seed_record(
        store,
        Seed {
            id: REG_NEW_ID,
            key: "regd",
            kind: CreationKind::New,
            path: &dir,
            steps: journal(
                &["root", "dir", "init", "commit", "register"],
                &[],
                Some(&commit),
                &[],
            ),
            project_id: Some(project_id(11)),
            args: seeded_args("regd"),
            plan: seeded_plan("regd", root),
            failure: Some(failure("roles", json!({}))),
        },
    );
    let dir = root.join("fold");
    repository(&dir);
    let commit = head(&dir);
    put_project(store, platform, &project_id(12), "fold", &dir);
    seed_record(
        store,
        Seed {
            id: REG_FOLDER_ID,
            key: "fold",
            kind: CreationKind::Folder,
            path: &dir,
            steps: journal(&["register"], &[], None, &[]),
            project_id: Some(project_id(12)),
            args: args_of(single("fold", folder(&dir))),
            plan: folder_plan("fold", &dir, &commit),
            failure: Some(failure("roles", json!({}))),
        },
    );
}

#[test]
fn a_continue_after_its_own_registration_is_no_collision() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_registered) else {
        return;
    };
    // A new project: its key is taken by its own project, which is not a collision.
    let response = core.plan_continue(REG_NEW_ID);
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert!(problems(plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "own_leftover");
    assert_eq!(state_of(plan, "register"), "done");
    assert_eq!(state_of(plan, "commit"), "done");
    // A folder: the stored evidence stands while the registered project is live.
    let response = core.plan_continue(REG_FOLDER_ID);
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert!(problems(plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "repository");
    assert_eq!(state_of(plan, "register"), "done");
    // Any other creation of that key still meets the project.
    let (fresh, _) = core.plan(team("regd"));
    assert_eq!(
        problem(&fresh, "project_key_taken")["details"]["project_id"],
        project_id(11),
        "{fresh}"
    );

    // The registered project is gone: the step is not done, and opening it restores it.
    for (creation, id, kind) in [(REG_NEW_ID, 11, "new"), (REG_FOLDER_ID, 12, "folder")] {
        let removed = core.mutate("project.remove", json!({"project_id": project_id(id)}));
        assert_eq!(removed["ok"], true, "{kind}: {removed}");
        let response = core.plan_continue(creation);
        assert_eq!(response["ok"], true, "{kind}: {response}");
        let plan = &response["result"]["plan"];
        let found = problem(plan, "registered_before");
        assert_eq!(
            found["details"]["project_id"],
            project_id(id),
            "{kind}: {plan}"
        );
        assert_eq!(found["details"]["outcome"], "restore");
        assert_eq!(state_of(plan, "register"), "pending", "{kind}: {plan}");
    }
}

/// Two failed creations of a single agent that starts now, both stopped at the start. The first
/// child was refused before admission; the second was admitted and its generation is lost.
fn seed_starts(root: &Path, store: &mut Store, platform: &Platform) {
    for (n, id, key, child) in [
        (21, REFUSED_ID, "refused", REFUSED_CHILD),
        (22, LOST_ID, "lost", LOST_CHILD),
    ] {
        let dir = root.join(key);
        leftover(&dir, id);
        let commit = head(&dir);
        put_project(store, platform, &project_id(n), key, &dir);
        let mut args = single(key, json!({"kind": "new"}));
        args["roles"][0]["start"] = json!("now");
        seed_record(
            store,
            Seed {
                id,
                key,
                kind: CreationKind::New,
                path: &dir,
                steps: journal(
                    &["root", "dir", "init", "commit", "register", "role:agent"],
                    &["start:agent"],
                    Some(&commit),
                    &[("start:agent", child)],
                ),
                project_id: Some(project_id(n)),
                args: args_of(args),
                plan: seeded_plan(key, root),
                failure: Some(failure("start", json!({}))),
            },
        );
    }
}

#[test]
fn a_start_counts_as_made_only_when_its_child_left_a_generation() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_starts) else {
        return;
    };
    let database = core.platform.paths.dirs().state.join("ade.sqlite3");
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        // The row stands for a generation of a terminal this fixture does not make.
        connection
            .execute_batch("PRAGMA foreign_keys = OFF")
            .unwrap();
        connection
            .execute(
                "INSERT INTO generations (terminal_id, n, op_id, state, boot, unit_kind,
                  cwd_canonical, core_instance, started_at, ended_at, end_reason)
                 VALUES ('t-lost', 1, ?1, 'ended', 'boot', 'unknown', '/x', 'instance', 1, 2,
                  'core_crash')",
                [LOST_CHILD],
            )
            .unwrap();
    }
    let account = Uuid::now_v7().to_string();
    let choose = |core: &mut PlanCore, id: &str| {
        core.call(
            "project.plan",
            json!({"continue": id, "choose": {"key": "agent", "account_id": account}}),
            None,
        )
    };

    // Refused before admission: no generation. The start is still to make, so the plan resolves
    // its account and the owner may choose another one.
    let response = core.plan_continue(REFUSED_ID);
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert_eq!(
        problem(plan, "no_account")["pointer"],
        "/roles/0/account_id",
        "{plan}"
    );
    assert_eq!(state_of(plan, "start"), "pending");
    let response = choose(&mut core, REFUSED_ID);
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(
        response["result"]["plan"]["roles"][0]["account_id"],
        account.as_str()
    );

    // Admitted and lost: the start is never made again and no other account is chosen for it.
    let response = core.plan_continue(LOST_ID);
    assert_eq!(response["ok"], true, "{response}");
    assert!(
        problems(&response["result"]["plan"]).is_empty(),
        "{response}"
    );
    // The write is the same fact as the role's: an admitted start is not a pending launch.
    assert_eq!(state_of(&response["result"]["plan"], "start"), "done");
    let response = choose(&mut core, LOST_ID);
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["error"]["code"], "invalid_argument");
    assert_eq!(response["error"]["details"]["reason"], "no_such_start");
}

const RENAMED_ID: &str = "01a254c3-1000-7018-8018-5eed00000c18";

fn seed_git(root: &Path, store: &mut Store, _: &Platform) {
    // The commit step was entered and Git committed, but nothing was recorded.
    let dir = root.join("renamed");
    leftover(&dir, RENAMED_ID);
    seed_record(
        store,
        Seed {
            id: RENAMED_ID,
            key: "renamed",
            kind: CreationKind::New,
            path: &dir,
            steps: journal(&["root", "dir", "init"], &["commit"], None, &[]),
            project_id: None,
            args: seeded_args("renamed"),
            plan: seeded_plan("renamed", root),
            failure: Some(failure("repository", json!({}))),
        },
    );
    for (id, key, survivors) in [(ANCESTRY_ID, "anc", false), (SURVIVORS_ID, "surv", true)] {
        let dir = root.join(key);
        leftover(&dir, id);
        let commit = head(&dir);
        seed_record(
            store,
            Seed {
                id,
                key,
                kind: CreationKind::New,
                path: &dir,
                steps: journal(&["root", "dir", "init", "commit"], &[], Some(&commit), &[]),
                project_id: None,
                args: seeded_args(key),
                plan: seeded_plan(key, root),
                failure: Some(failure(
                    "register",
                    if survivors {
                        json!({"survivors": "possible"})
                    } else {
                        json!({})
                    },
                )),
            },
        );
    }
}

#[test]
fn a_recorded_commit_must_lead_to_main_and_a_possible_git_process_blocks_recovery() {
    let Some(mut core) = PlanCore::start_with(Root::Existing, seed_git) else {
        return;
    };
    let dir = core.projects.join("anc");
    let response = core.plan_continue(ANCESTRY_ID);
    assert_eq!(
        response["result"]["plan"]["found"], "own_leftover",
        "{response}"
    );
    assert!(problems(&response["result"]["plan"]).is_empty());
    // The owner may commit more: the recorded commit still leads to `main`.
    git(&dir, &["commit", "--allow-empty", "-m", "more"]);
    let response = core.plan_continue(ANCESTRY_ID);
    assert_eq!(
        response["result"]["plan"]["found"], "own_leftover",
        "{response}"
    );
    // `main` moved to a history that does not hold it, though the object is still there.
    git(&dir, &["checkout", "-q", "--orphan", "other"]);
    git(&dir, &["commit", "--allow-empty", "-m", "other"]);
    git(&dir, &["branch", "-M", "other", "main"]);
    let response = core.plan_continue(ANCESTRY_ID);
    let plan = &response["result"]["plan"];
    assert_ne!(plan["found"], "own_leftover", "{plan}");
    assert_eq!(
        problem(plan, "folder_not_empty")["details"]["path"],
        json!(dir)
    );

    // A repository whose branch was renamed is not an unborn `main`, and its commit is not proof.
    let renamed = core.projects.join("renamed");
    let response = core.plan_continue(RENAMED_ID);
    assert_eq!(
        response["result"]["plan"]["found"], "own_leftover",
        "{response}"
    );
    assert_eq!(state_of(&response["result"]["plan"], "commit"), "done");
    git(&renamed, &["branch", "-m", "main", "other"]);
    let response = core.plan_continue(RENAMED_ID);
    let plan = &response["result"]["plan"];
    assert_ne!(plan["found"], "own_leftover", "{plan}");
    assert!(codes(plan).contains(&"folder_not_empty"), "{plan}");

    // A Git process of the creation may still write: the plan names it, looks at nothing in the
    // target and recovers nothing.
    let response = core.plan_continue(SURVIVORS_ID);
    let plan = &response["result"]["plan"];
    let waiting = problem(plan, "creation_in_progress");
    assert_eq!(waiting["details"]["creation_id"], SURVIVORS_ID, "{plan}");
    assert_eq!(waiting["details"]["survivors"], "possible");
    // Nothing at the target was read: not even the leftover its journal would have matched.
    assert_eq!(plan["found"], "none", "{plan}");
    // Once the flag is cleared (the settlement rewrites the failure), a fresh preview proceeds.
    let database = core.platform.paths.dirs().state.join("ade.sqlite3");
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        let changed = connection
            .execute(
                "UPDATE project_creations
                 SET failure = json_remove(failure, '$.error.details.survivors') WHERE id = ?1",
                [SURVIVORS_ID],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }
    let response = core.plan_continue(SURVIVORS_ID);
    let plan = &response["result"]["plan"];
    assert!(problems(plan).is_empty(), "{plan}");
    assert_eq!(plan["found"], "own_leftover");
    assert_eq!(state_of(plan, "git_init"), "done");
}

fn seed_no_git(root: &Path, store: &mut Store, _: &Platform) {
    let dir = root.join("nogit");
    fs::create_dir_all(dir.join(".git")).unwrap();
    seed_record(
        store,
        Seed {
            id: NO_GIT_ID,
            key: "nogit",
            kind: CreationKind::New,
            path: &dir,
            steps: journal(&["root", "dir"], &["init"], None, &[]),
            project_id: None,
            args: seeded_args("nogit"),
            plan: seeded_plan("nogit", root),
            failure: Some(failure("repository", json!({}))),
        },
    );
}

#[test]
fn without_git_the_plan_says_so_and_recovers_nothing() {
    let Some(mut core) = PlanCore::start_without_git(seed_no_git) else {
        return;
    };
    let git_missing = |plan: &Value| {
        assert_eq!(
            problem(plan, "unavailable")["details"]["dependency"],
            "git",
            "{plan}"
        );
    };
    // The identity of the first commit needs Git.
    let (plan, _) = core.plan(team("shop"));
    git_missing(&plan);
    // A folder cannot be read as a repository.
    let existing = core.projects.join("existing");
    repository(&existing);
    let (plan, _) = core.plan(single("existing", folder(&existing)));
    git_missing(&plan);
    // A `.git` that Git cannot be asked about is unknown, not ADE's own broken one.
    let response = core.plan_continue(NO_GIT_ID);
    assert_eq!(response["ok"], true, "{response}");
    let plan = &response["result"]["plan"];
    assert_ne!(plan["found"], "own_leftover", "{plan}");
    assert!(codes(plan).contains(&"folder_not_empty"), "{plan}");
}

#[test]
fn a_plan_reads_gates_as_stored_and_never_refreshes_a_limit() {
    let Some(mut core) = PlanCore::start() else {
        return;
    };
    // Git's empty hooks directory is made when the core starts, not by a preview.
    assert!(core.platform.paths.dirs().data.join("empty").is_dir());
    // A Claude client that reports the account signed in with `claude.ai`, which makes the account
    // eligible for a usage probe, and records every other time it is run.
    let created = core.mutate(
        "account.create",
        json!({"client": "claude_code", "label": "Fixture", "kind": "subscription"}),
    );
    assert_eq!(created["ok"], true, "{created}");
    let id = created["result"]["account"]["id"].clone();
    let home = created["result"]["account"]["home"]["canonical_path"]
        .as_str()
        .unwrap()
        .to_owned();
    let bin = core.home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let marker = bin.join("ran");
    // Only the check that signs the account in may ask it for more than its sign-in.
    let signed = bin.join("signed");
    let client = bin.join("claude");
    ade_platform::fixture_fs::write_script(
        &client,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = auth ]; then\n  : > '{signed}'\n  printf '{{\"configDirectory\":\"%s\",\"authMethod\":\"claude.ai\"}}' '{home}'\n  exit 0\nfi\nif [ ! -e '{signed}' ]; then\nif [ \"$1\" = --version ]; then echo '2.1.341 (Claude Code)'; exit 0; fi\n{question}fi\n: > '{marker}'\nexit 1\n",
            signed = signed.display(),
            question = claude_answers::script(),
            marker = marker.display()
        ),
        0o755,
    )
    .unwrap();
    let chmod = Command::new("chmod")
        .arg("755")
        .arg(&client)
        .status()
        .unwrap();
    assert!(chmod.success());
    let signed = core.call("account.check_sign_in", json!({"account_id": id}), None);
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(
        signed["result"]["account"]["sign_in"]["state"], "signed_in",
        "{signed}"
    );
    assert_eq!(
        signed["result"]["account"]["sign_in"]["method"], "claude.ai",
        "{signed}"
    );
    // A ceiling with no reading of the account's limits: the gate is unknown.
    let updated = core.call(
        "account.update",
        json!({"account_id": id, "limit_ceiling_percent": 90}),
        None,
    );
    assert_eq!(updated["ok"], true, "{updated}");
    let reading = |core: &mut PlanCore| {
        let listed = core.call("account.list", json!({}), None);
        let account = listed["result"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|account| account["id"] == id)
            .unwrap_or_else(|| panic!("{listed}"))
            .clone();
        assert_eq!(account["limit_ceiling_percent"], 90, "{account}");
        account["limits"].clone()
    };
    assert!(reading(&mut core).is_null());
    let mut args = single("shop", json!({"kind": "new"}));
    args["roles"][0]["start"] = json!("now");
    args["roles"][0]["account_id"] = id.clone();
    // Setting the account up may have run the client; only the plan is judged.
    thread::sleep(Duration::from_millis(500));
    let _ = fs::remove_file(&marker);
    let (plan, _) = core.plan(args);
    // The account resolves, its ceiling is unknown and that is no refusal of the plan: the launch
    // reads it. The plan neither ran the client nor stored a reading.
    assert!(problems(&plan).is_empty(), "{plan}");
    assert_eq!(plan["roles"][0]["account_id"], id, "{plan}");
    thread::sleep(Duration::from_millis(500));
    assert!(reading(&mut core).is_null(), "the plan stored a reading");
    assert!(!marker.exists(), "the plan ran the vendor client");
}
