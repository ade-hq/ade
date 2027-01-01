use super::*;
use crate::supervisor::duty::ResetProof;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_after_the_named_reset_sends_the_stopped_agent_on() {
    let settings = ade_platform::host_os() != ade_platform::HostOs::Windows;
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
    reset_comes_with(&core, reset, |at| {
        wait_blocking("the named reset has passed", || now() > at);
        let read_at = now();
        tell_room(&core, &pair.first, &worker, read_at, at + 5 * 60 * MINUTE);
        assert!(
            proved_by_status_line(&core, &pair.first, &worker, at),
            "the status line after the named reset must prove room"
        );
    });
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// Control for the scene these cases stand on: the recovery opens its episode in a pass of its
/// own, after the stop. With that pass held from before the stop, everything the scene waits for
/// still comes (the stop, the notice, two looks, the record of the ended work), and no episode is
/// open where the cases read it next. Once the pass runs, the episode is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_scene_is_through_its_waits_before_the_recovery_opens_the_episode() {
    let settings = ade_platform::host_os() != ade_platform::HostOs::Windows;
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
    // No pass of the recovery runs from here on, as on a machine that is late with one.
    let service = core.service();
    let mut turn = None;
    wait_blocking("the recovery writer", || {
        turn = service.recovery.try_writer();
        turn.is_some()
    });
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

    let role = worker.started["role"]["id"].as_str().unwrap();
    let open = || {
        let handle = service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        store.open_episode(role).unwrap().is_some()
    };
    assert!(
        !open(),
        "an episode was open although no pass of the recovery ran since the stop"
    );
    drop(turn);
    wait(
        "the episode that the recovery opens once its pass runs",
        || open().then_some(()),
    )
    .await;
}

fn tell_room(core: &Core, account: &Account, worker: &Worker, read_at: i64, reset: i64) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let terminal = worker.terminal["id"].as_str().unwrap();
    let generation = worker.terminal["generation"].as_u64().unwrap();
    let status = json!({"rate_limits":{"five_hour":{
        "used_percentage":20, "resets_at":reset / 1_000
    }}});
    let told = service
        .record_claude_limits(
            &mut store,
            terminal,
            generation,
            status.as_object().unwrap(),
            read_at,
        )
        .unwrap();
    assert_eq!(told.as_deref(), Some(account.id.as_str()));
    println!("ADE996 status_line read_at={read_at} reset={reset}");
}

fn proved_by_status_line(core: &Core, account: &Account, worker: &Worker, reset: i64) -> bool {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let store = handle.lock().unwrap();
    let row = store.account(&account.id).unwrap().unwrap();
    assert!(crate::supervisor::duty::cannot_be_asked(&row));
    let role = worker.started["role"]["id"].as_str().unwrap();
    let episode = store.open_episode(role).unwrap().unwrap();
    let proof =
        crate::supervisor::duty::reset_proof(&service, &store, &episode, &account.id, reset)
            .unwrap();
    let reason = match &proof {
        ResetProof::Reading(_) => "reading",
        ResetProof::Time { .. } => "time",
        ResetProof::Spent => "spent",
        ResetProof::Not => "none",
    };
    println!("ADE996 status_line proof={reason} reset={reset}");
    matches!(proof, ResetProof::Reading(_))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_below_the_project_share_restarts_the_worker() {
    let settings = ade_platform::host_os() != ade_platform::HostOs::Windows;
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
    let read_at = now();
    assert!(read_at < reset);
    tell_room(
        &core,
        &pair.first,
        &worker,
        read_at,
        reset + 5 * 60 * MINUTE,
    );
    assert!(
        !proved_by_status_line(&core, &pair.first, &worker, reset),
        "the status line before the named reset must not prove room"
    );
    crate::supervisor::duty::tick(&core.service());
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &worker.launch);
    println!(
        "ADE996 project share resumed account={} session={}",
        pair.first.id, resumed.session
    );
}
