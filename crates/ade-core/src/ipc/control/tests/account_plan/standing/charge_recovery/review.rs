use super::*;

const NOTICE: &str = "notifications.recovery_waiting_for_charges";

fn account_wait_started(core: &Core, account: &Account) -> i64 {
    core.db()
        .query_row(
            "SELECT json_extract(extra_charge_evidence, '$.recovery_wait.started_at')
             FROM accounts WHERE id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap()
}

fn age_account_wait(core: &Core, account: &Account) {
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
             '$.recovery_wait.started_at', ?2) WHERE id = ?1",
            params![account.id, now() - 31 * MINUTE],
        )
        .unwrap();
}

fn due_episode(core: &Core, id: &str) {
    core.db()
        .execute(
            "UPDATE recovery_episodes SET due_at = ?2 WHERE id = ?1",
            params![id, now() - 1],
        )
        .unwrap();
}

fn episode(core: &Core, started: &Value) -> crate::store::Episode {
    let id = started["role"]["id"].as_str().unwrap();
    let result = store(core).lock().unwrap().episode_of(id, 1);
    result.unwrap().expect("the stopped agent has a recovery")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_repeat_reaches_the_program_after_the_default_reader_interval() {
    if !require_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nvendor_command_timeout_ms = 6000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (mut core, vendor, mut owner, pair) = with_pair(core).await;
    recovery_repo(&core);
    vendor.updated.store(true, Ordering::SeqCst);
    vendor.says(30, now() + 60 * MINUTE);
    let account = &pair.first;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, account, "unknown").await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    vendor.silent.store(true, Ordering::SeqCst);
    let before = vendor.asked_of(account);
    core.restart();
    let _owner = core.owner().await;
    let service = core.service();
    let first = tokio::task::spawn_blocking(move || crate::supervisor::duty::tick(&service));
    wait("the first question at the stand-in", || {
        (vendor.asked_of(account) == before + 1).then_some(())
    })
    .await;
    // The first question takes longer than a recovery tick and ends without usable figures.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    *vendor.five_hour.lock().unwrap() = None;
    vendor.silent.store(false, Ordering::SeqCst);
    first.await.unwrap();
    assert!(core.service().accounts.folders.wait_idle(BOUND));
    let waiting = waiting_role(&core, &started);
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "the stand-in received the first question"
    );

    let next = waiting.due_at.expect("the first repeat has a due time");
    let shift = next - now() + 100;
    let db = core.db();
    // Advance the wait and the reader's floor by the same amount.
    db.execute(
        "UPDATE account_readings SET read_at = read_at - ?2 WHERE account_id = ?1",
        params![account.id, shift],
    )
    .unwrap();
    db.execute(
        "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
         '$.recovery_wait.next_at', ?2) WHERE id = ?1",
        params![account.id, next - shift],
    )
    .unwrap();
    db.execute(
        "UPDATE recovery_episodes SET due_at = ?2 WHERE id = ?1",
        params![waiting.id, next - shift],
    )
    .unwrap();
    vendor.says(30, now() + 60 * MINUTE);
    look(&core);
    assert_eq!(
        vendor.asked_of(account),
        before + 2,
        "the first scheduled repeat reaches the stand-in program"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_wait_after_switching_off_the_last_waiter_gets_its_own_minute() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (old, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "old").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &old);
    let mut owner = core.owner().await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":waiting.role_id, "on_reboot":false, "on_reset":false, "on_crash":false,
                "authority":"ade", "expect_revision":waiting.revision,
            }),
        )
        .await);
    age_account_wait(&core, account);

    know_charges(&mut owner, account, "none").await;
    let (new, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "new").await;
    let held = hold(&core, &pair.project, account).await;
    know_charges(&mut owner, account, "unknown").await;
    let before = vendor.asked_of(account);
    restart_and_look(&mut core).await;
    assert_eq!(
        traced(&core, NOTICE),
        0,
        "the old wait cannot send an immediate notice"
    );
    let blocked = episode(&core, &new);
    assert_eq!(blocked.wait_reason.as_deref(), Some("account_held"));
    let until = parse_limit_timestamp(held["until"].as_str().unwrap()).unwrap();
    assert_eq!(blocked.wait_due_at, Some(until));
    assert_eq!(
        vendor.asked_of(account),
        before,
        "a held account is not questioned"
    );
    lift(&core, &pair.project, &held).await;
    look(&core);
    waiting_role(&core, &new);
    assert_eq!(vendor.asked_of(account), before + 1);
    let (asked_at, next_at) = next_look(&core, account);
    assert_eq!(
        next_at - asked_at,
        MINUTE,
        "the new wait has its own first minute"
    );
    assert_eq!(traced(&core, NOTICE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_episode_gets_a_new_charge_schedule_after_its_limit_wait() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let first = waiting_role(&core, &started);
    age_account_wait(&core, account);
    let old = account_wait_started(&core, account);

    let mut owner = core.owner().await;
    let last_read = parse_limit_timestamp(stored(&core, account)["read_at"].as_str().unwrap())
        .expect("the first program reading has a timestamp");
    let reset = now() + 60 * MINUTE;
    account.reading(&core, 100, reset);
    know_charges(&mut owner, account, "none").await;
    due_episode(&core, &first.id);
    look(&core);
    let blocked = episode(&core, &started);
    assert_eq!(blocked.wait_reason.as_deref(), Some("limit"));

    // The limit clears on a reading that does not supersede the last program answer.
    account.reading_at(&core, 30, now() + 60 * MINUTE, last_read - 1);
    know_charges(&mut owner, account, "unknown").await;
    move_due_look_into_the_past(&core, account, 1);
    due_episode(&core, &first.id);
    let before = vendor.asked_of(account);
    look(&core);
    assert_eq!(waiting_role(&core, &started).id, first.id);
    assert_eq!(vendor.asked_of(account), before + 1);
    assert!(
        account_wait_started(&core, account) > old,
        "a limit ends the earlier charge wait"
    );
    let (asked_at, next_at) = next_look(&core, account);
    assert_eq!(next_at - asked_at, MINUTE);
    assert_eq!(traced(&core, NOTICE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_charge_answer_does_not_replace_a_reached_limit_reason() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let initial = waiting_role(&core, &started);
    let reset = now() + 60 * MINUTE;
    account.reading(&core, 100, reset);
    let before = vendor.asked_of(account);
    due_episode(&core, &initial.id);
    look(&core);
    let waiting = episode(&core, &started);
    assert_eq!(
        waiting.wait_reason.as_deref(),
        Some("limit"),
        "the reached limit names its own reason"
    );
    assert_eq!(waiting.wait_due_at, Some(reset));
    assert_eq!(vendor.asked_of(account), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_charge_notice_ignores_a_removed_project_and_opens_the_live_agent() {
    if !require_probe() {
        return;
    }
    let (mut core, _, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let live_project = core.project("live");
    recovery_repo_in(&core, "live");
    plan(&core, &live_project, &[(account, None)], &[], false);
    let (old, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "old").await;
    let (live, launch) = core
        .launch(
            &mut owner,
            &live_project,
            &account.id,
            "live-agent",
            "worker",
        )
        .await;
    let terminal = &live["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    recover_after_reboot(&mut owner, &live).await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let old_wait = waiting_role(&core, &old);
    let live_wait = waiting_role(&core, &live);
    core.db()
        .execute(
            "UPDATE recovery_episodes SET opened_at = ?2, due_at = ?3 WHERE id = ?1",
            params![old_wait.id, live_wait.opened_at - 1, now() + MINUTE],
        )
        .unwrap();
    let mut owner = core.owner().await;
    ok(&owner
        .mutation(
            "project.remove",
            json!({"project_id":pair.project}),
            Uuid::now_v7(),
        )
        .await);
    assert_eq!(episode(&core, &old).wait_reason.as_deref(), Some(WAIT));
    let service = core.service();
    let paths = service.platform.paths.as_ref();
    crate::lan::records::save_json(
        paths,
        &paths.dirs().state.join("ui-settings.json"),
        &json!({"language":"en"}),
    )
    .unwrap();
    service.notifications.test_capture(&service);
    age_account_wait(&core, account);
    look(&core);
    let notices = service.notifications.test_desktop_notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0].title, "live-agent, live",
        "a removed project contributes no waiter"
    );
    assert_eq!(
        notices[0].address,
        Some(format!(
            "?project={live_project}&tab=worktree&terminal={}",
            live_wait.terminal_id
        )),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_charge_wait_pauses_the_deadline_for_an_integrated_duty() {
    if !require_probe() {
        return;
    }
    let (mut core, _, mut owner, pair) = claude_wait_scene().await;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, &pair.first, "unknown").await;
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &started);
    let db = core.db();
    db.execute(
        "UPDATE role_recovery SET authority = 'duty' WHERE role_id = ?1",
        [&waiting.role_id],
    )
    .unwrap();
    db.execute(
        "UPDATE recovery_episodes SET deadline_at = ?2 WHERE id = ?1",
        params![waiting.id, now() - 1],
    )
    .unwrap();
    look(&core);
    let still_waits = episode(&core, &started);
    assert_eq!(
        still_waits.state,
        crate::store::EpisodeState::Waiting,
        "the duty keeps waiting past the ordinary deadline"
    );
    assert_eq!(still_waits.wait_reason.as_deref(), Some(WAIT));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_charge_schedule_does_not_age_a_new_waiting_episode() {
    if !require_probe() {
        return;
    }
    let (mut core, _, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (first, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "first").await;
    let (second, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "second").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let first = waiting_role(&core, &first);
    let second_wait = waiting_role(&core, &second);
    age_account_wait(&core, account);
    core.db().execute(
        "UPDATE recovery_episodes SET wait_reason = 'limit', wait_started_at = NULL WHERE id = ?1",
        [&second_wait.id],
    ).unwrap();
    due_episode(&core, &second_wait.id);
    let before = now();
    look(&core);
    let second = waiting_role(&core, &second);
    assert_ne!(second.id, first.id);
    assert!(
        second.wait_started_at.is_some_and(|at| at >= before),
        "the second role has just begun waiting"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_charge_wait_entered_after_an_ordinary_read_does_not_revive_an_old_notice() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (old, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "old").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let old = waiting_role(&core, &old);
    let mut owner = core.owner().await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":old.role_id, "on_reboot":false, "on_reset":false, "on_crash":false,
                "authority":"ade", "expect_revision":old.revision,
            }),
        )
        .await);
    age_account_wait(&core, account);

    know_charges(&mut owner, account, "none").await;
    let (new, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "new").await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    core.restart();
    let mut owner = core.owner().await;
    let before = vendor.asked_of(account);
    vendor.silent.store(true, Ordering::SeqCst);
    let service = core.service();
    let run = tokio::task::spawn_blocking(move || crate::supervisor::duty::tick(&service));
    wait("the ordinary limit question at the program", || {
        (vendor.asked_of(account) == before + 1).then_some(())
    })
    .await;
    know_charges(&mut owner, account, "unknown").await;
    let changed = now();
    vendor.silent.store(false, Ordering::SeqCst);
    run.await.unwrap();

    waiting_role(&core, &new);
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "the ordinary reading was the only question"
    );
    assert_eq!(
        traced(&core, NOTICE),
        0,
        "an old account record cannot send a notice for a new wait"
    );
    assert!(account_wait_started(&core, account) >= changed);
    let (asked_at, next_at) = next_look(&core, account);
    assert_eq!(asked_at, 0);
    assert_eq!(next_at - account_wait_started(&core, account), MINUTE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_status_line_does_not_skip_the_waiting_roles_charge_question() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (stopped, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "stopped").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &stopped);
    let mut owner = core.owner().await;
    know_charges(&mut owner, account, "none").await;
    let (started, launch) = core
        .launch(&mut owner, &pair.project, &account.id, "reporter", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut live = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let reading = stored(&core, account);
    let last_read = parse_limit_timestamp(reading["read_at"].as_str().unwrap()).unwrap();
    live.reports("UserPromptSubmit", json!({"prompt":"Check the build"}))
        .await;
    live.reports("Stop", json!({"background_tasks":[]})).await;
    let shown = json!({
        "session_id": live.launch.session, "prompt_id": "charge-wait-turn",
        "rate_limits": {"five_hour": {"used_percentage": 21, "resets_at": now() / 1000 + 3600}}
    });
    live.peer
        .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
            "terminal_id":live.terminal["id"], "generation":live.terminal["generation"],
            "source":"claude_statusline", "event":null, "payload":shown, "truncated":false,
            "payload_bytes":shown.to_string().len()
        }}))
        .await;
    wait("a newer reading from the live session", || {
        let stored = stored(&core, account);
        let at = stored["read_at"].as_str().and_then(parse_limit_timestamp)?;
        (stored["source"] == "claude_statusline" && at > last_read).then_some(())
    })
    .await;
    idle(&core, &mut live.peer, &live.terminal, &live.launch).await;
    know_charges(&mut owner, account, "unknown").await;
    move_due_look_into_the_past(&core, account, 1);
    let before = vendor.asked_of(account);
    look(&core);
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "a real status report cannot answer the waiting roles' charge question"
    );
    assert_eq!(waiting_role(&core, &stopped).id, waiting.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_claude_folder_does_not_consume_the_charge_retry() {
    if !require_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\nvendor_command_timeout_ms = 6000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (mut core, vendor, mut owner, pair) = with_pair(core).await;
    recovery_repo(&core);
    vendor.updated.store(true, Ordering::SeqCst);
    vendor.says(30, now() + 60 * MINUTE);
    let account = &pair.first;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &started);
    let (previous_question, _) = next_look(&core, account);
    assert!(previous_question > 0);

    let service = core.service();
    let id = account.id.clone();
    let before = vendor.asked_of(account);
    vendor.silent.store(true, Ordering::SeqCst);
    let read = tokio::task::spawn_blocking(move || service.read_account_limits(&id));
    wait(
        "the ordinary reader reaches the stand-in and holds the home",
        || (vendor.asked_of(account) == before + 1).then_some(()),
    )
    .await;
    read.await.unwrap().unwrap();
    let finished = now();
    wait("the ordinary reader's one-millisecond floor passes", || {
        (now() > finished + 1).then_some(())
    })
    .await;

    move_due_look_into_the_past(&core, account, 1);
    let began = now();
    look(&core);
    let ended = now();
    vendor.silent.store(false, Ordering::SeqCst);
    assert!(core.service().accounts.folders.wait_idle(BOUND));
    assert_eq!(vendor.asked_of(account), before + 1);
    let (asked_at, next_at) = next_look(&core, account);
    assert_eq!(
        asked_at, previous_question,
        "the busy home sent no charge question"
    );
    assert!((began + MINUTE..=ended + MINUTE).contains(&next_at));
    assert_eq!(waiting_role(&core, &started).id, waiting.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_server_that_never_initializes_still_sends_one_wait_notice() {
    let (mut core, account, started, _) = codex_reboot_scene().await;
    let unfinished = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&unfinished);
    let program = core.root.path().join("bin/codex");
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
            } else if args.last().is_some_and(|arg| arg == "app-server")
                && protocol_line(&ctx, &mut Vec::new())
                    .is_some_and(|request| request["method"] == "initialize")
            {
                observed.fetch_add(1, Ordering::SeqCst);
                // The server exits before it can receive a limits request.
            }
        }),
    );
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &started);
    assert_eq!(next_look(&core, &account).0, 0);
    assert_eq!(traced(&core, NOTICE), 0);
    age_account_wait(&core, &account);

    for notices in [1, 1] {
        let before = unfinished.load(Ordering::SeqCst);
        account.reading_at(&core, 20, now() + 60 * MINUTE, now() - 2 * MINUTE);
        move_due_look_into_the_past(&core, &account, 1);
        core.db()
            .execute(
                "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
                    '$.recovery_wait.floor_until', NULL) WHERE id = ?1",
                [&account.id],
            )
            .unwrap();
        look(&core);
        assert_eq!(unfinished.load(Ordering::SeqCst), before + 1);
        assert_eq!(next_look(&core, &account).0, 0);
        assert_eq!(
            traced(&core, NOTICE),
            notices,
            "one notice after half an hour even if no charge question could be sent"
        );
        assert_eq!(waiting_role(&core, &started).id, waiting.id);
    }
}

/// The held charge read covers the recovery that asked for it. A process that crashes while
/// that read is on its way has to get its own payer answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_arrives_during_a_charge_read_asks_for_its_own_payer() {
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        ade_platform::fixture_fs::left_out(
            "only macOS scopes payer answers, since its sign-in is in the keychain",
        );
        return;
    }
    let (core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    vendor.crash_on_exit.store(true, Ordering::SeqCst);
    let mut roles = Vec::new();
    for key in ["first", "late"] {
        let (started, launch) = core
            .launch(&mut owner, &pair.project, &account.id, key, "worker")
            .await;
        let terminal = &started["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        ok(&owner
            .req(
                "role.recovery.set",
                json!({
                    "role_id": started["role"]["id"], "on_reboot": false, "on_reset": false,
                    "on_crash": true, "authority": "ade", "expect_revision": 0,
                }),
            )
            .await);
        roles.push((started, peer));
    }
    let first = &roles[0].0["terminal"];
    let late = &roles[1].0["terminal"];
    let late_role = roles[1].0["role"]["id"].as_str().unwrap();
    let crash = |terminal: &Value| {
        core.service()
            .pty
            .test_type(terminal["id"].as_str().unwrap(), b"exit\r");
    };
    let ended = |terminal: &Value| {
        core.db()
            .query_row(
                "SELECT ended_at FROM generations WHERE terminal_id = ?1 AND n = 1",
                [terminal["id"].as_str().unwrap()],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    };

    know_charges(&mut owner, account, "unknown").await;
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), false);
    vendor.silent.store(true, Ordering::SeqCst);
    let before = vendor.asked_of(account);
    crash(first);
    wait("the first process to crash", || ended(first)).await;

    let service = core.service();
    service.recovery.ended();
    let first_look = tokio::task::spawn_blocking(move || crate::supervisor::duty::tick(&service));
    wait("the held charge question", || {
        (vendor.asked_of(account) == before + 1).then_some(())
    })
    .await;
    assert!(
        store(&core)
            .lock()
            .unwrap()
            .open_episode(late_role)
            .unwrap()
            .is_none()
    );
    crash(late);
    wait("the late process to crash during the question", || {
        ended(late)
    })
    .await;
    vendor.silent.store(false, Ordering::SeqCst);
    first_look.await.unwrap();

    wait("the first recovery on the clean charge answer", || {
        terminal_generation(&core, first, 2)
    })
    .await;
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "the first recovery uses the charge question it asked"
    );
    assert!(terminal_generation(&core, late, 2).is_none());

    core.service().recovery.ended();
    look(&core);
    wait("the late recovery on its own payer answer", || {
        terminal_generation(&core, late, 2)
    })
    .await;
    assert_eq!(
        vendor.asked_of(account),
        before + 2,
        "the later recovery asks again while the first answer is fresh"
    );
    assert!(terminal_generation(&core, first, 3).is_none());
    assert!(terminal_generation(&core, late, 3).is_none());
}
