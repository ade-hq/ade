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
    crate::supervisor::duty::tick(&core.service());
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
