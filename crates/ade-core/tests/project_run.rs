mod service_helpers;

use std::{
    fs,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use ade_core::{
    store::{Change, ProjectRecord, Store},
    wire::projects::{ProjectOrigin, ProjectState},
};
use ade_platform::fake::{FakeConfig, platform};
use serde_json::json;
use service_helpers::{Core, hello};
use uuid::Uuid;

#[test]
fn project_run_requires_current_consent_and_records_shell_failure() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let project_id = Uuid::now_v7().to_string();
    let project_dir = root.path().join("reverie");
    let common_dir = project_dir.join(".git");
    fs::create_dir_all(&common_dir).unwrap();
    let shell = platform.shells.default_shell().unwrap().program;
    fs::create_dir_all(shell.parent().unwrap()).unwrap();
    fs::write(&shell, "").unwrap();
    let (started, child) = mpsc::channel();
    machine.register_program(
        &shell,
        Arc::new(move |process, args| {
            let _ = started.send(args);
            let _ = process.write_out(b"project build failed\r\n");
            process.exit(7);
        }),
    );
    {
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let at = chrono::Utc::now().timestamp_millis();
        store
            .apply(&[Change::PutProject(&ProjectRecord {
                id: project_id.clone(),
                key: "reverie".into(),
                name: "Reverie".into(),
                path: project_dir.to_string_lossy().into_owned(),
                canonical_path: paths.canonicalize(&project_dir).unwrap(),
                file_id: paths.file_id(&project_dir).unwrap(),
                common_dir: paths.canonicalize(&common_dir).unwrap(),
                common_dir_file_id: paths.file_id(&common_dir).unwrap(),
                default_branch: Some("main".into()),
                state: ProjectState::Ok,
                origin: ProjectOrigin::Local,
                added_at: at,
                updated_at: at,
                removed_at: None,
            })])
            .unwrap();
    }

    let mut core = Core::start(platform, machine.another_instance());
    {
        let mut previous_client = core.connect();
        core.greet(&mut *previous_client);
        let reply = core.request(
            &mut *previous_client,
            2,
            "project.run.show",
            json!({"project_id": project_id}),
        );
        assert_eq!(reply["error"]["code"], "unsupported");
    }
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["project_run"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], json!(["project_run"]));
    core.wait_initialized(&mut *stream);

    let mut id = 2;
    let mut request = |op, mut args: serde_json::Value| {
        id += 1;
        if let Some(op_id) = args.as_object_mut().unwrap().remove("op_id") {
            core.write(
                &mut *stream,
                &json!({
                    "t": "req", "id": id, "op": op, "args": args, "op_id": op_id
                }),
            );
            let reply = core.read(&mut *stream);
            assert_eq!(reply["id"], id, "{reply}");
            reply
        } else {
            core.request(&mut *stream, id, op, args)
        }
    };
    let project = json!({ "project_id": project_id });
    let show = "project.run.show";
    assert!(request(show, project.clone())["result"]["binding"].is_null());
    let command = "echo 'two words'; exit 7";
    assert_eq!(
        request(
            "project.run.set",
            json!({
                "op_id": Uuid::now_v7(), "project_id": project_id, "label": "Build",
                "command": command, "checkout": { "kind": "main" }
            })
        )["ok"],
        true
    );
    let saved = request(show, project.clone());
    let binding = &saved["result"]["binding"];
    assert_eq!(binding["command"], command);
    assert_eq!(binding["confirmed"], false);
    let op_id = Uuid::now_v7();
    let mut start_args = json!({
        "op_id": op_id, "project_id": project_id, "revision": binding["revision"]
    });
    let start = "project.run.start";
    let rejected = request(start, start_args.clone());
    assert_eq!(rejected["error"]["details"]["reason"], "run_confirmation");
    assert!(child.try_recv().is_err());

    start_args["confirm"] = binding["terms"].clone();
    let accepted = request(start, start_args.clone());
    assert_eq!(accepted["ok"], true, "{accepted}");
    let terminal = &accepted["result"]["terminal"];
    assert_eq!(terminal["project_id"], project_id);
    assert!(terminal.get("agent").is_none_or(serde_json::Value::is_null));
    assert_eq!(terminal["cwd"], binding["terms"]["cwd"]);
    let args = child.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(args, ["-c", command]);

    let bound = Instant::now() + Duration::from_secs(5);
    loop {
        let status = request(show, project.clone());
        if status["result"]["run"]["state"] == "failed" {
            assert_eq!(status["result"]["run"]["exit_code"], 7);
            assert_eq!(status["result"]["run"]["delivery"], "offline");
            assert_eq!(status["result"]["binding"]["confirmed"], true);
            break;
        }
        assert!(Instant::now() < bound, "{status}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let replay = request(start, start_args);
    assert_eq!(replay["result"]["terminal"]["id"], terminal["id"]);
    assert!(child.try_recv().is_err());
    core.stop(&mut *stream);
}
