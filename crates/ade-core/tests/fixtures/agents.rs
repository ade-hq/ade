use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_core::store::{Store, StoreError};
use ade_platform::{
    Platform, PlatformConfig, Stage, TraceEvent, TraceSink,
    fake::{self, FakeConfig, FakeHandle},
    portable::names::PRODUCT_DIR_LOWER,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

use super::service_helpers::{Core, hello};

const PROJECT: &str = "01a254bc-f780-7001-8001-5eed00000001";
const INSTALLATION: &str = "01a254bc-f780-7000-8000-5eed00000000";
const ACCOUNT: &str = "01a254bc-f780-7002-8002-5eed00000002";
const ROLE: &str = "01a254bc-f780-7003-8003-5eed00000003";

fn store_fixture(root: &Path) -> (Platform, FakeHandle) {
    let (platform, machine) = fake::platform(FakeConfig::new(root)).unwrap();
    platform
        .paths
        .ensure_private_dir(&platform.paths.dirs().state)
        .unwrap();
    (platform, machine)
}

fn seed_v2(platform: &Platform) -> Connection {
    let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.execute_batch(include_str!("../../src/store/schema.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../src/store/schema-v2.sql"))
        .unwrap();
    db.execute_batch("PRAGMA application_id = 1094993201; PRAGMA user_version = 2;")
        .unwrap();
    db.execute(
        "INSERT INTO installation (singleton, id) VALUES (1, ?1)",
        [INSTALLATION],
    )
    .unwrap();
    add_project(&db, platform.paths.home());
    db
}

fn add_project(db: &Connection, home: &Path) {
    let path = home.join("project").join("demo");
    let git = path.join(".git");
    fs::create_dir_all(&git).unwrap();
    db.execute(
        "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
          common_dir_file_id, default_branch, state, added_at, updated_at)
         VALUES (?1, 'demo', 'Demo', ?2, ?2, '1:2', ?3, '1:3', 'main', 'ok', 1, 1)",
        [PROJECT, path.to_str().unwrap(), git.to_str().unwrap()],
    )
    .unwrap();
}

fn verify_current_schema(db: &Connection) {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 54);
    for table in [
        "roles",
        "role_accounts",
        "role_profiles",
        "accounts",
        "claude_usage_probe_blocks",
        "usage_buckets",
        "usage_records",
        "adapter_cursors",
        "project_creations",
        "role_handovers",
        "window_restore_limits",
        "account_import_roles",
        "account_import_receipts",
        "project_run_bindings",
        "project_runs",
        "project_run_mail",
    ] {
        let sql = format!("SELECT count(*) FROM {table}");
        let count: i64 = db.query_row(&sql, [], |row| row.get(0)).unwrap();
        assert_eq!(count, 0, "{table}");
    }
    let cascade: String = db.query_row(
        "SELECT on_delete FROM pragma_foreign_key_list('role_accounts') WHERE \"table\" = 'roles'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(cascade, "CASCADE");
    assert!(db.prepare("SELECT role_id FROM terminals").is_ok());
    assert!(db.prepare("SELECT launch FROM generations").is_ok());
    assert!(db.prepare("SELECT agent_mode FROM projects").is_ok());
    assert!(
        db.prepare("SELECT first_prompt, standing FROM roles")
            .is_ok()
    );
}

#[test]
fn fresh_and_v2_stores_install_the_agents_schema() {
    for upgrade in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = store_fixture(root.path());
        if upgrade {
            drop(seed_v2(&platform));
        }
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).expect("open current schema");
        let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        verify_current_schema(&db);
        if upgrade {
            assert_eq!(store.installation_id().to_string(), INSTALLATION);
            let mode: String = db
                .query_row(
                    "SELECT agent_mode FROM projects WHERE id = ?1",
                    [PROJECT],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(mode, "single");
            let steps: Vec<(i64, i64)> = db
                .prepare("SELECT from_version, to_version FROM backups ORDER BY from_version")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                steps,
                [
                    (2, 3),
                    (3, 4),
                    (4, 5),
                    (5, 6),
                    (6, 7),
                    (7, 8),
                    (8, 9),
                    (9, 10),
                    (10, 11),
                    (11, 12),
                    (12, 13),
                    (13, 14),
                    (14, 15),
                    (15, 16),
                    (16, 17),
                    (17, 18),
                    (18, 19),
                    (19, 20),
                    (20, 21),
                    (21, 22),
                    (22, 23),
                    (23, 24),
                    (24, 25),
                    (25, 26),
                    (26, 27),
                    (27, 28),
                    (28, 29),
                    (29, 30),
                    (30, 31),
                    (31, 32),
                    (32, 33),
                    (33, 34),
                    (34, 35),
                    (35, 36),
                    (36, 37),
                    (37, 38),
                    (38, 39),
                    (39, 40),
                    (40, 41),
                    (41, 42),
                    (42, 43),
                    (43, 44),
                    (44, 45),
                    (45, 46),
                    (46, 47),
                    (47, 48),
                    (48, 49),
                    (49, 50),
                    (50, 51),
                    (51, 52),
                    (52, 53),
                    (53, 54),
                ]
            );
        } else {
            assert!(store.status().unwrap().last_backup.is_none());
        }
    }
}

#[test]
fn populated_v3_role_accounts_refuses_the_upgrade_without_losing_rows() {
    let root = tempfile::tempdir().unwrap();
    let reports = Arc::new(Reports::default());
    let mut config = FakeConfig::new(root.path());
    config.trace_sinks.push(reports.clone());
    let (platform, machine) = fake::platform(config).unwrap();
    platform
        .paths
        .ensure_private_dir(&platform.paths.dirs().state)
        .unwrap();
    let db = seed_v2(&platform);
    db.execute_batch(include_str!("../../src/store/schema-v3.sql"))
        .unwrap();
    db.execute(
        "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
         home_location, home_origin, projection, sign_in, created_at, updated_at)
         VALUES (?1, 'claude_code', 'Example', 'subscription', '/example', '/example', '1:9',
                 'ade', 'created', 'none', '{}', 1, 1)",
        [ACCOUNT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_accounts VALUES (?1, 'claude_code', ?2)",
        [PROJECT, ACCOUNT],
    )
    .unwrap();
    drop(db);
    let guard = platform.lifetime.acquire_instance().unwrap();
    match Store::open(platform.paths.as_ref(), &guard) {
        Err(StoreError::Open { status, cause, .. }) => {
            assert_eq!(
                status.state,
                ade_core::wire::common::StoreState::MigrationFailed
            );
            assert_eq!(status.schema_version, Some(3));
            assert!(Path::new(&status.last_backup.unwrap()).is_file());
            assert!(matches!(
                *cause,
                StoreError::InvalidData("schema v3 role_accounts must be empty")
            ));
        }
        _ => panic!("a populated v3 role_accounts table must block the upgrade"),
    }
    let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 3);
    let stored: String = db
        .query_row(
            "SELECT account_id FROM role_accounts WHERE role_id = ?1",
            [PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, ACCOUNT);
    assert!(db.prepare("SELECT * FROM roles").is_err());

    drop(db);
    drop(guard);
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet_agents(&core, &mut *connection);
    let status = core.wait_initialized(&mut *connection);
    assert_eq!(status["result"]["store"]["state"], "migration_failed");
    core.write(
        &mut *connection,
        &json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":ACCOUNT,"generation":1,"source":"claude_hook","event":"Stop",
            "payload":{},"truncated":false,"payload_bytes":2
        }}),
    );
    reports.wait_for(ACCOUNT, "adapter.report.refused.store_unavailable");
    assert_eq!(core.stop(&mut *connection)["t"], "bye");
}

#[derive(Default)]
struct Reports(Mutex<Vec<(String, &'static str)>>);

impl TraceSink for Reports {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(marker) = event.stage
            && (marker.starts_with("adapter.report.") || marker == "notifications.report_consumed")
        {
            self.0.lock().unwrap().push((event.tag.clone(), marker));
        }
    }
}

impl Reports {
    fn wait_for(&self, tag: &str, expected: &'static str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            {
                let recorded = self.0.lock().unwrap();
                if recorded
                    .iter()
                    .any(|(reported, marker)| reported == tag && *marker == expected)
                {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "missing {expected} for {tag}: {recorded:?}"
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn greet_agents(core: &Core, stream: &mut dyn ade_platform::IpcStream) {
    let mut offer = hello();
    offer["features"] = json!(["agents"]);
    core.write(stream, &offer);
    assert_eq!(core.read(stream)["features"], json!(["agents"]));
}

fn mutate(
    core: &Core,
    stream: &mut dyn ade_platform::IpcStream,
    id: u32,
    op: &str,
    args: Value,
) -> Value {
    core.write(
        stream,
        &json!({"t":"req", "id":id, "op":op, "op_id":Uuid::now_v7(), "args":args}),
    );
    let response = core.read(stream);
    assert_eq!(response["id"], id);
    assert_eq!(response["ok"], true, "{response}");
    response["result"].clone()
}

#[test]
fn forwarder_records_the_live_generation_and_routes_the_episode() {
    // The Linux row connects the real CLI binary to the real Unix socket.
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the native replay fixture needs a qualified socket, child process, and PTY",
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let reports = Arc::new(Reports::default());
    let mut config = FakeConfig::new(&root_path);
    config.trace_sinks.push(reports.clone());
    let (mut platform, machine) = fake::platform(config).unwrap();
    let mut client = machine.another_instance();
    let suffix = &Uuid::now_v7().simple().to_string()[16..];
    let native = ade_platform::native(PlatformConfig {
        root_override: Some(root_path.clone()),
        instance_suffix: Some(suffix.into()),
        paths_override: Some(platform.paths.clone()),
        ..PlatformConfig::default()
    })
    .unwrap();
    machine.set_user(native.processes.current_user());
    platform.ipc = native.ipc.clone();
    client.ipc = native.ipc;

    let xdg = root_path.join("xdg");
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

    let home = platform.paths.home();
    let claude = home.join("bin/claude");
    let shell = home.join("bin/shell");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    for program in [&claude, &shell] {
        fs::write(program, "").unwrap();
        machine.register_program(
            program,
            Arc::new(|ctx, _| {
                let _ = ctx.sleep(Duration::from_secs(30));
            }),
        );
    }
    {
        let guard = platform.lifetime.acquire_instance().unwrap();
        let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        add_project(&db, home);
        db.execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
             VALUES (?1, ?2, 'agent', 'Agent', 'claude_code', 'never_started', 1, 1)",
            [ROLE, PROJECT],
        )
        .unwrap();
    }

    let mut core = Core::start(platform, client);
    let mut negotiated = core.connect();
    greet_agents(&core, &mut *negotiated);
    let initialized = core.wait_initialized(&mut *negotiated);
    assert_eq!(
        initialized["result"]["core"]["state"], "ready",
        "{initialized}"
    );
    let mut old = core.connect();
    assert_eq!(core.greet(&mut *old)["features"], json!([]));
    assert_eq!(
        core.request(&mut *old, 2, "role.list", json!({}))["error"]["code"],
        "unknown_op"
    );
    assert_eq!(
        core.request(&mut *negotiated, 2, "role.list", json!({}))["result"]["roles"][0]["id"],
        ROLE
    );

    let launch = |stream: &mut dyn ade_platform::IpcStream, id, program: &Path| {
        mutate(
            &core,
            stream,
            id,
            "terminal.create",
            json!({
                "cwd":{"kind":"project","project_id":PROJECT},
                "shell":{"program":program,"args":[]}
            }),
        )
    };
    let terminal = launch(&mut *negotiated, 3, &claude);
    let id = terminal["terminal"]["id"].as_str().unwrap();
    let without_hook = launch(&mut *negotiated, 4, &shell);
    let shell_id = without_hook["terminal"]["id"].as_str().unwrap();
    let remove = |id| {
        json!({
            "t":"req", "id":id, "op":"project.remove", "op_id":Uuid::now_v7(),
            "args":{"project_id":PROJECT}
        })
    };
    core.write(&mut *old, &remove(3));
    let refused = core.read(&mut *old);
    assert_eq!(
        refused["error"]["code"], "project_has_live_terminals",
        "{refused}"
    );

    // Give the forwarder an empty JSON object on stdin, as a Claude hook does.
    let input = root_path.join("hook-input.json");
    fs::write(&input, "{}").unwrap();
    let forwarded = Command::new(env!("CARGO_BIN_EXE_ade-core"))
        .args(["--ade-hook", "claude_hook", "Stop"])
        .env("XDG_RUNTIME_DIR", &xdg)
        .env("ADE_TERMINAL_ID", id)
        .env("ADE_GENERATION", "1")
        .stdin(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert!(forwarded.status.success());
    assert!(forwarded.stdout.is_empty() && forwarded.stderr.is_empty());
    reports.wait_for(id, "adapter.report.accepted");
    reports.wait_for(id, "notifications.report_consumed");

    let current = json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":id,"generation":1,"source":"claude_hook","event":"Stop",
        "payload":{},"truncated":false,"payload_bytes":2
    }});
    core.write(&mut *old, &current);
    reports.wait_for("ade-core", "adapter.report.refused.feature_absent");
    let send =
        |stream: &mut dyn ade_platform::IpcStream, change: &str, value, tag: &str, reason| {
            let mut report = current.clone();
            report["args"][change] = value;
            core.write(stream, &report);
            reports.wait_for(tag, reason);
        };
    send(
        &mut *negotiated,
        "payload",
        json!([]),
        "ade-core",
        "adapter.report.refused.malformed",
    );
    send(
        &mut *negotiated,
        "payload_bytes",
        json!(262145),
        id,
        "adapter.report.refused.oversized",
    );
    send(
        &mut *negotiated,
        "generation",
        json!(2),
        id,
        "adapter.report.refused.foreign_generation",
    );
    send(
        &mut *negotiated,
        "source",
        json!("codex_notify"),
        id,
        "adapter.report.refused.wrong_client",
    );
    send(
        &mut *negotiated,
        "terminal_id",
        json!(ACCOUNT),
        ACCOUNT,
        "adapter.report.refused.unknown_terminal",
    );
    send(
        &mut *negotiated,
        "terminal_id",
        json!(shell_id),
        shell_id,
        "adapter.report.refused.hook_not_installed",
    );

    mutate(
        &core,
        &mut *negotiated,
        5,
        "terminal.close",
        json!({"terminal_id":id, "grace_ms":0}),
    );
    core.write(&mut *negotiated, &current);
    reports.wait_for(id, "adapter.report.refused.ended");
    assert_eq!(
        core.request(&mut *negotiated, 6, "core.status", json!({}))["result"]["core"]["state"],
        "ready"
    );
    assert_eq!(
        reports
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, marker)| *marker == "adapter.report.accepted")
            .count(),
        1
    );
    mutate(
        &core,
        &mut *negotiated,
        7,
        "terminal.close",
        json!({"terminal_id":shell_id, "grace_ms":0}),
    );
    let subscription = core.request(
        &mut *negotiated,
        8,
        "events.subscribe",
        json!({"topics":["roles"], "project_id":PROJECT}),
    );
    assert_eq!(subscription["ok"], true, "{subscription}");
    core.write(&mut *old, &remove(4));
    let removed = core.read(&mut *old);
    assert_eq!(removed["ok"], true, "{removed}");
    let event = core.read(&mut *negotiated);
    assert_eq!(event["name"], "role.removed");
    assert_eq!(event["data"], json!({"role_id":ROLE, "project_id":PROJECT}));
    assert_eq!(
        core.request(&mut *negotiated, 9, "role.list", json!({}))["result"]["roles"],
        json!([])
    );
    let history = core.request(
        &mut *negotiated,
        10,
        "role.list",
        json!({"include_removed":true}),
    );
    assert!(history["result"]["roles"][0]["removed_at"].is_string());
    assert_eq!(core.stop(&mut *negotiated)["t"], "bye");
}
