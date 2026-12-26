//! What the work says while no account can take its agent (docs/contracts/tasks.md 2.4): whether
//! adehq goes on by itself, and from when. The record follows the wait, and the notice comes once.
use super::{own_stops::Worker, *};
use crate::ipc::control::tests::account_plan::choice::nearly_used;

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
    // The project's share stops the agent here: the full window alone would not.
    let accounts = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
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
    let accounts = [
        (&pair.first, Some(50)),
        (&pair.second, None),
        (&third, None),
    ];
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

/// The agent stands at its limit, at the ceiling that the person set, or after its account left the
/// plan, while the other account keeps its reserve for two hours. The window reads the reason of
/// the stop and the time from the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_gave_out_the_work_hears_that_the_core_tries_again_when_a_reserve_ends() {
    for (stop, recovers_after) in [
        ("vendor_limit", false),
        ("vendor_limit", true),
        ("ceiling", false),
        ("removed", false),
    ] {
        let (core, mut owner, pair, worker) = team().await;
        recovers(&core, &mut owner, &worker, recovers_after).await;
        let free = now() + 2 * HOUR;
        let reset = now() + 3 * HOUR;
        nearly_used(&core, &pair.second, 94, free);
        let mut accounts = vec![(&pair.first, None), (&pair.second, None)];
        match stop {
            "vendor_limit" => {
                // Without the recovery the full window stops only an agent whose account can
                // charge past its plan.
                if !recovers_after {
                    under_lock(&core, || {
                        let paid = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";
                        assert_eq!(core.db().execute(paid, [&pair.first.id]).unwrap(), 1);
                    });
                }
                pair.first.reading(&core, 100, reset)
            }
            "ceiling" => {
                let set = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
                assert_eq!(core.db().execute(set, [&pair.first.id]).unwrap(), 1);
                pair.first.reading(&core, 60, reset);
            }
            _ => {
                accounts.remove(0);
                plan(&core, &pair.project, &accounts, &[], true);
            }
        }
        check_gates(&core, &pair.project);
        says(&core, &worker.work, "at the stop", Some(free), true).await;
        if recovers_after {
            waits_for(&core, "limit").await;
        }
        two_looks(&core).await;
        let ended = worker.work.ended(&core);
        assert!(says_now(&core, &worker.work, Some(free), true), "{ended}");
        let terminal = &worker.started["terminal"];
        person_hears_the_same(&core, terminal, &ended);
        told_once(&core, &worker.work, TRIES, free);

        let listed = owner
            .req("terminal.list", json!({"project_id": pair.project}))
            .await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]).unwrap();
        let block = &tab["account_move_blocked"];
        assert_eq!(block["evidence"]["signal"], "slowed", "{tab}");
        let slowed = json!({"account_id": pair.second.id, "reason": "slowed",
            "until": timestamp(free)});
        assert_eq!(block["skipped"], json!([slowed]), "{tab}");
        let gate = &tab["agent"]["gate_stop"]["gate"];
        if stop == "removed" {
            assert!(gate.is_null(), "{tab}");
        } else {
            assert_eq!(gate, stop, "{tab}");
        }

        // The person switches the moves off: only a recovery still goes on, on the agent's own
        // account.
        plan(&core, &pair.project, &accounts, &[], false);
        let own = recovers_after.then_some(reset);
        let when = "without automatic moves";
        says(&core, &worker.work, when, own, recovers_after).await;
        plan(&core, &pair.project, &accounts, &[], true);
        says(&core, &worker.work, "with them again", Some(free), true).await;
        assert_eq!(worker.work.told(&core).len(), 1);
        assert_no_launch(&core);
    }
}

/// The same wait for a reserve without the recovery, on an account that cannot charge: nothing would
/// bring the agent back by itself, so the full window does not stop it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_recovery_an_agent_at_a_full_account_works_on_until_a_reserve_ends() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, false).await;
    nearly_used(&core, &pair.second, 94, now() + 2 * HOUR);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    let terminal = &worker.started["terminal"];
    works_on(&core, &pair, terminal, &worker.work).await;
}
