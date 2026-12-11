//! Project memory through the ordinary role launch (homes.md 4.2, 4.3, 2.5), with fake clients: the
//! role planner reads the project's switch and the record of its memory and attaches the
//! `ade-memory` entry, and the fake client starts that entry as a real client would. The owner's own
//! Basic Memory is never started or read; `basic-memory` is a fake program.

use std::{collections::BTreeMap, sync::Mutex};

use ade_memory::{
    bundled::{self, BUNDLED_VERSION, Marker, create_workspace, lock_sha256},
    launcher::{Spawn, install_launcher},
    project::{ProjectRecord, Switch, save_catalogue_default, save_record, save_switch},
};

use super::*;

#[path = "../../../../ade-memory/tests/support/mod.rs"]
mod support;

const CORE: &str = env!("CARGO_BIN_EXE_ade-core");
const SESSION: &str = "write idea hello world\nread idea\nsearch hello\nread missing\n";
const OUT: &str = "ok\nhello world\nidea\nnotfound\n";

/// What the fake client was started with.
struct Started {
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

type Starts = Arc<Mutex<Vec<Started>>>;

fn record(process: &ade_platform::fake::ProcCtx, args: Vec<String>, starts: &Starts) {
    let env = process
        .environment()
        .iter()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    starts.lock().unwrap().push(Started { args, env });
}

/// A Claude fixture whose `claude` records each role launch.
fn claude() -> (Fixture, Starts) {
    let fixture = Fixture::new(FakeContainment::Cgroup);
    let starts = Starts::default();
    let shared = starts.clone();
    let status_home = fixture.account_home.clone();
    fixture.machine.register_program(
        fixture.bin.join("claude"),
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
            record(&process, args, &shared);
            process.write_out(b"ADE role fixture\n").unwrap();
            let _ = process.sleep(Duration::from_secs(60));
        }),
    );
    (fixture, starts)
}

/// A Qwen fixture whose `qwen` records each role launch.
fn qwen() -> (Fixture, Starts) {
    let fixture = Fixture::new(FakeContainment::Cgroup);
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(fixture.bin.join("qwen"), "").unwrap();
    let starts = Starts::default();
    let shared = starts.clone();
    fixture.machine.register_program(
        fixture.bin.join("qwen"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"0.29.9\n").unwrap();
                return;
            }
            record(&process, args, &shared);
            process.write_out(b"ADE role fixture\n").unwrap();
            let _ = process.sleep(Duration::from_secs(60));
        }),
    );
    (fixture, starts)
}

fn poll<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let bound = Instant::now() + BOUND;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < bound, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn data_of(fixture: &Fixture) -> PathBuf {
    fixture.core.client.paths.dirs().data.clone()
}

/// The runtime of option B, with the fake `basic-memory` as its program.
fn install_runtime(data: &Path) {
    support::write_script(&bundled::runtime_program(data), support::FAKE_BM);
    let marker = Marker {
        version: BUNDLED_VERSION.to_owned(),
        lock_sha256: lock_sha256(),
    };
    fs::write(
        bundled::runtime_root(data).join("provisioned.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
}

/// Option B set up for the fixture's project, with `switch` as its project switch. Returns the
/// workspace folder.
fn set_up_bundled(fixture: &Fixture, switch: Switch) -> PathBuf {
    let data = data_of(fixture);
    install_runtime(&data);
    let workspace = create_workspace(&data.join("memory").join(&fixture.project), None).unwrap();
    save_record(
        &data,
        &fixture.project,
        &ProjectRecord::Bundled {
            workspace: fixture.project.clone(),
            model_network: Default::default(),
        },
    )
    .unwrap();
    save_switch(&data, &fixture.project, switch).unwrap();
    workspace.dir
}

fn generation_dir(fixture: &Fixture, started: &Value) -> PathBuf {
    fixture
        .state
        .join("agents")
        .join(started["terminal"]["id"].as_str().unwrap())
        .join(started["terminal"]["generation"].to_string())
}

/// What a client does with a server entry: start its `command` with the entry's `env` over the
/// launch's environment, send `input`, close stdin and return stdout.
fn run_entry(entry: &Value, input: &str) -> String {
    let machine = support::Machine::new(None);
    let mut env = machine.env();
    for (name, value) in entry["env"].as_object().unwrap() {
        env.insert(name.into(), value.as_str().unwrap().into());
    }
    let spawn = Spawn {
        program: PathBuf::from(entry["command"].as_str().unwrap()),
        args: Vec::new(),
        env,
    };
    support::talk(&spawn, input)
}

/// A role of the fixture's project under its own key, so several can run side by side.
fn start_role(fixture: &mut Fixture, key: &str) -> Value {
    let mut args = fixture.start_args();
    args["role"]["key"] = json!(key);
    ok(fixture.write("agent.start", args))
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|at| args.get(at + 1))
        .cloned()
}

fn hash(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}

#[test]
fn a_claude_role_of_a_project_with_memory_on_gets_the_entry_and_the_entry_works() {
    if !support::posix() {
        return;
    }
    let (mut fixture, starts) = claude();
    fixture.account();
    let workspace = set_up_bundled(&fixture, Switch::On);
    let started = start_role(&mut fixture, "r1");
    let args = poll("the role's launch", || {
        starts.lock().unwrap().first().map(|s| s.args.clone())
    });
    let dir = generation_dir(&fixture, &started);
    let config_path = dir.join("claude-mcp.json");
    assert_eq!(
        flag_value(&args, "--mcp-config").as_deref(),
        Some(config_path.to_str().unwrap())
    );
    let config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    let entry = &config["mcpServers"]["ade-memory"];
    let data = data_of(&fixture);
    assert_eq!(
        entry["command"],
        data.join("bin").join("ade-memory").to_str().unwrap()
    );
    assert_eq!(entry["env"]["ADE_MEMORY_DIR"], workspace.to_str().unwrap());
    // The planner made the launcher link; point it at the real core binary, as a packaged ADE has
    // it, and run the entry the way the client does.
    install_launcher(&data, Path::new(CORE)).unwrap();
    assert_eq!(run_entry(entry, SESSION), OUT);
    assert!(workspace.join("notes").join("idea.md").is_file());
}

#[test]
fn memory_off_or_not_set_up_attaches_nothing() {
    if !support::posix() {
        return;
    }
    let (mut fixture, starts) = claude();
    fixture.account();
    let data = data_of(&fixture);
    // Never set up: nothing, whatever the switch says.
    save_switch(&data, &fixture.project, Switch::On).unwrap();
    let first = start_role(&mut fixture, "r2");
    poll("a launch", || starts.lock().unwrap().first().map(|_| ()));
    assert!(
        !starts.lock().unwrap()[0]
            .args
            .contains(&"--mcp-config".to_owned())
    );
    assert!(
        !generation_dir(&fixture, &first)
            .join("claude-mcp.json")
            .exists()
    );

    // Set up, switched off: nothing.
    set_up_bundled(&fixture, Switch::Off);
    let second = start_role(&mut fixture, "r3");
    poll("a second launch", || {
        (starts.lock().unwrap().len() > 1).then_some(())
    });
    assert!(
        !starts.lock().unwrap()[1]
            .args
            .contains(&"--mcp-config".to_owned())
    );
    assert!(
        !generation_dir(&fixture, &second)
            .join("claude-mcp.json")
            .exists()
    );

    // «Как в каталоге»: off while the catalogue's default is off, on once it is on.
    save_switch(&data, &fixture.project, Switch::AsCatalogue).unwrap();
    let third = start_role(&mut fixture, "r4");
    poll("a third launch", || {
        (starts.lock().unwrap().len() > 2).then_some(())
    });
    assert!(
        !generation_dir(&fixture, &third)
            .join("claude-mcp.json")
            .exists()
    );
    save_catalogue_default(&data, true).unwrap();
    let fourth = start_role(&mut fixture, "r5");
    poll("a fourth launch", || {
        (starts.lock().unwrap().len() > 3).then_some(())
    });
    assert!(
        generation_dir(&fixture, &fourth)
            .join("claude-mcp.json")
            .is_file()
    );
    assert!(
        starts.lock().unwrap()[3]
            .args
            .contains(&"--mcp-config".to_owned())
    );
}

#[test]
fn an_owner_basic_memory_entry_stays_and_his_ade_memory_name_wins() {
    if !support::posix() {
        return;
    }
    let (mut fixture, starts) = claude();
    fixture.account();
    set_up_bundled(&fixture, Switch::On);
    // His home has a `basic-memory` server of his own: it does not collide, stays exactly as it is,
    // and the launch still gets ADE's entry.
    let owner_file = fixture.account_home.join(".claude.json");
    fs::write(
        &owner_file,
        r#"{"history": [1, 2], "mcpServers": {"basic-memory": {"command": "his-bm", "args": ["mcp"]}}}"#,
    )
    .unwrap();
    let before = hash(&owner_file);
    let started = start_role(&mut fixture, "r6");
    poll("the launch", || starts.lock().unwrap().first().map(|_| ()));
    let dir = generation_dir(&fixture, &started);
    assert!(
        starts.lock().unwrap()[0]
            .args
            .contains(&"--mcp-config".to_owned())
    );
    let config: Value =
        serde_json::from_slice(&fs::read(dir.join("claude-mcp.json")).unwrap()).unwrap();
    assert_eq!(config["mcpServers"].as_object().unwrap().len(), 1);
    assert!(config["mcpServers"]["ade-memory"].is_object());
    assert_eq!(hash(&owner_file), before, "his file was not touched");

    // A server of his named `ade-memory` wins: ADE leaves its entry out.
    fs::write(
        &owner_file,
        r#"{"mcpServers": {"ade-memory": {"command": "his-own"}}}"#,
    )
    .unwrap();
    let again = start_role(&mut fixture, "r7");
    poll("the second launch", || {
        (starts.lock().unwrap().len() > 1).then_some(())
    });
    assert!(
        !starts.lock().unwrap()[1]
            .args
            .contains(&"--mcp-config".to_owned())
    );
    assert!(
        !generation_dir(&fixture, &again)
            .join("claude-mcp.json")
            .exists()
    );
}

/// A Qwen account ADE made, with its home.
fn qwen_account(fixture: &mut Fixture) -> (Value, PathBuf) {
    let account = ok(fixture.write(
        "account.create",
        json!({"client":"qwen_code","label":"Qwen","kind":"subscription","overage":"none"}),
    ))["account"]
        .clone();
    let home = PathBuf::from(account["home"]["canonical_path"].as_str().unwrap());
    (account["id"].clone(), home)
}

fn start_qwen(fixture: &mut Fixture, account: &Value, key: &str) -> Value {
    let mut args = fixture.start_args();
    args["role"]["key"] = json!(key);
    args["client"] = json!("qwen_code");
    args["account_id"] = account.clone();
    ok(fixture.write("agent.start", args))
}

#[test]
fn a_qwen_role_gets_the_entry_with_hooks_on_beside_an_owner_server() {
    if !support::posix() {
        return;
    }
    let (mut fixture, starts) = qwen();
    let (account, home) = qwen_account(&mut fixture);
    let workspace = set_up_bundled(&fixture, Switch::On);
    let settings = home.join("settings.json");
    fs::write(
        &settings,
        r#"{"mcpServers": {"basic-memory": {"command": "his-bm"}}}"#,
    )
    .unwrap();
    let before = hash(&settings);
    let started = start_qwen(&mut fixture, &account, "q1");
    let launch_env = poll("the launch", || {
        starts.lock().unwrap().first().map(|s| s.env.clone())
    });
    let defaults_path = generation_dir(&fixture, &started).join("qwen-defaults.json");
    assert_eq!(
        launch_env["QWEN_CODE_SYSTEM_DEFAULTS_PATH"],
        defaults_path.to_str().unwrap()
    );
    let defaults: Value = serde_json::from_slice(&fs::read(&defaults_path).unwrap()).unwrap();
    assert!(defaults["hooks"].is_object(), "the hooks are there too");
    let entry = &defaults["mcpServers"]["ade-memory"];
    assert_eq!(entry["env"]["ADE_MEMORY_DIR"], workspace.to_str().unwrap());
    assert!(
        defaults["mcpServers"].get("basic-memory").is_none(),
        "his server is in his file"
    );
    assert_eq!(hash(&settings), before);
    install_launcher(&data_of(&fixture), Path::new(CORE)).unwrap();
    assert_eq!(run_entry(entry, SESSION), OUT);
}

#[test]
fn a_qwen_role_with_hooks_off_still_gets_a_defaults_file_with_the_entry_only() {
    if !support::posix() {
        return;
    }
    let (mut fixture, starts) = qwen();
    let (account, home) = qwen_account(&mut fixture);
    let workspace = set_up_bundled(&fixture, Switch::On);
    // The owner turned the hooks off: ADE adds none, and memory has its own switch.
    fs::write(home.join("settings.json"), r#"{"disableAllHooks": true}"#).unwrap();
    let started = start_qwen(&mut fixture, &account, "q2");
    let launch_env = poll("the launch", || {
        starts.lock().unwrap().first().map(|s| s.env.clone())
    });
    let defaults_path = generation_dir(&fixture, &started).join("qwen-defaults.json");
    assert_eq!(
        launch_env["QWEN_CODE_SYSTEM_DEFAULTS_PATH"],
        defaults_path.to_str().unwrap()
    );
    let defaults: Value = serde_json::from_slice(&fs::read(&defaults_path).unwrap()).unwrap();
    assert_eq!(
        defaults.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["mcpServers"],
        "the memory entry and nothing else"
    );
    let entry = &defaults["mcpServers"]["ade-memory"];
    assert_eq!(entry["env"]["ADE_MEMORY_DIR"], workspace.to_str().unwrap());
    install_launcher(&data_of(&fixture), Path::new(CORE)).unwrap();
    assert_eq!(run_entry(entry, SESSION), OUT);

    // Memory off with hooks off: no file, no variable.
    save_switch(&data_of(&fixture), &fixture.project, Switch::Off).unwrap();
    let off = start_qwen(&mut fixture, &account, "q3");
    poll("the second launch", || {
        (starts.lock().unwrap().len() > 1).then_some(())
    });
    assert!(
        !starts.lock().unwrap()[1]
            .env
            .contains_key("QWEN_CODE_SYSTEM_DEFAULTS_PATH")
    );
    assert!(
        !generation_dir(&fixture, &off)
            .join("qwen-defaults.json")
            .exists()
    );
}
