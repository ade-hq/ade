//! What the tab of an agent that only the person can start is told of the end of its limit
//! (docs/contracts/core-ipc.md, `limit_room`): room counts only from the stop on.
use super::*;

mod bounds;

/// The agent has stopped at the limit of its only account, and nothing brings it back.
async fn stays_stopped() -> (Core, Client, Pair, Worker) {
    let (core, mut owner, pair, worker) = team().await;
    stops_for_good(&core, &mut owner, &pair, &worker).await;
    (core, owner, pair, worker)
}

async fn stops_for_good(core: &Core, owner: &mut Client, pair: &Pair, worker: &Worker) {
    recovers(core, owner, worker, false).await;
    plan(core, &pair.project, &[(&pair.first, None)], &[], false);
    pair.first.reading(core, 100, now() + 3 * HOUR);
    check_gates(core, &pair.project);
    stopped(core, &worker.started["terminal"]).await;
}

fn ended_at(core: &Core, worker: &Worker) -> i64 {
    let ended = "SELECT ended_at FROM generations WHERE terminal_id = ?1 AND n = 1";
    let terminal = worker.started["terminal"]["id"].as_str();
    core.db()
        .query_row(ended, [terminal], |row| row.get(0))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_counts_only_room_from_after_the_stop() {
    let (core, mut owner, pair, worker) = stays_stopped().await;
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
    assert!(tab.get("limit_room").is_none(), "the used-up limit: {tab}");

    let ended = ended_at(&core, &worker);
    for (read, room) in [(ended - 1, None), (ended + 1, Some(&json!(true)))] {
        under_lock(&core, || {
            pair.first.reading_at(&core, 20, now() + HOUR, read)
        });
        let tab = tab_after_limit(&mut window, &pair, &worker).await;
        assert_eq!(tab["limit_goes_on"], false, "{tab}");
        assert_eq!(
            tab.get("limit_room"),
            room,
            "room that was read {} ms after the stop",
            read - ended
        );
    }
    let without = tab_after_limit(&mut owner, &pair, &worker).await;
    assert!(
        without.get("limit_room").is_none(),
        "a window without the feature: {without}"
    );
}

/// Event: another session of the account draws its status line. The tab hears of the room, and
/// of the next used-up limit, without being opened again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_hears_of_room_from_a_status_line_of_its_account() {
    let (core, _owner, pair, worker) = stays_stopped().await;
    let terminal = &worker.started["terminal"];
    let mut events = limit_tab_events(&core).await;
    let mut last = ended_at(&core, &worker);
    for (used, heard) in [
        (20, vec![json!(true)]),
        (21, vec![]),
        (100, vec![Value::Null]),
    ] {
        wait("a later moment", || (now() > last).then_some(())).await;
        last = now();
        status_line(&core, &pair.first, terminal, used, last);
        assert_eq!(
            rooms(&mut events, terminal).await,
            heard,
            "after a status line with {used} percent"
        );
    }
}

/// Event: the agent has stopped, and the room that is stored for its account was read just before
/// that. A session of the account in another project says the same room after the stop: only now the
/// tab knows that the limit is over. The next status line with room says nothing new.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_hears_of_the_first_room_that_was_read_after_the_stop() {
    let (core, mut owner, pair, worker) = team().await;
    let project = core.project("another");
    let (another, _launch) = core
        .launch(&mut owner, &project, &pair.first.id, "another", "worker")
        .await;
    stops_for_good(&core, &mut owner, &pair, &worker).await;
    let ended = ended_at(&core, &worker);
    under_lock(&core, || {
        pair.first.reading_at(&core, 20, now() + HOUR, ended - 1)
    });
    let mut events = limit_tab_events(&core).await;
    let tab = tab_after_limit(&mut events, &pair, &worker).await;
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
    assert!(
        tab.get("limit_room").is_none(),
        "older than the stop: {tab}"
    );

    let mut last = ended;
    for (used, heard) in [(20, vec![json!(true)]), (21, vec![])] {
        wait("a later moment", || (now() > last).then_some(())).await;
        last = now();
        status_line(&core, &pair.first, &another["terminal"], used, last);
        assert_eq!(
            rooms(&mut events, &worker.started["terminal"]).await,
            heard,
            "room of {used} percent from another session, after room from before the stop"
        );
    }
}

/// The status line of a turn that began at this time: numbers that only repeat an older answer cannot
/// lift a full limit.
fn status_line(core: &Core, account: &Account, terminal: &Value, used: u8, at: i64) {
    let service = core.service();
    let store = store(core);
    let mut store = store.lock().unwrap();
    let window =
        |hours: i64| json!({"used_percentage":used, "resets_at":(at + hours * HOUR) / 1_000});
    let status = json!({"rate_limits":{"five_hour":window(4), "seven_day":window(90)}});
    let told = service
        .record_claude_reported_limits(
            &mut store,
            (
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_u64().unwrap(),
            ),
            status["rate_limits"].as_object().unwrap(),
            (at, Some(at)),
            &mut None,
        )
        .unwrap();
    assert_eq!(told.as_deref(), Some(account.id.as_str()));
}

/// `limit_room` of every update of this tab up to now.
async fn rooms(window: &mut Client, terminal: &Value) -> Vec<Value> {
    window.id += 1;
    let id = window.id;
    window
        .send(&json!({"t":"req", "id":id, "op":"core.status", "args":{}}))
        .await;
    let mut rooms = Vec::new();
    loop {
        let frame = window.read().await;
        if frame["id"] == id {
            ok(&frame);
            return rooms;
        }
        let tab = &frame["data"]["terminal"];
        if frame["name"] == "terminal.updated" && tab["id"] == terminal["id"] {
            rooms.push(tab["limit_room"].clone());
        }
    }
}

/// Event: the tab says that the limit has reset, and then Claude Code refuses a turn of another
/// session at the next limit. Nobody can ask for the limits of this account, so the status line and
/// that refusal are all that is known of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_no_longer_speaks_of_room_after_a_refusal_at_the_limit() {
    let (core, _owner, pair, worker) = stays_stopped().await;
    let terminal = &worker.started["terminal"];
    never_asked(&core, &pair.first);
    let mut events = limit_tab_events(&core).await;
    let ended = ended_at(&core, &worker);
    wait("a later moment", || (now() > ended).then_some(())).await;
    status_line(&core, &pair.first, terminal, 20, now());
    assert_eq!(rooms(&mut events, terminal).await, [json!(true)]);
    let told = {
        let service = core.service();
        let store = store(&core);
        let mut store = store.lock().unwrap();
        service.record_claude_refusal(
            &mut store,
            terminal["id"].as_str().unwrap(),
            terminal["generation"].as_u64().unwrap(),
            Some(now() + 2 * HOUR),
        )
    };
    assert_eq!(told.unwrap().as_deref(), Some(pair.first.id.as_str()));
    assert_eq!(rooms(&mut events, terminal).await, [Value::Null]);
}

/// Event: the person has signed the account out, and its limits are opened. The numbers are taken
/// away without a question, and with them the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_no_longer_speaks_of_room_after_a_sign_out() {
    for state in ["signed_out", "expired"] {
        let (core, mut owner, pair, worker) = room_after_the_stop().await;
        let terminal = &worker.started["terminal"];
        let mut events = limit_tab_events(&core).await;
        let says = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
        let changed = under_lock(&core, || {
            core.db().execute(says, params![state, pair.first.id])
        });
        assert_eq!(changed.unwrap(), 1);
        let read = json!({"account_id": pair.first.id});
        ok(&owner.req("account.read_limits", read).await);
        assert_eq!(
            rooms(&mut events, terminal).await,
            [Value::Null],
            "the account is {state}"
        );
    }
}

/// The agent has stopped for good, and its tab says that there is room again.
async fn room_after_the_stop() -> (Core, Client, Pair, Worker) {
    let (core, owner, pair, worker) = stays_stopped().await;
    let ended = ended_at(&core, &worker);
    under_lock(&core, || {
        pair.first.reading_at(&core, 20, now() + HOUR, ended + 1)
    });
    core.service().pty.publish_limit_answer_change(
        &core.service(),
        &store(&core).lock().unwrap(),
        worker.started["terminal"]["id"].as_str().unwrap(),
    );
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(tab["limit_room"], true, "{tab}");
    (core, owner, pair, worker)
}

/// Claude Code gives no limits for a plan of this kind, which adehq knows from an earlier question.
fn never_asked(core: &Core, account: &Account) {
    let store = store(core);
    let mut db = store.lock().unwrap();
    let mut row = db.account(&account.id).unwrap().unwrap();
    let why = crate::wire::usage::UsageNoneWhy::ClaudePlanUnsupported;
    db.save_claude_limit_failure(&mut row, why, now()).unwrap();
}
