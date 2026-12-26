//! A project that works on all connected subscriptions (accounts.md 3.4).
use super::{role_profile::relaunch, *};
use crate::store::{
    Change,
    account_plan::{AccountPlanAccounts, AccountPlanMode},
};

/// An account as a person connects it: nobody has said yet whether it can charge extra.
/// Nobody has read its limits yet either.
async fn connected(core: &Core, owner: &mut Client, name: &str) -> Account {
    let path = core.root.path().join(name);
    fs::create_dir_all(&path).unwrap();
    let args = json!({"client":"claude_code", "kind":"subscription", "path":path, "label":name});
    let response = owner
        .mutation("account.register", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&response)["account"]["overage"], "unknown");
    Account::from_response(&response, AccountClient::ClaudeCode)
}

/// The same with a known limit that has room.
pub(super) async fn unchecked(core: &Core, owner: &mut Client, name: &str) -> Account {
    let account = connected(core, owner, name).await;
    account.reading(core, 20, now() + 3_600_000);
    account
}

fn save(core: &Core, project: &str, plan: AccountPlan) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut db = handle.lock().unwrap();
    let revision = db.project_account_plan(project).unwrap().revision;
    db.replace_account_plan(project, revision, plan).unwrap();
}

fn works_on_all(core: &Core, project: &str) {
    let plan = AccountPlan {
        accounts: Some(AccountPlanAccounts::All),
        auto_move: true,
        ..AccountPlan::default()
    };
    save(core, project, plan);
}

async fn start_as(caller: &mut Client, project: &str, key: &str) -> Value {
    let args = json!({"project_id":project, "role":{"key":key,"title":key}, "client":"claude_code",
        "cwd":{"kind":"project"}, "control":{"set":key}});
    caller.mutation("agent.start", args, Uuid::now_v7()).await
}

fn person_choice(core: &Core, started: &Value) -> Option<String> {
    let handle = core.service().store_handle().unwrap();
    let store = handle.lock().unwrap();
    let choice = store.role_choice(started["role"]["id"].as_str().unwrap());
    choice.unwrap().map(|(_, account)| account)
}

/// Event: a new person connects one subscription and presses Start. Nobody has asked them about
/// extra charges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_agent_starts_by_hand_on_the_only_unchecked_subscription() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = connected(&core, &mut owner, "only").await;
    works_on_all(&core, &project);

    let response = start_as(&mut owner, &project, "worker").await;
    let started = ok(&response).clone();
    assert_account(&started, &only);
    assert_home(&last_launch(&core), &only);

    let again = relaunch(&mut owner, &started, "new", json!({})).await;
    assert_account(&again, &only);
    assert_home(&last_launch(&core), &only);

    // A limit known as used up still refuses.
    only.reading(&core, 100, now() + 3_600_000);
    let refused = start_as(&mut owner, &project, "second").await;
    let error = &refused["error"];
    assert_eq!(error["code"], "account_unusable", "{refused}");
    assert_eq!(error["details"]["reason"], "vendor_limit_reached");
}

/// The PM's start asks the person about extra charges, as in a project that chose no accounts, and
/// goes on after the consent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_starts_a_worker_on_the_only_unchecked_subscription_as_before() {
    for all in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let only = connected(&core, &mut owner, "only").await;
        if all {
            works_on_all(&core, &project);
        }
        let (_, process) = core
            .launch(&mut owner, &project, &only.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;

        let asked = start_as(&mut pm, &project, "worker").await;
        let error = &asked["error"];
        assert_eq!(error["code"], "approval_required", "all: {all}, {asked}");
        assert_eq!(error["details"]["reasons"], json!(["overage_account"]));
        assert_no_launch(&core);

        let consent = json!({"project_id":project, "account_id":only.id, "allowed":true});
        ok(&owner.req("control.overage.set", consent).await);
        let response = start_as(&mut pm, &project, "worker").await;
        assert_account(ok(&response), &only);
        assert_home(&last_launch(&core), &only);
    }
}

/// Event: a person has answered about extra charges for Codex alone, and presses Start for the PM,
/// whose models are all Claude Code's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checked_account_that_cannot_serve_the_role_does_not_refuse_its_start() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = unchecked(&core, &mut owner, "claude").await;
    let checked = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    checked.catalogue(&["gpt-6.2-sol"]);
    checked.reading(&core, 20, now() + 3_600_000);
    works_on_all(&core, &project);

    let response = start_as(&mut owner, &project, "pm").await;
    assert_account(ok(&response), &claude);
    assert_home(&last_launch(&core), &claude);

    // Work that the checked account can do goes there and brings no extra charges.
    let response = start_as(&mut owner, &project, "worker").await;
    assert_account(ok(&response), &checked);
    codex.recv_timeout(BOUND).expect("Codex started");
    assert_no_launch(&core);
}

/// Event: a person starts one agent on a paid key by hand. The key is never one of all accounts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_account_that_the_person_named_keeps_its_agent_outside_the_list() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = AccountClient::ClaudeCode;
    let listed = Account::register(&core, &mut owner, "listed", claude, false).await;
    let other = Account::register(&core, &mut owner, "other", claude, false).await;
    let key = Account::register(&core, &mut owner, "key", claude, true).await;
    for account in [&listed, &other] {
        account.reading(&core, 20, now() + 3_600_000);
    }
    plan(&core, &project, &[(&listed, None)], &[], false);

    let (by_person, launch) = core
        .launch(&mut owner, &project, &key.id, "paid", "worker")
        .await;
    // The end of a turn is where an agent outside the list stops, before anything reads it idle.
    let mut peer = verified_claude(&core, &by_person["terminal"], &launch, false).await;
    report_idle(&mut peer, &by_person["terminal"], &launch).await;
    let (_, process) = core
        .launch(&mut owner, &project, &listed.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let (by_agent, launch) = core
        .launch(&mut pm, &project, &other.id, "other", "worker")
        .await;
    let mut peer = verified_claude(&core, &by_agent["terminal"], &launch, false).await;
    report_idle(&mut peer, &by_agent["terminal"], &launch).await;

    check_gates(&core, &project);
    wait("the agent on an account that an agent named", || {
        terminal_generation(&core, &by_agent["terminal"], 1)
            .is_none()
            .then_some(())
    })
    .await;
    assert!(terminal_generation(&core, &by_person["terminal"], 1).is_some());

    // The same with all subscriptions: the key is still no part of them.
    works_on_all(&core, &project);
    check_gates(&core, &project);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(terminal_generation(&core, &by_person["terminal"], 1).is_some());
}

/// Event: the person unticks the account that they once named for an agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_the_person_takes_away_stops_the_agent_they_put_there() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    works_on_all(&core, &pair.project);
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.second.id,
            "worker",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    idle(&core, &mut peer, &started["terminal"], &launch).await;
    assert_eq!(person_choice(&core, &started), Some(pair.second.id.clone()));

    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    assert_eq!(person_choice(&core, &started), None);
    check_gates(&core, &pair.project);
    wait("the agent on the account that was taken away", || {
        terminal_generation(&core, &started["terminal"], 1)
            .is_none()
            .then_some(())
    })
    .await;
}

/// All means the subscriptions of now: the default first, no key, and one connected later too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_accounts_are_the_subscriptions_connected_now() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = unchecked(&core, &mut owner, "first").await;
    let claude = AccountClient::ClaudeCode;
    Account::register(&core, &mut owner, "key", claude, true).await;
    works_on_all(&core, &project);
    let listed = || {
        let handle = core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        let plan = store.project_account_plan(&project).unwrap().plan;
        assert_eq!(plan.accounts, Some(AccountPlanAccounts::All));
        let ids = |rows: Vec<AccountProjectEntry>| -> Vec<String> {
            rows.into_iter().map(|row| row.account_id).collect()
        };
        let read = ids(plan.allowed.into_iter().map(|row| row.account).collect());
        // The older readers of the list see the same accounts.
        assert_eq!(ids(store.project_accounts(&project).unwrap().allowed), read);
        read
    };
    assert_eq!(listed(), [first.id.clone()]);
    let later = unchecked(&core, &mut owner, "later").await;
    assert_eq!(listed(), [first.id.clone(), later.id.clone()]);

    let default = json!({"account_id":later.id});
    ok(&owner.req("account.set_default", default).await);
    assert_eq!(listed(), [later.id, first.id]);
}

/// Event: a person with paid keys alone makes a project. All accounts would hold none for it, and
/// its first agent would be refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_project_works_on_all_accounts_once_a_subscription_is_connected() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let created = |key: &str| {
        let project = core.project(key);
        let handle = core.service().store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        store
            .apply(&[Change::SnapshotAccountPlan(&project)])
            .unwrap();
        store.project_account_plan(&project).unwrap()
    };
    Account::register(&core, &mut owner, "key", AccountClient::ClaudeCode, true).await;
    let paid = created("paid");
    assert_eq!(paid.mode, AccountPlanMode::Legacy);
    let only = unchecked(&core, &mut owner, "only").await;
    let saved = created("team");
    assert_eq!(saved.plan.accounts, Some(AccountPlanAccounts::All));
    assert!(saved.plan.auto_move);
    assert_eq!(saved.plan.allowed[0].account.account_id, only.id);
}

/// Event: the last subscription is removed from a project that works on all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_subscription_left_a_start_is_refused_as_with_an_empty_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (empty, all) = (core.project("empty"), core.project("all"));
    Account::register(&core, &mut owner, "key", AccountClient::ClaudeCode, true).await;
    plan(&core, &empty, &[], &[], true);
    works_on_all(&core, &all);
    let expected = start_as(&mut owner, &empty, "worker").await["error"].clone();
    let refused = start_as(&mut owner, &all, "worker").await["error"].clone();
    assert_eq!(expected["code"], "no_account", "{expected}");
    assert_eq!(refused["code"], expected["code"], "{refused}");
    assert_eq!(refused["details"]["reason"], expected["details"]["reason"]);
    assert_no_launch(&core);

    let first = unchecked(&core, &mut owner, "first").await;
    let started = start_as(&mut owner, &all, "worker").await;
    assert_account(ok(&started), &first);
    assert_home(&last_launch(&core), &first);
}
