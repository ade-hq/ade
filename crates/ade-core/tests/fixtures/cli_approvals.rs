use super::*;

const SESSION: &str = "control-lead";

use super::waiting::in_delegated_scope as delegated;

pub(super) fn project(root: &Root, owner: &mut Owner, key: &str) -> (PathBuf, Value) {
    let repo = root.temp.path().join("projects").join(key);
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(
        &repo,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Fixture",
        ],
    );
    let id = owner.call(
        "project.register",
        json!({"path":repo,"key":key}),
        Some(Uuid::now_v7()),
    )["project"]["id"]
        .clone();
    (repo, id)
}

fn cli_connection(root: &Root) -> Owner {
    session_connection(root, None)
}

fn session_connection(root: &Root, proof: Option<&str>) -> Owner {
    let runtime = runtime();
    let stream = runtime
        .block_on(root.platform.ipc.connect(BOUND))
        .unwrap()
        .stream;
    let mut connection = Owner {
        stream,
        runtime,
        id: 0,
    };
    let mut auth = json!({"scheme":"cli-approval"});
    if let Some(proof) = proof {
        auth["proof"] = json!(proof);
    }
    connection.send(&json!({"t":"hello","protocol":{"versions":[1]},
        "client":{"name":"ade-test","version":"1"},
        "features":["agents","accounts","control"], "auth":auth}));
    assert_eq!(connection.receive()["t"], "welcome");
    connection
}

fn send(client: &mut Owner, op: &str, args: &Value, approval: Option<&Value>) -> Value {
    client.id += 1;
    let mut request = json!({"t":"req","id":client.id,"op":op,"args":args});
    if op == "worktree.remove" {
        request["op_id"] = json!(Uuid::now_v7());
    }
    if let Some(id) = approval {
        request["approval"] = json!({"approval_id":id});
    }
    client.send(&request);
    let response = client.receive();
    assert_eq!(response["id"], client.id);
    response
}

pub(super) fn decision(owner: &mut Owner, id: &Value, decision: &str) {
    owner.call(
        "control.approval.decide",
        json!({"approval_id":id,"decision":decision}),
        None,
    );
}

pub(super) fn pending(owner: &mut Owner, project: &Value) -> Value {
    poll(|| {
        owner.call("control.approval.list", json!({"project_id":project}), None)["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|card| card["state"] == "pending")
            .cloned()
    })
}

fn session_command(root: &Root, timeout: &str) -> Command {
    root.cli(
        Path::new(CORE),
        &[
            "session",
            "open",
            SESSION,
            "--project",
            "alpha",
            "--set",
            "lead",
            "--timeout",
            timeout,
            "--json",
        ],
    )
}

pub(super) fn complete_open(root: &Root, owner: &mut Owner, project: &Value) -> (Value, Value) {
    let child = session_command(root, "5")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(owner, project);
    decision(owner, &card["id"], "approve");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "session command failed");
    let reply = read_json(&output.stdout);
    assert!(reply.get("proof").is_none());
    assert_eq!(reply["session"]["name"], SESSION);
    assert_eq!(reply["session"]["project_id"], *project);
    (reply["session"].clone(), card)
}

#[test]
fn session_approval_reuses_the_card_and_persists_only_a_private_proof() {
    if !delegated("approvals::session_approval_reuses_the_card_and_persists_only_a_private_proof") {
        return;
    }
    let root = Root::new();
    let trace = root.temp.path().join("approval-trace.jsonl");
    let core = root.core_with_trace(Path::new(CORE), Some(&trace));
    let mut owner = core.owner();
    let mut observer = core.owner();
    observer.call("events.subscribe", json!({"topics":["control"]}), None);
    let (_, project_id) = project(&root, &mut owner, "alpha");
    project(&root, &mut owner, "beta");

    let timed = result(&mut session_command(&root, "0"), 6);
    let needle = pending(&mut owner, &project_id);
    assert!(String::from_utf8_lossy(&timed.stderr).contains(needle["id"].as_str().unwrap()));
    assert!(
        needle["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("cli_session"))
    );
    let (_, card) = complete_open(&root, &mut owner, &project_id);
    assert_eq!(card["id"], needle["id"]);

    let proof_path = root.platform.paths.dirs().state.join("cli").join(SESSION);
    let proof = fs::read_to_string(&proof_path).unwrap();
    assert_eq!(
        ade_platform::fixture_fs::file_mode(&proof_path).unwrap(),
        0o600
    );
    let context = &["--session", SESSION, "context", "--json"];
    let cli = Path::new(CORE);
    assert_eq!(
        read_json(&result(&mut root.cli(cli, context), 0).stdout)["project"]["id"],
        project_id
    );
    result(
        &mut root.cli(
            cli,
            &[
                "--session",
                SESSION,
                "--project",
                "beta",
                "worktree",
                "list",
            ],
        ),
        2,
    );
    let mut bound = session_connection(&root, Some(&proof));
    let opened_event = loop {
        let event = observer.receive();
        assert_eq!(event["t"], "evt", "{event}");
        if event["name"] == "control.session.updated" {
            break event;
        }
    };
    assert_eq!(opened_event["data"]["ended"], false);
    assert_eq!(opened_event["data"]["session"]["name"], SESSION);
    assert!(
        !opened_event.to_string().contains(&proof),
        "event carried a proof"
    );
    let (replaced, replacement) = complete_open(&root, &mut owner, &project_id);
    assert!(replacement["subject"]["replaces"]["created_at"].is_string());
    assert_eq!(replacement["subject"]["replaces"]["open_tasks"], 0);
    let bye = bound.receive();
    assert_eq!(bye["code"], "capability_revoked");
    let current = fs::read_to_string(&proof_path).unwrap();
    assert!(current != proof, "replacement must rotate the proof");
    fs::write(&proof_path, &proof).unwrap();
    result(&mut root.cli(cli, context), 3);
    fs::write(&proof_path, &current).unwrap();

    let db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    let receipt_count: u32 = db
        .query_row(
            "SELECT count(*) FROM operations WHERE op = 'control.session.open'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(receipt_count, 0);
    drop(db);
    drop(owner);
    drop(core);
    let logged = fs::read_to_string(&trace).unwrap();
    assert!(logged.contains("control.approval"));
    assert!(!logged.contains(&proof), "trace carried a proof");
    assert!(
        !logged.contains(&current),
        "trace carried a replacement proof"
    );

    let core = root.core(cli);
    let mut owner = core.owner();
    result(&mut root.cli(cli, context), 0);
    let sessions = owner.call("control.session.list", json!({}), None);
    assert_eq!(sessions["sessions"], json!([replaced]));
    assert!(sessions["sessions"][0].get("proof").is_none());
    owner.call("control.session.end", json!({"name":SESSION}), None);
    result(&mut root.cli(cli, context), 3);
}

#[test]
fn denied_cards_are_reused_and_expired_sessions_exit_three() {
    if !delegated("approvals::denied_cards_are_reused_and_expired_sessions_exit_three") {
        return;
    }
    let root = Root::new();
    let cli = Path::new(CORE);
    let core = root.core(cli);
    let mut owner = core.owner();
    let (_, project) = project(&root, &mut owner, "alpha");
    complete_open(&root, &mut owner, &project);
    let args = json!({"project_id":project,"name":"another","set":"lead"});
    let mut outside = cli_connection(&root);
    let first = send(&mut outside, "control.session.open", &args, None);
    assert_eq!(first["error"]["code"], "approval_required");
    let approval = &first["error"]["details"]["approval_id"];
    decision(&mut owner, approval, "deny");
    let repeated = send(&mut outside, "control.session.open", &args, None);
    assert_eq!(
        repeated["error"]["details"],
        json!({"approval_id":approval,"reason":"denied"})
    );

    // Advance the persisted deadline deterministically. The session and proof
    // themselves came through the full CLI and core flow above.
    let db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.execute(
        "UPDATE control_sessions SET expires_at = created_at WHERE name = ?1",
        [SESSION],
    )
    .unwrap();
    let failed = result(
        &mut root.cli(cli, &["--session", SESSION, "context", "--json"]),
        3,
    );
    assert_eq!(read_json(&failed.stderr)["code"], "session_expired");
}

const CONTEXT: &[&str] = &["--session", SESSION, "context", "--json"];

/// What `ade` answers a command of the session, and the command that it names.
fn told_to_open(root: &Root, what: &str) -> Vec<String> {
    let refused = result(&mut root.cli(Path::new(CORE), CONTEXT), 3);
    let message = read_json(&refused.stderr)["message"].clone();
    let command = format!("ade session open {SESSION} --project KEY --set SET");
    assert_eq!(message, format!("{what} with: {command}"));
    command
        .split(' ')
        .skip(1)
        .map(|word| match word {
            "KEY" => "alpha".into(),
            "SET" => "lead".into(),
            word => word.into(),
        })
        .collect()
}

/// The command that `ade` named opens the session once the owner allows it.
fn opens(root: &Root, owner: &mut Owner, project: &Value, command: &[String]) {
    let child = root
        .cli(Path::new(CORE), &["--json", "--timeout", "5"])
        .args(command)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(owner, project);
    decision(owner, &card["id"], "approve");
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    result(&mut root.cli(Path::new(CORE), CONTEXT), 0);
}

/// Event: a person closed a lead's session. The lead took "Authentication failed" for a missing
/// right and wrote a wrong rule into a brief.
#[test]
fn a_closed_session_says_so_and_opens_again_under_its_name() {
    if !delegated("approvals::a_closed_session_says_so_and_opens_again_under_its_name") {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let (_, project) = project(&root, &mut owner, "alpha");
    complete_open(&root, &mut owner, &project);
    owner.call("control.session.end", json!({"name":SESSION}), None);
    let what = "The session control-lead is closed or has run out, open it again";
    let command = told_to_open(&root, what);
    opens(&root, &mut owner, &project, &command);
}

/// The row of an expired session stays for 30 days, and its name is free.
#[test]
fn an_expired_session_says_so_and_opens_again_under_its_name() {
    if !delegated("approvals::an_expired_session_says_so_and_opens_again_under_its_name") {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let (_, project) = project(&root, &mut owner, "alpha");
    complete_open(&root, &mut owner, &project);
    let db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    let ran_out = "UPDATE control_sessions SET expires_at = created_at WHERE name = ?1";
    assert_eq!(db.execute(ran_out, [SESSION]).unwrap(), 1);
    drop(db);
    let what = "The session control-lead is closed or has run out, open it again";
    let command = told_to_open(&root, what);
    opens(&root, &mut owner, &project, &command);
}

/// A role inside ADE did not open its capability, so there the core's words stay.
#[test]
fn a_session_that_was_never_opened_says_so_and_a_role_keeps_the_cores_words() {
    if !delegated(
        "approvals::a_session_that_was_never_opened_says_so_and_a_role_keeps_the_cores_words",
    ) {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    // Ready first: the first command needs no core, so its failure would drop one that still
    // starts, and that drop has no end.
    let _owner = core.owner();
    told_to_open(&root, "There is no session control-lead here, open it");

    let capability = root.temp.path().join("capability");
    fs::write(&capability, STANDARD.encode([7; 32])).unwrap();
    let refused = result(
        root.cli(Path::new(CORE), &["context", "--json"])
            .env("ADE_CONTROL_FILE", &capability),
        3,
    );
    assert_eq!(
        read_json(&refused.stderr)["message"],
        "Authentication failed"
    );
}

#[test]
fn worktree_confirmation_needs_one_matching_approval_and_no_receipt_when_refused() {
    if !delegated(
        "approvals::worktree_confirmation_needs_one_matching_approval_and_no_receipt_when_refused",
    ) {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let (repo, project) = project(&root, &mut owner, "alpha");
    let tree = root.temp.path().join("external");
    git(
        &repo,
        &["worktree", "add", "--detach", tree.to_str().unwrap()],
    );
    fs::write(repo.join(".git/info/exclude"), "scratch/\n").unwrap();
    fs::create_dir(tree.join("scratch")).unwrap();
    fs::write(tree.join("scratch/item"), "fixture").unwrap();
    let list = owner.call("worktree.list", json!({"project_id":project}), None);
    let id = list["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|worktree| worktree["location"] == "external")
        .unwrap()["id"]
        .clone();
    let mut outside = cli_connection(&root);
    let mut args = json!({"worktree_id":id,"confirm_external":true});
    let ignored = send(&mut outside, "worktree.remove", &args, None);
    assert_eq!(ignored["error"]["code"], "worktree_has_ignored");
    assert_eq!(ignored["error"]["admitted"], false);
    assert_eq!(
        owner.call("control.approval.list", json!({}), None)["approvals"],
        json!([])
    );
    args["ignored_digest"] = ignored["error"]["details"]["digest"].clone();
    let first = send(&mut outside, "worktree.remove", &args, None);
    let second = send(&mut outside, "worktree.remove", &args, None);
    assert_eq!(first["error"]["code"], "approval_required");
    assert_eq!(first["error"]["details"], second["error"]["details"]);
    let details = &first["error"]["details"];
    for reason in ["cli_write", "external_worktree", "ignored_files"] {
        assert!(
            details["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!(reason))
        );
    }
    let id = &details["approval_id"];
    decision(&mut owner, id, "approve");
    let changed = send(
        &mut outside,
        "worktree.remove",
        &json!({
            "worktree_id":args["worktree_id"],"confirm_external":true
        }),
        Some(id),
    );
    assert_eq!(changed["error"]["details"]["reason"], "mismatch");
    let done = send(&mut outside, "worktree.remove", &args, Some(id));
    assert_eq!(done["ok"], true, "{done}");
    assert!(!tree.exists());
    let used = send(&mut outside, "worktree.remove", &args, Some(id));
    assert_eq!(used["error"]["details"]["reason"], "used");
}

#[test]
fn owner_can_remove_a_worktree_after_its_confirmed_ignored_files_disappear() {
    if !delegated(
        "approvals::owner_can_remove_a_worktree_after_its_confirmed_ignored_files_disappear",
    ) {
        return;
    }
    let root = Root::new();
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let (repo, project) = project(&root, &mut owner, "alpha");
    let tree = root.temp.path().join("external");
    git(
        &repo,
        &["worktree", "add", "--detach", tree.to_str().unwrap()],
    );
    fs::write(repo.join(".git/info/exclude"), "scratch\n").unwrap();
    let ignored_file = tree.join("scratch");
    fs::write(&ignored_file, "fixture").unwrap();
    let list = owner.call("worktree.list", json!({"project_id":project}), None);
    let row = list["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|worktree| worktree["location"] == "external")
        .unwrap();
    let mut args = json!({"worktree_id":row["id"],"confirm_external":true});
    let ignored = send(&mut owner, "worktree.remove", &args, None);
    assert_eq!(ignored["error"]["code"], "worktree_has_ignored");
    assert_eq!(ignored["error"]["admitted"], true);
    assert_eq!(ignored["error"]["details"]["count"], 1);
    args["ignored_digest"] = ignored["error"]["details"]["digest"].clone();
    fs::remove_file(ignored_file).unwrap();

    let removed = send(&mut owner, "worktree.remove", &args, None);
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(!tree.exists());
}
