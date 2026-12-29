//! ADE-859: signalling a role and saving its end are independent. Its orderly end and drain
//! intent are one durable decision.
use rusqlite::OptionalExtension;

use super::*;

async fn running_role(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    key: &str,
    after: &[&str],
) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(owner, &role, "ade", after, 0).await;
    role
}

fn terminal_id(role: &Role) -> &str {
    role.terminal["id"].as_str().unwrap()
}

#[derive(Debug)]
struct StopObservation {
    hangup: bool,
    killed: bool,
    exited: bool,
}

impl StopObservation {
    fn closed(&self) -> bool {
        self.hangup && !self.killed && self.exited
    }
}

fn observe_stop(core: &Core, role: &Role) -> StopObservation {
    let tag = format!("{}:1", terminal_id(role));
    let (hangup, killed) = {
        let trace = core.trace.0.lock().unwrap();
        (
            trace
                .iter()
                .any(|event| event.tag == tag && event.stage == Stage::Hangup),
            trace
                .iter()
                .any(|event| event.tag == tag && event.stage == Stage::Kill),
        )
    };
    StopObservation {
        hangup,
        killed,
        exited: core.machine.identity_of(role.launch.pid).is_none(),
    }
}

fn saved_end(core: &Core, role: &Role) -> Option<String> {
    core.db()
        .query_row(
            "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1",
            [terminal_id(role)],
            |row| row.get(0),
        )
        .unwrap()
}

fn drain_at_limit(core: &Core, role: &Role) -> Option<bool> {
    core.db()
        .query_row(
            "SELECT at_limit FROM recovery_drains WHERE terminal_id = ?1 AND generation = 1",
            [terminal_id(role)],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

async fn resumes_once(core: &Core, account: &Account, roles: &[Role], crash: Option<&str>) {
    let mut pending: Vec<_> = roles.iter().collect();
    let mut peers = Vec::new();
    for _ in roles {
        let resumed = last_launch(core);
        let index = pending
            .iter()
            .position(|role| role.launch.session == resumed.session)
            .expect("each recovered session starts once");
        let role = pending.swap_remove(index);
        assert_resume(&resumed, account, &role.launch);
        let terminal = json!({"id": terminal_id(role), "generation": 2});
        peers.push(verified_claude(core, &terminal, &resumed, true).await);
        let (cause, attempts): (String, i64) = core.db()
            .query_row(
                "SELECT cause, attempts FROM recovery_episodes WHERE role_id = ?1 AND generation = 1",
                [role.id.as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let was_crash = crash == Some(terminal_id(role));
        assert_eq!(cause, if was_crash { "crash" } else { "reboot" });
        if was_crash {
            assert_eq!(attempts, 1);
        }
    }
    two_looks(core).await;
    assert_no_launch(core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_859_ten_agents_get_their_hangup_while_the_store_is_parked() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        WATCHES,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut roles = Vec::new();
    for index in 0..10 {
        let key = format!("worker-{index}");
        roles.push(running_role(&core, &mut owner, &pair, &key, &["reboot", "crash"]).await);
    }

    for role in &roles {
        assert!(core.machine.identity_of(role.launch.pid).is_some());
    }
    let (observations, stopped) = {
        let service = core.service();
        let (at_store, reached_store) = mpsc::channel();
        let (release_watcher, resume_watcher) = mpsc::channel();
        service
            .pty
            .pause_before_adapter_store(terminal_id(&roles[0]), move || {
                if at_store.send(()).is_ok() {
                    let _ = resume_watcher.recv_timeout(BOUND);
                }
            });
        reached_store
            .recv_timeout(BOUND)
            .expect("the first agent's watcher holds its lifecycle fence");
        service.pty.begin_stop();
        let store = service.store_handle().unwrap();
        let parked = store.lock().unwrap();
        release_watcher.send(()).unwrap();
        thread::scope(|scope| {
            let stop = scope.spawn(|| service.pty.stop_all(&service));
            let until = Instant::now() + Duration::from_secs(3);
            let observations = loop {
                let observations: Vec<_> = roles
                    .iter()
                    .map(|role| (terminal_id(role), observe_stop(&core, role)))
                    .collect();
                if observations.iter().all(|(_, observed)| observed.closed())
                    || Instant::now() >= until
                {
                    break observations;
                }
                thread::sleep(Duration::from_millis(10));
            };
            drop(parked);
            (observations, stop.join().unwrap())
        })
    };
    assert!(
        observations[0].1.hangup,
        "an agent whose watcher holds the lifecycle fence gets its hangup with the store parked: {observations:?}"
    );
    assert!(
        observations.iter().all(|(_, observed)| observed.closed()),
        "each agent gets its hangup and closes with the store parked: {observations:?}"
    );
    assert!(stopped);
    for role in &roles {
        assert_eq!(saved_end(&core, role).as_deref(), Some("core_stop"));
        assert_eq!(drain_at_limit(&core, role), Some(false));
    }

    core.restart();
    resumes_once(&core, &pair.first, &roles, None).await;
    assert_eq!(count(&core, "recovery_episodes WHERE cause = 'crash'"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_859_a_failed_note_rolls_back_its_end_and_the_role_recovers_once() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        WATCHES,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut roles = Vec::new();
    for key in ["failed", "first", "second"] {
        roles.push(running_role(&core, &mut owner, &pair, key, &["reboot", "crash"]).await);
    }

    let failed = terminal_id(&roles[0]);
    under_lock(&core, || {
        core.db()
            .execute_batch(&format!(
                "CREATE TRIGGER deny_one_drain BEFORE INSERT ON recovery_drains
             WHEN NEW.terminal_id = '{failed}'
             BEGIN SELECT RAISE(ABORT, 'ADE-859 injected drain failure'); END;"
            ))
            .unwrap();
    });
    let stopped = {
        let service = core.service();
        service.pty.begin_stop();
        service.pty.stop_all(&service)
    };
    for role in &roles {
        assert!(
            observe_stop(&core, role).closed(),
            "{} got its own hangup",
            terminal_id(role)
        );
    }
    assert_eq!(
        saved_end(&core, &roles[0]),
        None,
        "a refused drain cannot commit CoreStop"
    );
    assert!(!stopped, "a refused drain is a failed end");
    assert_eq!(drain_at_limit(&core, &roles[0]), None);
    for role in &roles[1..] {
        assert_eq!(saved_end(&core, role).as_deref(), Some("core_stop"));
        assert_eq!(drain_at_limit(&core, role), Some(false));
    }

    core.restart();
    // The fixture returns before startup reconciles open generations and publishes Ready.
    drop(core.owner().await);
    assert_eq!(saved_end(&core, &roles[0]).as_deref(), Some("core_crash"));
    resumes_once(&core, &pair.first, &roles, Some(failed)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_859_the_drain_keeps_the_limit_and_recovery_waits_for_reset() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        WATCHES,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.service().pty.test_queue_turn_gates();
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let mut role = Role::limited(&core, &mut owner, &pair, "limited").await;
    allow(&mut owner, &role, "ade", &["reboot", "reset", "crash"], 0).await;
    let reset = far_reset();
    let shown = json!({"session_id": role.launch.session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": reset / 1000}}});
    role.peer
        .send(&json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal_id(&role), "generation": 1, "source": "claude_statusline",
            "event": null, "payload": shown, "truncated": false,
            "payload_bytes": shown.to_string().len()
        }}))
        .await;
    wait("the agent's future reset", || {
        awaited(&core, &role).filter(|(at, _)| *at == reset / 1000 * 1000)
    })
    .await;

    {
        let service = core.service();
        service.pty.begin_stop();
        assert!(service.pty.stop_all(&service));
    }
    assert_eq!(saved_end(&core, &role).as_deref(), Some("core_stop"));
    assert_eq!(
        drain_at_limit(&core, &role),
        Some(true),
        "keep the limit before ending the adapter"
    );

    core.restart();
    wait("reset recovery waiting without an attempt", || {
        let row = core
            .db()
            .query_row(
                "SELECT cause, state, attempts, wait_due_at FROM recovery_episodes
             WHERE role_id = ?1 AND generation = 1",
                [role.id.as_str().unwrap()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .ok()?;
        (row.0 == "reset" && row.1 == "waiting" && row.2 == 0 && row.3.is_some_and(|at| at > now()))
            .then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_859_a_refused_drain_keeps_the_limit_until_one_recovery() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        WATCHES,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.service().pty.test_queue_turn_gates();
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let mut role = Role::limited(&core, &mut owner, &pair, "limited").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = far_reset() / 1000 * 1000;
    let shown = json!({"session_id": role.launch.session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": reset / 1000}}});
    role.peer
        .send(&json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal_id(&role), "generation": 1, "source": "claude_statusline",
            "event": null, "payload": shown, "truncated": false,
            "payload_bytes": shown.to_string().len()
        }}))
        .await;
    let kept_limit = || {
        let adapter = adapter(&core, &role.terminal)?;
        (adapter["binding"]["state"] == "at_limit"
            && adapter["binding"]["limit"]["resets_at"] == timestamp(reset))
        .then_some(())
    };
    wait("the agent's saved future reset", kept_limit).await;
    under_lock(&core, || {
        let terminal = terminal_id(&role);
        core.db()
            .execute_batch(&format!(
                "CREATE TRIGGER deny_one_drain BEFORE INSERT ON recovery_drains
                 WHEN NEW.terminal_id = '{terminal}' AND NEW.generation = 1
                 BEGIN SELECT RAISE(ABORT, 'ADE-859 injected drain failure'); END;"
            ))
            .unwrap();
    });

    {
        let service = core.service();
        service.pty.begin_stop();
        assert!(!service.pty.stop_all(&service));
    }
    assert!(observe_stop(&core, &role).closed());
    assert_eq!(saved_end(&core, &role), None);
    assert_eq!(drain_at_limit(&core, &role), None);
    assert_eq!(
        kept_limit(),
        Some(()),
        "rolling back the drain keeps the saved limit"
    );

    core.restart();
    drop(core.owner().await);
    assert_eq!(saved_end(&core, &role).as_deref(), Some("core_crash"));
    wait("reset recovery waiting for the original due time", || {
        let row: (String, String, i64, Option<i64>) = core
            .db()
            .query_row(
                "SELECT cause, state, attempts, wait_due_at FROM recovery_episodes
                 WHERE role_id = ?1 AND generation = 1",
                [role.id.as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .ok()?;
        (row.0 == "reset" && row.1 == "waiting" && row.2 == 0 && row.3 == Some(reset)).then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);

    let at = reset_comes(&core, reset);
    five_hour(&core, &pair.first, (2, at + 300 * MINUTE), at);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &role.launch);
    let terminal = json!({"id": terminal_id(&role), "generation": 2});
    let _peer = verified_claude(&core, &terminal, &resumed, true).await;
    two_looks(&core).await;
    assert_no_launch(&core);

    let mut owner = core.owner().await;
    let receipt = owner
        .mutation(
            "agent.stop",
            json!({"role_id": role.id, "expect_generation": 2, "grace_ms": 0}),
            Uuid::now_v7(),
        )
        .await;
    let stopped = ok(&receipt);
    assert_eq!(stopped["terminal"]["agent"]["state"], "ended");
    assert_eq!(stopped["role"]["state"], "ended");
}

async fn codex_drain_after_a_known_limit(good_end: bool) -> (bool, Value) {
    use std::io::Write as _;

    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "first").await;
    account.catalogue(&["gpt-6.2-sol"]);
    paid_sign_in::trust_hooks(&core, &account);
    account.reading(&core, 20, now() + 60 * MINUTE);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    let path = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let append = |kind, turn, error| {
        let event = json!({"type": "event_msg", "timestamp": timestamp(now()),
            "payload": {"type": kind, "turn_id": turn, "error": error}});
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{event}").unwrap();
    };
    append("task_started", "cut", Value::Null);
    append(
        "task_complete",
        "cut",
        json!({"codex_error_info": "usage_limit_exceeded"}),
    );
    wait("the live poll saved the limit before the next turn", || {
        let state = adapter(&core, terminal)?;
        let binding = &state["binding"];
        let since = crate::wire::accounts::parse_limit_timestamp(binding["state_since"].as_str()?)?;
        (binding["state"] == "at_limit" && since < now()).then_some(())
    })
    .await;

    let service = core.service();
    let id = terminal["id"].as_str().unwrap();
    service.pty.begin_stop();
    // Cross the lifecycle fence before writing anything the last live poll must not see.
    service.pty.pause_exit_monitor(id);
    append("task_started", "next", Value::Null);
    append(
        if good_end {
            "task_complete"
        } else {
            "turn_aborted"
        },
        "next",
        Value::Null,
    );
    assert!(service.pty.stop_all(&service));
    let (end, at_limit): (String, bool) = core
        .db()
        .query_row(
            "SELECT g.end_reason, d.at_limit FROM generations g JOIN recovery_drains d
           ON d.terminal_id = g.terminal_id AND d.generation = g.n
         WHERE g.terminal_id = ?1 AND g.n = 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(end, "core_stop");
    (at_limit, adapter(&core, terminal).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_orderly_drain_keeps_a_polled_limit_after_an_abort() {
    let (at_limit, state) = codex_drain_after_a_known_limit(false).await;
    assert_eq!(state["turn"]["end"]["outcome"], "interrupted");
    assert!(at_limit, "the final abort erased the live drain limit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_orderly_drain_clears_a_polled_limit_after_a_good_end() {
    let (at_limit, state) = codex_drain_after_a_known_limit(true).await;
    assert_eq!(state["turn"]["end"]["outcome"], "done");
    assert!(state["turn"]["done_at"].is_number());
    assert!(!at_limit, "a good end left a drain limit");
}
