//! Who pays for an account, and the try that the recovery keeps for the announced time of the account
//! that a move left: an account with a key, a token or an untold sign-in is never started by it, and
//! the try goes where the move put the agent (docs/contracts/recovery.md, "Limits and resets").
use super::*;
use crate::{
    store::{Change, HistoryRow, RecoveryWrite, Store},
    supervisor::duty,
    wire::agents::{RecoveryCause, RecoveryHistoryKind},
};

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

/// Event: one try is kept for the account that was left, and the line of a try went to the other
/// account since its time. That line spends nothing of the one that was left. A line that a standing
/// agent got on the account itself does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_went_to_the_other_account_leaves_the_kept_try() {
    let (core, pair, _, _, _) = tries_spent_on_the_second_account().await;
    never_asked_by(&core, &pair.first, Unasked::Rule);
    tries_are_over(&core).await;
    let service = core.service();
    let handle = service.store_handle().unwrap();
    // A time that has passed, with no try and no reading of the account that was left since.
    let since = now();
    let asked = "SELECT role_id FROM recovery_episodes WHERE closed_at IS NULL";
    let role: String = core.db().query_row(asked, [], |row| row.get(0)).unwrap();
    let mut db = handle.lock().unwrap();
    let episode = db.open_episode(&role).unwrap().expect("an episode");
    let proof = |db: &Store| {
        let proof = duty::reset_proof(&service, db, &episode, &pair.first.id, since);
        match proof.unwrap() {
            duty::ResetProof::Time { .. } => "time",
            duty::ResetProof::Spent => "spent",
            _ => "no proof",
        }
    };
    let untouched = proof(&db);
    let line = |episode_id: Option<String>, account: &Account| {
        let mut row = HistoryRow::of(&episode, RecoveryHistoryKind::Continuation, now());
        row.episode_id = episode_id;
        row.cause = Some(RecoveryCause::Reset);
        row.account_id = Some(account.id.clone());
        row.reason = Some("sent".into());
        row
    };
    let mut write = |row: HistoryRow| {
        let history = [row];
        let change = Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: None,
            history: &history,
            mail: None,
        });
        db.apply(&[change]).unwrap();
        proof(&db)
    };
    // The line of the try on the other account, then one of a standing agent there, then here.
    let tried_there = write(line(Some(episode.id.clone()), &pair.second));
    let stood_there = write(line(None, &pair.second));
    let stood_here = write(line(None, &pair.first));
    drop(db);
    let found = [untouched, tried_there, stood_there, stood_here];
    assert_eq!(found, ["time", "time", "time", "spent"]);
}

/// Event: the account that was left is read again before its reset, three times, and is as full as
/// it was. The try that is kept for it waits for the reset: nothing starts where the move put the
/// agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_the_left_account_before_its_reset_leaves_the_kept_try() {
    let (core, pair, _worker, reset, starts) = tries_spent_on_the_second_account().await;
    let before = starts.lock().unwrap().len();
    let mut began = Vec::new();
    for _ in 0..3 {
        under_lock(&core, || pair.first.reading(&core, 100, reset));
        tries_are_over(&core).await;
        began.push(starts.lock().unwrap().len() - before);
        eprintln!("ran: starts since the tries were spent {began:?}");
    }
    assert!(now() < reset, "looked before the reset");
    assert_eq!(began, [0, 0, 0], "{}", whole_record(&core));
    assert_eq!(waiting(&core), (2, Some("limit".into()), Some(reset)));
}
