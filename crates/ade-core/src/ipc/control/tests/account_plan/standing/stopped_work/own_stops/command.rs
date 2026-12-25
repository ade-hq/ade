//! A ceiling, a share and the return to the account that the agent left wait for a command that it
//! left running, for an hour at most and only where one more turn costs no money
//! (docs/contracts/accounts.md 4.4).
use std::sync::atomic::AtomicU32;

use super::*;
use crate::pty::tests_hook;

mod antigravity;

/// What Claude Code begins a turn with when a background command of the agent has ended.
const COMMAND_ENDED: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

/// What the person reads of a command that nothing waited for, in English and in Russian.
const CUT_AT_COST: [&str; 2] = [
    ". Its background command had not finished and was ended: one more turn on this account could \
     cost money. ",
    ". Его фоновая команда не успела закончиться и прервана: ещё один ход на этом аккаунте может \
     стоить денег. ",
];

/// The end of a turn that leaves a command running.
fn leaves_a_command() -> Value {
    let task = json!({"id": "b1", "type": "shell", "status": "running", "command": "gh run watch"});
    json!({"background_tasks": [task], "session_crons": []})
}

/// A worker whose turn is over and whose command runs on. The plan moves nobody.
async fn beside_a_command(core: &Core, owner: &mut Client, pair: &Pair) -> Worker {
    let mut worker = Worker::verified(core, owner, pair).await;
    nowhere_to_go(core, pair, false, None);
    let push = json!({"prompt": "Push and wait for the checks"});
    worker.reports("UserPromptSubmit", push).await;
    worker.reports("Stop", leaves_a_command()).await;
    worker.stands(core).await
}

fn id(terminal: &Value) -> &str {
    terminal["id"].as_str().unwrap()
}

/// When the reached bound stops the agent at the latest, once it waits.
async fn waits_until(core: &Core, terminal: &Value) -> i64 {
    let service = core.service();
    let until = || service.pty.test_command_wait(id(terminal));
    wait("the wait for the command", until).await
}

/// As if the client had named the command an hour ago.
fn an_hour_later(core: &Core, terminal: &Value) {
    let earlier = "UPDATE generations
        SET launch = json_set(launch, '$.adapter.turn.named.tasks[0].since', ?3)
        WHERE terminal_id = ?1 AND n = ?2";
    let generation = terminal["generation"].as_i64();
    let since = now() - 60 * MINUTE;
    let earlier = core
        .db()
        .execute(earlier, params![id(terminal), generation, since]);
    assert_eq!(earlier.unwrap(), 1);
}

/// What the header of the role's tab gets.
async fn shown(owner: &mut Client, terminal: &Value) -> Value {
    let list = owner.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]);
    tab.unwrap()["gate_waits_until"].clone()
}

/// From now on this case hears what the person is told, in English.
fn hear_notices(core: &Core) {
    let service = core.service();
    let state = &service.platform.paths.dirs().state;
    fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    service.notifications.test_capture(&service);
}

/// What the person reads about the stop.
async fn stop_notice(core: &Core) -> String {
    let service = core.service();
    let stop = || {
        let mut shown = service.notifications.test_shown().into_iter();
        shown.find(|text| text.starts_with("Stopped"))
    };
    wait("the person's notice", stop).await
}

/// Event: a worker has pushed and waits for its checks in the background, and a minute later its
/// account reaches the ceiling, or the project its share.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reached_bound_waits_for_a_command_and_stops_after_the_turn_that_reads_it() {
    for share in [None, Some(50)] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut worker = beside_a_command(&core, &mut owner, &pair).await;
        let terminal = worker.terminal.clone();
        hear_notices(&core);
        if share.is_some() {
            nowhere_to_go(&core, &pair, false, share);
        } else {
            ceiling(&core, &pair.first, 50);
        }
        pair.first.reading(&core, 60, now() + 60 * MINUTE);
        check_gates(&core, &pair.project);
        let until = waits_until(&core, &terminal).await;
        let state = adapter(&core, &terminal).unwrap();
        let since = state["turn"]["named"]["tasks"][0]["since"].as_i64();
        assert_eq!(Some(until - 60 * MINUTE), since);
        assert_eq!(shown(&mut owner, &terminal).await, timestamp(until));

        // The command's result begins a turn, and a turn is never cut.
        let ended = json!({"prompt": COMMAND_ENDED});
        worker.reports("UserPromptSubmit", ended).await;
        tokio::time::timeout(BOUND, async {
            while !shown(&mut owner, &terminal).await.is_null() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the header shows no wait beside a turn");
        check_gates(&core, &pair.project);
        two_looks(&core).await;
        assert!(terminal_generation(&core, &terminal, 1).is_some());
        told_nothing(&core, &worker.work);
        let nothing_left = json!({"background_tasks": [], "session_crons": []});
        worker.reports("Stop", nothing_left).await;
        // The stop follows at once and ends the confirmed idle with the generation, so only the stop
        // is there to wait for.
        report_idle(&mut worker.peer, &terminal, &worker.launch).await;
        stopped(&core, &terminal).await;
        let told = stop_notice(&core).await;
        assert!(!told.contains("command"), "nothing was cut: {told}");
    }
}

/// Event: the command is a development server and never ends. The person reads that it was cut.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_stops_an_agent_whose_command_has_run_for_an_hour() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = beside_a_command(&core, &mut owner, &pair).await;
    hear_notices(&core);
    ceiling(&core, &pair.first, 50);
    pair.first.reading(&core, 60, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    waits_until(&core, &worker.terminal).await;
    an_hour_later(&core, &worker.terminal);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    let told = stop_notice(&core).await;
    let cut = "Stopped at the end of its turn: first reached its 50% ceiling. \
               Its background command had not finished and was ended. ";
    assert!(told.starts_with(cut), "{told}");
}

/// The turn after the command is one above the bound, so nothing waits for it where it can cost
/// money. An account that is paid by API has no bound of a subscription, and it is stopped only
/// when it leaves the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_waits_for_a_command_where_one_more_turn_can_cost_money() {
    for (column, value) in [
        ("overage", "possible"),
        ("overage", "unknown"),
        ("kind", "api_key"),
    ] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = beside_a_command(&core, &mut owner, &pair).await;
        hear_notices(&core);
        let paid = format!("UPDATE accounts SET {column} = ?1 WHERE id = ?2");
        let paid = core.db().execute(&paid, params![value, pair.first.id]);
        assert_eq!(paid.unwrap(), 1);
        if column == "kind" {
            plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
        } else {
            ceiling(&core, &pair.first, 50);
            pair.first.reading(&core, 60, now() + 60 * MINUTE);
        }
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        // Money is no reason where the person took the account out of the plan.
        let told = stop_notice(&core).await;
        let cut = match column {
            "kind" => ". Its background command had not finished and was ended. ",
            _ => CUT_AT_COST[0],
        };
        assert!(told.contains(cut), "{told}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_of_an_account_out_of_the_plan_names_no_command_where_none_ran() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut worker = Worker::verified(&core, &mut owner, &pair).await;
    nowhere_to_go(&core, &pair, false, None);
    let count = json!({"prompt": "Count the rows"});
    worker.reports("UserPromptSubmit", count).await;
    let nothing_left = json!({"background_tasks": [], "session_crons": []});
    worker.reports("Stop", nothing_left).await;
    let worker = worker.stands(&core).await;
    hear_notices(&core);
    plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    let told = stop_notice(&core).await;
    assert!(!told.contains("command"), "{told}");
}

/// Nobody asked for the return, and the agent's next turn is on the account it runs on now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_return_to_the_first_account_waits_for_a_command_that_costs_nothing() {
    for overage in ["none", "possible"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let reset = far_reset();
        let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
        let current = json!({"id": first["terminal"]["id"], "generation": 2});
        let paid = "UPDATE accounts SET overage = ?1 WHERE id = ?2";
        let paid = core.db().execute(paid, params![overage, pair.second.id]);
        assert_eq!(paid.unwrap(), 1);
        eprintln!("W816 T set overage={overage}");
        for (event, mut payload) in [
            ("UserPromptSubmit", json!({"prompt": "Push and wait"})),
            ("Stop", leaves_a_command()),
        ] {
            payload["hook_event_name"] = json!(event);
            payload["session_id"] = json!(second.session);
            hook(&mut peer, &current, event, payload).await;
        }
        probe_turn(&core, &current, "before reset_comes");
        let reset = reset_comes(&core, reset);
        probe_turn(&core, &current, "after reset_comes");
        reset_window(&core, &pair.first, reset).await;
        report_idle(&mut peer, &current, &second).await;
        if overage == "none" {
            wait("the idle prompt", || {
                let state = adapter(&core, &current)?;
                (!state["binding"]["idle_confirmed_at"].is_null()).then_some(())
            })
            .await;
            probed_clear(&core, &pair, &first, &current, 1).await;
            probed_clear(&core, &pair, &first, &current, 2).await;
            let launched = core.launches.recv_timeout(Duration::from_millis(500));
            if let Ok(launch) = &launched {
                eprintln!(
                    "W816 T a client started; second={} first={}",
                    pair.second.id, pair.first.id
                );
                eprintln!(
                    "W816 R its home {:?}, first {:?}, second {:?}, args {:?}",
                    launch.env.get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
                    pair.first.home,
                    pair.second.home,
                    launch.args
                );
                said(&core, &pair, &first, &current);
            }
            assert!(launched.is_err());
            assert!(pending_failback(&core, &first), "it keeps its one chance");
            an_hour_later(&core, &current);
        }
        check_gates(&core, &pair.project);
        let resumed = last_launch(&core);
        assert_resume(&resumed, &pair.first, &second);
        let next = json!({"id": current["id"], "generation": 3});
        let _proof = verified_claude(&core, &next, &resumed, true).await;
        wait("the end of the return", || {
            (move_states(&core, &next) == ["done", "done"]).then_some(())
        })
        .await;
    }
}

/// Codex in a tab that starts `build` when it is `asked` to; that runs until it is `built`.
#[derive(Default)]
struct Building {
    asked: AtomicBool,
    pid: AtomicU32,
    runs: AtomicBool,
    built: AtomicBool,
}

impl Building {
    fn install(core: &Core) -> (Arc<Self>, mpsc::Receiver<Launch>) {
        // Leaves the program's file for the core to find.
        drop(fake_codex(core));
        let building = Arc::new(Self::default());
        let build = building.clone();
        core.machine.register_program(
            "build",
            Arc::new(move |ctx: ProcCtx, _| {
                build.pid.store(ctx.pid(), Ordering::Release);
                build.runs.store(true, Ordering::Release);
                while !build.built.load(Ordering::Acquire) {
                    if ctx.sleep(Duration::from_millis(20)).is_err() {
                        return;
                    }
                }
                ctx.exit(0);
            }),
        );
        let (send, launches) = mpsc::channel();
        let codex = building.clone();
        core.machine.register_program(
            core.root.path().join("bin/codex"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                } else if args.last().is_some_and(|last| last == "app-server") {
                    answers(&ctx);
                } else {
                    let launch = Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        args,
                        session: Uuid::now_v7().to_string(),
                        input_bytes: Default::default(),
                    };
                    send.send(launch).unwrap();
                    loop {
                        if codex.asked.swap(false, Ordering::AcqRel) {
                            ctx.spawn_child("build".into(), Vec::new(), false).unwrap();
                        }
                        match ctx.next_event(true, Duration::from_millis(20)) {
                            Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) => {}
                            _ => return,
                        }
                    }
                }
            }),
        );
        (building, launches)
    }
}

/// Codex's app-server, as far as a start asks it.
fn answers(ctx: &ProcCtx) {
    let mut buffer = Vec::new();
    while let Some(request) = protocol_line(ctx, &mut buffer) {
        let result = match request["method"].as_str() {
            Some("initialize") => json!({"userAgent": "fixture"}),
            Some("account/read") => json!({"requiresOpenaiAuth": true,
                "account": {"type": "chatgpt", "planType": "plus"}}),
            Some("account/rateLimits/read") => json!({"rateLimits": {"limitId": "codex",
                "primary": {"usedPercent": 60, "windowDurationMins": 300,
                    "resetsAt": now() / 1000 + 3600}}}),
            Some("config/read") => codex_settings(ctx).unwrap(),
            _ => continue,
        };
        let answer = json!({"id": request["id"], "result": result});
        if ctx.write_out(format!("{answer}\n").as_bytes()).is_err() {
            return;
        }
    }
}

/// Codex names no command, so what its turns left in the tab decides, from the end of the turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_waits_for_the_process_that_a_codex_agent_left_running() {
    let core = looks_often("");
    let (building, launches) = Building::install(&core);
    // The end of the turn reads the account anew, and this case has a reading of its own.
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    prove_codex(&core, terminal, &launch, false).await;
    building.asked.store(true, Ordering::Release);
    wait("the build", || {
        building.runs.load(Ordering::Acquire).then_some(())
    })
    .await;
    let before = now();
    codex_notify(&mut owner, terminal, &launch.session).await;
    let after = now();
    ceiling(&core, &account, 50);
    account.reading(&core, 60, now() + 60 * MINUTE);
    check_gates(&core, &project);
    let until = waits_until(&core, terminal).await;
    let hour = 60 * MINUTE;
    assert!((before + hour..=after + hour).contains(&until), "{until}");

    building.built.store(true, Ordering::Release);
    // A check reads the tab's processes itself, and nothing here asks for a second one: it comes
    // once the core does not see the build there any more.
    let tree = tests_hook::tree(&core.service().pty, id(terminal));
    let build = building.pid.load(Ordering::Acquire);
    wait("the end of the build in the tab", || {
        let seen = tree.members().ok()?.processes;
        (!seen.iter().any(|one| one.pid == build)).then_some(())
    })
    .await;
    check_gates(&core, &project);
    stopped(&core, terminal).await;
}

/// A Codex agent reaches a ceiling at the end of its turn, on an account where one more turn can cost
/// money. What the person reads of the stop in this language; a build that the turn left has ended.
async fn stopped_at_cost(language: &str, builds: bool) -> String {
    let core = looks_often("");
    let (building, launches) = Building::install(&core);
    let ended = Arc::new(AtomicBool::default());
    let (build, end) = (building.clone(), ended.clone());
    // This one never ends by itself.
    core.machine.register_program(
        "build",
        Arc::new(move |ctx: ProcCtx, _| {
            build.runs.store(true, Ordering::Release);
            while ctx.sleep(Duration::from_millis(20)).is_ok() {}
            end.store(true, Ordering::Release);
        }),
    );
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    prove_codex(&core, terminal, &launch, false).await;
    if builds {
        building.asked.store(true, Ordering::Release);
        wait("the build", || {
            building.runs.load(Ordering::Acquire).then_some(())
        })
        .await;
    }
    hear_notices(&core);
    let service = core.service();
    let settings = service.platform.paths.dirs().state.join("ui-settings.json");
    fs::write(settings, json!({"language": language}).to_string()).unwrap();
    let paid = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";
    assert_eq!(core.db().execute(paid, [&account.id]).unwrap(), 1);
    codex_notify(&mut owner, terminal, &launch.session).await;
    ceiling(&core, &account, 50);
    account.reading(&core, 60, now() + 60 * MINUTE);
    check_gates(&core, &project);
    stopped(&core, terminal).await;
    if builds {
        wait("the end of the build", || {
            ended.load(Ordering::Acquire).then_some(())
        })
        .await;
    }
    let stop = || {
        let mut shown = service.notifications.test_shown().into_iter();
        shown.find(|text| text.starts_with("Stopped") || text.starts_with("Остановлен"))
    };
    wait("the person's notice", stop).await
}

/// Event: an agent has pushed and waits for its checks when its account reaches the ceiling, and
/// spending past the plan is on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_says_that_a_command_was_ended_where_waiting_could_cost_money() {
    for (language, cut) in ["en", "ru"].into_iter().zip(CUT_AT_COST) {
        let told = stopped_at_cost(language, true).await;
        assert!(told.contains(cut), "{told}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_names_no_command_where_none_ran_at_a_stop_that_could_cost_money() {
    let told = stopped_at_cost("en", false).await;
    assert!(
        told.starts_with("Stopped at the end of its turn: codex-one reached"),
        "{told}"
    );
    assert!(!told.contains("command"), "{told}");
}

/// `observe_clear`, which says at its failure what the core did instead.
async fn probed_clear(core: &Core, pair: &Pair, first: &Value, current: &Value, call: u8) {
    let previous = gate_checks(core, &pair.second);
    check_gates(core, &pair.project);
    let until = Instant::now() + BOUND;
    while gate_checks(core, &pair.second) <= previous {
        if Instant::now() >= until {
            eprintln!(
                "W816 T call {call}, clear traces before {previous}, second={} first={}",
                pair.second.id, pair.first.id
            );
            said(core, pair, first, current);
            panic!("waiting for the destination's clear gate check, call {call}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Everything the core has said and stored of this agent.
fn said(core: &Core, pair: &Pair, first: &Value, current: &Value) {
    for event in core.trace.0.lock().unwrap().iter() {
        if let Stage::Core(name) = &event.stage {
            if name.starts_with("probe.") || name.starts_with("account.") {
                eprintln!("W816 T {name} {}", event.tag);
            }
        }
    }
    let db = core.db();
    for (name, account) in [("first", &pair.first.id), ("second", &pair.second.id)] {
        let stored: String = db
            .query_row(
                "SELECT overage || ' updated=' || updated_at FROM accounts WHERE id = ?1",
                params![account],
                |row| row.get(0),
            )
            .unwrap();
        eprintln!("W816 R overage {name} {stored}");
    }
    let terminal = current["id"].as_str().unwrap();
    let rows = |sql: &str| {
        let mut found = db.prepare(sql).unwrap();
        found
            .query_map([terminal], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
    };
    eprintln!(
        "W816 R generations {:?}",
        rows(
            "SELECT n || ' ended=' || coalesce(ended_at,'-') || ' end=' || coalesce(end_reason,'-')
         || ' binding=' || coalesce(json_extract(launch,'$.adapter.binding'),'-')
         FROM generations WHERE terminal_id=?1 ORDER BY n"
        )
    );
    eprintln!(
        "W816 R moves {:?}",
        rows(
            "SELECT generation || ' ' || state FROM account_moves WHERE terminal_id=?1
         ORDER BY generation, move_id"
        )
    );
    drop(db);
    eprintln!(
        "W816 R move_states of the start {:?}",
        move_states(core, &first["terminal"])
    );
    let state = adapter(core, current);
    eprintln!(
        "W816 R turn {:?}",
        state.as_ref().map(|state| state["turn"].clone())
    );
    eprintln!("W816 R adapter {:?}", state);
    let launches: Vec<_> = std::iter::from_fn(|| core.launches.try_recv().ok())
        .map(|launch| {
            format!(
                "{:?} {:?}",
                launch.env.get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
                launch.args
            )
        })
        .collect();
    eprintln!(
        "W816 R launches not yet taken {launches:?}; first home {:?}",
        pair.first.home
    );
    let db = core.db();
    let mut found = db
        .prepare("SELECT substr(account_id,-4) || ' ' || read_at || ' ' || reading FROM account_readings")
        .unwrap();
    for row in found.query_map([], |row| row.get::<_, String>(0)).unwrap() {
        eprintln!("W816 R reading {}", row.unwrap());
    }
}

fn probe_turn(core: &Core, terminal: &Value, when: &str) {
    let turn = adapter(core, terminal).map(|state| state["turn"].clone());
    eprintln!("W816 H case {when}: stored turn {turn:?}");
}
