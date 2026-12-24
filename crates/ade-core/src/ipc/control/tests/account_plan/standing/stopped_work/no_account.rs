//! What the work says while no account can take its agent (docs/contracts/tasks.md 2.4): whether
//! adehq goes on by itself, and from when. The record follows the wait, and the notice comes once.
use super::{own_stops::Worker, *};

const TRIES: &str = "No account is free. adehq will try again by itself.";
const HOUR: i64 = 60 * MINUTE;

/// A core that looks at its recoveries twenty times a second, and a worker with its turn over.
async fn team() -> (Core, Client, Pair, Worker) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    (core, owner, pair, worker)
}

/// The person switches the recovery after a reset on or off.
async fn recovers(core: &Core, owner: &mut Client, worker: &Worker, on: bool) {
    let role = &worker.started["role"]["id"];
    let revision = "SELECT coalesce(max(revision), 0) FROM role_recovery WHERE role_id = ?1";
    let revision: i64 = core
        .db()
        .query_row(revision, [role.as_str()], |row| row.get(0))
        .unwrap();
    let policy = json!({"role_id": role, "on_reboot": false, "on_reset": on, "on_crash": false,
        "authority": "ade", "expect_revision": revision});
    ok(&owner.req("role.recovery.set", policy).await);
}

/// The recovery has looked for an account and waits for this.
async fn waits_for(core: &Core, reason: &str) {
    wait("the first look of the recovery", || {
        let waits = "SELECT count(*) FROM recovery_episodes
                     WHERE closed_at IS NULL AND wait_reason = ?1";
        let waits: i64 = core
            .db()
            .query_row(waits, [reason], |row| row.get(0))
            .unwrap();
        (waits == 1).then_some(())
    })
    .await;
}

fn deadline_passes(core: &Core) {
    let store = store(core);
    let _held = store.lock().unwrap();
    let passed = "UPDATE recovery_episodes SET deadline_at = ?1, due_at = ?1
                  WHERE closed_at IS NULL";
    assert_eq!(core.db().execute(passed, [now() - 1]).unwrap(), 1);
}

fn says_now(core: &Core, work: &Work, until: Option<i64>, goes_on: bool) -> bool {
    let ended = work.ended(core);
    let until = until.map_or(Value::Null, |until| json!(timestamp(until)));
    let goes_on = if goes_on { json!(true) } else { Value::Null };
    ended["reason"] == "no_account"
        && ended["until"] == until
        && ended["goes_on"] == goes_on
        && ended["wait_over"].is_null()
}

/// No time is left, nobody goes on, and a new start can help.
async fn says_that_the_wait_is_over(core: &Core, work: &Work) {
    wait("the end of the wait on the work", || {
        let ended = work.ended(core);
        let gone = ended["until"].is_null() && ended["goes_on"].is_null();
        (ended["reason"] == "no_account" && gone && ended["wait_over"] == true).then_some(())
    })
    .await;
}

async fn says(core: &Core, work: &Work, when: &str, until: Option<i64>, goes_on: bool) {
    let when = format!("what the work says {when}");
    wait(&when, || says_now(core, work, until, goes_on).then_some(())).await;
}

/// One row and one notice, both from the stop itself.
#[track_caller]
fn told_once(core: &Core, work: &Work, what: &str, until: i64) {
    let rows = work.rows(core);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let at = millis(&rows[0]["at"]);
    let told = work.told(core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].1, work.notice("worker", what, at, Some(until), at));
}

/// Event: the person keeps the other account free for an hour, and then lifts the hold early.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_waits_for_a_hold_names_its_end_and_no_old_one() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, true).await;
    let held = hold(&core, &pair.project, &pair.second).await;
    let free = millis(&held["until"]);
    let reset = now() + 3 * HOUR;
    pair.first.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    says(&core, &worker.work, "at the stop", Some(free), true).await;
    waits_for(&core, "limit").await;
    two_looks(&core).await;
    assert!(says_now(&core, &worker.work, Some(free), true));
    person_hears_the_same(
        &core,
        &worker.started["terminal"],
        &worker.work.ended(&core),
    );

    lift(&core, &pair.project, &held).await;
    says(&core, &worker.work, "after the hold", Some(reset), true).await;
    told_once(&core, &worker.work, TRIES, free);
    assert_no_launch(&core);
}

/// Event: both accounts are used up. Then the recovery reaches its deadline, or the person switches
/// it off: nobody brings the agent back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_waits_for_its_own_reset_leaves_nothing_behind_at_its_end() {
    for gives_up in [true, false] {
        let (core, mut owner, pair, worker) = team().await;
        recovers(&core, &mut owner, &worker, true).await;
        let reset = now() + HOUR;
        pair.second.reading(&core, 100, now() + 2 * HOUR);
        pair.first.reading(&core, 100, reset);
        check_gates(&core, &pair.project);
        says(&core, &worker.work, "at the stop", Some(reset), true).await;
        waits_for(&core, "limit").await;
        two_looks(&core).await;
        assert!(says_now(&core, &worker.work, Some(reset), true));
        person_hears_the_same(
            &core,
            &worker.started["terminal"],
            &worker.work.ended(&core),
        );

        if gives_up {
            deadline_passes(&core);
            says(&core, &worker.work, "after the end", None, false).await;
        } else {
            recovers(&core, &mut owner, &worker, false).await;
            assert!(says_now(&core, &worker.work, None, false));
        }
        two_looks(&core).await;
        assert!(says_now(&core, &worker.work, None, false));
        told_once(&core, &worker.work, TRIES, reset);
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_recovery_the_work_names_a_hold_only_while_it_stands() {
    let (core, mut owner, pair, worker) = team().await;
    let held = hold(&core, &pair.project, &pair.second).await;
    let free = millis(&held["until"]);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);
    says(&core, &worker.work, "at the stop", Some(free), false).await;
    person_hears_the_same(
        &core,
        &worker.started["terminal"],
        &worker.work.ended(&core),
    );
    lift(&core, &pair.project, &held).await;
    says_that_the_wait_is_over(&core, &worker.work).await;

    let again = hold(&core, &pair.project, &pair.second).await;
    let later = millis(&again["until"]);
    says(&core, &worker.work, "in a new hold", Some(later), false).await;
    lift(&core, &pair.project, &again).await;
    says_that_the_wait_is_over(&core, &worker.work).await;
    told_once(&core, &worker.work, "No account is free.", free);
    assert_no_launch(&core);

    pair.first.reading(&core, 20, now() + 3 * HOUR);
    let mut start = stop(&worker.started);
    start["session"] = json!("resume");
    ok(&owner
        .mutation("agent.relaunch", start, Uuid::now_v7())
        .await);
    assert_eq!(last_launch(&core).session, worker.launch.session);
    assert!(worker.work.ended(&core).is_null());
}

/// Event: two accounts are kept free for different work, and one of them is released first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_is_over_only_when_no_other_account_is_on_hold() {
    let (core, mut owner, pair, worker) = team().await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + HOUR);
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let sooner = hold(&core, &pair.project, &pair.second).await;
    let later = hold(&core, &pair.project, &third).await;
    let [free, last] = [&sooner, &later].map(|hold| millis(&hold["until"]));
    assert!(free < last, "{free} {last}");
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);
    says(&core, &worker.work, "at the stop", Some(free), false).await;

    lift(&core, &pair.project, &sooner).await;
    says(&core, &worker.work, "after one hold", Some(last), false).await;
    lift(&core, &pair.project, &later).await;
    says_that_the_wait_is_over(&core, &worker.work).await;
    told_once(&core, &worker.work, "No account is free.", free);
    assert_no_launch(&core);
}
