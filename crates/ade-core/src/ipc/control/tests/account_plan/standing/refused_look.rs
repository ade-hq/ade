//! A look at the dialogue that the store refused loses nothing of what its client said (ADE-918).
use super::*;

const REFUSED: &str = "adapter.update_failed";

/// Event: an agent in the dialogue meets its limit while another program holds the database. The
/// client names the reset once, in its stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_told_beside_a_held_store_is_stored_with_its_reset() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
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
    let peer = verified_claude(&core, &terminal, &launch, false).await;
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
    wait("the turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;

    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let before = traced(&core, REFUSED);
    let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
    let window = json!({"status": "rejected", "resetsAt": reset / 1_000});
    refuse
        .send(json!({"status": "rejected", "rateLimitType": "five_hour",
            "resetsAt": reset / 1_000, "isUsingOverage": false,
            "unifiedWindows": {"five_hour": window}}))
        .unwrap();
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
