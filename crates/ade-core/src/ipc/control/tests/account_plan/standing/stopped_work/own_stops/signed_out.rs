//! The account that a move left is signed out: its client gives no number until somebody signs in,
//! so nobody waits for one and no time is promised (docs/contracts/recovery.md).
use super::*;

/// What its client says about the account, as of now. Call it under the store's lock.
fn says(core: &Core, account: &Account, state: &str) {
    let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1), updated_at = ?2
                  WHERE id = ?3";
    let changed = core.db().execute(stored, params![state, now(), account.id]);
    assert_eq!(changed.unwrap(), 1);
}

/// The recovery of the worker's role, as the screens get it.
async fn recovery_of(core: &Core, pair: &Pair, worker: &Worker) -> Value {
    let mut owner = core.owner().await;
    let listed = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    let roles = ok(&listed)["roles"].as_array().unwrap();
    let id = &worker.started["role"]["id"];
    let role = roles.iter().find(|role| &role["id"] == id);
    role.expect("the role is listed")["recovery"].clone()
}

/// Waits for this wait of the open episode. Until then there may be none, or one that is starting.
async fn waits_because(core: &Core, reason: &str) {
    let open = "SELECT wait_reason FROM recovery_episodes
                WHERE closed_at IS NULL AND state = 'waiting'";
    wait(reason, || {
        let db = core.db();
        let found = db.query_row(open, [], |row| row.get::<_, Option<String>>(0));
        (found.ok().flatten().as_deref() == Some(reason)).then_some(())
    })
    .await;
}

/// Event: the account that was left signs out, or loses its sign-in, while the kept try waits for
/// its reset. The other account has room: the agent goes on there at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_signs_out_before_its_reset_goes_on_at_once() {
    for state in ["signed_out", "expired"] {
        let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
        assert_eq!(waiting(&core).1.as_deref(), Some("limit"));
        let recovery = recovery_of(&core, &pair, &worker).await;
        assert!(recovery.get("waiting_account_id").is_none(), "{recovery}");
        works_again(&core);
        under_lock(&core, || says(&core, &pair.first, state));
        assert_resume(&last_launch(&core), &pair.second, &worker.launch);
        assert!(now() < reset, "it did not wait for the reset");
    }
}

/// Event: the reset of the account that was left passes and that account is signed out. The agent
/// does not wait for a reading of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_is_signed_out_after_its_reset_goes_on_on_the_other() {
    let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    works_again(&core);
    past_reset(&core, reset, || {
        says(&core, &pair.first, "signed_out");
        pair.second.reading(&core, 20, now() + 300 * MINUTE);
    })
    .await;
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Event: the same, and the try that was kept fails where the move put the agent. It was made for
/// an account that nobody waits for: the recovery ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_is_signed_out_has_no_try_kept_after_one_fails() {
    let (core, pair, _, _, starts) = tries_spent_on_the_second_account().await;
    under_lock(&core, || says(&core, &pair.first, "signed_out"));
    ends_for_its_tries(&core).await;
    let tried = starts.lock().unwrap().clone();
    assert_eq!(tried.len(), 5);
    assert_eq!(tried[4], Some(pair.second.home.clone()));
}

/// Event: the account that was left is signed out, and the last try fails where the move put the
/// agent. The record of the stop stands again, without the time of that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_fails_while_the_left_account_is_signed_out_leaves_no_time_in_the_record() {
    let (core, pair, worker, _, _) = tries_spent_on_the_second_account().await;
    under_lock(&core, || says(&core, &pair.first, "signed_out"));
    ends_for_its_tries(&core).await;
    let (record, _) = recorded(&core, &worker.work);
    assert_eq!(record["reason"], "gate_stop", "{record}");
    assert!(record.get("until").is_none(), "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
}

/// A sign-in that is only unknown is not a sign-out: the reading is still waited for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_accounts_sign_in_is_unknown_still_waits_for_its_reading() {
    let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    works_again(&core);
    past_reset(&core, reset, || says(&core, &pair.first, "unknown")).await;
    waits_because(&core, "reading").await;
    let recovery = recovery_of(&core, &pair, &worker).await;
    assert!(recovery.get("waiting_account_id").is_none(), "{recovery}");
    assert_no_launch(&core);
}

/// The move ran nobody, and before the recovery looks the account that was left signs out and the
/// other one fills up, as `second` says. Also the reset of the first one, which is still to come.
async fn waits_for_the_sign_in(second: impl FnOnce(&Core, &Account)) -> (Core, Pair, Worker, i64) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = far_reset();
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let ends = (NoStart::ClientEnds, reset);
    let check = fails_the_start(&core, &pair, &worker.terminal, &share, ends, || {
        ends_at_its_start(&core, None);
        under_lock(&core, || {
            says(&core, &pair.first, "signed_out");
            second(&core, &pair.second);
        });
    });
    check.join().unwrap();
    waits_because(&core, "sign_in").await;
    (core, pair, worker, reset)
}

/// Event: the account that was left is signed out and the other one is full. The reason names the
/// first one, and no time is promised. After the sign-in and a reading the agent goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_with_nowhere_to_go_waits_for_the_sign_in_and_is_promised_no_time() {
    let (core, pair, worker, reset) = waits_for_the_sign_in(full_for_hours).await;
    assert_eq!(waiting(&core).2, None);
    let recovery = recovery_of(&core, &pair, &worker).await;
    assert_eq!(recovery["waiting"], "sign_in", "{recovery}");
    assert_eq!(recovery["waiting_account_id"], pair.first.id, "{recovery}");
    assert_eq!(recovery["next_check_at"], Value::Null, "{recovery}");
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert!(record.get("until").is_none(), "{record}");
    person_hears_the_same(&core, &worker.terminal, &record);
    assert_no_launch(&core);

    works_again(&core);
    past_reset(&core, reset, || {
        says(&core, &pair.first, "signed_in");
        pair.first.reading(&core, 20, now() + 300 * MINUTE);
    })
    .await;
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

fn full_for_hours(core: &Core, account: &Account) {
    account.reading(core, 100, now() + 300 * MINUTE);
}

/// A day of the wait has passed, and the recovery looks again.
fn a_day_passes(core: &Core) {
    under_lock(core, || {
        let aged = "UPDATE recovery_episodes SET wait_started_at = wait_started_at - 86400000
                    WHERE state = 'waiting'";
        assert_eq!(core.db().execute(aged, []).unwrap(), 1);
        looks_again(core);
    });
}

/// Event: the account that was left is signed out, the other one is full until a time days away,
/// and nobody signs in for a day. The recovery does not end, and once the other one has room the
/// agent goes on there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_other_account_resets_by_itself_is_not_given_up_for_the_sign_in() {
    let days = now() + 3 * 24 * 60 * MINUTE;
    let (core, pair, worker, _) =
        waits_for_the_sign_in(|core, second| second.reading(core, 100, days)).await;
    // Probe: `held` keeps the recovery's pass that the passing day starts until the case has
    // written; `mended` holds it too, lets it go and takes the writer's turn before writing.
    let hold = std::env::var("W859_HOLD").unwrap_or_default();
    let id = worker.started["role"]["id"].as_str().unwrap().to_owned();
    let gate = (!hold.is_empty()).then(|| core.service().pty.park_attempt_of(&id));
    a_day_passes(&core);
    if let Some(gate) = &gate {
        assert!(gate.parks_within(BOUND), "waiting for the recovery's pass");
        eprintln!("W859 {hold}: the pass is held, episode {}", row(&core));
    }
    two_looks(&core).await;
    assert_eq!(
        counted_rows(&core, "recovery_episodes WHERE closed_at IS NULL"),
        1,
        "given up although the other account resets by itself"
    );
    assert_eq!(waiting(&core).1.as_deref(), Some("sign_in"));
    let recovery = recovery_of(&core, &pair, &worker).await;
    assert_eq!(recovery["next_check_at"], Value::Null, "{recovery}");
    assert_no_launch(&core);

    works_again(&core);
    let service = core.service();
    let mut turn = None;
    if hold == "mended" {
        if let Some(gate) = &gate {
            gate.open();
        }
        wait_blocking("the recovery writer", || {
            turn = service.recovery.try_writer();
            turn.is_some()
        });
        eprintln!(
            "W859 {hold}: the writer's turn is taken, episode {}",
            row(&core)
        );
    }
    under_lock(&core, || {
        pair.second.reading(&core, 20, days);
        looks_again(&core);
    });
    drop(turn);
    eprintln!("W859 {hold}: written, episode {}", row(&core));
    if let Some(gate) = &gate {
        gate.open();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    eprintln!(
        "W859 {hold}: 500 ms later, at {}, episode {}",
        now(),
        row(&core)
    );
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Probe: the open episode's wait as stored.
fn row(core: &Core) -> String {
    let open = "SELECT state, wait_reason, due_at, checked_at FROM recovery_episodes
                WHERE closed_at IS NULL";
    core.db()
        .query_row(open, [], |row| {
            Ok(format!(
                "state={} wait={:?} due_at={:?} checked_at={:?}",
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })
        .unwrap_or_else(|error| error.to_string())
}

/// Event: after the sign-in the account that was left is still full. The record of the stop has its
/// time again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_is_full_after_the_sign_in_has_the_time_in_its_record() {
    let (core, pair, worker, reset) = waits_for_the_sign_in(full_for_hours).await;
    two_looks(&core).await;
    assert!(worker.work.ended(&core).get("until").is_none());

    let later = now() + 400 * MINUTE;
    works_again(&core);
    past_reset(&core, reset, || {
        says(&core, &pair.first, "signed_in");
        pair.first.reading(&core, 100, later);
        pair.second.reading(&core, 100, later);
    })
    .await;
    wait("the time in the record", || {
        (worker.work.ended(&core)["until"] == json!(timestamp(later))).then_some(())
    })
    .await;
    let record = worker.work.ended(&core);
    person_hears_the_same(&core, &worker.terminal, &record);
    assert_no_launch(&core);
}

/// Event: nobody signs in for a day, and nothing says when the other account has room again. The
/// recovery ends and says that the account needs a sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_nobody_signs_in_for_ends_after_a_day_for_the_sign_in() {
    let (core, _, _, _) = waits_for_the_sign_in(full_with_no_reset).await;
    a_day_passes(&core);
    let ended = "recovery_episodes WHERE state = 'failed' AND reason = 'sign_in'";
    wait("the end of the recovery", || {
        (counted_rows(&core, ended) == 1).then_some(())
    })
    .await;
    assert_no_launch(&core);
}

/// Event: an account that cannot be asked, by the organisation's cached settings in its folder and
/// on Windows always, has numbers, and somebody looks at its limits or checks its sign-in. The
/// numbers stay, with their time. A sign-out takes them away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_at_an_account_that_cannot_be_asked_keeps_its_numbers() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
    under_lock(&core, || {
        pair.first.reading(&core, 60, now() + 300 * MINUTE);
    });
    // The windows of the stored reading and its time.
    let stored = || -> Option<(String, String)> {
        let db = core.db();
        let kept = "SELECT json_extract(reading, '$.windows'), json_extract(reading, '$.read_at')
                    FROM account_readings WHERE account_id = ?1";
        db.query_row(kept, [&pair.first.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .ok()
    };
    let before = stored();
    assert!(before.is_some());
    let account = json!({"account_id": pair.first.id});
    for request in ["account.read_limits", "account.check_sign_in"] {
        ok(&owner.req(request, account.clone()).await);
        assert_eq!(stored(), before, "{request}");
    }
    under_lock(&core, || says(&core, &pair.first, "signed_out"));
    ok(&owner.req("account.read_limits", account).await);
    assert_eq!(stored(), None, "after a sign-out");
}
