//! PROBE, never merged (ADE-755): a person starts a second agent on the account of an idle one.
use super::*;

/// One agent on the plan's only account. It ran a turn, its status line gave the figures of that
/// turn, and it stands at its prompt. It is at no limit.
async fn idle_one(core: &Core, owner: &mut Client, pair: &Pair) -> Role {
    plan(core, &pair.project, &[(&pair.first, None)], &[], false);
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "one", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    role.reports("UserPromptSubmit", json!({"prompt": "Fix the build"}))
        .await;
    role.reports("Stop", json!({"background_tasks": []})).await;
    paints(core, &mut role, "turn-1", 11).await;
    assert_eq!(stored(core, &pair.first)["source"], "claude_statusline");
    idle(core, &mut role.peer, &role.terminal, &role.launch).await;
    assert_eq!(role.state(core), "waiting_input");
    role
}

/// The status line of the session, with room on the account. `context` tells when it was taken in.
async fn paints(core: &Core, role: &mut Role, prompt: &str, context: u8) {
    let resets_at = now() / 1000 + 4 * 3600;
    let shown = json!({"session_id": role.launch.session, "prompt_id": prompt,
        "context_window": {"used_percentage": context},
        "rate_limits": {"five_hour": {"used_percentage": 20, "resets_at": resets_at}}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    role.peer.send(&line).await;
    wait("the status line", || {
        (adapter(core, &role.terminal)?["context_used_percent"] == context).then_some(())
    })
    .await;
}

/// The last reading shows room and is six minutes old. The vendor answers whoever asks it.
fn six_minutes_ago(core: &Core, vendor: &Vendor, pair: &Pair) -> Value {
    let reset = now() + 240 * MINUTE;
    vendor.says(20, reset);
    five_hour(core, &pair.first, (20, reset), now() - 6 * MINUTE);
    stored(core, &pair.first)["read_at"].clone()
}

async fn starts_a_second(owner: &mut Client, pair: &Pair, named: bool) -> Value {
    let mut args = json!({"project_id": pair.project, "role": {"key": "two", "title": "two"},
        "client": "claude_code", "cwd": {"kind": "project"}, "control": {"set": "worker"}});
    if named {
        args["account_id"] = json!(pair.first.id);
    }
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

/// The person names the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_755_a_named_start_beside_an_idle_agent_is_refused_and_the_vendor_not_asked() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let _one = idle_one(&core, &mut owner, &pair).await;
    six_minutes_ago(&core, &vendor, &pair);
    let asked = vendor.asked();
    let answer = starts_a_second(&mut owner, &pair, true).await;
    assert_eq!(answer["error"]["code"], "account_unusable", "{answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert_eq!(vendor.asked() - asked, 0, "the vendor was asked");
    assert_no_launch(&core);
}

/// The plan picks the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_755_a_start_by_the_plan_beside_an_idle_agent_is_refused_and_the_vendor_not_asked() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let _one = idle_one(&core, &mut owner, &pair).await;
    six_minutes_ago(&core, &vendor, &pair);
    let asked = vendor.asked();
    let answer = starts_a_second(&mut owner, &pair, false).await;
    assert_eq!(answer["ok"], false, "{answer}");
    let told = answer.to_string();
    assert!(told.contains("vendor_limit_unknown"), "{answer}");
    assert_eq!(vendor.asked() - asked, 0, "the vendor was asked");
    assert_no_launch(&core);
}

/// The control: the same reading and the same vendor, and no agent runs there any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_755_the_same_start_without_the_idle_agent_asks_the_vendor_once_and_goes() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let one = idle_one(&core, &mut owner, &pair).await;
    let stops = json!({"role_id": one.id, "expect_generation": 1, "grace_ms": 0});
    ok(&owner.mutation("agent.stop", stops, Uuid::now_v7()).await);
    six_minutes_ago(&core, &vendor, &pair);
    let asked = vendor.asked();
    let answer = starts_a_second(&mut owner, &pair, true).await;
    ok(&answer);
    assert_eq!(vendor.asked() - asked, 1);
    last_launch(&core);
}

/// An idle session that only paints its line again, and one that has had an answer since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_755_a_line_painted_again_leaves_the_reading_old_and_a_new_answer_renews_it() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut one = idle_one(&core, &mut owner, &pair).await;
    let old = six_minutes_ago(&core, &vendor, &pair);
    paints(&core, &mut one, "turn-1", 12).await;
    two_looks(&core).await;
    assert_eq!(stored(&core, &pair.first)["read_at"], old, "renewed");
    let answer = starts_a_second(&mut owner, &pair, true).await;
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");

    paints(&core, &mut one, "turn-2", 13).await;
    wait("the new reading", || {
        (stored(&core, &pair.first)["read_at"] != old).then_some(())
    })
    .await;
    ok(&starts_a_second(&mut owner, &pair, true).await);
    assert_eq!(vendor.asked(), 0);
}
