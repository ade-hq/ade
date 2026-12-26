//! An agent that adehq stopped at a full account, once its reset has passed (docs/contracts/tasks.md
//! 2.4).
use super::*;

/// The looks at ended agents had stopped, since there was none. This stop begins them again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_adehq_stopped_at_a_full_account_is_told_after_its_reset() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    nowhere_to_go(&core, &pair, false, None);
    // The account can charge past its plan, so the full window still stops the agent.
    under_lock(&core, || {
        let paid = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";
        assert_eq!(core.db().execute(paid, [&pair.first.id]).unwrap(), 1);
    });
    two_looks(&core).await;
    pair.first.reading(&core, 100, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    let work = &worker.work;
    wait("the limit on the work", || {
        (work.ended(&core)["reason"] == "at_limit").then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_eq!(work.told(&core).len(), 1, "the reset is to come");

    let reset = timestamp(now() - 11 * MINUTE);
    under_lock(&core, || {
        let moved = "UPDATE task_assignments
             SET worker_ended = json_set(worker_ended, '$.until', ?2)
             WHERE task_id = ?1 AND purpose = 'work'";
        let moved = core.db().execute(moved, params![work.task, reset]);
        assert_eq!(moved.unwrap(), 1);
    });
    wait("the second notice", || {
        (work.told(&core).len() == 2).then_some(())
    })
    .await;
    two_looks(&core).await;
    let told = work.told(&core);
    assert_eq!(told.len(), 2, "{told:?}");
    let what = "Its limit was due to reset, but it did not go on: its process is not running.";
    assert!(told[1].1.contains(what), "{}", told[1].1);
    assert_eq!(work.ended(&core)["wait_over"], true);
}

/// The same scene on an account that cannot charge: the agent is not stopped, and the reset passes
/// with nothing to tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_left_at_work_at_a_full_account_is_told_nothing_after_its_reset() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    nowhere_to_go(&core, &pair, false, None);
    let reset = now() + 5_000;
    pair.first.reading(&core, 100, reset);
    works_on(&core, &pair, &worker.terminal, &worker.work).await;
    let left = u64::try_from(reset - now()).unwrap_or(0);
    tokio::time::sleep(Duration::from_millis(left)).await;
    works_on(&core, &pair, &worker.terminal, &worker.work).await;
}
