
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_recovery_looks_again_after_the_gate_releases_the_stop() {
    use std::time::{Duration, Instant};

    struct Release(std::sync::Arc<crate::pty::tests_hook::Gate>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    crate::ipc::control::tests::account_plan::all_accounts::works_on_all(&core, &pair.project);
    recovers(&core, &mut owner, &worker, true).await;
    let terminal = worker.started["terminal"]["id"].as_str().unwrap();
    let role = worker.started["role"]["id"].as_str().unwrap();
    let service = core.service();
    let release = Release(service.pty.park_first_look_gate_of(terminal));
    pair.second.reading(&core, 100, now() + 2 * HOUR);
    pair.first.reading(&core, 100, now() + 3 * HOUR);
    let enforcement = tokio::task::spawn_blocking({
        let service = service.clone();
        move || {
            service
                .pty
                .test_enforce_gate_scope(&service, GateScope::Project(pair.project));
        }
    });

    assert!(
        release.0.parks_within(BOUND),
        "the account gate did not hold the stop after publishing its end"
    );
    stopped(&core, &worker.started["terminal"]).await;
    let episode = || {
        core.db()
            .query_row(
                "SELECT count(*), max(wait_reason) FROM recovery_episodes
                 WHERE role_id = ?1 AND closed_at IS NULL",
                [role],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .unwrap()
    };
    assert!(service.pty.gate_moves(terminal), "GateMove must own the stop");
    let passes = service.recovery.passes_begun();
    println!("FIRST_LOOK manual_tick at={} terminal={terminal} owner=GateMove", now());
    crate::supervisor::duty::tick(&service);
    println!(
        "FIRST_LOOK manual_tick_returned at={} passes_before={passes} passes_now={}",
        now(),
        service.recovery.passes_begun(),
    );
    let deferred = wait("a scan to defer while the gate owns the stop", || {
        let count = service.recovery.first_look_gate_deferrals();
        (count > 0).then_some(count)
    })
    .await;
    assert_eq!(episode(), (0, None), "a scan opened the episode under GateMove");
    assert!(service.pty.gate_moves(terminal), "the gate was released before the scan");

    let released_at = Instant::now();
    let observation = Duration::from_secs(4);
    println!(
        "FIRST_LOOK release at={} terminal={terminal} deferred={deferred} period_ms={} bound_ms={}",
        now(),
        service.recovery.tick_ms,
        observation.as_millis(),
    );
    drop(release);
    // From here only the supervisor's normal recovery timer drives the writer.
    let result = tokio::time::timeout(observation, waits_for(&core, "limit")).await;
    let current = episode();
    println!(
        "FIRST_LOOK after_release at={} elapsed_ms={} gate_owns_stop={} passes={} episode={current:?}",
        now(),
        released_at.elapsed().as_millis(),
        service.pty.gate_moves(terminal),
        service.recovery.passes_begun(),
    );
    assert!(result.is_ok(), "recovery made no first look within four seconds of release");
    enforcement.await.unwrap();
}
