use super::*;
use crate::supervisor::duty::{ResetProof, awaited_reset, cannot_be_asked, reset_proof};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_before_reset() {
    observe(false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_before_reset_without_forcing_due() {
    observe(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn used_up_before_reset() {
    observe(true, true).await;
}

async fn observe(full: bool, force_due: bool) {
    let settings = ade_platform::host_os() != ade_platform::HostOs::Windows;
    let (core, pair, worker, reset) = if full {
        stopped_at_vendor_limit(settings).await
    } else {
        stopped_with_nowhere_to_go(settings).await
    };
    let case = if full {
        "used-up"
    } else if force_due {
        "share-forced"
    } else {
        "share-natural"
    };
    let service = core.service();
    let role = worker.started["role"]["id"].as_str().unwrap();
    let terminal = worker.terminal["id"].as_str().unwrap();
    let generation = worker.terminal["generation"].as_u64().unwrap();
    let store = service.store_handle().unwrap();
    {
        let mut guard = store.lock().unwrap();
        let row = guard.account(&pair.first.id).unwrap().unwrap();
        assert!(cannot_be_asked(&row));
        let episode = guard.open_episode(role).unwrap().unwrap();
        let before = awaited_reset(&service, &guard, &episode, &row).unwrap();
        let binding = guard
            .claude_generation(terminal, generation)
            .unwrap()
            .unwrap();
        println!(
            "ADE996 observe case={case} role={role} terminal={terminal} first={} second={} settings={settings} unaskable=true wait={:?} due={:?} checked={:?} awaiting={before:?} gate_stop={:?}",
            pair.first.id,
            pair.second.id,
            episode.wait_reason,
            episode.due_at,
            episode.checked_at,
            binding
                .binding
                .gate_stop
                .as_ref()
                .map(|stop| (&stop.gate, &stop.resets_at))
        );
        assert_eq!(before, Some(reset));
        let read_at = now();
        assert!(read_at < reset);
        let status = json!({"rate_limits":{"five_hour":{
            "used_percentage":20, "resets_at":(reset + 5 * 60 * MINUTE) / 1_000
        }}});
        let told = service
            .record_claude_limits(
                &mut guard,
                terminal,
                generation,
                status.as_object().unwrap(),
                read_at,
            )
            .unwrap();
        assert_eq!(told.as_deref(), Some(pair.first.id.as_str()));
        let updated = guard.account(&pair.first.id).unwrap().unwrap();
        let proof = reset_proof(&service, &guard, &episode, &pair.first.id, reset).unwrap();
        println!(
            "ADE996 status case={case} read_at={read_at} reset={reset} changed_at={} proof={} reading={:?}",
            updated.changed_at(),
            match proof {
                ResetProof::Reading(_) => "reading",
                ResetProof::Time { .. } => "time",
                ResetProof::Spent => "spent",
                ResetProof::Not => "none",
            },
            updated.account.limits
        );
        assert!(matches!(proof, ResetProof::Not));
    }
    if force_due {
        under_lock(&core, || looks_again(&core));
    }
    crate::supervisor::duty::tick(&service);
    two_looks(&core).await;
    if let Ok(launch) = core.launches.try_recv() {
        let guard = store.lock().unwrap();
        let binding = guard.claude_account(terminal, generation + 1).unwrap();
        let chosen = binding.as_ref().map(|bound| bound.account_id.as_str());
        println!(
            "ADE996 outcome case={case} launched=true role={role} first={} second={} chosen={chosen:?} same_session={}",
            pair.first.id,
            pair.second.id,
            launch.session == worker.launch.session
        );
        assert!(
            !full,
            "ADE996 MONEY: the used-up account launched before the named reset"
        );
    } else {
        let guard = store.lock().unwrap();
        let episode = guard.open_episode(role).unwrap();
        println!(
            "ADE996 outcome case={case} launched=false role={role} state={:?}",
            episode
                .as_ref()
                .map(|entry| (&entry.wait_reason, entry.due_at, entry.attempts))
        );
    }
}

async fn stopped_at_vendor_limit(settings: bool) -> (Core, Pair, Worker, i64) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.first, settings);
    let reset = far_reset();
    under_lock(&core, || {
        pair.first.reading(&core, 100, reset);
        pair.second.reading(&core, 100, now() + 300 * MINUTE);
    });
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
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
    (core, pair, worker, reset)
}
