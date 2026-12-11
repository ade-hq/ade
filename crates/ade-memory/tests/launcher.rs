//! S11-d: the launcher's decisions and the isolation between projects, with a fake `basic-memory`
//! program that serves a line protocol from the notes folder its config names.

mod support;

use std::{collections::BTreeMap, fs, path::Path};

use ade_memory::{
    bundled::{
        self, BUNDLED_VERSION, Marker, ModelNetwork, PROJECT_NAME, WorkspaceError,
        create_workspace, lock_sha256,
    },
    config::EnvMap,
    detect::detect,
    entry::{MemoryLaunch, Mode, owner_server_names, suppressed_by},
    launcher::{
        BUNDLED_DIR_VAR, Decision, MODEL_NETWORK_VAR, NoToolsReason, OWNER_PROJECT_VAR, decide,
    },
    owner::{Consent, PlanError, enable, plan},
    project::{ProjectRecord, Switch, launch_for, save_record},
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
        model_network: Default::default(),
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
    // The model is never bundled: absent from the cache, Basic Memory may fetch it from upstream.
    assert!(!one.env.contains_key(std::ffi::OsStr::new("HF_HUB_OFFLINE")));
    // A folder that merely exists, or a fetch that stopped half way, is not the model.
    fs::create_dir_all(support::model_repo(&machine.data)).unwrap();
    let empty = launch(&first.dir);
    assert!(
        !empty
            .env
            .contains_key(std::ffi::OsStr::new("HF_HUB_OFFLINE"))
    );
    // Four files and an empty fifth, with no ref naming the snapshot.
    support::write_snapshot(&machine.data, "abc", &bundled::EMBEDDING_FILES[..4], false);
    fs::write(
        support::model_repo(&machine.data)
            .join("snapshots")
            .join("abc")
            .join(bundled::EMBEDDING_FILES[4]),
        b"",
    )
    .unwrap();
    let partial = launch(&first.dir);
    assert!(
        !partial
            .env
            .contains_key(std::ffi::OsStr::new("HF_HUB_OFFLINE"))
    );
    // Every file there, selected by the ref: no connection is made.
    support::install_model(&machine.data);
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

#[test]
fn the_owners_choice_about_fetching_the_model_reaches_the_server_process() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    install_runtime(&machine);
    let workspace = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let launch = |network: Option<&str>| {
        let mut env = with(machine.env(), BUNDLED_DIR_VAR, &workspace.dir);
        if let Some(network) = network {
            env = with(env, MODEL_NETWORK_VAR, network);
        }
        run(decide(&env, &machine.home, &machine.data))
    };
    let offline = std::ffi::OsStr::new("HF_HUB_OFFLINE");
    // Allowed, or no choice recorded: the model may be fetched, so nothing forbids it.
    assert!(!launch(Some("allowed")).env.contains_key(offline));
    assert!(!launch(None).env.contains_key(offline));
    // Never, or a value ADE does not know: no connection, even with no model in the cache.
    assert_eq!(launch(Some("never")).env[offline], "1");
    assert_eq!(launch(Some("sometimes")).env[offline], "1");

    // The choice is recorded with the project and carried by the entry to the server process.
    let data = &machine.data;
    save_record(
        data,
        "p1",
        &ProjectRecord::Bundled {
            workspace: "p1".into(),
            model_network: ModelNetwork::Never,
        },
    )
    .unwrap();
    let entry = launch_for(data, "p1", Switch::On, false).unwrap();
    let pairs = entry.env();
    let env = pairs
        .iter()
        .fold(machine.env(), |env, (name, value)| with(env, name, value));
    let spawn = run(decide(&env, &machine.home, &machine.data));
    assert_eq!(talk(&spawn, "write a one\n"), "ok\n");
    // The fake records what the server process was started with.
    let runs = machine.invocations();
    assert_eq!(runs.last().unwrap().env["HF_HUB_OFFLINE"], "1");
}

#[test]
fn setup_serves_the_notes_folder_it_acknowledges_and_refuses_a_shared_one() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    let memory = machine.data.join("memory");
    let notes_one = machine.data.join("chosen-one");
    let notes_two = machine.data.join("chosen-two");

    let first = create_workspace(&memory.join("p1"), Some(&notes_one)).unwrap();
    assert_eq!(first.notes, notes_one);
    let summary = ade_memory::config::read_summary(&first.bm_dir()).unwrap();
    assert_eq!(
        summary.project_paths[PROJECT_NAME],
        notes_one.to_str().unwrap()
    );
    // The same request again is kept as it is.
    let before = snapshot(&memory.join("p1"));
    create_workspace(&memory.join("p1"), Some(&notes_one)).unwrap();
    assert_eq!(snapshot(&memory.join("p1")), before);

    // Another folder for the same workspace is not acknowledged: the config still serves the first.
    match create_workspace(&memory.join("p1"), Some(&notes_two)) {
        Err(WorkspaceError::NotesDiffer { configured }) => assert_eq!(configured, notes_one),
        other => panic!("{other:?}"),
    }
    assert!(!notes_two.exists());
    assert_eq!(snapshot(&memory.join("p1")), before);

    // A second private workspace cannot take the first one's notes folder ...
    match create_workspace(&memory.join("p2"), Some(&notes_one)) {
        Err(WorkspaceError::NotesShared { workspace }) => assert_eq!(workspace, memory.join("p1")),
        other => panic!("{other:?}"),
    }
    assert!(!memory.join("p2").exists());
    // ... and with its own folder it is separate: neither reads the other's notes.
    install_runtime(&machine);
    let second = create_workspace(&memory.join("p2"), Some(&notes_two)).unwrap();
    let launch = |dir: &Path| {
        let env = with(machine.env(), BUNDLED_DIR_VAR, dir);
        run(decide(&env, &machine.home, &machine.data))
    };
    assert_eq!(talk(&launch(&first.dir), "write idea one\n"), "ok\n");
    assert_eq!(talk(&launch(&second.dir), "read idea\n"), "notfound\n");
    assert!(notes_one.join("idea.md").is_file());
    assert!(!notes_two.join("idea.md").exists());

    // A config whose path no longer names an existing folder is not served.
    fs::remove_dir_all(&notes_two).unwrap();
    assert_eq!(
        decide(
            &with(machine.env(), BUNDLED_DIR_VAR, &second.dir),
            &machine.home,
            &machine.data
        ),
        Decision::NoTools(NoToolsReason::WorkspaceConfig)
    );
}

#[test]
fn two_projects_in_one_owner_config_serve_separate_folders() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main"], None);
    let env = machine.env();
    let found = detect(&env, &machine.home).unwrap();
    let shop = machine.data.join("memory").join("p1").join("notes");
    let blog = machine.data.join("memory").join("p2").join("notes");

    let shown_shop = plan(&found, "shop", &shop).unwrap();
    let done_shop = enable(
        &env,
        &machine.home,
        "shop",
        &shop,
        &shown_shop,
        &Consent::for_plan(&shown_shop),
    )
    .unwrap();
    // The second project plans against the config as it is after the first: another name, and
    // the first one's folder is refused for it.
    let found = detect(&env, &machine.home).unwrap();
    assert!(matches!(
        plan(&found, "blog", &shop),
        Err(PlanError::FolderTaken { project }) if project == "ade-shop"
    ));
    let shown_blog = plan(&found, "blog", &blog).unwrap();
    let done_blog = enable(
        &env,
        &machine.home,
        "blog",
        &blog,
        &shown_blog,
        &Consent::for_plan(&shown_blog),
    )
    .unwrap();
    assert_ne!(done_shop.name, done_blog.name);
    assert_ne!(done_shop.folder, done_blog.folder);

    let launch = |name: &str| {
        let env = with(machine.env(), OWNER_PROJECT_VAR, name);
        run(decide(&env, &machine.home, &machine.data))
    };
    let (one, two) = (launch(&done_shop.name), launch(&done_blog.name));
    assert_eq!(talk(&one, "write idea secret of the shop\n"), "ok\n");
    assert_eq!(talk(&two, "read idea\nsearch secret\n"), "notfound\nnone\n");
    assert!(done_shop.folder.join("idea.md").is_file());
    assert!(!done_blog.folder.join("idea.md").exists());
}

#[test]
fn the_model_is_the_snapshot_the_ref_selects_not_any_complete_one() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    install_runtime(&machine);
    let workspace = create_workspace(&machine.data.join("memory").join("p1"), None).unwrap();
    let launch = |network: &str| {
        let env = with(
            with(machine.env(), BUNDLED_DIR_VAR, &workspace.dir),
            MODEL_NETWORK_VAR,
            network,
        );
        decide(&env, &machine.home, &machine.data)
    };
    let offline = std::ffi::OsStr::new("HF_HUB_OFFLINE");
    // An older complete snapshot, and a newer one whose fetch stopped; the ref was written first
    // and names the newer one.
    support::write_snapshot(&machine.data, "older", &bundled::EMBEDDING_FILES, false);
    support::write_snapshot(&machine.data, "newer", &bundled::EMBEDDING_FILES[..2], true);
    assert_eq!(
        bundled::model_state(&machine.data),
        bundled::ModelState::Partial
    );
    // Network allowed: the launcher stays online so FastEmbed can finish the fetch.
    assert!(!run(launch("allowed")).env.contains_key(offline));
    // Network off: reported, not served and not forced offline over a broken model.
    assert_eq!(
        launch("never"),
        Decision::NoTools(NoToolsReason::ModelIncomplete)
    );

    // The ref names the complete one: offline in both cases.
    fs::write(
        support::model_repo(&machine.data).join("refs").join("main"),
        "older",
    )
    .unwrap();
    assert_eq!(
        bundled::model_state(&machine.data),
        bundled::ModelState::Complete
    );
    assert_eq!(run(launch("allowed")).env[offline], "1");
    assert_eq!(run(launch("never")).env[offline], "1");

    // A ref that names a snapshot that is not there, or is not a plain name, is not the model.
    for bad in ["missing", "../older", ""] {
        fs::write(
            support::model_repo(&machine.data).join("refs").join("main"),
            bad,
        )
        .unwrap();
        assert_eq!(
            bundled::model_state(&machine.data),
            bundled::ModelState::Partial,
            "{bad:?}"
        );
    }
}
