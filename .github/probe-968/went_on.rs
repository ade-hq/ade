//! What an orderly stop of adehq makes of an agent that met its limit and went on (ADE-968). Its
//! recovery is allowed after a restart only.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Then {
    Works,
    Waits,
    Stands,
}

fn seen(core: &Core, role: &Role, when: &str) {
    let binding = adapter(core, &role.terminal).unwrap()["binding"].clone();
    println!(
        "SEEN {when}: state={} limit={}",
        binding["state"], binding["limit"]
    );
}

/// The status line of the client: how full the window of five hours is, and when it resets.
async fn shows(role: &mut Role, turn: &str, used: u64, reset: i64) {
    let shown = json!({"session_id": role.launch.session, "prompt_id": turn, "rate_limits":
        {"five_hour": {"used_percentage": used, "resets_at": reset}}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": 1, "source": "claude_statusline",
        "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    role.peer.send(&line).await;
}

async fn becomes(core: &Core, role: &Role, state: &str) {
    wait(state, || (role.state(core) == state).then_some(())).await;
}

/// One turn with all that the client says of it: the prompt, a tool, what the answer used in the
/// session's record, and the status line of the new window.
async fn turn(core: &Core, role: &mut Role, name: &str, used: u64, reset: i64) {
    let prompt = json!({"prompt": "Go on", "prompt_id": name});
    role.reports("UserPromptSubmit", prompt).await;
    becomes(core, role, "running").await;
    seen(core, role, &format!("{name}, after the prompt"));
    role.reports("PostToolUse", json!({"tool_name": "Read"}))
        .await;
    let answer = json!({"type": "assistant", "timestamp": timestamp(now()),
        "sessionId": role.launch.session, "uuid": Uuid::now_v7(), "message": {
            "id": name, "role": "assistant", "content": [{"type": "text", "text": "Done."}],
            "usage": {"input_tokens": 100, "output_tokens": 100}}});
    let path = transcript(&role.launch);
    let mut record = fs::read_to_string(&path).unwrap();
    record.push_str(&format!("{answer}\n"));
    fs::write(path, record).unwrap();
    shows(role, name, used, reset).await;
    // Two of the tab's own looks, which read the record.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    seen(
        core,
        role,
        &format!("{name}, after its usage and status line"),
    );
}

async fn stops_and_starts(then: Then) {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    // No check of the account stops the agent before the core does.
    core.service().pty.test_queue_turn_gates();
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reboot"], 0).await;
    let ahead = if then == Then::Stands { 3600 } else { 4 };
    let reset = now() / 1000 + ahead;
    shows(&mut role, "limit", 100, reset).await;
    wait("the limit with its reset", || {
        let limit = &adapter(&core, &role.terminal)?["binding"]["limit"];
        (limit["kind"] == "usage_limit").then_some(())
    })
    .await;
    seen(&core, &role, "at the limit");
    if then != Then::Stands {
        let left = reset * 1000 + 500 - now();
        tokio::time::sleep(Duration::from_millis(left.try_into().unwrap_or(0))).await;
        seen(&core, &role, "after the reset");
        let next = now() / 1000 + 5 * 3600;
        turn(&core, &mut role, "first turn", 5, next).await;
        if then == Then::Waits {
            role.reports("Stop", json!({"background_tasks": []})).await;
            becomes(&core, &role, "waiting_input").await;
            seen(&core, &role, "first turn, over");
            turn(&core, &mut role, "second turn", 7, next).await;
            role.reports("Stop", json!({"background_tasks": []})).await;
            becomes(&core, &role, "waiting_input").await;
        }
    }
    seen(&core, &role, "before the stop");

    let saved = core.db().path().unwrap().to_owned();
    let tab = role.terminal["id"].as_str().unwrap().to_owned();
    stop_core(&mut core);
    let db = Connection::open(&saved).unwrap();
    let one = |sql: &str| {
        let row: rusqlite::Result<String> = db.query_row(sql, [&tab], |row| row.get(0));
        println!("SEEN after the stop: {sql} = {row:?}");
    };
    one("SELECT 'at_limit ' || at_limit FROM recovery_drains WHERE terminal_id = ?1");
    one("SELECT 'at_limit ' || at_limit FROM recovery_marks WHERE terminal_id = ?1");
    one("SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1");

    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let next = core.machine.another_instance();
    let settings = core.program_files.as_deref();
    let (service, thread) = Core::serve(next, &bin, settings, false, None);
    core.service = service;
    core.thread = Some(thread);
    drop(core.owner().await);
    let until = Instant::now() + Duration::from_secs(6);
    let started = || -> i64 {
        let newest = "SELECT max(n) FROM generations WHERE terminal_id = ?1";
        db.query_row(newest, [&tab], |row| row.get(0)).unwrap()
    };
    while started() == 1 && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    one(
        "SELECT group_concat(cause || ' ' || state || ' ' || ifnull(wait_reason, '-'))
         FROM recovery_episodes WHERE terminal_id = ?1",
    );
    let came_back = started() > 1;
    println!("SEEN after the start: came back = {came_back}");
    assert_eq!(came_back, then != Then::Stands, "whether it came back");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_an_agent_at_work_after_its_limit_comes_back() {
    stops_and_starts(Then::Works).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b_an_agent_whose_turn_after_its_limit_is_over_comes_back() {
    stops_and_starts(Then::Waits).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c_an_agent_that_stands_at_its_limit_stays_down() {
    stops_and_starts(Then::Stands).await;
}
