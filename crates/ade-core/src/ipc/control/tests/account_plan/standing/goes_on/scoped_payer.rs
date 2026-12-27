//! Recovery through the real writer on macOS. The fixtures have no Keychain entry.

use super::*;

fn questions(client: &Stays) -> usize {
    client.asked.load(Ordering::SeqCst) + client.status.load(Ordering::SeqCst)
}

fn crash(core: &Core, role: &Role) {
    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(terminal, b"exit\r");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_waiting_recoveries_share_one_question() {
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = with_pair(Core::start_fixture(
        FakeContainment::Cgroup,
        "",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    ))
    .await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    client.goes.store(true, Ordering::SeqCst);
    let on = (pair.project.as_str(), &pair.first);
    let mut roles = Vec::new();
    for i in 0..10 {
        roles.push(idle_role(&core, &mut owner, on, &format!("worker-{i}"), &["reboot"]).await);
    }
    let before = questions(&client);
    let restarting = std::time::Instant::now();
    let _owner = restarts_after(&mut core, |db| old_figures(db, &pair.first, reset)).await;
    let mut back = std::collections::BTreeSet::new();
    let mut first = None;
    let mut previous_pass = 0;
    for _ in 0..roles.len() {
        let (which, _) = comes_back(&core, &roles).await;
        assert!(back.insert(which), "role {which} came back twice");
        let pass = core.service().recovery.passes_begun();
        assert!(pass > previous_pass, "each return uses a later writer pass");
        previous_pass = pass;
        let elapsed = restarting.elapsed();
        let first = first.get_or_insert(elapsed);
        eprintln!(
            "ADE-1073 return={} role={} pass={} restart_ms={} since_first_ms={} questions={}",
            back.len(),
            which,
            pass,
            elapsed.as_millis(),
            (elapsed - *first).as_millis(),
            questions(&client) - before,
        );
    }
    assert_eq!(back.len(), 10);
    assert_eq!(
        questions(&client) - before,
        1,
        "the ten waiting starts share their question"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_arrives_after_the_question_asks_for_itself() {
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    client.goes.store(true, Ordering::SeqCst);
    let on = (pair.project.as_str(), &pair.first);
    let first = idle_role(&core, &mut owner, on, "first", &["crash"]).await;
    let late = idle_role(&core, &mut owner, on, "late", &["crash"]).await;
    under_lock(&core, || old_figures(&core.db(), &pair.first, reset));

    let before = questions(&client);
    let received = client.received.load(Ordering::SeqCst);
    client.silent.store(true, Ordering::SeqCst);
    crash(&core, &first);
    wait("the first payer question on the client's input", || {
        (client.received.load(Ordering::SeqCst) > received).then_some(())
    })
    .await;
    crash(&core, &late);
    wait("the late agent's generation to end", || {
        let terminal = late.terminal["id"].as_str().unwrap();
        core.db()
            .query_row(
                "SELECT ended_at FROM generations WHERE terminal_id = ?1 AND n = 1",
                [terminal],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
    })
    .await;
    client.silent.store(false, Ordering::SeqCst);
    comes_back(&core, &[first]).await;
    comes_back(&core, &[late]).await;
    assert_eq!(
        questions(&client) - before,
        2,
        "the late start needs its own question"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_answer_serves_one_recovery_when_the_keychain_cannot_be_read() {
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    client.goes.store(true, Ordering::SeqCst);
    let on = (pair.project.as_str(), &pair.first);
    let first = idle_role(&core, &mut owner, on, "first", &["crash"]).await;
    let second = idle_role(&core, &mut owner, on, "second", &["crash"]).await;
    under_lock(&core, || old_figures(&core.db(), &pair.first, reset));

    for (index, role) in [first, second].into_iter().enumerate() {
        let before = questions(&client);
        crash(&core, &role);
        comes_back(&core, &[role]).await;
        assert_eq!(
            questions(&client) - before,
            1,
            "one question for start {}",
            index + 1
        );
    }
}
