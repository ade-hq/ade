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
        nowhere_to_go(&core, &pair, moves, Some(50));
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

/// Probe for ADE-816: what a person gets when they resume after a new session of their own was
/// refused, on the base commit.
async fn probe_refused_then_resumed(names_the_second: bool, hold: bool) {
    let core = looks_often("move_confirm_ms = 5000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let role = worker.started["role"]["id"].clone();
    let stop = json!({"role_id": role, "expect_generation": 1, "grace_ms": 0});
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    if hold {
        // The first account is over the share that the plan gives it.
        pair.first.reading(&core, 60, now() + 60 * MINUTE);
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &share, &[], true);
    }
    // Where the next generation keeps its settings: taken, so that its start is refused.
    let state = core.service().platform.paths.dirs().state.clone();
    let folder = state
        .join("agents")
        .join(worker.terminal["id"].as_str().unwrap());
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("2"), "taken").unwrap();
    let mut new = json!({"role_id": role, "expect_generation": 1, "session": "new", "grace_ms": 0});
    if names_the_second {
        new["account_id"] = json!(pair.second.id);
    }
    let refused = owner.mutation("agent.relaunch", new, Uuid::now_v7()).await;
    eprintln!("PROBE new session: {refused}");
    let rows = "SELECT group_concat(n || ':' || coalesce(end_reason, '-') || ':' || \
                (launch IS NOT NULL), ' ') FROM generations WHERE terminal_id = ?1";
    let generations: String = core
        .db()
        .query_row(rows, [worker.terminal["id"].as_str()], |row| row.get(0))
        .unwrap();
    eprintln!("PROBE generations n:end:adapter {generations}");
    let resume = json!({"role_id": role, "expect_generation": 2, "session": "resume",
        "grace_ms": 0});
    let answer = owner
        .mutation("agent.relaunch", resume, Uuid::now_v7())
        .await;
    eprintln!("PROBE resume answer: {answer}");
    eprintln!("PROBE first home {}", pair.first.home.display());
    eprintln!("PROBE second home {}", pair.second.home.display());
    let launch = last_launch(&core);
    eprintln!(
        "PROBE launch home {:?}",
        launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"))
    );
    eprintln!("PROBE launch args {:?}", launch.args);
    eprintln!("PROBE session of the first start {}", worker.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_person_same_account() {
    probe_refused_then_resumed(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_person_second_account() {
    probe_refused_then_resumed(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_person_second_account_with_the_first_over_its_share() {
    probe_refused_then_resumed(true, true).await;
}

fn second_end(core: &Core, terminal: &Value) -> Option<Option<String>> {
    let end = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 2";
    core.db()
        .query_row(end, [terminal["id"].as_str()], |row| row.get(0))
        .ok()
}

fn counted_rows(core: &Core, what: &str) -> i64 {
    core.db()
        .query_row(&format!("SELECT count(*) FROM {what}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn takes_the_session(core: &Core, pair: &Pair, worker: &Worker) {
    pack_git(core, true);
    let sessions = pair.second.home.join("projects/team-fixture");
    fs::create_dir_all(&sessions).unwrap();
    let taken = sessions.join(format!("{}.jsonl", worker.launch.session));
    fs::write(taken, b"another history\n").unwrap();
}

/// Probe for ADE-816: the situation of the case itself on the base commit. The core's new session
/// is refused for want of an account; `own` then makes the handover a person's.
async fn probe_refused_handover(own: bool) {
    let core = looks_often("move_confirm_ms = 5000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    takes_the_session(&core, &pair, &worker);
    let reset = now() + 60 * MINUTE;
    pair.first.reading(&core, 60, reset);
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let launch_lock = core.service().before_launch(&pair.second.id);
    let held = launch_lock.lock().unwrap();
    plan(&core, &pair.project, &share, &[], true);
    let service = core.service();
    let project = pair.project.clone();
    let runtime = tokio::runtime::Handle::current();
    let check = std::thread::spawn(move || {
        let _inside = runtime.enter();
        service
            .pty
            .check_gates(&service, GateScope::Project(project));
    });
    let until = Instant::now() + BOUND;
    while second_end(&core, &worker.terminal).is_none() {
        assert!(
            Instant::now() < until,
            "waiting for the start on the second account"
        );
        thread::sleep(Duration::from_millis(5));
    }
    pair.second.reading(&core, 100, reset);
    drop(held);
    check.join().unwrap();
    let until = Instant::now() + BOUND;
    while counted_rows(
        &core,
        "role_handovers WHERE phase NOT IN ('done', 'failed', 'cancelled')",
    ) != 0
    {
        assert!(
            Instant::now() < until,
            "waiting for the end of the handover"
        );
        thread::sleep(Duration::from_millis(20));
    }
    two_looks(&core).await;
    if own {
        let order = "UPDATE role_handovers SET op_id = ?1";
        core.db()
            .execute(order, [Uuid::now_v7().to_string()])
            .unwrap();
    }
    pair.first.reading(&core, 20, now() + 300 * MINUTE);
    let resume = json!({"role_id": worker.started["role"]["id"], "expect_generation": 2,
        "session": "resume", "grace_ms": 0});
    let answer = owner
        .mutation("agent.relaunch", resume, Uuid::now_v7())
        .await;
    eprintln!("PROBE resume answer: {answer}");
    eprintln!("PROBE first home {}", pair.first.home.display());
    eprintln!("PROBE second home {}", pair.second.home.display());
    two_looks(&core).await;
    let launch = last_launch(&core);
    eprintln!(
        "PROBE launch home {:?}",
        launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"))
    );
    eprintln!("PROBE launch args {:?}", launch.args);
    eprintln!("PROBE session of the first start {}", worker.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_person_handover_of_the_core() {
    probe_refused_handover(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_person_handover_made_a_persons() {
    probe_refused_handover(true).await;
}
