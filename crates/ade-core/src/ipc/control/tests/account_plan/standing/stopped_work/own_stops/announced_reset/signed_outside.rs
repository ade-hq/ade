//! The same key, known to the client alone, on another account of the plan: an agent that adehq
//! moves there by itself, at its bound or when room comes, goes only by the client's answer.
use super::*;

/// A worker that comes to the project's share of the first account. The second has room, is never
/// asked for its limits, and its client says `method` from the time that the plan has it.
async fn at_its_bound(method: &str) -> (Core, Pair, Worker) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.second, true);
    client_says(&pair.second, method);
    under_lock(&core, || {
        pair.first.reading(&core, 60, far_reset());
        pair.second.reading(&core, 20, far_reset());
    });
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &share, &[], true);
    check_gates(&core, &pair.project);
    (core, pair, worker)
}

/// Event: an agent comes to the bound of its account, and the other one has been signed in with a
/// key outside adehq, or its client gives no answer. The agent is stopped and started nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_starts_no_key_that_only_the_client_knows() {
    for method in ["api_key", "silent"] {
        let (core, pair, worker) = at_its_bound(method).await;
        stopped(&core, &worker.terminal).await;
        two_looks(&core).await;
        let asked = questions(&pair.second);
        eprintln!("ran: a move to {method}, asked {asked}");
        assert!(core.launches.try_recv().is_err(), "{method}");
        assert!(asked > 0, "{method}");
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
        client_says(&pair.second, method);
        under_lock(&core, || {
            pair.second.reading(&core, 20, far_reset());
            looks_again(&core);
        });
        wait("the question to the other account", || {
            (questions(&pair.second) > 0).then_some(())
        })
        .await;
        one_more_look(&core).await;
        shows(&core, &pair, &worker, method).await;
        assert!(core.launches.try_recv().is_err(), "{method}");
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
