//! An account on hold (pick.md, holds): adehq chooses another one wherever it chooses, work that
//! already runs there goes on, and a role with nowhere to go waits for its person.
use super::*;
use crate::{
    pick::after_choice,
    store::Store,
    wire::{pick::HoldRecord, tasks::TaskActor},
};

const HOUR: i64 = 3_600_000;

pub(super) type Shared = Arc<Mutex<Store>>;

/// Write a hold directly: one that has already run out, or one set at an exact moment.
pub(super) fn write_hold(store: &Shared, account: &str, until: i64) {
    let hold = HoldRecord {
        hold_id: Uuid::now_v7().to_string(),
        account_id: account.into(),
        issuer: TaskActor::Owner,
        why: "Kept for the release".into(),
        issued_at: timestamp(now()),
        until: timestamp(until),
        lifted: None,
    };
    let mut store = store.lock().unwrap();
    store.apply(&[Change::SetPickHold(&hold, until)]).unwrap();
}

pub(super) fn store(core: &Core) -> Shared {
    core.service().store_handle().unwrap()
}

/// The next choice for a project, stopped right after it was made and before anything is admitted.
struct Choice {
    account: mpsc::Receiver<String>,
    go_on: mpsc::Sender<()>,
}

fn next_choice(project: &str) -> Choice {
    let (chosen, account) = mpsc::channel();
    let (go_on, resumed) = mpsc::channel();
    after_choice::set(project, move |account| {
        let _ = chosen.send(account.to_owned());
        let _ = resumed.recv_timeout(BOUND);
    });
    Choice { account, go_on }
}

impl Choice {
    /// The choice was `account`: put that account on hold, then let the choice go on.
    fn hold(self, core: &Core, account: &Account) {
        let chosen = self.account.recv_timeout(BOUND).expect("a choice");
        assert_eq!(chosen, account.id, "the account of the first choice");
        write_hold(&store(core), &account.id, now() + HOUR);
        self.go_on.send(()).expect("the choice still waits");
    }
}

/// Put an account on hold as its owner does, with the impact confirmed when asked.
pub(super) async fn hold(core: &Core, project: &str, account: &Account) -> Value {
    let mut owner = core.owner().await;
    let mut args = json!({"project_id":project, "account_id":account.id,
        "until":timestamp(now() + HOUR), "why":"Kept for the release"});
    let mut response = owner
        .mutation("pick.hold.set", args.clone(), Uuid::now_v7())
        .await;
    if response["error"]["code"] == "hold_last_room" {
        args["confirm_impact"] = response["error"]["details"]["confirm_impact"].clone();
        response = owner.mutation("pick.hold.set", args, Uuid::now_v7()).await;
    }
    ok(&response)["hold"].clone()
}

pub(super) async fn lift(core: &Core, project: &str, hold: &Value) {
    let args = json!({"project_id":project, "account_id":hold["account_id"],
        "hold_id":hold["hold_id"]});
    let mut owner = core.owner().await;
    let response = owner.mutation("pick.hold.lift", args, Uuid::now_v7()).await;
    assert!(ok(&response)["hold"]["lifted"].is_object(), "{response}");
}

async fn tab(owner: &mut Client, project: &str, terminal: &Value) -> Value {
    let response = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    ok(&response)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == terminal["id"])
        .unwrap()
        .clone()
}

/// The tab once it waits for its person on a blocked move.
async fn blocked_tab(owner: &mut Client, project: &str, terminal: &Value) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let row = tab(owner, project, terminal).await;
        if row["state"] != "running" && row["waits"]["reason"] == "move_blocked" {
            return row;
        }
        assert!(Instant::now() < until, "waiting for the blocked tab: {row}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn assert_skipped(tab: &Value, account: &Account, hold: &Value) {
    let skipped = &tab["account_move_blocked"]["skipped"];
    assert!(
        skipped.as_array().unwrap().contains(&json!({
            "account_id":account.id, "reason":"account_held", "until":hold["until"],
        })),
        "{tab}"
    );
}

pub(super) fn assert_held(response: &Value, account: &Account, hold: &Value) {
    let refusal = &response["error"];
    assert_eq!(refusal["code"], "account_unusable", "{response}");
    assert_eq!(refusal["retryable"], false, "{response}");
    assert_eq!(refusal["details"]["reason"], "account_held", "{response}");
    assert_eq!(refusal["details"]["account_id"], account.id, "{response}");
    assert_eq!(refusal["details"]["until"], hold["until"], "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_passes_over_a_held_account_until_the_hold_is_lifted_or_runs_out() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;

    let held = hold(&core, &pair.project, &pair.first).await;
    let response = start(&mut owner, &pair.project, "during-the-hold").await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);

    lift(&core, &pair.project, &held).await;
    let response = start(&mut owner, &pair.project, "after-the-lift").await;
    assert_account(ok(&response), &pair.first);
    assert_home(&last_launch(&core), &pair.first);

    write_hold(&store(&core), &pair.first.id, now() - 1);
    let response = start(&mut owner, &pair.project, "after-the-end").await;
    assert_account(ok(&response), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_set_after_the_choice_makes_the_start_choose_again() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let choice = next_choice(&pair.project);
    let project = pair.project.clone();
    let starting = tokio::spawn(async move { start(&mut owner, &project, "worker").await });
    choice.hold(&core, &pair.first);
    let response = starting.await.unwrap();
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_set_after_admission_starts_nothing_and_the_next_start_chooses_again() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let service = core.service();
    let launch_lock = service.before_launch(&pair.first.id);
    let project = pair.project.clone();
    let until = now() + HOUR;
    let starting;
    {
        let launching = launch_lock.lock().unwrap();
        starting = tokio::spawn(async move {
            let response = start(&mut owner, &project, "worker").await;
            (response, owner)
        });
        wait_blocking("the admitted start", || {
            let count: i64 = core
                .db()
                .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
                .unwrap();
            count == 1
        });
        write_hold(&store(&core), &pair.first.id, until);
        drop(launching);
    }
    let (refused, mut owner) = starting.await.unwrap();
    let refusal = &refused["error"];
    assert_eq!(refusal["code"], "conflict", "{refused}");
    assert_eq!(refusal["details"]["reason"], "pick_state_changed");
    assert_eq!(refusal["details"]["account_id"], pair.first.id);
    assert_eq!(refusal["details"]["until"], timestamp(until));
    assert_no_launch(&core);

    let response = start(&mut owner, &pair.project, "worker").await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
}

/// A move at a limit, with three accounts in the plan and the second one on hold: from before
/// the choice, or from the moment after it.
async fn move_past_a_hold(after_the_choice: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + HOUR);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None), (&third, None)],
        &[],
        true,
    );
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    let choice = if after_the_choice {
        Some(next_choice(&pair.project))
    } else {
        hold(&core, &pair.project, &pair.second).await;
        None
    };
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    if let Some(choice) = choice {
        choice.hold(&core, &pair.second);
    }
    assert_resume(&last_launch(&core), &third, &source);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_at_a_limit_passes_over_a_held_account() {
    move_past_a_hold(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_target_was_held_after_the_choice_chooses_again() {
    move_past_a_hold(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_account_named_by_hand_is_refused_and_its_running_work_goes_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let launch = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;

    let held = hold(&core, &pair.project, &pair.first).await;
    check_gates(&core, &pair.project);
    let named = json!({"project_id":pair.project, "role":{"key":"named","title":"named"},
        "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}});
    let refused = owner.mutation("agent.start", named, Uuid::now_v7()).await;
    assert_held(&refused, &pair.first, &held);

    // A restart on the same account is a new start: it is refused before the agent is stopped.
    let mut again = stop(started);
    again["session"] = json!("resume");
    again["account_id"] = json!(pair.first.id);
    let refused = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    assert_held(&refused, &pair.first, &held);

    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert!(move_states(&core, terminal).is_empty());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_with_the_other_account_on_hold_leaves_the_role_waiting_with_the_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    let launch = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    // The person's ceiling stops the agent here: the full window alone would not.
    let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
    assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
    let held = hold(&core, &pair.project, &pair.second).await;
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);

    let blocked = blocked_tab(&mut owner, &pair.project, terminal).await;
    assert_skipped(&blocked, &pair.second, &held);
    let refused = start(&mut owner, &pair.project, "another").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert!(
        refused["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| candidate["account_id"] == pair.second.id
                && candidate["reasons"] == json!(["account_held"])
                && candidate["until"] == held["until"]),
        "{refused}"
    );
    assert_no_launch(&core);

    // Renaming the stopped tab writes its row again and leaves the wait in place.
    let renamed = owner
        .req(
            "terminal.rename",
            json!({"terminal_id":terminal["id"], "title":"Release worker"}),
        )
        .await;
    ok(&renamed);
    let row = tab(&mut owner, &pair.project, terminal).await;
    assert_eq!(row["waits"], blocked["waits"], "{row}");

    lift(&core, &pair.project, &held).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    assert_account(ok(&response), &pair.second);
    last_launch(&core);
    let row = tab(&mut owner, &pair.project, terminal).await;
    assert_ne!(row["waits"]["reason"], "move_blocked", "{row}");
    assert!(row["account_move_blocked"].is_null(), "{row}");
}

/// Event: an agent stops at its limit while one other account is at 94% and the last one is on
/// hold. A new start may still use the one at 94%, and a session with its whole history may not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_with_the_other_account_near_its_own_leaves_the_role_waiting_with_the_time() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + HOUR);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None), (&third, None)],
        &[],
        true,
    );
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    let launch = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    // The person's ceiling stops the agent here: the full window alone would not.
    let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
    assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
    let held = hold(&core, &pair.project, &third).await;
    let until = now() + 2 * HOUR;
    super::choice::nearly_used(&core, &pair.second, 94, until);
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);

    let blocked = blocked_tab(&mut owner, &pair.project, terminal).await;
    let skipped = json!({
        "account_id":pair.second.id, "reason":"slowed", "until":timestamp(until),
    });
    let all = blocked["account_move_blocked"]["skipped"]
        .as_array()
        .unwrap();
    assert!(all.contains(&skipped), "{blocked}");
    assert_skipped(&blocked, &third, &held);
    assert_no_launch(&core);

    let response = start(&mut owner, &pair.project, "another").await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
}

/// Event: a start is asked for while every account of the plan is at 98% or more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_only_slowing_down_refuses_names_the_account_and_the_time() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let until = now() + HOUR;
    super::choice::nearly_used(&core, &pair.first, 98, until);
    super::choice::nearly_used(&core, &pair.second, 99, until + HOUR);
    let refused = start(&mut owner, &pair.project, "worker").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["retry_at"], timestamp(until), "{refused}");
    let slowed = &details["slowed_from"];
    assert_eq!(slowed["account_id"], pair.first.id, "{refused}");
    assert_eq!(slowed["reason"], "no_room", "{refused}");
    assert_eq!(slowed["window"], "five_hour", "{refused}");
    assert_eq!(slowed["used_percent"], 98.0, "{refused}");
    assert_eq!(slowed["until"], timestamp(until), "{refused}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_waits_for_a_held_account_and_resumes_when_the_hold_is_lifted() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let peer = verified_claude(&core, terminal, &source, false).await;
    reboot_policy(&mut owner, started).await;
    let first = hold(&core, &pair.project, &pair.first).await;
    let second = hold(&core, &pair.project, &pair.second).await;
    drop(peer);
    core.restart();

    let mut owner = core.owner().await;
    let blocked = blocked_tab(&mut owner, &pair.project, terminal).await;
    assert_skipped(&blocked, &pair.first, &first);
    assert_skipped(&blocked, &pair.second, &second);
    // The episode saves its wait right after the tab's block.
    let until = Instant::now() + BOUND;
    loop {
        let response = owner
            .req("role.list", json!({"project_id":pair.project}))
            .await;
        let role = &ok(&response)["roles"][0];
        if role["recovery"]["waiting"] == "account_held" {
            break;
        }
        assert!(Instant::now() < until, "waiting for the hold: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_no_launch(&core);

    lift(&core, &pair.project, &first).await;
    assert_resume(&last_launch(&core), &pair.first, &source);
}

/// The episode's next look would come a minute later at the earliest, so the launch here is the
/// same attempt's second choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_whose_successor_was_held_after_the_choice_chooses_again() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + HOUR);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None), (&third, None)],
        &[],
        true,
    );
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let source = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, started).await;
    pair.first.reading(&core, 100, now() + HOUR);
    drop(peer);
    let choice = next_choice(&pair.project);
    core.restart();
    choice.hold(&core, &pair.second);
    assert_resume(&last_launch(&core), &third, &source);
    assert_no_launch(&core);
}

/// A role that stopped at its limit with both other accounts of its plan on hold.
struct Waiting {
    pair: Pair,
    third: Account,
    terminal: Value,
    /// The holds of the second and the third account.
    holds: [Value; 2],
    before: Value,
}

async fn waiting_role(core: &Core, owner: &mut Client) -> Waiting {
    let pair = Pair::claude(core, owner, false).await;
    let third = Account::register(core, owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(core, 20, now() + HOUR);
    plan(
        core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None), (&third, None)],
        &[],
        true,
    );
    let response = start(owner, &pair.project, "worker").await;
    let started = ok(&response);
    let launch = last_launch(core);
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    // The person's ceiling stops the agent here: the full window alone would not.
    let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
    assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
    let holds = [
        hold(core, &pair.project, &pair.second).await,
        hold(core, &pair.project, &third).await,
    ];
    pair.first.reading(core, 100, now() + HOUR);
    check_gates(core, &pair.project);
    let before = blocked_tab(owner, &pair.project, &terminal).await;
    assert_skipped(&before, &pair.second, &holds[0]);
    assert_skipped(&before, &third, &holds[1]);
    Waiting {
        pair,
        third,
        terminal,
        holds,
        before,
    }
}

/// The core tells every window that the second account's hold is over: the tab comes with that
/// account skipped without an end, the other hold as it was, and the same wait.
async fn told_that_the_hold_ended(events: &mut Client, waiting: &Waiting) {
    let tab = tokio::time::timeout(BOUND, async {
        loop {
            let event = events.read().await;
            let tab = &event["data"]["terminal"];
            if event["name"] != "terminal.updated" || tab["id"] != waiting.terminal["id"] {
                continue;
            }
            let free = json!({"account_id":waiting.pair.second.id, "reason":"account_held"});
            let skipped = &tab["account_move_blocked"]["skipped"];
            if skipped
                .as_array()
                .is_some_and(|skipped| skipped.contains(&free))
            {
                return tab.clone();
            }
        }
    })
    .await
    .expect("the core tells that the hold ended");
    assert_skipped(&tab, &waiting.third, &waiting.holds[1]);
    assert_eq!(tab["waits"], waiting.before["waits"], "{tab}");
}

async fn terminal_events(core: &Core) -> Client {
    let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
    ok(&events
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);
    events
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_role_is_told_when_the_first_of_its_holds_is_lifted() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let waiting = waiting_role(&core, &mut owner).await;
    let mut events = terminal_events(&core).await;
    lift(&core, &waiting.pair.project, &waiting.holds[0]).await;
    told_that_the_hold_ended(&mut events, &waiting).await;
    assert_no_launch(&core);

    let response = start(&mut owner, &waiting.pair.project, "worker").await;
    assert_account(ok(&response), &waiting.pair.second);
    last_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_role_is_told_when_the_first_of_its_holds_runs_out() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let waiting = waiting_role(&core, &mut owner).await;
    let mut events = terminal_events(&core).await;
    // The hold's own end passes; nobody lifts it.
    let changed = core
        .db()
        .execute(
            "UPDATE pick_holds SET until_ms = ?1 WHERE id = ?2",
            params![now() - 1, waiting.holds[0]["hold_id"].as_str()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    told_that_the_hold_ended(&mut events, &waiting).await;
    assert_no_launch(&core);
}
