//! What whoever gave out the work hears when adehq itself stops the agent (docs/contracts/tasks.md
//! 2.4): at a bound that the person set, at a full account that nothing moves it off, after its
//! account left the plan, and after a move of adehq's own that failed.
use super::*;

const CEILING: &str = "adehq stopped it: its account reached the ceiling that the person set.";
const SHARE: &str = "adehq stopped it: the project used up its share of the account.";
const REMOVED: &str = "adehq stopped it: its account was taken out of the project's plan. \
                       It does not go on by itself.";

/// A worker on the first account, with a task and with its turn over.
struct Worker {
    terminal: Value,
    work: Work,
    launch: Launch,
    peer: Client,
}

impl Worker {
    async fn idle(core: &Core, owner: &mut Client, pair: &Pair) -> Self {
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
        let peer = verified_claude(core, &terminal, &launch, false).await;
        Self {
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
    core.restart();
    two_looks(core).await;
    work.told_once(core, &record, &notice);
}

/// Event: the person keeps a part of the subscription for themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_the_ceiling_of_its_account_is_told_once() {
    for moves in [false, true] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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

/// Event: two projects share one subscription, and this one has used its part.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stopped_at_the_projects_share_is_told_once() {
    for moves in [false, true] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "move_confirm_ms = 1000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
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

/// The stop comes before the ended turn is told, and nobody looks at a stopped agent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_right_after_a_turn_without_a_hand_in_is_told_once_and_not_lost() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
