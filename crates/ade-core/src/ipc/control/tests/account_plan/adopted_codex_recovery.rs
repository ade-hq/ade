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
    FreshSuccessor,
    MeteredSuccessor { wait_for_reset: bool },
    BrokenHandover,
    TargetHome,
    WithoutContext,
    FailedSpawn,
    TwoAgents,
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_adopted_resume_hands_over_once_and_keeps_the_old_conversation() {
    reboot(Rollout::FreshSuccessor).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_adopted_resume_tells_why_its_metered_successor_cannot_start() {
    reboot(Rollout::MeteredSuccessor {
        wait_for_reset: false,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_adopted_resume_waits_for_a_free_reset_with_a_metered_successor() {
    reboot(Rollout::MeteredSuccessor {
        wait_for_reset: true,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_adopted_handover_leaves_no_taken_account_or_unexplained_wait() {
    reboot(Rollout::BrokenHandover).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_adopted_handover_is_not_retried_on_later_recovery_passes() {
    reboot_with_passes(Rollout::BrokenHandover, 4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_successor_without_the_shared_store_starts_one_fresh_session() {
    reboot(Rollout::TargetHome).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_codex_recovery_without_a_transcript_tells_the_person_it_had_no_context() {
    reboot(Rollout::WithoutContext).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_replacement_that_fails_after_admission_does_not_mark_the_account_taken() {
    reboot(Rollout::FailedSpawn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_codex_recoveries_take_turns_on_one_successor_without_a_busy_wait() {
    reboot(Rollout::TwoAgents).await;
}

fn write_handover_transcript(core: &Core, record: &Path, has_context: bool) {
    let mut meta = crate::dialogue::codex::session_meta(record).unwrap();
    meta["cwd"] = json!(core.root.path().join("team").canonicalize().unwrap());
    let mut transcript = format!("{}\n", json!({"type":"session_meta", "payload":meta}));
    if has_context {
        for (role, kind, text) in [
            (
                "user",
                "input_text",
                "Keep the work from this conversation.",
            ),
            ("assistant", "output_text", "I will keep the existing work."),
        ] {
            let message = json!({"timestamp":"2026-12-18T00:00:01Z","type":"response_item",
                "payload":{"type":"message","role":role,"content":[{"type":kind,"text":text}]}});
            transcript.push_str(&format!("{message}\n"));
        }
    }
    fs::write(record, transcript).unwrap();
}

async fn report_original(
    core: &Core,
    terminal: &Value,
    launch: &Launch,
    processes: &RebootCodexProcesses,
) {
    let generation = terminal["generation"].as_u64().unwrap();
    wait("the running Codex generation", || {
        terminal_generation(core, terminal, generation)
    })
    .await;
    report_codex(
        core,
        terminal,
        launch,
        processes.live_stamp(launch.pid).unwrap(),
        false,
    )
    .await;
    wait("the exact Codex binding", || {
        let adapter = adapter(core, terminal)?;
        (adapter["binding"]["session"]["verification"] == "verified"
            && adapter["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
}

async fn reboot(rollout: Rollout) {
    reboot_with_passes(rollout, 0).await;
}

async fn reboot_with_passes(rollout: Rollout, passes: usize) {
    reboot_scene(rollout, passes, None).await;
}

type CheckBillingLetter = fn(&Core, &Value, &Value, bool);

pub(super) async fn check_billing_recovery_letters(check: CheckBillingLetter) {
    for rollout in [Rollout::FreshSuccessor, Rollout::WithoutContext] {
        reboot_scene(rollout, 0, Some(check)).await;
    }
}

async fn reboot_scene(rollout: Rollout, passes: usize, check_letter: Option<CheckBillingLetter>) {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        if matches!(rollout, Rollout::FailedSpawn) {
            "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 600000\n"
        } else if matches!(rollout, Rollout::TwoAgents) || passes > 0 {
            "recovery_tick_ms = 600000\nrecovery_confirm_ms = 5000\nrecovery_watch_ms = 200\n"
        } else {
            "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n"
        },
    );
    let fallback = matches!(
        rollout,
        Rollout::FreshSuccessor
            | Rollout::MeteredSuccessor { .. }
            | Rollout::BrokenHandover
            | Rollout::TargetHome
            | Rollout::WithoutContext
            | Rollout::FailedSpawn
            | Rollout::TwoAgents
    );
    let pack_checks =
        fallback.then(|| pack_git(&core, !matches!(rollout, Rollout::BrokenHandover)));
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
    let account = if matches!(rollout, Rollout::TargetHome) {
        Account::create_codex(&mut owner, "shared-source").await
    } else if linked_home {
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
    let pm = if check_letter.is_some() {
        let response = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":project, "role":{"key":"pm","title":"PM"}, "client":"codex",
                    "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
                    "cwd":{"kind":"project"}, "control":{"set":"pm"},
                }),
                Uuid::now_v7(),
            )
            .await;
        let pm = ok(&response).clone();
        launches.recv_timeout(BOUND).expect("the PM launch");
        Some(pm)
    } else {
        None
    };
    if matches!(
        rollout,
        Rollout::MeteredSuccessor {
            wait_for_reset: false
        }
    ) {
        let pm = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":project, "role":{"key":"pm","title":"PM"}, "client":"codex",
                    "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
                    "cwd":{"kind":"project"}, "control":{"set":"pm"},
                }),
                Uuid::now_v7(),
            )
            .await;
        ok(&pm);
        launches.recv_timeout(BOUND).unwrap();
    }
    let response = start(&mut owner, &project, "worker").await;
    let started = ok(&response);
    assert_account(started, &account);
    let before = launches.recv_timeout(BOUND).unwrap();
    let home = OsStr::new("CODEX_HOME");
    let expected_home = (!linked_home).then_some(account.home.as_os_str());
    assert_eq!(before.env.get(home), expected_home);
    assert_eq!(
        before.env.get(OsStr::new("CODEX_SQLITE_HOME")).is_some(),
        matches!(rollout, Rollout::TargetHome)
    );
    write_codex_rollout(&account, &before);
    let sessions = account.home.join("sessions");
    let record = crate::dialogue::codex::find(&sessions, &before.session)
        .unwrap()
        .unwrap();
    if fallback {
        write_handover_transcript(&core, &record, !matches!(rollout, Rollout::WithoutContext));
    }
    let original = fs::read(&record).unwrap();

    let terminal = &started["terminal"];
    let generation = terminal["generation"].as_u64().unwrap();
    report_original(&core, terminal, &before, &processes).await;

    let second = if matches!(rollout, Rollout::TwoAgents) {
        let response = start(&mut owner, &project, "second-worker").await;
        let started = ok(&response).clone();
        assert_account(&started, &account);
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        let record = crate::dialogue::codex::find(&sessions, &launch.session)
            .unwrap()
            .unwrap();
        write_handover_transcript(&core, &record, true);
        report_original(&core, &started["terminal"], &launch, &processes).await;
        reboot_policy(&mut owner, &started).await;
        Some((started, launch.session))
    } else {
        None
    };

    match rollout {
        Rollout::OpenAi | Rollout::LinkedHome => {}
        Rollout::Unindexed
        | Rollout::OtherIndexedProvider
        | Rollout::FreshSuccessor
        | Rollout::MeteredSuccessor { .. }
        | Rollout::BrokenHandover
        | Rollout::TargetHome
        | Rollout::WithoutContext
        | Rollout::FailedSpawn
        | Rollout::TwoAgents => {
            let database = if matches!(rollout, Rollout::TargetHome) {
                core.service()
                    .ensure_codex_store()
                    .unwrap()
                    .join("sqlite/state_5.sqlite")
            } else {
                account.home.join("state_5.sqlite")
            };
            let database = rusqlite::Connection::open(database).unwrap();
            database
                .execute_batch("CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT)")
                .unwrap();
            if matches!(
                rollout,
                Rollout::OtherIndexedProvider
                    | Rollout::FreshSuccessor
                    | Rollout::MeteredSuccessor { .. }
                    | Rollout::BrokenHandover
                    | Rollout::TargetHome
                    | Rollout::WithoutContext
                    | Rollout::FailedSpawn
                    | Rollout::TwoAgents
            ) {
                database
                    .execute(
                        "INSERT INTO threads VALUES (?1, 'other')",
                        [&before.session],
                    )
                    .unwrap();
            }
            if let Some((_, session)) = &second {
                database
                    .execute("INSERT INTO threads VALUES (?1, 'other')", [session])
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
    let role_id = started["role"]["id"].as_str().unwrap();
    let left = if matches!(
        rollout,
        Rollout::MeteredSuccessor {
            wait_for_reset: true
        }
    ) {
        let left =
            Account::register(&core, &mut owner, "left", AccountClient::ClaudeCode, false).await;
        let checked = owner
            .req("account.check_sign_in", json!({"account_id":left.id}))
            .await;
        assert_eq!(ok(&checked)["account"]["sign_in"]["state"], "signed_in");
        let reset = now() + FIVE_HOURS;
        left.reading(&core, 100, reset);
        // The old generation already left this subscription at its announced limit.
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[crate::store::Change::PutDeparture(
                crate::store::Departure {
                    role_key: role_id,
                    account_id: &left.id,
                    until: Some(reset),
                },
            )])
            .unwrap();
        Some((left, reset))
    } else {
        None
    };
    let other = if fallback {
        let other = if matches!(rollout, Rollout::TargetHome) {
            Account::register(&core, &mut owner, "alternate", AccountClient::Codex, false).await
        } else {
            Account::create_codex(&mut owner, "alternate").await
        };
        other.catalogue(&["gpt-6.2-sol"]);
        other.reading(&core, 20, now() + FIVE_HOURS);
        if matches!(rollout, Rollout::MeteredSuccessor { .. }) {
            ok(&owner
                .req(
                    "account.update",
                    json!({
                        "account_id":other.id,"overage":"possible"
                    }),
                )
                .await);
        }
        let mut allowed = vec![(&account, None), (&other, None)];
        if let Some((left, _)) = &left {
            allowed.push((left, None));
        }
        plan(&core, &project, &allowed, &[], true);
        Some(other)
    } else {
        None
    };
    reboot_policy(&mut owner, started).await;
    if matches!(rollout, Rollout::FailedSpawn) {
        let state = core.service().platform.paths.dirs().state.clone();
        fs::write(
            state
                .join("agents")
                .join(terminal["id"].as_str().unwrap())
                .join((generation + 1).to_string()),
            "taken",
        )
        .unwrap();
    }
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

    if let Some(other) = other {
        if let Some((left, reset)) = left {
            let store = core.service().store_handle().unwrap();
            let episode = wait("a decision on the refused resume", || {
                let episode = store
                    .lock()
                    .unwrap()
                    .episode_of(role_id, generation)
                    .unwrap()?;
                (episode.wait_reason.is_some() || episode.closed_at.is_some()).then_some(episode)
            })
            .await;
            assert_eq!(
                episode.state,
                crate::store::EpisodeState::Waiting,
                "a metered successor must leave the recovery waiting for the free account's reset: {episode:?}"
            );
            assert_eq!(episode.wait_reason.as_deref(), Some("limit"));
            assert_eq!(episode.wait_due_at, Some(reset));
            assert_eq!(episode.account_id.as_deref(), Some(left.id.as_str()));
            assert_eq!(episode.attempts, 0);
            assert!(
                launches.try_recv().is_err(),
                "the metered Codex successor must not start"
            );
            assert_no_launch(&core);
            return;
        }
        if let Some((second, second_session)) = second {
            let service = core.service();
            let roles = [started, &second];
            let mut remaining = roles.to_vec();
            for _ in roles {
                let launched = wait("one recovery starts on the successor", || {
                    if let Ok(launch) = launches.try_recv() {
                        return Some(launch);
                    }
                    crate::supervisor::duty::tick(&service);
                    launches.try_recv().ok()
                })
                .await;
                assert_eq!(launched.env.get(home), Some(other.home.as_os_str()));
                assert_ne!(launched.session, before.session);
                assert_ne!(launched.session, second_session);
                assert!(
                    launches.try_recv().is_err(),
                    "only one start in a recovery pass"
                );
                let (index, next) = wait("the replacement is installed on one tab", || {
                    remaining.iter().enumerate().find_map(|(index, started)| {
                        terminal_generation(&core, &started["terminal"], generation + 1)
                            .map(|next| (index, next))
                    })
                })
                .await;
                remaining.remove(index);
                write_codex_rollout(&other, &launched);
                report_codex(
                    &core,
                    &next,
                    &launched,
                    processes.live_stamp(launched.pid).unwrap(),
                    false,
                )
                .await;
            }
            for role in roles {
                let last = wait("the replacement has passed its watch", || {
                    crate::supervisor::duty::tick(&service);
                    let store = service.store_handle().unwrap();
                    let episode = store
                        .lock()
                        .unwrap()
                        .episode_of(role["role"]["id"].as_str().unwrap(), generation)
                        .unwrap()?;
                    (episode.state == crate::store::EpisodeState::Recovered).then_some(episode)
                })
                .await;
                assert_eq!(last.attempts, 1);
            }
            let busy: i64 = core.db()
                .query_row(
                    "SELECT count(*) FROM recovery_history WHERE kind = 'waiting' AND reason = 'busy'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(busy, 0, "the agent waiting its turn has no busy notice");
            assert!(launches.try_recv().is_err());
            return;
        }
        if matches!(rollout, Rollout::FailedSpawn) {
            let service = core.service();
            let store = service.store_handle().unwrap();
            let episode = wait(
                "the admitted replacement failed before a process started",
                || {
                    let episode = store
                        .lock()
                        .unwrap()
                        .episode_of(role_id, generation)
                        .unwrap()?;
                    (episode.attempts == 1 && episode.state != crate::store::EpisodeState::Starting)
                        .then_some(episode)
                },
            )
            .await;
            assert!(
                episode.due_at.is_some() || episode.closed_at.is_some(),
                "the failed try has an outcome or a retry"
            );
            assert!(!service.recovery.taken(&other.id));
            assert!(launches.try_recv().is_err());
            return;
        }
        if matches!(
            rollout,
            Rollout::MeteredSuccessor { .. } | Rollout::BrokenHandover
        ) {
            let service = core.service();
            for _ in 0..passes {
                wait("a completed recovery pass", || {
                    let before = service.recovery.passes_begun();
                    crate::supervisor::duty::tick(&service);
                    (service.recovery.passes_begun() > before).then_some(())
                })
                .await;
            }
            let last = wait_recovery(&mut owner, &project, started, "failed").await;
            let expected = if matches!(rollout, Rollout::MeteredSuccessor { .. }) {
                "successor_charges"
            } else {
                "billing_route"
            };
            assert_eq!(last["reason"], expected);
            let episode = service
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .episode_of(role_id, generation)
                .unwrap()
                .unwrap();
            assert_eq!(episode.attempts, 0, "no launch was admitted");
            assert!(
                !service.recovery.taken(&other.id),
                "the refused replacement left a mark"
            );
            let checks = pack_checks.unwrap().load(Ordering::Acquire);
            assert_eq!(
                checks,
                usize::from(matches!(rollout, Rollout::BrokenHandover))
            );
            assert!(
                launches.try_recv().is_err(),
                "a refused replacement was launched"
            );
            if matches!(rollout, Rollout::MeteredSuccessor { .. }) {
                assert_eq!(
                    last["successor_charges"]["possible"]["names"],
                    json!(["alternate"])
                );
                assert_eq!(last["successor_charges"]["unchecked"]["names"], json!([]));
                let mail: String = core
                    .db()
                    .query_row(
                        "SELECT text FROM messages WHERE kind = 'notice'
                     AND json_extract(notice, '$.event') = 'recovery_failed'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(
                    mail.starts_with("worker: The agent was not restored:")
                        && mail.contains("extra charges are possible on “alternate”"),
                    "{mail}"
                );

                // The stopped tab's Start uses RoleTabHeader.relaunches and shownArgs in
                // launch-account.ts: it repeats the preview's account as expect_account_id.
                let mut picker = directory_test_picker(&core).await;
                let preview = picker
                    .req(
                        "account.plan.preview",
                        json!({
                            "project_id":project,"role_id":role_id,"session":"resume",
                        }),
                    )
                    .await;
                let shown = ok(&preview);
                let choice = &shown["choice"];
                let expected = if choice["applies"] == true {
                    &choice["account_id"]
                } else {
                    &shown["next"]["account_id"]
                };
                assert_eq!(expected, &json!(account.id));
                let answer = picker
                    .mutation(
                        "agent.relaunch",
                        json!({
                            "role_id":role_id,"expect_generation":generation,"session":"resume",
                            "expect_account_id":expected,
                        }),
                        Uuid::now_v7(),
                    )
                    .await;
                let continued = ok(&answer);
                assert_account(continued, &account);
                assert_eq!(continued["terminal"]["generation"], generation + 1);
                let resumed = launches.recv_timeout(BOUND).unwrap();
                assert_eq!(
                    resumed.session, before.session,
                    "Start must continue the original Codex session"
                );
                assert_eq!(resumed.env.get(home), Some(account.home.as_os_str()));
            }
            return;
        }
        let started_on_other = launches.recv_timeout(BOUND).unwrap_or_else(|_| {
            let episode = core
                .service()
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .open_episode(started["role"]["id"].as_str().unwrap())
                .unwrap();
            let state = episode
                .as_ref()
                .map(|episode| (episode.state, episode.attempts, &episode.wait_reason));
            panic!("the refused resume must settle with a fresh attempt: {state:?}");
        });
        assert_eq!(started_on_other.env.get(home), Some(other.home.as_os_str()));
        assert_ne!(started_on_other.session, before.session);
        assert!(!started_on_other.args.iter().any(|arg| arg == "resume"));
        let next = json!({"id":terminal["id"],"generation":generation + 1});
        wait("the replacement Codex generation", || {
            terminal_generation(&core, &next, generation + 1)
        })
        .await;
        let service = core.service();
        service.notifications.test_capture(&service);
        let with_context = !matches!(rollout, Rollout::WithoutContext);
        let expected = if with_context {
            "A new session was started and given the context."
        } else {
            "A new session was started without the context."
        };
        let first =
            first_message(&started_on_other).expect("the first message names what happened");
        assert!(first.contains(expected), "{first}");
        if !with_context {
            assert!(
                first.contains("the state of this worktree, and messages for the role."),
                "{first}"
            );
        }
        assert!(!first.contains("resumed its session"), "{first}");
        write_codex_rollout(&other, &started_on_other);
        report_codex(
            &core,
            &next,
            &started_on_other,
            processes.live_stamp(started_on_other.pid).unwrap(),
            false,
        )
        .await;
        let last = wait_recovery(&mut owner, &project, started, "recovered").await;
        let reason = if with_context {
            "fresh_after_billing_with_context"
        } else {
            "fresh_after_billing_without_context"
        };
        assert_eq!(last["reason"], reason);
        assert_eq!(last["replacement_generation"], generation + 1);
        if let Some(check) = check_letter {
            check(&core, started, pm.as_ref().unwrap(), with_context);
        }
        let sent = wait("the one recovery notification", || {
            let notices = service.notifications.test_desktop_notices();
            (!notices.is_empty()).then_some(notices)
        })
        .await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].title, "worker, team");
        assert!(sent[0].text.contains(expected), "{}", sent[0].text);
        let episode = core
            .service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .episode_of(role_id, generation)
            .unwrap()
            .unwrap();
        assert_eq!(episode.attempts, 1, "exactly one replacement was admitted");
        assert_eq!(
            finished_handover(&core, started),
            Some(("fresh_session".into(), 1))
        );
        assert!(launches.try_recv().is_err(), "only one replacement started");
        assert_eq!(fs::read(&record).unwrap(), original);
        if matches!(rollout, Rollout::TargetHome) {
            return;
        }
        let listed = owner
            .req(
                "terminal.list",
                json!({
                    "project_id":project,"past_sessions":{"client":"codex"}
                }),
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
        assert_eq!(opened.env.get(home), Some(account.home.as_os_str()));
    } else if matches!(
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
        let reason = if matches!(
            rollout,
            Rollout::Missing | Rollout::Unreadable | Rollout::LinkedFile
        ) {
            "not_resumable"
        } else {
            "billing_route"
        };
        assert_eq!(result["reason"], reason);
        assert!(
            launches.try_recv().is_err(),
            "a conversation without proof was launched"
        );
        assert!(terminal_generation(&core, terminal, generation + 1).is_none());
    }
}
