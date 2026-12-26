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
