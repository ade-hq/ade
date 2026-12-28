//! A verified stop before Claude's idle report can hand off its unfinished turn.
use super::super::super::{
    extra_usage::store_program_no,
    failed_answers::agy_with_catalogue,
    keep_model::{policy, window_ends},
};
use super::*;
use std::io::Write as _;

const MODEL: &str = "gpt-6.2-sol";

async fn setup(core: &Core, owner: &mut Client) -> (Pair, Role, Account, Arc<AtomicUsize>) {
    setup_with_codex(core, owner, false, None).await
}

async fn setup_with_codex(
    core: &Core,
    owner: &mut Client,
    shared_history: bool,
    model: Option<&str>,
) -> (Pair, Role, Account, Arc<AtomicUsize>) {
    let packs = pack_git(core, true);
    core.service().pty.test_queue_turn_gates();
    let pair = Pair::claude(core, owner, false).await;
    let target = if shared_history {
        // Reboot recovery proves the saved thread in ADE's shared store.
        // Recovery of an added Codex folder is covered by ADE-1074.
        let target = Account::create_codex(owner, "codex").await;
        set_codex_room(core, &target);
        target
    } else {
        successor(core, owner, "codex").await
    };
    let role = if let Some(model) = model {
        let args = json!({"project_id":pair.project,"role":{"key":"worker","title":"worker"},
            "client":"claude_code","model":model,"effort":"high","account_id":pair.first.id,
            "cwd":{"kind":"project"},"control":{"set":"worker"}});
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response);
        let launch = last_launch(core);
        let terminal = started["terminal"].clone();
        let peer = verified_claude(core, &terminal, &launch, false).await;
        Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        }
    } else {
        worker(core, owner, &pair, "worker").await
    };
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

async fn successor(core: &Core, owner: &mut Client, name: &str) -> Account {
    let target = Account::register(core, owner, name, AccountClient::Codex, false).await;
    set_codex_room(core, &target);
    target
}

fn set_codex_room(core: &Core, target: &Account) {
    target.catalogue(&[MODEL]);
    target.reading(core, 20, in_an_hour());
    store_program_no(core, target, now());
}

fn forget_charge_answer(core: &Core, account: &Account) {
    under_lock(core, || {
        core.db()
            .execute(
                "UPDATE accounts SET extra_charge_evidence =
                    json_remove(extra_charge_evidence, '$.program') WHERE id = ?1",
                [&account.id],
            )
            .unwrap();
    });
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
    let choices: Vec<_> = skipped
        .as_array()
        .unwrap()
        .iter()
        .map(|skip| (&skip["account_id"], &skip["reason"]))
        .collect();
    assert_eq!(
        choices,
        [
            (&json!(target.id), &json!(reason)),
            (&json!(pair.second.id), &json!("reading_full")),
        ]
    );
    assert_eq!(block_signal(core, role), "claude_cut_turn_handover");
    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is(core, role);
    assert_no_launch(core);
    assert_eq!(packs.load(Ordering::Acquire), 0, "no handover was begun");
    assert_eq!(
        traced(core, "notifications.owner_move_blocked"),
        0,
        "a refused cut turn notified the person"
    );
    assert!(launches.try_recv().is_err());
}

fn block_signal(core: &Core, role: &Role) -> String {
    core.db()
        .query_row(
            "SELECT json_extract(evidence, '$.signal') FROM account_move_blocks
             WHERE terminal_id = ?1 ORDER BY created_at DESC LIMIT 1",
            [role.terminal["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cut_turn_keeps_its_worktree_and_is_named_in_the_pack() {
    pack_and_return(None, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_cut_turn_return_waits_for_its_observed_model() {
    pack_and_return(Some("claude-opus-5-5"), None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_cut_turn_return_stays_due_through_a_core_restart() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::Finished)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_turn_return_after_restart_waits_for_the_resumed_codex_turn() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::Interrupted)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_return_goes_back_once_after_a_silent_codex_restart() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::Ordinary)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_codex_restart_waits_for_the_claude_reset_before_returning() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::BeforeReset)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabling_the_plan_holds_a_return_after_a_silent_codex_restart() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::PlanOff)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_input_holds_a_return_after_a_silent_codex_restart() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::Typed)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_stop_holds_a_return_after_a_silent_codex_restart() {
    pack_and_return(Some("claude-opus-5-5"), Some(RebootTurn::Stopped)).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RebootTurn {
    Finished,
    Interrupted,
    Ordinary,
    BeforeReset,
    PlanOff,
    Typed,
    Stopped,
}

fn record_codex_turn(rollout: &Path, turn: &str, prompt: &str, reply: Option<&str>) {
    let mut rows = fs::OpenOptions::new().append(true).open(rollout).unwrap();
    let began_at = now();
    let began = json!({"type":"event_msg", "timestamp":timestamp(began_at),
        "payload":{"type":"task_started","turn_id":turn}});
    writeln!(rows, "{began}").unwrap();
    let user = json!({"type":"response_item","timestamp":timestamp(now()),
        "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":prompt}]}});
    writeln!(rows, "{user}").unwrap();
    if let Some(reply) = reply {
        let assistant = json!({"type":"response_item","timestamp":timestamp(now()),
            "payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":reply}]}});
        writeln!(rows, "{assistant}").unwrap();
        let ended = json!({"type":"event_msg", "timestamp":timestamp(now().max(began_at + 1)),
            "payload":{"type":"task_complete","turn_id":turn}});
        writeln!(rows, "{ended}").unwrap();
    }
}

async fn look_for_return(core: &Core, project: &str) {
    let service = core.service();
    let scope = GateScope::Project(project.into());
    tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
        .await
        .unwrap();
}

async fn pack_and_return(observed: Option<&str>, restart: Option<RebootTurn>) {
    let mut core = if restart.is_some() {
        Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_watch_ms = 200\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        )
    } else {
        Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS)
    };
    let processes = restart.map(|turn| {
        let processes = Arc::new(RebootCodexProcesses {
            machine: core.machine.clone(),
            program: core.root.path().canonicalize().unwrap().join("bin/codex"),
            interactive: Mutex::default(),
        });
        core.service().set_test_codex_processes(processes.clone());
        (turn, processes)
    });
    let launches = fake_codex_with_hooks(&core, |_| {}, {
        let processes = processes
            .as_ref()
            .map(|(_, processes)| Arc::downgrade(processes));
        move |pid, _| {
            if let Some(processes) = processes.as_ref().and_then(std::sync::Weak::upgrade) {
                let stamp = processes.live_stamp(pid).unwrap();
                processes
                    .interactive
                    .lock()
                    .unwrap()
                    .insert(pid, stamp.start);
            }
        }
    });
    let mut owner = core.owner().await;
    let ordinary = restart == Some(RebootTurn::Ordinary);
    let (pair, mut role, target, _) = setup_with_codex(
        &core,
        &mut owner,
        restart.is_some(),
        observed.filter(|_| ordinary),
    )
    .await;
    if let Some(model) = observed {
        status_line(&mut role, json!({"model":{"id":model}})).await;
        wait("the original Claude model from the status line", || {
            let adapter = adapter(&core, &role.terminal)?;
            (adapter["observed_model"] == model).then_some(())
        })
        .await;
    } else {
        let source = adapter(&core, &role.terminal).unwrap();
        assert!(source["observed_model"].is_null());
        assert!(source["binding"]["model"].is_null());
        policy(&core, |policy| {
            policy["owner"]["allow_fable"] = json!(false);
            let options = policy["kinds"]["implementation"].as_array_mut().unwrap();
            let fable = options
                .iter()
                .position(|row| row["model"] == "claude-fable-5-2")
                .unwrap();
            let forbidden = options.remove(fable);
            options.insert(0, forbidden);
        });
    }
    git_with_uncommitted_file(&core);
    let change = core.root.path().join("team/uncommitted.txt");
    fs::write(&change, "unfinished work\n").unwrap();

    let reset = in_an_hour();
    pair.first.reading(&core, 20, reset);
    if ordinary {
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        under_lock(&core, || pair.first.reading(&core, 100, reset));
        check_gates(&core, &pair.project);
    } else {
        play(&mut role, "menu_open", reset).await;
    }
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
    assert_eq!(
        brief.contains("The usage limit cut this turn short."),
        !ordinary
    );
    assert!(
        fs::read_to_string(pack.join("worktree.md"))
            .unwrap()
            .contains("uncommitted.txt")
    );
    assert!(launched.args.iter().any(|arg| arg.contains("handover.md")));

    let terminal = json!({"id":role.terminal["id"], "generation":2});
    if let Some((_, processes)) = &processes {
        wait("the running Codex generation", || {
            terminal_generation(&core, &terminal, 2)
        })
        .await;
        report_codex(
            &core,
            &terminal,
            &launched,
            processes.live_stamp(launched.pid).unwrap(),
            false,
        )
        .await;
    } else {
        prove_codex(&core, &terminal, &launched, false).await;
    }
    let started = json!({"role":{"id":role.id},"terminal":role.terminal});
    if !ordinary {
        assert_eq!(finished_handover(&core, &started), None);
    }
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
    let stop = &adapter(&core, &role.terminal).unwrap()["binding"]["gate_stop"];
    assert_eq!(stop["window"], "five_hour");
    assert_eq!(stop["resets_at"], timestamp(reset));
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
    let ended = json!({"type":"event_msg", "timestamp":timestamp(now().max(began_at + 1)),
        "payload":{"type":"task_complete","turn_id":"cut-turn"}});
    rows.push_str(&format!("{ended}\n"));
    fs::write(&rollout, rows).unwrap();
    let quiet = codex_notify(&mut owner, &terminal, &launched.session).await;
    assert!(
        quiet["met"]
            .as_array()
            .unwrap()
            .iter()
            .any(|met| met["condition"] == "turn_ended"),
        "{quiet}"
    );
    wait("Codex at rest after the completed rollout turn", || {
        let state = adapter(&core, &terminal)?["binding"]["state"].clone();
        (state == "waiting_input").then_some(())
    })
    .await;
    if let Some(model) = observed {
        policy(&core, |policy| {
            policy["paused_models"] = json!([{"client":"claude_code", "model":model,
                "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]);
        });
    }
    store_program_no(&core, &pair.first, now());
    let refused_before_reboot = matches!(
        restart,
        None | Some(RebootTurn::Finished | RebootTurn::Interrupted)
    );
    if refused_before_reboot {
        window_ends(&core, &pair.first, &started, 1);
    }
    if refused_before_reboot && observed.is_some() {
        let refused = wait(
            "a refused return while the original model is paused",
            || {
                check_gates(&core, &pair.project);
                if core.launches.try_recv().is_ok() {
                    return Some(false);
                }
                (traced(&core, "account.return_refused") > 0 || !pending_failback(&core, &started))
                    .then_some(true)
            },
        )
        .await;
        assert!(
            refused,
            "the agent started another model while its own was paused"
        );
        assert!(
            pending_failback(&core, &started),
            "a refused return spent the one return"
        );
        assert!(terminal_generation(&core, &terminal, 2).is_some());
        assert_no_launch(&core);
    }
    let return_generation = if let Some((turn, processes)) = processes {
        if turn == RebootTurn::Interrupted {
            record_codex_turn(
                &rollout,
                "interrupted-turn",
                "Check the remaining work.",
                None,
            );
        }
        reboot_policy(&mut owner, &started).await;
        tokio::time::timeout(BOUND, async {
            owner.stream.shutdown().await?;
            tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
        })
        .await
        .expect("the old owner disconnects")
        .unwrap();
        drop(owner);
        drop(role.peer);
        core.restart_with_codex_processes(Some(processes.clone()));
        assert!(
            pending_failback(&core, &started),
            "the refused return marker did not survive restart"
        );
        let resumed = launches
            .recv_timeout(BOUND)
            .expect("Codex resumes after restart");
        assert_eq!(resumed.session, launched.session);
        assert_eq!(
            resumed.env.get(OsStr::new("CODEX_HOME")),
            Some(target.home.as_os_str())
        );
        let line = restart_line(&core);
        let interrupted = turn == RebootTurn::Interrupted;
        let expected = interrupted.then_some(line.as_str());
        assert_eq!(first_message(&resumed), expected);
        let terminal = json!({"id":terminal["id"],"generation":3});
        wait("the resumed Codex generation", || {
            terminal_generation(&core, &terminal, 3)
        })
        .await;
        report_codex(
            &core,
            &terminal,
            &resumed,
            processes.live_stamp(resumed.pid).unwrap(),
            true,
        )
        .await;
        let mut owner = core.owner().await;
        wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
        let resumed_adapter = adapter(&core, &terminal).unwrap();
        assert_eq!(
            resumed_adapter["continuation"],
            if interrupted { "sent" } else { "nothing_open" }
        );
        if !interrupted {
            wait("the resumed Codex at rest", || {
                (adapter(&core, &terminal)?["binding"]["state"] == "waiting_input").then_some(())
            })
            .await;
        }
        assert_no_launch(&core);
        match turn {
            RebootTurn::PlanOff => plan(
                &core,
                &pair.project,
                &[(&pair.first, None), (&target, None), (&pair.second, None)],
                &[],
                false,
            ),
            RebootTurn::Typed => {
                let id = terminal["id"].as_str().unwrap();
                let service = core.service();
                assert_eq!(service.pty.test_prompt_last_write(id), None);
                service.pty.test_type(id, b"unsent text");
                wait("the unsent input reaching Codex", || {
                    service.pty.test_prompt_last_write(id)
                })
                .await;
            }
            RebootTurn::Stopped => {
                let args = json!({"role_id":role.id,"expect_generation":3,"grace_ms":0});
                let response = owner.mutation("agent.stop", args, Uuid::now_v7()).await;
                assert_eq!(ok(&response)["terminal"]["state"], "exited", "{response}");
            }
            _ => {}
        }
        policy(&core, |_| {});
        if turn == RebootTurn::BeforeReset {
            assert!(parse_limit_timestamp(stop["resets_at"].as_str().unwrap()).unwrap() > now());
            look_for_return(&core, &pair.project).await;
            assert!(pending_failback(&core, &started));
            assert_no_launch(&core);
            assert!(launches.try_recv().is_err());
            assert!(terminal_generation(&core, &terminal, 3).is_some());
        }
        under_lock(&core, || window_ends(&core, &pair.first, &started, 1));
        if matches!(
            turn,
            RebootTurn::PlanOff | RebootTurn::Typed | RebootTurn::Stopped
        ) {
            look_for_return(&core, &pair.project).await;
            assert!(launches.try_recv().is_err());
            assert_no_launch(&core);
            assert_eq!(
                terminal_generation(&core, &terminal, 3).is_some(),
                turn != RebootTurn::Stopped
            );
            assert!(terminal_generation(&core, &terminal, 4).is_none());
            return;
        }
        if interrupted {
            look_for_return(&core, &pair.project).await;
            assert_no_launch(&core);
            assert!(pending_failback(&core, &started));
            record_codex_turn(
                &rollout,
                "restart-turn",
                &line,
                Some("I checked the work after the restart."),
            );
            let quiet = codex_notify(&mut owner, &terminal, &resumed.session).await;
            assert!(
                quiet["met"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|met| met["condition"] == "turn_ended"),
                "{quiet}"
            );
        }
        4
    } else {
        3
    };
    if observed.is_some() && restart.is_none() {
        policy(&core, |_| {});
    }
    let return_condition = if ordinary {
        "the single return from the ordinary handover"
    } else {
        "the single return from the cut-turn handover"
    };
    let returned = wait(return_condition, || {
        check_gates(&core, &pair.project);
        core.launches.try_recv().ok()
    })
    .await;
    assert_home(&returned, &pair.first);
    assert_model(&returned, observed.unwrap_or("claude-sonnet-5-5"));
    assert!(!pending_failback(&core, &started));
    assert_ne!(returned.session, role.launch.session);
    assert_ne!(returned.session, launched.session);
    let returned_tab = json!({"id":terminal["id"],"generation":return_generation});
    let mut peer = verified_claude(&core, &returned_tab, &returned, false).await;
    idle(&core, &mut peer, &returned_tab, &returned).await;
    if restart.is_some() {
        look_for_return(&core, &pair.project).await;
    } else {
        check_gates(&core, &pair.project);
    }
    assert_no_launch(&core);
    assert!(launches.try_recv().is_err());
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
async fn an_ordinary_move_block_with_the_same_skips_still_notifies_once() {
    use crate::wire::accounts::MoveSignal;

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

    let service = core.service();
    let shared = service.store_handle().unwrap();
    let terminal_id = role.terminal["id"].as_str().unwrap();
    let publish = || {
        let store = shared.lock().unwrap();
        let terminal = store.terminal(terminal_id).unwrap().unwrap();
        service
            .pty
            .publish_updated(&service, &store, terminal)
            .unwrap();
    };
    {
        let store = shared.lock().unwrap();
        let mut block = store.active_move_block(terminal_id).unwrap().unwrap();
        let at = now();
        assert!(store.clear_move_block(terminal_id, at).unwrap());
        block.block_id = Uuid::now_v7().to_string();
        block.evidence.signal = MoveSignal::ClaudeUsageLimitLine;
        store
            .record_move_block(&block, role.id.as_str().unwrap(), at)
            .unwrap();
    }
    publish();
    let notices = || traced(&core, "notifications.owner_move_blocked");
    wait("the ordinary blocked move notice", || {
        (notices() == 1).then_some(())
    })
    .await;
    publish();
    tokio::time::sleep(LONG_ENOUGH).await;
    assert_eq!(notices(), 1);
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);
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
async fn a_cut_turn_requires_codex_to_confirm_that_it_has_no_credits() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id,"overage":"none"}),
        )
        .await);
    let gate = core
        .service()
        .pty
        .park_attempt_of(role.id.as_str().unwrap());
    play(&mut role, "menu_open", in_an_hour()).await;
    let parked = gate.parks_within(BOUND);
    if parked {
        forget_charge_answer(&core, &target);
    }
    gate.open();
    assert!(
        parked,
        "the charge answer expired after the plan chose Codex"
    );
    // The double supplies room and a ChatGPT sign-in, and leaves the credits field absent.
    assert_refusal(&core, &role, &pair, &target, &packs, &launches, "metered").await;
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
async fn a_claude_retry_keeps_its_ordinary_signal_while_no_successor_was_asked() {
    use crate::wire::usage::UsageNoneWhy;

    let core = looks_often("reading_min_interval_ms = 60000\n");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, packs) = setup(&core, &mut owner).await;
    {
        // Start after a real probe would have recorded silence. This exercises the same retry on
        // Windows, where adehq has no idle Claude usage probe.
        let store = store(&core);
        let mut db = store.lock().unwrap();
        let mut account = db.account(&pair.second.id).unwrap().unwrap();
        db.save_claude_limits(
            &mut account,
            None,
            Some(UsageNoneWhy::ClaudeNoAnswer),
            now(),
        )
        .unwrap();
    }
    play(&mut role, "menu_open", in_an_hour()).await;
    let (block_id, stored_at, active, skipped): (String, i64, bool, String) =
        wait("the silent Claude account's next try", || {
            let db = core.db();
            let mut select = db
                .prepare(
                    "SELECT block_id, created_at, cleared_at IS NULL, skipped
                     FROM account_move_blocks WHERE terminal_id = ?1 ORDER BY created_at",
                )
                .unwrap();
            select
                .query_map([role.terminal["id"].as_str()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .unwrap()
                .last()
                .transpose()
                .unwrap()
        })
        .await;
    let skipped: Value = serde_json::from_str(&skipped).unwrap();
    let skipped = skipped.as_array().unwrap();
    let (asked_at, reading_at) = {
        let store = store(&core);
        let db = store.lock().unwrap();
        (
            db.limits_asked_at(&pair.second.id).unwrap(),
            db.limits_stored_at(&pair.second.id).unwrap(),
        )
    };
    let checked_at = now();
    eprintln!(
        "ADE744 retry read block={block_id} created_at={stored_at} active={active} now={checked_at} until={} asked_at={asked_at:?} reading_at={reading_at:?}",
        skipped[0]["until"]
    );
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["account_id"], pair.second.id);
    assert_eq!(skipped[0]["reason"], "reading_unknown");
    assert_eq!(skipped[0]["unanswered"]["client"], "claude_code");
    assert!(
        skipped[0]["until"]
            .as_str()
            .and_then(parse_limit_timestamp)
            .is_some_and(|until| until > checked_at)
    );
    assert_eq!(block_signal(&core, &role), "claude_stop_failure_rate_limit");
    stays_where_it_is(&core, &role);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_turn_needs_a_proved_antigravity_payer_and_never_considers_qwen() {
    antigravity_cut_turn_refusal(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_turn_refuses_antigravity_extra_charges() {
    antigravity_cut_turn_refusal(true).await;
}

async fn antigravity_cut_turn_refusal(credits: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (pair, mut role, _, packs) = setup(&core, &mut owner).await;
    let (antigravity, _, launches) = agy_with_catalogue(&core, &mut owner).await;
    let features = [FEATURES, &["account_model_catalog"]].concat();
    let (mut catalog_window, _) = core.hello(core.owner_pid, None, &features).await;
    let catalog = catalog_window
        .req(
            "account.model_options_refresh",
            json!({
                "client":"antigravity", "account_id":antigravity.id, "mode":"force"
            }),
        )
        .await;
    assert_eq!(ok(&catalog)["models"][0]["id"], "gemini-4-neon-high");
    // The catalogue and quota can be read even when Google Cloud can pay for a turn.
    if credits {
        fs::write(
            antigravity.home.join("settings.json"),
            r#"{"useG1Credits":true}"#,
        )
        .unwrap();
    } else {
        let config = core.service().platform.paths.home().join(".gemini/config");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("config.json"),
            r#"{"userSettings":{"enableAdc":true}}"#,
        )
        .unwrap();
    }
    let qwen = Account::register(&core, &mut owner, "qwen", AccountClient::QwenCode, false).await;
    qwen.reading(&core, 20, in_an_hour());
    let qwen_starts = Arc::new(AtomicUsize::new(0));
    let starts = qwen_starts.clone();
    let program = core.root.path().join("bin/qwen");
    fs::write(&program, "").unwrap();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"0.31.1\n").unwrap();
            } else {
                starts.fetch_add(1, Ordering::AcqRel);
            }
        }),
    );
    plan(
        &core,
        &pair.project,
        &[
            (&pair.first, None),
            (&antigravity, None),
            (&qwen, None),
            (&pair.second, None),
        ],
        &[],
        true,
    );
    play(&mut role, "menu_open", in_an_hour()).await;
    let refused = wait("the Antigravity payer refusal or a launch", || {
        if launches.try_recv().is_ok() {
            return Some(false);
        }
        (!blocks(&core, &role).is_empty()).then_some(true)
    })
    .await;
    assert!(refused, "Antigravity started without a verified payer");
    let skipped = blocks(&core, &role).pop().unwrap().0;
    let skipped = skipped.as_array().unwrap();
    assert_eq!(skipped[0]["account_id"], antigravity.id);
    let expected = if credits {
        "metered"
    } else {
        "billing_route_unknown"
    };
    assert_eq!(skipped[0]["reason"], expected);
    assert!(
        skipped.iter().all(|skip| skip["account_id"] != qwen.id),
        "Qwen was considered for the cut turn"
    );
    stays_where_it_is(&core, &role);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert_eq!(qwen_starts.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_successor_restores_the_original_session_without_another_attempt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, _) = setup(&core, &mut owner).await;
    let alternate = successor(&core, &mut owner, "alternate").await;
    plan(
        &core,
        &pair.project,
        &[
            (&pair.first, None),
            (&target, None),
            (&alternate, None),
            (&pair.second, None),
        ],
        &[],
        true,
    );
    let reset = in_an_hour();
    play(&mut role, "menu_open", reset).await;
    let started = received(&launches);
    assert_eq!(
        started.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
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
    let (restored, peer) = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    role.terminal["generation"] = json!(3);
    role.peer = peer;
    role.launch = restored;
    // Even after a fresh report of a turn cut at this reset, no program takes the same cut over.
    play(&mut role, "menu_open", reset).await;
    let refused = wait("the same cut is refused on the restored session", || {
        if launches.try_recv().is_ok() {
            return Some(false);
        }
        let (skipped, active) = blocks(&core, &role).pop()?;
        (active
            && skipped.as_array()?.iter().any(|skip| {
                skip["account_id"] == alternate.id && skip["reason"] == "successor_did_not_start"
            }))
        .then_some(true)
    })
    .await;
    assert!(refused, "a successor tried to take the same cut twice");
    assert!(terminal_generation(&core, &role.terminal, 3).is_some());
    assert_no_launch(&core);
    assert!(launches.try_recv().is_err());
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
async fn a_quiet_successor_restores_the_original_session_in_dialogue() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    pack_git(&core, true);
    core.service().pty.test_queue_turn_gates();
    let pair = Pair::claude(&core, &mut owner, false).await;
    let target = successor(&core, &mut owner, "codex").await;
    let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    pair.second.reading(&core, 100, in_an_hour());
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        true,
    );
    let (refuse, refusals) = mpsc::channel();
    *dialogue.refusals.lock().unwrap() = Some(refusals);
    says(&mut owner, &role, 1, "Finish the work").await;
    wait("the dialogue receives the cut turn", || {
        (dialogue.told() == 1).then_some(())
    })
    .await;
    stops_in_dialogue(&core, &mut role, &refuse, ("rejected", in_an_hour())).await;
    *dialogue.refusals.lock().unwrap() = None;
    let _ = received(&launches);
    let terminal = json!({"id": role.terminal["id"], "generation": 3});
    let restored = wait("the restored generation's adapter", || {
        adapter(&core, &terminal)
    })
    .await;
    assert!(
        restored["binding"]["notes"]
            .as_array()
            .is_some_and(|notes| notes.iter().any(|note| note == "managed_dialogue")),
        "the restored Claude session must use dialogue"
    );
    let resumed = dialogue.launch();
    assert_resume(&resumed, &pair.first, &role.launch);
    assert_eq!(dialogue.told(), 1, "rollback must send no prompt");
    assert_eq!(first_message(&resumed), None);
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
    let (restored, _) = assert_brought_back(&core, &role, &pair, &launches, 3).await;

    show_room_and_age_proof(&core, &pair, &role, 3).await;
    assert_continued(&core, &role, &pair, &restored, 4).await;
    assert_reset_switch_off(&core, &role);
    assert!(launches.try_recv().is_err());
}

async fn finish_work_on_restored_claude(
    core: &Core,
    role: &mut Role,
    (launch, peer): (Launch, Client),
) {
    role.terminal["generation"] = json!(3);
    role.peer = peer;
    role.launch = launch;
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": "after-rollback", "prompt": "Keep working"}),
    )
    .await;
    wait("the restored Claude starts a new turn", || {
        (role.state(core) == "running").then_some(())
    })
    .await;
    role.reports(
        "Stop",
        json!({"prompt_id": "after-rollback", "background_tasks": []}),
    )
    .await;
    wait("the restored Claude finishes the new turn", || {
        (role.state(core) == "waiting_input").then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_claude_that_worked_does_not_reopen_after_core_restart() {
    for crash in [false, true] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (pair, mut role, _, _) = setup(&core, &mut owner).await;
        assert_reset_switch_off(&core, &role);
        play(&mut role, "menu_open", in_an_hour()).await;
        let _ = received(&launches);
        let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
        finish_work_on_restored_claude(&core, &mut role, restored).await;
        drop(owner);
        if crash {
            restart_from_crash_image(&mut core);
        } else {
            core.restart();
        }
        let _owner = core.owner().await;
        two_looks(&core).await;
        assert_no_launch(&core);
        assert!(launches.try_recv().is_err());
        assert!(terminal_generation(&core, &role.terminal, 4).is_none());
        assert_eq!(traced(&core, "notifications.cut_turn_reset_failed"), 0);
        assert_eq!(traced(&core, "notifications.cut_turn_stopped"), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_limit_on_restored_claude_uses_ordinary_reset_recovery() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let restored = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    finish_work_on_restored_claude(&core, &mut role, restored).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        false,
    );
    let reset = now() / 1_000 * 1_000 - 30 * MINUTE;
    play(&mut role, "menu_open", in_an_hour()).await;
    wait("the later limit on the restored generation", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    under_lock(&core, || {
        let aged = core
            .db()
            .execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.binding.state_since', ?2,
                     '$.adapter.binding.limit.resets_at', ?3)
                 WHERE terminal_id = ?1 AND n = 3",
                params![
                    role.terminal["id"].as_str(),
                    timestamp(now() - 120 * MINUTE),
                    timestamp(reset)
                ],
            )
            .unwrap();
        assert_eq!(aged, 1);
        pair.first.reading_at(&core, 100, reset, reset - MINUTE);
    });
    two_looks(&core).await;
    assert_no_launch(&core);
    prove_room(&core, &pair, reset, now()).await;
    core.service().pty.age_reset_proofs(MINUTE + 1);
    assert_continued(&core, &role, &pair, &role.launch, 4).await;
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
    store_program_no(core, &pair.first, read_at);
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
async fn switching_the_plan_off_shows_and_tells_the_restored_cut_limit_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let _ = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let service = core.service();
    service.notifications.test_capture(&service);
    let reset = age_cut_limit(&core, &pair, &role, 3);
    two_looks(&core).await;
    assert_eq!(
        shown_cut_reset(&mut owner, &pair, &role).await,
        timestamp(reset)
    );
    assert!(waits(&mut owner, &pair, &role).await.is_null());
    assert!(service.notifications.test_shown().is_empty());

    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        false,
    );

    let _ = waits_for(&mut owner, &pair, &role, "limit").await;
    wait(
        "the ordinary limit notice after the plan switch is off",
        || (!service.notifications.test_shown().is_empty()).then_some(()),
    )
    .await;
    two_looks(&core).await;
    assert_eq!(
        service.notifications.test_shown(),
        ["Usage limit reached: the agent waits for you"]
    );
    assert!(terminal_generation(&core, &role.terminal, 3).is_some());
    assert_no_launch(&core);
    assert!(launches.try_recv().is_err());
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
async fn a_restored_cut_requires_a_confirmed_charge_answer_after_reset() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let reset = age_cut_limit(&core, &pair, &role, 3);
    two_looks(&core).await;
    let proofs = traced(&core, PROVED);
    let refusals = traced(&core, "recovery.standing_restart_refused");
    forget_charge_answer(&core, &pair.first);
    five_hour(&core, &pair.first, (20, reset + FIVE_HOURS), now());
    wait("room is proved without a charge answer", || {
        (traced(&core, PROVED) > proofs).then_some(())
    })
    .await;
    core.service().pty.age_reset_proofs(MINUTE + 1);
    let stayed = wait(
        "the missing charge answer refuses continuation before the stop",
        || {
            if terminal_generation(&core, &role.terminal, 4).is_some() {
                return Some(false);
            }
            (traced(&core, "recovery.standing_restart_refused") > refusals).then_some(true)
        },
    )
    .await;
    assert!(stayed, "Claude continued without a confirmed charge answer");
    assert!(terminal_generation(&core, &role.terminal, 3).is_some());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_room_does_not_continue_the_restored_cut() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    let (restored, _) = assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let reset = age_cut_limit(&core, &pair, &role, 3);
    two_looks(&core).await;
    prove_room(&core, &pair, reset, now() - 20 * MINUTE).await;
    core.service().pty.age_reset_proofs(MINUTE + 1);
    two_looks(&core).await;
    assert_no_launch(&core);
    let read_at = now();
    store_program_no(&core, &pair.first, read_at);
    five_hour(&core, &pair.first, (20, reset + FIVE_HOURS), read_at);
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
        shown
            .iter()
            .any(|text| {
                text == "worker could not continue after the Claude Code limit reset. Start the agent yourself."
            })
            .then_some(shown)
    })
    .await;
    assert_eq!(notices.len(), 1);
    two_looks(&core).await;
    assert_eq!(traced(&core, "notifications.cut_turn_reset_failed"), 1);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_after_the_cut_reset_stop_does_not_retry_the_continuation() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    assert_brought_back(&core, &role, &pair, &launches, 3).await;
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    let before_stop = service.pty.park_restart_of(terminal);
    show_room_and_age_proof(&core, &pair, &role, 3).await;
    assert!(before_stop.parks_within(BOUND));
    let after_stop = service.pty.park_restart_of(terminal);
    before_stop.open();
    assert!(after_stop.parks_within(BOUND));
    let saved = core.db().query_row(
        "SELECT generations.ended_at IS NOT NULL, json_extract(request, '$.cut_reset_attempted')
         FROM generations JOIN role_handovers USING (terminal_id)
         WHERE terminal_id = ?1 AND n = 3",
        [terminal],
        |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
    );
    let launched_early = core.launches.try_recv().is_ok();
    drop(owner);
    restart_from_crash_image_after(&mut core, move || {
        service.pty.begin_stop();
        after_stop.open();
    });
    assert!(
        !launched_early,
        "the continuation had not launched at the crash"
    );
    assert_eq!(saved.unwrap(), (true, true));

    for restarting in [false, true] {
        if restarting {
            core.restart();
        }
        let _owner = core.owner().await;
        two_looks(&core).await;
        assert_no_launch(&core);
        assert!(launches.try_recv().is_err());
        assert!(terminal_generation(&core, &role.terminal, 4).is_none());
        assert_eq!(traced(&core, "notifications.cut_turn_reset_failed"), 1);
        let marked: String = core
            .db()
            .query_row(
                "SELECT stop_reason FROM recovery_marks WHERE terminal_id = ?1 AND generation = 3",
                [terminal],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marked, "cut_turn_reset_failed");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_who_stops_the_provisional_successor_keeps_the_role_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (_, mut role, _, _) = setup(&core, &mut owner).await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let _ = received(&launches);
    wait("the provisional successor", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    role.terminal["generation"] = json!(2);
    stopped(&mut owner, &role).await;
    wait(
        "the cut settles after the person stops the successor",
        || {
            let db = store(&core);
            let cut = db
                .lock()
                .unwrap()
                .latest_handover(role.id.as_str().unwrap())
                .unwrap()?;
            cut.request.cut_rollback_settled.then_some(())
        },
    )
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&core, &role.terminal, 3).is_none());
    assert_eq!(traced(&core, "notifications.cut_turn_stopped"), 0);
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
    let (restored, _) = assert_brought_back(&core, &role, &pair, &launches, 3).await;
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
    let (restored, _) = assert_brought_back(&core, &role, &pair, &launches, 3).await;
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
    let (restored, _) = assert_brought_back(&core, &role, &pair, &launches, 3).await;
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
            "worker не работает: Codex не начал работу, а сессию Claude Code вернуть не удалось. Запустите агента сами.",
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
    restart_from_crash_image_after(core, || {});
}

fn restart_from_crash_image_after(core: &mut Core, captured: impl FnOnce()) {
    // Capture the committed database before releasing a parked operation.
    // The in-process fixture needs a clean thread teardown. Its shutdown writes cannot be part
    // of the next startup's input, as they would never have happened after a crash.
    let snapshot = core.root.path().join("crash-image.sqlite3");
    core.db()
        .execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])
        .unwrap();
    captured();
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
) -> (Launch, Client) {
    let resumed = last_launch(core);
    assert_resume(&resumed, &pair.first, &role.launch);
    assert_eq!(first_message(&resumed), None);
    let (skipped, active) = wait("the failed handover reason", || blocks(core, role).pop()).await;
    assert!(active);
    assert_eq!(skipped[0]["reason"], "successor_did_not_start");
    let terminal = json!({"id":role.terminal["id"], "generation":generation});
    let peer = verified_claude(core, &terminal, &resumed, true).await;
    assert_eq!(
        adapter(core, &terminal).unwrap()["binding"]["state"],
        "at_limit"
    );
    assert!(
        launches.try_recv().is_err(),
        "there was a second handover attempt"
    );
    (resumed, peer)
}
