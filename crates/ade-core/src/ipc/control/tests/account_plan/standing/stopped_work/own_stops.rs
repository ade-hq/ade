//! What whoever gave out the work hears when adehq itself stops the agent (docs/contracts/tasks.md
//! 2.4): at a bound that the person set, at a full account that nothing moves it off, after its
//! account left the plan, and after a move of adehq's own that failed.
use super::*;

mod after_reset;
mod command;

const CEILING: &str = "adehq stopped it: its account reached the ceiling that the person set.";
const SHARE: &str = "adehq stopped it: the project used up its limit on the account.";
const REMOVED: &str = "adehq stopped it: its account was taken out of the project's plan. \
                       It does not go on by itself.";
const BY_PERSON: &str = "The person stopped it.";

/// A worker on the first account, with a task and with its turn over.
pub(super) struct Worker {
    pub(super) started: Value,
    terminal: Value,
    pub(super) work: Work,
    pub(super) launch: Launch,
    peer: Client,
}

impl Worker {
    pub(super) async fn idle(core: &Core, owner: &mut Client, pair: &Pair) -> Self {
        let worker = Self::verified(core, owner, pair).await;
        worker.stands(core).await
    }

    async fn verified(core: &Core, owner: &mut Client, pair: &Pair) -> Self {
        let mut lead = lead(core, owner, pair, "lead").await;
        let (started, launch) = core
            .launch(owner, &pair.project, &pair.first.id, "worker", "worker")
            .await;
        let work = lead.gives(&started).await;
        let terminal = started["terminal"].clone();
        counted(&launch);
        let peer = verified_claude(core, &terminal, &launch, false).await;
        Self {
            started,
            terminal,
            work,
            launch,
            peer,
        }
    }

    async fn stands(mut self, core: &Core) -> Self {
        idle(core, &mut self.peer, &self.terminal, &self.launch).await;
        self
    }

    async fn reports(&mut self, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        hook(&mut self.peer, &self.terminal, event, payload).await;
    }
}

/// The answer in the session's record says what it used. Without that the project's share is unknown,
/// and an unknown share stops nobody (accounts.md 4.4).
fn counted(launch: &Launch) {
    let path = transcript(launch);
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let answer = &mut lines[1]["message"];
    answer["id"] = json!("answer");
    answer["usage"] = json!({"input_tokens": 100, "output_tokens": 100});
    fs::write(path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
}

fn ceiling(core: &Core, account: &Account, percent: u8) {
    let set = "UPDATE accounts SET limit_ceiling_percent = ?1 WHERE id = ?2";
    let set = core.db().execute(set, params![percent, account.id]);
    assert_eq!(set.unwrap(), 1);
}

/// Automatic moves are off and the second account has room, or they are on and it has none.
fn nowhere_to_go(core: &Core, pair: &Pair, moves: bool, share: Option<u8>) {
    let accounts = [(&pair.first, share), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], moves);
    if moves {
        pair.second.reading(core, 100, now() + 60 * MINUTE);
    }
}

/// The core stopped the agent, and one record, one row and one notice say why. A core that starts
/// again says nothing more.
async fn told_once_for_good(
    core: &mut Core,
    terminal: &Value,
    work: &Work,
    mut record: Value,
    (what, until): (&str, Option<i64>),
) {
    stopped(core, terminal).await;
    wait("the notice", || (!work.told(core).is_empty()).then_some(())).await;
    two_looks(core).await;
    if work.ended(core)["reason"] != record["reason"] {
        dump(core, "at the red assertion", &work.ended(core));
    }
    let (_, at) = recorded(core, work);
    record["at"] = json!(timestamp(at));
    if let Some(until) = until {
        record["until"] = json!(timestamp(until));
    }
    let notice = work.notice("worker", what, at, until, at);
    work.told_once(core, &record, &notice);
    person_hears_the_same(core, terminal, &record);
    core.restart();
    two_looks(core).await;
    work.told_once(core, &record, &notice);
}

#[track_caller]
fn told_nothing(core: &Core, work: &Work) {
    let told = work.told(core);
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(work.ended(core), Value::Null);
}

/// Event: the person keeps a part of the subscription for themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_the_ceiling_of_its_account_is_told_once() {
    for moves in [false, true] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        nowhere_to_go(&core, &pair, moves, None);
        ceiling(&core, &pair.first, 50);
        let reset = now() + 60 * MINUTE;
        pair.first.reading(&core, 60, reset);
        check_gates(&core, &pair.project);
        let record = json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "ceiling"});
        let told = (CEILING, Some(reset));
        told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    }
}

/// Only the core's own recovery is a promise: an integrated duty decides for itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_recovery_brings_back_after_the_reset_is_told_as_one_that_goes_on() {
    for by_the_core in [true, false] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        let recovery = json!({"role_id": worker.started["role"]["id"], "on_reboot": false,
            "on_reset": true, "on_crash": false, "authority": "ade", "expect_revision": 0});
        ok(&owner.req("role.recovery.set", recovery).await);
        if !by_the_core {
            let duty = "UPDATE role_recovery SET authority = 'duty'";
            assert_eq!(core.db().execute(duty, []).unwrap(), 1);
        }
        nowhere_to_go(&core, &pair, false, None);
        ceiling(&core, &pair.first, 50);
        let reset = now() + 60 * MINUTE;
        pair.first.reading(&core, 60, reset);
        check_gates(&core, &pair.project);
        let mut record =
            json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "ceiling"});
        let mut what = CEILING.to_owned();
        if by_the_core {
            record["goes_on"] = json!(true);
            what.push_str(" It goes on by itself after the reset.");
        }
        let told = (what.as_str(), Some(reset));
        told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
        assert_no_launch(&core);
    }
}

/// An order is somebody's own decision. A bound that is reached afterwards adds nothing to it, and
/// neither does the next start of the core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_somebody_stopped_or_started_again_is_not_told_as_stopped() {
    for order in ["agent.stop", "agent.relaunch"] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        nowhere_to_go(&core, &pair, false, None);
        let mut args = stop(&worker.started);
        if order == "agent.relaunch" {
            args["session"] = json!("resume");
        }
        ok(&owner.mutation(order, args, Uuid::now_v7()).await);
        stopped(&core, &worker.terminal).await;
        if order == "agent.relaunch" {
            assert_eq!(last_launch(&core).session, worker.launch.session);
        }
        let told = (order == "agent.stop").then(|| {
            let (_, at) = recorded(&core, &worker.work);
            let record = json!({"reason": "stopped_by_person", "evidence": "process_exit",
                "at": timestamp(at)});
            let notice = worker.work.notice("worker", BY_PERSON, at, None, at);
            worker.work.told_once(&core, &record, &notice);
            (record, notice)
        });
        ceiling(&core, &pair.first, 50);
        pair.first.reading(&core, 60, now() + 60 * MINUTE);
        check_gates(&core, &pair.project);
        two_looks(&core).await;
        let Some((record, notice)) = told else {
            told_nothing(&core, &worker.work);
            continue;
        };
        worker.work.told_once(&core, &record, &notice);
        core.restart();
        two_looks(&core).await;
        worker.work.told_once(&core, &record, &notice);
    }
}

/// The core answers its own stop with a start on the other account: nobody has to do anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_core_moves_on_is_not_told_as_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    ceiling(&core, &pair.first, 50);
    pair.first.reading(&core, 60, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &worker.launch);
    let current = json!({"id": worker.terminal["id"], "generation": 2});
    let _peer = verified_claude(&core, &current, &next, true).await;
    wait("the end of the move", || {
        (move_states(&core, &worker.terminal) == ["done"]).then_some(())
    })
    .await;
    two_looks(&core).await;
    told_nothing(&core, &worker.work);
}

/// Event: two projects share one subscription, and this one has used its part.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_the_projects_share_is_told_once() {
    for moves in [false, true] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        let reset = now() + 60 * MINUTE;
        pair.first.reading(&core, 60, reset);
        eprintln!("PROBE {} the case: reading set, moves {moves}", now());
        nowhere_to_go(&core, &pair, moves, Some(50));
        eprintln!("PROBE {} the case: nowhere to go, checking", now());
        check_gates(&core, &pair.project);
        let record =
            json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "five_hour_share"});
        let told = (SHARE, Some(reset));
        told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    }
}

/// The plan moves nobody, so nothing looks for another account and nobody says that there is none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_a_full_account_without_automatic_moves_is_told_once() {
    let mut core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    nowhere_to_go(&core, &pair, false, None);
    let reset = now() + 60 * MINUTE;
    pair.first.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    let record = json!({"reason": "at_limit", "evidence": "adapter_state"});
    let told = ("Its usage limit is used up.", Some(reset));
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
}

/// Event: the person gives the account to another project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_account_left_the_plan_is_told_once() {
    for moves in [false, true] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        if moves {
            pair.second.reading(&core, 100, now() + 60 * MINUTE);
        }
        plan(&core, &pair.project, &[(&pair.second, None)], &[], moves);
        check_gates(&core, &pair.project);
        let record = json!({"reason": "account_removed", "evidence": "adapter_state"});
        let told = (REMOVED, None);
        told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    }
}

/// Event: the session starts on the other account and never shows that it is the same one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_lost_in_a_move_of_the_core_is_told_once_as_one_that_ended() {
    let mut core = looks_often("move_confirm_ms = 1000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    pair.first.reading(&core, 100, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    assert!(worker.work.told(&core).is_empty());
    wait("the end of the move", || {
        (move_states(&core, &worker.terminal) == ["failed"]).then_some(())
    })
    .await;
    let record = json!({"reason": "exited", "evidence": "process_exit"});
    let told = ("Its process ended and the task is not handed in.", None);
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    assert_no_launch(&core);
}

/// Event: adehq moves the agent off a full account, and the person stops it before the client has
/// shown its session there. That is the person's stop, also once the move has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_person_stops_during_a_move_is_told_once_as_stopped_by_them() {
    let mut core = looks_often("move_confirm_ms = 60000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    pair.first.reading(&core, 100, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    assert!(worker.work.told(&core).is_empty());
    let args = json!({"role_id": worker.started["role"]["id"], "expect_generation": 2,
        "grace_ms": 0});
    ok(&owner.mutation("agent.stop", args, Uuid::now_v7()).await);
    assert_eq!(worker.work.told(&core).len(), 1, "at once");
    wait("the end of the move", || {
        let open = "SELECT count(*) FROM account_moves WHERE finished_at IS NULL";
        let open: i64 = core.db().query_row(open, [], |row| row.get(0)).unwrap();
        (open == 0).then_some(())
    })
    .await;
    let record = json!({"reason": "stopped_by_person", "evidence": "process_exit"});
    let told = (BY_PERSON, None);
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    assert_no_launch(&core);
}

/// The stop comes before the ended turn is told, and nobody looks at a stopped agent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_right_after_a_turn_without_a_hand_in_is_told_once_and_not_lost() {
    let mut core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut worker = Worker::verified(&core, &mut owner, &pair).await;
    nowhere_to_go(&core, &pair, false, None);
    worker
        .reports("UserPromptSubmit", json!({"prompt": "Count the rows"}))
        .await;
    let nothing_left = json!({"background_tasks": [], "session_crons": []});
    worker.reports("Stop", nothing_left).await;
    let worker = worker.stands(&core).await;
    ceiling(&core, &pair.first, 50);
    let reset = now() + 60 * MINUTE;
    pair.first.reading(&core, 60, reset);
    check_gates(&core, &pair.project);
    let record = json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "ceiling"});
    let told = (CEILING, Some(reset));
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
}

/// Codex is stopped two seconds after its turn, and an ended turn of it is told after minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_agent_stopped_right_after_its_turn_is_told_once_and_not_lost() {
    let mut core = looks_often("");
    let launches = fake_codex(&core);
    // The end of the turn reads the account anew, and this case has a reading of its own.
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let claude = core.account(&mut owner).await;
    let (seat, seat_launch) = core
        .launch(&mut owner, &project, &claude, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &project, &seat, &seat_launch).await;
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    prove_codex(&core, terminal, &launch, false).await;
    let work = lead.gives(&started).await;
    let turn = codex_notify(&mut owner, terminal, &launch.session).await;
    assert_eq!(turn["met"][0]["condition"], "turn_ended", "{turn}");
    ceiling(&core, &account, 50);
    let reset = now() + 60 * MINUTE;
    account.reading(&core, 60, reset);
    check_gates(&core, &project);
    let record = json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "ceiling"});
    let told = (CEILING, Some(reset));
    told_once_for_good(&mut core, terminal, &work, record, told).await;
}

/// Probe for ADE-816: every generation, move and journal line, and the core's trace.
fn dump(core: &Core, label: &str, ended: &Value) {
    eprintln!("PROBE {} DUMP {label}: worker_ended {ended}", now());
    let db = core.db();
    for sql in [
        "SELECT id, state, generation FROM terminals",
        "SELECT terminal_id, n, state, started_at, ended_at, end_reason, exit_status, forced,
             json_extract(launch, '$.adapter.binding.gate_stop') AS gate_stop,
             json_extract(launch, '$.adapter.removed_from_plan') AS removed,
             json_extract(launch, '$.adapter.stopped_by_person') AS by_person,
             json_extract(launch, '$.adapter.binding.state') AS adapter_state,
             json_extract(launch, '$.adapter.ended_in') AS ended_in
         FROM generations ORDER BY terminal_id, n",
        "SELECT * FROM account_moves",
        "SELECT n, kind, at, data FROM task_events ORDER BY n",
        "SELECT * FROM recovery_episodes",
        "SELECT * FROM recovery_history ORDER BY seq",
    ] {
        let mut statement = db.prepare(sql).unwrap();
        let names: Vec<String> = statement.column_names().map(String::from).collect();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let line: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let value: rusqlite::types::Value = row.get(i).unwrap();
                    format!("{name}={value:?}")
                })
                .collect();
            eprintln!("PROBE   {}", line.join(" "));
        }
    }
    for event in core.trace.0.lock().unwrap().iter() {
        if let Stage::Core(stage) = event.stage {
            eprintln!("PROBE   trace {stage} at {} ms", event.at.as_millis());
        }
    }
}

/// Probe for ADE-816: a gate check that runs after the plan has its share and before the second
/// account is full, at every distance from 0 to 40 ms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_816_a_gate_check_between_the_plan_and_the_reading() {
    let began = Instant::now();
    let mut told = std::collections::BTreeMap::<String, u32>::new();
    for round in 0..4 {
        for delay in 0..=40_u64 {
            if began.elapsed() > Duration::from_secs(480) {
                break;
            }
            let core = looks_often("");
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            let worker = Worker::idle(&core, &mut owner, &pair).await;
            let reset = now() + 60 * MINUTE;
            pair.first.reading(&core, 60, reset);
            eprintln!("PROBE {} window round {round} delay {delay}: plan", now());
            let accounts = [(&pair.first, Some(50)), (&pair.second, None)];
            plan(&core, &pair.project, &accounts, &[], true);
            let service = core.service();
            let first = GateScope::Account(pair.first.id.clone());
            service.pty.check_gates(&service, first);
            drop(service);
            std::thread::sleep(Duration::from_millis(delay));
            eprintln!("PROBE {} window: the second account is full", now());
            pair.second.reading(&core, 100, now() + 60 * MINUTE);
            check_gates(&core, &pair.project);
            let until = Instant::now() + Duration::from_secs(4);
            while worker.work.told(&core).is_empty() && Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let ended = worker.work.ended(&core);
            let reason = ended["reason"].to_string();
            eprintln!("PROBE {} WINDOW delay {delay}: reason {reason}", now());
            let seen = told.entry(reason.clone()).or_default();
            *seen += 1;
            if reason != "\"gate_stop\"" && *seen <= 2 {
                dump(&core, "in the window", &ended);
            }
        }
    }
    eprintln!("PROBE WINDOW TOTAL {told:?}");
}

fn probe_generations(core: &Core, terminal: &str) -> i64 {
    let count = "SELECT count(*) FROM generations WHERE terminal_id = ?1";
    core.db()
        .query_row(count, [terminal], |row| row.get(0))
        .unwrap()
}

/// A reading written while the core does not write.
fn probe_reading(core: &Core, account: &Account, percent: u8, reset: i64) {
    let store = store(core);
    let _held = store.lock().unwrap();
    account.reading(core, percent, reset);
}

/// Probe for ADE-816: whether the agent comes back by itself after the reset, by what became of the
/// move that followed its stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_816_b_does_it_come_back_after_the_reset() {
    for way in [
        "no_move_tried",
        "full_before_the_start",
        "program_gone_before_the_start",
        "client_ends_at_the_start",
    ] {
        eprintln!("PROBE {} RESET {way}: begins", now());
        let config = format!("{RECOVERY}move_confirm_ms = 3000\n");
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            &config,
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        let recovery = json!({"role_id": worker.started["role"]["id"], "on_reboot": false,
            "on_reset": true, "on_crash": false, "authority": "ade", "expect_revision": 0});
        ok(&owner.req("role.recovery.set", recovery).await);
        let terminal = worker.terminal["id"].as_str().unwrap().to_owned();
        let program = core.root.path().canonicalize().unwrap().join("bin/claude");
        let aside = program.with_extension("aside");

        let reset = now() + 8_000;
        probe_reading(&core, &pair.first, 60, reset);
        // The start of the next agent on the second account waits for this lock.
        let lock = core.service().before_launch(&pair.second.id);
        let held = lock.lock().unwrap();
        if way == "no_move_tried" {
            probe_reading(&core, &pair.second, 100, reset);
        }
        let accounts = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], true);
        let service = core.service();
        let project = pair.project.clone();
        let gate = std::thread::spawn(move || {
            service
                .pty
                .check_gates(&service, GateScope::Project(project));
        });
        if way != "no_move_tried" {
            wait("the next generation", || {
                (probe_generations(&core, &terminal) == 2).then_some(())
            })
            .await;
            let store = store(&core);
            let stored = store.lock().unwrap();
            match way {
                "full_before_the_start" => pair.second.reading(&core, 100, reset),
                "program_gone_before_the_start" => core.machine.move_program(&program, &aside),
                _ => {
                    core.machine.move_program(&program, &aside);
                    fs::write(&program, "").unwrap();
                    core.machine
                        .register_program(&program, Arc::new(|ctx: ProcCtx, _| ctx.exit(1)));
                }
            }
            drop(stored);
        }
        drop(held);
        gate.join().unwrap();

        // Whatever the move does ends well before the reset.
        let left = u64::try_from(reset + 1_000 - now()).unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(left)).await;
        if aside.exists() {
            core.machine.move_program(&aside, &program);
        }
        let before = probe_generations(&core, &terminal);
        let ended = worker.work.ended(&core);
        eprintln!(
            "PROBE {} RESET {way}: at the reset {before} generations, {ended}",
            now()
        );
        dump(&core, way, &ended);
        let later = now() + 300 * 60_000;
        probe_reading(&core, &pair.first, 20, later);
        probe_reading(&core, &pair.second, 20, later);
        {
            let store = store(&core);
            let _held = store.lock().unwrap();
            core.db()
                .execute(
                    "UPDATE recovery_episodes SET due_at = 0 WHERE closed_at IS NULL",
                    [],
                )
                .unwrap();
        }
        let until = Instant::now() + Duration::from_secs(20);
        while probe_generations(&core, &terminal) == before && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let after = probe_generations(&core, &terminal);
        let ended = worker.work.ended(&core);
        let back = after > before;
        eprintln!("PROBE ANSWER {way}: came back {back} ({before} -> {after}), record now {ended}");
        dump(&core, way, &ended);
    }
}
