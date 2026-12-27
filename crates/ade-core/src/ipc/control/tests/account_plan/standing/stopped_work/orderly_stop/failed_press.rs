//! A person presses start on another account for a stopped agent, and it starts
//! nowhere (docs/contracts/tasks.md 2.4). The stop from before the press is still why it is down.
use super::super::super::resumed::stopped as person_stops;
use super::*;
use crate::ipc::control::tests::account_plan::choice::nearly_used;

const HOUR: i64 = 60 * MINUTE;
const LONG: Duration = Duration::from_secs(60);
const BOTH_STARTS_FAILED: &str =
    "The start on second failed, and the agent could not be brought back on first. It is stopped.";

/// A worker that adehq stopped at the limit of its account. The second one keeps the rest of its
/// limit for two hours, and adehq is to try it then.
async fn waits_for_the_reserve() -> (Team, Role, Work) {
    let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 1000\n").await;
    let service = team.core.service();
    service.notifications.test_capture(&service);
    drop(service);
    let (role, work) = team.works("worker").await;
    under_lock(&team.core, || {
        nearly_used(&team.core, &team.pair.second, 94, now() + 2 * HOUR);
        team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
    });
    check_gates(&team.core, &team.pair.project);
    wait("the word about the stop", || {
        let ended = work.ended(&team.core);
        (ended["goes_on"] == true && !work.told(&team.core).is_empty()).then_some(())
    })
    .await;
    // The person hears of a stop right after the letter.
    wait("the person's notice", || {
        (!shown(&team).is_empty()).then_some(())
    })
    .await;
    let record = work.ended(&team.core);
    assert_eq!(record["reason"], "no_account", "{record}");
    assert_eq!(work.told(&team.core).len(), 1);
    assert_no_launch(&team.core);
    (team, role, work)
}

fn starts(team: &Team, role: &Role) -> i64 {
    let starts = "SELECT count(*) FROM generations WHERE terminal_id = ?1";
    let terminal = role.terminal["id"].as_str();
    let db = team.core.db();
    db.query_row(starts, [terminal], |row| row.get(0)).unwrap()
}

/// The person presses start on the second account.
async fn press(team: &Team, role: &Role) -> tokio::task::JoinHandle<Value> {
    under_lock(&team.core, || {
        team.pair.second.reading(&team.core, 20, now() + 2 * HOUR);
    });
    let args = json!({"role_id": role.id, "expect_generation": starts(team, role),
        "session": "resume", "grace_ms": 0, "account_id": team.pair.second.id});
    let mut person = team.core.owner().await;
    tokio::spawn(async move {
        person
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await
    })
}

/// The same, and no client shows the session: neither on the second account nor back on the first.
async fn presses_in_vain(team: &Team, role: &Role) {
    let before = starts(team, role);
    let pressed = press(team, role).await;
    let answer = tokio::time::timeout(LONG, pressed).await.unwrap().unwrap();
    println!("the press: {answer}");
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(starts(team, role), before + 2, "one start on each account");
    while team.core.launches.try_recv().is_ok() {}
    two_looks(&team.core).await;
}

fn shown(team: &Team) -> Vec<String> {
    team.core.service().notifications.test_shown()
}

/// Event: the start fails on the second account and then on the first one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_starts_nobody_keeps_the_reason_and_sends_one_letter() {
    let (team, role, work) = waits_for_the_reserve().await;
    let (before, shown_before) = (work.ended(&team.core), shown(&team));
    assert_eq!(shown_before.len(), 1, "{shown_before:?}");
    presses_in_vain(&team, &role).await;
    let after = work.ended(&team.core);
    let told = work.told(&team.core);
    println!("on the work: {after}, told: {told:?}");
    assert_eq!(after["reason"], "no_account", "the reason is lost: {after}");
    assert_eq!(after["at"], before["at"]);
    assert_eq!(after["goes_on"], Value::Null, "still promised: {after}");
    assert_eq!(after["until"], Value::Null, "still promised: {after}");
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].1.contains(BOTH_STARTS_FAILED), "{told:?}");
    assert!(!told[1].1.contains("no other account has room"), "{told:?}");
    assert_eq!(
        shown(&team),
        shown_before,
        "the person is told nothing more"
    );
}

/// Event: the person presses once more, and it ends the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_press_with_the_same_end_sends_no_second_letter() {
    let (team, role, work) = waits_for_the_reserve().await;
    presses_in_vain(&team, &role).await;
    let (after, told) = (work.ended(&team.core), work.told(&team.core));
    presses_in_vain(&team, &role).await;
    assert_eq!(work.ended(&team.core), after);
    assert_eq!(work.told(&team.core), told);
    assert_eq!(told.len(), 2, "{told:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_press_after_the_persons_stop_names_both_accounts_once() {
    let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 1000\n").await;
    let (role, work) = team.works("worker").await;
    person_stops(&mut team.owner, &role).await;
    let before = work.ended(&team.core);
    assert_eq!(before["reason"], "stopped_by_person", "{before}");
    let already_told = work.told(&team.core);

    presses_in_vain(&team, &role).await;
    let told = work.told(&team.core);
    assert_eq!(told.len(), already_told.len() + 1, "{told:?}");
    assert!(
        told.last().unwrap().1.contains(BOTH_STARTS_FAILED),
        "{told:?}"
    );
    assert_eq!(work.ended(&team.core), before);

    presses_in_vain(&team, &role).await;
    assert_eq!(work.told(&team.core), told);
    assert_eq!(work.ended(&team.core), before);
}

/// The recovery has given up on the agent. Its record then has no row in the journal and no notice of
/// its own.
fn gives_up(team: &Team, role: &Role, work: &Work) -> Value {
    let id = role.id.as_str().unwrap();
    {
        let store = store(&team.core);
        let mut store = store.lock().unwrap();
        let cleared = "UPDATE task_assignments SET worker_ended = NULL WHERE role_id = ?1";
        assert_eq!(team.core.db().execute(cleared, [id]).unwrap(), 1);
        let gave_up = crate::store::Change::StaysStopped {
            role: id,
            at: now(),
        };
        store.apply(&[gave_up]).unwrap();
    }
    let before = work.ended(&team.core);
    assert_eq!(before["reason"], "exited", "{before}");
    assert_eq!(work.told(&team.core).len(), 1, "none of this stop");
    before
}

/// Event: the conversation is gone while the person's start copies it, so the press ends before
/// anybody has started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_is_refused_before_a_start_tells_nobody() {
    let (team, role, work) = waits_for_the_reserve().await;
    let before = gives_up(&team, &role, &work);
    let (told, shown_before) = (work.told(&team.core), shown(&team));
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = team.core.service().pty.park_carried_of(terminal);
    let pressed = press(&team, &role).await;
    let parked = gate.parks_within(LONG);
    if parked {
        fs::remove_file(carried_copy(&team.core, terminal)).unwrap();
        fs::remove_file(transcript(&role.launch)).unwrap();
    }
    gate.open();
    let answer = tokio::time::timeout(LONG, pressed).await.unwrap().unwrap();
    println!("the press: {answer}");
    assert!(parked, "the move did not begin");
    assert_eq!(answer["ok"], false, "{answer}");
    two_looks(&team.core).await;
    assert_no_launch(&team.core);
    assert_eq!(starts(&team, &role), 1, "somebody was started");
    assert_eq!(work.told(&team.core), told, "a letter, and nothing began");
    assert_eq!(work.ended(&team.core), before);
    assert_eq!(shown(&team), shown_before);
}

/// Event: the recovery had given up on the agent, and the person presses twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_that_no_letter_told_of_gets_one_after_the_first_press_alone() {
    let (team, role, work) = waits_for_the_reserve().await;
    let before = gives_up(&team, &role, &work);
    presses_in_vain(&team, &role).await;
    let (after, told) = (work.ended(&team.core), work.told(&team.core));
    assert_eq!(after, before);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].1.contains(ENDED), "{told:?}");
    presses_in_vain(&team, &role).await;
    assert_eq!(work.ended(&team.core), after);
    assert_eq!(work.told(&team.core), told, "a second letter");
}

/// Event: the next press starts the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_works_after_a_failed_press_takes_the_reason_away() {
    let (team, role, work) = waits_for_the_reserve().await;
    presses_in_vain(&team, &role).await;
    assert_eq!(work.ended(&team.core)["reason"], "no_account");
    let pressed = press(&team, &role).await;
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    let next = json!({"id": role.terminal["id"], "generation": 4});
    let _proof = verified_claude(&team.core, &next, &launch, true).await;
    ok(&tokio::time::timeout(LONG, pressed).await.unwrap().unwrap());
    two_looks(&team.core).await;
    assert_eq!(work.ended(&team.core), Value::Null);
    assert_eq!(work.told(&team.core).len(), 2);
}

/// Event: the reserve of the second account is over after the failed press. Before it adehq was to
/// try that account then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_failed_press_adehq_starts_nobody_by_itself() {
    let (team, role, work) = waits_for_the_reserve().await;
    presses_in_vain(&team, &role).await;
    let (after, starts_before) = (work.ended(&team.core), starts(&team, &role));
    under_lock(&team.core, || {
        let over = "UPDATE account_move_blocks SET skipped = json_set(skipped, '$[0].until', ?2)
                    WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let past = timestamp(now() - 1);
        let values = params![role.terminal["id"].as_str(), past];
        let blocks = team.core.db().execute(over, values).unwrap();
        println!("blocks that still stand: {blocks}");
    });
    check_gates(&team.core, &team.pair.project);
    for _ in 0..3 {
        two_looks(&team.core).await;
    }
    assert_no_launch(&team.core);
    assert_eq!(starts(&team, &role), starts_before);
    assert_eq!(work.ended(&team.core), after);
}
