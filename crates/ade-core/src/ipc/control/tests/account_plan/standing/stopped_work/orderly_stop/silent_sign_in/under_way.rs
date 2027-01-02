//! A try to bring the stopped agent back lasts longer than the time that was written before it, as
//! where the computer sleeps in the middle (docs/contracts/accounts.md 5.3). Nobody is told that the
//! agent stays down while it is on its way.
use super::*;

/// Where the computer falls asleep.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// Before the client is asked: no move is written yet.
    Asks,
    /// The conversation is copied, and nothing has started.
    Moves,
}

/// The clock goes on for nine hours, which the case does not wait for: the stored times of the wait
/// go back by as much.
fn nine_hours_pass(core: &Core, terminal: &Value) {
    let ago = |ms| timestamp(now() - ms);
    let (since, until) = (ago(9 * HOUR), ago(9 * HOUR - MINUTE));
    let mut waits = skipped(core, terminal);
    for skip in &mut waits {
        assert!(skip["unanswered"].is_object(), "{skip}");
        skip["unanswered"]["since"] = json!(since);
        skip["until"] = json!(until);
    }
    assert_eq!(waits.len(), 1, "{waits:?}");
    writes_skipped(core, terminal, &waits);
}

fn writes_skipped(core: &Core, terminal: &Value, skipped: &[Value]) {
    let changed = "UPDATE account_move_blocks SET skipped = ?2
                   WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let values = params![terminal["id"].as_str(), json!(skipped).to_string()];
    let rows = under_lock(core, || core.db().execute(changed, values).unwrap());
    assert_eq!(rows, 1);
}

/// Whatever else looks at the work, as after a change of a hold.
fn another_look(core: &Core, terminal: &str) {
    let store = core.service().store_handle().unwrap();
    let mut store = store.lock().unwrap();
    crate::tasks::ended::account_follows(&core.service(), &mut store, terminal);
}

/// What everybody has heard: the letters of whoever gave out the work, the last word to the person,
/// and whether the work still says that the agent goes on.
fn heard(team: &Team, work: &Work) -> (usize, usize, Value) {
    (
        work.told(&team.core).len(),
        traced(&team.core, ASKED_LAST),
        work.ended(&team.core)["goes_on"].clone(),
    )
}

/// The held agent starts once on the second account, and nothing says any more that it is down.
async fn starts_once(team: &Team, role: &Role, work: &Work) {
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    let next = json!({"id": role.terminal["id"], "generation": 2});
    let _proof = verified_claude(&team.core, &next, &launch, true).await;
    wait("the end of the move", || {
        (move_states(&team.core, &role.terminal) == ["done"]).then_some(())
    })
    .await;
    looks_pass(&team.core).await;
    assert_no_launch(&team.core);
    assert!(terminal_generation(&team.core, &role.terminal, 2).is_some());
    assert!(terminal_generation(&team.core, &role.terminal, 3).is_none());
    assert_eq!(skipped(&team.core, &role.terminal), [] as [Value; 0]);
    assert!(work.ended(&team.core).is_null());
}

/// The core looks at the waits on a clock of its own beside the limits.
async fn looks_pass(core: &Core) {
    two_looks(core).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
}

/// Event: the computer sleeps in the middle of the try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_night_in_the_middle_of_a_try_tells_no_end_of_an_agent_that_is_starting() {
    for step in [Step::Asks, Step::Moves] {
        let (team, role, work) = waits_for_the_client().await;
        let terminal = role.terminal["id"].as_str().unwrap();
        let gate = match step {
            Step::Asks => team.core.service().pty.park_try_of(terminal),
            Step::Moves => team.core.service().pty.park_carried_of(terminal),
        };
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
        client_says(&team.pair.second, "claude.ai");
        assert!(gate.parks_within(LONG), "{step:?}: no try");
        nine_hours_pass(&team.core, &role.terminal);
        looks_pass(&team.core).await;
        let meanwhile = heard(&team, &work);
        gate.open();
        println!("{step:?}: {meanwhile:?}");
        assert_eq!(meanwhile, (1, 0, json!(true)), "{step:?}");
        starts_once(&team, &role, &work).await;
        assert_eq!(heard(&team, &work), (1, 0, Value::Null), "{step:?}");
    }
}

/// Event: the same night, and the start then fails, since the copy of the conversation is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_fails_after_the_night_is_told_once() {
    let (team, role, work) = waits_for_the_client().await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = team.core.service().pty.park_carried_of(terminal);
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    client_says(&team.pair.second, "claude.ai");
    assert!(gate.parks_within(LONG), "no try");
    nine_hours_pass(&team.core, &role.terminal);
    looks_pass(&team.core).await;
    let meanwhile = heard(&team, &work);
    fs::remove_file(carried_copy(&team.core, terminal)).unwrap();
    gate.open();
    assert_eq!(meanwhile, (1, 0, json!(true)));
    told_once_that_it_stays(&team, &work).await;
    assert_eq!(move_states(&team.core, &role.terminal), ["failed"]);
}

/// The end of the wait has one letter, and nothing promises the agent any more.
async fn told_once_that_it_stays(team: &Team, work: &Work) {
    wait("the word about the failed try", || {
        (work.told(&team.core).len() > 1).then_some(())
    })
    .await;
    looks_pass(&team.core).await;
    println!("told: {:?}", work.told(&team.core));
    println!("on the work: {}", work.ended(&team.core));
    assert_eq!(work.told(&team.core).len(), 2);
    assert!(traced(&team.core, ASKED_LAST) <= 1);
    assert_eq!(work.ended(&team.core)["reason"], "no_account");
    assert_eq!(work.ended(&team.core)["goes_on"], Value::Null);
    assert_no_launch(&team.core);
}

/// Event: a hold changes while adehq's own try still asks the client, and no move is written yet.
/// The try then fails, since the copy of the conversation is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_while_adehq_asks_the_client_leaves_the_promise_and_the_end_is_told_once() {
    let (team, role, work) = waits_for_the_client().await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let asks = team.core.service().pty.park_try_of(terminal);
    let moves = team.core.service().pty.park_carried_of(terminal);
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    client_says(&team.pair.second, "claude.ai");
    assert!(asks.parks_within(LONG), "no try");
    nine_hours_pass(&team.core, &role.terminal);
    another_look(&team.core, terminal);
    let meanwhile = heard(&team, &work);
    asks.open();
    let parked = moves.parks_within(LONG);
    if parked {
        fs::remove_file(carried_copy(&team.core, terminal)).unwrap();
    }
    moves.open();
    assert_eq!(meanwhile, (1, 0, json!(true)));
    assert!(parked, "the try did not move the agent");
    told_once_that_it_stays(&team, &work).await;
    assert_eq!(move_states(&team.core, &role.terminal), ["failed"]);
}

/// Event: the person presses start while adehq brings the agent back. The answer names the move
/// that is under way, and no second agent starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_who_presses_start_meanwhile_gets_no_second_agent() {
    let (mut team, role, work) = waits_for_the_client().await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = team.core.service().pty.park_carried_of(terminal);
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    client_says(&team.pair.second, "claude.ai");
    assert!(gate.parks_within(LONG), "no try");
    nine_hours_pass(&team.core, &role.terminal);
    let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
        "grace_ms": 0});
    let order = team.owner.mutation("agent.relaunch", args, Uuid::now_v7());
    let answer = tokio::time::timeout(BOUND, order).await;
    gate.open();
    let answer = answer.expect("the press is answered while the agent is on its way");
    println!("the press: {answer}");
    assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    assert_eq!(answer["error"]["details"]["state"], "moving", "{answer}");
    starts_once(&team, &role, &work).await;
}

/// Event: an adehq without this rule has written the end while the agent was on its way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_was_written_too_early_goes_when_the_agent_works() {
    let (team, role, work) = waits_for_the_client().await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = team.core.service().pty.park_carried_of(terminal);
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    client_says(&team.pair.second, "claude.ai");
    assert!(gate.parks_within(LONG), "no try");
    let mut waits = skipped(&team.core, &role.terminal);
    for skip in &mut waits {
        skip.as_object_mut().unwrap().remove("until");
    }
    writes_skipped(&team.core, &role.terminal, &waits);
    let ends = "UPDATE task_assignments
                SET worker_ended = json_remove(worker_ended, '$.goes_on', '$.until')
                WHERE worker_ended IS NOT NULL";
    let rows = under_lock(&team.core, || team.core.db().execute(ends, []).unwrap());
    let written = work.ended(&team.core);
    gate.open();
    assert_eq!(rows, 1);
    assert_eq!(written["reason"], "no_account", "{written}");
    assert_eq!(written["goes_on"], Value::Null, "{written}");
    starts_once(&team, &role, &work).await;
}

/// Event: the person has sent the agent to the second account themselves, the computer sleeps in the
/// middle, and the start then fails. The conversation is gone at the first account too, so nothing
/// starts there either. The work stops saying that the agent goes on: at once where no try of adehq
/// is on its way, and otherwise when that try is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_press_that_fails_after_the_night_leaves_no_promise_on_the_work() {
    for own_try in [false, true] {
        let (team, role, work) = waits_for_the_client().await;
        let terminal = role.terminal["id"].as_str().unwrap();
        // The try of adehq itself stands still, so that only the person's move has the agent.
        let asks = team.core.service().pty.park_try_of(terminal);
        let moves = team.core.service().pty.park_carried_of(terminal);
        client_says(&team.pair.second, "claude.ai");
        assert!(asks.parks_within(LONG), "no try");
        let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
            "grace_ms": 0, "account_id": team.pair.second.id});
        let mut person = team.core.owner().await;
        let pressed = tokio::spawn(async move {
            person
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await
        });
        let parked = moves.parks_within(BOUND);
        if !own_try {
            // It finds nobody, and is over before the person's move is.
            client_says(&team.pair.second, "silent");
            team.core.service().accounts.proofs.age(MINUTE);
        }
        nine_hours_pass(&team.core, &role.terminal);
        if !own_try && parked {
            asks.open();
            let service = team.core.service();
            wait("the end of the try", || {
                (!service.pty.gate_moves(terminal)).then_some(())
            })
            .await;
        }
        looks_pass(&team.core).await;
        let meanwhile = heard(&team, &work);
        let copy = parked.then(|| carried_copy(&team.core, terminal));
        if let Some(copy) = &copy {
            fs::remove_file(copy).unwrap();
            fs::remove_file(transcript(&role.launch)).unwrap();
        }
        client_says(&team.pair.second, "claude.ai");
        moves.open();
        let answer = tokio::time::timeout(BOUND, pressed).await;
        let after = work.ended(&team.core);
        let starts: i64 = (team.core.db())
            .query_row(
                "SELECT count(*) FROM generations WHERE terminal_id = ?1",
                [terminal],
                |row| row.get(0),
            )
            .unwrap();
        asks.open();
        println!(
            "own try {own_try}, the press: {answer:?}, starts: {starts}, on the work: {after}"
        );
        assert!(parked, "the person's move did not begin");
        assert_eq!(meanwhile, (1, 0, json!(true)));
        assert_eq!(move_states(&team.core, &role.terminal)[0], "failed");
        assert_eq!(starts, 1, "the agent was started again");
        assert_eq!(after["reason"], "no_account", "{after}");
        if own_try {
            assert_eq!(after["goes_on"], true, "adehq still tries: {after}");
            told_once_that_it_stays(&team, &work).await;
        } else {
            assert_eq!(after["goes_on"], Value::Null, "still promised: {after}");
        }
    }
}

/// What a try of adehq finds at the second account while the person's move has the agent.
#[derive(Clone, Copy, Debug)]
enum Finds {
    /// Its client says nothing, and that was the last question.
    Silent,
    /// Its limit is used up, and nobody knows until when.
    Full,
}

/// Event: the person has sent the agent to the second account themselves. A try of adehq that began
/// before finds nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_finds_nobody_tells_no_end_while_a_person_moves_the_agent() {
    for finds in [Finds::Silent, Finds::Full] {
        let (team, role, work) = waits_for_the_client().await;
        let terminal = role.terminal["id"].as_str().unwrap();
        let asks = team.core.service().pty.park_try_of(terminal);
        let moves = team.core.service().pty.park_carried_of(terminal);
        client_says(&team.pair.second, "claude.ai");
        assert!(asks.parks_within(LONG), "no try");
        assert_eq!(traced(&team.core, TRIED), 0, "a try is over already");
        let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
            "grace_ms": 0, "account_id": team.pair.second.id});
        let mut person = team.core.owner().await;
        let pressed = tokio::spawn(async move {
            person
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await
        });
        let parked = moves.parks_within(BOUND);
        client_says(&team.pair.second, "silent");
        team.core.service().accounts.proofs.age(MINUTE);
        nine_hours_pass(&team.core, &role.terminal);
        if let Finds::Full = finds {
            under_lock(&team.core, || {
                team.pair.second.reading(&team.core, 100, now() + 2 * HOUR);
            });
        }
        asks.open();
        if parked {
            // The try is over when the core says that it found nobody.
            wait("the end of the try", || {
                (traced(&team.core, TRIED) > 0).then_some(())
            })
            .await;
        }
        looks_pass(&team.core).await;
        another_look(&team.core, terminal);
        let meanwhile = heard(&team, &work);
        println!(
            "beside the person's move, {finds:?}: {meanwhile:?}, {:?}",
            skipped(&team.core, &role.terminal)
        );
        client_says(&team.pair.second, "claude.ai");
        under_lock(&team.core, || {
            team.pair.second.reading(&team.core, 20, now() + 2 * HOUR);
        });
        moves.open();
        if !parked {
            panic!("the person's move did not begin: {:?}", pressed.await);
        }
        assert_eq!(meanwhile, (1, 0, json!(true)), "{finds:?}");
        starts_once(&team, &role, &work).await;
        ok(&pressed.await.unwrap());
    }
}
