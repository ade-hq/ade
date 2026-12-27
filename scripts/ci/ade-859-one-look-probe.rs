// Hosted comparison fixture. Included in asked_once.rs on both checked-out heads.
struct OneLookStopTrace {
    trace: Arc<Trace>,
    from: usize,
}

impl OneLookStopTrace {
    fn new(core: &Core) -> Self {
        let trace = core.trace.clone();
        let from = trace.0.lock().unwrap().len();
        Self { trace, from }
    }
}

impl Drop for OneLookStopTrace {
    fn drop(&mut self) {
        for event in &self.trace.0.lock().unwrap()[self.from..] {
            if let Stage::Core(step) = event.stage {
                println!("ADE859_TRACE at_ms={} {step}", event.at.as_millis());
            }
        }
    }
}

fn commit_marker(core: &Core, id: &str) {
    let handle = core.service().store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let mut project = store.project(id).unwrap().unwrap();
    // Use the repository already modelled by the Git fixture on all three heads.
    project.name = "Saved before silent close".into();
    project.added_at = 1_798_300_800_000;
    project.updated_at = 1_798_300_800_001;
    store
        .apply(&[
            Change::PutProject(&project),
            Change::SetAgentMode {
                project: id,
                mode: AdapterAgentMode::Single,
            },
        ])
        .unwrap();
}

fn saved_marker(core: &Core, id: &str) -> (ProjectRecord, Option<AdapterAgentMode>) {
    let store = core.service().store_handle().unwrap();
    let store = store.lock().unwrap();
    (
        store.project(id).unwrap().expect("the committed project"),
        store.agent_mode(id).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_859_measure_a_close_during_the_one_look() {
    let reference = std::env::var("ADE_859_REFERENCE").unwrap();
    let (mut team, role, work) = stopped_beside_a_silent_client(false).await;

    // Keep the already-stopped worker's work, with no running lead to prepare for close.
    let stops = stop(&team.seat);
    ok(&team
        .owner
        .mutation("agent.stop", stops, Uuid::now_v7())
        .await);
    client_says(&team.pair.second, "open");
    within_the_hour("the one look", || asked(&team) > 1).await;
    assert_eq!(asked(&team), 2);

    let held_notice = work.told(&team.core);
    // Commit both fields while the second client question is in flight.
    let marker = team.pair.project.clone();
    commit_marker(&team.core, &marker);
    let (saved, mode) = saved_marker(&team.core, &marker);
    assert_eq!(saved.name, "Saved before silent close");
    assert_eq!(mode, Some(AdapterAgentMode::Single));
    let lifetime = team.core.lifetime.clone();
    let old = lifetime.running().unwrap().unwrap().process;
    let trace = OneLookStopTrace::new(&team.core);
    let home = team.pair.second.home.clone();

    let pid = wait("the silent client process", || {
        fs::read_to_string(home.join("ade859-open-pid"))
            .ok()?
            .parse::<u32>()
            .ok()
    })
    .await;
    let machine = team.core.machine.clone();
    let client = machine
        .identity_of(pid)
        .expect("the client is alive at close");
    let silence: u64 = std::env::var("ADE_859_SILENCE_SECS")
        .unwrap()
        .parse()
        .unwrap();
    let close = Instant::now();
    let release = close + Duration::from_secs(silence);
    let leaves = thread::spawn(move || {
        thread::sleep(release.saturating_duration_since(Instant::now()));
        assert_eq!(
            machine.identity_of(pid).as_ref(),
            Some(&client),
            "the same client is alive immediately before release"
        );
        let released = close.elapsed();
        fs::write(home.join("auth-method"), "claude.ai").unwrap();
        let deadline = Instant::now() + BOUND;
        while machine.identity_of(pid).as_ref() == Some(&client) {
            assert!(
                Instant::now() < deadline,
                "the silent client exited after release"
            );
            thread::sleep(Duration::from_millis(1));
        }
        (released, close.elapsed())
    });
    let prepared = team
        .owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&prepared)["failures"], json!([]), "{prepared}");
    let prepared_at = close.elapsed();
    let stopper = lifetime.clone();
    let mut stopping = tokio::task::spawn_blocking(move || {
        let stopped = stopper.stop(BOUND).unwrap();
        (stopped, close.elapsed())
    });
    let mut poll = tokio::time::interval(Duration::from_millis(50));
    let mut ready = None;
    let (stopped, ended) = loop {
        tokio::select! {
            biased;
            result = &mut stopping => break result.unwrap(),
            _ = poll.tick() => {
                if let Some(record) = lifetime.running().unwrap() {
                    assert_eq!(record.process, old, "the old core still owns the lock");
                    if record.phase == ade_platform::InstancePhase::Stopping {
                        let record = serde_json::to_value(record).unwrap();
                        if !record["shutdown_ready"].is_null() && ready.is_none() {
                            ready = Some(close.elapsed());
                            println!("ADE859_READY {}", record["shutdown_ready"]);
                        }
                    }
                }
            }
        }
    };
    let (released, client_ended) = leaves.join().unwrap();
    assert!(client_ended >= released);
    println!(
        "ADE859_SILENCE ref={reference} seconds={silence} client_pid={pid} alive_at_close=true alive_at_release=true client_ended_ms={}",
        client_ended.as_millis(),
    );
    let window = ready.unwrap_or(ended);
    println!(
        "ADE859_MEASURE ref={reference} seconds={silence} prepare_ms={} client_released_ms={} window_may_go_ms={} core_ended_ms={} result={stopped:?} ready={}",
        prepared_at.as_millis(),
        released.as_millis(),
        window.as_millis(),
        ended.as_millis(),
        ready.is_some(),
    );
    assert_eq!(stopped, Stopped::Graceful);
    assert!(lifetime.running().unwrap().is_none());
    let closed = if reference != "candidate" {
        "store.closed"
    } else {
        "store.close_unconfirmed"
    };
    {
        let events = trace.trace.0.lock().unwrap();
        let stop = &events[trace.from..];
        assert!(
            stop.iter()
                .any(|event| event.stage == Stage::Core("core.stopping"))
        );
        assert!(stop.iter().any(|event| event.stage == Stage::Core(closed)));
    }
    println!("ADE859_STORE ref={reference} seconds={silence} {closed}");
    drop(trace);

    let core = &mut team.core;
    core.thread.take().unwrap().join().unwrap().unwrap();
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let (service, thread) = Core::serve(
        core.machine.another_instance(),
        &bin,
        core.program_files.as_deref(),
        core.without_program_files,
        None,
    );
    core.service = service;
    core.thread = Some(thread);
    team.owner = core.owner().await;
    let (reopened, reopened_mode) = saved_marker(core, &marker);
    println!(
        "ADE859_REVALIDATED ref={reference} seconds={silence} before_state={:?} state={:?} before_updated_at={} updated_at={}",
        saved.state, reopened.state, saved.updated_at, reopened.updated_at,
    );
    assert_eq!(
        (
            &reopened.id,
            &reopened.key,
            &reopened.name,
            &reopened.path,
            &reopened.origin,
            reopened.added_at
        ),
        (
            &saved.id,
            &saved.key,
            &saved.name,
            &saved.path,
            &saved.origin,
            saved.added_at
        ),
        "the committed project fields survive reopening"
    );
    assert_eq!(reopened_mode, mode, "the committed mode survives reopening");
    let integrity: String = core
        .db()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(work.told(core).starts_with(&held_notice));
    within_the_hour("the last notice, or a third question", || {
        traced(&team.core, ASKED_LAST) > 0 || asked(&team) > 2
    })
    .await;
    tokio::time::sleep(PAST_THE_LOOK).await;
    stays_down(&team, &role, &work);
    assert_eq!(asked(&team), 2);
    let notices = work.told(&team.core);
    println!(
        "ADE859_REOPEN ref={reference} seconds={silence} saved_project_and_mode=equal integrity=ok questions=2 notice={}",
        notices[1].1
    );
}
