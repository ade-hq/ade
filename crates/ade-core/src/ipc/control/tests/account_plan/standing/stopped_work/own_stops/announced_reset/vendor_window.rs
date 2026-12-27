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
async fn only_the_owner_can_confirm_a_full_account_and_its_next_turn_can_report_room() {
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
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "new-turn",
        json!({"five_hour":{"used_percentage":20,"resets_at":reset}}),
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
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let room = || {
        let account = handle
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap();
        account
            .account
            .limits
            .is_some_and(|reading| reading.verdict == crate::wire::accounts::LimitVerdict::Room)
    };
    assert!(
        !room(),
        "a prompt or a status line cannot prove it finished"
    );
    worker
        .reports("Stop", json!({"prompt_id":"new-turn"}))
        .await;
    wait("the successful turn's matching rate line is saved", || {
        room().then_some(())
    })
    .await;
    idle(&core, &mut worker.peer, &worker.terminal, &worker.launch).await;
    check_gates(&core, &pair.project);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_some());
}
