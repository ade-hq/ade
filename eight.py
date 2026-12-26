# Eight agents come back: after a reset, and after a restart with the client of the limits held. Times only.
base = "crates/ade-core/src/ipc/control/tests/account_plan/standing/"
own = open(base + "stopped_work/own_stops.rs", encoding="utf-8", newline="").read()
i = own.index("pub(super) fn reset_comes("); j = own.index("\n}\n", i) + 3
comes = own[i:j].replace("pub(super) fn reset_comes(", "fn the_reset_comes(")
p = base + "goes_on.rs"
s = open(p, encoding="utf-8", newline="").read()
s += "\n" + comes + '''
async fn eight_come_back(round: usize, on_one: bool, by_reset: bool) {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let told = if by_reset { Told::Ago(0) } else { Told::Ago(MINUTE) };
    let client = Stays::install(&mut core, (30, now() + 300 * MINUTE), told);
    let mut roles = Vec::new();
    for number in 0..8 {
        let account = if on_one || number % 2 == 0 { &pair.first } else { &pair.second };
        let on = (pair.project.as_str(), account);
        let key = format!("agent-{number}");
        roles.push(idle_role(&core, &mut owner, on, &key, &["reboot", "reset"]).await);
    }
    let mut waiting_for = Vec::new();
    while let Ok(launch) = core.launches.try_recv() {
        waiting_for.push(launch.session);
    }
    assert!(waiting_for.is_empty(), "nobody starts before the scene");
    let (stamp, stamped) = mpsc::channel();
    let launches = std::mem::replace(&mut core.launches, mpsc::channel().1);
    std::thread::spawn(move || {
        while let Ok(launch) = launches.recv() {
            if stamp.send((std::time::Instant::now(), launch)).is_err() {
                return;
            }
        }
    });
    let begun;
    let _owner;
    if by_reset {
        under_lock(&core, || {
            let bound = "UPDATE accounts SET limit_ceiling_percent = 50";
            core.db().execute(bound, []).unwrap();
            pair.first.reading(&core, 60, reset);
            pair.second.reading(&core, 60, reset);
        });
        check_gates(&core, &pair.project);
        let until = std::time::Instant::now() + Duration::from_secs(60);
        let waiting = || {
            let count = "SELECT count(*) FROM recovery_episodes WHERE state = 'waiting'";
            core.db().query_row(count, [], |row| row.get::<_, i64>(0)).unwrap()
        };
        while waiting() < 8 {
            assert!(std::time::Instant::now() < until, "waiting for eight stopped agents");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        two_looks(&core).await;
        let asked = [&client.asked, &client.status];
        asked.map(|count| count.store(0, Ordering::SeqCst));
        client.leaves(&core);
        begun = std::time::Instant::now();
        the_reset_comes(&core, reset);
        if !has_a_probe() {
            // Claude Code is not asked for its limits here: the numbers come from a session.
            tokio::time::sleep(Duration::from_millis(500)).await;
            under_lock(&core, || {
                pair.first.reading(&core, 30, now() + 300 * MINUTE);
                pair.second.reading(&core, 30, now() + 300 * MINUTE);
                let due = "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'";
                core.db().execute(due, []).unwrap();
            });
        }
        _owner = owner;
    } else {
        let ago = if has_a_probe() { 3 * MINUTE } else { 0 };
        under_lock(&core, || {
            pair.first.reading(&core, 20, reset);
            pair.second.reading(&core, 20, reset);
        });
        client.leaves(&core);
        let mut at = None;
        let change = |db: &Connection| {
            figures(db, &pair.first, reset, ago);
            figures(db, &pair.second, reset, ago);
            at = Some(std::time::Instant::now());
        };
        _owner = restarts_after(&mut core, change).await;
        begun = at.unwrap();
    }
    let mut back = Vec::new();
    let mut peers = Vec::new();
    while back.len() < 8 && begun.elapsed() < Duration::from_secs(150) {
        let Ok((at, launch)) = stamped.try_recv() else {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        };
        back.push((at - begun).as_millis());
        let known = roles.iter().find(|role| role.launch.session == launch.session).unwrap();
        let mut terminal = known.terminal.clone();
        terminal["generation"] = json!(terminal["generation"].as_u64().unwrap() + 1);
        peers.push(verified_claude(&core, &terminal, &launch, true).await);
    }
    let asked = [&client.asked, &client.status].map(|count| count.load(Ordering::SeqCst));
    println!(
        "ran: EIGHT {} on {}, round {round}: {} back, first {:?}, last {:?}, all {back:?}, limits and status asked {asked:?}",
        if by_reset { "reset" } else { "restart" },
        if on_one { "one" } else { "two" },
        back.len(),
        back.first(),
        back.last(),
    );
    client.goes.store(true, Ordering::SeqCst);
    assert!(core.service().accounts.folders.wait_idle(BOUND));
    assert_eq!(back.len(), 8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eight_agents_come_back_in_time() {
    for round in 1..=20 {
        for by_reset in [true, false] {
            for on_one in [true, false] {
                eight_come_back(round, on_one, by_reset).await;
            }
        }
    }
}
'''
open(p, "w", encoding="utf-8", newline="").write(s)
