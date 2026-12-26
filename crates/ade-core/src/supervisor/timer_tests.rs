//! The timers of the core (`supervise`): one pass at a time, and no way out of it stops the timer.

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
