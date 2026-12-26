//! The same key, known to the client alone, on another account of the plan: an agent that adehq
//! moves there by itself, at its bound or when room comes, goes only by the client's answer.
use super::*;
use crate::ipc::control::tests::account_plan::standing::signed_outside::{
    named_the_plan_before, none_started,
};

/// A worker that comes to the project's share of the first account. The second has room, is never
/// asked for its limits, and its client says `method` from the time that the plan has it.
async fn at_its_bound(method: &str) -> (Core, Pair, Worker) {
    at_its_bound_after(method, |_, _, _| {}).await
}

/// The same, and `before` it comes to the share.
async fn at_its_bound_after(
    method: &str,
    before: impl FnOnce(&Core, &Pair, &Worker),
) -> (Core, Pair, Worker) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    // A new session could begin on the second account: its pack has a place, as in a real project.
    pack_git(&core, true);
    of_an_organisation(&pair.second, true);
    // An earlier start there got the plan's name from the client, and it serves this one no more.
    named_the_plan_before(&core, &pair.second, &worker.terminal);
    client_says(&pair.second, method);
    under_lock(&core, || {
        pair.first.reading(&core, 60, far_reset());
        pair.second.reading(&core, 20, far_reset());
    });
    before(&core, &pair, &worker);
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &share, &[], true);
    check_gates(&core, &pair.project);
    (core, pair, worker)
}

/// Which word about the plan came before the key.
#[derive(Clone, Copy, Debug)]
enum Before {
    /// Of the account that the agent waits for, for an earlier start.
    OwnAccount,
    /// Of both accounts after a move, for an earlier start.
    BothAccounts,
    /// For this very start, which then waited ten seconds behind its locks.
    ThisStart,
}

/// Event: the client named the plan, and then the person put in a key outside adehq. The agent's
/// start by the announced time was not due yet when the client said so, or waited long after it. No
/// such word lets it be made: nothing is started on the key, and the recovery ends with its reason.
/// Nothing here depends on how fast the machine is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_word_about_the_plan_outlives_a_key_for_a_start_by_the_time() {
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for &way in unasked_ways() {
        for before in [Before::OwnAccount, Before::BothAccounts, Before::ThisStart] {
            let (core, pair, worker, reset) = if matches!(before, Before::BothAccounts) {
                let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
                never_asked_by(&core, &pair.first, way);
                never_asked_by(&core, &pair.second, way);
                once_the_tries_are_over(&core, || {
                    works_again(&core);
                    named_the_plan_before(&core, &pair.second, &worker.terminal);
                    client_says(&pair.second, "api_key");
                })
                .await;
                (core, pair, worker, reset)
            } else {
                waiting_in_a_new_core(way).await
            };
            if matches!(before, Before::ThisStart) {
                client_says(&pair.first, "claude.ai>api_key");
                let later = &crate::supervisor::duty::LATER;
                later.lock().unwrap().push((pair.first.id.clone(), 10_000));
            } else {
                named_the_plan_before(&core, &pair.first, &worker.terminal);
                client_says(&pair.first, "api_key");
            }
            let since = now();
            past_reset(&core, reset, || {}).await;
            let started = judged(&core, &pair.first, Some("metered")).await;
            tells(&core, "after");
            let asked = [&pair.first, &pair.second].map(|one| asked_since(&one.home, since));
            let home = (started.as_ref())
                .and_then(|launch| launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")));
            let started = usize::from(started.is_some());
            eprintln!(
                "ran: a key after a word, {way:?}, {before:?}: {started} started in {home:?}, \
                 the clients were asked {asked:?}"
            );
            all.push((format!("{way:?} {before:?}"), started));
            expected.push((format!("{way:?} {before:?}"), 0));
        }
    }
    assert_eq!(all, expected);
}

/// Event: the three tries on the second account have failed, and something wakes the recovery before
/// the announced reset of the first one. The second account has room, and its stored sign-in still
/// names the plan, but its client says that a key pays, or gives no answer. That try rests on no
/// time, and it starts nothing either. By the plan that the client names it is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_woken_before_the_announced_reset_starts_no_key_that_only_the_client_knows() {
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for &way in unasked_ways() {
        for method in ["api_key", "silent", "claude.ai"] {
            let (core, pair, _worker, reset, _) = tries_spent_on_the_second_account().await;
            never_asked_by(&core, &pair.second, way);
            once_the_tries_are_over(&core, || {
                works_again(&core);
                client_says(&pair.second, method);
            })
            .await;
            under_lock(&core, || looks_again(&core));
            let mut started = wait("the question of this try, or its start", || {
                if let Ok(launch) = core.launches.try_recv() {
                    return Some(Some(launch));
                }
                (questions(&pair.second) > 0).then_some(None)
            })
            .await;
            if started.is_none() {
                two_looks(&core).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                started = core.launches.try_recv().ok();
            }
            assert!(now() < reset, "the reset has not come");
            let asked = questions(&pair.second);
            let home = (started.as_ref())
                .and_then(|launch| launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")));
            eprintln!(
                "ran: a try woken early, {way:?}, {method}: a start on {home:?}, asked {asked}"
            );
            all.push((format!("{way:?} {method}"), usize::from(started.is_some())));
            expected.push((
                format!("{way:?} {method}"),
                usize::from(method == "claude.ai"),
            ));
        }
    }
    assert_eq!(all, expected);
}

/// Event: an agent comes to the bound of its account, and the other one has been signed in with a
/// key outside adehq, or its client gives no answer. The agent is stopped and started nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_starts_no_key_that_only_the_client_knows() {
    let mut all = Vec::new();
    for method in ["api_key", "silent"] {
        let (core, pair, worker) = at_its_bound(method).await;
        stopped(&core, &worker.terminal).await;
        // The move is over with a start or with the notice that the agent is down. It tries the
        // session first and then a new one, so the first refusal is not its end.
        let started = wait("the end of the move", || {
            if core.launches.try_recv().is_ok() {
                return Some(1);
            }
            (!worker.work.told(&core).is_empty()).then_some(0)
        })
        .await;
        let asked = questions(&pair.second);
        eprintln!("ran: a move, the client says {method}: {started} started, asked {asked}");
        all.push((method, started));
        if started == 0 {
            // The recovery looks for an account as soon as the move is over.
            one_more_look(&core).await;
            two_looks(&core).await;
            none_started(&core, "after the move", method);
            assert!(asked > 0, "{method}");
        }
    }
    assert_eq!(all, [("api_key", 0), ("silent", 0)]);
}

/// Event: the client has named the plan for one start, and a second one becomes due a moment later,
/// when a key pays. The word is still new, and it was given for another start: neither a move nor a
/// handover goes by it. The client is asked for this start, and by the plan that it names now the
/// agent goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_given_for_another_start_moves_no_agent() {
    let mut all = Vec::new();
    let mut expected = Vec::new();
    let mut questions_put = Vec::new();
    // How often such a start asks for itself while it is judged.
    for (road, own) in [("move", 1), ("handover", 2)] {
        for method in ["api_key", "claude.ai"] {
            let says = format!("{}{method}", "claude.ai>".repeat(own));
            let (core, pair, worker) = at_its_bound_after(&says, |core, pair, worker| {
                if road == "handover" {
                    takes_the_session(core, pair, worker);
                }
                let anew = &crate::supervisor::duty::DUE_ANEW;
                anew.lock().unwrap().push(pair.second.id.clone());
            })
            .await;
            let started = wait("the end of the move, or its start", || {
                if core.launches.try_recv().is_ok() {
                    return Some(1);
                }
                (!worker.work.told(&core).is_empty()).then_some(0)
            })
            .await;
            let asked = questions(&pair.second);
            eprintln!(
                "ran: a word for another start, {road}, then {method}: {started} started, \
                 asked {asked}"
            );
            all.push((road, method, started));
            expected.push((road, method, usize::from(method == "claude.ai")));
            if started == 0 {
                one_more_look(&core).await;
                two_looks(&core).await;
                none_started(&core, "after a word for another start", method);
            }
            questions_put.push((road, method, asked, own));
        }
    }
    assert_eq!(all, expected);
    for (road, method, asked, own) in questions_put {
        assert!(asked > own, "{road}, {method}: asked {asked}");
    }
}

/// The same with the plan's own sign-in: the agent goes on there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_goes_by_the_plan_that_the_client_names_now() {
    let (core, pair, _worker) = at_its_bound("claude.ai").await;
    assert_home(&last_launch(&core), &pair.second);
    assert!(questions(&pair.second) > 0);
}

/// Event: an agent stopped with nowhere to go waits, and room comes on the other account, which is
/// never asked for its limits. Its client names a key, or gives no answer, and later the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_takes_another_account_only_by_the_plan_that_its_client_names() {
    for method in ["api_key", "silent"] {
        let (core, pair, worker, _) = stopped_with_nowhere_to_go(false).await;
        of_an_organisation(&pair.second, true);
        named_the_plan_before(&core, &pair.second, &worker.terminal);
        client_says(&pair.second, method);
        under_lock(&core, || {
            pair.second.reading(&core, 20, far_reset());
            looks_again(&core);
        });
        let started = wait("the question to the other account or a start there", || {
            if core.launches.try_recv().is_ok() {
                return Some(1);
            }
            (questions(&pair.second) > 0).then_some(0)
        })
        .await;
        eprintln!("ran: a recovery elsewhere, the client says {method}: {started} started");
        assert_eq!(started, 0, "{method}");
        one_more_look(&core).await;
        shows(&core, &pair, &worker, method).await;
        none_started(&core, "a recovery elsewhere, two looks", method);
        assert_eq!(generations(&core, &worker), 1, "{method}");
        let asked = questions(&pair.second);
        assert_eq!(asked, 1, "{method}: one answer serves both looks");

        client_says(&pair.second, "claude.ai");
        core.service().accounts.signed_in.age(2 * MINUTE);
        under_lock(&core, || looks_again(&core));
        assert_resume(&last_launch(&core), &pair.second, &worker.launch);
        assert_eq!(questions(&pair.second), 2, "{method}");
    }
}

/// Event: a key pays for both accounts, and only the clients know. Room is told while the recovery
/// still judges after the announced reset, so that its judgement is dropped and made again. The second
/// one is a try of its own: each client is asked for it, and nothing is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_judgement_made_again_asks_each_client_again() {
    for &way in unasked_ways() {
        let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
        never_asked_by(&core, &pair.first, way);
        never_asked_by(&core, &pair.second, way);
        once_the_tries_are_over(&core, || {
            works_again(&core);
            client_says(&pair.first, "api_key");
            client_says(&pair.second, "api_key");
        })
        .await;
        let role = worker.started["role"]["id"].as_str().unwrap();
        let gate = core.service().pty.park_attempt_of(role);
        reset_comes(&core, reset);
        assert!(gate.parks_within(BOUND), "waiting for the judgement");
        let asked = (questions(&pair.first), questions(&pair.second));
        assert_eq!(asked, (1, 1), "{way:?}: before it is dropped");
        under_lock(&core, || looks_again(&core));
        gate.open();
        let started = judged(&core, &pair.first, Some("metered")).await;
        let asked = (questions(&pair.first), questions(&pair.second));
        let count = usize::from(started.is_some());
        eprintln!("ran: a judgement made again, {way:?}: {count} started, asked {asked:?}");
        assert!(started.is_none(), "{way:?}");
        assert_eq!(asked, (2, 2), "{way:?}");
    }
}

/// Event: an agent goes on by the announced time soon after the client has named the plan for another
/// start in its folder. Its own start asks once more, and goes by that word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_asks_for_itself_after_the_word_for_another_one() {
    for &way in unasked_ways() {
        let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
        named_the_plan_before(&core, &pair.first, &worker.terminal);
        let before = admitted(&core).len();
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
        all_rest_on_the_time(&core, before);
        assert_eq!(questions(&pair.first), 1, "{way:?}");
    }
}

/// Event: the client has just named the plan, and within the minute a key is put in through adehq:
/// in a sign-in tab, or before a check of the sign-in. Or the account is edited, and only the client
/// knows of the key. The answer ends at once, and nobody starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_adehq_learns_of_an_account_ends_the_answer_at_once() {
    for &way in unasked_ways() {
        for event in ["tab", "check", "edit"] {
            let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
            named_the_plan_before(&core, &pair.first, &worker.terminal);
            client_says(&pair.first, "api_key");
            let id = pair.first.id.as_str();
            match event {
                "tab" => core.service().refresh_sign_in(id),
                "check" => drop(core.service().check_sign_in(id, None).unwrap()),
                _ => {
                    let label = json!({"account_id": id, "label": "Renamed"});
                    ok(&core.owner().await.req("account.update", label).await);
                }
            }
            past_reset(&core, reset, || {}).await;
            let started = judged(&core, &pair.first, Some("metered")).await;
            let count = usize::from(started.is_some());
            let asked = questions(&pair.first);
            eprintln!("ran: a key after {event}, {way:?}: {count} started, asked {asked}");
            assert!(started.is_none(), "{way:?} {event}: started on a key");
        }
    }
}
