
/// Probe only: how long a close takes, for the store and for the whole core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measured_closes() {
    for silent in [false, true, false, true, false, true] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
        let on = (pair.project.as_str(), &pair.first);
        let _role = idle_role(&core, &mut owner, on, "worker", &["reboot"]).await;
        client.leaves(&core);
        let (answer, release) = mpsc::channel::<()>();
        if silent {
            let (asked, question) = mpsc::sync_channel(1);
            *client.held_answer.lock().unwrap() = Some(HeldAnswer {
                home: pair.first.home.clone(),
                asked,
                release,
            });
            let change = |db: &Connection| figures(db, &pair.first, reset, 3 * MINUTE);
            owner = restarts_after(&mut core, change).await;
            question.recv_timeout(BOUND).expect("the client was asked");
        }
        client.goes.store(true, Ordering::SeqCst);
        let long = Duration::from_secs(40);
        let closed = |core: &Core| {
            traced(core, "store.closed") + traced(core, "store.close_unconfirmed")
        };
        let before = closed(&core);
        let asked = Instant::now();
        let _ = core.lifetime.stop_in_order(Duration::ZERO);
        while closed(&core) == before && asked.elapsed() < long {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let store = asked.elapsed().as_millis();
        drop(answer);
        while core.lifetime.running().unwrap().is_some() && asked.elapsed() < long {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let end = asked.elapsed().as_millis();
        println!("CLOSE silent client {silent}: the store after {store} ms, the core after {end} ms");
        drop(owner);
    }
}
