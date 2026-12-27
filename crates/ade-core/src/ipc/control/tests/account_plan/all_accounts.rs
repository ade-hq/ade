//! A project that works on all connected subscriptions (accounts.md 3.4).
use super::{choice::Working, role_profile::relaunch, *};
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

pub(super) fn works_on_all(core: &Core, project: &str) {
    let plan = AccountPlan {
        accounts: Some(AccountPlanAccounts::All),
        auto_move: true,
        ..AccountPlan::default()
    };
    save(core, project, plan);
}

/// `key` names the rights too.
async fn start_as(caller: &mut Client, project: &str, key: &str) -> Value {
    start_with(caller, project, key, key).await
}

/// One more worker, of any name.
async fn start_worker(caller: &mut Client, project: &str, key: &str) -> Value {
    start_with(caller, project, key, "worker").await
}

async fn start_with(caller: &mut Client, project: &str, key: &str, set: &str) -> Value {
    let args = json!({"project_id":project, "role":{"key":key,"title":key}, "client":"claude_code",
        "cwd":{"kind":"project"}, "control":{"set":set}});
    caller.mutation("agent.start", args, Uuid::now_v7()).await
}

pub(super) fn person_choice(core: &Core, started: &Value) -> Option<String> {
    let handle = core.service().store_handle().unwrap();
    let store = handle.lock().unwrap();
    let choice = store.role_choice(started["role"]["id"].as_str().unwrap());
    choice.unwrap().map(|(_, account)| account)
}

async fn stops(core: &Core, started: &Value) {
    wait("the agent outside the project's accounts to stop", || {
        terminal_generation(core, &started["terminal"], 1)
            .is_none()
            .then_some(())
    })
    .await;
}

pub(super) async fn can_charge(owner: &mut Client, account: &Account) {
    let args = json!({"account_id":account.id, "overage":"possible"});
    ok(&owner.req("account.update", args).await);
}

/// What the page shows before a person presses Start for a new agent.
pub(super) async fn shown(core: &Core, project: &str) -> Value {
    let mut window = directory_test_picker(core).await;
    let args = json!({"project_id":project, "target":"new_agent", "client":"claude_code"});
    ok(&window.req("account.plan.preview", args).await).clone()
}

/// The window of this build (`knows`), or one that was open before the update.
async fn editor(core: &Core, knows: bool) -> Client {
    let all = knows.then_some("account_plan_all");
    let features = FEATURES.iter().copied().chain(["account_plan"]).chain(all);
    let features: Vec<_> = features.collect();
    core.hello(core.owner_pid, None, &features).await.0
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
    let refused = start_as(&mut owner, &project, "pm").await;
    let error = &refused["error"];
    assert_eq!(error["code"], "account_unusable", "{refused}");
    assert_eq!(error["details"]["reason"], "vendor_limit_reached");
    assert!(
        error["details"]["confirm_full_limit"]["read_at"].is_string(),
        "{refused}"
    );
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

/// Event: a person starts one agent on a paid key by hand, and another on an agent's proposal. The
/// key is never one of all accounts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_project_on_all_accounts_a_person_keeps_an_agent_on_an_account_they_named() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = AccountClient::ClaudeCode;
    let listed = Account::register(&core, &mut owner, "listed", claude, false).await;
    let key = Account::register(&core, &mut owner, "key", claude, true).await;
    listed.reading(&core, 20, now() + 3_600_000);
    works_on_all(&core, &project);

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
    let args = json!({"project_id":project, "role":{"key":"other","title":"other"},
        "client":"claude_code", "account_id":key.id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}});
    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let approval = asked["error"]["details"]["approval_id"].clone();
    let yes = json!({"approval_id":approval, "decision":"approve"});
    ok(&owner.req("control.approval.decide", yes).await);
    pm.id += 1;
    pm.send(
        &json!({"t":"req", "id":pm.id, "op":"agent.start", "op_id":Uuid::now_v7(),
        "approval":{"approval_id":approval}, "args":args}),
    )
    .await;
    let response = pm.read().await;
    let by_agent = ok(&response).clone();
    assert_account(&by_agent, &key);
    let launch = last_launch(&core);
    let mut peer = verified_claude(&core, &by_agent["terminal"], &launch, false).await;
    report_idle(&mut peer, &by_agent["terminal"], &launch).await;

    check_gates(&core, &project);
    stops(&core, &by_agent).await;
    assert!(terminal_generation(&core, &by_person["terminal"], 1).is_some());
}

/// Event: the same in a project with a list of its own. The list is what the project may spend, so
/// it stops every agent outside it, whoever named the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_stops_an_agent_on_an_account_that_a_person_named_outside_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = AccountClient::ClaudeCode;
    let listed = Account::register(&core, &mut owner, "listed", claude, false).await;
    let other = Account::register(&core, &mut owner, "other", claude, false).await;
    for account in [&listed, &other] {
        account.reading(&core, 20, now() + 3_600_000);
    }
    plan(&core, &project, &[(&listed, None)], &[], false);
    let (by_person, launch) = core
        .launch(&mut owner, &project, &other.id, "first", "worker")
        .await;
    assert_eq!(person_choice(&core, &by_person), Some(other.id.clone()));
    let mut peer = verified_claude(&core, &by_person["terminal"], &launch, false).await;
    report_idle(&mut peer, &by_person["terminal"], &launch).await;
    let (_, process) = core
        .launch(&mut owner, &project, &listed.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let (by_agent, launch) = core
        .launch(&mut pm, &project, &other.id, "second", "worker")
        .await;
    let mut peer = verified_claude(&core, &by_agent["terminal"], &launch, false).await;
    report_idle(&mut peer, &by_agent["terminal"], &launch).await;
    check_gates(&core, &project);
    stops(&core, &by_person).await;
    stops(&core, &by_agent).await;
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
    stops(&core, &started).await;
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
    assert_eq!(listed(), std::slice::from_ref(&first.id));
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

/// Event: a person has said of their only subscription that it can charge extra. A start that names
/// no account must not spend there, whoever asks for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscription_known_to_charge_extra_starts_only_when_it_is_named() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let paid = unchecked(&core, &mut owner, "paid").await;
    works_on_all(&core, &project);
    can_charge(&mut owner, &paid).await;

    let next = shown(&core, &project).await;
    assert!(next["next"].is_null(), "{next}");
    assert_eq!(next["reason"], "metered", "{next}");
    let refused = start_as(&mut owner, &project, "worker").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let candidate = &refused["error"]["details"]["candidates"][0];
    assert_eq!(candidate["account_id"], paid.id, "{refused}");
    assert_eq!(candidate["reasons"][0], "metered", "{refused}");
    assert_no_launch(&core);

    // Named by the person it starts, and stays theirs for the next start of this agent.
    let (named, _) = core
        .launch(&mut owner, &project, &paid.id, "worker", "worker")
        .await;
    assert_eq!(person_choice(&core, &named), Some(paid.id.clone()));
    let again = relaunch(&mut owner, &named, "new", json!({})).await;
    assert_account(&again, &paid);
    assert_home(&last_launch(&core), &paid);

    // An agent that names nobody is refused too, and one that names it asks the person.
    let (_, process) = core
        .launch(&mut owner, &project, &paid.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let mut args = json!({"project_id":project, "role":{"key":"other","title":"other"},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    let refused = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    args["account_id"] = json!(paid.id);
    let asked = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_no_launch(&core);

    // One that nobody has answered for goes before the default that can charge.
    let open = unchecked(&core, &mut owner, "open").await;
    let next = shown(&core, &project).await;
    assert_eq!(next["next"]["account_id"], open.id, "{next}");
    let response = start_as(&mut owner, &project, "lead").await;
    assert_account(ok(&response), &open);
    assert_home(&last_launch(&core), &open);
}

/// Event: the person answers that the subscription can charge extra while an agent works there. The
/// answer stops nobody. The next start that names no account is refused and leaves the agent as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_about_extra_charges_leaves_the_working_agent_where_it_is() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    works_on_all(&core, &project);
    let role = Working::start(&core, &mut owner, &project, None, &only).await;
    assert_eq!(person_choice(&core, &role.started), None);
    can_charge(&mut owner, &only).await;
    check_gates(&core, &project);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    role.assert_untouched(&core, 1);

    for session in ["new", "resume"] {
        let same = json!({"session":session});
        let refused = role.relaunch(&mut owner, 1, same).await;
        assert_eq!(refused["error"]["code"], "no_account", "{refused}");
        role.assert_untouched(&core, 1);
    }

    // The form names the account, so the person can start there or check the charges.
    let args = json!({"project_id":project, "role_id":role.started["role"]["id"],
        "session":"new"});
    let mut window = directory_test_picker(&core).await;
    let shown = ok(&window.req("account.plan.preview", args).await).clone();
    assert!(shown["next"].is_null(), "{shown}");
    assert_eq!(shown["reason"], "metered", "{shown}");
    let skipped = json!([{"account_id":only.id, "reason":"metered"}]);
    assert_eq!(shown["skipped"], skipped, "{shown}");
}

/// Event: Claude Code is signed in with a key where a subscription was connected. Every use of the
/// key is paid.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscription_whose_client_is_signed_in_with_a_key_is_no_unchecked_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    works_on_all(&core, &project);
    // The check that the registration asked for ends first, or its answer would come over this.
    let checked = json!({"account_id":only.id});
    ok(&owner.req("account.check_sign_in", checked).await);
    let next = shown(&core, &project).await;
    assert_eq!(next["next"]["account_id"], only.id, "{next}");
    let by_key = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in',
        '$.method', 'api_key') WHERE id = ?1";
    assert_eq!(core.db().execute(by_key, params![only.id]).unwrap(), 1);
    let next = shown(&core, &project).await;
    assert!(next["next"].is_null(), "{next}");
    let refused = start_as(&mut owner, &project, "worker").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert_no_launch(&core);
}

/// The client names this way of signing in from here on, and the account is stored with it.
pub(super) async fn signed_in_with(
    core: &Core,
    owner: &mut Client,
    account: &Account,
    method: Option<&str>,
) {
    fs::write(account.home.join("auth-method"), method.unwrap_or("untold")).unwrap();
    // The check that the registration asked for ends first, or its answer would come over this.
    let check = json!({"account_id":account.id});
    ok(&owner.req("account.check_sign_in", check).await);
    let told = "UPDATE accounts SET sign_in = json_patch(sign_in,
        json_object('state', 'signed_in', 'method', ?2)) WHERE id = ?1";
    let store = core.service().store_handle().unwrap();
    let _held = store.lock().unwrap();
    let changed = core.db().execute(told, params![account.id, method]);
    assert_eq!(changed.unwrap(), 1);
}

/// Event: the only subscription is signed in with a token of `claude setup-token`, and nobody has said
/// whether it can charge extra. A start that names nobody must not spend there, whoever asks for it,
/// and the person who pressed is told which account to choose.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_that_nobody_answered_for_starts_only_by_its_name() {
    let mut came = Vec::new();
    for read in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let only = connected(&core, &mut owner, "only").await;
        if read {
            only.reading(&core, 20, now() + 3_600_000);
        }
        works_on_all(&core, &project);
        signed_in_with(&core, &mut owner, &only, Some("oauth_token")).await;

        let next = shown(&core, &project).await;
        println!("a reading {read}, the form: {next}");
        let named = next["next"]["account_id"].as_str().is_some();
        came.push((read, "the form", named, next["reason"].clone()));
        let pressed = start_as(&mut owner, &project, "worker").await;
        println!("a reading {read}, a person: {pressed}");
        let error = &pressed["error"];
        came.push((
            read,
            "a person",
            pressed["ok"] == true,
            error["code"].clone(),
        ));
        if pressed["ok"] == true {
            last_launch(&core);
        } else {
            assert_eq!(error["details"]["by_hand"], only.id, "{pressed}");
        }

        // Named by the person it starts, and stays theirs.
        let (pm, process) = core
            .launch(&mut owner, &project, &only.id, "pm", "pm")
            .await;
        assert_account(&pm, &only);
        assert_home(&process, &only);
        assert_eq!(person_choice(&core, &pm), Some(only.id.clone()));

        // The agent there asks nobody for a consent that would open the account to all.
        let (mut pm, _) = core.capability(&process).await;
        let asked = start_worker(&mut pm, &project, "other").await;
        println!("a reading {read}, an agent: {asked}");
        came.push((
            read,
            "an agent",
            asked["ok"] == true,
            asked["error"]["code"].clone(),
        ));
        assert_no_launch(&core);

        // One beside it takes the start: by a plan, or before its first check.
        let open = unchecked(&core, &mut owner, "open").await;
        for (key, method) in [("by-a-plan", Some("claude.ai")), ("not-checked", None)] {
            signed_in_with(&core, &mut owner, &open, method).await;
            let response = start_worker(&mut owner, &project, key).await;
            assert_account(ok(&response), &open);
            assert_home(&last_launch(&core), &open);
        }
    }
    // Every row is told, so that none hides another.
    let expected = |read| {
        [
            (read, "the form", false, json!("metered")),
            (read, "a person", false, json!("no_account")),
            (read, "an agent", false, json!("no_account")),
        ]
    };
    assert_eq!(
        came,
        [expected(false), expected(true)].concat(),
        "a reading, who asks, whether the token is taken, the reason"
    );
}

/// Event: a person and an agent start another agent without naming an account, and the only one with
/// room is left to a name. Each reads in the refusal who can start there, and only what is so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_start_says_who_can_start_on_the_account_that_waits_for_its_name() {
    let mut came = Vec::new();
    for (overage, method) in [("possible", "claude.ai"), ("none", "oauth_token")] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let left = unchecked(&core, &mut owner, "left").await;
        signed_in_with(&core, &mut owner, &left, Some(method)).await;
        let answer = json!({"account_id":left.id, "overage":overage});
        ok(&owner.req("account.update", answer).await);
        if method == "oauth_token" {
            payer_files::Names::Token.written(&core, &left);
        }
        // The agent that asks works on another one, which starts nobody without its name either.
        let seat = unchecked(&core, &mut owner, "seat").await;
        can_charge(&mut owner, &seat).await;
        works_on_all(&core, &project);
        let (_, process) = core
            .launch(&mut owner, &project, &seat.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;

        for (asker, caller) in [("a person", &mut owner), ("an agent", &mut pm)] {
            let refused = start_worker(caller, &project, "worker").await;
            let error = &refused["error"];
            assert_eq!(error["code"], "no_account", "{asker}: {refused}");
            let named = error["details"]["by_hand"] == left.id;
            let message = error["message"].as_str().unwrap();
            let said = message.split_once(". ").map_or("", |(_, way)| way);
            came.push((overage, asker, named, said.to_owned()));
        }
        // What the agent's own start on it comes to.
        let args = json!({"project_id":project, "role":{"key":"other","title":"other"},
            "client":"claude_code", "account_id":left.id, "cwd":{"kind":"project"},
            "control":{"set":"worker"}});
        let named = pm.mutation("agent.start", args, Uuid::now_v7()).await;
        if overage == "possible" {
            assert_eq!(named["error"]["code"], "approval_required", "{named}");
            assert_no_launch(&core);
        } else {
            assert_account(ok(&named), &left);
            assert_home(&last_launch(&core), &left);
        }
    }
    let person = "\"left\" starts only when you choose it yourself.";
    let agent = "A person can start an agent on \"left\".";
    let asks = format!("{agent} If you name this account yourself, adehq asks the person first.");
    let expected = [
        ("possible", "a person", true, person.to_owned()),
        ("possible", "an agent", true, asks),
        ("none", "a person", true, person.to_owned()),
        ("none", "an agent", true, agent.to_owned()),
    ];
    assert_eq!(
        came, expected,
        "who asks, the account in the details, the text"
    );
}

/// Event: the person has said that their token charges nothing extra, and has connected an ordinary
/// subscription since, of which nobody has said anything. The token cannot take a start without its
/// name, so it keeps nobody from the other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_account_starts_beside_a_token_without_extra_charges() {
    let mut came = Vec::new();
    let mut expected = Vec::new();
    // The accounts stand in the plan as they were connected, so each of the two is once the first.
    for token_first in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let first = unchecked(&core, &mut owner, "first").await;
        let second = unchecked(&core, &mut owner, "second").await;
        let (token, open) = if token_first {
            (first, second)
        } else {
            (second, first)
        };
        signed_in_with(&core, &mut owner, &token, Some("oauth_token")).await;
        let free = json!({"account_id":token.id, "overage":"none"});
        ok(&owner.req("account.update", free).await);
        // The agent that asks works on a third one, which starts nobody without its name.
        let third = unchecked(&core, &mut owner, "third").await;
        can_charge(&mut owner, &third).await;
        works_on_all(&core, &project);
        let (_, process) = core
            .launch(&mut owner, &project, &third.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;

        let next = shown(&core, &project).await;
        println!("the token first {token_first}, the form: {next}");
        let named = next["next"]["account_id"].clone();
        came.push((token_first, "the form", named));
        let pressed = start_worker(&mut owner, &project, "worker").await;
        println!("the token first {token_first}, a person: {pressed}");
        if pressed["ok"] == true {
            assert_account(ok(&pressed), &open);
            assert_home(&last_launch(&core), &open);
            came.push((token_first, "a person", json!(open.id)));
        } else {
            came.push((token_first, "a person", pressed["error"]["code"].clone()));
        }
        let asked = start_worker(&mut pm, &project, "other").await;
        println!("the token first {token_first}, an agent: {asked}");
        let code = asked["error"]["code"].clone();
        came.push((token_first, "an agent", code));
        assert_no_launch(&core);
        expected.extend([
            (token_first, "the form", json!(open.id)),
            (token_first, "a person", json!(open.id)),
            (token_first, "an agent", json!("approval_required")),
        ]);
    }
    assert_eq!(came, expected, "who asks, the open account or the refusal");
}

/// Event: a person works on a subscription that adehq chose, and signs in there with a token. Their
/// session goes on, and a new one waits for the account's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_goes_on_where_a_token_came_after_its_start() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    works_on_all(&core, &project);
    let role = Working::start(&core, &mut owner, &project, None, &only).await;
    assert_eq!(person_choice(&core, &role.started), None);
    signed_in_with(&core, &mut owner, &only, Some("oauth_token")).await;

    let refused = role.relaunch(&mut owner, 1, json!({"session":"new"})).await;
    let error = &refused["error"];
    assert_eq!(error["code"], "no_account", "a new session: {refused}");
    assert_eq!(error["details"]["by_hand"], only.id, "{refused}");
    role.assert_untouched(&core, 1);

    let same = role
        .relaunch(&mut owner, 1, json!({"session":"resume"}))
        .await;
    assert_eq!(same["ok"], true, "the same session: {same}");
    assert_account(ok(&same), &only);
    let launch = last_launch(&core);
    assert_home(&launch, &only);
    assert_eq!(launch.session, role.launch.session);
}

/// Event: an agent works on the only unchecked subscription until its limit. The page must not
/// offer a start that the core refuses, and says when it can go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_unchecked_subscription_is_shown_with_its_reset() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    works_on_all(&core, &project);
    let next = shown(&core, &project).await;
    assert_eq!(next["next"]["account_id"], only.id, "{next}");
    assert!(next["reason"].is_null() && next["retry_at"].is_null());

    let reset = now() + 3_600_000;
    only.reading(&core, 100, reset);
    let next = shown(&core, &project).await;
    assert!(next["next"].is_null(), "{next}");
    assert_eq!(next["reason"], "vendor_limit_reached", "{next}");
    assert_eq!(next["retry_at"], timestamp(reset), "{next}");
    let refused = start_as(&mut owner, &project, "worker").await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], next["reason"], "{refused}");
    assert_eq!(details["resets_at"], next["retry_at"], "{refused}");
    assert_no_launch(&core);
}

/// Event: the project's list lets it use a tenth of the subscription, and that tenth is used up. The
/// person chooses all accounts in the form. What the form shows before the save is what the start
/// does after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_of_all_accounts_is_not_judged_by_the_saved_list() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    works_on_all(&core, &project);
    let started = ok(&start_as(&mut owner, &project, "worker").await).clone();
    last_launch(&core);
    owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    stops(&core, &started).await;

    // The vendor has room: a fifth is used.
    plan(&core, &project, &[(&only, Some(10))], &[], false);
    let refused = start_as(&mut owner, &project, "lead").await;
    let details = &refused["error"]["details"];
    assert_eq!(details["candidates"][0]["account_id"], only.id, "{refused}");
    let reasons = &details["candidates"][0]["reasons"];
    assert!(
        reasons
            .as_array()
            .unwrap()
            .contains(&json!("share_reached"))
    );

    let mut window = editor(&core, true).await;
    let all = json!({"accounts":"all", "auto_move":true, "allowed":[], "overflow":[]});
    let args = json!({"project_id":project, "role_id":started["role"]["id"], "plan":all});
    let shown = window.req("account.plan.preview", args.clone()).await;
    assert_eq!(ok(&shown)["next"]["account_id"], only.id, "{shown}");

    // The account's own ceiling stands under every plan.
    let ceiling = |percent: Value| json!({"account_id":only.id, "limit_ceiling_percent":percent});
    ok(&owner.req("account.update", ceiling(json!(10))).await);
    let shown = window.req("account.plan.preview", args).await;
    assert!(ok(&shown)["next"].is_null(), "{shown}");
    ok(&owner.req("account.update", ceiling(Value::Null)).await);

    let saved = window
        .req("account.plan.get", json!({"project_id":project}))
        .await;
    let args = json!({"project_id":project, "revision":ok(&saved)["revision"], "plan":all});
    ok(&window.req("account.plan.set", args).await);
    let response = start_as(&mut owner, &project, "lead").await;
    assert_account(ok(&response), &only);
    assert_home(&last_launch(&core), &only);
}

/// Event: a window or a phone page that was open before the update changes the switch of a project
/// on all accounts. It shows the accounts of now as a list and does not know the rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_window_does_not_turn_all_accounts_into_a_list() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    let list = json!([{"account_id":only.id, "client":"claude_code", "spend_cap":null,
        "limit_share_percent":null, "five_hour_share_percent":null}]);
    let mut older = editor(&core, false).await;
    let mut current = editor(&core, true).await;
    for place in [json!({}), json!({"project_id":project})] {
        let asked = |revision: &Value, plan: Value| {
            let mut args = place.clone();
            args["revision"] = revision.clone();
            args["plan"] = plan;
            args
        };
        let first = current.req("account.plan.get", place.clone()).await;
        let all = json!({"accounts":"all", "auto_move":true, "allowed":[], "overflow":[]});
        let args = asked(&ok(&first)["revision"], all);
        ok(&current.req("account.plan.set", args).await);

        let before = older.req("account.plan.get", place.clone()).await;
        let listed = json!({"auto_move":false, "allowed":list, "overflow":[]});
        let args = asked(&ok(&before)["revision"], listed);
        let refused = older.req("account.plan.set", args.clone()).await;
        let error = &refused["error"];
        assert_eq!(error["code"], "invalid_argument", "{refused}");
        assert_eq!(error["details"]["reason"], "account_plan_all", "{refused}");
        let after = older.req("account.plan.get", place.clone()).await;
        assert_eq!(ok(&after), ok(&before));

        // A window that knows the rule makes a list of it, and that list the older one may edit.
        let saved = current.req("account.plan.set", args).await;
        assert!(ok(&saved)["plan"]["accounts"].is_null(), "{saved}");
        let switched = json!({"auto_move":true, "allowed":list, "overflow":[]});
        let args = asked(&ok(&saved)["revision"], switched);
        let saved = older.req("account.plan.set", args).await;
        assert_eq!(ok(&saved)["plan"]["auto_move"], true, "{saved}");
    }
}

/// ADE-945 refuses a plan without accounts, and all accounts are written with both lists empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_accounts_are_saved_where_an_empty_list_is_refused() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let only = unchecked(&core, &mut owner, "only").await;
    let mut window = editor(&core, true).await;
    for place in [json!({}), json!({"project_id": project})] {
        let before = window.req("account.plan.get", place.clone()).await;
        let mut args = place.clone();
        args["revision"] = ok(&before)["revision"].clone();
        args["plan"] = json!({"auto_move": true, "allowed": [], "overflow": []});
        let refused = window.req("account.plan.set", args.clone()).await;
        let reason = &refused["error"]["details"]["reason"];
        assert_eq!(reason, "account_plan_empty", "{refused}");

        args["plan"]["accounts"] = json!("all");
        let saved = window.req("account.plan.set", args).await;
        let plan = &ok(&saved)["plan"];
        assert_eq!(plan["accounts"], "all", "{saved}");
        // The template names no accounts, a project shows the ones of now.
        let listed = if place["project_id"].is_null() {
            Value::Null
        } else {
            json!(only.id)
        };
        assert_eq!(plan["allowed"][0]["account_id"], listed, "{saved}");
    }
}
