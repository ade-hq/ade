//! `ade` while another program holds the core's database.

use super::{
    approvals::{complete_open, decision, pending, project},
    waiting::in_delegated_scope as delegated,
    *,
};

const SESSION: &str = "control-lead";

/// A core that has stopped, and in its store a session of the project's lead.
fn stopped_core_with_a_session(root: &Root) {
    let core = root.core(Path::new(CORE));
    let mut owner = core.owner();
    let (_, project) = project(root, &mut owner, "alpha");
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
        None,
    );
    complete_open(root, &mut owner, &project);
}

/// Starts a core on the store that the returned connection keeps every other one out of.
fn start_on_a_held_store(root: &Root) -> (rusqlite::Connection, Core<'_>) {
    let store = root.platform.paths.dirs().state.join("ade.sqlite3");
    let held = rusqlite::Connection::open(store).unwrap();
    held.busy_timeout(BOUND).unwrap();
    held.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;")
        .unwrap();
    let core = root.core(Path::new(CORE));
    // A command gives an endpoint that is not there yet two seconds, less than a start may take.
    drop(
        runtime()
            .block_on(root.platform.ipc.connect(BOUND))
            .unwrap(),
    );
    (held, core)
}

fn session(root: &Root, name: &str, args: &[&str]) -> Command {
    let mut command = root.cli(Path::new(CORE), &["--session", name]);
    command.args(args);
    command
}

fn create(root: &Root, op_id: &str) -> Command {
    session(
        root,
        SESSION,
        &[
            "task", "create", "--title", "Held", "--kind", "research", "--op-id", op_id,
        ],
    )
}

fn titles(root: &Root) -> Vec<Value> {
    let listed = result(&mut session(root, SESSION, &["task", "list", "--json"]), 0);
    read_json(&listed.stdout)["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["title"].clone())
        .collect()
}

/// Event: the core starts while the previous one is still closing the database, and an agent runs
/// a command of its session at that moment.
#[test]
fn a_session_command_waits_for_a_held_store_and_then_runs() {
    if !delegated("held_store::a_session_command_waits_for_a_held_store_and_then_runs") {
        return;
    }
    let root = Root::new();
    stopped_core_with_a_session(&root);
    let (held, _core) = start_on_a_held_store(&root);
    let mut waiting = create(&root, &Uuid::now_v7().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_secs(1));
    let ended = waiting.try_wait().unwrap();
    drop(held);
    let output = waiting.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(ended.is_none(), "the command did not wait: {stderr}");
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(titles(&root), ["Held"]);
}

/// Event: the same, and a person's script writes to a project that it names, without a session.
#[test]
fn a_write_that_names_a_project_waits_for_a_held_store_and_runs_once() {
    if !delegated("held_store::a_write_that_names_a_project_waits_for_a_held_store_and_runs_once") {
        return;
    }
    let root = Root::new();
    stopped_core_with_a_session(&root);
    let (held, core) = start_on_a_held_store(&root);
    let words = ["worktree", "create", "first", "--project", "alpha"];
    let mut waiting = root
        .cli(Path::new(CORE), &words)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_secs(1));
    let ended = waiting.try_wait().unwrap();
    drop(held);
    if ended.is_none() {
        // The owner allows each write of a caller without a session.
        let mut owner = core.owner();
        let listed = owner.call("project.list", json!({}), None);
        let project = listed["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|project| project["key"] == "alpha")
            .unwrap()["id"]
            .clone();
        let card = pending(&mut owner, &project);
        decision(&mut owner, &card["id"], "approve");
    }
    let output = waiting.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(ended.is_none(), "the command did not wait: {stderr}");
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let listed = result(
        root.cli(Path::new(CORE), &["worktree", "list", "--json"])
            .args(["--project", "alpha"]),
        0,
    );
    let tasks: Vec<_> = read_json(&listed.stdout)["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["task"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(tasks, ["first"]);
}

/// Event: another program keeps the database open for longer than a core takes to close, and an
/// agent runs a writing command of its session.
#[test]
fn a_session_command_refused_for_a_held_store_has_not_run() {
    const STRANGER: &str = "stranger";
    if !delegated("held_store::a_session_command_refused_for_a_held_store_has_not_run") {
        return;
    }
    let root = Root::new();
    stopped_core_with_a_session(&root);
    let proofs = root.platform.paths.dirs().state.join("cli");
    fs::write(proofs.join(STRANGER), STANDARD.encode([7; 32])).unwrap();
    let (held, core) = start_on_a_held_store(&root);
    let op_id = Uuid::now_v7().to_string();

    // The whole text: a command that had sent its request would have printed its op_id first.
    let refused = result(&mut create(&root, &op_id), 1);
    let locked = "ade: store_unavailable: The store is unavailable\n\
        Another copy of adehq or another program is holding the database. \
        adehq opens it by itself once it is free; run the command again then.\n";
    assert_eq!(String::from_utf8_lossy(&refused.stderr), locked);
    let stranger = result(&mut session(&root, STRANGER, &["context"]), 1);
    assert_eq!(String::from_utf8_lossy(&stranger.stderr), locked);

    drop(held);
    drop(core.owner());
    let receipt = result(
        &mut session(&root, SESSION, &["operation", &op_id, "--json"]),
        1,
    );
    assert_eq!(cli_error(&receipt)["code"], "not_found");
    assert_eq!(titles(&root), Vec::<Value>::new());
    result(&mut create(&root, &op_id), 0);
    assert_eq!(titles(&root), ["Held"]);
    let stranger = result(&mut session(&root, STRANGER, &["context", "--json"]), 3);
    let refusal = cli_error(&stranger);
    assert_eq!(refusal["code"], "unauthenticated");
    assert_eq!(
        refusal["message"],
        "The session stranger is closed or has run out, open it again with: \
         ade session open stranger --project KEY --set SET"
    );
}
