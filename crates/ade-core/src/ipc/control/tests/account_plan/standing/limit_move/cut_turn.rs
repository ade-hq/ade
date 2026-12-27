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
    for payer in ["apiKey", ANOTHER_PROVIDER] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let payer_reads = Arc::new(AtomicUsize::new(0));
        let launches = fake_codex_with_probe(&core, {
            let payer_reads = payer_reads.clone();
            move |ctx| {
                if ctx
                    .environment()
                    .get(OsStr::new("CODEX_HOME"))
                    .is_some_and(|home| Path::new(home).join(SIGNED_IN_WITH).is_file())
                {
                    payer_reads.fetch_add(1, Ordering::AcqRel);
                }
            }
        });
        let mut owner = core.owner().await;
        let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
        fs::write(target.home.join(SIGNED_IN_WITH), payer).unwrap();
        play(&mut role, "menu_open", in_an_hour()).await;
        let stayed = wait("the payer refusal or a Codex launch", || {
            if launches.try_recv().is_ok() {
                return Some(false);
            }
            (!blocks(&core, &role).is_empty()).then_some(true)
        })
        .await;
        assert!(
            stayed,
            "Codex started without a verified subscription: {payer}"
        );
        assert_refusal(
            &core,
            &role,
            &pair,
            &target,
            &packs,
            &launches,
            "billing_route_unknown",
        )
        .await;
        assert!(
            payer_reads.load(Ordering::Acquire) > 0,
            "Codex was asked which payer it would use: {payer}"
        );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_cut_turn_goes_on_once_room_is_proved_after_its_reset() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    assert_reset_switch_off(&core, &role);
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;

    show_room_and_age_proof(&core, &pair, &role, 3).await;
    assert_continued(&core, &role, &pair, &restored, 4).await;
    assert_reset_switch_off(&core, &role);
    assert!(launches.try_recv().is_err());
}

fn assert_reset_switch_off(core: &Core, role: &Role) {
    let policy = store(core)
        .lock()
        .unwrap()
        .recovery_policy(role.id.as_str().unwrap())
        .unwrap();
    assert!(!policy.is_some_and(|policy| policy.on_reset));
}

fn age_cut_limit(core: &Core, pair: &Pair, role: &Role, generation: u64) -> i64 {
    let since = now() - 120 * MINUTE;
    let reset = now() - 30 * MINUTE;
    let aged = under_lock(core, || {
        let aged = core
            .db()
            .execute(
                "UPDATE generations SET launch = json_set(launch,
                '$.adapter.carried_limit.since', ?2,
                '$.adapter.carried_limit.resets_at', ?3,
                '$.adapter.binding.state_since', ?4,
                '$.adapter.binding.limit.resets_at', ?5)
             WHERE terminal_id = ?1 AND n = ?6
               AND json_type(launch, '$.adapter.carried_limit') = 'object'",
                params![
                    role.terminal["id"].as_str(),
                    since,
                    reset,
                    timestamp(since),
                    timestamp(reset),
                    i64::try_from(generation).unwrap()
                ],
            )
            .unwrap();
        pair.first.reading_at(core, 100, reset, reset - MINUTE);
        aged
    });
    assert_eq!(
        aged, 1,
        "the previous limit is carried on the restored session"
    );
    reset
}

async fn show_room_and_age_proof(core: &Core, pair: &Pair, role: &Role, generation: u64) {
    let reset = age_cut_limit(core, pair, role, generation);
    two_looks(core).await;
    assert_no_launch(core);
    prove_room(core, pair, reset, now()).await;
    assert_no_launch(core);
    core.service().pty.age_reset_proofs(MINUTE + 1);
}

async fn prove_room(core: &Core, pair: &Pair, reset: i64, read_at: i64) {
    let proofs = traced(core, PROVED);
    five_hour(core, &pair.first, (20, reset + FIVE_HOURS), read_at);
    wait("proof of room for the restored Claude session", || {
        (traced(core, PROVED) > proofs).then_some(())
    })
    .await;
}

async fn assert_continued(
    core: &Core,
    role: &Role,
    pair: &Pair,
    restored: &Launch,
    generation: u64,
) {
    let continued = last_launch(core);
    assert_resume(&continued, &pair.first, restored);
    let line = told_to_go_on(core, false);
    assert_eq!(first_message(&continued), Some(line.as_str()));
    let terminal = json!({"id":role.terminal["id"],"generation":generation});
    let _peer = verified_claude(core, &terminal, &continued, true).await;
    two_looks(core).await;
    assert_no_launch(core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_the_plan_off_holds_a_restored_cut_even_with_reset_recovery_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, _) = setup(&core, &mut owner).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        false,
    );

    show_room_and_age_proof(&core, &pair, &role, 3).await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 4).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_cut_requires_a_new_subscription_answer() {
    for method in ["silent", "api_key"] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let vendor = with_readings(&mut core);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (pair, mut role, _, _) = setup(&core, &mut owner).await;
        play(&mut role, "menu_open", in_an_hour()).await;
        let _ = received(&launches);
        let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
        *vendor.method.lock().unwrap() = Some(method);
        let refused = traced(&core, "recovery.standing_restart_unpaid");
        show_room_and_age_proof(&core, &pair, &role, 3).await;
        wait("the fresh subscription check refused the restart", || {
            (traced(&core, "recovery.standing_restart_unpaid") > refused).then_some(())
        })
        .await;
        assert_no_launch(&core);
        assert!(
            terminal_generation(&core, &role.terminal, 4).is_none(),
            "{method}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_room_does_not_continue_the_restored_cut() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let reset = age_cut_limit(&core, &pair, &role, 3);
    two_looks(&core).await;
    prove_room(&core, &pair, reset, now() - 20 * MINUTE).await;
    core.service().pty.age_reset_proofs(MINUTE + 1);
    two_looks(&core).await;
    assert_no_launch(&core);
    five_hour(&core, &pair.first, (20, reset + FIVE_HOURS), now());
    assert_continued(&core, &role, &pair, &restored, 4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_cut_turn_continuation_tells_the_person_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let service = core.service();
    service.notifications.test_capture(&service);
    let terminal = role.terminal["id"].as_str().unwrap();
    let before_stop = service.pty.park_restart_of(terminal);
    show_room_and_age_proof(&core, &pair, &role, 3).await;
    assert!(before_stop.parks_within(BOUND));
    let after_stop = service.pty.park_restart_of(terminal);
    before_stop.open();
    assert!(after_stop.parks_within(BOUND));
    let root = core.root.path();
    core.machine
        .move_program(root.join("bin/claude"), root.join("elsewhere/claude"));
    after_stop.open();
    let notices = wait("the failed continuation notice", || {
        let shown = service.notifications.test_shown();
        (!shown.is_empty()).then_some(shown)
    })
    .await;
    assert_eq!(notices.len(), 1);
    two_looks(&core).await;
    assert_eq!(traced(&core, "notifications.cut_turn_reset_failed"), 1);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_cancels_the_restored_cut_reset() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    role.terminal["generation"] = json!(3);
    stopped(&mut owner, &role).await;
    under_lock(&core, || {
        // The same persisted stop intent must win if the core died before finishing the stop.
        core.db()
            .execute(
                "UPDATE generations SET end_reason = 'core_crash' WHERE terminal_id = ?1 AND n = 3",
                [role.terminal["id"].as_str()],
            )
            .unwrap();
    });
    let reset = age_cut_limit(&core, &pair, &role, 3);
    five_hour(&core, &pair.first, (20, reset + FIVE_HOURS), now());
    drop(owner);
    restart_from_crash_image(&mut core);
    let _owner = core.owner().await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 4).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orderly_close_cancels_the_restored_cut_reset_even_after_room_returns() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    ok(&owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await);
    restart_after_window_close(&mut core, &role, &[3]);
    let _owner = core.owner().await;
    let tab = role.terminal["id"].as_str().unwrap();
    let reason = store(&core)
        .lock()
        .unwrap()
        .recovery_mark(tab, 3)
        .unwrap()
        .stop;
    assert_eq!(reason.as_deref(), Some("window_close"));
    let reset = age_cut_limit(&core, &pair, &role, 3);
    five_hour(&core, &pair.first, (20, reset + FIVE_HOURS), now());
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 4).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_crash_preserves_the_one_cut_turn_continuation() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    drop(owner);
    restart_from_crash_image(&mut core);
    let _owner = core.owner().await;
    let reopened = last_launch(&core);
    assert_resume(&reopened, &pair.first, &restored);
    assert_eq!(first_message(&reopened), None);
    let terminal = json!({"id":role.terminal["id"],"generation":4});
    let _peer = verified_claude(&core, &terminal, &reopened, true).await;
    show_room_and_age_proof(&core, &pair, &role, 4).await;
    assert_continued(&core, &role, &pair, &reopened, 5).await;
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orderly_shutdown_during_the_evidence_wait_keeps_the_role_stopped() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (_, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    wait("the successor to be recorded", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    prepare_window_close_while_codex_is_quiet(&mut owner).await;
    restart_after_window_close(&mut core, &role, &[1, 2]);
    assert_closed_cut_turn(&core, &role).await;
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orderly_restart_during_the_evidence_wait_restores_the_cut_turn_once() {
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
    core.restart();
    let owner = core.owner().await;
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    show_room_and_age_proof(&core, &pair, &role, 3).await;
    assert_continued(&core, &role, &pair, &restored, 4).await;
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 5).is_none());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orderly_restart_preserves_the_restored_cut_reset_and_its_hint() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let reset = shown_cut_reset(&mut owner, &pair, &role).await;
    assert!(reset.is_string(), "the reset time is shown before restart");
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    let reopened = last_launch(&core);
    assert_resume(&reopened, &pair.first, &restored);
    assert_eq!(first_message(&reopened), None);
    let terminal = json!({"id":role.terminal["id"],"generation":4});
    let peer = verified_claude(&core, &terminal, &reopened, true).await;
    assert_eq!(shown_cut_reset(&mut owner, &pair, &role).await, reset);
    show_room_and_age_proof(&core, &pair, &role, 4).await;
    assert_continued(&core, &role, &pair, &reopened, 5).await;
    drop(peer);
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 6).is_none());
    assert!(launches.try_recv().is_err());
}

async fn shown_cut_reset(owner: &mut Client, pair: &Pair, role: &Role) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["cut_turn_reset_at"].clone()
}

fn restart_after_window_close(core: &mut Core, role: &Role, marked: &[i64]) {
    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
    {
        // Startup has a second chance to mark a saved close, including after a crash.
        // Read the ordered shutdown's marks before that recovery can write them.
        let db = rusqlite::Connection::open(&core.store).unwrap();
        for generation in marked {
            let reason: String = db
                .query_row(
                    "SELECT stop_reason FROM recovery_marks WHERE terminal_id = ?1 AND generation = ?2",
                    rusqlite::params![role.terminal["id"].as_str(), generation],
                    |row| row.get(0),
                )
                .expect("orderly close marked the cut turn before restart");
            assert_eq!(reason, "window_close");
        }
    }
    start_after_stop(core);
}

async fn prepare_window_close_while_codex_is_quiet(owner: &mut Client) {
    use crate::ipc::{Carrier, Local, Receive};

    owner.id += 1;
    let id = owner.id;
    owner
        .send(&json!({
            "t":"req", "id":id, "op":"core.prepare_window_close", "args":{},
            "op_id":Uuid::now_v7()
        }))
        .await;
    // This Codex gives no idle or Escape evidence. The close can spend five seconds waiting
    // for rest and eight more waiting after Escape, which is longer than Client::read allows.
    let mut carrier = Local::new(&mut owner.stream);
    let reply = tokio::time::timeout(
        Duration::from_secs(20),
        carrier.receive(crate::ipc::default_limits().max_frame_bytes),
    )
    .await
    .expect("the window close answered after waiting for quiet Codex");
    let Receive::Text(reply) = reply else {
        panic!("the window close connection ended before its reply");
    };
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["id"], id);
    ok(&reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_stop_left_on_disk_owns_the_cut_turn_after_a_crash() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (_, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    wait("the unconfirmed successor", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    prepare_window_close_while_codex_is_quiet(&mut owner).await;
    // The window never requested a fresh Codex conversation. The captured generation cannot
    // reopen its unverified session, and startup must not revive Claude instead.
    restart_from_crash_image(&mut core);
    assert_closed_cut_turn(&core, &role).await;
    assert!(launches.try_recv().is_err());
}

async fn assert_closed_cut_turn(core: &Core, role: &Role) {
    let _owner = core.owner().await;
    let marked: Vec<String> = {
        let db = core.db();
        let mut select = db
            .prepare(
                "SELECT stop_reason FROM recovery_marks
             WHERE terminal_id = ?1 AND generation IN (1,2) ORDER BY generation",
            )
            .unwrap();
        select
            .query_map([role.terminal["id"].as_str()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(marked, ["window_close", "window_close"]);
    assert_no_launch(core);
    assert!(terminal_generation(core, &role.terminal, 3).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_restore_tells_the_person_once_and_leaves_the_role_stopped() {
    for (language, words) in [
        (
            "en",
            "worker is not working: Codex did not begin work, and the Claude Code session could not be brought back. Start the agent yourself.",
        ),
        (
            "ru",
            "worker не работает: Codex не начал работу, а сеанс Claude Code вернуть не удалось. Запустите агента сами.",
        ),
    ] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (_, mut role, _, _) = setup(&core, &mut owner).await;
        {
            let service = core.service();
            let state = &service.platform.paths.dirs().state;
            fs::write(
                state.join("ui-settings.json"),
                json!({"language":language}).to_string(),
            )
            .unwrap();
            service.notifications.test_capture(&service);
        }
        play(&mut role, "menu_open", in_an_hour()).await;
        let _ = received(&launches);
        let root = core.root.path();
        core.machine
            .move_program(root.join("bin/claude"), root.join("elsewhere/claude"));
        let notices = wait("the notice that Claude could not be restored", || {
            let shown = core.service().notifications.test_shown();
            (!shown.is_empty()).then_some(shown)
        })
        .await;
        assert_eq!(notices, [words]);
        assert_eq!(traced(&core, "notifications.cut_turn_stopped"), 1);
        drop(owner);
        core.restart();
        let _owner = core.owner().await;
        assert_no_launch(&core);
        assert!(launches.try_recv().is_err());
        assert_eq!(traced(&core, "notifications.cut_turn_stopped"), 1);
    }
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
    start_after_stop(core);
}

fn start_after_stop(core: &mut Core) {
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
) -> Launch {
    let resumed = last_launch(core);
    assert_resume(&resumed, &pair.first, &role.launch);
    assert_eq!(first_message(&resumed), None);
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
    resumed
}
