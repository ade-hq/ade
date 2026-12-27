
/// Probe only: what a stop beside a question leaves in the store, and when the next core asks and
/// starts. `late`: the plan is named that long after the stop was asked for. `None`: only when the
/// store is closed.
async fn measured_next(what: &str, late: Option<Duration>) {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let on = (pair.project.as_str(), &pair.first);
    let _role = idle_role(&core, &mut owner, on, "worker", &["reboot"]).await;
    client.leaves(&core);
    client.silent.store(true, Ordering::SeqCst);
    let before = client.asked.load(Ordering::SeqCst);
    let change = |db: &Connection| figures(db, &pair.first, reset, 3 * MINUTE);
    owner = restarts_after(&mut core, change).await;
    wait("the question", || {
        (client.asked.load(Ordering::SeqCst) > before).then_some(())
    })
    .await;
    client.goes.store(true, Ordering::SeqCst);
    let saved = core.db().path().unwrap().to_owned();
    let closed =
        |core: &Core| traced(core, "store.closed") + traced(core, "store.close_unconfirmed");
    let earlier = closed(&core);
    let asked = Instant::now();
    let _ = core.lifetime.stop_in_order(Duration::ZERO);
    if let Some(late) = late {
        tokio::time::sleep(late).await;
        client.silent.store(false, Ordering::SeqCst);
    }
    let long = Duration::from_secs(45);
    while closed(&core) == earlier && asked.elapsed() < long {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let store = asked.elapsed().as_millis();
    client.silent.store(false, Ordering::SeqCst);
    drop(owner);
    core.thread.take().unwrap().join().unwrap().unwrap();
    let file = Connection::open(saved).unwrap();
    let row: String = file
        .query_row(
            "SELECT state || ', wait ' || coalesce(wait_reason, 'none') || ', due in '
                    || coalesce(due_at - ?1, 'none') || ' ms, attempts ' || attempts
             FROM recovery_episodes WHERE closed_at IS NULL",
            [now()],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "no open recovery".into());
    let sign_in: String = file
        .query_row(
            "SELECT json_extract(sign_in, '$.state') || ', reading '
                    || coalesce((?2 - read_at) || ' ms old', 'none')
             FROM accounts LEFT JOIN account_readings ON account_id = id WHERE id = ?1",
            params![pair.first.id, now()],
            |row| row.get(0),
        )
        .unwrap();
    println!("NEXT {what}: the store closed after {store} ms and keeps: {row}; {sign_in}");

    let questions = client.asked.load(Ordering::SeqCst);
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let settings = core.program_files.as_deref();
    let next = core.machine.another_instance();
    let (service, thread) = Core::serve(next, &bin, settings, false, None);
    core.service = service;
    core.thread = Some(thread);
    let opened = Instant::now();
    let _owner = core.owner().await;
    let (mut question, mut start) = (None, None);
    while start.is_none() && opened.elapsed() < Duration::from_secs(80) {
        if question.is_none() && client.asked.load(Ordering::SeqCst) > questions {
            question = Some(opened.elapsed().as_millis());
        }
        if core.launches.try_recv().is_ok() {
            start = Some(opened.elapsed().as_millis());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    println!(
        "NEXT {what}: the next core asked after {question:?} ms and started after {start:?} ms"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measured_next_silent() {
    measured_next("silent", None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measured_next_answered() {
    measured_next("answered after 300 ms", Some(Duration::from_millis(300))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measured_next_answered_late() {
    measured_next("answered after 3 s", Some(Duration::from_secs(3))).await;
}
