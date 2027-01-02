//! The same wait where Claude Code gets no question but the bare status, as in a folder with an
//! organisation's settings (docs/contracts/accounts.md 5.3). Every run of it can cost a sign-in that
//! is being renewed, so there is one at the stop and one more a minute later, which is six seconds
//! here. The stored sign-in starts nobody in between.
use chrono::{Local, TimeZone};

use super::*;

mod cut_off;

/// Longer than until the one look, and than until a try after it.
const PAST_THE_LOOK: Duration = Duration::from_secs(8);

/// The desktop notice uses the short clock on the stop's local date.
fn person_asks_again(record: &Value) -> String {
    let stopped = Local.timestamp_millis_opt(millis(&record["at"])).unwrap();
    let until = Local
        .timestamp_millis_opt(millis(&record["until"]))
        .unwrap();
    if stopped.date_naive() == until.date_naive() {
        format!("{ASKS_AGAIN}at {}.", until.format("%H:%M"))
    } else {
        format!("{ASKS_AGAIN}on {}.", until.format("%b %-d, %H:%M"))
    }
}

/// How often the client of the second account was asked who is signed in.
fn asked(team: &Team) -> usize {
    fs::read(team.pair.second.home.join("asked")).map_or(0, |asked| asked.len())
}

/// How many notices to the person have these words.
fn person_reads(team: &Team, words: &str) -> usize {
    let shown = team.core.service().notifications.test_shown();
    shown.iter().filter(|text| text.contains(words)).count()
}

/// A worker that adehq stopped at the limit of its account. The second one has room by a new reading
/// and a stored sign-in by the plan, its folder holds settings of an organisation, and its client
/// says nothing. A new session could begin there.
async fn stopped_beside_a_silent_client(key: bool) -> (Team, Role, Work) {
    let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 5000\n").await;
    pack_git(&team.core, true);
    let service = team.core.service();
    let state = &service.platform.paths.dirs().state;
    fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    service.notifications.test_capture(&service);
    let (role, work) = team.works("worker").await;
    let home = &team.pair.second.home;
    fs::write(home.join("remote-settings.json"), "{}").unwrap();
    if key {
        // A person has signed in with a key outside adehq, and the client keeps it here.
        let kept = json!({"primaryApiKey": "fixture"});
        fs::write(home.join(".claude.json"), kept.to_string()).unwrap();
    }
    client_says(&team.pair.second, "silent");
    team.core.service().accounts.proofs.age(MINUTE);
    under_lock(&team.core, || {
        team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
    });
    check_gates(&team.core, &team.pair.project);
    let mut started = None;
    wait("the word about the stop, or a start", || {
        started = team.core.launches.try_recv().ok();
        (started.is_some() || !work.told(&team.core).is_empty()).then_some(())
    })
    .await;
    assert!(
        started.is_none(),
        "a session began on the account whose client said nothing, a key {key}"
    );
    let rows = work.rows(&team.core);
    let first_stop = &rows[0];
    let asks = person_asks_again(first_stop);
    wait(format!("the person's notice ({asks})"), || {
        (person_reads(&team, &asks) > 0).then_some(())
    })
    .await;
    println!("at the stop, a key {key}: {}", work.ended(&team.core));
    let stored = "SELECT json_extract(sign_in, '$.method') FROM accounts WHERE id = ?1";
    let stored: String = (team.core.db())
        .query_row(stored, [&team.pair.second.id], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, "claude.ai");
    assert_no_launch(&team.core);
    assert_eq!(asked(&team), 1, "one question at the stop");
    let told = work.told(&team.core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].1.contains(&giver_asks_again(first_stop)),
        "{told:?}"
    );
    assert_eq!(person_reads(&team, ASKS_AGAIN), 1);
    assert_eq!(person_reads(&team, STAYS), 0);
    (team, role, work)
}

/// The look has passed and nobody runs. Both have read it once, and no further question comes.
async fn stays_down_for_good(team: &Team, role: &Role, work: &Work, questions: usize) {
    within_the_hour("the end of the wait", || traced(&team.core, ASKED_LAST) > 0).await;
    tokio::time::sleep(PAST_THE_LOOK).await;
    println!("{} questions, {:?}", asked(team), work.told(&team.core));
    stays_down(team, role, work);
    assert_eq!(asked(team), questions, "questions to the client");
    assert_eq!(person_reads(team, STAYS), 1);
    assert_eq!(person_reads(team, ASKS_AGAIN), 1);
}

/// The look has heard of a key. The person has read that once, by the name of the account, and
/// nothing of a silence that is over. Whoever gave out the work is told a second time and no more.
async fn told_of_the_key(team: &Team, role: &Role, work: &Work) {
    within_the_hour("the look, or a start", || {
        work.told(&team.core).len() > 1 || asked(team) > 2
    })
    .await;
    tokio::time::sleep(PAST_THE_LOOK).await;
    println!("{} questions, {:?}", asked(team), work.told(&team.core));
    assert_no_launch(&team.core);
    assert_eq!(asked(team), 2, "questions to the client");
    assert_eq!(person_reads(team, by_name::BY_KEY), 1);
    assert_eq!(person_reads(team, STAYS), 0);
    assert_eq!(person_reads(team, ASKS_AGAIN), 1);
    assert_eq!(traced(&team.core, ASKED_LAST), 0);
    let told = work.told(&team.core);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(!told[1].1.contains("did not say"), "{told:?}");
    let second = json!(team.pair.second.id);
    let skipped = skipped(&team.core, &role.terminal);
    let second = (skipped.iter()).find(|skip| skip["account_id"] == second);
    let second = second.expect("the block names the account");
    assert_eq!(second["reason"], "billing_route_unknown", "{second}");
    assert_eq!(second["unanswered"], Value::Null, "{second}");
}

/// Event: the client is as silent a minute later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_with_the_bare_status_alone_is_asked_once_more_and_no_further() {
    let (team, role, work) = stopped_beside_a_silent_client(false).await;
    stays_down_for_good(&team, &role, &work, 2).await;
}

/// Event: since the last reading a person has signed the account in with a key outside adehq. The
/// client says nothing at the stop, and names the key a minute later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_behind_a_silent_client_starts_nobody_after_a_stop() {
    let (team, role, work) = stopped_beside_a_silent_client(true).await;
    client_says(&team.pair.second, "api_key");
    told_of_the_key(&team, &role, &work).await;
}

/// Event: the client names the plan a minute later, also where adehq was started again in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_answers_at_the_one_look_takes_the_agent() {
    for restarts in [false, true] {
        let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
        if restarts {
            team.restarts().await;
            look_for_a_move(&team.core);
            assert_no_launch(&team.core);
            assert_eq!(asked(&team), 1, "the start of the core asks nobody");
        }
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
        let after = watch_for_the_answer(&team);
        client_says(&team.pair.second, "claude.ai");
        let launch = last_launch(&team.core);
        assert_resume(&launch, &team.pair.second, &role.launch);
        started_after_the_answer(&team.core, &role, after);
        let next = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&team.core, &next, &launch, true).await;
        tokio::time::sleep(PAST_THE_LOOK).await;
        assert_no_launch(&team.core);
        assert_eq!(asked(&team), 2, "restarted {restarts}");
        assert_eq!(work.told(&team.core).len(), 1);
        assert_eq!(traced(&team.core, ASKED_LAST), 0);
    }
}

/// Event: adehq is closed while the client is asked for the second time and has not answered. It
/// starts again within the hour, when the client would name the plan. It asks once more at the time
/// that the tab names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_that_stops_within_the_one_look_asks_once_more_at_the_named_time() {
    let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
    client_says(&team.pair.second, "open");
    within_the_hour("the one look", || asked(&team) > 1).await;
    // The client leaves once the stopping core can save nothing more. Until then it says nothing, and
    // a client that stayed would hold the stop until the hour is over.
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    let (trace, home) = (team.core.trace.clone(), team.pair.second.home.clone());
    let leaves = thread::spawn(move || {
        let closed = |event: &TraceEvent| {
            matches!(
                event.stage,
                Stage::Core("store.closed" | "store.close_unconfirmed")
            )
        };
        let until = Instant::now() + BOUND;
        while !trace.0.lock().unwrap().iter().any(closed) && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        fs::write(home.join("auth-method"), "claude.ai").unwrap();
    });
    team.restarts().await;
    leaves.join().unwrap();
    within_the_hour("the end of the wait, or a third question", || {
        traced(&team.core, ASKED_LAST) > 0 || asked(&team) > 2
    })
    .await;
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    let next = json!({"id": role.terminal["id"], "generation": 2});
    let _proof = verified_claude(&team.core, &next, &launch, true).await;
    tokio::time::sleep(PAST_THE_LOOK).await;
    println!("{} questions, {:?}", asked(&team), work.told(&team.core));
    assert_no_launch(&team.core);
    assert_eq!(asked(&team), 3, "questions to the client");
    assert_eq!(work.told(&team.core).len(), 1);
    assert_eq!(traced(&team.core, ASKED_LAST), 0);
}

/// Event: by the time of the look the reading is too old for a move, as one that was 4.5 minutes old
/// at the stop. Nobody can ask for a new one there, so the look asks nothing and ends the wait,
/// whoever is signed in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_too_old_by_the_one_look_ends_the_wait_without_a_question() {
    for key in [false, true] {
        let (team, role, work) = stopped_beside_a_silent_client(key).await;
        under_lock(&team.core, || {
            let read = now() - 6 * MINUTE;
            (team.pair.second).reading_at(&team.core, 20, now() + HOUR, read);
        });
        let before = traced(&team.core, TRIED);
        within_the_hour("the one look", || traced(&team.core, TRIED) > before).await;
        println!(
            "after the look, a key {key}: {:?}",
            skipped(&team.core, &role.terminal)
        );
        assert_eq!(
            traced(&team.core, ASKED_LAST),
            1,
            "the look ends the wait and says so, a key {key}"
        );
        let tries = traced(&team.core, TRIED);
        stays_down_for_good(&team, &role, &work, 1).await;
        assert_eq!(
            traced(&team.core, TRIED),
            tries,
            "nothing is tried after the end, a key {key}"
        );
    }
}

/// Event: the person does not wait for the look and starts the agent on that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_start_before_the_one_look_goes_at_once() {
    let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
    let args = json!({"role_id": role.id, "expect_generation": 1, "session": "new",
        "grace_ms": 0, "account_id": team.pair.second.id});
    let answer = (team.owner)
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    println!("the person's start: {answer}");
    ok(&answer);
    let launch = last_launch(&team.core);
    assert_home(&launch, &team.pair.second);
    let questions = asked(&team);
    tokio::time::sleep(PAST_THE_LOOK).await;
    assert_no_launch(&team.core);
    println!("{} questions, {:?}", asked(&team), work.told(&team.core));
    assert_eq!(asked(&team), questions, "no look after the person's start");
    assert_eq!(traced(&team.core, ASKED_LAST), 0);
    assert_eq!(person_reads(&team, STAYS), 0);
}
