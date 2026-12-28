//! adehq takes an agent to an account where another one has stopped at the limit since the room was
//! asked for. That room is over: the account is asked, and without an answer nothing starts there.
use super::*;
use crate::probe_1108 as probe;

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
    if probe::account(&account.id) {
        probe::event(
            "case.seed_room",
            format_args!(
                "account={} asked_at={asked_at} used=20 reset={}",
                account.id,
                asked_at + FIVE_HOURS
            ),
        );
    }
    five_hour(core, account, (20, asked_at + FIVE_HOURS), asked_at);
    wait("the clock moves on", || (now() > asked_at).then_some(())).await;
    Role::reaches_its_limit(core, &started, launch).await
}

/// `refused` comes, or an agent begins. Nothing begins for a while after that either.
async fn starts_nothing(core: &Core, mut look: impl FnMut(), refused: impl Fn() -> bool) {
    // Observe the receive already made by each assertion.
    struct ObservedLaunches<'a> {
        receiver: &'a mpsc::Receiver<Launch>,
        trace: bool,
    }
    impl ObservedLaunches<'_> {
        fn try_recv(&self) -> Result<Launch, mpsc::TryRecvError> {
            self.receiver.try_recv().inspect(|launch| {
                if self.trace {
                    probe::event(
                        "case.unexpected_queue_record",
                        format_args!("pid={}", launch.pid),
                    );
                }
            })
        }
    }
    struct ObservedCore<'a> {
        launches: ObservedLaunches<'a>,
    }
    let trace = probe::fixture(core.root.path());
    let core = ObservedCore {
        launches: ObservedLaunches {
            receiver: &core.launches,
            trace,
        },
    };
    let until = Instant::now() + BOUND;
    while !refused() {
        look();
        assert!(core.launches.try_recv().is_err(), "started on old room");
        assert!(Instant::now() < until, "adehq did not come to this start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if trace {
        probe::event("case.question_seen", format_args!("enter_final_wait=true"));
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
    let asked = vendor.asked_of(&pair.second);
    drop(owner);
    core.restart();
    owner = core.owner().await;
    starts_nothing(&core, || {}, || vendor.asked_of(&pair.second) > asked).await;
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
    probe::arm(
        core.root.path(),
        [
            (&pair.first.id, &pair.first.home),
            (&pair.second.id, &pair.second.home),
        ],
    );
    probe::event(
        "case.roles",
        format_args!(
            "worker_role={} worker_terminal={} worker_pid={} beside_role={} beside_terminal={} beside_pid={} first={} second={} generation=1",
            role.id,
            role.terminal["id"],
            role.launch.pid,
            other.0["role"]["id"],
            other.0["terminal"]["id"],
            other.1.pid,
            pair.first.id,
            pair.second.id
        ),
    );
    let _other = stops_after_room(&core, &pair.first, other).await;
    let asked = vendor.asked_of(&pair.first);
    probe::event("case.restart", format_args!("questions_before={asked}"));
    drop(owner);
    core.restart();
    owner = core.owner().await;
    starts_nothing(&core, || {}, || vendor.asked_of(&pair.first) > asked).await;

    probe::event("case.allow_answer", format_args!("used=20"));
    vendor.says(20, now() + FIVE_HOURS);
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
    drop(owner);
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
