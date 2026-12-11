//! S11-d: the launcher's decisions and the isolation between projects, with a fake `basic-memory`
//! program that serves a line protocol from the notes folder its config names.

mod support;

use std::{collections::BTreeMap, fs, path::Path};

use ade_memory::{
    bundled::{self, BUNDLED_VERSION, Marker, PROJECT_NAME, create_workspace, lock_sha256},
    config::EnvMap,
    entry::{MemoryLaunch, Mode, owner_server_names, suppressed_by},
    launcher::{BUNDLED_DIR_VAR, Decision, NoToolsReason, OWNER_PROJECT_VAR, decide},
};
use support::{FAKE_BM, Machine, snapshot, talk, write_script};

const SESSION: &str = "write idea hello world\nread idea\nsearch hello\nread missing\n";

fn install_runtime(machine: &Machine) {
    write_script(&bundled::runtime_program(&machine.data), FAKE_BM);
    let marker = Marker {
        version: BUNDLED_VERSION.to_owned(),
        lock_sha256: lock_sha256(),
    };
    fs::write(
        bundled::runtime_root(&machine.data).join("provisioned.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
}

fn run(decision: Decision) -> ade_memory::launcher::Spawn {
    match decision {
        Decision::Run(spawn) => spawn,
        Decision::NoTools(reason) => panic!("expected a launch, got no tools: {reason}"),
    }
}

fn with(mut env: EnvMap, name: &str, value: impl AsRef<std::ffi::OsStr>) -> EnvMap {
    env.insert(name.into(), value.as_ref().to_owned());
    env
}

fn variables(spawn: &ade_memory::launcher::Spawn, prefix: &str) -> BTreeMap<String, String> {
    spawn
        .env
        .iter()
        .map(|(n, v)| {
            (
                n.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .filter(|(n, _)| n.starts_with(prefix))
        .collect()
}

#[test]
fn owner_mode_runs_his_program_bound_to_the_project_and_keeps_his_server() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main", "ade-shop"], None);
    // A home of his with a `basic-memory` server of his own: it is not read beyond its name and
    // not changed, and ADE's entry is added beside it.
    let claude_json = machine.home.join(".claude.json");
    fs::write(
        &claude_json,
        r#"{"history": [1, 2, 3], "mcpServers": {"basic-memory": {"command": "his-bm", "args": ["mcp"]}}}"#,
    )
    .unwrap();
    let home_before = fs::read(&claude_json).unwrap();
    let names = owner_server_names(&claude_json);
    assert_eq!(names, ["basic-memory"]);
    assert!(!suppressed_by(&names));
    let launch = MemoryLaunch {
        mode: Mode::Owner {
            project: "ade-shop".into(),
        },
        launcher: machine.data.join("bin").join("ade-memory"),
    };
    let config = launch.claude_mcp_config();
    assert_eq!(config["mcpServers"].as_object().unwrap().len(), 1);
    assert!(config["mcpServers"]["ade-memory"].is_object());

    // The launch's environment is the machine's plus the entry's variable.
    let mut env = machine.env();
    for (name, value) in launch.env() {
        env.insert(name.into(), value.into());
    }
    let spawn = run(decide(&env, &machine.home, &machine.data));
    assert_eq!(spawn.program, machine.tool.join("bin").join("basic-memory"));
    assert_eq!(spawn.args, ["mcp", "--project", "ade-shop"]);
    // Routing stays his: the config folder and the update switch only.
    assert_eq!(
        variables(&spawn, "BASIC_MEMORY_"),
        BTreeMap::from([
            ("BASIC_MEMORY_AUTO_UPDATE".to_owned(), "false".to_owned()),
            (
                "BASIC_MEMORY_CONFIG_DIR".to_owned(),
                machine.config.to_string_lossy().into_owned()
            ),
        ])
    );
    assert_eq!(
        talk(&spawn, SESSION),
        "ok\nhello world\nidea\nnotfound\n",
        "a write and read round trip"
    );
    let runs = machine.invocations();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].args, "mcp --project ade-shop");
    assert_eq!(runs[0].env["BASIC_MEMORY_AUTO_UPDATE"], "false");
    assert_eq!(
        fs::read(&claude_json).unwrap(),
        home_before,
        "his home is unchanged"
    );
}

#[test]
fn owner_mode_with_a_new_version_or_a_missing_project_has_no_tools() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.2.0"));
    machine.seed_config(&["ade-shop"], None);
    let env = with(machine.env(), OWNER_PROJECT_VAR, "ade-shop");
    assert!(matches!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::OwnerNotUsable(_))
    ));
    assert!(
        machine.invocations().is_empty(),
        "his program was not started"
    );

    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main"], None);
    let env = with(machine.env(), OWNER_PROJECT_VAR, "ade-shop");
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::OwnerProjectMissing)
    );
}

#[test]
fn with_memory_off_the_entry_answers_with_no_tools() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["ade-shop"], None);
    assert_eq!(
        decide(&machine.env(), &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::NotInAProject)
    );
    let env = with(
        with(machine.env(), OWNER_PROJECT_VAR, "ade-shop"),
        BUNDLED_DIR_VAR,
        "/w",
    );
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::BothModes)
    );
}

#[test]
fn bundled_mode_isolates_each_workspace_and_clears_inherited_variables() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    install_runtime(&machine);
    let first = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let second = create_workspace(&machine.data.join("memory").join("p2"), None).unwrap();

    let launch = |dir: &Path| {
        let env = with(machine.env(), BUNDLED_DIR_VAR, dir);
        run(decide(&env, &machine.home, &machine.data))
    };
    let one = launch(&first.dir);
    let two = launch(&second.dir);
    assert_eq!(one.args, ["mcp", "--project", PROJECT_NAME]);
    assert_eq!(
        variables(&one, "BASIC_MEMORY_"),
        BTreeMap::from([
            (
                "BASIC_MEMORY_CONFIG_DIR".to_owned(),
                first.bm_dir().to_string_lossy().into_owned()
            ),
            (
                "BASIC_MEMORY_EXPLICIT_ROUTING".to_owned(),
                "true".to_owned()
            ),
            ("BASIC_MEMORY_FORCE_LOCAL".to_owned(), "true".to_owned()),
        ]),
        "no inherited BASIC_MEMORY_* variable, and the explicit local routing"
    );
    // The model is never bundled: absent from the cache, Basic Memory may fetch it from upstream;
    // once it is there the launcher forbids any connection.
    assert!(!one.env.contains_key(std::ffi::OsStr::new("HF_HUB_OFFLINE")));
    fs::create_dir_all(
        bundled::fastembed_cache(&machine.data).join("models--Qdrant--bge-small-en-v1.5-onnx-Q"),
    )
    .unwrap();
    let cached = launch(&first.dir);
    assert_eq!(cached.env[std::ffi::OsStr::new("HF_HUB_OFFLINE")], "1");
    assert_eq!(
        one.env[std::ffi::OsStr::new("FASTEMBED_CACHE_PATH")],
        bundled::fastembed_cache(&machine.data).as_os_str()
    );

    assert_eq!(talk(&one, "write idea secret of one\n"), "ok\n");
    assert_eq!(
        talk(&one, "read idea\nsearch secret\n"),
        "secret of one\nidea\n"
    );
    // The second project cannot read what the first wrote, by name or by search.
    assert_eq!(talk(&two, "read idea\nsearch secret\n"), "notfound\nnone\n");
    assert!(first.notes.join("idea.md").is_file());
    assert!(!second.notes.join("idea.md").exists());
}

#[test]
fn bundled_mode_leaves_his_own_basic_memory_folder_as_it_is() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main", "work"], None);
    machine.lock_config();
    install_runtime(&machine);
    let before = snapshot(&machine.config);
    let workspace = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let env = with(machine.env(), BUNDLED_DIR_VAR, &workspace.dir);
    let spawn = run(decide(&env, &machine.home, &machine.data));
    assert_eq!(talk(&spawn, "write a one\nread a\n"), "ok\none\n");
    assert_eq!(
        snapshot(&machine.config),
        before,
        "his config folder is unchanged"
    );
    let runs = machine.invocations();
    assert_eq!(
        runs[0].env["BASIC_MEMORY_CONFIG_DIR"],
        workspace.bm_dir().to_string_lossy()
    );
}

#[test]
fn a_workspace_config_without_auto_update_false_is_refused() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    install_runtime(&machine);
    let workspace = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let env = with(machine.env(), BUNDLED_DIR_VAR, &workspace.dir);
    run(decide(&env, &machine.home, &machine.data));

    let path = workspace.bm_dir().join("config.json");
    let original = fs::read_to_string(&path).unwrap();
    for broken in [
        original.replace("\"auto_update\": false", "\"auto_update\": true"),
        original.replace("  \"auto_update\": false,\n", ""),
    ] {
        assert_ne!(broken, original);
        fs::write(&path, broken).unwrap();
        assert_eq!(
            decide(&env, &machine.home, &machine.data),
            Decision::NoTools(NoToolsReason::AutoUpdateNotOff)
        );
    }
    // A cloud project or a second project is not ADE's config either.
    fs::write(
        &path,
        original.replace("\"mode\": \"local\"", "\"mode\": \"cloud\""),
    )
    .unwrap();
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::WorkspaceConfig)
    );
    assert!(
        machine.invocations().is_empty(),
        "the program was never started"
    );
}

#[test]
fn a_missing_or_foreign_runtime_has_no_tools() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    let workspace = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let env = with(machine.env(), BUNDLED_DIR_VAR, &workspace.dir);
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::RuntimeMissing)
    );
    // A runtime provisioned from another lock is not this one.
    install_runtime(&machine);
    let marker = bundled::runtime_root(&machine.data).join("provisioned.json");
    let text = fs::read_to_string(&marker)
        .unwrap()
        .replace(&lock_sha256(), "0".repeat(64).as_str());
    fs::write(&marker, text).unwrap();
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::RuntimeMissing)
    );
    // A relative workspace folder is refused.
    let env = with(machine.env(), BUNDLED_DIR_VAR, "relative/dir");
    assert_eq!(
        decide(&env, &machine.home, &machine.data),
        Decision::NoTools(NoToolsReason::WorkspaceNotAbsolute)
    );
}

#[test]
fn a_workspace_config_is_one_local_project_and_is_not_rewritten() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    let dir = machine.data.join("memory").join("p1");
    let workspace = create_workspace(&dir, None).unwrap();
    let summary = ade_memory::config::read_summary(&workspace.bm_dir()).unwrap();
    assert_eq!(summary.projects.len(), 1);
    assert_eq!(summary.auto_update, Some(false));
    assert!(!summary.cloud_api_key_set);
    let before = snapshot(&dir);
    create_workspace(&dir, None).unwrap();
    assert_eq!(snapshot(&dir), before);
    // Another config is refused, not overwritten.
    fs::write(
        workspace.bm_dir().join("config.json"),
        r#"{"auto_update": true}"#,
    )
    .unwrap();
    assert!(matches!(
        create_workspace(&dir, None),
        Err(ade_memory::bundled::WorkspaceError::ConfigDiffers)
    ));
}
