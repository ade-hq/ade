//! The recovery gave up after its three tries: the record says so, and a limit that would refuse a
//! person's start stands beside it only while it holds (docs/contracts/tasks.md).
use super::*;

/// A recovery that has given up while both accounts have room.
async fn given_up() -> (Core, Pair, Worker) {
    let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    reset_passes(&core, &pair, reset, 20).await;
    ends_for_its_tries(&core).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["gave_up"], true, "{stop}");
    assert_eq!(stop["goes_on"], Value::Null, "{stop}");
    (core, pair, worker)
}

/// What `task.get` says of the stop.
async fn served(core: &Core, work: &Work) -> Value {
    let mut owner = core.owner().await;
    let args = json!({"task": {"task_id": work.task}});
    let read = owner.req("task.get", args).await;
    let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
    let held = (assignments.iter()).find(|one| !one["worker_ended"].is_null());
    held.unwrap_or_else(|| panic!("{read}"))["worker_ended"].clone()
}

/// The project's share of a five-hour window on both accounts of its plan.
fn shares(core: &Core, pair: &Pair, share: Option<u8>) {
    let accounts = [(&pair.first, share), (&pair.second, share)];
    plan(core, &pair.project, &accounts, &[], true);
}

/// A window that hears of the tasks, once the core has looked at what was given up.
async fn listening(core: &Core) -> Client {
    two_looks(core).await;
    let mut events = core.owner().await;
    let topics = json!({"topics": ["tasks"]});
    ok(&events.req("events.subscribe", topics).await);
    events
}

async fn next_of(events: &mut Client, work: &Work) {
    loop {
        let event = events.read().await;
        if event["name"] == "task.updated" && event["data"]["task"]["id"] == work.task.as_str() {
            return;
        }
    }
}

async fn sent_again(events: &mut Client, work: &Work) {
    let sent = tokio::time::timeout(BOUND, next_of(events, work)).await;
    assert!(sent.is_ok(), "waiting for the task to be sent again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_that_holds_after_the_giving_up_is_told_with_it() {
    let (core, pair, worker) = given_up().await;
    let mut events = listening(&core).await;
    shares(&core, &pair, Some(0));
    sent_again(&mut events, &worker.work).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], true, "{stop}");
    // The record keeps no judgement.
    let (record, _) = recorded(&core, &worker.work);
    assert_eq!(record["bound_holds"], Value::Null, "{record}");
    // The answer stands, so the looks that follow do not send the task again. Another change of the
    // task may send it once, which a send at each of six looks is not.
    for _ in 0..3 {
        two_looks(&core).await;
    }
    let quiet = Duration::from_millis(500);
    let mut sends = 0;
    while tokio::time::timeout(quiet, next_of(&mut events, &worker.work))
        .await
        .is_ok()
    {
        sends += 1;
        assert!(sends <= 1, "the task is sent at each look");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_is_raised_after_the_giving_up_is_told_no_more() {
    let (core, pair, worker) = given_up().await;
    shares(&core, &pair, Some(0));
    let mut events = listening(&core).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], true, "{stop}");
    shares(&core, &pair, None);
    sent_again(&mut events, &worker.work).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["gave_up"], true, "{stop}");
    assert_eq!(stop["bound_holds"], Value::Null, "{stop}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_whose_reset_passes_after_the_giving_up_is_told_no_more() {
    let (core, pair, worker) = given_up().await;
    let reset = now() + 5_000;
    under_lock(&core, || {
        pair.first.reading(&core, 100, reset);
        pair.second.reading(&core, 100, reset);
    });
    let mut events = listening(&core).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], true, "{stop}");
    assert!(now() < reset, "the window ended before it was read");
    let left = u64::try_from(reset - now()).unwrap_or(0);
    tokio::time::sleep(Duration::from_millis(left)).await;
    sent_again(&mut events, &worker.work).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], Value::Null, "{stop}");
    assert_eq!(stop["gave_up"], true, "{stop}");
}

/// Event: after the giving up something else than the share that the row names would refuse the
/// start: the client's own limit, or a hold. The row does not say that its own cause holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_cause_than_the_rows_is_not_said_to_hold() {
    let (core, pair, worker) = given_up().await;
    shares(&core, &pair, None);
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["reason"], "gate_stop", "{stop}");
    let read = |used| {
        under_lock(&core, || {
            pair.first.reading(&core, used, now() + 60 * MINUTE);
            pair.second.reading(&core, used, now() + 60 * MINUTE);
        });
    };
    read(100);
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], Value::Null, "full: {stop}");
    read(20);
    hold(&core, &pair.project, &pair.first).await;
    hold(&core, &pair.project, &pair.second).await;
    let stop = served(&core, &worker.work).await;
    assert_eq!(stop["bound_holds"], Value::Null, "held: {stop}");
}

/// Event: a window read the task before the core's first look at what was given up, and later the
/// named bound stays full with another end. Both are told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_task_is_sent_at_the_first_look_and_for_a_new_end_of_the_bound() {
    let (core, pair, worker) = given_up().await;
    // A share of nothing names no end, one that is used up names the window's.
    let ends_at = |end| {
        under_lock(&core, || {
            pair.first.reading(&core, 60, end);
            pair.second.reading(&core, 60, end);
        });
    };
    shares(&core, &pair, Some(50));
    ends_at(now() + 60 * MINUTE);
    let mut events = listening(&core).await;
    // A watcher that has seen nothing yet.
    let mut seen = Default::default();
    let mut looks = || {
        let (service, store) = (core.service(), store(&core));
        let store = store.lock().unwrap();
        assert!(crate::tasks::ended::follow_bounds(&service, &store, &mut seen).is_ok());
    };
    looks();
    sent_again(&mut events, &worker.work).await;
    let before = served(&core, &worker.work).await;
    assert_eq!(before["bound_holds"], true, "{before}");
    assert_ne!(before["until"], Value::Null, "{before}");
    // What the first looks still have on its way is read away: it would pass for the next send.
    let quiet = Duration::from_secs(1);
    while tokio::time::timeout(quiet, next_of(&mut events, &worker.work))
        .await
        .is_ok()
    {}
    ends_at(now() + 90 * MINUTE);
    looks();
    sent_again(&mut events, &worker.work).await;
    let after = served(&core, &worker.work).await;
    assert_eq!(after["bound_holds"], true, "{after}");
    assert_ne!(after["until"], before["until"], "{after}");
}

#[test]
fn a_gave_up_that_is_not_true_is_not_told() {
    let stored = json!({"reason": "gate_stop", "evidence": "adapter_state",
        "at": "2026-12-26T10:00:00.000Z", "gave_up": false});
    let read: crate::wire::tasks::TaskWorkerEnded = serde_json::from_value(stored).unwrap();
    let told = serde_json::to_value(read).unwrap();
    assert!(told.get("gave_up").is_none(), "{told}");
}
