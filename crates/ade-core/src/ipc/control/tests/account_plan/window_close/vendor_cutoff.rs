use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_window_restores_proved_off_claude_at_ninety_nine_percent() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    set_project_threshold(&core, &project, 100);
    let account =
        Account::register(&core, &mut owner, "work", AccountClient::ClaudeCode, false).await;
    let worker = rests(&core, &mut owner, &project, &account, "worker").await;
    assert_stopped(&close(&mut owner).await, &[&worker]);

    let at = now();
    store_program_no(&core, &account, at);
    account.reading_at(&core, 99, at + 3_600_000, at);
    core.restart();
    let mut owner = core.owner().await;
    let restored = summary(&mut owner).await;
    assert_eq!(restored[0]["state"], "continued", "{restored}");
    assert_back_once(&core, &worker, &account);
}

/// The account can be asked when adehq reopens, but the vendor supplies no new limit answer.
async fn reopen_after_a_silent_stop(
    resets_at: Option<i64>,
) -> (Core, Account, Worker, Value, Arc<Hung>) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nvendor_command_timeout_ms = 2000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let vendor = Hung::claude_exits_on_eof(&mut core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "work", AccountClient::ClaudeCode, false).await;
    let mut worker = rests(&core, &mut owner, &project, &account, "worker").await;
    if resets_at.is_some() {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id, "overage":"unknown"}),
            )
            .await);
    }
    let terminal = &worker.terminal;
    let session = &worker.launch.session;
    hook(
        &mut worker.peer,
        terminal,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit", "session_id":session, "prompt":"Work"}),
    )
    .await;
    hook(
        &mut worker.peer,
        terminal,
        "StopFailure",
        json!({"hook_event_name":"StopFailure", "session_id":session, "error":"rate_limit"}),
    )
    .await;
    wait("Claude stops at its limit", || {
        (adapter(&core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    if let Some(reset) = resets_at {
        let payload = json!({"session_id":session, "rate_limits":{"five_hour":{
            "used_percentage":100, "resets_at":reset / 1000
        }}});
        worker
            .peer
            .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
                "terminal_id":terminal["id"], "generation":terminal["generation"],
                "source":"claude_statusline", "event":null, "payload":payload,
                "truncated":false, "payload_bytes":payload.to_string().len(),
            }}))
            .await;
        wait("the full window names its reset", || {
            let state = adapter(&core, terminal)?;
            (state["binding"]["limit"]["resets_at"] == timestamp(reset)).then_some(())
        })
        .await;
    }
    idle(&core, &mut worker.peer, terminal, &worker.launch).await;
    assert_stopped(&close(&mut owner).await, &[&worker]);
    let saved = {
        let store = core.service().store_handle().unwrap();
        store.lock().unwrap().restore_list().unwrap().unwrap()
    };
    assert_eq!(saved.roles.len(), 1, "{saved:?}");
    let stop = saved.roles[0].limit.as_ref().unwrap();
    assert_eq!(stop.resets_at, resets_at.map(timestamp), "{saved:?}");

    // Before reopening, the retained stop is the only information about quota.
    under_lock(&core, || {
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
    });
    if resets_at.is_none() {
        store_program_no(&core, &account, now());
    }
    vendor.holds.store(true, Ordering::Release);
    core.restart();
    let mut owner = core.owner().await;
    let restored = tokio::time::timeout(BOUND, async {
        loop {
            let restored = summary(&mut owner).await;
            if restored
                .as_array()
                .is_some_and(|lines| lines.iter().any(|line| line["role_id"] == worker.id))
            {
                break restored;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("waiting for the stopped worker's restore summary");
    (core, account, worker, restored, vendor)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_claude_stop_keeps_the_future_reset_in_the_restore_summary() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let reset = (now() / 1000 + 3600) * 1000;
    let (core, _, worker, restored, vendor) = reopen_after_a_silent_stop(Some(reset)).await;
    assert_eq!(restored[0]["state"], "waiting_limit", "{restored}");
    assert_eq!(restored[0]["resets_at"], timestamp(reset), "{restored}");
    assert!(terminal_generation(&core, &worker.terminal, 2).is_none());
    assert_no_launch(&core);
    vendor.release_silent.store(true, Ordering::Release);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_undated_claude_stop_can_restore_with_fresh_vendor_off_proof() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let (core, account, worker, restored, vendor) = reopen_after_a_silent_stop(None).await;
    assert_eq!(restored[0]["state"], "continued", "{restored}");
    assert_back_once(&core, &worker, &account);
    vendor.release_silent.store(true, Ordering::Release);
}
