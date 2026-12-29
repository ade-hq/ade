//! What an agent says of its limit counts although the store refuses it for a moment (ADE-918).
use super::*;
use crate::pty::tests_hook;

const REFUSED: &str = "adapter.update_failed";

/// A worker in the dialogue on the first account, at work on its first turn. What is then sent is what
/// the client says of its limits, and that refuses the turn.
async fn at_work(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
) -> (Role, mpsc::Sender<Value>) {
    let (refuse, refusals) = mpsc::channel();
    *dialogue.refusals.lock().unwrap() = Some(refusals);
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = dialogue.launch();
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let turn = json!({"terminal_id": role.terminal["id"], "expect_generation": 1, "action": {
        "kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f", "text": "Fix the build"}});
    ok(&owner.req("dialogue.turn", turn).await);
    wait("the message", || (dialogue.told() == 1).then_some(())).await;
    let prompt = json!({"prompt_id": "turn", "prompt": "Fix the build"});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the turn", || (role.state(core) == "running").then_some(())).await;
    (role, refuse)
}

/// The refusal at the five-hour window, which resets then.
fn used_up(reset: i64) -> Value {
    let window = json!({"status": "rejected", "resetsAt": reset / 1_000});
    json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": reset / 1_000,
        "isUsingOverage": false, "unifiedWindows": {"five_hour": window}})
}

/// Event: an agent in the dialogue meets its limit while another program holds the database. The
/// client names the reset once, in its stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_told_beside_a_held_store_is_stored_with_its_reset() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let (mut role, refuse) = at_work(&core, &mut owner, &pair, &dialogue).await;

    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let before = traced(&core, REFUSED);
    let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
    refuse.send(used_up(reset)).unwrap();
    // The first look may have come before the client's line. The second comes a second after it.
    wait("a refused look", || {
        (traced(&core, REFUSED) > before).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1600)).await;
    held.execute_batch("ROLLBACK;").unwrap();

    let cut = json!({"prompt_id": "turn", "error": "rate_limit"});
    role.reports("StopFailure", cut).await;
    wait("the limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    // The look that was refused has been repeated by then.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let limit = adapter(&core, &role.terminal).unwrap()["binding"]["limit"].clone();
    assert_eq!(limit["resets_at"], timestamp(reset), "{limit}");
    *dialogue.refusals.lock().unwrap() = None;
}

/// Event: a person starts an agent again that stood at its limit, on an account that cannot be asked.
/// The first report of the session says both that it began and that it still stands there, and another
/// program takes the database between the two writes of that report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_start_was_refused_halfway_is_verified_and_still_at_its_limit() {
    const HELD_BACK: &str = "adapter.report.refused.store_unavailable";
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let (mut role, refuse) = at_work(&core, &mut owner, &pair, &dialogue).await;
    // What an organisation's server sent last: Claude Code is never asked for its limits there.
    fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
    let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
    refuse.send(used_up(reset)).unwrap();
    let cut = json!({"prompt_id": "turn", "error": "rate_limit"});
    role.reports("StopFailure", cut).await;
    *dialogue.refusals.lock().unwrap() = None;
    wait("the limit with its date", || {
        let limit = &adapter(&core, &role.terminal)?["binding"]["limit"];
        (limit["resets_at"] == timestamp(reset)).then_some(())
    })
    .await;
    super::resumed::stopped(&mut owner, &role).await;

    // Nobody starts an agent where the account is known to be full.
    five_hour(&core, &pair.first, (2, now() + 300 * MINUTE), now());
    let between = tests_hook::park_report_of(role.terminal["id"].as_str().unwrap());
    let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
        "grace_ms": 0});
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = ok(&answer)["terminal"].clone();
    let launch = dialogue.launch();
    assert_resume(&launch, &pair.first, &role.launch);
    let envelope = json!({"terminal": terminal});
    let mut proof = report(&envelope, &launch.session, &transcript(&launch));
    proof["args"]["payload"]["source"] = json!("resume");
    proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    let held = core.db();
    peer.send(&proof).await;
    assert!(between.parks_within(BOUND), "waiting for the first write");
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    between.open();
    wait("the report to be refused", || {
        (traced(&core, HELD_BACK) > 0).then_some(())
    })
    .await;
    held.execute_batch("ROLLBACK;").unwrap();

    // The tab takes it again a second later.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let binding = adapter(&core, &terminal).unwrap()["binding"].clone();
    assert_eq!(binding["session"]["verification"], "verified", "{binding}");
    assert_eq!(binding["state"], "at_limit", "{binding}");
    let reading = stored(&core, &pair.first);
    let windows = reading["windows"].as_array().unwrap();
    let full = windows.iter().find(|window| window["name"] == "five_hour");
    assert_eq!(full.unwrap()["used_percent"], 100, "{reading}");
}

/// Release SQLite once shutdown owns the generation. Check that the drain and
/// end appear together after the owed report has been replayed.
async fn stops_beside(core: &mut Core, held: Connection, role: &Role) {
    let tab = role.terminal["id"].as_str().unwrap();
    let before = tests_hook::park_at("before replay at orderly stop", tab);
    let writing = tests_hook::park_at("before the atomic orderly end", tab);
    let tab_id = tab.to_owned();
    let recorded = |db: &Connection, tab: &str| {
        db.query_row(
            "SELECT ended_at IS NOT NULL, (SELECT at_limit FROM recovery_drains
                WHERE terminal_id = ?1 AND generation = 1)
             FROM generations WHERE terminal_id = ?1 AND n = 1",
            [tab],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<bool>>(1)?)),
        )
        .unwrap()
    };
    let holder = thread::spawn(move || {
        assert!(before.parks_within(BOUND), "waiting for shutdown to replay");
        held.execute_batch("ROLLBACK;").unwrap();
        before.open();
        assert!(writing.parks_within(BOUND), "waiting for the atomic end");
        assert_eq!(recorded(&held, &tab_id), (false, None));
        writing.open();
        held
    });
    stop_core(core);
    let held = holder.join().unwrap();
    assert_eq!(recorded(&held, tab), (true, Some(true)));
    drop(held);

    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let next = core.machine.another_instance();
    let settings = core.program_files.as_deref();
    let (service, thread) = Core::serve(next, &bin, settings, core.without_program_files, None);
    core.service = service;
    core.thread = Some(thread);
    drop(core.owner().await);
}

fn recoveries(core: &Core) -> Vec<String> {
    let db = core.db();
    let mut causes = db.prepare("SELECT cause FROM recovery_episodes").unwrap();
    let causes = causes.query_map([], |row| row.get(0)).unwrap();
    causes.collect::<rusqlite::Result<_>>().unwrap()
}

/// Event: an agent meets its limit while another program holds the database, and adehq is updated.
/// The saved end and drain must include the refused limit, and startup must schedule reset recovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_met_its_limit_beside_a_held_store_comes_back_after_its_reset() {
    const HELD_BACK: &str = "adapter.report.refused.store_unavailable";
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let (project, account) = (&pair.project, &pair.first.id);
    let (started, launch) = core
        .launch(&mut owner, project, account, "worker", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    role.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the report to be refused", || {
        (traced(&core, HELD_BACK) > 0).then_some(())
    })
    .await;
    stops_beside(&mut core, held, &role).await;
    assert_eq!(recoveries(&core), ["reset"]);
}
