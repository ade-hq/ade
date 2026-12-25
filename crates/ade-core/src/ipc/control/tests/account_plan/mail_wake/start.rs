//! What the start of an OpenCode role says beside the confirmed one (control.md 6.4), which is in
//! `open_code_start`.
use super::*;

/// Past the 30 s that a launch has for its evidence. The core counts them on the real clock.
const PAST_THE_BOUND: Duration = Duration::from_secs(31);

/// What `terminal.wait` answers about the lead's tab.
async fn watched(lead: &mut Lead, generation: u64, until: Value, wait_ms: u64) -> Value {
    let watch = json!([{"terminal_id":lead.terminal, "generation":generation}]);
    let args = json!({"watch":watch, "until":until, "wait_ms":wait_ms});
    ok(&lead.owner.req("terminal.wait", args).await).clone()
}

/// The server has been sent so many first messages.
async fn was_sent(server: &Server, messages: usize) {
    wait("the first message", || {
        (server.0.lock().unwrap().messages >= messages).then_some(())
    })
    .await;
}

/// Event: the server is slow to take the message, and nothing else happens in the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_is_told_when_opencode_takes_the_message() {
    if !starts() {
        return;
    }
    let lead = Lead::with("lead", Some("Take ALPHA"), |seen| seen.holds = true).await;
    assert_eq!(
        lead.started["role"]["control"]["launch"]["state"],
        "spawned"
    );
    let mut page = lead.core.owner().await;
    ok(&page
        .req("events.subscribe", json!({"topics":["roles"]}))
        .await);
    // What the start itself changes in the tab is told by now.
    tokio::time::sleep(LOOKS).await;
    lead.server.0.lock().unwrap().holds = false;

    let launch = tokio::time::timeout(BOUND, async {
        loop {
            let event = page.read().await;
            let launch = &event["data"]["role"]["control"]["launch"];
            if event["name"] == "role.updated" && launch["state"] == "brief_running" {
                return launch.clone();
            }
        }
    })
    .await
    .expect("the page is told of the confirmed start");
    assert_eq!(launch["evidence"], "accepted", "{launch}");
    assert_eq!(launch["generation"], 1, "{launch}");
}

/// Event: the server answers the first message with an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_opencode_did_not_take_leaves_the_start_unconfirmed() {
    if !starts() {
        return;
    }
    let mut lead = Lead::with("lead", Some("Take ALPHA"), |seen| seen.deaf = true).await;
    was_sent(&lead.server, 1).await;
    let early = watched(&mut lead, 1, json!(["brief_running"]), 2_000).await;
    assert_eq!(early["met"], json!([]), "{early}");

    tokio::time::sleep(PAST_THE_BOUND).await;
    let later = watched(&mut lead, 1, json!(["launch_settled"]), 0).await;
    let tab = &later["tabs"][0];
    assert_eq!(tab["launch"]["state"], "unverified", "{later}");
    assert_eq!(tab["launch"]["reason"], "no_report", "{later}");
    let said = "OpenCode did not confirm the first message";
    assert_eq!(tab["last_error"], said, "{later}");
}

/// Event: a role starts without a task, the person writes to it, a letter wakes it later, and then
/// the person goes on with its session, again without a task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_without_a_task_neither_claims_one_nor_is_called_unconfirmed() {
    if !starts() {
        return;
    }
    let mut lead = Lead::with("lead", None, |_| {}).await;
    lead.turn("succeeded").await;
    lead.letter();
    assert_eq!(lead.hears(1).await["text"], ONE);

    tokio::time::sleep(PAST_THE_BOUND).await;
    let later = watched(&mut lead, 1, json!(["launch_settled"]), 0).await;
    assert_eq!(later["met"], json!([]), "{later}");
    assert_eq!(later["tabs"][0]["launch"]["state"], "spawned", "{later}");

    let resumed = relaunch(&mut lead.owner, &lead.started, "resume", json!({})).await;
    assert_eq!(resumed["terminal"]["generation"], 2, "{resumed}");
    let again = watched(&mut lead, 2, json!(["brief_running"]), 2_000).await;
    assert_eq!(again["met"], json!([]), "{again}");
    assert_eq!(again["tabs"][0]["launch"]["state"], "spawned", "{again}");
    assert_eq!(lead.server.0.lock().unwrap().messages, 0);
}

/// Event: the person goes on with a session that has worked, with a new task. The server refuses
/// the first one and takes the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_session_counts_only_the_answer_to_this_launch() {
    if !starts() {
        return;
    }
    let mut lead = Lead::idle().await;
    lead.server.0.lock().unwrap().deaf = true;
    let task = json!({"prompt":"Take BRAVO"});
    let refused = relaunch(&mut lead.owner, &lead.started, "resume", task.clone()).await;
    was_sent(&lead.server, 2).await;
    let unconfirmed = watched(&mut lead, 2, json!(["brief_running"]), 2_000).await;
    assert_eq!(unconfirmed["met"], json!([]), "{unconfirmed}");

    // The person writes in the client. The turn that follows is no evidence of this launch.
    lead.server.turn(true, "started");
    lead.server.turn(false, "succeeded");
    let shared = lead.core.service().store_handle().unwrap();
    wait("the resumed session", || {
        let adapter = shared.lock().unwrap().claude_generation(&lead.terminal, 2);
        let binding = adapter.unwrap().unwrap().binding;
        (binding.session.resumable && binding.state == AdapterState::WaitingInput).then_some(())
    })
    .await;
    let worked = watched(&mut lead, 2, json!(["brief_running"]), 0).await;
    assert_eq!(worked["met"], json!([]), "{worked}");

    lead.server.0.lock().unwrap().deaf = false;
    relaunch(&mut lead.owner, &refused, "resume", task).await;
    // What `ade role relaunch` asks before it answers.
    let settled = watched(&mut lead, 3, json!(["launch_settled", "ended"]), 8_000).await;
    let launch = &settled["tabs"][0]["launch"];
    assert_eq!(launch["state"], "brief_running", "{settled}");
    assert_eq!(launch["evidence"], "accepted", "{settled}");
}
