use super::*;
use crate::supervisor::duty::{awaited_reset, cannot_be_asked};
use crate::wire::accounts::{LimitSource, parse_limit_timestamp};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_falling_below_its_cap() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let (reporter, launch, mut peer) = second_reporter(&core, &pair.first).await;
    let sent_at = now();
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "lower-share",
        json!({"five_hour":{"used_percentage":20,"resets_at":(reset + 5 * 60 * MINUTE) / 1_000}}),
    )
    .await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    wait("the control's lower status line was stored", || {
        let row = store
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap();
        let reading = row.account.limits?;
        (reading.source == LimitSource::ClaudeStatusline
            && parse_limit_timestamp(&reading.read_at)? >= sent_at)
            .then_some(())
    })
    .await;
    crate::supervisor::duty::tick(&service);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &worker.launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_prompt_does_not_make_a_stale_full_window_available() {
    for &settings in quota_read_routes() {
        keeps_vendor_window(false, settings).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_cannot_drop_the_full_week() {
    for &settings in quota_read_routes() {
        keeps_vendor_window(true, settings).await;
    }
}

fn quota_read_routes() -> &'static [bool] {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        &[true]
    } else {
        &[true, false]
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_answer_read_by_this_press_is_distinguished_from_the_saved_reading() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut worker = Worker::idle(&core, &mut owner, &pair).await;
    let reset = far_reset();
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "full-before-press",
        json!({"five_hour":{"used_percentage":100,"resets_at":reset / 1_000}}),
    )
    .await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    wait("the status line established the saved full window", || {
        let row = store.lock().unwrap().account(&pair.first.id).unwrap()?;
        let reading = row.account.limits.as_ref()?;
        (reading.source == LimitSource::ClaudeStatusline
            && crate::accounts::gate::used_up(&row, now()).is_some())
        .then_some(())
    })
    .await;
    vendor.says(100, reset);
    let args = json!({
        "project_id":pair.project,"role":{"key":"another","title":"Another"},
        "client":"claude_code","account_id":pair.first.id,
        "cwd":{"kind":"project"},"control":{"set":"worker"}
    });
    let fresh = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let offer = &fresh["error"]["details"]["confirm_full_limit"];
    assert_eq!(
        offer["fresh"], true,
        "the answer asked by this press is fresh: {fresh}"
    );
    let saved = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let held = &saved["error"]["details"]["confirm_full_limit"];
    assert_eq!(held["read_at"], offer["read_at"], "{saved}");
    assert!(
        held["fresh"].is_null(),
        "a later press reuses the saved reading: {saved}"
    );
    refuse_launch(&core);
}

async fn keeps_vendor_window(full_week: bool, settings: bool) {
    let mut core = recovering();
    let vendor = with_readings(&mut core);
    let five = (now() + 60 * MINUTE) / 1_000;
    let week = (now() + 24 * 60 * MINUTE) / 1_000;
    let reset = if full_week { week } else { five } * 1_000;
    vendor.says(20, five * 1_000);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut worker = Worker::idle(&core, &mut owner, &pair).await;
    let (reporter, launch, mut peer) = second_reporter(&core, &pair.first).await;
    assert_ne!(launch.session, worker.launch.session);

    let role = worker.started["role"]["id"].as_str().unwrap();
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.first, settings);
    of_an_organisation(&pair.second, true);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    under_lock(&core, || {
        pair.second.reading(&core, 100, now() + 300 * MINUTE)
    });

    let service = core.service();
    let store = service.store_handle().unwrap();
    let reading = || {
        store
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap()
            .account
            .limits
    };
    let replay = json!({"five_hour": {"used_percentage": 20, "resets_at": five}});
    let sent = now();
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "old-prompt",
        replay.clone(),
    )
    .await;
    wait("the original status line was stored", || {
        let read = reading()?;
        (read.source == LimitSource::ClaudeStatusline
            && parse_limit_timestamp(&read.read_at)? >= sent)
            .then_some(())
    })
    .await;

    // The vendor has supplied no newer answer while the real full window stops the worker.
    // The fake's earlier 20% was only for the initial launches.
    vendor.five_hour.lock().unwrap().take();
    let full = if full_week {
        json!({"five_hour":{"used_percentage":20,"resets_at":five},"seven_day":{"used_percentage":100,"resets_at":week}})
    } else {
        json!({"five_hour":{"used_percentage":100,"resets_at":five}})
    };
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "observed-limit",
        full,
    )
    .await;
    stopped(&core, &worker.terminal).await;
    let retained = wait("recovery has evaluated the full account", || {
        let guard = store.lock().unwrap();
        let episode = guard.open_episode(role).unwrap()?;
        let account = guard.account(&pair.first.id).unwrap().unwrap();
        let kept = episode.wait_reason.as_deref() == Some("limit")
            && episode.checked_at.is_some()
            && episode.due_at.is_some_and(|due| due > now());
        kept.then(|| {
            assert_eq!(cannot_be_asked(&account), settings);
            assert_eq!(
                awaited_reset(&service, &guard, &episode, &account).unwrap(),
                Some(reset)
            );
            account.account.limits.unwrap()
        })
    })
    .await;

    vendor.says(20, five * 1_000);
    let questions = vendor.asked_of(&pair.first);
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "new-prompt",
        replay,
    )
    .await;
    wait(
        "the verified second session delivered its new prompt identifier",
        || {
            let state = adapter(&core, &reporter["terminal"])?;
            (state["last_status"][0] == "new-prompt").then_some(())
        },
    )
    .await;
    let current = reading().unwrap();
    if current != retained {
        let read_at = parse_limit_timestamp(&current.read_at).unwrap();
        wait(
            "the recovery attempt that saw the new reading reached a result",
            || {
                let guard = store.lock().unwrap();
                let episode = guard.open_episode(role).unwrap()?;
                let checked = episode.checked_at.is_some_and(|checked| checked >= read_at);
                let selected = episode.attempts > 0 && episode.target_generation.is_some();
                (checked || selected).then_some(())
            },
        )
        .await;
    } else {
        // Finish a normal pass without moving the due time or the named reset.
        crate::supervisor::duty::tick(&service);
    }
    let launch = core.launches.recv_timeout(BOUND).ok();
    let episode = store.lock().unwrap().open_episode(role).unwrap().unwrap();
    println!(
        "ADE1000 vendor full_week={full_week} settings={settings} verdict={:?} checked={:?} wait={:?} attempts={} questions={} launched={}",
        current.verdict,
        episode.checked_at,
        episode.wait_reason,
        episode.attempts,
        vendor.asked_of(&pair.first) - questions,
        launch.is_some()
    );
    assert!(
        current == retained && episode.attempts == 0 && launch.is_none(),
        "an unproven status line must leave the full vendor window and the worker stopped"
    );
}

async fn second_reporter(core: &Core, account: &Account) -> (Value, Launch, Client) {
    let mut owner = core.owner().await;
    let other_project = core.project("reporter");
    let (reporter, launch) = core
        .launch(
            &mut owner,
            &other_project,
            &account.id,
            "reporter",
            "worker",
        )
        .await;
    let path = transcript(&launch);
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // The reporter has no billable answer of its own. Its fixture transcript must not make the
    // account's project share unknown or change the attribution of the worker's usage.
    lines[1]["message"]["model"] = json!("<synthetic>");
    fs::write(path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    let peer = verified_claude(core, &reporter["terminal"], &launch, false).await;
    (reporter, launch, peer)
}

async fn send_status(
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    prompt: &str,
    rates: Value,
) {
    let payload = json!({"session_id":launch.session, "prompt_id":prompt, "rate_limits":rates});
    let report = json!({"t":"ntf", "op":"adapter.report", "args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    peer.send(&report).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_window_without_a_reset_needs_a_finished_turn_to_show_room() {
    let core = recovering();
    let mut owner = core.owner().await;
    let project = core.project("status-room");
    let account = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    of_an_organisation(&account, true);
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut worker = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    idle(&core, &mut worker.peer, &worker.terminal, &worker.launch).await;

    let mut events = core.owner().await;
    ok(&events
        .req("events.subscribe", json!({"topics":["accounts"]}))
        .await);
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "limit-without-reset",
        json!({"five_hour":{"used_percentage":100}}),
    )
    .await;
    let full = events.read().await;
    assert_eq!(full["name"], "account.updated", "{full}");
    assert_eq!(full["data"]["account"]["id"], account.id, "{full}");
    let kept = &full["data"]["account"]["limits"];
    assert_eq!(kept["verdict"], "full", "{full}");
    assert_eq!(kept["windows"][0]["used_percent"], 100, "{full}");
    assert!(kept["windows"][0]["resets_at"].is_null(), "{full}");

    let room = json!({"five_hour":{"used_percentage":20}});
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "cached-room",
        room.clone(),
    )
    .await;
    wait("the cached status line arrived", || {
        let state = adapter(&core, &worker.terminal)?;
        (state["last_status"][0] == "cached-room").then_some(())
    })
    .await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    let stored = store
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap()
        .account
        .limits
        .unwrap();
    assert_eq!(
        stored.windows[0].used_percent,
        Some(100.into()),
        "an unproven lower line must keep a full window with no reset time"
    );
    assert_eq!(stored.read_at, kept["read_at"].as_str().unwrap());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), events.read())
            .await
            .is_err(),
        "an unproven lower line must publish no account event"
    );

    worker
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id":"answered-room","prompt":"Continue working"}),
        )
        .await;
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "answered-room",
        room,
    )
    .await;
    wait("the matching line arrived before Stop", || {
        let state = adapter(&core, &worker.terminal)?;
        (state["last_status"][0] == "answered-room").then_some(())
    })
    .await;
    worker
        .reports("Stop", json!({"prompt_id":"answered-room"}))
        .await;
    let updated = events.read().await;
    assert_eq!(updated["name"], "account.updated", "{updated}");
    assert_eq!(updated["data"]["account"]["id"], account.id, "{updated}");
    let limits = &updated["data"]["account"]["limits"];
    assert_eq!(limits["verdict"], "room", "{updated}");
    assert_eq!(limits["windows"][0]["used_percent"], 20, "{updated}");
    assert_ne!(limits["read_at"], kept["read_at"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_can_confirm_a_full_account_and_its_next_turn_can_report_room() {
    confirmed_start_at_full(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_start_stops_if_its_finished_turn_reports_a_full_window() {
    confirmed_start_at_full(true).await;
}

async fn confirmed_start_at_full(still_full: bool) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, reporter) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    let (mut agent, _) = core.capability(&reporter).await;
    of_an_organisation(&pair.first, true);
    let reset = (now() + 60 * MINUTE) / 1_000;
    let old = now() - 6 * MINUTE;
    pair.first.reading_at(&core, 100, reset * 1_000, old);

    let mut args = json!({
        "project_id": pair.project, "role": {"key":"direct","title":"Direct"},
        "client":"claude_code", "account_id": pair.first.id,
        "cwd":{"kind":"project"}, "control":{"set":"worker"}
    });
    let refused = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let confirmation = refused["error"]["details"]["confirm_full_limit"].clone();
    assert_eq!(confirmation["read_at"], timestamp(old), "{refused}");
    args["confirm_full_limit"] = confirmation;
    let refused = agent
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "owner_only",
        "{refused}"
    );

    // The old answer cannot cover a different full reading written while the warning was open.
    let fresh = now();
    pair.first.reading_at(&core, 100, reset * 1_000, fresh);
    let refused = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let confirmation = refused["error"]["details"]["confirm_full_limit"].clone();
    assert_eq!(confirmation["read_at"], timestamp(fresh), "{refused}");

    args["confirm_full_limit"] = confirmation;
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response);
    let terminal = &started["terminal"];
    let launch = last_launch(&core);
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    check_gates(&core, &pair.project);
    assert!(terminal_generation(&core, terminal, 1).is_some());

    wait("the turn is later than the full reading", || {
        (now() > fresh).then_some(())
    })
    .await;
    send_status(
        &mut peer,
        terminal,
        &launch,
        "cached-before-turn",
        json!({"five_hour":{"used_percentage":100,"resets_at":reset}}),
    )
    .await;
    wait("the cached full line was admitted", || {
        let state = adapter(&core, terminal)?;
        (state["last_status"][0] == "cached-before-turn").then_some(())
    })
    .await;
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let reading = || {
        handle
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap()
            .account
            .limits
    };
    assert_eq!(
        reading().unwrap().read_at,
        timestamp(fresh),
        "a cached full line must leave the confirmed reading in place"
    );
    check_gates(&core, &pair.project);
    assert!(terminal_generation(&core, terminal, 1).is_some());

    let mut worker = Role {
        id: started["role"]["id"].clone(),
        terminal: terminal.clone(),
        launch,
        peer,
    };
    worker
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id":"new-turn","prompt":"Continue working"}),
        )
        .await;
    let percent = if still_full { 100 } else { 20 };
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "new-turn",
        json!({"five_hour":{"used_percentage":percent,"resets_at":reset}}),
    )
    .await;
    wait(
        "the rate line is delivered before the successful Stop",
        || {
            let state = adapter(&core, &worker.terminal)?;
            (state["last_status"][0] == "new-turn").then_some(())
        },
    )
    .await;
    assert_eq!(
        reading().unwrap().read_at,
        timestamp(fresh),
        "a prompt and a status line cannot prove the turn finished"
    );
    worker
        .reports("Stop", json!({"prompt_id":"new-turn"}))
        .await;
    wait("the successful turn's matching rate line is saved", || {
        let reading = reading()?;
        (parse_limit_timestamp(&reading.read_at)? > fresh).then_some(())
    })
    .await;
    assert_eq!(
        reading().unwrap().windows[0].used_percent,
        Some(percent.into())
    );
    if still_full {
        report_idle(&mut worker.peer, &worker.terminal, &worker.launch).await;
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        return;
    }
    idle(&core, &mut worker.peer, &worker.terminal, &worker.launch).await;
    check_gates(&core, &pair.project);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_discarded_answer_throttles_the_next_question_without_changing_the_reading() {
    if !require_probe() {
        return;
    }
    let mut core = recovering();
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let account =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let reset = now() + 60 * MINUTE;
    vendor.says(20, reset);
    let questions = vendor.asked_of(&account);
    let service = core.service();
    let store = service.store_handle().unwrap();
    let snapshot = || {
        core.db()
            .query_row(
                "SELECT reading, read_at FROM account_readings WHERE account_id = ?1",
                [&account.id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap()
    };
    vendor.silent.store(true, Ordering::SeqCst);
    let reader = service.clone();
    let id = account.id.clone();
    let pending = tokio::task::spawn_blocking(move || reader.read_account_limits(&id).unwrap());
    wait("the first question reached the idle account", || {
        (vendor.asked_of(&account) == questions + 1).then_some(())
    })
    .await;
    let received = now();
    wait("the full sample postdates the question", || {
        (now() > received).then_some(())
    })
    .await;
    under_lock(&core, || {
        account.reading(&core, 100, reset);
        core.db().execute(
            "UPDATE account_readings SET reading = json_remove(
                json_set(reading, '$.source', 'claude_statusline'), '$.asked_at') WHERE account_id = ?1",
            [&account.id],
        ).unwrap();
    });
    assert!(
        !store
            .lock()
            .unwrap()
            .has_live_claude_account(&account.id)
            .unwrap()
    );
    let kept = snapshot();
    vendor.silent.store(false, Ordering::SeqCst);
    assert_eq!(
        pending.await.unwrap().reading.unwrap().read_at,
        timestamp(kept.1)
    );

    let reading = service
        .read_account_limits(&account.id)
        .unwrap()
        .reading
        .unwrap();
    assert_eq!(
        vendor.asked_of(&account),
        questions + 1,
        "the discarded question must throttle the next caller"
    );
    assert_eq!(reading.source, LimitSource::ClaudeStatusline);
    assert_eq!(
        snapshot(),
        kept,
        "the discarded answer adds no evidence or failure to the stored reading"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_and_go_on_needs_both_warnings_on_a_full_subscription() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    of_an_organisation(&pair.first, true);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = super::super::super::super::waits_for(&mut owner, &pair, &role, "limit_reset").await;
    crate::ipc::control::tests::account_plan::all_accounts::can_charge(&mut owner, &pair.first)
        .await;
    let read = now();
    five_hour(&core, &pair.first, (100, far_reset()), read);
    let mut args = go_on(&role, &wait["id"]);
    let answer = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = &answer["error"]["details"]["confirm_full_limit"];
    assert_eq!(
        offer,
        &json!({"read_at":timestamp(read),"may_charge_extra":true}),
        "{answer}"
    );

    args["expect_account_id"] = json!(pair.first.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
    let limited = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        limited["error"]["details"]["confirm_full_limit"], *offer,
        "{limited}"
    );
    assert_no_launch(&core);
    args["confirm_full_limit"]["confirm_extra_charge"] = json!(true);
    let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(ok(&started)["terminal"]["generation"], 2, "{started}");
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_charge_terms_reoffers_the_same_full_reading() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    of_an_organisation(&pair.first, true);
    let read = now();
    five_hour(&core, &pair.first, (100, far_reset()), read);
    let mut args = json!({
        "project_id":pair.project, "role":{"key":"direct","title":"Direct"},
        "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}
    });
    let initial = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        initial["error"]["details"]["confirm_full_limit"],
        json!({"read_at":timestamp(read)}),
        "{initial}"
    );
    crate::ipc::control::tests::account_plan::all_accounts::can_charge(&mut owner, &pair.first)
        .await;

    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
    let changed = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        changed["error"]["details"]["confirm_full_limit"],
        json!({"read_at":timestamp(read),"may_charge_extra":true}),
        "{changed}"
    );
    assert_no_launch(&core);
    args["confirm_full_limit"]["confirm_extra_charge"] = json!(true);
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(ok(&started)["terminal"]["generation"], 1, "{started}");
    let launch = last_launch(&core);
    assert_eq!(
        launch
            .env
            .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
            .unwrap(),
        pair.first.home.as_os_str()
    );
}

fn resume_worker(worker: &Worker) -> Value {
    json!({"role_id":worker.started["role"]["id"], "expect_generation":worker.terminal["generation"],
           "session":"resume", "grace_ms":0})
}

fn refuse_launch(core: &Core) {
    assert!(
        core.launches.recv_timeout(BOUND).is_err(),
        "the refused press must start nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmed_resume_still_obeys_the_plan_and_role_choice() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let mut owner = core.owner().await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let read = now();
    five_hour(&core, &pair.first, (100, reset), read);
    let mut args = resume_worker(&worker);
    let offered = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        offered["error"]["details"]["confirm_full_limit"],
        json!({"read_at":timestamp(read)}),
        "{offered}"
    );
    args["expect_account_id"] = json!(pair.first.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});

    crate::ipc::control::tests::account_plan::all_accounts::can_charge(&mut owner, &pair.first)
        .await;
    let costs = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        costs["error"]["details"]["confirm_full_limit"],
        json!({"read_at":timestamp(read),"may_charge_extra":true}),
        "{costs}"
    );
    args["confirm_full_limit"]["confirm_extra_charge"] = json!(true);

    under_lock(&core, || {
        core.db().execute(
            "UPDATE role_accounts SET account_id = ?1, chosen_by = 'person' WHERE role_id = ?2 AND client = 'claude_code'",
            params![pair.second.id, worker.started["role"]["id"].as_str()],
        ).unwrap()
    });
    let choice = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        choice["error"]["details"]["reason"], "account_changed",
        "{choice}"
    );

    under_lock(&core, || {
        core.db().execute(
            "UPDATE role_accounts SET account_id = ?1 WHERE role_id = ?2 AND client = 'claude_code'",
            params![pair.first.id, worker.started["role"]["id"].as_str()],
        ).unwrap()
    });
    plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
    let outside = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        outside["error"]["details"]["reason"], "outside_plan",
        "{outside}"
    );
    assert!(
        outside["error"]["details"]["confirm_full_limit"].is_null(),
        "{outside}"
    );
    refuse_launch(&core);

    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(ok(&resumed)["terminal"]["generation"], 2, "{resumed}");
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carried_session_is_offered_its_own_account_when_the_plan_has_no_room() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let mut owner = core.owner().await;
    under_lock(&core, || {
        core.db()
            .execute(
                "UPDATE role_accounts SET chosen_by = NULL WHERE role_id = ?1",
                [worker.started["role"]["id"].as_str()],
            )
            .unwrap()
    });
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let read = now();
    five_hour(&core, &pair.first, (100, reset), read);
    let mut args = resume_worker(&worker);
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["account_id"], pair.first.id,
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["confirm_full_limit"],
        json!({"read_at":timestamp(read)}),
        "{refused}"
    );
    args["expect_account_id"] = json!(pair.first.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
    ok(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_limit_without_a_plan_offers_confirmation() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let mut owner = core.owner().await;
    let read = now();
    five_hour(&core, &pair.first, (100, reset), read);
    under_lock(&core, || {
        let db = core.db();
        db.execute(
            "DELETE FROM project_account_settings WHERE project_id = ?1",
            [&pair.project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO window_restore_limits (terminal_id, generation, resets_at) VALUES (?1, ?2, ?3)",
            params![worker.terminal["id"].as_str(), worker.terminal["generation"].as_i64(), timestamp(reset)],
        ).unwrap();
    });
    let mut args = resume_worker(&worker);
    args["account_id"] = json!(pair.first.id);
    let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "restore_limit",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["confirm_full_limit"]["read_at"],
        timestamp(read),
        "{refused}"
    );
    refuse_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_or_plan_start_cannot_confirm_a_full_account() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let read = now();
    for account in [&pair.first, &pair.second] {
        of_an_organisation(account, true);
        five_hour(&core, account, (100, far_reset()), read);
    }
    let mut args = json!({"project_id":pair.project, "role":{"key":"new","title":"New"},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    let refused = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert!(
        refused["error"]["details"]["confirm_full_limit"].is_null(),
        "{refused}"
    );
    args["expect_account_id"] = json!(pair.first.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
    let unnamed = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        unnamed["error"]["details"]["at"], "/args/confirm_full_limit",
        "{unnamed}"
    );
    args["by_plan"] = json!(true);
    let planned = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        planned["error"]["details"]["at"], "/args/confirm_full_limit",
        "{planned}"
    );
    crate::ipc::control::tests::account_plan::all_accounts::works_on_all(&core, &pair.project);
    for account in [&pair.first, &pair.second] {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"unknown"}),
            )
            .await);
    }
    let args = json!({"project_id":pair.project, "role":{"key":"unnamed","title":"Unnamed"},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    let unnamed = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        unnamed["error"]["details"]["reason"], "vendor_limit_reached",
        "{unnamed}"
    );
    assert!(
        unnamed["error"]["details"]["confirm_full_limit"].is_null(),
        "{unnamed}"
    );
    refuse_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmation_cannot_move_a_session_or_pay_by_key() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let mut owner = core.owner().await;
    let read = now();
    five_hour(&core, &pair.first, (100, reset), read);
    let mut args = resume_worker(&worker);
    args["account_id"] = json!(pair.second.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read),"confirm_extra_charge":true});
    let moved = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        moved["error"]["details"]["at"], "/args/confirm_full_limit",
        "{moved}"
    );

    under_lock(&core, || {
        core.db().execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in', '$.method', 'api_key') WHERE id = ?1",
            [&pair.first.id],
        ).unwrap()
    });
    let args = json!({"project_id":pair.project, "role":{"key":"new","title":"New"},
        "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"}, "control":{"set":"worker"},
        "confirm_full_limit":{"read_at":timestamp(read),"confirm_extra_charge":true}});
    let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "billing_unverified",
        "confirmed full-limit consent cannot pay by key: {refused}"
    );
    assert!(
        refused["error"]["details"]["confirm_full_limit"].is_null(),
        "{refused}"
    );
    refuse_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_agent_ignores_a_neighbouring_sessions_full_line() {
    let (core, vendor, mut owner, pair) = fixture().await;
    vendor.says(20, far_reset());
    let (reporter, reporter_launch, mut reporter_peer) = second_reporter(&core, &pair.first).await;
    of_an_organisation(&pair.first, true);
    let read = now();
    let reset = far_reset() / 1_000;
    five_hour(&core, &pair.first, (100, reset * 1_000), read);
    let args = json!({"project_id":pair.project, "role":{"key":"confirmed","title":"Confirmed"},
        "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"}, "control":{"set":"worker"},
        "confirm_full_limit":{"read_at":timestamp(read)}});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let terminal = &ok(&response)["terminal"];
    let launch = last_launch(&core);
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;

    for (id, rates) in [
        (
            "repeat",
            json!({"five_hour":{"used_percentage":100,"resets_at":reset}}),
        ),
        (
            "new-week",
            json!({"five_hour":{"used_percentage":100,"resets_at":reset},
                            "seven_day":{"used_percentage":100,"resets_at":reset + 86_400}}),
        ),
    ] {
        send_status(
            &mut reporter_peer,
            &reporter["terminal"],
            &reporter_launch,
            id,
            rates,
        )
        .await;
        wait("the neighbouring session's line was processed", || {
            (adapter(&core, &reporter["terminal"])?["last_status"][0] == id).then_some(())
        })
        .await;
        let reading = stored(&core, &pair.first);
        if id == "repeat" {
            assert_eq!(
                reading["read_at"],
                timestamp(read),
                "the repeat must not advance the full sample"
            );
        } else {
            assert_eq!(
                reading["windows"].as_array().unwrap().len(),
                2,
                "a new full window must still be stored"
            );
        }
        check_gates(&core, &pair.project);
        assert!(
            terminal_generation(&core, terminal, 1).is_some(),
            "a neighbouring session cannot revoke a confirmation"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_vendor_stop_keeps_its_time_after_the_generation_ends() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let sample = now();
    let mut role = Role::limited(&core, &mut owner, &pair, "native-stop").await;
    send_status(
        &mut role.peer,
        &role.terminal,
        &role.launch,
        "native-full",
        json!({"five_hour":{"used_percentage":100,"resets_at":far_reset() / 1_000}}),
    )
    .await;
    let stopped_at = wait("the native stop is known as a vendor limit", || {
        let state = adapter(&core, &role.terminal)?;
        (state["binding"]["limit"]["kind"] == "usage_limit").then(|| {
            parse_limit_timestamp(state["binding"]["state_since"].as_str().unwrap()).unwrap()
        })
    })
    .await;
    let args =
        json!({"role_id":role.id,"expect_generation":role.terminal["generation"],"grace_ms":0});
    ok(&owner.mutation("agent.stop", args, Uuid::now_v7()).await);
    stopped(&core, &role.terminal).await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    let cutoff = store
        .lock()
        .unwrap()
        .claude_vendor_stop_since(&pair.first.id, sample)
        .unwrap();
    assert_eq!(
        cutoff,
        Some(stopped_at),
        "finishing the generation must keep the native vendor stop's cutoff"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_started_before_a_vendor_stop_cannot_release_it() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut worker = Worker::verified(&core, &mut owner, &pair).await;
    worker
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id":"before-stop","prompt":"Finish the task"}),
        )
        .await;
    wait("the worker is in a turn", || {
        (adapter(&core, &worker.terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;

    of_an_organisation(&pair.second, true);
    five_hour(&core, &pair.second, (100, far_reset()), now());
    let role = worker.started["role"]["id"].as_str().unwrap().to_owned();
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;

    let sample = now() - MINUTE;
    let reset = far_reset();
    five_hour(&core, &pair.first, (100, reset), sample);
    let kept = stored(&core, &pair.first);
    vendor.says(20, reset);
    vendor.silent.store(true, Ordering::SeqCst);
    let asked = vendor.asked_of(&pair.first);
    let service = core.service();
    let reader = service.clone();
    let id = pair.first.id.clone();
    let pending =
        tokio::task::spawn_blocking(move || reader.read_limits_beside_session(&id).unwrap());
    wait("the question has reached the askable account", || {
        (vendor.asked_of(&pair.first) == asked + 1).then_some(())
    })
    .await;
    let reached = now();
    wait("the stop will follow the question", || {
        (now() > reached).then_some(())
    })
    .await;
    worker
        .reports("Stop", json!({"prompt_id":"before-stop"}))
        .await;
    report_idle(&mut worker.peer, &worker.terminal, &worker.launch).await;
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    let store = service.store_handle().unwrap();
    let stop = store
        .lock()
        .unwrap()
        .claude_vendor_stop_since(&pair.first.id, sample)
        .unwrap();
    assert!(
        stop.is_some_and(|stop| stop > reached),
        "the cutoff must be the stop after the question: {stop:?}"
    );
    vendor.silent.store(false, Ordering::SeqCst);
    let returned = pending.await.unwrap();
    assert_eq!(
        returned.reading.unwrap().read_at,
        timestamp(sample),
        "a question sent before the vendor stop must not replace the full reading"
    );
    assert_eq!(stored(&core, &pair.first), kept);

    crate::supervisor::duty::tick(&service);
    let episode = wait("recovery has evaluated the stopped worker", || {
        let episode = store.lock().unwrap().open_episode(&role).unwrap()?;
        episode.checked_at.is_some().then_some(episode)
    })
    .await;
    assert_eq!(episode.attempts, 0);
    refuse_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_neighbours_repeat_cannot_discard_a_question_asked_after_the_stop() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    vendor.says(20, far_reset());
    let (reporter, launch, mut peer) = second_reporter(&core, &pair.first).await;
    let reset = far_reset() / 1_000;
    let sample = now() - MINUTE;
    five_hour(&core, &pair.first, (100, reset * 1_000), sample);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    let stop = store
        .lock()
        .unwrap()
        .claude_vendor_stop_since(&pair.first.id, sample)
        .unwrap()
        .unwrap();
    wait("the next question follows the vendor stop", || {
        (now() > stop).then_some(())
    })
    .await;
    vendor.says(20, reset * 1_000);
    vendor.silent.store(true, Ordering::SeqCst);
    let asked = vendor.asked_of(&pair.first);
    let reader = service.clone();
    let id = pair.first.id.clone();
    let pending =
        tokio::task::spawn_blocking(move || reader.read_limits_beside_session(&id).unwrap());
    wait("the question has reached the askable account", || {
        (vendor.asked_of(&pair.first) == asked + 1).then_some(())
    })
    .await;
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "repeat-during-question",
        json!({"five_hour":{"used_percentage":100,"resets_at":reset}}),
    )
    .await;
    wait("the neighbouring session's repeat was processed", || {
        (adapter(&core, &reporter["terminal"])?["last_status"][0] == "repeat-during-question")
            .then_some(())
    })
    .await;
    vendor.silent.store(false, Ordering::SeqCst);
    let reading = pending.await.unwrap().reading.unwrap();
    assert_eq!(
        reading.windows[0].used_percent,
        Some(20.into()),
        "a neighbour's cached full line must not displace the answer asked after the vendor stop"
    );
    assert_eq!(reading.source, LimitSource::ClaudeUsageControl);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_full_reading_still_allows_a_confirmed_start_on_all_accounts() {
    for overage in ["unknown", "possible"] {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        of_an_organisation(&pair.first, true);
        crate::ipc::control::tests::account_plan::all_accounts::works_on_all(&core, &pair.project);
        let read = store_stale_full_with_charge(&core, &mut owner, &pair.first, overage).await;
        let args = json!({
            "project_id": pair.project, "role": {"key":"worker","title":"Worker"},
            "client":"claude_code", "account_id": pair.first.id,
            "cwd":{"kind":"project"}, "control":{"set":"worker"}
        });
        let started = start_after_stale_full_offer(&mut owner, "agent.start", args, read).await;
        assert_account(&started, &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_full_reading_still_allows_a_confirmed_resume_on_all_accounts() {
    for overage in ["unknown", "possible"] {
        let (core, pair, worker, _) = stopped_with_nowhere_to_go(true).await;
        let mut owner = core.owner().await;
        crate::ipc::control::tests::account_plan::all_accounts::works_on_all(&core, &pair.project);
        let read = store_stale_full_with_charge(&core, &mut owner, &pair.first, overage).await;
        let mut args = resume_worker(&worker);
        args["account_id"] = json!(pair.first.id);
        let resumed = start_after_stale_full_offer(&mut owner, "agent.relaunch", args, read).await;
        assert_account(&resumed, &pair.first);
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

async fn store_stale_full_with_charge(
    core: &Core,
    owner: &mut Client,
    account: &Account,
    overage: &str,
) -> i64 {
    let read = now() - 6 * MINUTE;
    five_hour(core, account, (100, far_reset()), read);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":overage}),
        )
        .await);
    read
}

async fn start_after_stale_full_offer(
    owner: &mut Client,
    op: &str,
    mut args: Value,
    read: i64,
) -> Value {
    let offered = owner.mutation(op, args.clone(), Uuid::now_v7()).await;
    let read_at = timestamp(read);
    assert_eq!(
        offered["error"]["details"]["confirm_full_limit"],
        json!({"read_at":read_at,"may_charge_extra":true}),
        "{offered}"
    );
    args["confirm_full_limit"] = json!({"read_at":read_at,"confirm_extra_charge":true});
    let started = owner.mutation(op, args, Uuid::now_v7()).await;
    assert_eq!(
        started["ok"], true,
        "the confirmed stale window can start: {started}"
    );
    ok(&started).clone()
}
