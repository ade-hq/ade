//! An agent that met its limit and went on does not stand at it any more, so an orderly stop of
//! adehq, as an update makes one, brings it back like any agent at work (docs/contracts/recovery.md).
//! The recovery of these roles is allowed after a restart only.
use super::*;

/// The status line of the client: how full the window of five hours is, and when it resets.
async fn shows(role: &mut Role, turn: &str, used: u64, reset: i64) {
    let shown = json!({"session_id": role.launch.session, "prompt_id": turn, "rate_limits":
        {"five_hour": {"used_percentage": used, "resets_at": reset}}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    role.peer.send(&line).await;
}

fn limit(core: &Core, role: &Role) -> Value {
    adapter(core, &role.terminal).unwrap()["binding"]["limit"].clone()
}

/// It stands at its usage limit, whose reset is known.
async fn stands(core: &Core, role: &Role) {
    wait("the limit with its reset", || {
        let known = limit(core, role)["kind"] == "usage_limit";
        (known && role.state(core) == "at_limit").then_some(())
    })
    .await;
}

async fn becomes(core: &Core, role: &Role, state: &str) {
    wait(state, || (role.state(core) == state).then_some(())).await;
}

async fn prompted(core: &Core, role: &mut Role, turn: &str) {
    let prompt = json!({"prompt": "Go on", "prompt_id": turn});
    role.reports("UserPromptSubmit", prompt).await;
    becomes(core, role, "running").await;
}

/// An agent at a limit that resets in so many seconds.
async fn at_its_limit(seconds: i64) -> (Core, Arc<Vendor>, Client, Role, i64) {
    let (core, vendor, mut owner, pair) = fixture().await;
    // No check of the account stops the agent before the core does.
    core.service().pty.test_queue_turn_gates();
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reboot"], 0).await;
    let reset = now() / 1000 + seconds;
    shows(&mut role, "limit", 100, reset).await;
    stands(&core, &role).await;
    (core, vendor, owner, role, reset)
}

/// The limit has reset, and the client answers the person's next prompt with a tool.
async fn goes_on(core: &Core, role: &mut Role, reset: i64) {
    let left = reset * 1000 + 100 - now();
    tokio::time::sleep(Duration::from_millis(left.try_into().unwrap_or(0))).await;
    prompted(core, role, "next").await;
    let tool = json!({"tool_name": "Read", "prompt_id": "next"});
    role.reports("PostToolUse", tool).await;
    shows(role, "next", 5, now() / 1000 + 5 * 3600).await;
}

/// The causes of the recoveries that the next start opened. It opens them before it is ready.
async fn recoveries(core: &mut Core) -> Vec<String> {
    core.restart();
    drop(core.owner().await);
    let db = core.db();
    let mut causes = db.prepare("SELECT cause FROM recovery_episodes").unwrap();
    let causes = causes.query_map([], |row| row.get(0)).unwrap();
    causes.collect::<Result<_, _>>().unwrap()
}

async fn comes_back(core: &mut Core, role: &Role) {
    assert_eq!(recoveries(core).await, ["reboot"]);
    wait("the next generation", || {
        terminal_generation(core, &role.terminal, 2)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_at_work_after_its_limit_comes_back() {
    let (mut core, _vendor, _owner, mut role, reset) = at_its_limit(4).await;
    goes_on(&core, &mut role, reset).await;
    wait("the end of the limit", || {
        limit(&core, &role).is_null().then_some(())
    })
    .await;
    assert_eq!(role.state(&core), "running");
    comes_back(&mut core, &role).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_turn_after_its_limit_is_over_comes_back() {
    let (mut core, _vendor, _owner, mut role, reset) = at_its_limit(4).await;
    goes_on(&core, &mut role, reset).await;
    let stop = json!({"background_tasks": [], "prompt_id": "next"});
    role.reports("Stop", stop).await;
    becomes(&core, &role, "waiting_input").await;
    comes_back(&mut core, &role).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_stands_at_its_limit_stays_down() {
    let (mut core, _vendor, _owner, _role, _) = at_its_limit(3600).await;
    assert!(recoveries(&mut core).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_next_prompt_meets_the_limit_again_stays_down() {
    let (mut core, _vendor, _owner, mut role, reset) = at_its_limit(3600).await;
    prompted(&core, &mut role, "again").await;
    // The prompt alone does not end the limit.
    assert_eq!(limit(&core, &role)["kind"], "usage_limit");
    let refused = json!({"error": "rate_limit", "prompt_id": "again"});
    role.reports("StopFailure", refused).await;
    becomes(&core, &role, "at_limit").await;
    shows(&mut role, "again", 100, reset).await;
    stands(&core, &role).await;
    assert!(recoveries(&mut core).await.is_empty());
}

/// Event: a tool that the cut turn left running ends after the person's next prompt, and adehq is
/// updated before the client has said that this prompt met the limit too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_old_turn_reports_after_the_next_prompt_stays_down() {
    let (mut core, _vendor, _owner, mut role, _) = at_its_limit(3600).await;
    prompted(&core, &mut role, "again").await;
    let tool = json!({"tool_name": "Bash", "prompt_id": "limit"});
    role.reports("PostToolUse", tool).await;
    let stop = json!({"background_tasks": [], "prompt_id": "limit"});
    role.reports("Stop", stop).await;
    becomes(&core, &role, "waiting_input").await;
    assert_eq!(limit(&core, &role)["kind"], "usage_limit");
    assert!(recoveries(&mut core).await.is_empty());
}

/// Event: the same, and what that tool gave back is too long for the forwarder, which then sends the
/// name of the event alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_old_turn_reports_at_length_after_the_next_prompt_stays_down() {
    let (mut core, _vendor, _owner, mut role, _) = at_its_limit(3600).await;
    prompted(&core, &mut role, "again").await;
    let cut = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_hook", "event": "PostToolUse", "payload": {}, "truncated": true,
        "payload_bytes": 256 * 1024 + 1}});
    role.peer.send(&cut).await;
    let stop = json!({"background_tasks": [], "prompt_id": "limit"});
    role.reports("Stop", stop).await;
    becomes(&core, &role, "waiting_input").await;
    assert_eq!(limit(&core, &role)["kind"], "usage_limit");
    assert!(recoveries(&mut core).await.is_empty());
}

/// Event: the vendor resets the account early and the agent goes on. A person then starts its role
/// anew by the plan, whose first account has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_start_keeps_the_account_whose_limit_is_over_before_its_reset() {
    let (core, _vendor, _owner, mut role, _) = at_its_limit(3600).await;
    let args = json!({"project_id": role.terminal["project_id"], "role_id": role.id,
        "session": "new"});
    let sql = "SELECT json_extract(launch, '$.account_id') FROM generations WHERE terminal_id = ?1";
    let tab = role.terminal["id"].as_str().unwrap();
    let first: String = core.db().query_row(sql, [tab], |row| row.get(0)).unwrap();
    let mut picker = directory_test_picker(&core).await;
    let shown = picker.req("account.plan.preview", args.clone()).await;
    assert_ne!(ok(&shown)["next"]["account_id"], first, "{shown}");
    goes_on(&core, &mut role, 0).await;
    wait("the end of the limit", || {
        limit(&core, &role).is_null().then_some(())
    })
    .await;
    role.reports("Stop", json!({"background_tasks": [], "prompt_id": "next"}))
        .await;
    wait("the room of the account", || {
        let sql = "SELECT reading FROM account_readings WHERE account_id = ?1";
        let row = core.db().query_row(sql, [&first], |row| row.get(0));
        let reading: Value = serde_json::from_str(&row.ok().unwrap_or(String::new())).ok()?;
        (reading["windows"][0]["used_percent"] == 5).then_some(())
    })
    .await;
    let shown = picker.req("account.plan.preview", args).await;
    assert_eq!(ok(&shown)["next"]["account_id"], first, "{shown}");
}
