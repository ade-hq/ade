use super::*;

fn project(owner: &mut Owner, root: &Root) -> String {
    let repo = root.temp.path().join("projects/wait");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    owner.call(
        "project.register",
        json!({"path":repo, "key":"wait"}),
        Some(Uuid::now_v7()),
    )["project"]["id"]
        .as_str()
        .unwrap()
        .into()
}

pub(super) fn in_delegated_scope(test: &str) -> bool {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "the CLI fixture delegates a cgroup to the test child through Linux systemd",
        );
        return false;
    }
    const IN_SCOPE: &str = "ADE_CLI_WAIT_TEST_SCOPE";
    if std::env::var_os(IN_SCOPE).is_some() {
        return true;
    }
    let uid = result(Command::new("id").arg("-u"), 0);
    let runtime = format!("/run/user/{}", String::from_utf8_lossy(&uid.stdout).trim());
    let status = Command::new("systemd-run")
        .args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
            "--",
        ])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={runtime}/bus"),
        )
        .env(IN_SCOPE, "1")
        .status()
        .unwrap();
    assert!(status.success(), "delegated CLI test: {status}");
    false
}

#[test]
fn terminal_wait_cli_deadline_and_ended_result() {
    if !in_delegated_scope("waiting::terminal_wait_cli_deadline_and_ended_result") {
        return;
    }
    let root = Root::new();
    let executable = Path::new(CORE);
    let core = root.core(executable);
    let mut owner = core.owner();
    let project = project(&mut owner, &root);
    let live = shell(&mut owner, &project, "read -r line", 80, 24);
    let args = [
        "--project",
        "wait",
        "--json",
        "terminal",
        "wait",
        &live,
        "--until",
        "ended",
        "--timeout",
        "0",
    ];
    let timed = result(&mut root.cli(executable, &args), 4);
    let reply = read_json(&timed.stdout);
    assert_eq!(reply["met"], json!([]));
    assert_eq!(reply["tabs"][0]["terminal_id"], live);
    assert_eq!(reply["tabs"][0]["state"], "running");

    let finished = shell(&mut owner, &project, "exit 0", 80, 24);
    let args = [
        "--project",
        "wait",
        "--json",
        "terminal",
        "wait",
        &live,
        &finished,
        "--until",
        "ended",
        "--timeout",
        "5",
    ];
    let completed = read_json(&result(&mut root.cli(executable, &args), 0).stdout);
    assert_eq!(completed["met"].as_array().unwrap().len(), 1);
    assert_eq!(completed["met"][0]["terminal_id"], finished);
    assert_eq!(completed["met"][0]["condition"], "ended");
    assert_eq!(completed["tabs"].as_array().unwrap().len(), 2);
}

#[test]
fn terminal_wait_reports_an_ended_generation_before_the_requested_condition() {
    if !in_delegated_scope(
        "waiting::terminal_wait_reports_an_ended_generation_before_the_requested_condition",
    ) {
        return;
    }
    let root = Root::new();
    let executable = Path::new(CORE);
    let core = root.core(executable);
    let mut owner = core.owner();
    let project = project(&mut owner, &root);
    let finished = shell(&mut owner, &project, "exit 37", 80, 24);
    let ended = owner.call(
        "terminal.wait",
        json!({"watch": [{"terminal_id": finished}], "until": ["ended"], "wait_ms": 5000}),
        None,
    );
    assert_eq!(ended["met"][0]["condition"], "ended");
    for condition in ["brief_running", "turn_ended", "at_rest", "needs_owner"] {
        // A genuine deadline would return 4. The ended generation must return 1.
        let args = [
            "--project",
            "wait",
            "--json",
            "terminal",
            "wait",
            &finished,
            "--until",
            condition,
            "--timeout",
            "0",
        ];
        let output = result(&mut root.cli(executable, &args), 1);
        let reply = read_json(&output.stdout);
        let event = &reply["met"][0];
        assert_eq!(reply["met"].as_array().unwrap().len(), 1);
        assert_eq!(event["terminal_id"], finished);
        assert_eq!(event["generation"], ended["met"][0]["generation"]);
        assert_eq!(event["condition"], "ended");
        assert_eq!(event["exit_status"]["code"], 37);
    }
    let args = [
        "--project",
        "wait",
        "terminal",
        "wait",
        &finished,
        "--until",
        "brief_running",
        "--timeout",
        "0",
    ];
    let output = result(&mut root.cli(executable, &args), 1);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "Agent ended before this happened: brief_running (exit code 37)\n"
    );
}

#[test]
fn terminal_wait_reports_a_generation_that_ends_during_the_wait() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out("qualified on Linux only, not checked on macOS yet");
        return;
    }
    let root = Root::new();
    let runtime = runtime();
    let guard = root.platform.lifetime.acquire_instance().unwrap();
    let mut listener = {
        let _enter = runtime.enter();
        root.platform.ipc.bind(&guard).unwrap()
    };
    let terminal = Uuid::now_v7().to_string();
    let args = [
        "--project",
        "wait",
        "--json",
        "terminal",
        "wait",
        &terminal,
        "--until",
        "brief_running",
        "--timeout",
        "60",
    ];
    let mut child = root
        .cli(Path::new(CORE), &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stream = runtime
        .block_on(async { timeout(BOUND, listener.accept()).await })
        .unwrap()
        .unwrap()
        .stream;
    let mut server = Owner {
        stream,
        runtime,
        id: 0,
    };
    let at = "2026-12-31T00:00:00Z";
    assert_eq!(server.receive()["t"], "hello");
    server.send(&json!({
        "t":"welcome","protocol":1,
        "core":{"version":"1","instance_id":Uuid::now_v7(),"boot":"fixture",
            "state":"ready","started_at":at},
        "features":["control"],"limits":ade_core::ipc::default_limits(),
        "principal":{"kind":"cli","via":"cli-approval"},"grants":[],
    }));
    let running = json!({"id":terminal,"generation":1,"state":"running"});
    let no_event = json!({"as_of":at,"met":[],"tabs":[{
        "terminal_id":terminal,"generation":1,"state":"running"
    }]});
    for (op, reply) in [
        (
            "project.list",
            json!({"projects":[{"id":Uuid::now_v7(),"key":"wait"}]}),
        ),
        ("terminal.list", json!({"terminals":[running]})),
        ("terminal.wait", no_event),
    ] {
        let request = server.receive();
        assert_eq!(request["op"], op);
        if op == "terminal.wait" {
            assert_eq!(request["args"]["wait_ms"], 0);
        }
        server.send(&json!({"t":"res","id":request["id"],"ev":0,"ok":true,"result":reply}));
    }

    // Deliver the end only after the CLI has opened a blocking wait on the running generation.
    let request = server.receive();
    assert_eq!(request["op"], "terminal.wait");
    assert!(request["args"]["wait_ms"].as_u64().unwrap() > 0);
    assert_eq!(request["args"]["watch"][0]["terminal_id"], terminal);
    assert_eq!(request["args"]["watch"][0]["generation"], 1);
    assert_eq!(request["args"]["until"], json!(["brief_running", "ended"]));
    assert!(child.try_wait().unwrap().is_none());
    let ended = json!({"terminal_id":terminal,"generation":1,"condition":"ended","at":at});
    server.send(&json!({"t":"res","id":request["id"],"ev":0,"ok":true,"result":{
        "as_of":at,"met":[ended],"tabs":[{"terminal_id":terminal,"generation":1,"state":"exited"}]
    }}));
    let request = server.receive();
    assert_eq!(request["op"], "terminal.list");
    let status = json!({"kind":"unix_code","code":37});
    server.send(
        &json!({"t":"res","id":request["id"],"ev":0,"ok":true,"result":{
            "terminals":[{"id":terminal,"generation":1,"state":"exited","exit":{"status":status}}]
        }}),
    );
    drop(server);

    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut ended = ended;
    ended["exit_status"] = status;
    assert_eq!(read_json(&output.stdout)["met"], json!([ended]));
}

#[test]
fn terminal_wait_cli_limit_reset_output() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out("qualified on Linux only, not checked on macOS yet");
        return;
    }
    let [past, future, unknown] = std::array::from_fn(|_| Uuid::now_v7().to_string());
    let ids = [past.as_str(), future.as_str(), unknown.as_str()];
    let as_of = "2026-12-27T20:00:00Z";
    let offset = "+07:00";
    let snapshot = json!({
        "as_of": as_of,
        "met": ids.map(|id| json!({
            "terminal_id": id, "generation": 1, "condition": "needs_owner", "at": as_of,
        })),
        "tabs": [
            {"terminal_id":past,"agent_state":"at_limit","limit":{"resets_at":"2026-12-27T16:59:00Z"}},
            {"terminal_id":future,"agent_state":"at_limit","limit":{"resets_at":"2026-12-27T23:00:00Z"}},
            {"terminal_id":unknown,"agent_state":"at_limit","limit":{"resets_at":null}},
        ],
    });
    let output = cli_wait_output(&ids, "needs_owner", snapshot);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        format!(
            "{past} generation 1: needs_owner at {as_of}\n  The limit reset time has passed (2026-12-27 23:59:00 {offset})\n\
             {future} generation 1: needs_owner at {as_of}\n  Limit resets at 06:00:00 {offset}\n\
             {unknown} generation 1: needs_owner at {as_of}\n  The limit reset time is unknown\n"
        )
    );
}

#[test]
fn terminal_wait_cli_an_ended_agent_has_no_limit_reset_advice() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out("qualified on Linux only, not checked on macOS yet");
        return;
    }
    let terminal = Uuid::now_v7().to_string();
    let as_of = "2026-12-27T20:00:00Z";
    let snapshot = json!({
        "as_of": as_of,
        "met": [{"terminal_id":terminal,"generation":1,"condition":"ended","at":as_of}],
        "tabs": [{"terminal_id":terminal,"state":"exited","agent_state":"at_limit",
            "limit":{"resets_at":null}}],
    });
    let output = cli_wait_output(&[&terminal], "ended,needs_owner", snapshot);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        format!("{terminal} generation 1: ended at {as_of}\n")
    );
}

fn cli_wait_output(ids: &[&str], until: &str, snapshot: Value) -> Vec<u8> {
    let root = Root::new();
    let runtime = runtime();
    let guard = root.platform.lifetime.acquire_instance().unwrap();
    let mut listener = {
        let _enter = runtime.enter();
        root.platform.ipc.bind(&guard).unwrap()
    };
    let mut args = vec!["--project", "wait", "terminal", "wait"];
    args.extend_from_slice(ids);
    args.extend(["--until", until, "--timeout", "0"]);
    let child = root
        .cli(Path::new(CORE), &args)
        .env("TZ", "Asia/Bangkok")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stream = runtime
        .block_on(async { timeout(BOUND, listener.accept()).await })
        .unwrap()
        .unwrap()
        .stream;
    let mut server = Owner {
        stream,
        runtime,
        id: 0,
    };
    assert_eq!(server.receive()["t"], "hello");
    server.send(&json!({
        "t":"welcome","protocol":1,
        "core":{"version":"1","instance_id":Uuid::now_v7(),"boot":"fixture",
            "state":"ready","started_at":snapshot["as_of"]},
        "features":["control"],"limits":ade_core::ipc::default_limits(),
        "principal":{"kind":"cli","via":"cli-approval"},"grants":[],
    }));
    for (op, reply) in [
        (
            "project.list",
            json!({"projects":[{"id":Uuid::now_v7(),"key":"wait"}]}),
        ),
        (
            "terminal.list",
            json!({"terminals":ids.iter().map(|id| json!({"id":id,"generation":1})).collect::<Vec<_>>()}),
        ),
        ("terminal.wait", snapshot),
    ] {
        let request = server.receive();
        assert_eq!(request["op"], op);
        server.send(&json!({"t":"res","id":request["id"],"ev":0,"ok":true,"result":reply}));
    }
    drop(server);
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn all_256_waits_release_the_dispatcher_and_receive_ordered_stop() {
    if !in_delegated_scope("waiting::all_256_waits_release_the_dispatcher_and_receive_ordered_stop")
    {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let project = project(&mut owner, &root);
    let tab = shell(&mut owner, &project, "read -r line", 80, 24);
    let probe = owner.call(
        "terminal.wait",
        json!({"watch":[{"terminal_id":tab}], "until":["ended"], "wait_ms":0}),
        None,
    );
    assert_eq!(probe["met"], json!([]));
    assert_eq!(probe["tabs"][0]["state"], "running");
    let mut waiters: Vec<_> = [63_u32, 63, 63, 63, 4]
        .into_iter()
        .map(|count| (core.owner(), count))
        .collect();
    let threads = || {
        fs::read_dir(format!("/proc/{}/task", core.child.id()))
            .unwrap()
            .count()
    };
    let baseline = threads();
    let input = json!({"watch":[{"terminal_id":tab}], "until":["ended"], "wait_ms":60000});
    for (waiter, count) in &mut waiters {
        for id in 100..100 + *count {
            waiter.send(&json!({"t":"req","id":id,"op":"terminal.wait","args":input}));
        }
        // A request on the same sequential lane can pass every pending wait.
        waiter.send(&json!({"t":"req","id":99,"op":"core.status","args":{}}));
        let status = waiter.receive();
        assert_eq!(status["id"], 99, "{status}");
        assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    }
    owner.send(&json!({"t":"req","id":99,"op":"terminal.wait","args":input}));
    let overflow = owner.receive();
    assert_eq!(overflow["id"], 99);
    assert_eq!(overflow["error"]["code"], "too_many_requests");
    assert_eq!(overflow["error"]["details"]["limit"], 256);
    assert!(threads() < baseline + 32, "waits should be parked as tasks");

    let lifetime = root.platform.lifetime.clone();
    let stopping = thread::spawn(move || lifetime.stop(BOUND).unwrap());
    for (mut waiter, count) in waiters {
        let mut ids = Vec::new();
        for _ in 0..count {
            let response = waiter.receive();
            assert_eq!(response["t"], "res", "{response}");
            assert_eq!(response["error"]["code"], "shutting_down", "{response}");
            ids.push(response["id"].as_u64().unwrap());
        }
        ids.sort_unstable();
        assert_eq!(ids, (100..100 + u64::from(count)).collect::<Vec<_>>());
    }
    stopping.join().unwrap();
}
