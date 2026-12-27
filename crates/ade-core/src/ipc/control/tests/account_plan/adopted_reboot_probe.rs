//! ADE-1074 negative proof. This module exists only on the probe branch.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_reboot_keeps_its_codex_thread_when_another_account_has_room() {
    adopted_reboot(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_reboot_keeps_its_codex_thread_without_another_account() {
    adopted_reboot(false).await;
}

async fn adopted_reboot(allow_other: bool) {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    pack_git(&core, true);
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let launches = fake_codex_with_hooks(&core, |_| {}, {
        let processes = Arc::downgrade(&processes);
        move |pid, _| {
            let processes = processes.upgrade().unwrap();
            let stamp = processes.live_stamp(pid).unwrap();
            processes
                .interactive
                .lock()
                .unwrap()
                .insert(pid, stamp.start);
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    let keep_prior_overflow = std::env::var_os("ADE_1074_KEEP_INITIAL_OVERFLOW").is_some();
    let other = if allow_other {
        let other = Account::create_codex(&mut owner, "alternate").await;
        other.catalogue(&["gpt-6.2-sol"]);
        other.reading(&core, 100, now() + FIVE_HOURS);
        Some(other)
    } else {
        None
    };
    if let Some(other) = other.as_ref().filter(|_| keep_prior_overflow) {
        plan(&core, &project, &[(other, None)], &[&account], true);
    } else {
        plan(&core, &project, &[(&account, None)], &[], true);
    }
    let response = start(&mut owner, &project, "worker").await;
    let started = ok(&response);
    assert_account(started, &account);
    let before = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        before.env.get(OsStr::new("CODEX_HOME")),
        Some(account.home.as_os_str())
    );
    assert!(before.env.get(OsStr::new("CODEX_SQLITE_HOME")).is_none());
    write_codex_rollout(&account, &before);
    let own_sessions = account.home.join("sessions");
    let rollout = crate::dialogue::codex::find(&own_sessions, &before.session)
        .unwrap()
        .expect("the rollout is in the adopted account home");
    let meta = crate::dialogue::codex::session_meta(&rollout).unwrap();
    assert_eq!(meta["id"], before.session);
    assert_eq!(meta["model_provider"], "openai");
    let cwd = core.root.path().join("team").canonicalize().unwrap();
    let mut meta = meta;
    meta["cwd"] = json!(cwd);
    let mut bytes = format!("{}\n", json!({"type":"session_meta","payload":meta}));
    // Supply an actual conversation so the successor can use the normal handover path.
    for (role, kind, text) in [
        (
            "user",
            "input_text",
            "Keep the work from this conversation.",
        ),
        ("assistant", "output_text", "I will keep the existing work."),
    ] {
        let message = json!({"timestamp":"2026-12-18T00:00:01Z", "type":"response_item",
            "payload":{"type":"message","role":role,"content":[{"type":kind,"text":text}]}});
        bytes.push_str(&format!("{message}\n"));
    }
    fs::write(&rollout, bytes).unwrap();
    let shared_sessions = core
        .service()
        .ensure_codex_store()
        .unwrap()
        .join("sessions");
    assert!(
        crate::dialogue::codex::find(&shared_sessions, &before.session)
            .unwrap()
            .is_none()
    );
    println!(
        "ADE-1074 fixture alternate={allow_other} own={rollout:?} provider=openai shared={shared_sessions:?} shared_record=none"
    );

    let terminal = &started["terminal"];
    let generation = terminal["generation"].as_u64().unwrap();
    wait("the running Codex generation", || {
        terminal_generation(&core, terminal, generation)
    })
    .await;
    report_codex(
        &core,
        terminal,
        &before,
        processes.live_stamp(before.pid).unwrap(),
        false,
    )
    .await;
    wait("the exact Codex binding", || {
        let adapter = adapter(&core, terminal)?;
        (adapter["binding"]["session"]["verification"] == "verified"
            && adapter["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    if let Some(other) = &other {
        other.reading(&core, 20, now() + FIVE_HOURS);
        if !keep_prior_overflow {
            plan(
                &core,
                &project,
                &[(&account, None), (other, None)],
                &[],
                true,
            );
        }
    }
    reboot_policy(&mut owner, started).await;
    tokio::time::timeout(BOUND, async {
        owner.stream.shutdown().await?;
        tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
    })
    .await
    .expect("the old owner disconnects")
    .unwrap();
    drop(owner);
    core.restart_with_codex_processes(Some(processes.clone()));

    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    let resumed = loop {
        if let Ok(launch) = launches.try_recv() {
            break Some(launch);
        }
        let answer = owner.req("role.list", json!({"project_id":project})).await;
        let roles = ok(&answer)["roles"].as_array().unwrap();
        let role = roles
            .iter()
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        if role["recovery"]["last"]["outcome"] == "failed" {
            println!("ADE-1074 tab recovery={}", role["recovery"]["last"]);
            assert_eq!(role["recovery"]["last"]["reason"], "billing_route");
            break None;
        }
        assert!(Instant::now() < until, "reboot did not settle: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let Some(resumed) = resumed else {
        panic!("adopted Codex reboot refused its OpenAI conversation as billing_route");
    };
    let same_thread = resumed.session == before.session
        && resumed
            .args
            .windows(2)
            .any(|args| args[0] == "resume" && args[1] == before.session);
    let same_home = resumed.env.get(OsStr::new("CODEX_HOME")) == Some(account.home.as_os_str());
    println!(
        "ADE-1074 launch same_thread={same_thread} same_home={same_home} prompt={:?}",
        first_message(&resumed)
    );
    let next = json!({"id":terminal["id"],"generation":generation + 1});
    wait("the running Codex generation after reboot", || {
        terminal_generation(&core, &next, generation + 1)
    })
    .await;
    if let Some(other) = &other
        && !same_home
    {
        write_codex_rollout(other, &resumed);
    }
    report_codex(
        &core,
        &next,
        &resumed,
        processes.live_stamp(resumed.pid).unwrap(),
        same_thread,
    )
    .await;
    let last = wait_recovery(&mut owner, &project, started, "recovered").await;
    println!(
        "ADE-1074 tab recovery={last} handover={:?}",
        finished_handover(&core, started)
    );
    if !same_thread {
        let listed = owner
            .req(
                "terminal.list",
                json!({"project_id":project,"past_sessions":{"client":"codex"}}),
            )
            .await;
        let old = ok(&listed)["past_sessions"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|past| past["session_id"] == before.session)
            .expect("the previous conversation is still in Past Sessions");
        assert_eq!(old["account_id"], account.id);
        let answer = owner.mutation("terminal.create", json!({
            "cwd":{"kind":"project","project_id":project},
            "resume_past":{"client":"codex","session_id":before.session,"account_id":account.id},
        }), Uuid::now_v7()).await;
        ok(&answer);
        let opened = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(opened.session, before.session);
        assert_eq!(
            opened.env.get(OsStr::new("CODEX_HOME")),
            Some(account.home.as_os_str())
        );
        println!("ADE-1074 previous conversation listed and opened by hand on its own account");
    }
    assert!(
        same_thread && same_home,
        "adopted Codex reboot did not continue the same conversation at the same home"
    );
}
