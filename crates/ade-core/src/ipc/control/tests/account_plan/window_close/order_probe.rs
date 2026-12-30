use super::*;

fn snapshot(core: &Core, id: &str, moves: bool, at: &str) {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let events = core
        .trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event.stage {
            Stage::Core(stage) if stage.starts_with("notifications.") => Some(stage),
            _ => None,
        })
        .collect::<Vec<_>>();
    eprintln!("ORDER auto={moves} at={at} notices={events:?}");
    let row = store.terminal(id).unwrap().unwrap();
    let gate: Option<String> = core
        .db()
        .query_row(
            "SELECT group_concat(state) FROM gate_continuations WHERE terminal_id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    let saved = store.restore_list().unwrap().map(|list| list.roles.len());
    let source = store.generation(id, 1).unwrap().unwrap();
    eprintln!(
        "ORDER auto={moves} at={at} terminal={:?} generation={} ended={:?} reason={:?} restore={saved:?} continuation={gate:?} episodes={:?}",
        row.state,
        row.generation,
        source.ended_at,
        source.end_reason,
        store.open_episodes().unwrap()
    );
}
async fn limited(core: &Core, worker: &mut Worker, reset: Option<i64>) {
    let terminal = &worker.terminal;
    let session = &worker.launch.session;
    for (event, mut payload) in [
        ("UserPromptSubmit", json!({"prompt":"Work"})),
        ("StopFailure", json!({"error":"rate_limit"})),
    ] {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(session);
        hook(&mut worker.peer, terminal, event, payload).await;
    }
    wait("the worker's own limit", || {
        let binding = adapter(core, terminal)?["binding"].clone();
        (binding["state"] == "at_limit" && binding["limit"]["resets_at"].is_null()).then_some(())
    })
    .await;
    if let Some(reset) = reset {
        let payload = json!({"session_id":session, "rate_limits":{"five_hour":{
            "used_percentage":100, "resets_at":reset / 1000
        }}});
        worker
            .peer
            .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
                "terminal_id":terminal["id"], "generation":terminal["generation"],
                "source":"claude_statusline", "event":null, "payload":payload,
                "truncated":false, "payload_bytes":payload.to_string().len()
            }}))
            .await;
        wait("the worker's named reset", || {
            let binding = adapter(core, terminal)?["binding"].clone();
            (binding["limit"]["resets_at"] == timestamp(reset)).then_some(())
        })
        .await;
    }
    idle(core, &mut worker.peer, terminal, &worker.launch).await;
}

async fn observe(moves: bool, completed: bool) {
    eprintln!("ORDER BEGIN auto={moves} completed={completed}");
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    core.service().pty.test_park_periodic_gate_checks();
    let (mut core, vendor, mut owner, pair) = standing::with_pair(core).await;
    if moves {
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None)],
            &[],
            true,
        );
    }
    let mut worker = works(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    let id = worker.terminal["id"].as_str().unwrap().to_owned();
    let reset = (now() / 1000 + 3600) * 1000;
    limited(&core, &mut worker, Some(reset)).await;
    let stopping = crate::pty::tests_hook::park_at("after gate reserves end", &id);
    let check = crate::pty::tests_hook::park_at("before account gate reads", &pair.first.id);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":pair.first.id,"overage":"possible"}),
        )
        .await);
    assert!(
        check.parks_within(BOUND),
        "account.update did not schedule an account check"
    );
    pair.first.reading(&core, 100, reset);
    check.open();
    assert!(stopping.parks_within(BOUND), "gate never chose to stop");
    snapshot(&core, &id, moves, "reserved");
    let done = crate::pty::tests_hook::park_at("account check returned", &pair.first.id);
    let mut before = None;
    if completed {
        stopping.open();
        assert!(
            done.parks_within(BOUND),
            "ordinary gate check never returned"
        );
        done.open();
        snapshot(&core, &id, moves, "before-close");
        if let Ok(launch) = core.launches.try_recv() {
            eprintln!("ORDER auto={moves} launch before close");
            before =
                Some(verified_claude(&core, &json!({"id":id,"generation":2}), &launch, true).await);
        }
    }
    let closing = tokio::spawn(async move {
        let result = close(&mut owner).await;
        eprintln!("ORDER auto={moves} reply={result}");
        (owner, result)
    });
    wait("restore list", || {
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .restore_list()
            .unwrap()
    })
    .await;
    snapshot(&core, &id, moves, "capture");
    if !completed {
        stopping.open();
        assert!(
            done.parks_within(BOUND),
            "overlapping gate check never returned"
        );
        done.open();
    }
    let (owner, closed) = closing.await.unwrap();
    eprintln!("ORDER auto={moves} close={}", ok(&closed));
    wait("gate stop recorded", || {
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .generation(&id, 1)
            .unwrap()
            .unwrap()
            .ended_at
    })
    .await;
    snapshot(&core, &id, moves, "closed");
    *vendor.unanswered.lock().unwrap() = Some(pair.first.home.clone());
    core.restart_with(|service| service.pty.test_park_periodic_gate_checks());
    drop(owner);
    let mut owner = core.owner().await;
    let mut successor = None;
    let next = if before.is_some() { 3 } else { 2 };
    for at in ["ready", "pass1", "pass2"] {
        if at != "ready" {
            let service = core.service();
            let before = service.recovery.passes_begun();
            tokio::task::spawn_blocking(move || {
                service.test_tick_gate_restarts();
                crate::supervisor::duty::tick(&service);
            })
            .await
            .unwrap();
            eprintln!(
                "ORDER auto={moves} at={at} passes_before={before} passes_after={}",
                core.service().recovery.passes_begun()
            );
        }
        if let Ok(launch) = core.launches.try_recv() {
            eprintln!("ORDER auto={moves} launch at={at}");
            assert!(successor.is_none(), "second launch");
            successor = Some(
                verified_claude(&core, &json!({"id":id,"generation":next}), &launch, true).await,
            );
        }
        snapshot(&core, &id, moves, at);
        let tabs = owner.req("terminal.list", json!({})).await;
        let tab = ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == id)
            .unwrap();
        eprintln!(
            "ORDER auto={moves} at={at} summary={} tab={tab}",
            summary(&mut owner).await
        );
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_moves() {
    observe(false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_moves() {
    observe(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_no_moves() {
    observe(false, true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_automatic_moves() {
    observe(true, true).await;
}
