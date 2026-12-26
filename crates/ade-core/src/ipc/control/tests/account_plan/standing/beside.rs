//! A person starts an agent on the account of another one that stands idle at its prompt. Its
//! session reports nothing new, so the core asks the vendor beside it, once (accounts.md 4.3, 4.4).
use super::*;

/// The answer in the session's record says what it used. Without that every share of the project
/// there is unknown, whatever the client says of the account (accounts.md 4.4).
fn counted(launch: &Launch) {
    let path = transcript(launch);
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let answer = &mut lines[1]["message"];
    answer["id"] = json!("answer");
    answer["usage"] = json!({"input_tokens": 100, "output_tokens": 100});
    fs::write(path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
}

/// One agent on this account. It ran a turn, its status line gave the figures of that turn, and it
/// stands at its prompt. It is at no limit. `counts`: the core can read what it used.
async fn idle_one(
    core: &Core,
    owner: &mut Client,
    project: &str,
    account: &Account,
    counts: bool,
) -> Role {
    let (started, launch) = core
        .launch(owner, project, &account.id, "one", "worker")
        .await;
    if counts {
        counted(&launch);
    }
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
    let shown = json!({"session_id": role.launch.session, "prompt_id": "turn-1",
        "rate_limits": {"five_hour": {"used_percentage": 20,
                                      "resets_at": now() / 1000 + 4 * 3600}}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    role.peer.send(&line).await;
    wait("the figures of the turn", || {
        (stored(core, account)["source"] == "claude_statusline").then_some(())
    })
    .await;
    idle(core, &mut role.peer, &role.terminal, &role.launch).await;
    assert_eq!(role.state(core), "waiting_input");
    role
}

/// An idle agent on the plan's only account.
async fn alone(core: Core) -> (Core, Arc<Vendor>, Client, Pair, Role) {
    alone_with(core, false).await
}

async fn alone_with(core: Core, counts: bool) -> (Core, Arc<Vendor>, Client, Pair, Role) {
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let one = idle_one(&core, &mut owner, &pair.project, &pair.first, counts).await;
    (core, vendor, owner, pair, one)
}

/// The last reading shows room and is six minutes old. The vendor says the same now.
fn six_minutes_ago(core: &Core, vendor: &Vendor, account: &Account) -> Value {
    let reset = now() + 240 * MINUTE;
    vendor.says(20, reset);
    five_hour(core, account, (20, reset), now() - 6 * MINUTE);
    stored(core, account)
}

/// The person names the account, or leaves it to the plan.
async fn starts(owner: &mut Client, pair: &Pair, key: &str, named: bool) -> Value {
    let mut args = json!({"project_id": pair.project, "role": {"key": key, "title": key},
        "client": "claude_code", "cwd": {"kind": "project"}, "control": {"set": "worker"}});
    if named {
        args["account_id"] = json!(pair.first.id);
    }
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

fn assert_unknown(core: &Core, answer: &Value) {
    assert_eq!(answer["error"]["code"], "account_unusable", "{answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert_no_launch(core);
}

async fn four_go(named: bool) {
    let (core, vendor, mut owner, pair, _one) = alone(looks_often("")).await;
    six_minutes_ago(&core, &vendor, &pair.first);
    for key in ["two", "three", "four", "five"] {
        let answer = starts(&mut owner, &pair, key, named).await;
        assert_account(ok(&answer), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
        assert_eq!(vendor.asked(), 1, "{key}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn four_starts_on_the_account_of_an_idle_agent_all_go_after_one_question() {
    if has_a_probe() {
        four_go(true).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn four_starts_by_the_plan_beside_an_idle_agent_all_go_after_one_question() {
    if has_a_probe() {
        four_go(false).await;
    }
}

/// The second press comes while the vendor still thinks about the first one's question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starts_pressed_together_wait_for_the_same_answer() {
    println!("ADE-473 entered fixture: starts_pressed_together_wait_for_the_same_answer");
    let (core, vendor, mut owner, pair, _one) = alone(usage_looks_often("")).await;
    let mut phone = core.owner().await;
    six_minutes_ago(&core, &vendor, &pair.first);
    vendor.silent.store(true, Ordering::SeqCst);
    let answers = async {
        wait("the question", || (vendor.asked() > 0).then_some(())).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        vendor.silent.store(false, Ordering::SeqCst);
    };
    let (two, three, ()) = tokio::join!(
        starts(&mut owner, &pair, "two", true),
        starts(&mut phone, &pair, "three", true),
        answers
    );
    for answer in [two, three] {
        assert_account(ok(&answer), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
    assert_eq!(vendor.asked(), 1);
    println!("ADE-473 finished assertions: starts_pressed_together_wait_for_the_same_answer");
}

/// Unknown is not free: the start is refused, the reading of the session stays, and the next press
/// does not ask again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_beside_an_idle_agent_is_refused_without_an_answer_that_counts() {
    println!(
        "ADE-473 entered fixture: a_start_beside_an_idle_agent_is_refused_without_an_answer_that_counts"
    );
    for fault in ["silent", "unreadable", "undated"] {
        let core = usage_looks_often("vendor_command_timeout_ms = 3000\n");
        let (core, vendor, mut owner, pair, _one) = alone(core).await;
        let before = six_minutes_ago(&core, &vendor, &pair.first);
        match fault {
            "silent" => vendor.silent.store(true, Ordering::SeqCst),
            "undated" => {
                // Not the numbers that the client has kept.
                vendor.says(21, now() + 240 * MINUTE);
                vendor.undated.store(true, Ordering::SeqCst);
            }
            _ => *vendor.five_hour.lock().unwrap() = None,
        }
        for key in ["two", "three"] {
            assert_unknown(&core, &starts(&mut owner, &pair, key, true).await);
            assert_eq!(vendor.asked(), 1, "{fault}, {key}");
            assert_eq!(stored(&core, &pair.first), before, "{fault}, {key}");
        }
        if fault == "silent" {
            // The core did not stop the client, and its late answer counts.
            vendor.silent.store(false, Ordering::SeqCst);
            wait("the late answer", || {
                (stored(&core, &pair.first) != before).then_some(())
            })
            .await;
            ok(&starts(&mut owner, &pair, "four", true).await);
            assert_home(&last_launch(&core), &pair.first);
            assert_eq!(vendor.asked(), 1);
        }
    }
    println!(
        "ADE-473 finished assertions: a_start_beside_an_idle_agent_is_refused_without_an_answer_that_counts"
    );
}

/// The plan gives the project a share of the account's week.
fn weekly_share(core: &Core, pair: &Pair, percent: u8) {
    let store = store(core);
    let mut db = store.lock().unwrap();
    let saved = db.project_account_plan(&pair.project).unwrap();
    let mut plan = saved.plan;
    plan.allowed[0].limit_share_percent = Some(percent);
    db.replace_account_plan(&pair.project, saved.revision, plan)
        .unwrap();
}

/// The figures of the last turn are fresh and show room, but only of the five hours. The client
/// knows the week as well.
async fn needs_the_week(named: bool) {
    let (core, vendor, mut owner, pair, one) = alone_with(looks_often(""), true).await;
    wait("the usage of the turn", || {
        let read = "SELECT count(*) FROM usage_records";
        let records: i64 = core.db().query_row(read, [], |row| row.get(0)).unwrap();
        (records == 1).then_some(())
    })
    .await;
    weekly_share(&core, &pair, 50);
    // The answer at the registration would count for a minute.
    core.service().accounts.proofs.age(2 * MINUTE);
    vendor.says(20, now() + 240 * MINUTE);
    *vendor.seven_day.lock().unwrap() = Some((20, now() + 5 * 24 * 60 * MINUTE));
    let before = stored(&core, &pair.first);
    assert_eq!(before["verdict"], "room");
    assert_eq!(before["windows"].as_array().unwrap().len(), 1, "{before}");
    let answer = starts(&mut owner, &pair, "two", named).await;
    // The question first, then its answer, then the start: a red names the half that failed.
    let after = stored(&core, &pair.first);
    let notes = adapter(&core, &one.terminal).unwrap()["binding"]["notes"].clone();
    let seen = format!("asked {}, notes {notes}, stored {after}", vendor.asked());
    assert_eq!(vendor.asked(), 1, "{seen}");
    let mut windows = after["windows"].as_array().unwrap().iter();
    let week = windows.find(|window| window["name"] == "seven_day");
    assert_eq!(week.expect(&seen)["used_percent"], 20, "{seen}");
    assert_eq!(answer["ok"], true, "{seen}, {answer}");
    assert_account(ok(&answer), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_needs_the_week_asks_beside_a_session_that_reports_five_hours_alone() {
    if has_a_probe() {
        needs_the_week(true).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_by_the_plan_that_needs_the_week_asks_beside_such_a_session_too() {
    if has_a_probe() {
        needs_the_week(false).await;
    }
}

/// The idle agent itself is started again: its session goes on where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_agent_is_restarted_on_its_own_account_after_one_question() {
    println!(
        "ADE-473 entered fixture: an_idle_agent_is_restarted_on_its_own_account_after_one_question"
    );
    let (core, vendor, mut owner, pair, one) = alone(usage_looks_often("")).await;
    six_minutes_ago(&core, &vendor, &pair.first);
    let args = json!({"role_id": one.id, "expect_generation": 1, "session": "resume",
                      "grace_ms": 0});
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(ok(&answer)["terminal"]["generation"], 2);
    assert_resume(&last_launch(&core), &pair.first, &one.launch);
    assert_eq!(vendor.asked(), 1);
    println!(
        "ADE-473 finished assertions: an_idle_agent_is_restarted_on_its_own_account_after_one_question"
    );
}

/// The plan moves an agent from its full account to the one on which another agent stands idle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_moves_to_the_account_of_an_idle_one_after_one_question() {
    println!(
        "ADE-473 entered fixture: an_agent_moves_to_the_account_of_an_idle_one_after_one_question"
    );
    let (core, vendor, mut owner, pair) = usage_fixture().await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let _one = idle_one(&core, &mut owner, &pair.project, &pair.second, false).await;
    six_minutes_ago(&core, &vendor, &pair.second);
    let _moved = move_at_gate(&core, &mut owner, &pair, now() + 60 * MINUTE).await;
    assert_eq!(vendor.asked_of(&pair.second), 1);
    println!(
        "ADE-473 finished assertions: an_agent_moves_to_the_account_of_an_idle_one_after_one_question"
    );
}

/// Two agents stand at their limit and ask in turn, without an answer. The first question counts
/// for a start as well. The second one comes 40 seconds later and does not begin the minute anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn questions_of_standing_agents_hold_a_start_back_for_one_interval() {
    println!(
        "ADE-473 entered fixture: questions_of_standing_agents_hold_a_start_back_for_one_interval"
    );
    let (core, vendor, mut owner, pair) = usage_fixture().await;
    let first = Role::limited(&core, &mut owner, &pair, "first").await;
    let second = Role::limited(&core, &mut owner, &pair, "second").await;
    two_looks(&core).await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&first], reset);
    two_looks(&core).await;
    assert_eq!(vendor.asked(), 1);
    assert_unknown(&core, &starts(&mut owner, &pair, "early", true).await);
    assert_eq!(
        vendor.asked(),
        1,
        "the question of the standing agent counts"
    );

    let passes = |by: i64| core.service().accounts.limits.age_beside(by);
    passes(40_000);
    two_hours_ago(&core, &pair, &[&second], reset);
    two_looks(&core).await;
    assert_eq!(vendor.asked(), 2);
    passes(25_000);
    vendor.says(2, now() + 300 * MINUTE);
    ok(&starts(&mut owner, &pair, "later", true).await);
    assert_home(&last_launch(&core), &pair.first);
    assert_eq!(vendor.asked(), 3);
    println!(
        "ADE-473 finished assertions: questions_of_standing_agents_hold_a_start_back_for_one_interval"
    );
}

/// The failed question of a start does not put off the one of an agent at its limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_agent_asks_at_its_own_time_after_a_start_that_got_no_answer() {
    println!(
        "ADE-473 entered fixture: a_standing_agent_asks_at_its_own_time_after_a_start_that_got_no_answer"
    );
    let (core, vendor, mut owner, pair) = usage_fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    two_looks(&core).await;
    let reset = now() - 30 * MINUTE;
    five_hour(&core, &pair.first, (100, reset), now() - 110 * MINUTE);
    // The core looked at the account as the agent reached its limit.
    core.service().accounts.limits.age_beside(MINUTE);
    assert_unknown(&core, &starts(&mut owner, &pair, "early", true).await);
    assert_eq!(vendor.asked(), 1);
    two_hours_ago(&core, &pair, &[&role], reset);
    two_looks(&core).await;
    assert_eq!(vendor.asked(), 2);
    println!(
        "ADE-473 finished assertions: a_standing_agent_asks_at_its_own_time_after_a_start_that_got_no_answer"
    );
}
