use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_returns_after_an_idle_claude_reading_without_a_reset_time() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, spare, mut peer) = move_at_gate(&core, &mut owner, &pair, now() + 60_000).await;
    keep_model::window_ends(&core, &pair.first, &started, 1);
    let read_at = now();
    pair.first
        .reading_at(&core, 0, read_at + FIVE_HOURS, read_at);
    core.db()
        .execute(
            "UPDATE account_readings
                 SET reading = json_set(reading, '$.windows[0].resets_at', NULL)
                 WHERE account_id = ?1",
            [&pair.first.id],
        )
        .unwrap();
    let current = json!({"id":started["terminal"]["id"],"generation":2});
    idle(&core, &mut peer, &current, &spare).await;
    check_gates(&core, &pair.project);
    let restored = last_launch(&core);
    assert_resume(&restored, &pair.first, &spare);
    let returned = json!({"id":current["id"],"generation":3});
    let mut peer = verified_claude(&core, &returned, &restored, true).await;
    idle(&core, &mut peer, &returned, &restored).await;
    assert!(!pending_failback(&core, &started));
    check_gates(&core, &pair.project);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_prompt_stop_400_ms_from_the_window_end_can_return_after_reset() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    // Let the status line settle and install the fractional reading before the move can take it.
    plan(&core, &pair.project, &accounts, &[], false);
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let tab = &started["terminal"];
    let mut peer = verified_claude(&core, tab, &launch, false).await;
    let turn = "fixture-turn";
    hook(
        &mut peer,
        tab,
        "UserPromptSubmit",
        json!({"session_id": launch.session, "prompt_id": turn, "prompt": "Continue"}),
    )
    .await;
    hook(
        &mut peer,
        tab,
        "StopFailure",
        json!({"session_id": launch.session, "prompt_id": turn, "error": "rate_limit"}),
    )
    .await;
    let reset = now() / 1_000 * 1_000 + 60 * 60_000;
    let line = json!({
        "session_id": launch.session,
        "prompt_id": turn,
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": reset / 1_000}},
    });
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":tab["id"], "generation":tab["generation"],
        "source":"claude_statusline", "event":null, "payload":line,
        "truncated":false, "payload_bytes":line.to_string().len(),
    }}))
    .await;
    wait("the prompt's whole-second reset", || {
        let adapter = adapter(&core, tab)?;
        let reset_at = adapter["binding"]["limit"]["resets_at"].as_str()?;
        (adapter["limit_stop"]["prompt"] == turn
            && !adapter["limit_stop"]["read_at"].is_null()
            && parse_limit_timestamp(reset_at) == Some(reset))
        .then_some(())
    })
    .await;
    let service = core.service();
    let handle = service.store_handle().unwrap();
    {
        let _db = handle.lock().unwrap();
        pair.first.reading(&core, 20, reset + 400);
    }
    plan(&core, &pair.project, &accounts, &[], true);
    let spare = last_launch(&core);
    assert_resume(&spare, &pair.second, &launch);
    let current = json!({"id":tab["id"],"generation":2});
    let mut peer = verified_claude(&core, &current, &spare, true).await;
    wait("the departure at the limit", || {
        (move_states(&core, tab) == ["done"]).then_some(())
    })
    .await;
    let stop = adapter(&core, tab).unwrap()["binding"]["gate_stop"].clone();
    assert_eq!(
        stop["window"], "five_hour",
        "the prompt's fractional window"
    );
    assert_eq!(
        parse_limit_timestamp(stop["resets_at"].as_str().unwrap()),
        Some(reset)
    );
    {
        let _db = handle.lock().unwrap();
        keep_model::window_ends(&core, &pair.first, &started, 1);
        let read_at = now();
        pair.first
            .reading_at(&core, 20, read_at + FIVE_HOURS, read_at);
    }
    report_idle(&mut peer, &current, &spare).await;
    let idle = tokio::time::timeout(BOUND, async {
        loop {
            if adapter(&core, &current)
                .is_some_and(|value| !value["binding"]["idle_confirmed_at"].is_null())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if idle.is_err() {
        let (generation, state): (i64, String) = core
            .db()
            .query_row(
                "SELECT generation, state FROM terminals WHERE id = ?1",
                [tab["id"].as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let states = move_states(&core, tab);
        let pending = core.launches.try_recv().ok();
        let original_account = pending.as_ref().is_some_and(|launch| {
            launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")) == Some(pair.first.home.as_os_str())
        });
        eprintln!(
            "idle wait expired: generation={generation}, state={state}, moves={states:?}, launch_waiting={}, original_account={original_account}",
            pending.is_some()
        );
        panic!("waiting for idle prompt");
    }
    check_gates(&core, &pair.project);
    let restored = last_launch(&core);
    assert_resume(&restored, &pair.first, &spare);
}
