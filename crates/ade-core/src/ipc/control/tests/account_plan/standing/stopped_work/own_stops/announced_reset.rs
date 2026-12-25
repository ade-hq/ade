//! The limits of an account cannot be asked: the reset that was announced for it is the proof that
//! it can be tried again (docs/contracts/recovery.md, "Limits and resets").
use super::*;

/// The ways in which an account cannot be asked: an organisation's settings in its folder, on every
/// system, and Windows itself.
fn ways() -> &'static [bool] {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        &[true, false]
    } else {
        &[true]
    }
}

/// What an organisation's server sent last, in the account's folder: Claude Code is never asked for
/// its limits there.
fn of_an_organisation(account: &Account, settings: bool) {
    if settings {
        fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    }
}

/// A worker that adehq stopped at the project's share of the first account, with the recovery after
/// a reset on. The second account stays full beyond that reset.
async fn stopped_with_nowhere_to_go(settings: bool) -> (Core, Pair, Worker, i64) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.first, settings);
    let reset = far_reset();
    under_lock(&core, || {
        pair.first.reading(&core, 60, reset);
        pair.second.reading(&core, 100, now() + 300 * MINUTE);
    });
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &share, &[], true);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["goes_on"], true, "{record}");
    assert_eq!(record["until"], json!(timestamp(reset)), "{record}");
    (core, pair, worker, reset)
}

/// The one start that the announced time brought, on this account, and none after it.
async fn one_try(core: &Core, starts: &Starts, account: &Account) {
    wait("the try after the announced time", || {
        (written_off(core) == 1).then_some(())
    })
    .await;
    two_looks(core).await;
    assert_eq!(*starts.lock().unwrap(), [Some(account.home.clone())]);
}

/// Event: the announced reset passes and nobody can ask the account for its limits. The agent does
/// not wait for a reading: it is tried on that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_cannot_be_asked_takes_its_agent_back_after_the_announced_reset() {
    for &settings in ways() {
        let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

/// Event: every try on the second account failed before the first one reset. The try that is left
/// is made once the announced time has passed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kept_try_is_made_after_the_announced_reset() {
    for &settings in ways() {
        let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
        of_an_organisation(&pair.first, settings);
        works_again(&core);
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

/// Event: the same after a move, when the account that was left holds another history of the
/// session: the try goes on there in a new session, with what the outgoing one has said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_try_after_the_announced_reset_can_go_on_in_a_new_session() {
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        let reset = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 60, reset);
            pair.second.reading(&core, 10, now() + 300 * MINUTE);
        });
        let share = [(&pair.first, Some(50)), (&pair.second, Some(50))];
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        wait("the move to the second account", || {
            (last_launch(&core).session == worker.launch.session
                && last_launch(&core).pid != worker.launch.pid)
                .then_some(())
        })
        .await;
        let moved = last_launch(&core);
        assert_home(&moved, &pair.second);
        let current = json!({"id": worker.terminal["id"], "generation": 2});
        let _peer = verified_claude(&core, &current, &moved, true).await;
        tokio::time::sleep(Duration::from_secs(8)).await;
        eprintln!("835M moves {:?}", move_states(&core, &worker.terminal));
        let row = "SELECT json_object('state', state, 'generation', generation, 'all', *) FROM account_moves";
        let _ = row;
        let db = core.db();
        let mut all = db.prepare("SELECT * FROM account_moves").unwrap();
        let names: Vec<String> = all.column_names().iter().map(|one| (*one).into()).collect();
        let mut rows = all.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for (at, name) in names.iter().enumerate() {
                let value: rusqlite::types::Value = row.get(at).unwrap();
                eprintln!("835M {name} = {value:?}");
            }
        }
        drop(rows);
        drop(all);
        drop(db);
        eprintln!("835M adapter {:?}", adapter(&core, &current));
        wait("the end of the move", || {
            (move_states(&core, &worker.terminal) == ["done"]).then_some(())
        })
        .await;
        pack_git(&core, true);
        let session = format!("projects/team-fixture/{}.jsonl", worker.launch.session);
        fs::write(pair.first.home.join(session), b"another history\n").unwrap();
        under_lock(&core, || {
            pair.second.reading(&core, 60, now() + 300 * MINUTE);
        });
        check_gates(&core, &pair.project);
        wait("the stop on the second account", || {
            (worker.work.ended(&core)["goes_on"] == true).then_some(())
        })
        .await;
        two_looks(&core).await;
        past_reset(&core, reset, || {}).await;
        let next = last_launch(&core);
        assert_home(&next, &pair.first);
        assert_ne!(next.session, worker.launch.session);
        assert!(!next.args.iter().any(|arg| arg == "--resume"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observed_the_one_try_does_not_start_and_nothing_is_read() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let starts = ends_at_its_start(&core, None);
    let say = |at: &str| {
        eprintln!("835B {at} record {}", worker.work.ended(&core));
        for (to, text) in worker.work.told(&core) {
            eprintln!("835B {at} stopped-letter to {} : {text:?}", to["event"]);
        }
        for (_, text) in worker.work.notices(&core, "recovery_failed") {
            eprintln!("835B {at} failed-letter : {text:?}");
        }
        let db = core.db();
        let sql =
            "SELECT r.key || ': ' || m.text FROM messages m JOIN roles r ON r.id = m.to_role_id
                   WHERE json_extract(m.notice, '$.event') = 'recovery_failed'";
        let mut rows = db.prepare(sql).unwrap();
        for letter in rows.query_map([], |row| row.get::<_, String>(0)).unwrap() {
            eprintln!("835B {at} any-failed-letter {:?}", letter.unwrap());
        }
        drop(rows);
        drop(db);
        let row = "SELECT state, wait_reason, wait_due_at, attempts, reason FROM recovery_episodes";
        let row: (String, Option<String>, Option<i64>, i64, Option<String>) = core
            .db()
            .query_row(row, [], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap();
        eprintln!("835B {at} episode {row:?}");
    };
    say("before");
    past_reset(&core, reset, || {}).await;
    one_try(&core, &starts, &pair.first).await;
    two_looks(&core).await;
    say("after the try");
    under_lock(&core, || {
        let day = "UPDATE recovery_episodes SET wait_started_at = wait_started_at - 90000000,
                   due_at = 0 WHERE state = 'waiting'";
        core.db().execute(day, []).unwrap();
    });
    wait("the end of the recovery", || {
        let closed = "recovery_episodes WHERE closed_at IS NOT NULL";
        (counted_rows(&core, closed) == 1).then_some(())
    })
    .await;
    two_looks(&core).await;
    say("after a day");
    assert_eq!(starts.lock().unwrap().len(), 1);
}

/// Event: the client of that try meets the limit and names a new time. The agent waits for that
/// one, and once it has passed there is one try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_that_the_try_meets_is_waited_for_until_its_new_time() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        let starts = ends_at_its_start(&core, None);
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        // What the client said of its limit.
        let next = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 100, next);
            looks_again(&core);
        });
        wait("the wait for the new time", || {
            (waiting(&core).2 == Some(next)).then_some(())
        })
        .await;
        assert_eq!(starts.lock().unwrap().len(), 1);
        past_reset(&core, next, || {}).await;
        wait("the try after the new time", || {
            (starts.lock().unwrap().len() == 2).then_some(())
        })
        .await;
    }
}

/// Event: the client of that try meets the limit and names no time. Nothing more is promised.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_without_a_new_time_gets_no_other_try() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        let starts = ends_at_its_start(&core, None);
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        under_lock(&core, || {
            full_with_no_reset(&core, &pair.first);
            looks_again(&core);
        });
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_eq!(starts.lock().unwrap().len(), 1);
        assert_eq!(waiting(&core).2, None);
    }
}

/// Event: nobody named a time for the limit at which the agent stands. Nothing is guessed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_without_any_time_is_not_tried() {
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        nowhere_to_go(&core, &pair, false, None);
        under_lock(&core, || full_with_no_reset(&core, &pair.first));
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_no_launch(&core);
        assert_eq!(waiting(&core).2, None);
    }
}

/// Event: the account is signed out when its reset passes. Whatever the time says, it takes no try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_out_account_is_not_tried_whatever_the_time_says() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        under_lock(&core, || {
            let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out'),
                       updated_at = ?1 WHERE id = ?2";
            let out = core.db().execute(out, params![now(), pair.first.id]);
            assert_eq!(out.unwrap(), 1);
        });
        past_reset(&core, reset, || {}).await;
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_no_launch(&core);
    }
}

/// Event: another session of the account brings numbers before the recovery looks: they decide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_of_another_session_decides_before_the_time_does() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        // The recovery does not look until the case says so: the numbers are there first.
        under_lock(&core, || {
            let later = "UPDATE recovery_episodes SET due_at = ?1, wait_due_at = NULL
                         WHERE state = 'waiting'";
            let held = core.db().execute(later, [now() + 60 * MINUTE]);
            assert_eq!(held.unwrap(), 1);
        });
        reset_comes(&core, reset);
        let next = now() + 30 * MINUTE;
        under_lock(&core, || {
            pair.first.reading(&core, 100, next);
            looks_again(&core);
        });
        wait("the wait for that time", || {
            (waiting(&core).2 == Some(next)).then_some(())
        })
        .await;
        assert_no_launch(&core);
    }
}
