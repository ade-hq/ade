//! The one try that is kept for the account that a move left is behind the reset of that account:
//! until then adehq starts nothing by itself, whatever asks the recovery to look
//! (docs/contracts/recovery.md, "Automatic recovery").
use super::*;

/// Every pass of the recovery that the last change can wake is over, and no try runs.
async fn looked(core: &Core) {
    let service = core.service();
    let running = "recovery_episodes WHERE state IN ('starting', 'verifying', 'watching')";
    for _ in 0..2 {
        // The first of the two passes began after this moment, and it is over.
        let begun = service.recovery.passes_begun();
        wait("a whole pass of the recovery with no try left", || {
            let passed = service.recovery.passes_begun() >= begun + 2;
            (passed && counted_rows(core, running) == 0).then_some(())
        })
        .await;
    }
}

/// The person changes the project's plan on its screen: the second account gets a share.
async fn edits_the_plan(core: &Core, pair: &Pair) {
    let mut owner = directory_test_picker(core).await;
    let asked = json!({"project_id": pair.project});
    let shown = owner.req("account.plan.get", asked).await;
    let allowed = [(&pair.first, 50), (&pair.second, 95)].map(|(account, share)| {
        json!({"account_id": account.id, "client": account.client, "spend_cap": null,
            "limit_share_percent": null, "five_hour_share_percent": share})
    });
    let plan = json!({"auto_move": true, "allowed": allowed, "overflow": []});
    let saved = json!({"project_id": pair.project, "revision": ok(&shown)["revision"],
        "plan": plan});
    ok(&owner.req("account.plan.set", saved).await);
}

/// Event: the three tries are spent, and before the reset of the left account the recovery looks
/// again and again: the account where the agent stands is read three times, the left one is read
/// once and is as full as it was, and the person changes the plan. Nothing starts, and the row
/// still says when the next try is. Then the person starts the agent by the plan, which goes at
/// once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_person_starts_the_agent_before_the_reset_of_the_account_that_was_left() {
    let (core, pair, worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    let before = starts.lock().unwrap().len();
    let started = |began: &mut Vec<usize>| {
        began.push(starts.lock().unwrap().len() - before);
        eprintln!("ran: starts since the tries were spent {began:?}");
    };
    let mut began = Vec::new();
    for (account, percent) in [
        (&pair.second, 10),
        (&pair.second, 10),
        (&pair.second, 10),
        (&pair.first, 100),
    ] {
        under_lock(&core, || account.reading(&core, percent, reset));
        looked(&core).await;
        started(&mut began);
    }
    edits_the_plan(&core, &pair).await;
    looked(&core).await;
    started(&mut began);
    assert!(now() < reset, "looked before the reset");
    assert_eq!(began, [0; 5], "{}", whole_record(&core));
    let mut owner = core.owner().await;
    let asked = json!({"project_id": pair.project});
    let listed = owner.req("role.list", asked).await;
    let id = &worker.started["role"]["id"];
    let mut roles = ok(&listed)["roles"].as_array().unwrap().iter();
    let row = &roles.find(|role| &role["id"] == id).unwrap()["recovery"];
    assert_eq!(row["waiting"], "limit", "{row}");
    assert_eq!(row["next_check_at"], timestamp(reset), "{row}");
    works_again(&core);
    let current = "SELECT current_generation FROM recovery_episodes WHERE closed_at IS NULL";
    let current: i64 = core.db().query_row(current, [], |row| row.get(0)).unwrap();
    // A plain press keeps the account that the person chose for the role, the one that was left
    // and is read as full here: refused, and never replaced in silence (accounts.md 3.4).
    let mut order =
        json!({"role_id": id, "expect_generation": current, "session": "resume", "grace_ms": 0});
    let refused = owner
        .mutation("agent.relaunch", order.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "reading_full",
        "{refused}"
    );
    order["by_plan"] = json!(true);
    ok(&owner
        .mutation("agent.relaunch", order, Uuid::now_v7())
        .await);
    assert!(now() < reset, "the person did not wait for the reset");
}

/// Event: a quarter of an hour after the leave the left account is read and shows room to spare
/// before its announced reset, and the kept try that this lets go fails. The account is read the
/// same three more times. One try in all, on the account that was left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_early_reset_of_the_left_account_lets_the_one_kept_try_go_there() {
    let (core, pair, _worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    let before = starts.lock().unwrap().len();
    left_ago(&core, &pair.first, 16 * 60_000);
    let mut began = Vec::new();
    for _ in 0..4 {
        under_lock(&core, || pair.first.reading(&core, 10, reset));
        looked(&core).await;
        began.push(starts.lock().unwrap().len() - before);
        eprintln!("ran: starts since the tries were spent {began:?}");
    }
    assert!(now() < reset, "looked before the reset");
    assert_eq!(began, [1; 4], "{}", whole_record(&core));
    assert_eq!(written_off(&core), 4, "the kept try failed");
    let made = starts.lock().unwrap()[before].clone();
    assert_eq!(made, Some(pair.first.home.clone()), "the account left");
}

/// Event: the three tries are spent, the account where the agent stands is put on hold for an hour
/// and the left one signs out. That wait is for the hold, and it is looked at again before the end
/// of the hold, as any dated wait is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_anything_else_is_still_looked_at_again_before_its_end() {
    let (core, pair, _worker, _reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    crate::ipc::control::tests::account_plan::holds::hold(&core, &pair.project, &pair.second).await;
    under_lock(&core, || {
        let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out'),
                   updated_at = ?1 WHERE id = ?2";
        let out = core.db().execute(out, params![now(), pair.first.id]);
        assert_eq!(out.unwrap(), 1);
    });
    wait("the wait for the hold", || {
        (waiting_now(&core)?.1.as_deref() == Some("account_held")).then_some(())
    })
    .await;
    let due = "SELECT due_at FROM recovery_episodes WHERE closed_at IS NULL";
    let due: i64 = core.db().query_row(due, [], |row| row.get(0)).unwrap();
    assert!(due <= now() + 15 * MINUTE, "{}", whole_record(&core));
}
