//! A look at the dialogue that the store refused loses nothing of what its client said (ADE-918).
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
