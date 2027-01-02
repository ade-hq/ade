use super::*;

const HALF_HOUR: i64 = 30 * MINUTE;

async fn limited_worker(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let mut role = worker(core, owner, pair, key).await;
    comes_to_the_limit(core, &mut role, key).await;
    role
}

/// Two agents of the account that have started before one of them came to the limit.
async fn two_limited_workers(core: &Core, owner: &mut Client, pair: &Pair) -> (Role, Role) {
    let mut first = worker(core, owner, pair, "first-worker").await;
    let mut other = worker(core, owner, pair, "other-worker").await;
    comes_to_the_limit(core, &mut first, "first-worker").await;
    comes_to_the_limit(core, &mut other, "other-worker").await;
    (first, other)
}

async fn worker(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

async fn comes_to_the_limit(core: &Core, role: &mut Role, key: &str) {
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

async fn handoff_scene() -> (Core, Arc<Vendor>, Client, Pair) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, owner, pair) = with_pair(core).await;
    vendor.says(100, now() + 60 * MINUTE);
    vendor.undated.store(true, Ordering::SeqCst);
    let service = core.service();
    service.notifications.test_capture(&service);
    (core, vendor, owner, pair)
}

async fn stop_worker(owner: &mut Client, worker: &Role) {
    let stopped = owner
        .mutation(
            "agent.stop",
            json!({"role_id":worker.id, "expect_generation":worker.terminal["generation"], "grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
}

/// The answer of the fixture names no time, so adehq knows no numbers from it: the person resumes
/// and says yes to the question about the unknown limit.
async fn resume_at_the_unknown_limit(owner: &mut Client, pair: &Pair, worker: &Role) -> Value {
    let mut args = json!({"role_id":worker.id, "expect_generation":worker.terminal["generation"],
        "grace_ms":0, "session":"resume"});
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    assert_eq!(details["account_id"], pair.first.id, "{refused}");
    assert_eq!(details["reason"], "vendor_limit_unknown", "{refused}");
    let offer = &details["confirm_unknown_limit"];
    assert!(offer["offer_id"].is_string(), "{refused}");
    args["confirm_unknown_limit"] =
        json!({"offer_id":offer["offer_id"], "confirm_extra_charge":offer["may_charge_extra"]});
    args["expect_account_id"] = details["account_id"].clone();
    owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
}

async fn worker_wait(owner: &mut Client, pair: &Pair, worker: &Role) -> Value {
    let result = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    ok(&result)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == worker.terminal["id"])
        .unwrap()["waits"]
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_after_an_undated_handoff_removes_the_wait_immediately() {
    let (core, _vendor, mut owner, pair) = handoff_scene().await;
    // A periodic gate check can finish its own quota read after the role exits.
    let origin = format!("{} road=pty/standing/without_reset.rs:", pair.first.id);
    let asked_by_undated_look = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| {
                event.stage == Stage::Core("test.usage_origin") && event.tag.starts_with(&origin)
            })
            .count()
    };
    let worker = limited_worker(&core, &mut owner, &pair, "worker").await;
    let since = stops_for_account(&core, &pair.first)[0];
    look(&core, since + HALF_HOUR).await;
    assert_eq!(
        worker_wait(&mut owner, &pair, &worker).await["reason"],
        "limit"
    );
    let before = asked_by_undated_look();
    let service = core.service();
    assert_eq!(service.notifications.test_shown().len(), 1);

    stop_worker(&mut owner, &worker).await;
    assert!(
        worker_wait(&mut owner, &pair, &worker).await.is_null(),
        "Stop must take away an already visible undated wait"
    );
    assert!(stops_for_account(&core, &pair.first).is_empty());
    look(&core, since + 2 * HALF_HOUR).await;
    assert_eq!(
        asked_by_undated_look(),
        before,
        "the post-Stop undated look must send zero quota requests"
    );
    assert_eq!(service.notifications.test_shown().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff() {
    let (core, vendor, mut owner, pair) = handoff_scene().await;
    let (first, other) = two_limited_workers(&core, &mut owner, &pair).await;
    let stops = stops_for_account(&core, &pair.first);
    assert_eq!(stops.len(), 2);
    let since = stops[1];
    stop_worker(&mut owner, &first).await;

    let before = vendor.asked_of(&pair.first);
    look(&core, since + HALF_HOUR).await;
    assert_eq!(
        stops_for_account(&core, &pair.first),
        [since],
        "the stopped worker must not be counted alongside the waiting worker"
    );
    if has_a_probe() {
        assert_eq!(vendor.asked_of(&pair.first) - before, 1);
    }
    assert!(worker_wait(&mut owner, &pair, &first).await.is_null());
    assert_eq!(
        worker_wait(&mut owner, &pair, &other).await["reason"],
        "limit"
    );
    let notices = core.service().notifications.test_desktop_notices();
    assert_eq!(notices.len(), 1);
    let address =
        crate::remote::terminal_address(other.terminal["id"].as_str().unwrap(), &pair.project);
    assert_eq!(notices[0].address.as_deref(), Some(address.as_str()));
    assert!(notices[0].title.contains("other-worker"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff() {
    if !require_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, vendor, mut owner, pair) = handoff_scene().await;
    let mut worker = limited_worker(&core, &mut owner, &pair, "worker").await;
    let original = stops_for_account(&core, &pair.first)[0];
    look(&core, original + HALF_HOUR).await;
    let service = core.service();
    assert_eq!(service.notifications.test_shown().len(), 1);
    stop_worker(&mut owner, &worker).await;
    let pressed = now();
    let resumed = resume_at_the_unknown_limit(&mut owner, &pair, &worker).await;
    worker.terminal = ok(&resumed)["terminal"].clone();
    assert_eq!(worker.terminal["generation"], 2);
    let launch = last_launch(&core);
    assert_eq!(launch.session, worker.launch.session);
    let _peer = verified_claude(&core, &worker.terminal, &launch, true).await;
    let pending = stops_for_account(&core, &pair.first);
    assert_eq!(pending.len(), 1);
    let since = pending[0];
    assert!(
        since >= pressed && since > original,
        "resuming at the same undated limit starts a fresh wait"
    );
    let asked_after_press = vendor.asked_of(&pair.first);
    look(&core, since + HALF_HOUR - 1).await;
    assert!(worker_wait(&mut owner, &pair, &worker).await.is_null());
    assert_eq!(vendor.asked_of(&pair.first), asked_after_press);
    assert_eq!(service.notifications.test_shown().len(), 1);
    look(&core, since + HALF_HOUR).await;
    assert_eq!(
        worker_wait(&mut owner, &pair, &worker).await["reason"],
        "limit"
    );
    assert_eq!(vendor.asked_of(&pair.first), asked_after_press + 1);
    assert_eq!(service.notifications.test_shown().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_resumed_beside_a_waiting_one_is_told_that_adehq_keeps_checking() {
    if !require_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    for language in ["en", "ru"] {
        let (core, vendor, mut owner, pair) = handoff_scene().await;
        let service = core.service();
        let state = &service.platform.paths.dirs().state;
        fs::write(
            state.join("ui-settings.json"),
            json!({"language":language}).to_string(),
        )
        .unwrap();
        let (mut worker, _other) = two_limited_workers(&core, &mut owner, &pair).await;
        let handoff = stops_for_account(&core, &pair.first)[0] + HALF_HOUR;
        // The account's own look, which is before the half hour of the worker resumed below.
        look(&core, handoff).await;
        assert_eq!(service.notifications.test_shown().len(), 1);

        stop_worker(&mut owner, &worker).await;
        let pressed = now();
        let resumed = resume_at_the_unknown_limit(&mut owner, &pair, &worker).await;
        worker.terminal = ok(&resumed)["terminal"].clone();
        let launch = last_launch(&core);
        let _peer = verified_claude(&core, &worker.terminal, &launch, true).await;
        let waits = stops_for_account(&core, &pair.first);
        assert_eq!(waits.len(), 2, "both workers wait again");
        let since = waits[1];
        assert!(since >= pressed, "the resumed worker starts a fresh wait");
        assert!(
            handoff < since + HALF_HOUR && since + HALF_HOUR < handoff + HALF_HOUR,
            "the worker's half hour ends between two looks of the account"
        );

        let asked = vendor.asked_of(&pair.first);
        look(&core, since + HALF_HOUR - 1).await;
        assert_eq!(service.notifications.test_shown().len(), 1);
        look(&core, since + HALF_HOUR).await;
        let notices = service.notifications.test_desktop_notices();
        assert_eq!(notices.len(), 2, "one new notice: {notices:?}");
        assert_eq!(
            vendor.asked_of(&pair.first),
            asked,
            "the notice brings no question of its own"
        );
        let tab = worker.terminal["id"].as_str().unwrap();
        let address = crate::remote::terminal_address(tab, &pair.project);
        assert_eq!(notices[1].address.as_deref(), Some(address.as_str()));
        assert!(notices[1].title.contains("first-worker"), "{notices:?}");

        // The account's next question comes at its own time and tells nobody again.
        look(&core, handoff + HALF_HOUR).await;
        assert_eq!(vendor.asked_of(&pair.first), asked + 1);
        assert_eq!(service.notifications.test_shown().len(), 2);

        let said = |keeps_checking| {
            service.notifications.recovery_waiting_for_reset(
                &service,
                AccountClient::ClaudeCode,
                keeps_checking,
                1,
                None,
                (tab, &pair.project),
            );
            service.notifications.test_shown().pop().unwrap()
        };
        let (checks, does_not_check) = (said(true), said(false));
        assert_ne!(checks, does_not_check);
        assert_eq!(
            notices[1].text, checks,
            "{language}: adehq keeps checking this account and must say so"
        );
    }
}
