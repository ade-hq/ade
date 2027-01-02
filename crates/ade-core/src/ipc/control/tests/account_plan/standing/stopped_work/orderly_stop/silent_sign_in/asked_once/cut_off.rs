//! A question that adehq itself cut off: it was closed before the client answered. The next core puts
//! it once more, at the time that the tab names, and never a second time
//! (docs/contracts/accounts.md 5.3).
use super::*;

/// The accounts that the standing block passes over, with the change that `change` makes to the
/// second account's one.
fn rewrite(db: &Connection, terminal: &str, second: &str, change: impl FnOnce(&mut Value)) {
    let block = "SELECT block_id, skipped FROM account_move_blocks
                 WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let (block, skipped): (String, String) = db
        .query_row(block, [terminal], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
    let known = skipped.iter_mut().find(|skip| skip["account_id"] == second);
    change(known.expect("the block names the account"));
    let changed = "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1";
    db.execute(changed, params![block, json!(skipped).to_string()])
        .unwrap();
}

/// What the block keeps of the second account.
fn second(team: &Team, role: &Role) -> Value {
    let known = skipped(&team.core, &role.terminal);
    let id = json!(team.pair.second.id);
    let second = known.into_iter().find(|skip| skip["account_id"] == id);
    second.expect("the block names the account")
}

/// adehq is closed while the client is asked and has not answered. The client leaves once the
/// stopping core can save nothing more, and says `next` from then on. `change` is made to what is
/// kept of the account while no core runs. `next` is not "open": that client would never leave.
async fn closed_within_the_question(
    team: &mut Team,
    role: &Role,
    next: &'static str,
    change: impl FnOnce(&mut Value),
) {
    let closed = |trace: &[TraceEvent]| {
        let is_it = |event: &&TraceEvent| {
            matches!(
                event.stage,
                Stage::Core("store.closed" | "store.close_unconfirmed")
            )
        };
        trace.iter().filter(is_it).count()
    };
    let (trace, home) = (team.core.trace.clone(), team.pair.second.home.clone());
    let before = closed(&trace.0.lock().unwrap());
    let leaves = thread::spawn(move || {
        let until = Instant::now() + BOUND;
        while closed(&trace.0.lock().unwrap()) == before && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        fs::write(home.join("auth-method"), next).unwrap();
    });
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let id = team.pair.second.id.clone();
    let put = second(team, role);
    team.restarts_after(move |db| {
        rewrite(db, &terminal, &id, |skip| {
            assert_eq!(*skip, put, "the closing core wrote over its question");
            change(skip);
        });
    })
    .await;
    leaves.join().unwrap();
}

/// Event: adehq is closed within the one more question, and the client is silent when it is asked
/// again at the time that the tab names. The same with the record of an adehq that did not note who
/// asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_is_silent_at_the_repeat_ends_the_wait() {
    for noted in [true, false] {
        let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
        client_says(&team.pair.second, "open");
        within_the_hour("the one look", || asked(&team) > 1).await;
        let asks = second(&team, &role);
        assert!(asks["asking"]["core"].is_string(), "who asks: {asks}");
        assert!(asks["until"].is_string(), "{asks}");
        closed_within_the_question(&mut team, &role, "silent", |skip| {
            if !noted {
                skip.as_object_mut().unwrap().remove("asking");
                // One of the times of an account with numbers can lie at the same millisecond.
                let since = millis(&skip["unanswered"]["since"]);
                skip["unanswered"]["since"] = json!(timestamp(since - 1));
            }
        })
        .await;
        let kept = second(&team, &role);
        if now() < millis(&asks["until"]) {
            assert_eq!(kept["until"], asks["until"], "the tab keeps its time");
        }

        within_the_hour("the end of the wait", || traced(&team.core, ASKED_LAST) > 0).await;
        tokio::time::sleep(PAST_THE_LOOK).await;
        println!("noted {noted}: {} questions", asked(&team));
        assert_eq!(asked(&team), 3, "questions to the client, noted {noted}");
        stays_down(&team, &role, &work);
    }
}

/// Event: adehq is closed within the repeat too. Each time the silence is moved to now, so that the
/// hour is not over yet when adehq runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeat_that_is_cut_off_too_ends_the_wait_at_once() {
    let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
    client_says(&team.pair.second, "open");
    within_the_hour("the one look", || asked(&team) > 1).await;
    closed_within_the_question(&mut team, &role, "silent", |skip| {
        let at = now();
        skip["unanswered"]["since"] = json!(timestamp(at));
        skip["until"] = json!(timestamp(at + 8_000));
    })
    .await;
    client_says(&team.pair.second, "open");
    within_the_hour("the repeat", || asked(&team) > 2).await;
    let repeat = second(&team, &role);
    assert_eq!(repeat["asking"]["repeats"], true, "not noted: {repeat}");

    // The core takes a time more than twelve seconds ahead for one of a clock set back since.
    let until = now() + 11_000;
    closed_within_the_question(&mut team, &role, "claude.ai", |skip| {
        skip["unanswered"]["since"] = json!(timestamp(now()));
        skip["until"] = json!(timestamp(until));
    })
    .await;
    within_the_hour("the end of the wait, or a fourth question", || {
        traced(&team.core, ASKED_LAST) > 0 || asked(&team) > 3
    })
    .await;
    assert_eq!(asked(&team), 3, "a second repeat");
    assert!(now() < until, "the end waits for the time of the question");
    tokio::time::sleep(PAST_THE_LOOK).await;
    assert_eq!(asked(&team), 3, "questions to the client");
    stays_down(&team, &role, &work);
}

/// Event: the question that this core has put ends without a result, and adehq was not closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_a_result_is_not_repeated_while_the_core_runs() {
    let (team, role, work) = stopped_beside_a_silent_client(false).await;
    let core = team.core.service().status_data().core.instance_id;
    let terminal = role.terminal["id"].as_str().unwrap();
    client_says(&team.pair.second, "claude.ai");
    under_lock(&team.core, || {
        rewrite(&team.core.db(), terminal, &team.pair.second.id, |skip| {
            // The time that this question wrote, a moment after that of the one more look.
            skip["unanswered"]["since"] = json!(timestamp(now() - 7_000));
            skip["until"] = json!(timestamp(now() + 500));
            skip["asking"] = json!({"core": core});
        });
    });
    within_the_hour("the end of the wait, or a question", || {
        traced(&team.core, ASKED_LAST) > 0 || asked(&team) > 1
    })
    .await;
    assert_eq!(asked(&team), 1, "a question more without a restart");
    tokio::time::sleep(PAST_THE_LOOK).await;
    assert_eq!(asked(&team), 1, "questions to the client");
    stays_down(&team, &role, &work);
}

/// Event: adehq is closed within the last question of the hour, whose own time lies behind that hour.
/// The client answers by the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_last_question_that_was_cut_off_ends_the_wait_at_the_first_look() {
    let (mut team, role, work) = waits_for_the_client().await;
    let (terminal, second) = (
        role.terminal["id"].as_str().unwrap().to_owned(),
        team.pair.second.id.clone(),
    );
    let tries = traced(&team.core, TRIED);
    client_says(&team.pair.second, "claude.ai");
    // The hour is twelve seconds and the time of a try six, so this is where both are over. A time
    // more than twelve seconds ahead would be one of a clock set back since.
    let until = now() + 11_000;
    team.restarts_after(move |db| {
        rewrite(db, &terminal, &second, |skip| {
            skip["unanswered"]["since"] = json!(timestamp(until - 18_000));
            skip["until"] = json!(timestamp(until));
            skip["asking"] = json!({"core": "the core before"});
        });
    })
    .await;
    let mut started = false;
    within_the_hour("the end of the hour, or a start", || {
        started |= team.core.launches.try_recv().is_ok();
        started || traced(&team.core, ASKED_LAST) > 0
    })
    .await;
    assert!(!started, "a question at a time after the hour");
    assert!(now() < until, "the end waits for a time that asks nobody");
    two_looks(&team.core).await;
    stays_down(&team, &role, &work);
    assert_eq!(traced(&team.core, TRIED), tries, "a try after the hour");
}

/// Event: the question was cut off, and before it is put again the kept reserve of a third account
/// ends, which has no room by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_for_another_account_leaves_the_repeat_its_time() {
    let (mut team, role, work) = stopped_beside_a_silent_client(false).await;
    let claude = AccountClient::ClaudeCode;
    let third = Account::register(&team.core, &mut team.owner, "third", claude, false).await;
    third.reading(&team.core, 100, now() + 3 * HOUR);
    let accounts = [&team.pair.first, &team.pair.second, &third].map(|one| (one, None));
    plan(&team.core, &team.pair.project, &accounts, &[], true);
    client_says(&team.pair.second, "open");
    within_the_hour("the one look", || asked(&team) > 1).await;
    let tries = traced(&team.core, TRIED);
    let until = timestamp(now() + 9_000);
    let named = until.clone();
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    closed_within_the_question(&mut team, &role, "claude.ai", move |skip| {
        // The time of the one more look has passed, so any other try would end the wait.
        skip["unanswered"]["since"] = json!(timestamp(now() - 6_000));
        skip["until"] = json!(named);
    })
    .await;
    // The try that the stop cut off says too that it found nobody.
    within_the_hour("the end of the try that was cut off", || {
        traced(&team.core, TRIED) > tries
    })
    .await;
    let tries = traced(&team.core, TRIED);
    let terminal = role.terminal["id"].as_str().unwrap();
    under_lock(&team.core, || {
        let db = team.core.db();
        let known = skipped(&team.core, &role.terminal);
        let mut known: Vec<_> = (known.into_iter())
            .filter(|skip| skip["account_id"] != third.id.as_str())
            .collect();
        known.push(json!({"account_id": third.id, "reason": "slowed",
            "until": timestamp(now())}));
        let changed = "UPDATE account_move_blocks SET skipped = ?2
                       WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let known = json!(known).to_string();
        assert_eq!(db.execute(changed, params![terminal, known]).unwrap(), 1);
    });
    within_the_hour("the try for the third account", || {
        traced(&team.core, TRIED) > tries
    })
    .await;
    assert_eq!(traced(&team.core, ASKED_LAST), 0, "that try ends the wait");
    assert_eq!(
        second(&team, &role)["until"],
        json!(until),
        "the time of the repeat is lost"
    );
    assert_eq!(asked(&team), 2, "that try asks the client");

    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    let next = json!({"id": role.terminal["id"], "generation": 2});
    let _proof = verified_claude(&team.core, &next, &launch, true).await;
    assert_eq!(asked(&team), 3, "questions to the client");
    assert_eq!(work.told(&team.core).len(), 1);
}

/// What the tab, the work and the recovery of the role hold.
fn scene(team: &Team, role: &Role, work: &Work) -> String {
    let tab = json!(skipped(&team.core, &role.terminal));
    let (ended, recovery) = (work.ended(&team.core), recovery(team));
    format!("the tab {tab}, the work {ended}, the recovery {recovery:?}")
}

/// The state and the reason of the wait of each recovery, with its account.
fn recovery(team: &Team) -> Vec<(String, Option<String>, Option<String>)> {
    let db = team.core.db();
    let all = "SELECT state, wait_reason, account_id FROM recovery_episodes ORDER BY opened_at";
    let mut all = db.prepare(all).unwrap();
    let rows = all.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

/// Waits, and says at a red what stood there.
async fn comes(what: &str, at: (&Team, &Role, &Work), state: impl Fn() -> bool) {
    let until = Instant::now() + LONG;
    while !state() {
        let (team, role, work) = at;
        assert!(
            Instant::now() < until,
            "waiting for {what}: {}",
            scene(team, role, work)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Event: the client says neither who is signed in nor whether there are extra charges. A recovery
/// that was on at the stop asks by itself, and no question of this wait stands beside it. One that is
/// switched on after the end was told does not take this agent, so the end stays. Without an answer
/// about the charges nobody is asked who is signed in, so they become unknown before the stop or
/// after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_recovery_that_was_on_at_the_stop_stands_in_for_these_questions() {
    const TRIED_AT_THE_STOP: &str = "account.managed_successor_failed";
    for (on, charges_known) in [(false, true), (true, false), (true, true)] {
        let mut team = Team::of("recovery_tick_ms = 50\nmove_confirm_ms = 5000\n").await;
        let (role, work) = team.works("worker").await;
        let unknown = json!({"account_id": team.pair.second.id, "overage": "unknown"});
        client_says(&team.pair.second, "silent");
        team.core.service().accounts.proofs.age(MINUTE);
        let switch = json!({"role_id": role.id, "on_reboot": false, "on_reset": true,
            "on_crash": false, "authority": "ade", "expect_revision": 0});
        if on {
            ok(&team.owner.req("role.recovery.set", switch.clone()).await);
        }
        if !charges_known {
            ok(&team.owner.req("account.update", unknown.clone()).await);
        }
        under_lock(&team.core, || {
            team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
        });
        check_gates(&team.core, &team.pair.project);
        comes("the try at the stop", (&team, &role, &work), || {
            traced(&team.core, TRIED_AT_THE_STOP) > 0
        })
        .await;
        let questions = || {
            let known = skipped(&team.core, &role.terminal);
            known.iter().any(|skip| skip["unanswered"].is_object())
        };
        if on {
            let scene = scene(&team, &role, &work);
            assert!(!questions(), "a question beside the recovery: {scene}");
        } else {
            comes("the end of the questions", (&team, &role, &work), || {
                traced(&team.core, ASKED_LAST) > 0
            })
            .await;
        }
        if charges_known {
            assert!(asked(&team) > 0, "nobody asked who is signed in");
            ok(&team.owner.req("account.update", unknown).await);
        }
        if !on {
            ok(&team.owner.req("role.recovery.set", switch).await);
        }

        // The agent's own account is at its limit, which comes before any question about charges.
        let own = Some(team.pair.first.id.clone());
        let waits = ("waiting".to_owned(), Some("limit".to_owned()), own);
        let expected = if on { vec![waits] } else { Vec::new() };
        comes("the recovery", (&team, &role, &work), || {
            recovery(&team) == expected
        })
        .await;
        two_looks(&team.core).await;
        let (goes_on, unanswered) = if on {
            (json!(true), Value::Null)
        } else {
            (Value::Null, json!("claude_code"))
        };
        for _ in 0..40 {
            let scene = scene(&team, &role, &work);
            assert_eq!(questions(), !on, "on {on}: {scene}");
            let ended = work.ended(&team.core);
            assert_eq!(ended["goes_on"], goes_on, "on {on}: {scene}");
            assert_eq!(ended["unanswered"], unanswered, "on {on}: {scene}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let scene = scene(&team, &role, &work);
        println!("on {on}, charges known {charges_known}: {scene}");
        assert_eq!(recovery(&team), expected, "on {on}: {scene}");
        assert_no_launch(&team.core);
        assert_eq!(traced(&team.core, ASKED_LAST), usize::from(!on), "{scene}");
    }
}
