//! An account on hold (pick.md, holds): adehq chooses another one wherever it chooses, work that
//! already runs there goes on, and a role with nowhere to go waits for its person.
use super::*;
use crate::{
    pick::after_choice,
    store::Store,
    wire::{pick::HoldRecord, tasks::TaskActor},
};

const HOUR: i64 = 3_600_000;

type Shared = Arc<Mutex<Store>>;

/// Write a hold directly: one that has already run out, or one set at an exact moment.
fn write_hold(store: &Shared, account: &str, until: i64) {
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

fn store(core: &Core) -> Shared {
    core.service().store_handle().unwrap()
}

async fn picker(core: &Core) -> Client {
    let (picker, welcome) = core
        .hello(core.owner_pid, None, &["accounts", "pick"])
        .await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("pick")),
        "{welcome}"
    );
    picker
}

/// Put an account on hold as its owner does, with the impact confirmed when asked.
async fn hold(core: &Core, project: &str, account: &Account) -> Value {
    let mut picker = picker(core).await;
    let mut args = json!({"project_id":project, "account_id":account.id,
        "until":timestamp(now() + HOUR), "why":"Kept for the release"});
    let mut response = picker
        .mutation("pick.hold.set", args.clone(), Uuid::now_v7())
        .await;
    if response["error"]["code"] == "hold_last_room" {
        args["confirm_impact"] = response["error"]["details"]["confirm_impact"].clone();
        response = picker.mutation("pick.hold.set", args, Uuid::now_v7()).await;
    }
    ok(&response)["hold"].clone()
}

async fn lift(core: &Core, project: &str, hold: &Value) {
    let args = json!({"project_id":project, "account_id":hold["account_id"],
        "hold_id":hold["hold_id"]});
    let mut picker = picker(core).await;
    let response = picker
        .mutation("pick.hold.lift", args, Uuid::now_v7())
        .await;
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

fn assert_held(response: &Value, account: &Account, hold: &Value) {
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
    let (shared, account) = (store(&core), pair.first.id.clone());
    after_choice::set(&pair.project, move || {
        write_hold(&shared, &account, now() + HOUR);
    });
    let response = start(&mut owner, &pair.project, "worker").await;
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
    if after_the_choice {
        let (shared, account) = (store(&core), pair.second.id.clone());
        after_choice::set(&pair.project, move || {
            write_hold(&shared, &account, now() + HOUR);
        });
    } else {
        hold(&core, &pair.project, &pair.second).await;
    }
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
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
    pair.first.reading(&core, 100, now() + HOUR);
    let held = hold(&core, &pair.project, &pair.second).await;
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
    let response = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let role = &ok(&response)["roles"][0];
    assert_eq!(role["recovery"]["waiting"], "account_held", "{role}");
    assert_no_launch(&core);

    lift(&core, &pair.project, &first).await;
    assert_resume(&last_launch(&core), &pair.first, &source);
}
