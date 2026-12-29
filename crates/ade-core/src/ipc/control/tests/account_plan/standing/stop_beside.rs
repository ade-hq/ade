//! adehq takes an agent to an account where another one has stopped at the limit since the room was
//! asked for. That room is over: the account is asked, and without an answer nothing starts there.
use super::*;

/// Several looks at the tab and at the gates.
const LONG_ENOUGH: Duration = Duration::from_millis(1_500);

/// The other agent works in a project without a plan of accounts, so nothing moves it.
async fn beside(core: &Core, owner: &mut Client, account: &Account) -> (Value, Launch) {
    let project = core.project("another");
    core.launch(owner, &project, &account.id, "beside", "worker")
        .await
}

/// The account shows room, and then the other agent stops at the limit there.
async fn stops_after_room(
    core: &Core,
    account: &Account,
    (started, launch): (Value, Launch),
) -> Role {
    let asked_at = now();
    five_hour(core, account, (20, asked_at + FIVE_HOURS), asked_at);
    wait("the clock moves on", || (now() > asked_at).then_some(())).await;
    Role::reaches_its_limit(core, &started, launch).await
}

/// `refused` comes, or an agent begins. Nothing begins for a while after that either.
async fn starts_nothing(core: &Core, mut look: impl FnMut(), refused: impl Fn() -> bool) {
    let until = Instant::now() + BOUND;
    while !refused() {
        look();
        assert!(core.launches.try_recv().is_err(), "started on old room");
        assert!(Instant::now() < until, "adehq did not come to this start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for _ in 0..5 {
        look();
        tokio::time::sleep(LONG_ENOUGH / 5).await;
    }
    assert!(core.launches.try_recv().is_err(), "started on old room");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_after_the_reset_passes_no_stop_of_another_agent_on_old_room() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let other = beside(&core, &mut owner, &pair.first).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let _other = stops_after_room(&core, &pair.first, other).await;
    // The room that proves this agent's reset was asked for a minute before the other one stopped.
    let reset = now() - 30 * MINUTE;
    has_room_after(&core, &pair, &role, reset).await;
    starts_nothing(
        &core,
        || {},
        || traced(&core, "recovery.standing_restart_refused") > 0,
    )
    .await;
    assert!(
        terminal_generation(&core, &role.terminal, 1).is_some(),
        "the refused restart ended the agent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_to_the_preferred_account_passes_no_stop_on_old_room() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let other = beside(&core, &mut owner, &pair.first).await;
    let reset = now() / 1_000 * 1_000 + 6_000;
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let terminal = json!({"id": first["terminal"]["id"], "generation": 2});
    wait("the recorded window reset", || {
        (now() > reset).then_some(())
    })
    .await;
    let _other = stops_after_room(&core, &pair.first, other).await;
    report_idle(&mut peer, &terminal, &second).await;
    starts_nothing(
        &core,
        || check_gates(&core, &pair.project),
        || traced(&core, "account.return_refused") > 0,
    )
    .await;
    assert!(
        terminal_generation(&core, &terminal, 2).is_some(),
        "the refused return ended the agent"
    );
    assert!(pending_failback(&core, &first), "the return is still due");

    vendor.says(20, now() + FIVE_HOURS);
    let returned = wait("the return once there is room", || {
        check_gates(&core, &pair.project);
        core.launches.try_recv().ok()
    })
    .await;
    assert_resume(&returned, &pair.first, &second);
}

/// The computer starts again, the agent's own account is used up, and the next one of the plan had
/// room before another agent stopped there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_takes_no_other_account_on_room_from_before_a_stop() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (mut core, vendor, mut owner, pair, role, other) = before_a_restart(true).await;
    let _other = stops_after_room(&core, &pair.second, other).await;
    five_hour(&core, &pair.first, (100, now() + FIVE_HOURS), now());
    let first = vendor.asked_of(&pair.first);
    let asked = vendor.asked_of(&pair.second);
    drop(owner);
    core.restart();
    owner = core.owner().await;
    let until = Instant::now() + BOUND;
    let diagnose = || {
        if Instant::now() < until {
            return;
        }
        eprintln!(
            "get_usage before and after restart: {} {first} -> {}, {} {asked} -> {}",
            pair.first.id,
            vendor.asked_of(&pair.first),
            pair.second.id,
            vendor.asked_of(&pair.second),
        );
        let db = store(&core);
        let Ok(db) = db.try_lock() else {
            eprintln!("recovery store busy");
            return;
        };
        let id = role.id.as_str().unwrap();
        let terminal = role.terminal["id"].as_str().unwrap();
        let generation = db.generation(terminal, 1).unwrap().unwrap();
        let mark = db.recovery_mark(terminal, 1).unwrap();
        let adapter = db.claude_generation(terminal, 1).unwrap();
        let running = db.running_move(id).unwrap();
        eprintln!(
            "gen=1 end_reason={:?} ended_at={:?} stop={:?} at_limit={} gate_stop={:?} removed={:?} running_move={:?}",
            generation.end_reason,
            generation.ended_at,
            mark.stop,
            mark.at_limit,
            adapter.as_ref().and_then(|a| a.binding.gate_stop.as_ref()),
            adapter.as_ref().map(|a| a.removed_from_plan),
            running.as_ref().map(|m| (&m.move_id, m.state)),
        );
        for m in db.moves_of(terminal).unwrap() {
            eprintln!(
                "move={} gen={} trigger={:?} state={:?} failure={:?} created={} finished={:?}",
                m.move_id,
                m.generation,
                m.trigger,
                m.state,
                m.failure
                    .as_ref()
                    .map(|e| (&e.code, e.details.get("phase"))),
                m.created_at,
                m.finished_at,
            );
        }
        match db.episode_of(role.id.as_str().unwrap(), 1) {
            Ok(Some(row)) => eprintln!(
                "recovery state={:?} wait={:?} reason={:?} attempts={} account={:?}",
                row.state, row.wait_reason, row.reason, row.attempts, row.account_id,
            ),
            Ok(None) => eprintln!("no recovery episode for generation 1"),
            Err(error) => eprintln!("cannot read recovery episode: {error:?}"),
        }
    };
    starts_nothing(&core, diagnose, || vendor.asked_of(&pair.second) > asked).await;
    drop((owner, role));
}

/// The agent itself has not stopped at the limit. Another one has, on the same account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_its_own_account_sees_the_stop_of_another_agent() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (mut core, vendor, mut owner, pair, role, other) = before_a_restart(false).await;
    let _other = stops_after_room(&core, &pair.first, other).await;
    let asked = vendor.asked_of(&pair.first);
    vendor.silent.store(true, Ordering::SeqCst);
    drop(owner);
    core.restart();
    owner = core.owner().await;
    starts_nothing(&core, || {}, || vendor.asked_of(&pair.first) > asked).await;

    vendor.says(20, now() + FIVE_HOURS);
    vendor.silent.store(false, Ordering::SeqCst);
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
    drop(owner);
}

/// If the first account cannot show room, recovery can resume on the second account's own proof.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_moves_once_after_an_unreadable_answer_on_its_own_account() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (mut core, vendor, owner, pair, role, other) = before_a_restart(false).await;
    let _other = stops_after_room(&core, &pair.first, other).await;
    let asked = vendor.asked_of(&pair.first);
    vendor.silent.store(true, Ordering::SeqCst);
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    starts_nothing(&core, || {}, || vendor.asked_of(&pair.first) > asked).await;

    // No numbers were supplied, so the fake's pending usage request replies unreadable.
    vendor.silent.store(false, Ordering::SeqCst);
    assert_resume(&last_launch(&core), &pair.second, &role.launch);
    wait("the recovered generation is running", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    assert!(
        matches!(
            core.launches.recv_timeout(LONG_ENOUGH),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "recovery launched another process after the fallback"
    );

    let handle = core.service().store_handle().unwrap();
    let store = handle.lock().unwrap();
    let first = store.account(&pair.first.id).unwrap().unwrap();
    assert_eq!(
        first.limit_failure.map(|(why, _)| why),
        Some(crate::wire::usage::UsageNoneWhy::ClaudeOutputUnrecognised)
    );
    assert!(first.charges.evidence.program.is_none());
    assert!(!crate::control::consent::in_force(&store, &pair.project, &pair.first.id).unwrap());
}

/// An idle agent on the first account that comes back after a restart, and the one beside it on the
/// account that the case is about.
async fn before_a_restart(
    beside_the_second: bool,
) -> (Core, Arc<Vendor>, Client, Pair, Role, (Value, Launch)) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n\
         reading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.service().pty.test_queue_turn_gates();
    let account = if beside_the_second {
        &pair.second
    } else {
        &pair.first
    };
    let other = beside(&core, &mut owner, account).await;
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
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    idle(&core, &mut peer, &terminal, &launch).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(&mut owner, &role, "ade", &["reboot"], 0).await;
    (core, vendor, owner, pair, role, other)
}
