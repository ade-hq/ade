//! The timers of the core (`supervise`): one pass at a time, no way out of it stops the timer, and
//! after a pass that met a held database it rests.

use super::*;

/// Event: a pass waits for a database that another program holds, and later one panics.
#[tokio::test]
async fn a_timer_gathers_no_passes_and_goes_on_after_one_that_panics() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        ipc::default_limits(),
        super::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let service = Arc::new(service);
    let timer = Timer::default();
    let mut passes = JoinSet::new();

    let (let_go, held) = mpsc::channel::<()>();
    timer.pass(&mut passes, &service, move |_| {
        let _ = held.recv_timeout(BOUND);
    });
    for _ in 0..6 {
        timer.pass(&mut passes, &service, |_| panic!("a second pass"));
    }
    assert_eq!(passes.len(), 1, "passes wait behind the first");
    let_go.send(()).unwrap();
    passes.join_next().await.unwrap().unwrap();

    timer.pass(&mut passes, &service, |_| panic!("the pass of this case"));
    assert!(passes.join_next().await.unwrap().unwrap_err().is_panic());

    timer.pass(&mut passes, &service, |_| ());
    assert_eq!(passes.len(), 1, "the timer has stopped");
    passes.join_next().await.unwrap().unwrap();
}

/// Event: a backup program holds the database for some seconds, and a person presses a button
/// meanwhile. The mail beats twice a second.
#[tokio::test]
async fn a_timer_rests_after_a_pass_that_met_a_held_database() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        ipc::default_limits(),
        super::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let service = Arc::new(service);
    let file = scratch.path().join("held.sqlite3");
    let program = rusqlite::Connection::open(&file).unwrap();
    program
        .execute_batch("CREATE TABLE letters (id INTEGER); BEGIN IMMEDIATE;")
        .unwrap();
    let own = rusqlite::Connection::open(&file).unwrap();
    own.busy_timeout(Duration::ZERO).unwrap();
    let own = Arc::new(Mutex::new(own));
    let (began, passes_begun) = mpsc::channel::<Instant>();
    // As the core's passes do, it drops the cause of its error.
    let pass = || {
        let (own, began) = (own.clone(), began.clone());
        move |_: &Arc<Service>| {
            began.send(Instant::now()).unwrap();
            let _ = own
                .lock()
                .unwrap()
                .execute("INSERT INTO letters VALUES (1)", [])
                .map_err(StoreError::from);
        }
    };
    let timer = Timer::default();
    let mut passes = JoinSet::new();

    timer.pass(&mut passes, &service, pass());
    passes.join_next().await.unwrap().unwrap();
    let first = passes_begun.try_recv().unwrap();
    program.execute_batch("ROLLBACK;").unwrap();
    // The beats of the timer from here on.
    let second = loop {
        timer.pass(&mut passes, &service, pass());
        if let Some(ended) = passes.join_next().await {
            ended.unwrap();
            break passes_begun.try_recv().unwrap();
        }
        assert!(first.elapsed() < BOUND, "the timer has stopped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let rest = second.duration_since(first);
    assert!(rest >= Duration::from_secs(1), "rested for {rest:?}");

    // That pass was refused nothing, so the next beat begins one.
    timer.pass(&mut passes, &service, pass());
    assert_eq!(passes.len(), 1, "the timer rests without a held database");
    passes.join_next().await.unwrap().unwrap();
    let letters: i64 = program
        .query_row("SELECT count(*) FROM letters", [], |row| row.get(0))
        .unwrap();
    assert_eq!(letters, 2);
}
