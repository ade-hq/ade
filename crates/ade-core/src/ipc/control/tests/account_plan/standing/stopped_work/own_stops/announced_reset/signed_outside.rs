//! The same key, known to the client alone, on another account of the plan: an agent that adehq
//! moves there by itself, at its bound or when room comes, goes only by the client's answer.
use super::*;
use crate::ipc::control::tests::account_plan::standing::signed_outside::none_started;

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
            two_looks(&core).await;
            none_started(&core, "after the move", method);
            assert!(asked > 0, "{method}");
        }
    }
    assert_eq!(all, [("api_key", 0), ("silent", 0)]);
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
