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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_what_a_press_of_start_says_on_the_plan() {
    for share in [Some(0), Some(50)] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        plan(&core, &pair.project, &[(&pair.first, None)], &[], true);
        let response =
            crate::ipc::control::tests::account_plan::start(&mut owner, &pair.project, "worker")
                .await;
        let started = ok(&response).clone();
        let launch = last_launch(&core);
        let terminal = &started["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        let role = terminal["agent"]["role_id"].clone();
        let stop = json!({"role_id": role, "expect_generation": 1});
        ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
        let reset = now() + 60 * MINUTE;
        under_lock(&core, || pair.first.reading(&core, 60, reset));
        plan(&core, &pair.project, &[(&pair.first, share)], &[], true);
        for session in ["resume", "new"] {
            let args = json!({"role_id": role, "expect_generation": 1, "session": session});
            let pressed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
            eprintln!("PROBE plan share={share:?} {session} press {pressed}");
        }
    }
}
