//! What whoever gave out the work hears when adehq itself stops the agent (docs/contracts/tasks.md
//! 2.4): at a bound that the person set, at a full account that nothing moves it off, after its
//! account left the plan, and after a move of adehq's own that failed.
use super::*;
use rusqlite::OptionalExtension as _;

mod after_a_try;
mod after_reset;
mod announced_reset;
mod command;
mod kept_try;
mod signed_out;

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
        under_lock(core, || pair.second.reading(core, 100, now() + 60 * MINUTE));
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
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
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
        under_lock(&core, || pair.first.reading(&core, 60, reset));
        nowhere_to_go(&core, &pair, moves, Some(50));
        check_gates(&core, &pair.project);
        let record =
            json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "five_hour_share"});
        let told = (SHARE, Some(reset));
        told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    }
}

/// How the generation that follows the stop stands: `None` while there is none.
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

/// What keeps a client from running on the account that the move has chosen.
#[derive(Clone, Copy)]
enum NoStart {
    AccountFull,
    ClientGone,
    ClientEnds,
}

fn client(core: &Core) -> (PathBuf, PathBuf) {
    let program = core.root.path().canonicalize().unwrap().join("bin/claude");
    let aside = program.with_extension("aside");
    (program, aside)
}

/// The plan stops the agent and moves it to the second account, and `no_start` happens after that
/// account is chosen and before a client starts there, then `then`. Returns the check that moves
/// it, which runs on.
fn fails_the_start(
    core: &Core,
    pair: &Pair,
    terminal: &Value,
    primary: &[(&Account, Option<u8>)],
    (no_start, reset): (NoStart, i64),
    then: impl FnOnce(),
) -> std::thread::JoinHandle<()> {
    // A start on an account waits for that account's launch lock.
    let launch_lock = core.service().before_launch(&pair.second.id);
    let held = launch_lock.lock().unwrap();
    plan(core, &pair.project, primary, &[], true);
    let service = core.service();
    let project = pair.project.clone();
    // The check starts a client, which needs the runtime that the core's own threads have.
    let runtime = tokio::runtime::Handle::current();
    let check = std::thread::spawn(move || {
        let _inside = runtime.enter();
        service
            .pty
            .check_gates(&service, GateScope::Project(project));
    });
    wait_blocking("the start on the second account", || {
        second_end(core, terminal).is_some()
    });
    let (program, aside) = client(core);
    under_lock(core, || match no_start {
        NoStart::AccountFull => pair.second.reading(core, 100, reset),
        NoStart::ClientGone => core.machine.move_program(&program, &aside),
        NoStart::ClientEnds => {
            core.machine.move_program(&program, &aside);
            fs::write(&program, "").unwrap();
            core.machine
                .register_program(&program, Arc::new(|ctx: ProcCtx, _| ctx.exit(1)));
        }
    });
    then();
    drop(held);
    check
}

/// The same, to the end of the move.
fn moved_without_a_start(
    core: &Core,
    pair: &Pair,
    terminal: &Value,
    primary: &[(&Account, Option<u8>)],
    no_start: NoStart,
    reset: i64,
) {
    let check = fails_the_start(core, pair, terminal, primary, (no_start, reset), || {});
    let end = match no_start {
        NoStart::ClientEnds => "exited",
        NoStart::AccountFull | NoStart::ClientGone => "spawn_failed",
    };
    // The client is back as soon as that start has ended: recovery, which looks once the move is
    // over, is to find it.
    let until = Instant::now() + BOUND;
    while second_end(core, terminal) != Some(Some(end.into())) {
        assert!(Instant::now() < until, "waiting for the end of the start");
        thread::sleep(Duration::from_millis(1));
    }
    let (program, aside) = client(core);
    if aside.exists() {
        core.machine.move_program(&aside, &program);
    }
    check.join().unwrap();
    wait_blocking("the end of the move", || {
        counted_rows(core, "account_moves WHERE finished_at IS NULL") == 0
            && counted_rows(
                core,
                "role_handovers WHERE phase NOT IN ('done', 'failed', 'cancelled')",
            ) == 0
    });
}

/// The second account has another history under the session's name, so that a move to it goes on
/// in a new session.
fn takes_the_session(core: &Core, pair: &Pair, worker: &Worker) {
    pack_git(core, true);
    let sessions = pair.second.home.join("projects/team-fixture");
    fs::create_dir_all(&sessions).unwrap();
    let taken = sessions.join(format!("{}.jsonl", worker.launch.session));
    fs::write(taken, b"another history\n").unwrap();
}

/// Event: adehq has stopped the agent at the project's share and chosen the other account for it,
/// and nothing runs there: that account has filled up, or the client is gone or ends at once. The
/// share is still why the agent is down. The same holds where the move goes on in a new session.
async fn told_at_the_share_without_a_start(
    no_start: NoStart,
    new_session: bool,
    approve_copy_to_second: bool,
) -> (Core, Pair, Worker) {
    let mut core = looks_often("move_confirm_ms = 5000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    if new_session {
        takes_the_session(&core, &pair, &worker);
    }
    if approve_copy_to_second {
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
    }
    let reset = now() + 60 * MINUTE;
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    moved_without_a_start(&core, &pair, &worker.terminal, &share, no_start, reset);
    let handed_over = counted_rows(
        &core,
        "role_handovers WHERE from_generation = 1 AND to_generation = 2",
    );
    assert_eq!(handed_over, i64::from(new_session));
    let record =
        json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "five_hour_share"});
    let told = (SHARE, Some(reset));
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    assert_no_launch(&core);
    (core, pair, worker)
}

/// The person resumes the tab whose new session was refused, with room on the first account again.
async fn resumed_by_the_person(core: &Core, pair: &Pair, worker: &Worker) -> Value {
    let later = now() + 300 * MINUTE;
    under_lock(core, || pair.first.reading(core, 20, later));
    let mut owner = core.owner().await;
    let order = json!({"role_id": worker.started["role"]["id"], "expect_generation": 2,
        "session": "resume", "grace_ms": 0});
    owner
        .mutation("agent.relaunch", order, Uuid::now_v7())
        .await
}

fn resume_account(core: &Core, worker: &Worker) -> Option<String> {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let terminal = worker.terminal["id"].as_str().unwrap();
    service.pty.resume_source_of(&store, terminal)
}

/// The start that was refused holds no account: the session is on the one that the move left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_resumes_a_refused_new_session_on_the_account_that_the_move_left() {
    let (core, pair, worker) = told_at_the_share_without_a_start(
        NoStart::AccountFull,
        true,
        /* approve_copy_to_second */ false,
    )
    .await;
    assert_eq!(resume_account(&core, &worker), Some(pair.first.id.clone()));
    ok(&resumed_by_the_person(&core, &pair, &worker).await);
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// A handover of a person's own leaves no account to go by: a resume takes the one that the role
/// resolves to, which here is the one that holds the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_new_session_of_a_persons_own_gives_no_account_to_resume_on() {
    let (core, pair, worker) = told_at_the_share_without_a_start(
        NoStart::AccountFull,
        true,
        /* approve_copy_to_second */ false,
    )
    .await;
    under_lock(&core, || {
        let order = "UPDATE role_handovers SET op_id = ?1";
        let changed = core.db().execute(order, [Uuid::now_v7().to_string()]);
        assert_eq!(changed.unwrap(), 1);
    });
    assert_eq!(resume_account(&core, &worker), None);
    ok(&resumed_by_the_person(&core, &pair, &worker).await);
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_finds_no_account_leaves_the_share_as_the_reason() {
    told_at_the_share_without_a_start(
        NoStart::AccountFull,
        false,
        /* approve_copy_to_second */ true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_client_does_not_start_leaves_the_share_as_the_reason() {
    told_at_the_share_without_a_start(
        NoStart::ClientGone,
        false,
        /* approve_copy_to_second */ true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_client_ends_at_its_start_leaves_the_share_as_the_reason() {
    told_at_the_share_without_a_start(
        NoStart::ClientEnds,
        false,
        /* approve_copy_to_second */ true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_that_finds_no_account_leaves_the_share_as_the_reason() {
    told_at_the_share_without_a_start(
        NoStart::AccountFull,
        true,
        /* approve_copy_to_second */ false,
    )
    .await;
}

/// A core whose recovery looks often, so that a reset a few seconds ahead is soon acted on.
fn recovering() -> Core {
    recovering_with(5000)
}

/// The same, where a start of the recovery has `confirm_ms` to show its session.
fn recovering_with(confirm_ms: u32) -> Core {
    let confirm = format!("recovery_confirm_ms = {confirm_ms}");
    let config = RECOVERY.replace("recovery_confirm_ms = 5000", &confirm);
    let config = format!("{config}move_confirm_ms = 5000\n");
    Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

async fn recovers_after_a_reset(owner: &mut Client, role: &Value) {
    let recovery = json!({"role_id": role, "on_reboot": false, "on_reset": true,
        "on_crash": false, "authority": "ade", "expect_revision": 0});
    ok(&owner.req("role.recovery.set", recovery).await);
}

/// A reset that no case reaches by itself: it comes when the case says so.
pub(super) fn far_reset() -> i64 {
    now() + 60 * MINUTE
}

/// The announced reset comes now. Every place where the product reads that time says so, and the
/// wait for it is due. Returns the time.
pub(super) fn reset_comes(core: &Core, reset: i64) -> i64 {
    reset_comes_with(core, reset, |_| {})
}

fn reset_comes_with(core: &Core, reset: i64, reading: impl FnOnce(i64)) -> i64 {
    // A look can still be writing the old time after it lets the store go.
    let service = core.service();
    let mut turn = None;
    wait_blocking("the recovery writer", || {
        turn = service.recovery.try_writer();
        turn.is_some()
    });
    let at = under_lock(core, || {
        let db = core.db();
        let at = now();
        let due = "UPDATE recovery_episodes SET due_at = ?2
                   WHERE state = 'waiting' AND wait_due_at = ?1";
        db.execute(due, [reset, at]).unwrap();
        for (table, column) in [
            ("recovery_episodes", "wait_due_at"),
            ("recovery_marks", "resets_at"),
            ("account_departures", "until"),
        ] {
            let moved = format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1");
            db.execute(&moved, [reset, at]).unwrap();
        }
        let (was, is) = (timestamp(reset), timestamp(at));
        let mut named = 0;
        for (table, column) in [
            ("account_readings", "reading"),
            ("generations", "launch"),
            ("task_assignments", "worker_ended"),
        ] {
            let moved = format!(
                "UPDATE {table} SET {column} = replace({column}, ?1, ?2)
                 WHERE instr({column}, ?1) > 0"
            );
            named += db.execute(&moved, [&was, &is]).unwrap();
        }
        let copy = "UPDATE task_events SET data = replace(data, ?1, ?2)
                    WHERE kind = 'session_changed' AND instr(data, ?1) > 0";
        db.execute(copy, [&was, &is]).unwrap();
        assert!(named > 0, "no stored place names that reset");
        at
    });
    reading(at);
    at
}

/// The reset has passed, both accounts have room, and the recovery looks again.
async fn reset_passes(core: &Core, pair: &Pair, reset: i64, first: u8) {
    reset_comes(core, reset);
    // A reading counts for the reset when it is taken after it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = now() + 300 * MINUTE;
    under_lock(core, || {
        pair.first.reading(core, first, later);
        pair.second.reading(core, 20, later);
        let due = "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'";
        core.db().execute(due, []).unwrap();
    });
}

/// The recovery opens an episode in a pass of its own, which a look at the limits does not wait for.
/// One pass runs at a time, so the first of the next two is over once the second has begun.
async fn a_whole_pass(core: &Core) {
    let service = core.service();
    let begun = service.recovery.passes_begun();
    wait("a whole pass of the recovery", || {
        (service.recovery.passes_begun() >= begun + 2).then_some(())
    })
    .await;
}

/// Event: the same with the recovery after a reset on. The agent comes back after the reset like one
/// stopped at the share with nowhere to go (`None`, no move tried), and it is promised only that.
async fn comes_back_after_the_reset(
    no_start: Option<NoStart>,
    new_session: bool,
    approve_copy_to_second: bool,
) {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    if new_session {
        takes_the_session(&core, &pair, &worker);
    }
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = far_reset();
    if approve_copy_to_second {
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
    }
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    match no_start {
        Some(no_start) => {
            moved_without_a_start(&core, &pair, &worker.terminal, &share, no_start, reset);
        }
        None => {
            under_lock(&core, || pair.second.reading(&core, 100, reset));
            plan(&core, &pair.project, &share, &[], true);
            check_gates(&core, &pair.project);
        }
    }
    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    a_whole_pass(&core).await;
    let (record, at) = recorded(&core, &worker.work);
    let told = worker.work.told(&core);
    let open = counted_rows(&core, "recovery_episodes WHERE closed_at IS NULL");

    reset_passes(&core, &pair, reset, 20).await;
    let next = last_launch(&core);
    assert_eq!(next.session, worker.launch.session);
    assert!(next.args.iter().any(|arg| arg == "--resume"));

    assert_eq!(open, 1, "a promise needs a recovery that is open");
    let expected = json!({"reason": "gate_stop", "evidence": "adapter_state",
        "gate": "five_hour_share", "goes_on": true, "until": timestamp(reset),
        "at": timestamp(at)});
    assert_eq!(record, expected);
    assert_eq!(told.len(), 1, "{told:?}");
    let what = format!("{SHARE} It goes on by itself after the reset.");
    let notice = worker.work.notice("worker", &what, at, Some(reset), at);
    assert_eq!(told[0].1, notice);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_the_share_with_nowhere_to_go_comes_back_after_the_reset() {
    let approve_copy_to_second = false;
    comes_back_after_the_reset(None, false, approve_copy_to_second).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_move_finds_no_account_comes_back_after_the_reset() {
    let approve_copy_to_second = true;
    comes_back_after_the_reset(Some(NoStart::AccountFull), false, approve_copy_to_second).await;
}

/// Event: the same where only the client failed at its start, and the second account has room.
/// Recovery does not wait for the reset: it moves the agent there again as soon as the move is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_moved_client_ends_at_its_start_goes_on_at_once() {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = now() + 60 * MINUTE;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let ends = NoStart::ClientEnds;
    moved_without_a_start(&core, &pair, &worker.terminal, &share, ends, reset);
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    let told = worker.work.told(&core);
    assert_eq!(told.len(), 1, "{told:?}");
    let what = format!("{SHARE} It goes on by itself after the reset.");
    assert!(told[0].1.contains(&what), "{told:?}");
}

/// Event: the same with no client left to start at all. There is nothing to come back with after
/// the reset, and nothing says that the agent does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_client_is_gone_is_promised_nothing() {
    let mut core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = now() + 60 * MINUTE;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let gone = (NoStart::ClientGone, reset);
    let check = fails_the_start(&core, &pair, &worker.terminal, &share, gone, || {});
    check.join().unwrap();
    let record =
        json!({"reason": "gate_stop", "evidence": "adapter_state", "gate": "five_hour_share"});
    let told = (SHARE, Some(reset));
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_new_session_finds_no_account_comes_back_after_the_reset() {
    let approve_copy_to_second = false;
    comes_back_after_the_reset(Some(NoStart::AccountFull), true, approve_copy_to_second).await;
}

/// The home of each start of a session, in order.
type Starts = Arc<Mutex<Vec<Option<PathBuf>>>>;

/// The recovery after a reset is on, and the plan's move finds that the client ends at every start
/// but the start `silent`: counted from one, the move's own among them. The first account's reset
/// comes when the case says so. Returns that reset.
async fn moved_to_a_failing_client(
    confirm_ms: u32,
    silent: Option<usize>,
    approve_copy_to_second: bool,
) -> (Core, Pair, Worker, i64, Starts) {
    let core = recovering_with(confirm_ms);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    if approve_copy_to_second {
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
    }
    let reset = far_reset();
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let ends = (NoStart::ClientEnds, reset);
    let mut starts = None;
    let check = fails_the_start(&core, &pair, &worker.terminal, &share, ends, || {
        starts = Some(ends_at_its_start(&core, silent));
    });
    check.join().unwrap();
    (core, pair, worker, reset, starts.unwrap())
}

/// Puts the client back that was moved aside.
fn works_again(core: &Core) {
    let (program, aside) = client(core);
    core.machine.move_program(&aside, &program);
}

/// Waits for each of the three tries to fail, one after the other.
async fn three_tries_fail(core: &Core) {
    for tried in 1..=3 {
        // The time of one try and then the usual bound. Every caller's scene gives a try 5000 ms to
        // show its session (`recovery_confirm_ms`), and a loaded machine has less than that to
        // spare under the usual bound alone.
        let until = Instant::now() + Duration::from_millis(5000) + BOUND;
        while written_off(core) < tried {
            assert!(
                Instant::now() < until,
                "waiting for the next try that failed: {}",
                whole_record(core)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    two_looks(core).await;
}

/// The same, with the three tries spent on the second account before the first one resets.
async fn tries_spent_on_the_second_account(
    approve_copy_to_second: bool,
) -> (Core, Pair, Worker, i64, Starts) {
    let (core, pair, worker, reset, starts) =
        moved_to_a_failing_client(5000, None, approve_copy_to_second).await;
    three_tries_fail(&core).await;
    assert!(now() < reset, "the tries were spent before the reset");
    // Only the second account was tried, by the move and three times after it.
    let tried = starts.lock().unwrap().clone();
    let second = Some(pair.second.home.clone());
    assert_eq!(tried, vec![second; 4]);
    (core, pair, worker, reset, starts)
}

/// Event: every start on the second account fails until the first account has reset. The tries
/// spent there do not use up the one after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_client_keeps_failing_on_the_second_account_comes_back_after_the_reset() {
    for home_has_more in [false, true] {
        let (core, pair, worker, reset, _) =
            tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
        let home = transcript(&worker.launch);
        let spare = pair
            .second
            .home
            .join(home.strip_prefix(&pair.first.home).unwrap());
        let copied = fs::read(&spare).unwrap();
        let mut expected = fs::read(&home).unwrap();
        assert_eq!(expected, copied);
        if home_has_more {
            let line = json!({"type":"assistant", "timestamp":timestamp(now()),
                "sessionId":worker.launch.session, "uuid":Uuid::now_v7(),
                "message":{"role":"assistant","content":[{"type":"text","text":"Already at home"}]}});
            expected.extend_from_slice(format!("{line}\n").as_bytes());
            fs::write(&home, &expected).unwrap();
        }
        fs::File::options()
            .write(true)
            .open(&home)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        let modified = fs::metadata(&home).unwrap().modified().unwrap();
        super::return_source::assert_not_approved(&core, &pair, &pair.first);

        works_again(&core);
        if home_has_more {
            can_be_asked(&pair.first);
            let later = now() + 300 * MINUTE;
            past_reset(&core, reset, || {
                pair.first.reading(&core, 100, later);
                pair.second.reading(&core, 100, later);
            })
            .await;
            two_looks(&core).await;
            assert_no_launch(&core);
            assert_eq!(waiting(&core).0, 2);
            under_lock(&core, || {
                pair.first.reading(&core, 20, later);
                looks_again(&core);
            });
        } else {
            reset_passes(&core, &pair, reset, 20).await;
        }
        let returned = last_launch(&core);
        assert_resume(&returned, &pair.first, &worker.launch);
        let terminal = json!({"id":worker.terminal["id"], "generation":6});
        let _peer = verified_claude(&core, &terminal, &returned, true).await;
        assert_eq!(fs::read(&home).unwrap(), expected);
        assert_eq!(fs::metadata(&home).unwrap().modified().unwrap(), modified);
        super::return_source::assert_not_approved(&core, &pair, &pair.first);
        assert_eq!(
            counted_rows(
                &core,
                "recovery_history WHERE reason = 'claude_copy_approval'"
            ),
            0
        );
        assert_no_launch(&core);
    }
}

/// Event: the same, and the first account is still full when its reset has passed, as by another
/// window. With no other account to take it, the agent is tried again where the move put it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_stays_full_is_tried_again_where_the_move_put_it() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    works_again(&core);
    reset_passes(&core, &pair, reset, 100).await;
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Says that this account can be asked, also where Claude Code never is, as on Windows: a case of the
/// wait for a reading is about code that every system runs.
fn can_be_asked(account: &Account) {
    let mut askable = crate::supervisor::duty::ASKABLE.lock().unwrap();
    askable.push(account.id.clone());
}

/// Event: the reset passes and nothing has been read of the account that was left. The recovery
/// waits for that reading: it does not look again at every tick, and the reading brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_waits_for_a_reading_of_the_left_account_is_looked_at_when_one_comes() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    reset_comes(&core, reset);
    waits_as(&core, "the wait for that reading", |found| {
        found.1.as_deref() == Some("reading")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // A look writes the time of the next one.
    let due = || -> i64 {
        let open = "SELECT due_at FROM recovery_episodes WHERE closed_at IS NULL";
        core.db().query_row(open, [], |row| row.get(0)).unwrap()
    };
    let (mut last, mut looks) = (due(), 0);
    // Twenty ticks of the recovery.
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let next = due();
        if next != last {
            (last, looks) = (next, looks + 1);
        }
    }
    assert_eq!(looks, 0, "looked again before a reading came");
    works_again(&core);
    let later = now() + 300 * MINUTE;
    under_lock(&core, || pair.first.reading(&core, 100, later));
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Event: the third try begins before the reset and is written off after it, its client having shown
/// no session. It was a try from before the reset: the one after it is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_third_try_is_written_off_after_the_reset_still_comes_back() {
    // The move's start and two tries end at once; the third try stays and says nothing.
    const CONFIRM_MS: u32 = 15_000;
    let (core, pair, worker, reset, starts) =
        moved_to_a_failing_client(CONFIRM_MS, Some(4), /* approve_copy_to_second */ true).await;
    // The move's start, then one try after the other.
    for started in 2..=4 {
        wait("the next try", || {
            (starts.lock().unwrap().len() >= started).then_some(())
        })
        .await;
    }
    assert_eq!(starts.lock().unwrap().len(), 4);
    let written_off = "recovery_history WHERE kind = 'proof'";
    assert!(now() < reset, "the third try began before the reset");
    works_again(&core);
    reset_passes(&core, &pair, reset, 20).await;
    assert_eq!(
        counted_rows(&core, written_off),
        2,
        "the third try still waits"
    );
    // The third try is written off when its confirmation time is over, 15 s after it began: the
    // bound of this wait is that time and the usual one.
    let until = Instant::now() + Duration::from_millis(CONFIRM_MS.into()) + BOUND;
    while counted_rows(&core, written_off) < 3 {
        assert!(
            Instant::now() < until,
            "waiting for the end of the third try"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// The first account's reset has passed: `readings` says what has been read since, and the recovery
/// looks again.
async fn past_reset(core: &Core, reset: i64, readings: impl FnOnce()) -> i64 {
    let came = reset_comes(core, reset);
    tokio::time::sleep(Duration::from_millis(500)).await;
    under_lock(core, || {
        readings();
        looks_again(core);
    });
    came
}

/// The recovery looks now. Call it under the store's lock.
fn looks_again(core: &Core) {
    let due = "UPDATE recovery_episodes SET due_at = ?1 WHERE state = 'waiting'";
    core.db().execute(due, [now()]).unwrap();
}

/// The tries that the open episode has used up, why it waits and until when.
fn waiting(core: &Core) -> (u32, Option<String>, Option<i64>) {
    waiting_now(core).unwrap_or_else(|| panic!("no episode waits: {}", whole_record(core)))
}

/// The attempts, the reason of the wait and its due time of the episode that waits, if one does.
fn waiting_now(core: &Core) -> Option<(u32, Option<String>, Option<i64>)> {
    let open = "SELECT attempts, wait_reason, wait_due_at FROM recovery_episodes
                WHERE closed_at IS NULL AND state = 'waiting'";
    core.db()
        .query_row(open, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .unwrap()
}

/// Waits until the episode that waits is as `seen` says. A moment with none that waits is passed
/// over, and the whole record is printed if the wait gives up.
async fn waits_as(
    core: &Core,
    message: &str,
    seen: impl Fn((u32, Option<String>, Option<i64>)) -> bool,
) {
    let until = Instant::now() + BOUND;
    while !waiting_now(core).is_some_and(&seen) {
        assert!(
            Instant::now() < until,
            "waiting for {message}: {}",
            whole_record(core)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Every episode and every history row, for a case that falls.
fn whole_record(core: &Core) -> String {
    let episodes = "SELECT ifnull(group_concat(json_object('state', state, 'reason', reason,
                      'wait', wait_reason, 'attempts', attempts, 'cause', cause,
                      'opened', opened_at, 'closed', closed_at, 'due', due_at), ' '), 'none')
                    FROM recovery_episodes";
    let history = "SELECT ifnull(group_concat(kind || ':' || ifnull(reason, '-') || '@' || at,
                     ' '), 'none') FROM recovery_history";
    let [episodes, history] = [episodes, history].map(|sql| {
        core.db()
            .query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    });
    format!("at {}, episodes {episodes}, history {history}", now())
}

/// The starts that the recovery has written off.
fn written_off(core: &Core) -> i64 {
    counted_rows(core, "recovery_history WHERE kind = 'proof'")
}

async fn ends_for_its_tries(core: &Core) {
    let ended = "recovery_episodes WHERE state = 'failed' AND reason = 'attempts'";
    wait("the end of the recovery", || {
        (counted_rows(core, ended) == 1).then_some(())
    })
    .await;
    two_looks(core).await;
}

/// A reading that says full and names no time for it.
fn full_with_no_reset(core: &Core, account: &Account) {
    account.reading(core, 100, now() + 300 * MINUTE);
    let unnamed = "UPDATE account_readings
                   SET reading = json_remove(reading, '$.windows[0].resets_at')
                   WHERE account_id = ?1";
    let changed = core.db().execute(unnamed, [&account.id]).unwrap();
    assert_eq!(changed, 1);
}

/// Event: every try was on the second account, the first one has reset, and the try on it fails too.
/// It began with room there: the recovery ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_try_after_a_proven_reset_fails_is_tried_no_more() {
    let (core, pair, worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    reset_passes(&core, &pair, reset, 20).await;
    ends_for_its_tries(&core).await;
    let tried = starts.lock().unwrap().clone();
    assert_eq!(tried.len(), 5);
    assert_eq!(tried[4], Some(pair.first.home.clone()));
    let (record, _) = recorded(&core, &worker.work);
    assert_eq!(record["goes_on"], Value::Null, "{record}");
}

/// Event: the first account is still full when its reset has passed, and says when it resets next.
/// The second is tried once, and that try fails: it used up nothing. Nothing more is tried before the
/// next reset, after which the same holds again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_first_account_stays_full_is_tried_once_for_each_reset() {
    let (core, pair, worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    let next = reset + 10_000;
    let later = now() + 300 * MINUTE;
    let told = worker.work.told(&core);
    past_reset(&core, reset, || {
        pair.first.reading(&core, 100, next);
        pair.second.reading(&core, 20, later);
    })
    .await;
    wait("the try that failed", || {
        (written_off(&core) == 4).then_some(())
    })
    .await;
    two_looks(&core).await;
    let limit = Some("limit".to_owned());
    assert_eq!(waiting(&core), (2, limit, Some(next)));
    assert_eq!(worker.work.told(&core), told);
    // What the screens say after that try, which ADE-829 takes on.
    let (record, _) = recorded(&core, &worker.work);
    let terminal = worker.terminal["id"].as_str().unwrap();
    {
        let store = store(&core);
        let store = store.lock().unwrap();
        let row =
            crate::tasks::ended::after_stop(&core.service(), &store, terminal, false).unwrap();
        eprintln!("PROBE row 4, record: {record}");
        eprintln!(
            "PROBE row 4, row: until {:?}, goes_on {}",
            row.until, row.goes_on
        );
    }
    assert_eq!(record["goes_on"], true, "{record}");

    under_lock(&core, || {
        pair.first.reading(&core, 100, next);
        looks_again(&core);
    });
    two_looks(&core).await;
    assert!(now() < next, "looked before the next reset");
    assert_eq!(starts.lock().unwrap().len(), 5);

    works_again(&core);
    past_reset(&core, next, || pair.first.reading(&core, 100, later)).await;
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Event: the same, and the reading names no next reset. The second is tried once, and then nothing
/// until the first account has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_full_account_names_no_reset_is_tried_once_on_the_other() {
    let (core, pair, worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        full_with_no_reset(&core, &pair.first);
        pair.second.reading(&core, 20, later);
    })
    .await;
    wait("the try that failed", || {
        (written_off(&core) == 4).then_some(())
    })
    .await;
    two_looks(&core).await;
    under_lock(&core, || looks_again(&core));
    two_looks(&core).await;
    let (attempts, _, until) = waiting(&core);
    assert_eq!((attempts, until), (2, None));
    assert_eq!(starts.lock().unwrap().len(), 5);

    works_again(&core);
    under_lock(&core, || {
        pair.first.reading(&core, 20, later);
        looks_again(&core);
    });
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// Event: the first account's reset has passed and nothing has read it since. The try that is left
/// is not spent on the second account, and a reading with room then takes the agent back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_left_account_is_not_read_yet_waits_for_that_reading() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    works_again(&core);
    past_reset(&core, reset, || {}).await;
    waits_as(&core, "the wait for a reading", |found| {
        found.1.as_deref() == Some("reading")
    })
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert_eq!(waiting(&core).0, 2);
    under_lock(&core, || {
        pair.first.reading(&core, 20, now() + 300 * MINUTE);
        looks_again(&core);
    });
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// Event: the first account has reset and has room, and the person holds it. The try on the second
/// fails: the reset was proven, and the recovery ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_reset_account_is_held_has_one_try_left_on_the_other() {
    let (core, pair, _worker, reset, starts) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    hold(&core, &pair.project, &pair.first).await;
    reset_passes(&core, &pair, reset, 20).await;
    ends_for_its_tries(&core).await;
    let tried = starts.lock().unwrap().clone();
    let second = Some(pair.second.home.clone());
    assert_eq!(tried, vec![second; 5]);
}

/// Event: the try on the second account fails with no reset proven, and then the first one is read
/// with room while the person holds it. The reset is proven now: the second is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_reset_is_proven_while_that_account_is_held_goes_on_on_the_other() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        full_with_no_reset(&core, &pair.first);
        pair.second.reading(&core, 20, later);
    })
    .await;
    wait("the try that failed", || {
        (written_off(&core) == 4).then_some(())
    })
    .await;
    two_looks(&core).await;
    works_again(&core);
    hold(&core, &pair.project, &pair.first).await;
    under_lock(&core, || {
        pair.first.reading(&core, 20, later);
        looks_again(&core);
    });
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Event: the try on the second account begins with room proven on the first one, which the person
/// holds, and the first one is read again while that try waits for its session. It is still a try
/// after the proof: the recovery ends, also after another reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_proven_try_is_read_over_again_is_tried_no_more() {
    let (core, pair, _worker, reset, starts) =
        moved_to_a_failing_client(5000, Some(5), /* approve_copy_to_second */ true).await;
    three_tries_fail(&core).await;
    assert!(now() < reset, "the tries were spent before the reset");
    hold(&core, &pair.project, &pair.first).await;
    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        pair.first.reading(&core, 20, later);
        pair.second.reading(&core, 20, later);
    })
    .await;
    wait("the fourth try", || {
        (starts.lock().unwrap().len() == 5).then_some(())
    })
    .await;
    under_lock(&core, || pair.first.reading(&core, 20, later));
    ends_for_its_tries(&core).await;
    under_lock(&core, || {
        pair.first.reading(&core, 20, later);
        looks_again(&core);
    });
    two_looks(&core).await;
    let tried = starts.lock().unwrap().clone();
    let second = Some(pair.second.home.clone());
    assert_eq!(tried, vec![second; 5]);
}

/// Event: both accounts are full when the first one's reset has passed. No try is spent on that, and
/// the agent comes back where there is room first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_accounts_are_both_full_comes_back_where_room_is_first() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    works_again(&core);
    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        pair.first.reading(&core, 100, later);
        pair.second.reading(&core, 100, later);
    })
    .await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert_eq!(waiting(&core).0, 2);
    under_lock(&core, || {
        pair.second.reading(&core, 20, later);
        looks_again(&core);
    });
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
}

/// Event: the try on the second account begins after the reset, the first one still full then, and
/// the first gets room while that try waits for its session. It began before the proof: written off,
/// it has used up nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_try_began_before_the_room_was_read_still_comes_back() {
    let (core, pair, worker, reset, starts) =
        moved_to_a_failing_client(5000, Some(5), /* approve_copy_to_second */ true).await;
    can_be_asked(&pair.first);
    three_tries_fail(&core).await;
    assert!(now() < reset, "the tries were spent before the reset");
    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        pair.first.reading(&core, 100, later);
        pair.second.reading(&core, 20, later);
    })
    .await;
    wait("the fourth try", || {
        (starts.lock().unwrap().len() == 5).then_some(())
    })
    .await;
    assert_eq!(starts.lock().unwrap()[4], Some(pair.second.home.clone()));
    works_again(&core);
    under_lock(&core, || pair.first.reading(&core, 20, later));
    wait("the end of that try", || {
        (written_off(&core) == 4).then_some(())
    })
    .await;
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
}

/// Event: the move found no account, and both are still full when the first one's reset has passed.
/// No try has run: the record and the row carry the time that the recovery waits for now, and nobody
/// is told again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_waits_past_its_reset_has_the_new_time_in_its_record() {
    let core = recovering();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    can_be_asked(&pair.first);
    can_be_asked(&pair.second);
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = far_reset();
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let full = NoStart::AccountFull;
    moved_without_a_start(&core, &pair, &worker.terminal, &share, full, reset);
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let (mut record, _) = recorded(&core, &worker.work);
    let told = worker.work.told(&core);

    let later = now() + 300 * MINUTE;
    past_reset(&core, reset, || {
        pair.first.reading(&core, 100, later);
        pair.second.reading(&core, 100, later);
    })
    .await;
    record["until"] = json!(timestamp(later));
    wait("the new time", || {
        (worker.work.ended(&core) == record).then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_eq!(worker.work.told(&core), told);
    person_hears_the_same(&core, &worker.terminal, &record);
    assert_no_launch(&core);
}

/// Event: the move took the agent to an account of another client, whose program is then gone. Once
/// the first account has reset, the agent comes back there, in the session that it left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_move_to_another_client_ran_nobody_comes_back_after_the_reset() {
    let core = recovering();
    let launches = fake_codex(&core);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol"]);
    let later = now() + 300 * MINUTE;
    codex.reading(&core, 20, later);
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    let reset = far_reset();
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let other = Pair {
        project: pair.project.clone(),
        first: pair.first,
        second: codex,
    };
    let share = [(&other.first, Some(50)), (&other.second, None)];
    let program = core.root.path().canonicalize().unwrap().join("bin/codex");
    let aside = program.with_extension("aside");
    let launch_lock = core.service().before_launch(&other.second.id);
    let held = launch_lock.lock().unwrap();
    plan(&core, &other.project, &share, &[], true);
    let service = core.service();
    let project = other.project.clone();
    let runtime = tokio::runtime::Handle::current();
    let check = std::thread::spawn(move || {
        let _inside = runtime.enter();
        service
            .pty
            .check_gates(&service, GateScope::Project(project));
    });
    wait_blocking("the start on the other client", || {
        second_end(&core, &worker.terminal).is_some()
    });
    under_lock(&core, || core.machine.move_program(&program, &aside));
    drop(held);
    check.join().unwrap();
    wait_blocking("the end of the move", || {
        counted_rows(
            &core,
            "role_handovers WHERE phase NOT IN ('done', 'failed', 'cancelled')",
        ) == 0
    });
    assert!(launches.try_recv().is_err(), "no start on the other client");

    past_reset(&core, reset, || other.first.reading(&core, 20, later)).await;
    assert_resume(&last_launch(&core), &other.first, &worker.launch);
}

/// A client that answers what it is asked and ends at every start of a session but the start
/// `silent`, which runs and reports none. Records the home of each start.
fn ends_at_its_start(core: &Core, silent: Option<usize>) -> Starts {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let seen = starts.clone();
    let (program, _) = client(core);
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
            let home = home.map(PathBuf::from);
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
            } else if claude_answers::asked(&args) {
                claude_answers::answer(&ctx);
            } else {
                let start = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(home);
                    seen.len()
                };
                if Some(start) != silent {
                    ctx.exit(1);
                    return;
                }
                while !matches!(
                    ctx.next_event(true, BOUND),
                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                ) {}
            }
        }),
    );
    starts
}

/// Opens the gate once the core is stopping, so that a move which waits there sees the stop before
/// anything else. Whatever stops the core opens it, the drop of a case that failed too, and one
/// bound, for the move's arrival and the stop together, opens it in any case. Says whether the stop
/// came.
fn opens_as_the_core_stops(
    core: &Core,
    gate: Arc<crate::pty::tests_hook::Gate>,
) -> std::thread::JoinHandle<bool> {
    let service = core.service.clone();
    std::thread::spawn(move || {
        let until = Instant::now() + BOUND;
        gate.parks_within(BOUND);
        let stops = || {
            let service = service.upgrade();
            service.is_none_or(|service| service.pty.check_stopping().is_err())
        };
        while !stops() && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
        let stopped = stops();
        gate.open();
        stopped
    })
}

/// Event: the core ends right after the client on the new account has, before the move has seen
/// that. The next start tells the stop, at the share that it was, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_cut_short_by_the_end_of_the_core_is_told_at_the_next_start() {
    let mut core = looks_often("move_confirm_ms = 5000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let reset = now() + 60 * MINUTE;
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    // The move does not look at the new start before the core is stopping.
    let terminal = worker.terminal["id"].as_str().unwrap();
    let gate = core.service().pty.park_check_of(terminal);
    let opens = opens_as_the_core_stops(&core, gate.clone());
    let ends = (NoStart::ClientEnds, reset);
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let check = fails_the_start(&core, &pair, &worker.terminal, &share, ends, || {});
    assert!(
        gate.parks_within(BOUND),
        "the move has not come to its look"
    );
    wait_blocking("the end of the client", || {
        second_end(&core, &worker.terminal) == Some(Some("exited".into()))
    });
    let moving = counted_rows(&core, "account_moves WHERE finished_at IS NULL");
    assert_eq!(moving, 1, "the move is not over");
    stop_core(&mut core);
    assert!(opens.join().unwrap(), "the core did not stop");
    check.join().unwrap();
    let (program, aside) = client(&core);
    core.machine.move_program(&aside, &program);
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let settings = core.program_files.as_deref();
    let next = core.machine.another_instance();
    let (service, served) = Core::serve(next, &bin, settings, false, None);
    core.service = service;
    core.thread = Some(served);
    let _owner = core.owner().await;

    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let (_, at) = recorded(&core, &worker.work);
    let record = json!({"reason": "gate_stop", "evidence": "adapter_state",
        "gate": "five_hour_share", "until": timestamp(reset), "at": timestamp(at)});
    let notice = worker.work.notice("worker", SHARE, at, Some(reset), at);
    worker.work.told_once(&core, &record, &notice);
    core.restart();
    two_looks(&core).await;
    worker.work.told_once(&core, &record, &notice);
}

/// Event: the move has succeeded, and the client on the new account ends later by itself. That is
/// an end like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_client_ends_after_a_finished_move_is_told_as_ended() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let _mortal = Mortal::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    under_lock(&core, || pair.first.reading(&core, 60, now() + 60 * MINUTE));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &share, &[], true);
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

    let id = worker.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(id, b"exit\r");
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let (record, at) = recorded(&core, &worker.work);
    let expected = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
    assert_eq!(record, expected);
    assert_eq!(worker.work.told(&core).len(), 1);
}

/// Event: the person, or the lead that started the agent, stops it while it is being moved. Their
/// order holds also after the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_by_order_during_a_move_stays_down_after_the_reset() {
    for by_the_lead in [false, true] {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (_, seat) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "boss", "lead")
            .await;
        let (mut boss, _) = core.capability(&seat).await;
        let (started, launch) = core
            .launch(&mut boss, &pair.project, &pair.first.id, "worker", "worker")
            .await;
        counted(&launch);
        let mut peer = verified_claude(&core, &started["terminal"], &launch, false).await;
        idle(&core, &mut peer, &started["terminal"], &launch).await;
        recovers_after_a_reset(&mut owner, &started["role"]["id"]).await;
        let reset = far_reset();
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        under_lock(&core, || pair.first.reading(&core, 60, reset));
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        assert_resume(&last_launch(&core), &pair.second, &launch);
        let order = json!({"role_id": started["role"]["id"], "expect_generation": 2,
            "grace_ms": 0});
        let caller = if by_the_lead { &mut boss } else { &mut owner };
        ok(&caller.mutation("agent.stop", order, Uuid::now_v7()).await);
        wait("the end of the move", || {
            (counted_rows(&core, "account_moves WHERE finished_at IS NULL") == 0).then_some(())
        })
        .await;
        reset_passes(&core, &pair, reset, 20).await;
        two_looks(&core).await;
        assert_no_launch(&core);
        let open = counted_rows(&core, "recovery_episodes WHERE closed_at IS NULL");
        assert_eq!(open, 0, "by the lead: {by_the_lead}");
    }
}

/// Event: the person takes the account out of the project's plan, and the other account fills up
/// before the agent starts there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_finds_no_account_leaves_the_removed_account_as_the_reason() {
    let mut core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let others = [(&pair.second, None)];
    let reset = now() + 60 * MINUTE;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    moved_without_a_start(
        &core,
        &pair,
        &worker.terminal,
        &others,
        NoStart::AccountFull,
        reset,
    );
    let record = json!({"reason": "account_removed", "evidence": "adapter_state"});
    let told = (REMOVED, None);
    told_once_for_good(&mut core, &worker.terminal, &worker.work, record, told).await;
    assert_no_launch(&core);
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
async fn an_agent_lost_in_a_move_off_a_full_account_is_told_once_at_that_limit() {
    let mut core = looks_often("move_confirm_ms = 1000\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let reset = now() + 60 * MINUTE;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    under_lock(&core, || pair.first.reading(&core, 100, reset));
    check_gates(&core, &pair.project);
    assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    assert!(worker.work.told(&core).is_empty());
    wait("the end of the move", || {
        (move_states(&core, &worker.terminal) == ["failed"]).then_some(())
    })
    .await;
    let record = json!({"reason": "at_limit", "evidence": "adapter_state"});
    let told = ("Its usage limit is used up.", Some(reset));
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
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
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
