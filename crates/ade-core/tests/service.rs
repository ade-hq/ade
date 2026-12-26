mod service_helpers;
use service_helpers::Core;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_core::{
    store::{
        Admission, OperationProgress, OperationRequest, OperationScope, Store, hash_arguments,
    },
    supervisor::{Options, run},
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::Survivors,
    },
};
use ade_platform::{
    InstancePhase, Stage, TraceEvent, TraceSink,
    fake::{FakeConfig, platform},
    project_folders::scan_configured,
};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

#[derive(Default)]
struct Markers(Mutex<Vec<&'static str>>);

impl TraceSink for Markers {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(marker) = event.stage {
            self.0.lock().unwrap().push(marker);
        }
    }
}

#[test]
fn local_service_refuses_a_second_start() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let second = machine.another_instance();
    let core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    let hello = core.greet(&mut *connection);
    assert_eq!(hello["principal"]["via"], "peer");
    let record = core.client.lifetime.running().unwrap().unwrap();
    assert_eq!(record.phase, InstancePhase::Serving);
    let refusal = run(second, Options::default()).unwrap_err();
    assert_eq!(refusal.exit_status(), 3);
    assert_eq!(
        serde_json::from_str::<Value>(&refusal.to_string()).unwrap(),
        json!({
            "error": "already_running", "pid": record.process.pid, "endpoint": record.endpoint.raw()
        })
    );
}

#[test]
fn welcome_reports_the_same_installation_id_after_core_restart() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let mut greetings = Vec::new();
    for instance in [platform, machine.another_instance()] {
        let mut core = Core::start(instance, machine.another_instance());
        let mut control = core.connect();
        core.greet(&mut *control);
        let ready = core.wait_initialized(&mut *control);
        assert_eq!(ready["result"]["core"]["state"], "ready");

        let mut connection = core.connect();
        let welcome = core.greet(&mut *connection);
        let id = &welcome["core"]["installation_id"];
        assert_eq!(
            Uuid::parse_str(id.as_str().unwrap())
                .unwrap()
                .get_version_num(),
            7
        );
        assert_eq!(*id, ready["result"]["core"]["installation_id"]);
        greetings.push(welcome);
        drop(connection);
        assert_eq!(core.stop(&mut *control)["code"], "shutting_down");
    }
    assert_ne!(
        greetings[0]["core"]["instance_id"],
        greetings[1]["core"]["instance_id"]
    );
    assert_eq!(
        greetings[0]["core"]["installation_id"],
        greetings[1]["core"]["installation_id"]
    );
}

#[test]
fn welcome_and_status_report_the_build_id() {
    // ADE-10r: the window compares this id with its own to offer a core restart after an upgrade.
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let mut core = Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    let welcome = core.greet(&mut *control);
    let build = ade_platform::build_id();
    assert!(
        build.starts_with(concat!(env!("CARGO_PKG_VERSION"), "-")),
        "{build}"
    );
    assert_eq!(welcome["core"]["build"], build, "{welcome}");
    let ready = core.wait_initialized(&mut *control);
    assert_eq!(ready["result"]["core"]["build"], build, "{ready}");
    let record = core.client.lifetime.running().unwrap().unwrap();
    assert_eq!(record.core_version, build);
    assert_eq!(core.stop(&mut *control)["code"], "shutting_down");
}

#[test]
fn discovery_with_a_fresh_core_treats_a_missing_default_projects_folder_as_empty() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    std::fs::create_dir(platform.paths.home()).unwrap();
    let default = platform
        .paths
        .canonicalize(&platform.paths.projects_root_default())
        .unwrap();
    assert!(!default.as_path().exists());

    let mut core = Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    core.greet(&mut *control);
    let status = core.request(&mut *control, 1, "core.status", json!({}));
    let projects_root = status["result"]["projects_root"].as_str().unwrap();
    assert_eq!(projects_root, default.as_str());
    assert!(
        scan_configured(
            std::path::Path::new(projects_root),
            core.client.paths.as_ref()
        )
        .unwrap()
        .is_empty()
    );
    assert!(!default.as_path().exists());
    assert_eq!(core.stop(&mut *control)["code"], "shutting_down");
}

#[test]
fn a_saved_missing_projects_folder_stays_missing() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    std::fs::create_dir(platform.paths.home()).unwrap();
    let default = platform.paths.projects_root_default();
    let chosen = platform
        .paths
        .canonicalize(&platform.paths.home().join("chosen"))
        .unwrap();
    let config_dir = &platform.paths.dirs().config;
    platform.paths.ensure_private_dir(config_dir).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        format!("projects_root = {}\n", json!(chosen)),
    )
    .unwrap();

    let mut core = Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    core.greet(&mut *control);
    let status = core.wait_initialized(&mut *control);
    assert_eq!(status["result"]["projects_root"], json!(chosen));
    assert_eq!(
        scan_configured(chosen.as_path(), core.client.paths.as_ref())
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!default.exists());
    assert_eq!(core.stop(&mut *control)["code"], "shutting_down");
}

#[test]
fn projects_root_changes_live_and_survives_restart() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(scratch.path())).unwrap();
    let default = platform
        .paths
        .canonicalize(&platform.paths.projects_root_default())
        .unwrap();
    let config_dir = &platform.paths.dirs().config;
    platform.paths.ensure_private_dir(config_dir).unwrap();
    let config_path = config_dir.join("config.toml");
    std::fs::write(&config_path, "config_version = 1\nstop_grace_ms = 250\n").unwrap();
    let next = scratch.path().join("other projects");
    std::fs::create_dir(&next).unwrap();
    let next = platform.paths.canonicalize(&next).unwrap();

    let mut core = Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    core.greet(&mut *control);
    let status = core.wait_initialized(&mut *control);
    assert_eq!(status["result"]["projects_root"], json!(default));

    let mut observer = core.connect();
    core.greet(&mut *observer);
    let subscription = core.request(
        &mut *observer,
        2,
        "events.subscribe",
        json!({"topics": ["core"], "snapshot": true}),
    );
    assert_eq!(
        subscription["result"]["snapshot"]["core"]["projects_root"],
        json!(default)
    );
    let result = core.request(
        &mut *control,
        2,
        "core.set_projects_root",
        json!({"path": next.as_str()}),
    );
    assert_eq!(result["result"]["projects_root"], json!(next), "{result}");
    let event = core.read(&mut *observer);
    assert_eq!(event["name"], "core.updated");
    assert_eq!(event["data"]["projects_root"], json!(next));
    let listed = core.request(&mut *control, 3, "project.list", json!({}));
    assert_eq!(listed["result"]["root"], json!(next), "{listed}");
    drop(observer);
    core.stop(&mut *control);

    let config: toml::Table = std::fs::read_to_string(config_path)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(config["stop_grace_ms"].as_integer(), Some(250));
    let mut core = Core::start(machine.another_instance(), machine.another_instance());
    let mut control = core.connect();
    core.greet(&mut *control);
    let status = core.wait_initialized(&mut *control);
    assert_eq!(status["result"]["projects_root"], json!(next));
    core.stop(&mut *control);
}

fn assert_projects_root_refused(scratch: &std::path::Path, path: &std::path::Path, code: &str) {
    let (platform, machine) = platform(FakeConfig::new(scratch)).unwrap();
    let config_path = platform.paths.dirs().config.join("config.toml");
    let mut core = Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    core.greet(&mut *control);
    let before = core.wait_initialized(&mut *control);
    let response = core.request(
        &mut *control,
        2,
        "core.set_projects_root",
        json!({"path": path}),
    );
    assert_eq!(response["error"]["code"], code, "{response}");
    assert_eq!(response["error"]["admitted"], false, "{response}");
    let after = core.request(&mut *control, 3, "core.status", json!({}));
    assert_eq!(
        after["result"]["projects_root"],
        before["result"]["projects_root"]
    );
    assert!(!config_path.exists());
    core.stop(&mut *control);
}

#[test]
fn projects_root_refuses_a_missing_folder() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let missing = root.join("missing");
    assert_projects_root_refused(&root, &missing, "path_not_found");
    assert!(!missing.exists());
}

#[test]
fn projects_root_refuses_a_non_writable_folder() {
    // Directory permissions on Windows are ACLs, rather than the Unix write bit.
    if std::env::consts::FAMILY != "unix" {
        ade_platform::fixture_fs::left_out(
            "the read-only directory fixture needs a native Windows ACL setup",
        );
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let readonly = root.join("readonly");
    std::fs::create_dir(&readonly).unwrap();
    let mut permissions = std::fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&readonly, permissions).unwrap();
    assert_projects_root_refused(&root, &readonly, "projects_root_not_writable");
}

#[test]
fn projects_root_refuses_a_folder_inside_a_checkout() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let checkout = root.join("project/example");
    let nested = checkout.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(checkout.join(".git")).unwrap();
    assert_projects_root_refused(&root, &nested, "projects_root_inside_project");
}

#[test]
fn local_service_stops_in_order() {
    let root = tempfile::tempdir().unwrap();
    let mut config = FakeConfig::new(root.path());
    let markers = Arc::new(Markers::default());
    config.trace_sinks.push(markers.clone());
    let (platform, machine) = platform(config).unwrap();
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    core.greet(&mut *connection);
    assert_eq!(core.wait_initialized(&mut *connection)["ok"], true);
    assert_eq!(core.stop(&mut *connection)["code"], "shutting_down");
    assert!(core.client.lifetime.running().unwrap().is_none());
    let order = markers.0.lock().unwrap();
    let stop = order
        .iter()
        .position(|marker| *marker == "core.stopping")
        .unwrap();
    let pty = order
        .iter()
        .position(|marker| *marker == "terminals.stop")
        .unwrap();
    let database = order
        .iter()
        .position(|marker| *marker == "store.closed")
        .unwrap();
    assert!(stop < pty && pty < database, "{order:?}");
}

#[test]
fn local_service_reports_invalid_config_before_binding() {
    for (key, source) in [
        ("stop_grace_ms", "stop_grace_ms = 10001\n"),
        ("stop_grace_ms", "stop_grace_ms ="),
        ("projects_root", "projects_root = 'relative'\n"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let directory = &platform.paths.dirs().config;
        platform.paths.ensure_private_dir(directory).unwrap();
        let path = directory.join("config.toml");
        std::fs::write(&path, source).unwrap();
        let error = run(platform, Options::default()).unwrap_err();
        let line: Value = serde_json::from_str(&error.to_string()).unwrap();
        assert_eq!(line["error"], "invalid_config");
        assert_eq!(line["file"], path.to_str().unwrap());
        assert!(line["detail"].as_str().unwrap().contains(key), "{line}");
        assert!(
            machine
                .another_instance()
                .lifetime
                .running()
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn pty_config_rejects_invalid_types_and_ranges() {
    for (key, values) in [
        ("ring_bytes", ["'2M'", "262143", "67108865"]),
        ("snapshot_lines", ["true", "-1", "10001"]),
    ] {
        for value in values {
            let root = tempfile::tempdir().unwrap();
            let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
            let directory = &platform.paths.dirs().config;
            platform.paths.ensure_private_dir(directory).unwrap();
            let path = directory.join("config.toml");
            std::fs::write(&path, format!("{key} = {value}\n")).unwrap();
            let client = machine.another_instance();
            let (finished, result) = std::sync::mpsc::channel();
            let core = std::thread::spawn(move || {
                let _ = finished.send(run(platform, Options::default()));
            });
            let report = result.recv_timeout(Duration::from_secs(2));
            if report.is_err() {
                let _ = client.lifetime.stop(Duration::from_secs(2));
            }
            core.join().unwrap();
            let error = report
                .expect("invalid PTY configuration must fail before serving")
                .expect_err("invalid PTY configuration must be rejected");
            let line: Value = serde_json::from_str(&error.to_string()).unwrap();
            assert_eq!(line["error"], "invalid_config", "{key} = {value}");
            assert_eq!(line["file"], path.to_str().unwrap());
            assert!(line["detail"].as_str().unwrap().contains(key), "{line}");
            assert!(
                machine
                    .another_instance()
                    .lifetime
                    .running()
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[test]
fn local_length_prefix_is_rejected_before_waiting_for_oversized_payload() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), connection.write_u32(65_538))
            .await
            .unwrap()
            .unwrap();
    });
    let frame = core.read(&mut *connection);
    assert_eq!(frame["code"], "frame_too_large");
    assert_eq!(frame["details"]["limit"], 65_536);
}

#[test]
fn startup_settles_a_durable_running_operation_before_ready() {
    let root = tempfile::tempdir().unwrap();
    let mut config = FakeConfig::new(root.path());
    let markers = Arc::new(Markers::default());
    config.trace_sinks.push(markers.clone());
    let (platform, machine) = platform(config).unwrap();
    let operation = Uuid::now_v7();
    {
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let request = OperationRequest {
            op_id: operation,
            op: "project.register".into(),
            args_hash: hash_arguments(json!({"path": root.path()}).as_object().unwrap()).unwrap(),
            target: None,
            scope: OperationScope::default(),
            principal: Principal {
                kind: PrincipalKind::Owner,
                via: AuthScheme::Peer,
                role_id: None,
                project_id: None,
                generation: None,
                device_id: None,
                set: None,
                session: None,
            },
            core_instance: Uuid::now_v7().to_string(),
        };
        let progress = OperationProgress {
            phase: Some("registering".into()),
            plan: None,
            trees: vec![],
            unit_kind: None,
            survivors: Survivors::None,
        };
        assert_eq!(
            store
                .admit(
                    &request,
                    &progress,
                    chrono::Utc::now().timestamp_millis(),
                    &[]
                )
                .unwrap(),
            Admission::Admitted
        );
    }
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    core.greet(&mut *connection);
    assert_eq!(
        core.wait_initialized(&mut *connection)["result"]["core"]["state"],
        "ready"
    );
    let response = core.request(
        &mut *connection,
        2,
        "operation.get",
        json!({"op_id": operation}),
    );
    let stored = &response["result"]["operation"];
    assert_eq!(stored["state"], "failed");
    assert_eq!(stored["error"]["code"], "interrupted");
    assert_eq!(stored["error"]["admitted"], true);
    assert_eq!(stored["error"]["details"]["phase"], "registering");
    assert_eq!(core.stop(&mut *connection)["code"], "shutting_down");
    let expected = [
        "endpoint.serving",
        "store.open",
        "processes.recover",
        "projects.reconcile",
        "operations.settle",
        "core.ready",
    ];
    let observed: Vec<_> = markers
        .0
        .lock()
        .unwrap()
        .iter()
        .copied()
        .take_while(|marker| *marker != "core.stopping")
        .filter(|marker| !matches!(*marker, "request.finished" | "git.recovery_unavailable"))
        .collect();
    assert_eq!(observed, expected);
}

#[test]
fn starting_endpoint_accepts_core_subscriptions_before_application_readiness() {
    use ade_platform::{BaseEnvironment, Environment, PlatformError, ShellInfo, Shells};
    use std::{ffi::OsStr, path::PathBuf, sync::mpsc, time::Duration};

    struct HeldEnvironment {
        delegate: Arc<dyn Shells>,
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Shells for HeldEnvironment {
        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.delegate.default_shell()
        }
        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.delegate.available()
        }
        fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
            self.entered.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            self.delegate.base_environment(refresh)
        }
        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<PathBuf, PlatformError> {
            self.delegate.resolve_program(name, env)
        }
    }

    let root = tempfile::tempdir().unwrap();
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let (entered, opening) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    platform.shells = Arc::new(HeldEnvironment {
        delegate: platform.shells,
        entered,
        release: Mutex::new(hold),
    });
    let mut core = Core::start(platform, machine.another_instance());
    opening.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut connection = core.connect();
    let hello = core.greet(&mut *connection);
    assert_eq!(hello["core"]["state"], "starting");
    let status = core.request(&mut *connection, 1, "core.status", json!({}));
    assert_eq!(status["result"]["core"]["state"], "starting");
    let unavailable = core.request(
        &mut *connection,
        2,
        "operation.get",
        json!({"op_id": Uuid::now_v7()}),
    );
    assert_eq!(unavailable["error"]["code"], "not_ready");
    assert_eq!(unavailable["error"]["admitted"], false);
    assert!(
        unavailable["error"]["details"]["retry_after_ms"]
            .as_u64()
            .is_some()
    );
    let subscribed = core.request(
        &mut *connection,
        3,
        "events.subscribe",
        json!({"topics": ["core"], "snapshot": true}),
    );
    assert_eq!(
        subscribed["result"]["snapshot"]["core"]["core"]["state"],
        "starting"
    );

    release.send(()).unwrap();
    let ready = core.read(&mut *connection);
    assert_eq!(ready["name"], "core.updated");
    assert_eq!(ready["data"]["core"]["state"], "ready");
    assert!(ready["ev"].as_u64().unwrap() > subscribed["result"]["cursor"]["ev"].as_u64().unwrap());
    let sub = &subscribed["result"]["sub"];
    assert_eq!(
        core.request(
            &mut *connection,
            4,
            "events.unsubscribe",
            json!({"sub": sub})
        )["ok"],
        true
    );
    assert_eq!(core.stop(&mut *connection)["code"], "shutting_down");
}

#[test]
fn foreign_store_leaves_status_and_environment_available_and_refuses_store_operations() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let state = &platform.paths.dirs().state;
    platform.paths.ensure_private_dir(state).unwrap();
    let path = state.join("ade.sqlite3");
    {
        let foreign = rusqlite::Connection::open(&path).unwrap();
        foreign
            .execute_batch(
                "CREATE TABLE foreign_data(value TEXT); INSERT INTO foreign_data VALUES ('keep');",
            )
            .unwrap();
    }
    let original = std::fs::read(&path).unwrap();
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    core.greet(&mut *connection);
    let status = core.wait_initialized(&mut *connection);
    assert_eq!(status["result"]["core"]["state"], "degraded");
    assert_eq!(status["result"]["store"]["state"], "foreign");
    let denied = core.request(
        &mut *connection,
        2,
        "operation.get",
        json!({"op_id": Uuid::now_v7()}),
    );
    assert_eq!(denied["error"]["code"], "store_unavailable");
    assert_eq!(denied["error"]["details"]["state"], "foreign");
    assert_eq!(
        core.request(&mut *connection, 3, "core.reload_environment", json!({}))["ok"],
        true
    );
    assert_eq!(core.stop(&mut *connection)["code"], "shutting_down");
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn internal_worktree_unlock_receipts_are_invisible_to_clients() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let unlock = Uuid::now_v7();
    let remove = Uuid::now_v7();
    {
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let epoch = Uuid::now_v7().to_string();
        for (id, op) in [(unlock, "worktree.unlock"), (remove, "worktree.remove")] {
            let request = OperationRequest {
                op_id: id,
                op: op.into(),
                args_hash: hash_arguments(json!({}).as_object().unwrap()).unwrap(),
                target: None,
                scope: OperationScope::default(),
                principal: Principal {
                    kind: PrincipalKind::Owner,
                    via: AuthScheme::Peer,
                    role_id: None,
                    project_id: None,
                    generation: None,
                    device_id: None,
                    set: None,
                    session: None,
                },
                core_instance: epoch.clone(),
            };
            let progress = OperationProgress {
                phase: Some("removing".into()),
                plan: None,
                trees: Vec::new(),
                unit_kind: None,
                survivors: Survivors::None,
            };
            assert_eq!(
                store
                    .admit(
                        &request,
                        &progress,
                        chrono::Utc::now().timestamp_millis(),
                        &[],
                    )
                    .unwrap(),
                Admission::Admitted
            );
        }
    }

    let mut core = Core::start(platform, machine.another_instance());
    let mut socket = core.connect();
    let hello = core.greet(&mut *socket);
    assert_eq!(
        core.wait_initialized(&mut *socket)["result"]["core"]["state"],
        "ready"
    );
    let hidden = core.request(&mut *socket, 2, "operation.get", json!({"op_id": unlock}));
    let mut missing = core.request(
        &mut *socket,
        3,
        "operation.get",
        json!({"op_id": Uuid::now_v7()}),
    );
    assert_eq!(missing["error"]["code"], "not_found");
    assert_eq!(missing["error"]["details"]["kind"], "operation");
    missing["error"]["details"]["id"] = json!(unlock);
    assert_eq!(hidden["error"], missing["error"]);

    let snapshot = core.request(
        &mut *socket,
        4,
        "events.subscribe",
        json!({"topics": ["operations"], "snapshot": true}),
    );
    let operations = snapshot["result"]["snapshot"]["operations"]
        .as_array()
        .unwrap();
    assert_eq!(operations.len(), 1, "{operations:?}");
    assert_eq!(operations[0]["op_id"], json!(remove));
    assert_eq!(operations[0]["state"], "running");

    let replay = core.request(
        &mut *socket,
        5,
        "events.subscribe",
        json!({"topics": ["core", "operations"], "cursor": {
            "epoch": hello["core"]["instance_id"], "ev": 0
        }}),
    );
    assert_eq!(replay["ok"], true);
    let ready = core.read(&mut *socket);
    assert_eq!(ready["name"], "core.updated");
    assert_eq!(ready["data"]["core"]["state"], "ready");
    assert_eq!(
        core.request(&mut *socket, 6, "core.status", json!({}))["ok"],
        true
    );
    let subscription = &replay["result"]["sub"];
    assert_eq!(
        core.request(
            &mut *socket,
            7,
            "events.unsubscribe",
            json!({"sub": subscription}),
        )["ok"],
        true
    );
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}
