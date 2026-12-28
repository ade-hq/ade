use super::*;

const HALF_HOUR: i64 = 30 * MINUTE;

async fn limited_worker(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id":key, "prompt":"Continue the assignment"}),
    )
    .await;
    wait("the worker's submitted turn", || {
        (role.state(core) == "running").then_some(())
    })
    .await;
    role.reports(
        "StopFailure",
        json!({"prompt_id":key, "error":"rate_limit"}),
    )
    .await;
    wait("the verified worker's undated stop", || {
        let state = adapter(core, &role.terminal)?;
        (state["binding"]["state"] == "at_limit"
            && state["binding"]["limit"]["resets_at"].is_null())
        .then_some(())
    })
    .await;
    role
}

fn stops_for_account(core: &Core, account: &Account) -> Vec<i64> {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    store
        .undated_limit_waits()
        .unwrap()
        .into_iter()
        .filter_map(|wait| (wait.account == account.id).then_some(wait.since))
        .collect()
}

async fn look(core: &Core, at: i64) {
    let service = core.service();
    service.pty.test_look_at_undated_limits(&service, at);
    let looked = now();
    wait("the fixture reader's minimum interval", || {
        (now() > looked + 1).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_before_the_first_undated_handoff_clears_its_wait() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.says(100, now() + 60 * MINUTE);
    vendor.undated.store(true, Ordering::SeqCst);
    let worker = limited_worker(&core, &mut owner, &pair, "worker").await;
    let stops = stops_for_account(&core, &pair.first);
    assert_eq!(stops.len(), 1, "the worker first stood at an undated limit");
    let service = core.service();
    service.notifications.test_capture(&service);

    let stopped = owner
        .mutation(
            "agent.stop",
            json!({"role_id":worker.id, "expect_generation":worker.terminal["generation"], "grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    let before = vendor.asked_of(&pair.first);
    look(&core, stops[0] + HALF_HOUR).await;
    assert_no_launch(&core);

    let result = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    let tab = ok(&result)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == worker.terminal["id"])
        .unwrap();
    assert_eq!(
        (
            stops_for_account(&core, &pair.first),
            tab["waits"]["reason"].as_str(),
            vendor.asked_of(&pair.first) - before,
            service.notifications.test_shown().len()
        ),
        (Vec::new(), None, 0, 0),
        "Stop must remove the undated wait before its first quota question and notice"
    );
}
