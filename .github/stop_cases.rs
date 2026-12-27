
/// Fourteen agents at work, and the store held `rounds` times by somebody else from now on.
async fn held(rounds: u32, held: Duration) -> Core {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for n in 0..14 {
        let key = format!("worker{n}");
        core.launch(&mut owner, &pair.project, &pair.first.id, &key, "worker")
            .await;
    }
    // Only while it is held: a store that somebody still has does not close.
    let store = Arc::downgrade(&core.service().store_handle().unwrap());
    let (begins, begun) = mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..rounds {
            let Some(store) = store.upgrade() else {
                return;
            };
            let guard = store.lock().unwrap();
            let _ = begins.send(());
            std::thread::sleep(held);
            drop(guard);
            drop(store);
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    begun.recv().unwrap();
    core
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_the_store_is_held() {
    drop(held(1, Duration::from_secs(14)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_the_ends_queue() {
    drop(held(60, Duration::from_millis(2_500)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_a_restart_is_held() {
    held(1, Duration::from_secs(14)).await.restart();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_a_stop_that_is_not_held() {
    let core = held(1, Duration::from_millis(1)).await;
    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    println!("quiet stop: {}", core.stop_steps());
}
