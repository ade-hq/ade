//! A resumed Codex session works with the rights the role has now (adapters.md 2.1.2). The fake
//! Codex answers `config/read` from the settings in the account's folder, as the real one does.
use super::{role_profile::relaunch, *};

const FULL: [&str; 2] = [
    "approval_policy=\"never\"",
    "sandbox_mode=\"danger-full-access\"",
];
const NOTHING_SET: [&str; 3] = [
    "approval_policy=on-request",
    "approvals_reviewer=user",
    "sandbox_workspace_write.writable_roots=[]",
];
const REFUSED: &str = "adehq could not read the permissions in Codex's settings, so the session \
                       was not resumed: it may still have the earlier ones. Try again or start a \
                       new session.";

/// The rights a launch names, each before `resume`.
fn rights(launch: &Launch) -> Vec<&str> {
    let resume = launch.args.iter().position(|arg| arg == "resume");
    let options = &launch.args[..resume.unwrap_or(launch.args.len())];
    options
        .windows(2)
        .filter(|pair| pair[0] == "-c")
        .map(|pair| pair[1].as_str())
        .filter(|setting| setting.starts_with("approval") || setting.starts_with("sandbox"))
        .collect()
}

/// How often Codex was asked for its settings. `answers` runs before each answer.
fn counted(
    core: &Core,
    answers: impl Fn(usize) + Send + Sync + 'static,
) -> (mpsc::Receiver<Launch>, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let launches = fake_codex_with_requests(core, {
        let asked = asked.clone();
        move |_, method| {
            if method == "config/read" {
                answers(asked.fetch_add(1, Ordering::AcqRel) + 1);
            }
        }
    });
    (launches, asked)
}

/// The settings of the person's own Codex, beside what the case needs to start it.
fn own_settings(account: &Account, settings: &str) {
    account.catalogue(&["gpt-6.2-sol"]);
    let path = account.home.join("config.toml");
    let kept = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{kept}{settings}\n")).unwrap();
}

/// `permission`: what the person chose for the role, if anything.
async fn begins(
    owner: &mut Client,
    project: &str,
    account: &Account,
    permission: Option<&str>,
) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":"worker","title":"Worker"},
        "client":"codex", "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
        "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    if let Some(permission) = permission {
        args["profile"] = json!({"permission":permission});
    }
    ok(&owner.mutation("agent.start", args, Uuid::now_v7()).await).clone()
}

/// The session is proven, and Codex has its record.
async fn proven(core: &Core, account: &Account, started: &Value, launch: &Launch, resume: bool) {
    write_codex_rollout(account, launch);
    prove_codex(core, &started["terminal"], launch, resume).await;
    wait("a session that can be resumed", || {
        (adapter(core, &started["terminal"])?["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
}

/// Event: the person takes full access back from a role, or changes their own Codex settings, and
/// starts the same session again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_codex_session_gets_the_rights_the_role_has_now() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, asked) = counted(&core, |_| {});
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let mut started = begins(&mut owner, &project, &account, Some("full")).await;
    let mut launch = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(rights(&launch), FULL);
    proven(&core, &account, &started, &launch, false).await;

    let lowered = json!({"profile":{"permission":"default"}});
    let raised = json!({"profile":{"permission":"full"}});
    for (settings, more, expected, questions) in [
        ("", lowered.clone(), &NOTHING_SET[..], 1),
        (
            "approval_policy = \"never\"\napprovals_reviewer = \"user\"\n\
             sandbox_workspace_write.writable_roots = [\"/var/made-up-folder\"]",
            json!({}),
            &[
                "approval_policy=never",
                "approvals_reviewer=user",
                "sandbox_workspace_write.writable_roots=['''/var/made-up-folder''']",
            ],
            1,
        ),
        // Full access is named by the launch itself, so nothing is asked.
        ("", raised, &FULL, 0),
        ("", lowered, &NOTHING_SET, 1),
    ] {
        own_settings(&account, settings);
        let before = asked.load(Ordering::Acquire);
        started = relaunch(&mut owner, &started, "resume", more).await;
        let resumed = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(resumed.session, launch.session);
        assert_eq!(rights(&resumed), expected, "{:?}", resumed.args);
        assert_eq!(asked.load(Ordering::Acquire) - before, questions);
        launch = resumed;
        proven(&core, &account, &started, &launch, true).await;
    }

    // A new session takes everything from the person's settings by itself.
    let before = asked.load(Ordering::Acquire);
    relaunch(&mut owner, &started, "new", json!({})).await;
    let fresh = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(rights(&fresh), [""; 0], "{:?}", fresh.args);
    assert_eq!(asked.load(Ordering::Acquire), before);
}

/// Event: Codex hangs or is being updated, or the person marked the folder untrusted, when a
/// working agent is started again. The refusal comes before its stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_that_does_not_say_its_rights_leaves_the_agent_running() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = begins(&mut owner, &project, &account, None).await;
    let launch = launches.recv_timeout(BOUND).unwrap();
    proven(&core, &account, &started, &launch, false).await;
    let mut again = stop(&started);
    again["session"] = json!("resume");

    let silent = account.home.join(SAYS_NOTHING);
    let folder = started["terminal"]["cwd"].as_str().unwrap();
    let folder = toml::Value::String(folder.into());
    for (settings, says_nothing) in [
        (String::new(), true),
        (
            format!("[projects.{folder}]\ntrust_level = \"untrusted\""),
            false,
        ),
    ] {
        own_settings(&account, &settings);
        if says_nothing {
            fs::write(&silent, "").unwrap();
        }
        let refused = owner
            .mutation("agent.relaunch", again.clone(), Uuid::now_v7())
            .await;
        let error = &refused["error"];
        assert_eq!(error["code"], "unsupported", "{refused}");
        assert_eq!(error["message"], REFUSED);
        assert_eq!(
            error["details"],
            json!({"what":"permission_resume_unread","client":"codex"})
        );
        assert_eq!(error["retryable"], says_nothing, "{refused}");
        assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
        assert!(core.machine.identity_of(launch.pid).is_some());
        assert!(launches.try_recv().is_err());
        let _ = fs::remove_file(&silent);
    }

    account.catalogue(&["gpt-6.2-sol"]);
    let resumed = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    assert_eq!(ok(&resumed)["terminal"]["generation"], 2);
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, launch.session);
    assert_eq!(rights(&resumed), NOTHING_SET);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_agent_in_the_project_can_stop_while_codex_reads_its_rights() {
    let core = Core::start(FakeContainment::Cgroup);
    let (asked, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let kept = Mutex::new(Some(kept));
    let (launches, count) = counted(&core, move |_| {
        if let Some(kept) = kept.lock().unwrap().take() {
            asked.send(()).unwrap();
            kept.recv_timeout(BOUND).unwrap();
        }
    });
    let mut owner = core.owner().await;
    let mut stopper = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let worker = begins(&mut owner, &project, &account, None).await;
    let first = launches.recv_timeout(BOUND).unwrap();
    proven(&core, &account, &worker, &first, false).await;
    let neighbor = start_codex(&mut owner, &project, &account, "neighbor").await;
    let neighbor_launch = launches.recv_timeout(BOUND).unwrap();
    assert!(core.machine.identity_of(neighbor_launch.pid).is_some());
    assert_eq!(count.load(Ordering::Acquire), 0);

    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let relaunch =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    question
        .recv_timeout(BOUND)
        .expect("Codex did not receive config/read");
    let stopped = tokio::time::timeout(Duration::from_secs(5), async {
        let mut args = stop(&neighbor);
        args["stop_now"] = json!(true);
        let reply = stopper.mutation("agent.stop", args, Uuid::now_v7()).await;
        assert_eq!(ok(&reply)["terminal"]["state"], "exited");
        while core.machine.identity_of(neighbor_launch.pid).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let still_reading = !relaunch.is_finished();
    release.send(()).unwrap();
    stopped.expect(
        "another agent in the project could not stop while Codex was reading its permissions",
    );
    assert!(
        still_reading,
        "the permissions question was no longer parked"
    );

    let reply = relaunch.await.unwrap();
    assert_eq!(ok(&reply)["terminal"]["generation"], 2);
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, first.session);
    assert_eq!(rights(&resumed), NOTHING_SET);
    assert_eq!(count.load(Ordering::Acquire), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeat_while_the_client_is_silent_gets_the_first_launch_receipt() {
    repeat_during_codex_read(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeat_while_codex_reads_its_rights_gets_the_first_relaunch_receipt() {
    repeat_during_codex_read(true).await;
}

async fn repeat_during_codex_read(resume: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let mut repeat = core.owner().await;
    let mut stopper = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    let neighbor = start_codex(&mut owner, &project, &account, "neighbor").await;
    let neighbor_launch = launches.recv_timeout(BOUND).unwrap();
    assert!(core.machine.identity_of(neighbor_launch.pid).is_some());
    let (op, args, session) = if resume {
        let worker = begins(&mut owner, &project, &account, None).await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        proven(&core, &account, &worker, &launch, false).await;
        let mut args = stop(&worker);
        args["session"] = json!("resume");
        ("agent.relaunch", args, Some(launch.session))
    } else {
        let args = json!({"project_id":project, "role":{"key":"worker"}, "client":"codex",
            "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high", "cwd":{"kind":"project"}});
        ("agent.start", args, None)
    };

    let (asked, question) = tokio::sync::oneshot::channel();
    let (release, kept) = mpsc::channel();
    let first_read = Mutex::new(Some((asked, kept)));
    let reads = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new({
        let reads = reads.clone();
        move |ctx: &ProcCtx| {
            reads.fetch_add(1, Ordering::AcqRel);
            let first = first_read.lock().unwrap().take();
            if let Some((asked, kept)) = first {
                let _ = asked.send(ctx.pid());
                let _ = kept.recv_timeout(BOUND);
            }
        }
    });
    let launches = fake_codex_with_reads(
        &core,
        {
            let hold = hold.clone();
            move |ctx| {
                if !resume {
                    hold(ctx);
                }
                let _ = ctx.write_out(b"codex-cli 0.177.0\n");
            }
        },
        move |ctx, method| {
            if resume && method == "config/read" {
                hold(ctx);
            }
        },
        |_, _| {},
    );

    let id = Uuid::now_v7();
    let first_args = args.clone();
    let first = tokio::spawn(async move { owner.mutation(op, first_args, id).await });
    let reader = tokio::time::timeout(BOUND, question)
        .await
        .expect("Codex did not receive the launch question")
        .unwrap();
    let operations = core
        .service()
        .pty
        .project_role_operations(&format!("operation:{id}"));
    let before_repeat = Arc::strong_count(&operations);
    let repeat = tokio::spawn(async move { repeat.mutation(op, args, id).await });
    // The version process has a two-second bound. Stop and the repeat's arrival must fit inside it.
    let window = if resume {
        Duration::from_secs(5)
    } else {
        Duration::from_millis(1500)
    };
    let stopped = tokio::time::timeout(window, async {
        // With the order, the repeat queues on this operation. Without it, it can ask Codex
        // again or return a refusal while the first question is still open.
        while Arc::strong_count(&operations) == before_repeat
            && reads.load(Ordering::Acquire) == 1
            && !repeat.is_finished()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut args = stop(&neighbor);
        args["stop_now"] = json!(true);
        let reply = stopper.mutation("agent.stop", args, Uuid::now_v7()).await;
        assert_eq!(ok(&reply)["terminal"]["state"], "exited");
        while core.machine.identity_of(neighbor_launch.pid).is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let still_reading = !first.is_finished() && core.machine.identity_of(reader).is_some();
    let repeat_waited = !repeat.is_finished() && reads.load(Ordering::Acquire) == 1;
    let before_release = launches.try_recv();
    let _ = release.send(());

    stopped.expect("another agent in the project could not stop during the read");
    assert!(
        still_reading,
        "{op}: Codex was no longer answering the first request"
    );
    assert!(
        repeat_waited,
        "{op}: the repeated request passed the first while Codex was still reading"
    );
    assert!(
        before_release.is_err(),
        "{op}: a launch happened before release"
    );

    let first = first.await.unwrap();
    let repeat = repeat.await.unwrap();
    assert_account(ok(&first), &account);
    assert_eq!(ok(&repeat), ok(&first), "{op} returned a different receipt");
    let launched = launches.recv_timeout(BOUND).expect("one Codex launch");
    if let Some(session) = session {
        assert_eq!(launched.session, session);
    }
    assert!(
        launches.try_recv().is_err(),
        "{op}: the repeat launched again"
    );
    assert_eq!(reads.load(Ordering::Acquire), 1);
}

/// While one Codex resumes, another can save a notice or a trust entry in their shared home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_config_write_during_the_resume_read_gets_one_more_question() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, asked) = counted(&core, |_| {});
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let worker = begins(&mut owner, &project, &account, None).await;
    let first = launches.recv_timeout(BOUND).unwrap();
    proven(&core, &account, &worker, &first, false).await;
    assert_eq!(asked.load(Ordering::Acquire), 0);

    let path = account.home.join("config.toml");
    let (at_config, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let kept = Mutex::new(Some(kept));
    let no_answer = account.home.join(SAYS_NOTHING);
    let (launches, asked) = counted(&core, move |number| {
        if number == 1 {
            at_config.send(()).unwrap();
            kept.lock()
                .unwrap()
                .take()
                .unwrap()
                .recv_timeout(BOUND)
                .unwrap();
            fs::write(&no_answer, "").unwrap();
        } else if number == 2 {
            fs::remove_file(&no_answer).unwrap();
        }
    });
    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let relaunch =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    question
        .recv_timeout(BOUND)
        .expect("Codex did not receive config/read");
    let config = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        format!("{config}\n# A neighbouring Codex saved its settings.\n"),
    )
    .unwrap();
    release.send(()).unwrap();

    let reply = relaunch.await.unwrap();
    assert_eq!(
        reply["result"]["terminal"]["generation"], 2,
        "the resume did not go on after one config write: {reply}"
    );
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, first.session);
    assert_eq!(rights(&resumed), NOTHING_SET);
    assert_eq!(asked.load(Ordering::Acquire), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_version_without_a_readable_file_revision_can_start() {
    codex_starts_with_a_missing_revision(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_file_that_appears_during_the_version_read_is_asked_again() {
    codex_starts_with_a_missing_revision(true).await;
}

async fn codex_starts_with_a_missing_revision(file_appears: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let _initial = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + 3_600_000);
    let program = core.root.path().join("bin/codex");
    let reads = Arc::new(AtomicUsize::new(0));
    let launches = fake_codex_with_reads(
        &core,
        {
            let program = program.clone();
            let reads = reads.clone();
            move |ctx| {
                let first = reads.fetch_add(1, Ordering::AcqRel) == 0;
                if first && file_appears {
                    assert!(!program.exists());
                    fs::write(&program, "new Codex executable").unwrap();
                    ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                } else {
                    assert_eq!(program.is_file(), file_appears);
                    ctx.write_out(b"codex-cli 0.180.0\n").unwrap();
                }
            }
        },
        |_, _| {},
        |_, _| {},
    );
    // The process table can run the program even when its file cannot be inspected.
    fs::remove_file(&program).unwrap();

    let reply = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker","title":"Worker"}, "client":"codex",
                "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
                "cwd":{"kind":"project"}, "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        reply["ok"], true,
        "the version read kept a valid start from going ahead: {reply}"
    );
    assert_eq!(
        reads.load(Ordering::Acquire),
        if file_appears { 2 } else { 1 },
        "the version should be asked again only when the revision becomes readable"
    );
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert!(core.machine.identity_of(launch.pid).is_some());
    assert_eq!(
        adapter(&core, &reply["result"]["terminal"]).unwrap()["codex_scoped_hooks"],
        true,
        "the launch did not use the current Codex version"
    );
    assert!(
        launches.try_recv().is_err(),
        "Codex launched more than once"
    );
}

/// A version answer received during an upgrade describes the executable that answered it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_replaced_during_version_read_is_asked_again_before_launch() {
    let core = Core::start(FakeContainment::Cgroup);
    let _initial = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + 3_600_000);

    let program = core.root.path().join("bin/codex");
    fs::write(&program, "old Codex executable").unwrap();
    let (asked, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let kept = Mutex::new(Some(kept));
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args| {
            assert_eq!(args, ["--version"]);
            let kept = kept.lock().unwrap().take().unwrap();
            asked.send(()).unwrap();
            kept.recv_timeout(BOUND).unwrap();
            ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
        }),
    );
    let start = tokio::spawn(async move { begins(&mut owner, &project, &account, None).await });
    question
        .recv_timeout(BOUND)
        .expect("the old Codex did not receive its version question");
    core.machine
        .move_program(&program, program.with_file_name("codex-old"));
    let launches = fake_codex_at_version(&core, "0.180.0", |_, _| {}, |_, _| {});
    release.send(()).unwrap();

    let started = start.await.unwrap();
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert!(core.machine.identity_of(launch.pid).is_some());
    assert_eq!(
        adapter(&core, &started["terminal"]).unwrap()["codex_scoped_hooks"],
        true,
        "the launch did not use the replacement Codex version"
    );
}

/// Event: the computer starts again, nobody is there, and Codex does not answer the first time. The
/// agent waits as for anything else that passes, on its own account and on the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_tries_again_when_codex_says_nothing_about_its_settings() {
    for own_has_room in [true, false] {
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
                let mut interactive = processes.interactive.lock().unwrap();
                interactive.insert(pid, stamp.start);
            }
        });
        let mut owner = core.owner().await;
        let project = core.project("team");
        let own = Account::create_codex(&mut owner, "codex-own").await;
        let next = Account::create_codex(&mut owner, "codex-next").await;
        for account in [&own, &next] {
            account.catalogue(&["gpt-6.2-sol"]);
            account.reading(&core, 20, now() + 3_600_000);
        }
        plan(&core, &project, &[(&own, None), (&next, None)], &[], true);
        let args = json!({"project_id":project, "role":{"key":"worker","title":"Worker"},
            "client":"codex", "cwd":{"kind":"project"}});
        let started = ok(&owner.mutation("agent.start", args, Uuid::now_v7()).await).clone();
        assert_account(&started, &own);
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&own, &launch);
        let terminal = &started["terminal"];
        wait("the running Codex generation", || {
            terminal_generation(&core, terminal, 1)
        })
        .await;
        let host = processes.live_stamp(launch.pid).unwrap();
        report_codex(&core, terminal, &launch, host, false).await;
        wait("a session that can be resumed", || {
            (adapter(&core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
        })
        .await;
        reboot_policy(&mut owner, &started).await;
        let account = if own_has_room {
            &own
        } else {
            own.reading(&core, 100, now() + 3_600_000);
            &next
        };
        let silent = account.home.join(SAYS_NOTHING);
        fs::write(&silent, "").unwrap();
        tokio::time::timeout(BOUND, async {
            owner.stream.shutdown().await?;
            tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
        })
        .await
        .expect("the old owner disconnects")
        .unwrap();
        drop(owner);
        core.restart_with_codex_processes(Some(processes.clone()));

        let attempts: i64 = wait("a recovery that waits", || {
            core.db()
                .query_row(
                    "SELECT attempts FROM recovery_episodes
                     WHERE state = 'waiting' AND wait_reason = 'busy'",
                    [],
                    |row| row.get(0),
                )
                .ok()
        })
        .await;
        assert_eq!(attempts, 0, "own account: {own_has_room}");
        assert!(launches.try_recv().is_err());

        // The next look is a minute away.
        fs::remove_file(silent).unwrap();
        core.db()
            .execute("UPDATE recovery_episodes SET due_at = 0", [])
            .unwrap();
        let resumed = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(resumed.session, launch.session);
        assert_eq!(rights(&resumed), NOTHING_SET);
        assert_eq!(
            resumed.env.get(OsStr::new("CODEX_HOME")),
            Some(account.home.as_os_str())
        );
    }
}

/// Event: a worker's next task waits until its turn ends, and Codex does not answer then. The task
/// stays in the queue and starts later, or is given back when Codex never answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_waits_for_a_codex_that_says_nothing_about_its_settings() {
    for answers_later in [true, false] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_retry_ms = 10\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        // Ten tries take about five seconds here, so the second answer waits until the case has
        // looked at the queue.
        let held = Arc::new(AtomicBool::new(answers_later));
        let (launches, asked) = counted(&core, {
            let held = held.clone();
            move |times| {
                let end = Instant::now() + BOUND;
                while times >= 2 && held.load(Ordering::Acquire) && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = Account::create_codex(&mut owner, "codex-one").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let claude = core.account(&mut owner).await;
        let (_, lead) = core
            .launch(&mut owner, &project, &claude, "lead", "lead")
            .await;
        let (mut lead, _) = core.capability(&lead).await;
        let started = begins(&mut owner, &project, &account, None).await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        proven(&core, &account, &started, &launch, false).await;

        let task = json!({"project_id":project, "kind":"research", "title":"Count the rows"});
        let created = lead.mutation("task.create", task, Uuid::now_v7()).await;
        let task = ok(&created)["task"]["id"].clone();
        let gives = json!({"task_id":task, "purpose":"work",
            "to":{"kind":"role","role_id":started["role"]["id"]}});
        let given = lead
            .mutation("task.dispatch", gives.clone(), Uuid::now_v7())
            .await;
        ok(&given);
        let (mut worker, _) = core.capability(&launch).await;
        let hand_in = json!({"task_id":task, "result":"ready", "summary":"Ready",
            "report":"Two rows"});
        ok(&worker
            .mutation("task.return", hand_in, Uuid::now_v7())
            .await);
        let queued = lead.mutation("task.dispatch", gives, Uuid::now_v7()).await;
        assert_eq!(ok(&queued)["queued_dispatch"]["state"], "queued");

        let silent = account.home.join(SAYS_NOTHING);
        fs::write(&silent, "").unwrap();
        let before = asked.load(Ordering::Acquire);
        let payload = json!({"type":"agent-turn-complete", "thread-id":launch.session,
            "turn-id":Uuid::now_v7()});
        owner
            .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
                "terminal_id":started["terminal"]["id"], "generation":1,
                "source":"codex_notify", "event":null, "payload":payload,
                "truncated":false, "payload_bytes":payload.to_string().len(),
            }}))
            .await;
        let entry = || -> (String, Option<String>) {
            core.db()
                .query_row("SELECT state, error FROM task_dispatch_queue", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .unwrap()
        };
        wait("a second question", || {
            (asked.load(Ordering::Acquire) - before >= 2).then_some(())
        })
        .await;
        if answers_later {
            assert_eq!(entry(), ("queued".into(), None));
            fs::remove_file(silent).unwrap();
            held.store(false, Ordering::Release);
            let resumed = launches.recv_timeout(BOUND).unwrap();
            assert_eq!(resumed.session, launch.session);
            assert_eq!(rights(&resumed), NOTHING_SET);
        } else {
            let error = wait("the refusal", || {
                let (state, error) = entry();
                (state == "refused").then_some(error)
            })
            .await;
            let error: Value = serde_json::from_str(&error.unwrap()).unwrap();
            assert_eq!(error["details"]["what"], "permission_resume_unread");
            assert_eq!(asked.load(Ordering::Acquire) - before, 10);
            assert!(launches.try_recv().is_err());
        }
    }
}
