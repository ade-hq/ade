//! Who pays for an account, and the try that the recovery keeps for the announced time of the account
//! that a move left: an account with a key, a token or an untold sign-in is never started by it, and
//! the try goes where the move put the agent (docs/contracts/recovery.md, "Limits and resets").
use super::*;

/// What Claude Code answers from here on when it is asked who is signed in to the account, and the
/// check that hears it. `None`: a stored sign-in whose method nobody told.
async fn signs_in(core: &Core, account: &Account, method: Option<&str>) {
    if let Some(method) = method {
        fs::write(account.home.join("auth-method"), method).unwrap();
        let mut owner = core.owner().await;
        let asked = json!({"account_id": account.id});
        ok(&owner.req("account.check_sign_in", asked).await);
    } else {
        under_lock(core, || {
            let untold = "UPDATE accounts SET sign_in = json_remove(sign_in, '$.method')
                          WHERE id = ?1";
            assert_eq!(core.db().execute(untold, [&account.id]).unwrap(), 1);
        });
    }
    let asked = "SELECT kind, overage, json_extract(sign_in, '$.method')
                 FROM accounts WHERE id = ?1";
    let found: (String, String, Option<String>) = core
        .db()
        .query_row(asked, [&account.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    eprintln!("ran: {} stands as {found:?}", account.id);
    let expected = (
        "subscription".into(),
        "none".into(),
        method.map(String::from),
    );
    assert_eq!(found, expected);
}

/// Prints the recovery's episodes with the count that the core keeps, and its history.
fn tells(core: &Core, what: &str) {
    let db = core.db();
    let episodes = "SELECT json_object('id', id, 'state', state, 'reason', reason,
                        'attempts', attempts, 'wait', wait_reason, 'account', account_id)
                    FROM recovery_episodes ORDER BY opened_at";
    let history = "SELECT json_object('seq', seq, 'kind', kind, 'reason', reason,
                       'account', account_id, 'episode', episode_id)
                   FROM recovery_history ORDER BY seq";
    for (table, asked) in [("episode", episodes), ("history", history)] {
        let mut query = db.prepare(asked).unwrap();
        let rows = query.query_map([], |row| row.get::<_, String>(0)).unwrap();
        for row in rows {
            eprintln!("ran: {what} {table} {}", row.unwrap());
        }
    }
}

/// Event: the agent was moved away, its tries there are used up, and the announced time of the
/// account that it left passes while that account is not paid by its plan. That account is not
/// started, and the try that is kept is made where the move put the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kept_try_passes_by_an_account_that_no_plan_pays() {
    let methods = [
        Some("claude.ai"),
        Some("api_key"),
        Some("api_key_helper"),
        Some("third_party"),
        Some("oauth_token"),
        None,
    ];
    for &settings in ways() {
        for method in methods {
            eprintln!("ran: body of the kept try, settings {settings}, {method:?}");
            let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
            of_an_organisation(&pair.first, settings);
            works_again(&core);
            signs_in(&core, &pair.first, method).await;
            past_reset(&core, reset, || {}).await;
            let expected = if method == Some("claude.ai") {
                &pair.first
            } else {
                &pair.second
            };
            assert_resume(&last_launch(&core), expected, &worker.launch);
            two_looks(&core).await;
            tells(&core, "after");
            assert!(core.launches.try_recv().is_err(), "{method:?}");
        }
    }
}

/// Event: the same, and a key pays for the account where the move put the agent too. Nothing is
/// started on either. How the recovery then stands is printed and not asserted here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_on_both_accounts_leaves_the_kept_try_unmade() {
    for &settings in ways() {
        eprintln!("ran: body of two keys, settings {settings}");
        let (core, pair, worker, reset, starts) = tries_spent_on_the_second_account().await;
        of_an_organisation(&pair.first, settings);
        of_an_organisation(&pair.second, settings);
        works_again(&core);
        signs_in(&core, &pair.first, Some("api_key")).await;
        signs_in(&core, &pair.second, Some("api_key")).await;
        let before = starts.lock().unwrap().len();
        // The recovery that the announced time is for: one, and open before that time.
        let open = "SELECT id FROM recovery_episodes WHERE closed_at IS NULL";
        let episode: String = core.db().query_row(open, [], |row| row.get(0)).unwrap();
        assert_eq!(
            counted_rows(&core, "recovery_episodes WHERE closed_at IS NULL"),
            1
        );
        past_reset(&core, reset, || {}).await;
        // A look that changes nothing writes no row. So one more is brought about after the announced
        // time: a whole pass of the recovery from then on has judged it, and left its mark on it.
        let service = core.service();
        let (looked, begun) = under_lock(&core, || {
            looks_again(&core);
            (now(), service.recovery.passes_begun())
        });
        wait("a whole pass after the announced time", || {
            (service.recovery.passes_begun() >= begun + 2).then_some(())
        })
        .await;
        let judged = format!(
            "recovery_episodes WHERE id = '{episode}' AND (state <> 'waiting' OR due_at > {looked})"
        );
        wait("the look at that recovery", || {
            (counted_rows(&core, &judged) == 1).then_some(())
        })
        .await;
        two_looks(&core).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        tells(&core, "after");
        assert!(core.launches.try_recv().is_err());
        assert_eq!(starts.lock().unwrap().len(), before);
        let mut owner = core.owner().await;
        let listed = owner
            .req("terminal.list", json!({"project_id": pair.project}))
            .await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == worker.terminal["id"]);
        let tab = tab.unwrap();
        eprintln!(
            "ran: the tab says state={} waits={} record={}",
            tab["state"],
            tab["waits"],
            worker.work.ended(&core)
        );
        assert_ne!(tab["state"], "running");
    }
}
