use super::*;

enum Rollout {
    OpenAi,
    LinkedHome,
    Unindexed,
    OtherProvider,
    OtherIndexedProvider,
    Missing,
    Unreadable,
    LinkedFile,
    LinkedDirectory,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_home_keeps_its_conversation_after_a_reboot() {
    reboot(Rollout::OpenAi).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_reads_the_registered_default_home_reached_through_a_link() {
    reboot(Rollout::LinkedHome).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_uses_the_rollout_when_its_database_has_no_thread_row() {
    reboot(Rollout::Unindexed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_a_different_provider() {
    reboot(Rollout::OtherProvider).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_a_different_provider_in_its_database() {
    reboot(Rollout::OtherIndexedProvider).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_a_missing_rollout_even_if_the_shared_store_has_it() {
    reboot(Rollout::Missing).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_an_unreadable_rollout() {
    reboot(Rollout::Unreadable).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_a_rollout_linked_outside_its_home() {
    reboot(Rollout::LinkedFile).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_codex_reboot_refuses_a_sessions_directory_linked_outside_its_home() {
    reboot(Rollout::LinkedDirectory).await;
}

async fn reboot(rollout: Rollout) {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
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
    let linked_home = matches!(rollout, Rollout::LinkedHome | Rollout::LinkedDirectory);
    let account = if linked_home {
        let target = core.root.path().join("adopted");
        let link = core.root.path().join("home/.codex");
        fs::create_dir_all(&target).unwrap();
        ade_platform::fixture_fs::link_directory(&target, &link).unwrap();
        Account::in_the_default_folder(&core, &mut owner, AccountClient::Codex).await
    } else {
        Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await
    };
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], true);
    let response = start(&mut owner, &project, "worker").await;
    let started = ok(&response);
    assert_account(started, &account);
    let before = launches.recv_timeout(BOUND).unwrap();
    let home = OsStr::new("CODEX_HOME");
    let expected_home = (!linked_home).then_some(account.home.as_os_str());
    assert_eq!(before.env.get(home), expected_home);
    assert!(before.env.get(OsStr::new("CODEX_SQLITE_HOME")).is_none());
    write_codex_rollout(&account, &before);
    let sessions = account.home.join("sessions");
    let record = crate::dialogue::codex::find(&sessions, &before.session)
        .unwrap()
        .unwrap();
    let original = fs::read(&record).unwrap();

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

    match rollout {
        Rollout::OpenAi | Rollout::LinkedHome => {}
        Rollout::Unindexed | Rollout::OtherIndexedProvider => {
            let database = rusqlite::Connection::open(account.home.join("state_5.sqlite")).unwrap();
            database
                .execute_batch("CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT)")
                .unwrap();
            if matches!(rollout, Rollout::OtherIndexedProvider) {
                database
                    .execute(
                        "INSERT INTO threads VALUES (?1, 'other')",
                        [&before.session],
                    )
                    .unwrap();
            }
        }
        Rollout::OtherProvider => {
            let meta = json!({"type":"session_meta","payload":{
                "id":before.session,"model_provider":"other",
            }});
            fs::write(&record, format!("{meta}\n")).unwrap();
        }
        Rollout::Missing => {
            let shared = core
                .service()
                .ensure_codex_store()
                .unwrap()
                .join("sessions");
            fs::rename(&record, shared.join(record.file_name().unwrap())).unwrap();
        }
        Rollout::Unreadable => fs::write(&record, [0xff, b'\n']).unwrap(),
        Rollout::LinkedFile => {
            let target = core.root.path().join("outside.jsonl");
            fs::rename(&record, &target).unwrap();
            ade_platform::fixture_fs::link_file(&target, &record).unwrap();
        }
        Rollout::LinkedDirectory => {
            let target = core.root.path().join("outside-sessions");
            fs::rename(&sessions, &target).unwrap();
            ade_platform::fixture_fs::link_directory(&target, &sessions).unwrap();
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

    if matches!(
        rollout,
        Rollout::OpenAi | Rollout::LinkedHome | Rollout::Unindexed
    ) {
        let resumed = launches
            .recv_timeout(BOUND)
            .expect("the adopted OpenAI conversation resumes");
        assert_eq!(resumed.session, before.session);
        assert!(
            resumed
                .args
                .windows(2)
                .any(|args| args[0] == "resume" && args[1] == before.session)
        );
        assert_eq!(resumed.env.get(home), expected_home);
        let next = json!({"id":terminal["id"],"generation":generation + 1});
        wait("the resumed Codex generation", || {
            terminal_generation(&core, &next, generation + 1)
        })
        .await;
        report_codex(
            &core,
            &next,
            &resumed,
            processes.live_stamp(resumed.pid).unwrap(),
            true,
        )
        .await;
        wait_recovery(&mut owner, &project, started, "recovered").await;
        assert_eq!(fs::read(&record).unwrap(), original);
    } else {
        let result = wait_recovery(&mut owner, &project, started, "failed").await;
        assert_eq!(result["reason"], "billing_route");
        assert!(
            launches.try_recv().is_err(),
            "a conversation without proof was launched"
        );
        assert!(terminal_generation(&core, terminal, generation + 1).is_none());
    }
}
