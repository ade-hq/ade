//! The only account that could take a stopped agent has a client that does not say who is signed in
//! (docs/contracts/accounts.md 5.3). With the recovery off the core asks again for an hour, which
//! lasts twelve seconds here, also across its own restarts, and then says once that the agent stays
//! down.
use super::super::super::resumed::stopped as person_stops;
use super::*;
use crate::ipc::control::tests::account_plan::choice::nearly_used;

mod asked_once;
mod by_name;
mod one_time;

const ASKED_LAST: &str = "notifications.sign_in_unanswered";
/// A try of the core that found no account.
const TRIED: &str = "account.managed_successor_unavailable";
const STAYS: &str = "The agent did not move to another account: Claude Code did not say who is \
                     signed in there. Start the agent yourself.";
const HOUR: i64 = 60 * MINUTE;
const LONG: Duration = Duration::from_secs(60);

fn client_says(account: &Account, method: &str) {
    fs::write(account.home.join("auth-method"), method).unwrap();
}

/// The hour can take longer than the usual bound.
async fn within_the_hour(what: &str, mut state: impl FnMut() -> bool) {
    let until = Instant::now() + LONG;
    while !state() {
        assert!(Instant::now() < until, "waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The accounts that the standing block passes over.
fn skipped(core: &Core, terminal: &Value) -> Vec<Value> {
    let skipped = "SELECT skipped FROM account_move_blocks
                   WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let skipped: Option<String> = (core.db())
        .query_row(skipped, [terminal["id"].as_str()], |row| row.get(0))
        .ok();
    skipped.map_or_else(Vec::new, |skipped| serde_json::from_str(&skipped).unwrap())
}

/// A worker that adehq stopped at the limit of its account, and that waits for the client of the
/// second one, which has room.
async fn waits_for_the_client() -> (Team, Role, Work) {
    let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 5000\n").await;
    let (role, work) = team.works("worker").await;
    client_says(&team.pair.second, "silent");
    team.core.service().accounts.proofs.age(MINUTE);
    under_lock(&team.core, || {
        team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
    });
    check_gates(&team.core, &team.pair.project);
    wait("the wait for the client", || {
        let ended = work.ended(&team.core);
        (ended["goes_on"] == true && !work.told(&team.core).is_empty()).then_some(())
    })
    .await;
    let record = work.rows(&team.core).remove(0);
    println!("at the stop: {record}");
    assert_eq!(record["reason"], "no_account", "{record}");
    assert_eq!(record["unanswered"], "claude_code", "{record}");
    let policies = "role_recovery WHERE authority <> 'none'";
    assert_eq!(count(&team.core, policies), 0, "the recovery is off");
    assert_no_launch(&team.core);
    (team, role, work)
}

/// The agent runs nowhere, one new notice said so to whoever gave out the work and to the person,
/// and no further question comes.
#[track_caller]
fn stays_down(team: &Team, role: &Role, work: &Work) {
    let record = work.ended(&team.core);
    assert_eq!(record["reason"], "no_account", "{record}");
    assert_eq!(record["unanswered"], "claude_code", "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
    assert_eq!(record["until"], Value::Null, "{record}");
    let told = work.told(&team.core);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].1.contains(STAYS), "{told:?}");
    assert_eq!(traced(&team.core, ASKED_LAST), 1);
    let skipped = skipped(&team.core, &role.terminal);
    let second = (skipped.iter()).find(|skip| skip["account_id"] == json!(team.pair.second.id));
    let second = second.expect("the block names the account");
    assert_eq!(second["reason"], "reading_unknown", "{second}");
    assert_eq!(second["until"], Value::Null, "{second}");
    assert_eq!(second["unanswered"]["client"], "claude_code", "{second}");
    assert_no_launch(&team.core);
}

const ANSWERS: &str = "test.the_client_answers";

/// The start that the client's answer brings, within the usual bound. Where it does not come, the
/// core is watched further, only to write down whether it comes late or never: the case has failed.
async fn answers_and_starts(team: &Team, role: &Role, work: &Work) -> Launch {
    let stands = || (skipped(&team.core, &role.terminal), work.ended(&team.core));
    println!("before the answer: {:?}", stands());
    team.core.service().trace(ANSWERS);
    let said = now();
    client_says(&team.pair.second, "claude.ai");
    let started = team.core.launches.recv_timeout(BOUND);
    let after = now() - said;
    println!(
        "answered at {}, IN TIME {}, {after} ms",
        timestamp(said),
        started.is_ok()
    );
    if started.is_err() {
        println!("at the bound: {:?}", stands());
        let until = Instant::now() + LONG;
        let late = loop {
            if team.core.launches.try_recv().is_ok() {
                break true;
            }
            if Instant::now() >= until {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let verdict = if late { "LATE" } else { "NEVER" };
        println!("{verdict}, {} ms: {:?}", now() - said, stands());
    }
    decided(team, said);
    started.expect("the selected Claude generation started")
}

/// Prints what the core did around the client's answer, each step with its time from it: the
/// questions, the decisions of the plan with their reasons, the moves, and the marks of the trace.
fn decided(team: &Team, said: i64) {
    let from = said - 15_000;
    let mut steps: Vec<(i64, String)> = Vec::new();
    let asked = fs::read_to_string(team.pair.second.home.join("asked-at")).unwrap_or_default();
    for line in asked.lines() {
        let (at, method) = line.split_once(' ').unwrap();
        steps.push((at.parse().unwrap(), format!("asked, says {method}")));
    }
    let db = team.core.db();
    for (what, query) in [
        ("plan", "SELECT at, data FROM pick_history WHERE at >= ?1"),
        (
            "move begins",
            "SELECT created_at, move_id FROM account_moves WHERE created_at >= ?1",
        ),
        (
            "move stands",
            "SELECT updated_at, json_array(state, outcome, failure) FROM account_moves
             WHERE created_at >= ?1",
        ),
    ] {
        let mut rows = db.prepare(query).unwrap();
        let rows = rows
            .query_map([from], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
            .unwrap();
        for row in rows {
            let (at, data) = row.unwrap();
            let data: String = data.chars().take(2_500).collect();
            steps.push((at, format!("{what} {data}")));
        }
    }
    // The times of a trace begin anew with each core.
    let trace = team.core.trace.0.lock().unwrap().clone();
    let last = |mark| (trace.iter()).rposition(|event| event.stage == Stage::Core(mark));
    let ms = |time: Duration| i64::try_from(time.as_millis()).unwrap();
    let answer = ms(trace[last(ANSWERS).unwrap()].at);
    for event in &trace[last("endpoint.serving").unwrap_or(0)..] {
        let stage = match &event.stage {
            Stage::Core(mark) => format!("{mark} {}", event.tag),
            Stage::SpawnBegin | Stage::ProcessCreated | Stage::Exit(_) => {
                format!("{:?} {}", event.stage, event.tag)
            }
            _ => continue,
        };
        steps.push((said + ms(event.at) - answer, stage));
    }
    steps.retain(|(at, _)| *at >= from);
    steps.sort_by_key(|(at, _)| *at);
    for (at, step) in steps {
        println!("  {:+} ms {step}", at - said);
    }
}

/// Event: the client is silent when the agent stops, and answers when it is asked again, also after
/// the core has started again in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_within_the_hour_starts_the_stopped_agent_once() {
    for restarts in [false, true] {
        let (mut team, role, work) = waits_for_the_client().await;
        let told = work.told(&team.core)[0].1.clone();
        let asks = "Claude Code did not say who is signed in. adehq will ask again at ";
        assert!(told.contains(asks), "{told}");
        if restarts {
            team.restarts().await;
        }
        assert_no_launch(&team.core);
        println!("restarts {restarts}");
        let launch = answers_and_starts(&team, &role, &work).await;
        assert_resume(&launch, &team.pair.second, &role.launch);
        let next = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&team.core, &next, &launch, true).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_no_launch(&team.core);
        assert!(terminal_generation(&team.core, &role.terminal, 2).is_some());
        assert_eq!(work.told(&team.core).len(), 1);
        assert_eq!(traced(&team.core, ASKED_LAST), 0);
    }
}

/// Event: the client stays silent. A core that starts again several times in the hour asks no more
/// often than one that runs through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_hour_of_silence_starts_nobody_and_is_told_once() {
    for restarts in [0, 3] {
        let (mut team, role, work) = waits_for_the_client().await;
        for _ in 0..restarts {
            team.restarts().await;
        }
        within_the_hour("the end of the hour", || traced(&team.core, ASKED_LAST) > 0).await;
        two_looks(&team.core).await;
        stays_down(&team, &role, &work);
        let tries = traced(&team.core, TRIED);
        assert!((1..=3).contains(&tries), "{tries} tries");

        team.restarts().await;
        two_looks(&team.core).await;
        stays_down(&team, &role, &work);
        assert_eq!(traced(&team.core, TRIED), tries);
    }
}

/// Event: adehq is closed for the night while the agent waits for the client, which answers by the
/// morning. Nobody expects a start any more, and the next restart says nothing new.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_that_was_closed_for_longer_than_the_hour_starts_nobody_and_tells_it_once() {
    let (mut team, role, work) = waits_for_the_client().await;
    client_says(&team.pair.second, "claude.ai");
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let ago = |ms| timestamp(now() - ms);
    let (since, until) = (ago(9 * HOUR), ago(9 * HOUR - MINUTE));
    team.restarts_after(move |db| {
        let block = "SELECT block_id, skipped FROM account_move_blocks
                     WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let (block, skipped): (String, String) = db
            .query_row(block, [&terminal], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
        for skip in &mut skipped {
            if skip["unanswered"].is_object() {
                skip["unanswered"]["since"] = json!(since);
                skip["until"] = json!(until);
            }
        }
        let changed = "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1";
        db.execute(changed, params![block, json!(skipped).to_string()])
            .unwrap();
    })
    .await;
    within_the_hour("the end of the wait", || traced(&team.core, ASKED_LAST) > 0).await;
    two_looks(&team.core).await;
    stays_down(&team, &role, &work);
    team.restarts().await;
    two_looks(&team.core).await;
    stays_down(&team, &role, &work);
}

/// Event: the same night, with a third account in the plan that keeps its reserve until some time in
/// it. That account is tried when adehq runs again, and takes the agent where it has room by then.
/// Where it has none, that try ends the hour and says so once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reserve_that_ended_in_the_same_night_gets_its_try_before_the_hour_is_over() {
    for has_room in [true, false] {
        let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 5000\n").await;
        let claude = AccountClient::ClaudeCode;
        let third = Account::register(&team.core, &mut team.owner, "third", claude, false).await;
        let accounts = [&team.pair.first, &team.pair.second, &third].map(|one| (one, None));
        plan(&team.core, &team.pair.project, &accounts, &[], true);
        let (role, work) = team.works("worker").await;
        client_says(&team.pair.second, "silent");
        team.core.service().accounts.proofs.age(MINUTE);
        under_lock(&team.core, || {
            nearly_used(&team.core, &third, 94, now() + 2 * HOUR);
            team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
        });
        check_gates(&team.core, &team.pair.project);
        let waits = |account: &Account, reason: &str, silent: bool| {
            let known = skipped(&team.core, &role.terminal);
            known.iter().any(|skip| {
                skip["account_id"] == json!(account.id)
                    && skip["reason"] == reason
                    && skip["until"].is_string()
                    && skip["unanswered"].is_object() == silent
            })
        };
        wait("the two accounts that the agent waits for", || {
            (waits(&team.pair.second, "reading_unknown", true) && waits(&third, "slowed", false))
                .then_some(())
        })
        .await;
        assert_no_launch(&team.core);

        let terminal = role.terminal["id"].as_str().unwrap().to_owned();
        let (used, reset) = if has_room {
            (20, HOUR)
        } else {
            (100, 3 * HOUR)
        };
        let id = third.id.clone();
        let ago = |ms| timestamp(now() - ms);
        let (since, asked, ended) = (ago(9 * HOUR), ago(9 * HOUR - MINUTE), ago(HOUR));
        team.restarts_after(move |db| {
            let block = "SELECT block_id, skipped FROM account_move_blocks
                         WHERE terminal_id = ?1 AND cleared_at IS NULL";
            let (block, skipped): (String, String) = db
                .query_row(block, [&terminal], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap();
            let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
            for skip in &mut skipped {
                if skip["unanswered"].is_object() {
                    skip["unanswered"]["since"] = json!(since);
                    skip["until"] = json!(asked);
                } else if skip["account_id"] == json!(id) {
                    skip["until"] = json!(ended);
                }
            }
            let changed = "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1";
            db.execute(changed, params![block, json!(skipped).to_string()])
                .unwrap();
            let read = "UPDATE account_readings SET read_at = ?2, reading = json_set(reading,
                            '$.verdict', ?3, '$.read_at', ?4,
                            '$.windows[0].used_percent', ?5, '$.windows[0].resets_at', ?6,
                            '$.windows[0].reached', json(?7)) WHERE account_id = ?1";
            let verdict = if has_room { "room" } else { "full" };
            let full = (!has_room).to_string();
            let at = now();
            let values = params![
                id,
                at,
                verdict,
                timestamp(at),
                used,
                timestamp(at + reset),
                full
            ];
            assert_eq!(db.execute(read, values).unwrap(), 1);
        })
        .await;
        if !has_room {
            within_the_hour("the end of the wait", || traced(&team.core, ASKED_LAST) > 0).await;
            two_looks(&team.core).await;
            println!("no room: {:?}", skipped(&team.core, &role.terminal));
            stays_down(&team, &role, &work);
            continue;
        }
        // The account that is tried has the agent, and nobody hears that it stays down.
        let next = team.core.launches.recv_timeout(BOUND);
        println!(
            "room: started {}, told {}",
            next.is_ok(),
            work.told(&team.core).len()
        );
        let next = next.expect("the third account is tried and takes the agent");
        assert_resume(&next, &third, &role.launch);
        let terminal = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&team.core, &terminal, &next, true).await;
        two_looks(&team.core).await;
        assert_eq!(traced(&team.core, ASKED_LAST), 0);
        assert_eq!(work.told(&team.core).len(), 1);
    }
}

/// Event: before the client answers, the person stops the agent, or switches the moves of the
/// project off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_word_in_between_ends_the_questions() {
    for stops in [true, false] {
        let (mut team, role, work) = waits_for_the_client().await;
        if stops {
            person_stops(&mut team.owner, &role).await;
        } else {
            let accounts = [(&team.pair.first, None), (&team.pair.second, None)];
            plan(&team.core, &team.pair.project, &accounts, &[], false);
        }
        two_looks(&team.core).await;
        client_says(&team.pair.second, "claude.ai");
        // Longer than until the next question.
        tokio::time::sleep(Duration::from_secs(7)).await;
        println!("the person stops it: {stops}, {}", work.ended(&team.core));
        assert_no_launch(&team.core);
        assert_eq!(traced(&team.core, ASKED_LAST), 0);
        assert_ne!(work.ended(&team.core)["goes_on"], true);
        let waits = |skip: &Value| skip["until"].is_string();
        assert!(!skipped(&team.core, &role.terminal).iter().any(waits));
        if stops {
            assert_eq!(work.ended(&team.core)["reason"], "stopped_by_person");
        }
    }
}
