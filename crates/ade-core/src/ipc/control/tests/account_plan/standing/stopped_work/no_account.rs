//! What the work says while no account can take its agent (docs/contracts/tasks.md 2.4): whether
//! adehq goes on by itself, and from when. The record follows the wait, and the notice comes once.
use super::{own_stops::Worker, *};
use crate::ipc::control::tests::account_plan::choice::nearly_used;

mod after_reset;
mod charge_notice;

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
    set_reset_recovery(core, owner, &worker.started["role"]["id"], on).await;
}

async fn set_reset_recovery(core: &Core, owner: &mut Client, role: &Value, on: bool) {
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
    wait("the first look of the recovery", || waits(core, reason)).await;
}

/// The same where the core looks by itself only every ten minutes. The end of the agent is stored
/// before the recovery is told of it, and a look between the two finds nothing.
async fn looks_until_it_waits_for(core: &Core, reason: &str) {
    let service = core.service();
    wait("the first look of the recovery", || {
        crate::supervisor::duty::tick(&service);
        waits(core, reason)
    })
    .await;
}

fn waits(core: &Core, reason: &str) -> Option<()> {
    let waits = "SELECT count(*) FROM recovery_episodes
                 WHERE closed_at IS NULL AND wait_reason = ?1";
    let waits: i64 = core
        .db()
        .query_row(waits, [reason], |row| row.get(0))
        .unwrap();
    (waits == 1).then_some(())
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

    const LIFT_REQUEST: &str = "test.hold_lift.request";
    core.service().trace(LIFT_REQUEST);
    lift(&core, &pair.project, &held).await;
    let timeout = std::fmt::from_fn(|f| {
        let ended = worker.work.ended(&core);
        let fields = json!({
            "reason": ended["reason"],
            "until": ended["until"],
            "goes_on": ended["goes_on"],
            "wait_over": ended["wait_over"],
        });
        writeln!(
            f,
            "what the work says after the hold (expected until {})",
            timestamp(reset)
        )?;
        writeln!(f, "work: {fields}")?;

        let store = store(&core);
        match store.try_lock() {
            Ok(store) => {
                let role = worker.started["role"]["id"].as_str().unwrap();
                let terminal = worker.started["terminal"]["id"].as_str().unwrap();
                let episode = store.open_episode(role).map(|episode| {
                    episode.map(|episode| {
                        json!({
                            "state": episode.state,
                            "reason": episode.reason,
                            "wait_reason": episode.wait_reason,
                            "account": episode.account_id,
                            "due": episode.due_at,
                            "wait_due": episode.wait_due_at,
                            "checked": episode.checked_at,
                            "probe": episode.probe,
                            "attempts": episode.attempts,
                            "deadline": episode.deadline_at,
                        })
                    })
                });
                let skips = store
                    .active_move_block(terminal)
                    .map(|block| block.map(|block| block.skipped));
                let hold = store.latest_pick_hold(&pair.second.id);
                writeln!(
                    f,
                    "open episode: {episode:?}\nblock skips: {skips:?}\nhold: {hold:?}"
                )?;
            }
            Err(error) => writeln!(f, "open episode, block skips and hold unavailable: {error}")?,
        }

        let events = match core.trace.0.try_lock() {
            Ok(events) => events.clone(),
            Err(error) => return writeln!(f, "trace unavailable: {error}"),
        };
        let Some(lift) = events
            .iter()
            .find(|event| event.stage == Stage::Core(LIFT_REQUEST))
        else {
            return writeln!(f, "lift request missing from trace");
        };
        writeln!(f, "trace since lift request:")?;
        for event in events.iter().filter(|event| event.at >= lift.at) {
            writeln!(f, "+{:?} {:?}", event.at - lift.at, event.stage)?;
        }
        Ok(())
    });
    wait(timeout, || {
        says_now(&core, &worker.work, Some(reset), true).then_some(())
    })
    .await;
    told_once(&core, &worker.work, TRIES, free);
    assert_no_launch(&core);
}

/// The same lift where the core makes no pass by itself, so that the case makes each one by hand.
/// The agent's own account resets `reset_in` from now, the person has not allowed the copy of the
/// conversation to the other account, and neither pass has run since the lift.
async fn a_hold_is_lifted(reset_in: i64) -> (Core, Client, Pair, Worker, i64) {
    let config = RECOVERY.replace("recovery_tick_ms = 50\n", "recovery_tick_ms = 600000\n");
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers(&core, &mut owner, &worker, true).await;
    let held = hold(&core, &pair.project, &pair.second).await;
    let free = millis(&held["until"]);
    let reset = now() + reset_in;
    pair.first.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    looks_until_it_waits_for(&core, "limit").await;
    says(&core, &worker.work, "behind the hold", Some(free), true).await;
    lift(&core, &pair.project, &held).await;
    (core, owner, pair, worker, reset)
}

/// The pass of the core's clock that takes a hold which is over out of the tabs' blocks.
fn the_blocks_follow_the_holds(core: &Core) {
    crate::pty::lifecycle::managed_plan::follow_holds(&core.service());
}

/// The pass of the core's clock in which a recovery that is due looks for an account.
fn the_recovery_looks(core: &Core) {
    crate::supervisor::duty::tick(&core.service());
}

/// The work names the reset of the agent's own account, and the core goes on by itself.
#[track_caller]
fn names_the_own_reset(core: &Core, worker: &Worker, when: &str, reset: i64) {
    assert!(
        says_now(core, &worker.work, Some(reset), true),
        "{when} the work names the own reset {}: {} with the recovery {:?}",
        timestamp(reset),
        worker.work.ended(core),
        episode_for(core, worker)
    );
}

/// The recovery waits for the person's word on the copy to `account`, and keeps the reset that it
/// knows.
#[track_caller]
fn waits_for_the_copy_until(core: &Core, worker: &Worker, account: &Account, reset: i64) {
    let episode = episode_for(core, worker);
    assert_eq!(
        episode.state,
        crate::store::EpisodeState::Waiting,
        "{episode:?}"
    );
    assert!(episode.closed_at.is_none(), "{episode:?}");
    assert_eq!(
        episode.wait_reason.as_deref(),
        Some("claude_copy_approval"),
        "{episode:?}"
    );
    assert_eq!(
        episode.account_id.as_deref(),
        Some(account.id.as_str()),
        "{episode:?}"
    );
    assert_eq!(episode.wait_due_at, Some(reset), "{episode:?}");
}

/// Event: the person lifts the hold and has not allowed the copy of the conversation to that
/// account. The block loses the hold, and the recovery then finds the account free and may not take
/// it. The reset of the agent's own account is known all the while: the work goes on naming it, and
/// the tab names the account that needs the permission and no time of a next look (recovery.md,
/// "What the interface shows").
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_hold_leaves_the_own_reset_on_the_work_while_the_copy_is_not_allowed() {
    let (core, mut owner, pair, worker, reset) = a_hold_is_lifted(3 * HOUR).await;
    the_blocks_follow_the_holds(&core);
    names_the_own_reset(&core, &worker, "once the hold has left the block", reset);
    the_recovery_looks(&core);
    names_the_own_reset(&core, &worker, "after the look of the recovery", reset);
    waits_for_the_copy_until(&core, &worker, &pair.second, reset);
    person_hears_the_same(
        &core,
        &worker.started["terminal"],
        &worker.work.ended(&core),
    );

    let view = limit_recovery_on_wire(&mut owner, &pair, &worker).await;
    assert_eq!(view["waiting"], "claude_copy_approval", "{view}");
    assert_eq!(view["waiting_account_id"], pair.second.id, "{view}");
    assert!(view["next_check_at"].is_null(), "{view}");
    assert!(view.get("waiting_reset_account_id").is_none(), "{view}");
    assert!(view.get("waiting_reset_at").is_none(), "{view}");
    assert_no_launch(&core);
}

/// Event: the same, and the recovery looks before the block has lost the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_own_reset_stays_on_the_work_when_the_recovery_looks_before_the_block_loses_the_hold() {
    let (core, _owner, pair, worker, reset) = a_hold_is_lifted(3 * HOUR).await;
    the_recovery_looks(&core);
    the_blocks_follow_the_holds(&core);
    names_the_own_reset(&core, &worker, "after both passes", reset);
    waits_for_the_copy_until(&core, &worker, &pair.second, reset);
    assert_no_launch(&core);
}

/// Event: the agent's own account resets in three days, and for more than a day the person does not
/// allow the copy to the account whose hold was lifted. The recovery knows that reset, so the day
/// in which nothing is known does not run: it is not given up, and the work keeps the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_knows_its_own_reset_is_not_given_up_for_a_copy_that_nobody_allows() {
    let (core, _owner, pair, worker, reset) = a_hold_is_lifted(3 * 24 * HOUR).await;
    the_blocks_follow_the_holds(&core);
    the_recovery_looks(&core);
    let waits = episode_for(&core, &worker);
    assert_eq!(
        waits.wait_reason.as_deref(),
        Some("claude_copy_approval"),
        "{waits:?}"
    );
    assert_eq!(
        waits.account_id.as_deref(),
        Some(pair.second.id.as_str()),
        "{waits:?}"
    );

    // A day of looks has passed, and the next one is due.
    {
        let store = store(&core);
        let _held = store.lock().unwrap();
        let aged = "UPDATE recovery_episodes
                    SET wait_started_at = wait_started_at - 86400000, due_at = ?1
                    WHERE closed_at IS NULL AND state = 'waiting'";
        assert_eq!(core.db().execute(aged, [now() - 1]).unwrap(), 1);
    }
    the_recovery_looks(&core);
    let after = episode_for(&core, &worker);
    assert!(
        after.closed_at.is_none() && after.state == crate::store::EpisodeState::Waiting,
        "given up although the agent's own account resets by itself: {after:?}"
    );
    names_the_own_reset(&core, &worker, "after a day without the permission", reset);
    waits_for_the_copy_until(&core, &worker, &pair.second, reset);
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
            "vendor_limit" => pair.first.reading(&core, 100, reset),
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

async fn tab_after_limit(client: &mut Client, pair: &Pair, worker: &Worker) -> Value {
    stopped_limit_tab(client, &pair.project, &worker.started["terminal"]).await
}

pub(super) async fn stopped_limit_tab(
    client: &mut Client,
    project: &str,
    terminal: &Value,
) -> Value {
    let listed = client
        .req("terminal.list", json!({"project_id": project}))
        .await;
    let tab = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
    assert_eq!(tab["agent"]["gate_stop"]["gate"], "vendor_limit");
    tab.clone()
}

pub(super) async fn window_with_limit_answer(core: &Core) -> Client {
    let features: Vec<_> = FEATURES.iter().copied().chain(["limit_goes_on"]).collect();
    let (client, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("limit_goes_on")),
        "{welcome}"
    );
    client
}

async fn limit_tab_events(core: &Core) -> Client {
    let mut window = window_with_limit_answer(core).await;
    let subscribed = window
        .req("events.subscribe", json!({"topics": ["terminals"]}))
        .await;
    ok(&subscribed);
    window.keep_events();
    window
}

async fn limit_tab_answers(window: &mut Client, worker: &Worker) -> Vec<Value> {
    limit_answers_for(window, &worker.started["terminal"]).await
}

async fn limit_answers_for(window: &mut Client, terminal: &Value) -> Vec<Value> {
    limit_answers(&limit_updates_for(window, terminal).await)
}

async fn limit_updates_for(window: &mut Client, terminal: &Value) -> Vec<Value> {
    // The outbox sends queued events before the reply to this request. This also
    // lets us check that a write published no new answer.
    window.id += 1;
    let id = window.id;
    window
        .send(&json!({"t":"req", "id":id, "op":"core.status", "args":{}}))
        .await;
    let mut updates = Vec::new();
    loop {
        let frame = window.read().await;
        if frame["id"] == id {
            ok(&frame);
            return updates;
        }
        if frame["name"] == "terminal.updated" && frame["data"]["terminal"]["id"] == terminal["id"]
        {
            updates.push(frame);
        }
    }
}

async fn waiting_to_recover() -> (Core, Client, Pair, Worker) {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, true).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);
    waits_for(&core, "limit").await;
    (core, owner, pair, worker)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_waits_for_proof_from_its_only_antigravity_successor() {
    use crate::ipc::control::tests::account_plan::failed_answers::agy_without_version_reply;

    let (core, mut owner, pair, worker) = waiting_to_recover().await;
    let (successor, _, launches) = agy_without_version_reply(&core, &mut owner).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&successor, None)],
        &[],
        true,
    );
    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    let role = worker.started["role"]["id"].as_str().unwrap();
    let shared = store(&core);
    let proof_wait = wait("the open proof wait on the Antigravity successor", || {
        let episode = shared.lock().unwrap().open_episode(role).unwrap()?;
        (episode.state == crate::store::EpisodeState::Waiting
            && episode.wait_reason.as_deref() == Some(crate::pty::ANTIGRAVITY_PROOF)
            && episode.account_id.as_deref() == Some(successor.id.as_str())
            && episode.wait_due_at.is_none()
            && episode.attempts == 0)
            .then_some(episode.id)
    })
    .await;
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert!(
        tab["limit_goes_on"].is_null(),
        "the successor still needs proof: {tab}"
    );
    assert!(launches.try_recv().is_err());

    let overage = json!({"account_id": successor.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait(
        "the proof wait ends when the successor can cost extra",
        || {
            let episode = shared.lock().unwrap().last_episode(role).unwrap()?;
            (episode.id == proof_wait
                && episode.state == crate::store::EpisodeState::Failed
                && episode.reason.as_deref() == Some("metered")
                && episode.attempts == 0)
                .then_some(())
        },
    )
    .await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(
        tab["limit_goes_on"], false,
        "the last successor can cost extra: {tab}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_stays_stopped_without_a_model_on_its_only_antigravity_successor() {
    use crate::ipc::control::tests::account_plan::failed_answers::agy;

    let (core, mut owner, pair, worker) = waiting_to_recover().await;
    let (successor, _, launches) = agy(&core, &mut owner).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&successor, None)],
        &[],
        true,
    );
    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    let role = worker.started["role"]["id"].as_str().unwrap();
    let shared = store(&core);
    wait("recovery ends without a usable Antigravity model", || {
        let episode = shared.lock().unwrap().last_episode(role).unwrap()?;
        (episode.state == crate::store::EpisodeState::Failed
            && episode.reason.as_deref() == Some("metered")
            && episode.attempts == 0)
            .then_some(())
    })
    .await;
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(
        tab["limit_goes_on"], false,
        "the only successor has no usable model: {tab}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_answers_once_when_the_move_finds_no_account() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, false).await;
    let mut window = limit_tab_events(&core).await;
    pair.second.reading(&core, 100, now() + 2 * HOUR);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);

    wait("the limit stop after the move gives up", || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|event| {
                event.stage == Stage::Core("notifications.gate_stop")
                    && worker.started["terminal"]["id"] == event.tag
            })
            .then_some(())
    })
    .await;
    let updates = limit_updates_for(&mut window, &worker.started["terminal"]).await;
    let has_gate_stop = |frame: &Value| !frame["data"]["terminal"]["agent"]["gate_stop"].is_null();
    let first_stop = updates
        .iter()
        .position(has_gate_stop)
        .unwrap_or_else(|| panic!("the tab sends the limit stop: {updates:#?}"));
    let (before_stop, after_stop) = updates.split_at(first_stop);
    assert!(
        limit_answers(before_stop).iter().all(Value::is_null),
        "updates without a limit stop carry no limit answer: {before_stop:#?}"
    );
    assert!(
        after_stop.iter().all(has_gate_stop),
        "updates after the first limit stop keep that stop: {after_stop:#?}"
    );
    assert_eq!(
        limit_answers(after_stop),
        vec![Value::Null, json!(false)],
        "the move starts unanswered and sends one manual-start answer when it gives up: {updates:#?}"
    );
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert!(tab["account_move_blocked"].is_null(), "{tab}");
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_does_not_disclaim_a_move_that_takes_the_agent() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, false).await;
    let mut window = limit_tab_events(&core).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.second.reading(&core, 20, now() + 2 * HOUR);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);

    wait("the successor starts", || {
        terminal_generation(&core, &worker.started["terminal"], 2)
    })
    .await;
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    let answers = limit_tab_answers(&mut window, &worker).await;
    assert_eq!(answers.first(), Some(&Value::Null), "{answers:?}");
    assert!(!answers.contains(&json!(false)), "{answers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_answers_once_when_recovery_runs_out_of_time() {
    let (core, _, pair, worker) = waiting_to_recover().await;
    let mut window = limit_tab_events(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true
    );
    deadline_passes(&core);
    wait("recovery closed as failed", || {
        let sql = "SELECT count(*) FROM recovery_episodes
                   WHERE state = 'failed' AND closed_at IS NOT NULL";
        let closed: i64 = core.db().query_row(sql, [], |row| row.get(0)).unwrap();
        (closed == 1).then_some(())
    })
    .await;
    // The list takes the same store lock as the writer, including its publication.
    let mut fresh = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut fresh, &pair, &worker).await;
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        vec![json!(false)],
        "exhausting the recovery sends the stopped tab once"
    );
    assert_eq!(tab["limit_goes_on"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_answers_once_when_the_owner_stops_a_waiting_recovery() {
    let (core, mut owner, pair, worker) = waiting_to_recover().await;
    let mut window = limit_tab_events(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true
    );
    let stop = json!({
        "role_id": worker.started["role"]["id"],
        "expect_generation": worker.started["terminal"]["generation"],
        "grace_ms": 0
    });
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        vec![json!(false)],
        "calling off the recovery sends the stopped tab once"
    );
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_recovery_being_turned_off() {
    let (core, mut owner, pair, worker) = waiting_to_recover().await;
    let mut window = window_with_limit_answer(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true
    );
    let mut events = limit_tab_events(&core).await;

    recovers(&core, &mut owner, &worker, false).await;
    assert_eq!(
        limit_tab_answers(&mut events, &worker).await,
        vec![json!(false)],
        "switching off an armed recovery sends the stopped tab once"
    );
    recovers(&core, &mut owner, &worker, true).await;
    assert!(
        limit_tab_answers(&mut events, &worker).await.is_empty(),
        "turning recovery on after the end gives no new answer for this stop"
    );
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_changed_terms_and_ignores_the_same_reading() {
    let (core, mut owner, pair, worker) = waiting_to_recover().await;
    let mut window = window_with_limit_answer(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true
    );
    let mut events = limit_tab_events(&core).await;

    let possible = json!({"account_id":pair.first.id, "overage":"possible"});
    ok(&owner.req("account.update", possible).await);
    assert_eq!(
        limit_tab_answers(&mut events, &worker).await,
        vec![json!(false)],
        "possible overage sends the stopped tab once"
    );
    for _ in 0..2 {
        let check = json!({"account_id":pair.first.id});
        ok(&owner.req("account.check_sign_in", check).await);
        assert!(
            limit_tab_answers(&mut events, &worker).await.is_empty(),
            "reading the same account terms sends no stopped tab"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_the_last_successor_leaving_the_plan() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, true).await;
    let successor_reset = now() + 2 * HOUR;
    pair.second.reading(&core, 100, successor_reset);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);
    waits_for(&core, "limit").await;

    let mut during = limit_tab_events(&core).await;
    during.keep_events();
    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait(
        "an open limit wait on the second account with no launch attempt",
        || {
            let waiting = "SELECT count(*) FROM recovery_episodes
          WHERE role_id = ?1 AND closed_at IS NULL AND state = 'waiting'
          AND wait_reason = 'limit' AND account_id = ?2 AND wait_due_at = ?3 AND attempts = 0";
            let count: i64 = core
                .db()
                .query_row(
                    waiting,
                    params![
                        worker.started["role"]["id"].as_str(),
                        pair.second.id,
                        successor_reset
                    ],
                    |row| row.get(0),
                )
                .unwrap();
            (count == 1).then_some(())
        },
    )
    .await;
    assert_no_launch(&core);
    let updates = limit_tab_answers(&mut during, &worker).await;
    assert!(
        !updates.contains(&json!(false)),
        "the tab stays automatic or undecided: {updates:?}"
    );
    let mut window = limit_tab_events(&core).await;
    window.keep_events();
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true,
        "the agent will go on after the second account's reset"
    );

    let mut editor = directory_test_picker(&core).await;
    let shown = editor
        .req("account.plan.get", json!({"project_id": pair.project}))
        .await;
    let saved = json!({
        "project_id": pair.project, "revision": ok(&shown)["revision"],
        "plan": {"auto_move": true, "allowed": [{
            "account_id": pair.first.id, "client": pair.first.client, "spend_cap": null,
            "limit_share_percent": null, "five_hour_share_percent": null
        }], "overflow": []}
    });
    ok(&editor.req("account.plan.set", saved).await);
    // Join the same project check as the request before taking the event count.
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Project(pair.project.clone()));
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        vec![json!(false)],
        "removing the last eligible successor sends one manual-start answer"
    );

    let stop = json!({
        "role_id": worker.started["role"]["id"],
        "expect_generation": worker.started["terminal"]["generation"],
        "grace_ms": 0
    });
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    assert!(
        limit_tab_answers(&mut window, &worker).await.is_empty(),
        "ending that recovery does not repeat the manual-start answer"
    );
}

async fn all_accounts_limit_team() -> (Core, Client, Pair, Worker) {
    // Drive recovery explicitly so background passes cannot supply the account event under test.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    crate::ipc::control::tests::account_plan::all_accounts::works_on_all(&core, &pair.project);
    recovers(&core, &mut owner, &worker, true).await;
    (core, owner, pair, worker)
}

async fn wait_at_all_accounts_limit(core: &Core, owner: &mut Client, pair: &Pair, worker: &Worker) {
    pair.second.reading(core, 100, now() + 2 * HOUR);
    pair.first.reading(core, 100, now() + 3 * HOUR);
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Project(pair.project.clone()));
    stopped(core, &worker.started["terminal"]).await;
    looks_until_it_waits_for(core, "limit").await;
    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_waits_for_a_planned_successor_at_its_limit() {
    // Drive the same order as the forced limit-tab probe: wait, change the payer, then look again.
    let config = RECOVERY.replace("recovery_tick_ms = 50\n", "recovery_tick_ms = 600000\n");
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers(&core, &mut owner, &worker, true).await;
    let successor_reset = now() + 2 * HOUR;
    pair.second.reading(&core, 100, successor_reset);
    pair.first.reading(&core, 100, successor_reset + HOUR);
    check_gates(&core, &pair.project);
    looks_until_it_waits_for(&core, "limit").await;

    let service = core.service();
    let store = service.store_handle().unwrap();
    let role = worker.started["role"]["id"].as_str().unwrap();
    let generation = worker.started["terminal"]["generation"].as_u64().unwrap();
    let episode = || store.lock().unwrap().episode_of(role, generation).unwrap();
    let before = episode().expect("the limit stop opened a recovery");
    assert_eq!(before.account_id.as_deref(), Some(pair.first.id.as_str()));
    let departures = store.lock().unwrap().departures(role).unwrap();
    assert!(!departures.contains(&pair.second.id));
    let checked = before
        .checked_at
        .expect("the initial limit wait was checked");
    wait("the payer edit can be newer than the first look", || {
        (now() > checked).then_some(())
    })
    .await;

    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    crate::supervisor::duty::tick(&service);
    let after = episode().expect("the recovery survives its payer changing");
    assert_eq!(
        after.state,
        crate::store::EpisodeState::Waiting,
        "the recovery waits for the free successor's known reset: {after:?}"
    );
    assert!(after.closed_at.is_none(), "{after:?}");
    assert_eq!(after.wait_reason.as_deref(), Some("limit"), "{after:?}");
    assert_eq!(after.account_id.as_deref(), Some(pair.second.id.as_str()));
    assert_eq!(after.wait_due_at, Some(successor_reset));
    assert_eq!(after.attempts, 0);
    assert_no_launch(&core);

    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(tab["limit_goes_on"], true, "{tab}");

    if !require_probe() {
        return;
    }
    let second_before = vendor.asked_of(&pair.second);
    let all_before = vendor.asked();
    let status_before = vendor.status_after.lock().unwrap().len();
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(pair.second.home.clone(), false);
    service.accounts.proofs.age(6 * MINUTE);
    own_stops::reset_comes(&core, successor_reset);
    // The account's fresh answer comes from the program when recovery next looks.
    pair.second
        .reading_at(&core, 100, now() - 1, now() - 6 * MINUTE);
    crate::supervisor::duty::tick(&service);
    let launched = last_launch(&core);
    assert_eq!(
        launched.env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(pair.second.home.as_os_str())
    );
    assert_no_launch(&core);
    assert!(
        vendor.asked_of(&pair.second) > second_before,
        "the successor was asked about its charges and limits"
    );
    let after = vendor.status_after.lock().unwrap();
    assert!(
        after[status_before..]
            .iter()
            .any(|asked| *asked > all_before),
        "the successor was asked who pays after its fresh reading: {after:?}"
    );
}

async fn before_successor_choice() -> (Core, Client, Pair, Worker, i64) {
    let config = RECOVERY.replace("recovery_tick_ms = 50\n", "recovery_tick_ms = 600000\n");
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers(&core, &mut owner, &worker, true).await;
    let reset = now() + 2 * HOUR;
    pair.second.reading(&core, 100, reset);
    pair.first.reading(&core, 100, reset + HOUR);
    check_gates(&core, &pair.project);
    looks_until_it_waits_for(&core, "limit").await;
    let checked = episode_for(&core, &worker).checked_at.unwrap();
    wait("an account edit can wake the recovery", || {
        (now() > checked).then_some(())
    })
    .await;
    (core, owner, pair, worker, reset)
}

fn episode_for(core: &Core, worker: &Worker) -> crate::store::Episode {
    let role = worker.started["role"]["id"].as_str().unwrap();
    let generation = worker.started["terminal"]["generation"].as_u64().unwrap();
    store(core)
        .lock()
        .unwrap()
        .episode_of(role, generation)
        .unwrap()
        .unwrap()
}

async fn the_source_becomes_paid(core: &Core, owner: &mut Client, pair: &Pair) {
    let overage = json!({"account_id": pair.first.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    crate::supervisor::duty::tick(&core.service());
}

async fn limit_recovery_on_wire(owner: &mut Client, pair: &Pair, worker: &Worker) -> Value {
    let response = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    ok(&response)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["id"] == worker.started["role"]["id"])
        .expect("the stopped role is listed")["recovery"]
        .clone()
}

fn lose_the_successor_reading(core: &Core, pair: &Pair, worker: &Worker) {
    let episode = episode_for(core, worker);
    let store = store(core);
    {
        let _held = store.lock().unwrap();
        let db = core.db();
        db.execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&pair.second.id],
        )
        .unwrap();
        db.execute(
            "UPDATE recovery_episodes SET due_at = ?1 WHERE id = ?2",
            params![now() - 1, episode.id],
        )
        .unwrap();
    }
    crate::supervisor::duty::tick(&core.service());
    let after = episode_for(core, worker);
    assert_eq!(after.account_id.as_deref(), Some(pair.second.id.as_str()));
    assert_eq!(after.wait_reason.as_deref(), Some("reading"), "{after:?}");
    assert!(after.wait_due_at.is_none(), "{after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_copy_approval_and_sign_in_name_the_waiting_account() {
    let (core, mut owner, pair, worker, _) = before_successor_choice().await;
    let episode = episode_for(&core, &worker);
    let handle = store(&core);
    for reason in [
        "claude_copy_approval",
        "sign_in",
        "reading",
        "limit",
        "busy",
    ] {
        {
            let _held = handle.lock().unwrap();
            core.db()
                .execute(
                    "UPDATE recovery_episodes SET wait_reason = ?1, account_id = ?2 WHERE id = ?3",
                    params![reason, pair.second.id, episode.id],
                )
                .unwrap();
        }
        let view = limit_recovery_on_wire(&mut owner, &pair, &worker).await;
        assert_eq!(view["waiting"], reason, "{view}");
        if matches!(reason, "claude_copy_approval" | "sign_in") {
            assert_eq!(view["waiting_account_id"], pair.second.id, "{view}");
            assert!(view["next_check_at"].is_null(), "{view}");
        } else {
            assert!(view.get("waiting_account_id").is_none(), "{view}");
        }
    }
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_recovery_names_only_another_accounts_known_limit_reset() {
    let (core, mut owner, pair, worker, reset) = before_successor_choice().await;
    let own = limit_recovery_on_wire(&mut owner, &pair, &worker).await;
    assert_eq!(own["waiting"], "limit", "{own}");
    assert!(own.get("waiting_reset_account_id").is_none(), "{own}");
    assert!(own.get("waiting_reset_at").is_none(), "{own}");

    the_source_becomes_paid(&core, &mut owner, &pair).await;
    let other = limit_recovery_on_wire(&mut owner, &pair, &worker).await;
    assert_eq!(other["waiting_reset_account_id"], pair.second.id, "{other}");
    assert_eq!(other["waiting_reset_at"], timestamp(reset), "{other}");
    assert_ne!(other["next_check_at"], other["waiting_reset_at"], "{other}");
    assert!(other.get("waiting_account_id").is_none(), "{other}");
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert_eq!(
        tab["agent"]["gate_stop"]["resets_at"],
        timestamp(reset + HOUR),
        "the vendor stop still describes the source account: {tab}"
    );

    lose_the_successor_reading(&core, &pair, &worker);
    let reading = limit_recovery_on_wire(&mut owner, &pair, &worker).await;
    assert_eq!(reading["waiting"], "reading", "{reading}");
    assert!(
        reading.get("waiting_reset_account_id").is_none(),
        "{reading}"
    );
    assert!(reading.get("waiting_reset_at").is_none(), "{reading}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn losing_a_timed_reset_sends_one_undecided_tab_answer_on_the_same_account() {
    let (core, mut owner, pair, worker, _) = before_successor_choice().await;
    the_source_becomes_paid(&core, &mut owner, &pair).await;
    let mut window = limit_tab_events(&core).await;
    window.keep_events();
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true
    );

    lose_the_successor_reading(&core, &pair, &worker);
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        vec![Value::Null],
        "the open tab loses the timed answer exactly once"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_asks_for_sign_in_again_before_another_accounts_reset() {
    if !require_probe() {
        return;
    }
    let (core, mut owner, pair, worker, reset) = before_successor_choice().await;
    let silent = Account::register(
        &core,
        &mut owner,
        "silent",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    silent.reading(&core, 20, reset);
    fs::write(silent.home.join("auth-method"), "silent").unwrap();
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&silent, None), (&pair.second, None)],
        &[],
        true,
    );
    core.service().accounts.proofs.age(6 * MINUTE);
    let began = now();
    the_source_becomes_paid(&core, &mut owner, &pair).await;
    let after = episode_for(&core, &worker);
    assert!(
        silent.home.join("asked").is_file(),
        "the account with room was asked who is signed in: {after:?}"
    );
    assert_eq!(
        after.wait_reason.as_deref(),
        Some("sign_in_check"),
        "{after:?}"
    );
    assert!(after.wait_due_at.is_none(), "{after:?}");
    let next = after
        .due_at
        .expect("the next sign-in question is scheduled");
    assert!(
        (began + MINUTE..=now() + MINUTE).contains(&next),
        "{after:?}"
    );
    assert_eq!(after.attempts, 0);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_waits_for_the_first_eligible_reset_including_a_hold() {
    for held in [false, true] {
        let (core, mut owner, pair, worker, second_reset) = before_successor_choice().await;
        let third = Account::register(&core, &mut owner, "third", pair.second.client, false).await;
        let third_reset = second_reset - HOUR;
        third.reading(&core, 100, third_reset);
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None), (&third, None)],
            &[],
            true,
        );
        if held {
            write_hold(&store(&core), &third.id, second_reset + HOUR);
        }
        the_source_becomes_paid(&core, &mut owner, &pair).await;
        let expected = if held {
            (&pair.second, second_reset)
        } else {
            (&third, third_reset)
        };
        let after = episode_for(&core, &worker);
        assert_eq!(
            after.state,
            crate::store::EpisodeState::Waiting,
            "{after:?}"
        );
        assert_eq!(
            after.account_id.as_deref(),
            Some(expected.0.id.as_str()),
            "{after:?}"
        );
        assert_eq!(after.wait_due_at, Some(expected.1), "{after:?}");
        assert_eq!(after.attempts, 0, "{after:?}");
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_looks_again_for_a_free_successor_without_a_reset() {
    let (core, mut owner, pair, worker, _) = before_successor_choice().await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&pair.second.id],
        )
        .unwrap();
    let start = now();
    the_source_becomes_paid(&core, &mut owner, &pair).await;
    let after = episode_for(&core, &worker);
    assert_eq!(
        after.state,
        crate::store::EpisodeState::Waiting,
        "{after:?}"
    );
    assert_eq!(after.wait_reason.as_deref(), Some("reading"), "{after:?}");
    assert_eq!(after.account_id.as_deref(), Some(pair.second.id.as_str()));
    assert_eq!(after.wait_due_at, None);
    assert_eq!(after.probe, 1);
    let next = after.due_at.expect("the next look is scheduled");
    assert!(
        (start + MINUTE..=now() + MINUTE).contains(&next),
        "{after:?}"
    );
    assert_eq!(after.attempts, 0);
    let mut window = window_with_limit_answer(&core).await;
    let tab = tab_after_limit(&mut window, &pair, &worker).await;
    assert!(
        tab["limit_goes_on"].is_null(),
        "a wait for a reading cannot say whether the agent goes on: {tab}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_does_not_wait_for_an_ineligible_successor() {
    for why in ["metered", "signed_out", "removed_from_plan"] {
        let (core, mut owner, pair, worker, _) = before_successor_choice().await;
        match why {
            "metered" => {
                let overage = json!({"account_id": pair.second.id, "overage": "possible"});
                ok(&owner.req("account.update", overage).await);
            }
            "signed_out" => {
                core.db()
                    .execute(
                        "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out',
                         '$.method', NULL) WHERE id = ?1",
                        [&pair.second.id],
                    )
                    .unwrap();
            }
            _ => plan(&core, &pair.project, &[(&pair.first, None)], &[], true),
        }
        the_source_becomes_paid(&core, &mut owner, &pair).await;
        let after = episode_for(&core, &worker);
        assert_eq!(
            after.state,
            crate::store::EpisodeState::Failed,
            "{why}: {after:?}"
        );
        assert!(after.closed_at.is_some(), "{why}: {after:?}");
        assert_eq!(after.attempts, 0, "{why}: {after:?}");
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_a_subscription_becoming_a_key() {
    let (core, mut owner, pair, worker) = all_accounts_limit_team().await;
    wait_at_all_accounts_limit(&core, &mut owner, &pair, &worker).await;
    let mut window = limit_tab_events(&core).await;
    assert!(tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"].is_null());

    let update = json!({"account_id": pair.second.id, "kind": "api_key"});
    core.db()
        .execute_batch(
            "CREATE TRIGGER deny_key BEFORE UPDATE OF kind ON accounts
             WHEN NEW.kind = 'api_key' BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
        )
        .unwrap();
    let failed = owner.req("account.update", update.clone()).await;
    assert_eq!(failed["error"]["code"], "internal", "{failed}");
    assert!(limit_tab_answers(&mut window, &worker).await.is_empty());
    assert!(tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"].is_null());
    core.db().execute_batch("DROP TRIGGER deny_key").unwrap();

    ok(&owner.req("account.update", update).await);
    let answers = limit_tab_answers(&mut window, &worker).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );
    assert_eq!(
        answers,
        vec![json!(false)],
        "ADE-1032 kind change sends one manual-start answer"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_a_retired_profile() {
    use crate::wire::accounts::{
        FEATURE, MODEL_CATALOG_FEATURE, PROFILE_RECOVERY_FEATURE, PROFILE_STATUS_FEATURE,
    };

    let (core, mut owner, pair, worker) = all_accounts_limit_team().await;
    let _codex = fake_codex(&core);
    let old = Account::register(&core, &mut owner, "old-codex", AccountClient::Codex, false).await;
    old.reading(&core, 100, now() + 2 * HOUR);
    let overage = json!({"account_id": pair.second.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait_at_all_accounts_limit(&core, &mut owner, &pair, &worker).await;

    // As in the profile recovery fixtures, the fake can report the same ID for a path
    // after replacement. Seed the identity from the previous directory.
    core.db()
        .execute(
            "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
            params!["fixture-prior-home-id", old.id],
        )
        .unwrap();
    let features = [
        FEATURE,
        MODEL_CATALOG_FEATURE,
        PROFILE_STATUS_FEATURE,
        PROFILE_RECOVERY_FEATURE,
    ];
    let (mut profile_owner, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!(PROFILE_RECOVERY_FEATURE)),
        "{welcome}"
    );
    let review = profile_owner
        .req("account.profile.review", json!({"account_id": old.id}))
        .await;
    let confirm = json!({
        "review_id": ok(&review)["review_id"],
        "accept_new_registration": true
    });
    let mut window = limit_tab_events(&core).await;
    assert!(tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"].is_null());

    let op_id = Uuid::now_v7();
    ok(&profile_owner
        .mutation("account.profile.confirm", confirm.clone(), op_id)
        .await);
    let answers = limit_tab_answers(&mut window, &worker).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );
    assert_eq!(
        answers,
        vec![json!(false)],
        "ADE-1032 profile retirement sends one manual-start answer"
    );
    ok(&profile_owner
        .mutation("account.profile.confirm", confirm, op_id)
        .await);
    assert!(limit_tab_answers(&mut window, &worker).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_a_new_subscription_without_a_sign_in_answer() {
    let (core, mut owner, pair, worker) = all_accounts_limit_team().await;
    let overage = json!({"account_id": pair.second.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait_at_all_accounts_limit(&core, &mut owner, &pair, &worker).await;
    let mut window = limit_tab_events(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );

    let home = core.root.path().join("new-subscription");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("auth-method"), "silent").unwrap();
    Account::register(
        &core,
        &mut owner,
        "new-subscription",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let answers = limit_tab_answers(&mut window, &worker).await;
    assert!(
        tab_after_limit(&mut window, &pair, &worker)
            .await
            .get("limit_goes_on")
            .is_none()
    );
    assert_eq!(
        answers,
        vec![Value::Null],
        "ADE-1032 new subscription clears the manual-start answer once"
    );

    let request = json!({
        "client": "claude_code", "kind": "subscription", "label": "another", "overage": "none"
    });
    ok(&owner
        .mutation("account.create", request, Uuid::now_v7())
        .await);
    assert!(limit_tab_answers(&mut window, &worker).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_does_not_change_when_a_created_subscription_is_signed_out() {
    let (core, mut owner, pair, worker) = all_accounts_limit_team().await;
    let overage = json!({"account_id": pair.second.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait_at_all_accounts_limit(&core, &mut owner, &pair, &worker).await;
    let mut window = limit_tab_events(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );

    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(|ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["mcp", "serve"] {
                claude_answers::answer(&ctx);
            } else if claude_answers::asked(&args) {
                // Registration asks about quota first. The signed-out reply leads to auth status.
                claude_answers::nobody(&ctx);
            } else if args == ["auth", "status"] || args == ["--safe-mode", "auth", "status"] {
                let env = ctx.environment();
                let home = env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap();
                let answer = json!({"configDirectory": Path::new(home), "authMethod": "none"});
                ctx.write_out(answer.to_string().as_bytes()).unwrap();
                ctx.exit(1);
            }
        }),
    );
    let request = json!({
        "client": "claude_code", "kind": "subscription", "label": "signed out", "overage": "none"
    });
    let created = owner
        .mutation("account.create", request, Uuid::now_v7())
        .await;
    let id = &ok(&created)["account"]["id"];
    let listed = owner.req("account.list", json!({})).await;
    let account = ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| &account["id"] == id)
        .unwrap();
    assert_eq!(account["sign_in"]["state"], "signed_out");
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        Vec::<Value>::new(),
        "creating a signed-out subscription leaves the stopped tab alone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_a_subscription_added_by_import() {
    let (core, mut owner, pair, worker) = all_accounts_limit_team().await;
    let overage = json!({"account_id": pair.second.id, "overage": "possible"});
    ok(&owner.req("account.update", overage).await);
    wait_at_all_accounts_limit(&core, &mut owner, &pair, &worker).await;
    let mut window = limit_tab_events(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );

    let root = core.root.path();
    let home = root.join("imported-subscription");
    fs::create_dir(&home).unwrap();
    let accounts = root.join("accounts.json");
    fs::write(
        &accounts,
        json!({"accounts":[{"id":"imported","client":"claude","configDir":home}]}).to_string(),
    )
    .unwrap();
    let compact = root.join("compact.json");
    fs::write(&compact, r#"{"sessions":[]}"#).unwrap();
    let request = json!({
        "accounts_path": accounts, "compact_path": compact, "choices": {
            "holds_reviewed": true, "accounts": [
                {"kind": "subscription", "overage": "none", "reviewed": true}
            ]
        }
    });
    let preview = owner.req("account.import.preview", request).await;
    assert_eq!(ok(&preview)["ready"], true, "{preview}");
    let confirm = json!({"preview_id": ok(&preview)["preview_id"]});
    let receipt = owner.req("account.import.confirm", confirm.clone()).await;
    assert_eq!(ok(&receipt)["accounts"], 1, "{receipt}");
    assert_eq!(
        limit_tab_answers(&mut window, &worker).await,
        vec![Value::Null],
        "importing a subscription clears the manual-start answer once"
    );
    ok(&owner.req("account.import.confirm", confirm).await);
    assert!(limit_tab_answers(&mut window, &worker).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_follows_a_successor_without_a_retry_date() {
    let asks = has_a_probe();
    let config = if asks {
        format!("{RECOVERY}reading_min_interval_ms = 1\n")
    } else {
        RECOVERY.to_owned()
    };
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers(&core, &mut owner, &worker, false).await;

    let free = now() + 2 * HOUR;
    let (retry, client_version) = if asks {
        // The worker is already running. The successor's usage probe sees the older Claude Code.
        let bin = core.root.path().canonicalize().unwrap().join("bin");
        fs::write(bin.join("claude-version"), "2.1.317").unwrap();
        fs::write(bin.join("claude"), "2.1.317").unwrap();
        core.service().accounts.proofs.age(MINUTE);
        under_lock(&core, || {
            pair.second.reading_at(&core, 20, free, now() - 10 * MINUTE);
        });
        (None, Some("too_old"))
    } else {
        // Windows cannot prove a wait for a client upgrade without the Claude usage probe.
        // Use its known reset until ADE-1018 enables the probe, then remove this branch.
        nearly_used(&core, &pair.second, 94, free);
        (Some(free), None)
    };
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    // The account clock can stop the agent first. Join this project check so it
    // cannot pick up the later plan change alongside the check for that change.
    let service = core.service();
    let scope = GateScope::Project(pair.project.clone());
    tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
        .await
        .unwrap();
    says(&core, &worker.work, "at the stop", retry, true).await;

    let mut editor = directory_test_picker(&core).await;
    let mut events = window_with_limit_answer(&core).await;
    let subscribed = events
        .req(
            "events.subscribe",
            json!({"topics": ["terminals"], "snapshot": true}),
        )
        .await;
    assert!(ok(&subscribed)["snapshot"]["terminals"].is_array());

    set_moves_through_plan(&mut editor, &pair.project, false).await;
    let stopped = wait_for_limit_tab_updates(&mut events, &worker).await;
    assert_eq!(
        limit_answers(&stopped),
        vec![json!(false)],
        "switching off moves sends the stopped tab before moves go on again: {stopped:#?}"
    );
    let mut window = window_with_limit_answer(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        false
    );

    set_moves_through_plan(&mut editor, &pair.project, true).await;
    let mut updates = wait_for_limit_tab_updates(&mut events, &worker).await;
    // Keep listening through another look, so a late duplicate still fails the count.
    tokio::time::sleep(Duration::from_secs(1)).await;
    updates.extend(limit_updates_for(&mut events, &worker.started["terminal"]).await);
    assert_eq!(
        limit_answers(&updates),
        vec![json!(true)],
        "switching on moves sends the stopped tab with its known successor: {updates:#?}"
    );
    let skips = &updates[0]["data"]["terminal"]["account_move_blocked"]["skipped"];
    let skip = skips
        .as_array()
        .and_then(|skips| {
            skips
                .iter()
                .find(|skip| skip["account_id"] == pair.second.id)
        })
        .unwrap_or_else(|| panic!("the true event names the successor: {skips}"));
    assert_eq!(
        skip["until"],
        json!(retry.map(timestamp)),
        "the true event reports the successor's retry date: {updates:#?}"
    );
    assert_eq!(
        skip["client_version"],
        json!(client_version),
        "the true event reports the successor's client version: {updates:#?}"
    );
}

async fn set_moves_through_plan(editor: &mut Client, project: &str, auto_move: bool) {
    let shown = editor
        .req("account.plan.get", json!({"project_id": project}))
        .await;
    let shown = ok(&shown);
    let mut plan = shown["plan"].clone();
    plan["auto_move"] = json!(auto_move);
    let saved = editor
        .req(
            "account.plan.set",
            json!({"project_id": project, "revision": shown["revision"], "plan": plan}),
        )
        .await;
    assert_eq!(ok(&saved)["plan"]["auto_move"], auto_move);
}

fn limit_answers(updates: &[Value]) -> Vec<Value> {
    updates
        .iter()
        .map(|frame| frame["data"]["terminal"]["limit_goes_on"].clone())
        .collect()
}

async fn wait_for_limit_tab_updates(events: &mut Client, worker: &Worker) -> Vec<Value> {
    tokio::time::timeout(BOUND, async {
        loop {
            let updates = limit_updates_for(events, &worker.started["terminal"]).await;
            if !updates.is_empty() {
                return updates;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stopped tab sends its answer to the saved plan")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_distinguishes_a_successor_retry_from_a_manual_start() {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, false).await;
    let free = now() + 2 * HOUR;
    nearly_used(&core, &pair.second, 94, free);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    check_gates(&core, &pair.project);
    says(&core, &worker.work, "at the stop", Some(free), true).await;
    let mut window = window_with_limit_answer(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true,
        "another account can take the agent even with recovery off"
    );
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let tab = tokio::time::timeout(BOUND, async {
        loop {
            let tab = tab_after_limit(&mut window, &pair, &worker).await;
            if !tab["limit_goes_on"].is_null() {
                return tab;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the tab decides after the successor leaves the plan");
    assert_eq!(
        tab["limit_goes_on"], false,
        "without an automatic move or recovery the agent stays stopped"
    );
    assert!(
        tab_after_limit(&mut owner, &pair, &worker)
            .await
            .get("limit_goes_on")
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_knows_which_saved_terms_prevent_recovery() {
    let (core, _owner, pair, worker) = waiting_to_recover().await;
    let mut window = window_with_limit_answer(&core).await;
    assert_eq!(
        tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
        true,
        "a recovery on the subscription has no known billing refusal"
    );

    let set_overage = "UPDATE accounts SET overage = ?1 WHERE id = ?2";
    for overage in ["possible", "unknown"] {
        assert_eq!(
            core.db()
                .execute(set_overage, [overage, &pair.first.id])
                .unwrap(),
            1
        );
        assert_eq!(
            tab_after_limit(&mut window, &pair, &worker).await["limit_goes_on"],
            false,
            "overage {overage} cannot authorize recovery"
        );
    }
    let payer_unread = "UPDATE accounts SET overage = 'none',
        sign_in = json_remove(sign_in, '$.method') WHERE id = ?1";
    assert_eq!(
        core.db().execute(payer_unread, [&pair.first.id]).unwrap(),
        1
    );
    assert!(
        tab_after_limit(&mut window, &pair, &worker)
            .await
            .get("limit_goes_on")
            .is_none(),
        "a payer the client has not reported is still unanswered"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_old_account_editors_wake_a_waiting_worker_when_switching_is_enabled() {
    for managed in [false, true] {
        let config = RECOVERY.replace("recovery_tick_ms = 50\n", "recovery_tick_ms = 600000\n");
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            &config,
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        if !managed {
            // Keep the fixture pool in the legacy format, before any agent starts.
            let handle = store(&core);
            let _held = handle.lock().unwrap();
            let legacy = "UPDATE project_account_settings SET plan_mode = 'legacy'
                          WHERE project_id = ?1";
            assert_eq!(core.db().execute(legacy, [&pair.project]).unwrap(), 1);
        }

        let modern_features: Vec<_> = FEATURES
            .iter()
            .copied()
            .chain(["account_limit_policy", "account_plan"])
            .collect();
        let (mut modern, _) = core.hello(core.owner_pid, None, &modern_features).await;
        let project = json!({"project_id": pair.project});
        let initial = modern
            .req("account.limit_policy.get", project.clone())
            .await;
        let wait_policy = json!({"used_percent": 87, "action": "wait_for_reset"});
        let set_wait = modern
            .req(
                "account.limit_policy.set",
                json!({
                    "project_id": pair.project,
                    "expected_revision": ok(&initial)["revision"],
                    "policy": wait_policy,
                }),
            )
            .await;
        assert_eq!(ok(&set_wait)["effective"], wait_policy);
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers(&core, &mut owner, &worker, true).await;
        pair.second.reading(&core, 100, now() + 2 * HOUR);
        pair.first.reading(&core, 100, now() + 3 * HOUR);
        check_gates(&core, &pair.project);
        looks_until_it_waits_for(&core, "limit").await;

        let before = episode_for(&core, &worker);
        let checked = before.checked_at.expect("the first look was recorded");
        assert_eq!(before.state, crate::store::EpisodeState::Waiting);
        let later = now() + HOUR;
        {
            // Move the clock's next check out of the way. Tick once to prove
            // the worker stays unexamined without the policy change.
            let handle = store(&core);
            let _held = handle.lock().unwrap();
            let set_due = "UPDATE recovery_episodes SET due_at = ?1 WHERE id = ?2";
            assert_eq!(
                core.db()
                    .execute(set_due, params![later, before.id])
                    .unwrap(),
                1
            );
        }
        crate::supervisor::duty::tick(&core.service());
        let unchanged = episode_for(&core, &worker);
        assert_eq!(unchanged.due_at, Some(later), "{unchanged:?}");
        assert_eq!(unchanged.checked_at, Some(checked), "{unchanged:?}");

        if managed {
            let features: Vec<_> = FEATURES.iter().copied().chain(["account_plan"]).collect();
            let (mut old, _) = core.hello(core.owner_pid, None, &features).await;
            let reply = old.req("account.plan.get", project.clone()).await;
            let current = ok(&reply);
            assert_eq!(current["plan"]["auto_move"], false, "{current}");
            let mut plan = current["plan"].clone();
            plan["auto_move"] = json!(true);
            let saved = old
                .req(
                    "account.plan.set",
                    json!({
                        "project_id": pair.project, "revision": current["revision"], "plan": plan,
                    }),
                )
                .await;
            assert_eq!(ok(&saved)["plan"]["auto_move"], true);
        } else {
            let reply = owner.req("account.project.get", project.clone()).await;
            let mut settings = ok(&reply)["settings"].clone();
            assert_eq!(settings["auto_move"], false, "{settings}");
            settings["auto_move"] = json!(true);
            let saved = owner.req("account.project.set", settings).await;
            assert_eq!(ok(&saved)["settings"]["auto_move"], true);
        }
        let policy = modern.req("account.limit_policy.get", project).await;
        assert_eq!(
            ok(&policy)["effective"],
            json!({"used_percent": 87, "action": "move"}),
        );
        let woken = episode_for(&core, &worker);
        assert!(
            woken.due_at.is_some_and(|due| due < later && due <= now()),
            "managed={managed}: {woken:?}"
        );
        crate::supervisor::duty::tick(&core.service());
        let after = episode_for(&core, &worker);
        assert_eq!(after.id, before.id, "{after:?}");
        assert!(
            after
                .due_at
                .zip(woken.due_at)
                .is_some_and(|(next, due)| next > due),
            "the immediate check was consumed and the same episode rescheduled (managed={managed}): {after:?}"
        );
        assert_eq!(after.wait_reason.as_deref(), Some("limit"), "{after:?}");
        assert_eq!(after.attempts, before.attempts, "{after:?}");
        assert_no_launch(&core);
    }
}
