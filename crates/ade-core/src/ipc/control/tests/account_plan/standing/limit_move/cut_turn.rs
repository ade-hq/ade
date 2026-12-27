//! A verified stop before Claude's idle report can hand off its unfinished turn.
use super::super::super::keep_model::window_ends;
use super::*;

const MODEL: &str = "gpt-6.2-sol";

async fn setup(core: &Core, owner: &mut Client) -> (Pair, Role, Account, Arc<AtomicUsize>) {
    let packs = pack_git(core, true);
    core.service().pty.test_queue_turn_gates();
    let pair = Pair::claude(core, owner, false).await;
    let target = Account::register(core, owner, "codex", AccountClient::Codex, false).await;
    target.catalogue(&[MODEL]);
    target.reading(core, 20, in_an_hour());
    let role = worker(core, owner, &pair, "worker").await;
    pair.second.reading(core, 100, in_an_hour());
    plan(
        core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        true,
    );
    (pair, role, target, packs)
}

fn received(launches: &mpsc::Receiver<Launch>) -> Launch {
    launches
        .recv_timeout(BOUND)
        .expect("Codex must start after Claude's turn was cut")
}

fn git_with_uncommitted_file(core: &Core) {
    let project = core.root.path().canonicalize().unwrap().join("team");
    core.machine.register_program(
        core.root.path().join("bin/git"),
        Arc::new(move |ctx: ProcCtx, args| {
            let response = match args.last().map(String::as_str) {
                Some("--version") => "git version 2.49.0\n".into(),
                Some("--show-toplevel") => format!("{}\n", project.display()),
                Some("--git-common-dir") => format!("{}\n", project.join(".git").display()),
                Some("origin") => "https://github.com/example/team.git\n".into(),
                _ if args.iter().any(|arg| arg == "status") => {
                    "# branch.oid (initial)\0? uncommitted.txt\0".into()
                }
                _ if args.iter().any(|arg| {
                    matches!(arg.as_str(), "check-ignore" | "ls-files" | "--git-path")
                }) =>
                {
                    String::new()
                }
                _ => {
                    ctx.exit(1);
                    return;
                }
            };
            ctx.write_out(response.as_bytes()).unwrap();
            ctx.exit(0);
        }),
    );
}

async fn refused(
    core: &Core,
    role: &mut Role,
    pair: &Pair,
    target: &Account,
    packs: &AtomicUsize,
    launches: &mpsc::Receiver<Launch>,
    (reset, reason): (i64, &str),
) {
    play(role, "menu_open", reset).await;
    assert_refusal(core, role, pair, target, packs, launches, reason).await;
}

async fn assert_refusal(
    core: &Core,
    role: &Role,
    pair: &Pair,
    target: &Account,
    packs: &AtomicUsize,
    launches: &mpsc::Receiver<Launch>,
    reason: &str,
) {
    let skipped = wait("the reason why nothing moved", || {
        Some(blocks(core, role).pop()?.0)
    })
    .await;
    let skipped = skipped.as_array().unwrap();
    for (account, why) in [(target, reason), (&pair.second, "reading_full")] {
        assert!(
            skipped
                .iter()
                .any(|skip| skip["account_id"] == account.id && skip["reason"] == why),
            "{skipped:?}"
        );
    }
    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is(core, role);
    assert_no_launch(core);
    assert_eq!(packs.load(Ordering::Acquire), 0, "no handover was begun");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cut_turn_keeps_its_worktree_and_is_named_in_the_pack() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, _) = setup(&core, &mut owner).await;
    git_with_uncommitted_file(&core);
    let change = core.root.path().join("team/uncommitted.txt");
    fs::write(&change, "unfinished work\n").unwrap();

    play(&mut role, "menu_open", in_an_hour()).await;
    let launched = received(&launches);
    assert_eq!(
        launched.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
    assert_model(&launched, MODEL);
    assert_ne!(launched.session, role.launch.session);
    assert_eq!(fs::read_to_string(change).unwrap(), "unfinished work\n");

    let pack: String = core
        .db()
        .query_row(
            "SELECT pack_dir FROM role_handovers WHERE role_id=?1 AND from_generation=1",
            [role.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let pack = PathBuf::from(pack);
    let brief = fs::read_to_string(pack.join("handover.md")).unwrap();
    assert!(brief.contains("The usage limit cut this turn short."));
    assert!(
        fs::read_to_string(pack.join("worktree.md"))
            .unwrap()
            .contains("uncommitted.txt")
    );
    assert!(launched.args.iter().any(|arg| arg.contains("handover.md")));

    let terminal = json!({"id":role.terminal["id"], "generation":2});
    prove_codex(&core, &terminal, &launched, false).await;
    let started = json!({"role":{"id":role.id},"terminal":role.terminal});
    assert_eq!(finished_handover(&core, &started), None);
    let began_at = now() + 1;
    let dir = target.home.join("sessions/2026/12/18");
    fs::create_dir_all(&dir).unwrap();
    let meta =
        json!({"type":"session_meta", "payload":{"id":launched.session,"model_provider":"openai"}});
    let began = json!({"type":"event_msg", "timestamp":timestamp(began_at), "payload":{"type":"task_started","turn_id":"cut-turn"}});
    fs::write(
        dir.join(format!(
            "rollout-2026-12-18T00-00-00-{}.jsonl",
            launched.session
        )),
        format!("{meta}\n{began}\n"),
    )
    .unwrap();
    assert_eq!(
        wait("the cut-turn handover to finish", || finished_handover(
            &core, &started
        ))
        .await,
        ("other_client".into(), 1)
    );
    assert!(pending_failback(&core, &started));
    assert_no_launch(&core);

    let rollout = dir.join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launched.session
    ));
    let mut rows = fs::read_to_string(&rollout).unwrap();
    for (role, kind, words) in [
        ("user", "input_text", "Finish the fixture work"),
        ("assistant", "output_text", "The fixture work is complete"),
    ] {
        let entry = json!({"type":"response_item","timestamp":timestamp(now()),
            "payload":{"type":"message","role":role,"content":[{"type":kind,"text":words}]}});
        rows.push_str(&format!("{entry}\n"));
    }
    fs::write(rollout, rows).unwrap();
    codex_notify(&mut owner, &terminal, &launched.session).await;
    window_ends(&core, &pair.first, &started, 1);
    let returned = wait("the single return from the cut-turn handover", || {
        check_gates(&core, &pair.project);
        core.launches.try_recv().ok()
    })
    .await;
    assert_home(&returned, &pair.first);
    assert_ne!(returned.session, role.launch.session);
    assert_ne!(returned.session, launched.session);
    let returned_tab = json!({"id":terminal["id"],"generation":3});
    let mut peer = verified_claude(&core, &returned_tab, &returned, false).await;
    idle(&core, &mut peer, &returned_tab, &returned).await;
    check_gates(&core, &pair.project);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_in_under_thirty_minutes_keeps_claude_at_its_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    let reset = now() / 1_000 * 1_000 + 29 * MINUTE;

    refused(
        &core,
        &mut role,
        &pair,
        &target,
        &packs,
        &launches,
        (reset, "reset_soon"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_during_the_cut_turn_preflight_cancels_the_handover() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (_, mut role, _, _) = setup(&core, &mut owner).await;
    let gate = core
        .service()
        .pty
        .park_attempt_of(role.id.as_str().unwrap());

    play(&mut role, "menu_open", in_an_hour()).await;
    let checking = gate.parks_within(BOUND);
    let old_is_running = terminal_generation(&core, &role.terminal, 1).is_some();
    if checking && old_is_running {
        presses(&core, &role, b"draft");
    }
    gate.open();
    assert!(checking, "Codex must be checked while Claude still stands");
    assert!(old_is_running, "Claude was stopped before the check");

    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_that_fails_its_preflight_leaves_the_cut_turn_in_claude() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    let gate = core
        .service()
        .pty
        .park_attempt_of(role.id.as_str().unwrap());
    play(&mut role, "menu_open", in_an_hour()).await;
    let parked = gate.parks_within(BOUND);
    let running = terminal_generation(&core, &role.terminal, 1).is_some();
    if parked && running {
        let root = core.root.path();
        core.machine
            .move_program(root.join("bin/codex"), root.join("elsewhere/codex"));
    }
    gate.open();
    assert!(
        parked && running,
        "the start was checked with Claude still running"
    );
    assert_refusal(
        &core,
        &role,
        &pair,
        &target,
        &packs,
        &launches,
        "unavailable",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extra_charges_are_not_assumed_free_for_a_cut_turn() {
    for overage in ["unknown", "possible"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":target.id,"overage":overage}),
            )
            .await);
        refused(
            &core,
            &mut role,
            &pair,
            &target,
            &packs,
            &launches,
            (in_an_hour(), "metered"),
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_spend_approval_does_not_admit_the_automatic_handover() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id,"overage":"possible"}),
        )
        .await);
    let (_, lead) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "pm")
        .await;
    let (mut lead, _) = core.capability(&lead).await;
    let asked = lead
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project,
                "role":{"key":"manual-worker","title":"Manual worker"},
                "client":"codex", "account_id":target.id, "model":MODEL,
                "cwd":{"kind":"project"}, "control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    let approval = asked["error"]["details"]["approval_id"]
        .as_str()
        .expect("a spend approval");
    ok(&owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":"approve"}),
        )
        .await);
    refused(
        &core,
        &mut role,
        &pair,
        &target,
        &packs,
        &launches,
        (in_an_hour(), "metered"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_or_unverified_codex_payer_cannot_take_a_cut_turn() {
    for config in [
        "forced_login_method = 'api'",
        "profile = 'local'\n[profiles.local]\nmodel_provider = 'local'",
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
        fs::write(
            target.home.join("config.toml"),
            format!("model_catalog_json = 'fixture-models.json'\n{config}\n"),
        )
        .unwrap();
        refused(
            &core,
            &mut role,
            &pair,
            &target,
            &packs,
            &launches,
            (in_an_hour(), "billing_route_unknown"),
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_successor_restores_the_original_session_without_another_attempt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    wait("the successor to be recorded", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    let order = core.service().pty.project_role_operations(&pair.project);
    let free = tokio::time::timeout(
        Duration::from_secs(1),
        wait("the project lock during the evidence wait", || {
            order.try_lock().ok().map(drop)
        }),
    )
    .await;
    assert!(free.is_ok(), "the evidence wait locked the project");
    assert_brought_back(&core, &role, &pair, &launches, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_refused_after_the_stop_restores_the_original_session() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    let gate = core
        .service()
        .pty
        .park_attempt_of(role.terminal["id"].as_str().unwrap());
    play(&mut role, "menu_open", in_an_hour()).await;
    let stopped =
        gate.parks_within(BOUND) && terminal_generation(&core, &role.terminal, 1).is_none();
    if stopped {
        let root = core.root.path();
        core.machine
            .move_program(root.join("bin/codex"), root.join("elsewhere/codex"));
    }
    gate.open();
    assert!(stopped, "the fault belongs after Claude stops");
    assert_brought_back(&core, &role, &pair, &launches, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_restores_a_cut_turn_whose_successor_never_proved_work() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    wait("the successor to be recorded", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    drop(owner);
    restart_from_crash_image(&mut core);
    assert_brought_back(&core, &role, &pair, &launches, 3).await;
}

fn restart_from_crash_image(core: &mut Core) {
    // Capture the committed database with Claude already stopped and Codex still provisional.
    // The in-process fixture needs a clean thread teardown. Its shutdown writes cannot be part
    // of the next startup's input, as they would never have happened after a crash.
    let snapshot = core.root.path().join("crash-image.sqlite3");
    core.db()
        .execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])
        .unwrap();
    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
    fs::copy(snapshot, &core.store).unwrap();
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let (service, thread) = Core::serve(
        core.machine.another_instance(),
        &bin,
        core.program_files.as_deref(),
        core.without_program_files,
        None,
    );
    core.service = service;
    core.thread = Some(thread);
}

async fn assert_brought_back(
    core: &Core,
    role: &Role,
    pair: &Pair,
    launches: &mpsc::Receiver<Launch>,
    generation: u64,
) {
    let resumed = last_launch(core);
    assert_resume(&resumed, &pair.first, &role.launch);
    let (skipped, active) = wait("the failed handover reason", || blocks(core, role).pop()).await;
    assert!(active);
    assert_eq!(skipped[0]["reason"], "successor_did_not_start");
    let terminal = json!({"id":role.terminal["id"], "generation":generation});
    let _peer = verified_claude(core, &terminal, &resumed, true).await;
    assert_eq!(
        adapter(core, &terminal).unwrap()["binding"]["state"],
        "at_limit"
    );
    assert!(
        launches.try_recv().is_err(),
        "there was a second handover attempt"
    );
}
