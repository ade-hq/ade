use super::*;
use crate::{agents::waits::UNDATED_LIMIT_WAIT, wire::agents::MAX_REPORT_BYTES};

const NOTICE: &str = "notifications.recovery_waiting_for_reset";
const IMMEDIATE_NOTICE: &str = "notifications.owner_limit";
const PROMPT: &str = "work-after-the-stop";

#[derive(Clone, Copy, Debug)]
enum StopReport {
    Named,
    NoId,
    Truncated,
}

fn limited_since(core: &Core, role: &Role) -> i64 {
    let state = adapter(core, &role.terminal).unwrap();
    assert_eq!(state["binding"]["state"], "at_limit");
    parse_limit_timestamp(state["binding"]["state_since"].as_str().unwrap()).unwrap()
}

async fn finishes(core: &Core, role: &mut Role, stop: StopReport) {
    reports_turn_end(core, role, stop).await;
    idle(core, &mut role.peer, &role.terminal, &role.launch).await;
}

async fn reports_turn_end(core: &Core, role: &mut Role, stop: StopReport) {
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": PROMPT, "prompt": "Check the build"}),
    )
    .await;
    wait("Claude begins the next turn", || {
        (role.state(core) == "running").then_some(())
    })
    .await;
    let began = now();
    match stop {
        StopReport::Named => role.reports("Stop", json!({"prompt_id": PROMPT})).await,
        StopReport::NoId => role.reports("Stop", json!({})).await,
        // This is the notification that the hook forwarder sends for an oversized Stop.
        StopReport::Truncated => {
            role.peer
                .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
                    "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
                    "source": "claude_hook", "event": "Stop", "payload": {},
                    "truncated": true, "payload_bytes": MAX_REPORT_BYTES + 1,
                }}))
                .await;
        }
    }
    let terminal = role.terminal["id"].as_str().unwrap();
    let shared = core.service().store_handle().unwrap();
    wait("Claude records the end of the turn", || {
        let store = shared.lock().unwrap();
        let state = store.claude_generation(terminal, 1).unwrap()?;
        (state.last_stop? >= began).then_some(())
    })
    .await;
    if !matches!(stop, StopReport::Truncated) {
        assert_eq!(role.state(core), "waiting_input");
    }
}

async fn waits(owner: &mut Client, project: &str, role: &Role) -> Value {
    let list = owner
        .req("terminal.list", json!({"project_id": project}))
        .await;
    ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == role.terminal["id"])
        .unwrap()["waits"]
        .clone()
}

fn quiet_core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_stop_id_keeps_the_idle_agents_wait_notice_and_quota_schedule() {
    idle_at_an_undated_limit(StopReport::NoId).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_stop_keeps_the_idle_agents_wait_notice_and_quota_schedule() {
    idle_at_an_undated_limit(StopReport::Truncated).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_with_a_missing_stop_id_gets_an_immediate_undated_row_and_one_notice() {
    let (core, _vendor, mut owner, pair) = with_pair(quiet_core()).await;
    let (started, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let mut role = Role::reaches_its_limit(&core, &started, launch).await;
    let since = limited_since(&core, &role);
    let service = core.service();
    service.notifications.test_capture(&service);
    finishes(&core, &mut role, StopReport::NoId).await;
    let terminal = role.terminal["id"].as_str().unwrap();
    service.pty.test_look_for_wait(&service, terminal, now());
    let row = waits(&mut owner, &pair.project, &role).await;
    assert!(
        row["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(UNDATED_LIMIT_WAIT)),
        "a PM with a missing Stop ID must have the undated row at once: {row}"
    );
    assert_eq!(row["since"], timestamp(since));
    wait("the PM's immediate notice", || {
        (traced(&core, IMMEDIATE_NOTICE) == 1).then_some(())
    })
    .await;
    assert_eq!(traced(&core, NOTICE), 0);
    service
        .pty
        .test_look_at_undated_limits(&service, since + 30 * MINUTE);
    assert_eq!(traced(&core, IMMEDIATE_NOTICE), 1);
    assert_eq!(traced(&core, NOTICE), 0);
}

async fn idle_at_an_undated_limit(stop: StopReport) {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, vendor, mut owner, pair) = with_pair(quiet_core()).await;
    core.service().pty.test_queue_turn_gates();
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let since = limited_since(&core, &role);
    finishes(&core, &mut role, stop).await;
    assert!(adapter(&core, &role.terminal).unwrap()["binding"]["limit"].is_object());

    let half_hour = 30 * MINUTE;
    let due = since + half_hour;
    let service = core.service();
    service.notifications.test_capture(&service);
    let before = vendor.asked_of(&pair.first);
    service.pty.test_look_at_undated_limits(&service, due - 1);
    assert_eq!(vendor.asked_of(&pair.first), before);
    assert_eq!(traced(&core, NOTICE), 0);

    service.pty.test_look_at_undated_limits(&service, due);
    let row = waits(&mut owner, &pair.project, &role).await;
    assert!(
        row["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(UNDATED_LIMIT_WAIT)),
        "an idle Claude whose Stop lost its ID needs an undated row ({stop:?}): {row}"
    );
    assert_eq!(row["since"], timestamp(since));
    assert_eq!(traced(&core, NOTICE), 1);
    assert_eq!(vendor.asked_of(&pair.first), before + 1);

    service
        .pty
        .test_look_at_undated_limits(&service, due + half_hour - 1);
    assert_eq!(vendor.asked_of(&pair.first), before + 1);
    service
        .pty
        .test_look_at_undated_limits(&service, due + half_hour);
    assert_eq!(vendor.asked_of(&pair.first), before + 2);
    assert_eq!(traced(&core, NOTICE), 1);
    untyped(&role);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_room_asked_after_a_stop_with_a_missing_id_releases_its_letter() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, _vendor, mut owner, pair) = with_pair(quiet_core()).await;
    core.service().pty.test_queue_turn_gates();
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let since = limited_since(&core, &role);
    let reset = since + 60 * MINUTE;
    let task = owner
        .mutation(
            "task.create",
            json!({"project_id": pair.project,
        "title": "Check the build after the limit", "kind": "routine"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&task)["task"]["id"];
    let letter = owner
        .mutation(
            "task.dispatch",
            json!({"task_id": task, "to": {"kind": "role", "role_id": role.id},
                "purpose": "work", "note": "Please read this after the limit"}),
            Uuid::now_v7(),
        )
        .await;
    assert!(ok(&letter)["assignment_id"].is_string());
    finishes(&core, &mut role, StopReport::NoId).await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let unread = || {
        shared
            .lock()
            .unwrap()
            .has_unread_dispatch(role.id.as_str().unwrap())
            .unwrap()
    };
    assert!(
        unread(),
        "the owner's dispatch must queue a letter for the worker"
    );
    let remaining = || {
        let store = shared.lock().unwrap();
        let state = store.claude_generation(terminal, 1).unwrap().unwrap();
        store
            .limit_before_resume(terminal, 2, &state.binding.session, Some(&pair.first.id))
            .unwrap()
    };
    // The reply is saved late, while asked_at remains before the stop.
    under_lock(&core, || {
        pair.first.reading_at(&core, 20, reset, now());
        core.db().execute(
            "UPDATE account_readings SET reading = json_set(reading, '$.asked_at', ?2) WHERE account_id = ?1",
            params![pair.first.id, since - 1],
        ).unwrap();
    });
    let (stale, released) = remaining();
    assert_eq!(
        stale.as_ref().map(|limit| limit.since),
        Some(since),
        "a late reply to an old question must keep the letter at the undated hold"
    );
    assert!(!released);
    untyped(&role);
    assert_no_launch(&core);
    assert!(unread());

    wait("a question can be asked after the stop", || {
        (now() > since).then_some(())
    })
    .await;
    five_hour(&core, &pair.first, (20, reset), now());
    assert!(remaining().0.is_none(), "fresh room must lift the hold");

    let resumed = owner
        .mutation(
            "agent.relaunch",
            json!({"role_id": role.id,
        "expect_generation": 1, "grace_ms": 0, "session": "resume"}),
            Uuid::now_v7(),
        )
        .await;
    ok(&resumed);
    let launch = last_launch(&core);
    assert_eq!(launch.session, role.launch.session);
    assert!(
        launch.args.last().unwrap().contains("ade mail inbox"),
        "{:?}",
        launch.args
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_after_a_missing_stop_id_recovers_once_fresh_room_is_read() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (20, reset), Told::Ago(2 * MINUTE));
    client.goes.store(true, Ordering::SeqCst);
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let since = limited_since(&core, &role);
    allow(&mut owner, &role, "ade", &["crash"], 0).await;
    finishes(&core, &mut role, StopReport::NoId).await;
    assert!(adapter(&core, &role.terminal).unwrap()["binding"]["limit"].is_object());

    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(terminal, b"exit\r");
    wait("the original generation has exited", || {
        core.db()
            .query_row(
                "SELECT ended_at FROM generations WHERE terminal_id = ?1 AND n = 1",
                [terminal],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    })
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);

    wait("a question can be asked after the stop", || {
        (now() > since).then_some(())
    })
    .await;
    five_hour(&core, &pair.first, (20, reset), now());
    let (_, resumed) = comes_back(&core, &[role]).await;
    assert_eq!(resumed.terminal["generation"], 2);
    assert_eq!(
        recovery::<String>(&core, &resumed, "cause").as_deref(),
        Some("crash")
    );
    assert_home(&resumed.launch, &pair.first);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_old_prompts_late_stop_leaves_the_new_turn_running() {
    use crate::{
        ipc::object,
        wire::agents::{AdapterReportSource, ReportArgs},
    };

    let (core, vendor, mut owner, pair) = with_pair(quiet_core()).await;
    core.service().pty.test_queue_turn_gates();
    let (started, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let old_prompt = "work-cut-by-the-limit";
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": old_prompt, "prompt": "Build"}),
    )
    .await;
    role.reports(
        "StopFailure",
        json!({"prompt_id": old_prompt, "error": "rate_limit"}),
    )
    .await;
    wait("the old turn reaches the limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    let since = limited_since(&core, &role);

    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": PROMPT, "prompt": "Check the build"}),
    )
    .await;
    wait("the new prompt is running", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;
    let service = core.service();
    service.notifications.test_capture(&service);
    let terminal_id = role.terminal["id"].as_str().unwrap().to_owned();
    let payload = json!({"session_id": role.launch.session, "prompt_id": old_prompt});
    let report = ReportArgs {
        terminal_id: terminal_id.clone(),
        generation: 1,
        source: AdapterReportSource::ClaudeHook,
        event: Some("Stop".into()),
        payload_bytes: payload.to_string().len() as u64,
        payload: object(payload),
        truncated: false,
        host: None,
    };
    service.pty.adapter_report(&service, &report, None);
    assert_eq!(
        role.state(&core),
        "running",
        "a late Stop naming the old prompt must leave the new turn running"
    );
    assert!(adapter(&core, &role.terminal).unwrap()["binding"]["limit"].is_object());
    let asked = vendor.asked_of(&pair.first);
    service
        .pty
        .test_look_for_wait(&service, &terminal_id, now());
    service
        .pty
        .test_look_at_undated_limits(&service, since + 30 * MINUTE);
    assert!(waits(&mut owner, &pair.project, &role).await.is_null());
    assert_eq!(traced(&core, IMMEDIATE_NOTICE), 0);
    assert_eq!(traced(&core, NOTICE), 0);
    assert_eq!(vendor.asked_of(&pair.first), asked);

    role.reports("Stop", json!({"prompt_id": PROMPT})).await;
    wait("only the current prompt clears the held limit", || {
        let state = adapter(&core, &role.terminal)?;
        (state["binding"]["state"] == "waiting_input" && state["binding"]["limit"].is_null())
            .then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_for_the_running_turn_is_recorded_after_another_prompt_is_submitted() {
    let (core, _vendor, mut owner, pair) = with_pair(quiet_core()).await;
    core.service().pty.test_queue_turn_gates();
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let cut = "original-limited-prompt";
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": cut, "prompt": "Build"}),
    )
    .await;
    role.reports(
        "StopFailure",
        json!({"prompt_id": cut, "error": "rate_limit"}),
    )
    .await;
    wait("the original prompt reaches the limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    let since = limited_since(&core, &role);
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": PROMPT, "prompt": "Check the build"}),
    )
    .await;
    wait("the first prompt after the limit is running", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;

    let later = "message-while-the-build-check-runs";
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": later, "prompt": "Check the logs too"}),
    )
    .await;
    wait(
        "Claude reports the second prompt while the first runs",
        || {
            let state = adapter(&core, &role.terminal)?;
            (state["binding"]["state"] == "running" && state["turn_after_limit"]["prompt"] == later)
                .then_some(())
        },
    )
    .await;

    role.reports("Stop", json!({"prompt_id": PROMPT})).await;
    wait(
        "the Stop naming the first prompt after the limit ends its turn",
        || (role.state(&core) == "waiting_input").then_some(()),
    )
    .await;
    assert!(adapter(&core, &role.terminal).unwrap()["binding"]["limit"].is_object());
    let service = core.service();
    let store = service.store_handle().unwrap();
    let terminal = role.terminal["id"].as_str().unwrap();
    assert!(
        store
            .lock()
            .unwrap()
            .undated_limit(terminal, 1)
            .unwrap()
            .is_none()
    );
    service
        .pty
        .test_look_at_undated_limits(&service, since + 30 * MINUTE);
    assert!(waits(&mut owner, &pair.project, &role).await.is_null());
    assert_eq!(traced(&core, NOTICE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn matching_stop_ids_clear_the_limit_without_an_undated_wait() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, vendor, mut owner, pair) = with_pair(quiet_core()).await;
    let mut role = Role::limited(&core, &mut owner, &pair, "matched").await;
    let since = limited_since(&core, &role);
    finishes(&core, &mut role, StopReport::Named).await;
    assert!(adapter(&core, &role.terminal).unwrap()["binding"]["limit"].is_null());
    assert_no_limit_before_resume(&core, &role, &pair.first);
    assert_no_undated_wait(&core, &vendor, &role, &pair.first, since);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dated_limit_with_a_missing_stop_id_keeps_its_known_reset() {
    let (core, vendor, mut owner, pair) = with_pair(quiet_core()).await;
    let mut role = Role::limited(&core, &mut owner, &pair, "dated").await;
    let since = limited_since(&core, &role);
    let reset = (since + 60 * MINUTE) / 1000 * 1000;
    let reset_text = timestamp(reset);
    super::super::resumed::used_up(&core, &mut role, reset).await;
    wait("Claude has reported a known reset", || {
        (adapter(&core, &role.terminal)?["binding"]["limit"]["resets_at"] == reset_text)
            .then_some(())
    })
    .await;

    reports_turn_end(&core, &mut role, StopReport::NoId).await;
    {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let terminal = role.terminal["id"].as_str().unwrap();
        let state = store.claude_generation(terminal, 1).unwrap().unwrap();
        assert_eq!(state.limit_reset(now()), Some(reset));
        assert!(
            state.unproved_undated_stop().is_none(),
            "a Stop without an ID must not mark a dated limit as undated"
        );
    }

    report_idle(&mut role.peer, &role.terminal, &role.launch).await;
    let stopped = wait("adehq ends Claude at the dated vendor limit", || {
        let state = adapter(&core, &role.terminal)?;
        (state["binding"]["state"] == "ended"
            && state["binding"]["gate_stop"]["gate"] == "vendor_limit")
            .then_some(state)
    })
    .await;
    assert_eq!(stopped["binding"]["gate_stop"]["resets_at"], reset_text);
    assert_no_undated_wait(&core, &vendor, &role, &pair.first, since);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_account_with_a_missing_stop_id_keeps_its_existing_resume_path() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, vendor, mut owner, pair) = with_pair(quiet_core()).await;
    let mut role = Role::limited(&core, &mut owner, &pair, "key").await;
    let since = limited_since(&core, &role);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": pair.first.id,
                   "kind": "api_key", "overage": "unknown"}),
        )
        .await);
    finishes(&core, &mut role, StopReport::NoId).await;
    assert_no_limit_before_resume(&core, &role, &pair.first);
    assert_no_undated_wait(&core, &vendor, &role, &pair.first, since);
}

fn assert_no_limit_before_resume(core: &Core, role: &Role, account: &Account) {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let terminal = role.terminal["id"].as_str().unwrap();
    let state = store.claude_generation(terminal, 1).unwrap().unwrap();
    let (limit, _) = store
        .limit_before_resume(terminal, 2, &state.binding.session, Some(&account.id))
        .unwrap();
    assert!(limit.is_none());
}

fn assert_no_undated_wait(
    core: &Core,
    vendor: &Vendor,
    role: &Role,
    account: &Account,
    since: i64,
) {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let terminal = role.terminal["id"].as_str().unwrap();
    assert!(
        shared
            .lock()
            .unwrap()
            .undated_limit(terminal, 1)
            .unwrap()
            .is_none()
    );
    let asked = vendor.asked_of(account);
    service
        .pty
        .test_look_at_undated_limits(&service, since + 30 * MINUTE);
    assert_eq!(vendor.asked_of(account), asked);
    assert_eq!(traced(core, NOTICE), 0);
}
