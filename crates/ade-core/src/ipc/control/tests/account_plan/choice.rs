//! Which account a role starts on when a person presses (accounts.md 3.4): the account they chose,
//! then the one the session lives on while it has room, then the plan's pick.
use super::*;
use crate::{store::Store, wire::accounts::AccountBinding};

const HOUR: i64 = 3_600_000;

/// A role of the plan with a verified, idle first session.
struct Working {
    started: Value,
    launch: Launch,
    peer: Client,
}

impl Working {
    /// `named`: the person names the account; without it the plan picks one.
    async fn start(
        core: &Core,
        owner: &mut Client,
        project: &str,
        named: Option<&Account>,
        on: &Account,
    ) -> Self {
        let mut args = json!({"project_id":project, "role":{"key":"worker","title":"worker"},
            "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
        if let Some(account) = named {
            args["account_id"] = json!(account.id);
        }
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        assert_account(&started, on);
        let launch = last_launch(core);
        assert_home(&launch, on);
        let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
        idle(core, &mut peer, &started["terminal"], &launch).await;
        Self {
            started,
            launch,
            peer,
        }
    }

    fn terminal(&self) -> &Value {
        &self.started["terminal"]
    }

    fn args(&self, generation: u64, extra: Value) -> Value {
        let mut args = json!({"role_id":self.started["role"]["id"],
            "expect_generation":generation, "grace_ms":0, "session":"new"});
        for (name, value) in extra.as_object().unwrap() {
            args[name] = value.clone();
        }
        args
    }

    async fn relaunch(&self, owner: &mut Client, generation: u64, extra: Value) -> Value {
        let args = self.args(generation, extra);
        owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
    }

    async fn preview(&self, core: &Core, project: &str, session: &str) -> Value {
        let mut picker = directory_test_picker(core).await;
        let args = json!({"project_id":project, "role_id":self.started["role"]["id"],
            "session":session});
        ok(&picker.req("account.plan.preview", args).await).clone()
    }

    /// Nothing started and nothing stopped.
    fn assert_untouched(&self, core: &Core, generation: u64) {
        assert_no_launch(core);
        assert!(terminal_generation(core, self.terminal(), generation).is_some());
    }
}

/// The person's choice, as it stands when the role runs on another account.
pub(super) fn choose(core: &Core, role: &Value, account: &Account) {
    let store = core.service().store_handle().unwrap();
    let binding = AccountBinding {
        client: account.client,
        account_id: account.id.clone(),
        resolved_by: crate::wire::accounts::ResolvedBy::Explicit,
    };
    let chosen = Change::ChooseRoleAccount {
        role: role.as_str().unwrap(),
        binding: &binding,
    };
    store.lock().unwrap().apply(&[chosen]).unwrap();
}

fn person_choice(core: &Core, started: &Value) -> Option<String> {
    let store = core.service().store_handle().unwrap();
    let store = store.lock().unwrap();
    store
        .role_choice(started["role"]["id"].as_str().unwrap())
        .unwrap()
        .map(|(_, account)| account)
}

fn assert_refused_choice(response: &Value, account: &Account, reason: &str) {
    let details = &response["error"]["details"];
    assert_eq!(details["chosen_by"], "person", "{response}");
    assert_eq!(details["account_id"], account.id, "{response}");
    assert_eq!(details["reason"], reason, "{response}");
}

fn assert_changed(response: &Value, shown: &Account, now: &Account) {
    assert_eq!(response["error"]["code"], "conflict", "{response}");
    let details = &response["error"]["details"];
    assert_eq!(details["reason"], "account_changed", "{response}");
    assert_eq!(details["expected_account_id"], shown.id, "{response}");
    assert_eq!(details["account_id"], now.id, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_goes_by_the_plan_when_the_first_account_is_used_up() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);

    let shown = role.preview(&core, &pair.project, "new").await;
    assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
    assert_eq!(shown["next"]["transition"], "start", "{shown}");
    assert!(shown["choice"].is_null(), "{shown}");

    let shown = json!({"expect_account_id":pair.second.id});
    let response = role.relaunch(&mut owner, 1, shown).await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
    assert_eq!(person_choice(&core, &role.started), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_account_goes_before_the_plan_while_it_has_room() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    assert_eq!(person_choice(&core, &role.started), Some(second.id.clone()));

    let shown = role.preview(&core, &pair.project, "new").await;
    assert_eq!(shown["choice"]["account_id"], second.id, "{shown}");
    assert_eq!(shown["choice"]["applies"], true, "{shown}");
    assert!(shown["choice"]["reason"].is_null(), "{shown}");
    assert_eq!(shown["next"]["account_id"], pair.first.id, "{shown}");

    let response = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&response), second);
    assert_home(&last_launch(&core), second);
    assert_eq!(person_choice(&core, &role.started), Some(second.id.clone()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_account_without_room_is_refused_until_the_person_goes_back_to_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    second.reading(&core, 100, now() + HOUR);

    let shown = role.preview(&core, &pair.project, "new").await;
    assert_eq!(shown["choice"]["reason"], "vendor_limit_reached", "{shown}");
    assert!(shown["choice"]["retry_at"].is_string(), "{shown}");
    assert_eq!(shown["next"]["account_id"], pair.first.id, "{shown}");

    let refused = role.relaunch(&mut owner, 1, json!({})).await;
    assert_refused_choice(&refused, second, "vendor_limit_reached");
    role.assert_untouched(&core, 1);
    assert_eq!(person_choice(&core, &role.started), Some(second.id.clone()));

    let by_plan = json!({"by_plan":true, "expect_account_id":pair.first.id});
    let response = role.relaunch(&mut owner, 1, by_plan).await;
    assert_account(ok(&response), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
    assert_eq!(person_choice(&core, &role.started), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_working_agent_runs_on_after_every_refusal_of_its_chosen_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let second = &pair.second;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (second, None)],
        &[],
        false,
    );
    let mut role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    let terminal = role.terminal().clone();
    let prompt = json!({"hook_event_name":"UserPromptSubmit",
        "session_id":role.launch.session, "prompt":"Fix the build"});
    hook(&mut role.peer, &terminal, "UserPromptSubmit", prompt).await;
    let working = || adapter(&core, &terminal).unwrap()["binding"]["state"] == "running";
    wait("the turn", || working().then_some(())).await;
    second.reading(&core, 100, now() + HOUR);

    // The plan has room, and still nothing stops before the person takes one of the two ways out.
    for press in [
        json!({"session":"new"}),
        json!({"session":"resume"}),
        json!({"session":"new", "wait_ms":0, "handover":{"note":"skip", "confirm":false}}),
    ] {
        let refused = role.relaunch(&mut owner, 1, press).await;
        assert_refused_choice(&refused, second, "vendor_limit_reached");
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
        role.assert_untouched(&core, 1);
        assert!(working(), "the turn goes on");
    }
    let handovers: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM role_handovers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(handovers, 0);
    assert_eq!(person_choice(&core, &role.started), Some(second.id.clone()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_account_on_hold_is_refused_with_the_end_of_the_hold() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    let until = timestamp(now() + HOUR);
    let held = owner
        .mutation(
            "pick.hold.set",
            json!({"project_id":pair.project, "account_id":second.id, "until":until,
                "why":"Kept for the release"}),
            Uuid::now_v7(),
        )
        .await;
    ok(&held);

    let refused = role.relaunch(&mut owner, 1, json!({})).await;
    assert_refused_choice(&refused, second, "account_held");
    assert_eq!(refused["error"]["details"]["until"], until, "{refused}");
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_with_no_room_anywhere_leaves_the_agent_running() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    pair.second.reading(&core, 100, now() + HOUR);

    let shown = role.preview(&core, &pair.project, "new").await;
    assert!(shown["next"].is_null(), "{shown}");
    assert_eq!(shown["reason"], "vendor_limit_reached", "{shown}");

    let refused = role.relaunch(&mut owner, 1, json!({})).await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert!(refused["error"]["details"]["chosen_by"].is_null());
    role.assert_untouched(&core, 1);
}

/// A client that cannot start and a sandbox that cannot be are refused for themselves: with no
/// room in the plan the person reads the same reason as with room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_that_no_account_changes_comes_before_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let handover = json!({"note":"skip", "confirm":true});
    // The project folder is the main worktree, which has no worktree sandbox.
    let presses = [
        json!({"client":"open_code2"}),
        json!({"client":"open_code2", "handover":handover}),
        json!({"sandbox":"worktree"}),
        json!({"session":"resume", "sandbox":"worktree"}),
        json!({"sandbox":"worktree", "handover":handover}),
    ];
    let mut with_room = Vec::new();
    for press in &presses {
        with_room.push(role.relaunch(&mut owner, 1, press.clone()).await["error"].clone());
    }
    for refused in &with_room[..2] {
        assert_eq!(
            refused["details"]["reason"], "qualification_pending",
            "{refused}"
        );
    }
    pair.first.reading(&core, 100, now() + HOUR);
    pair.second.reading(&core, 100, now() + HOUR);
    for (press, before) in presses.iter().zip(&with_room) {
        let refused = role.relaunch(&mut owner, 1, press.clone()).await;
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(&refused["error"], before, "{press}");
        assert_ne!(refused["error"]["code"], "no_account", "{press}");
    }
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_changed_since_the_form_showed_it_starts_nothing() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let shown = json!({"expect_account_id":pair.first.id});
    pair.first.reading(&core, 100, now() + HOUR);

    let refused = role.relaunch(&mut owner, 1, shown.clone()).await;
    assert_changed(&refused, &pair.first, &pair.second);
    role.assert_untouched(&core, 1);

    // A first start in the project compares the same way.
    let mut args = json!({"project_id":pair.project, "role":{"key":"next","title":"next"},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    args["expect_account_id"] = shown["expect_account_id"].clone();
    let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_changed(&refused, &pair.first, &pair.second);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_session_stays_on_its_account_while_it_has_room() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    // The plan now prefers the other account, and the conversation stays where it is.
    plan(
        &core,
        &pair.project,
        &[(&pair.second, None), (&pair.first, None)],
        &[],
        false,
    );
    let shown = role.preview(&core, &pair.project, "resume").await;
    assert_eq!(shown["next"]["account_id"], pair.first.id, "{shown}");
    assert_eq!(shown["next"]["transition"], "resume", "{shown}");

    let same = json!({"session":"resume", "expect_account_id":pair.first.id});
    let response = role.relaunch(&mut owner, 1, same).await;
    assert_account(ok(&response), &pair.first);
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
    assert!(move_states(&core, role.terminal()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_cannot_go_to_the_chosen_account_stays_and_the_next_new_one_goes_there() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    // The chosen account keeps another history under this session's id, so it cannot go there.
    let other = pair
        .second
        .home
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", role.launch.session));
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(other, b"another history\n").unwrap();
    choose(&core, &role.started["role"]["id"], &pair.second);

    let shown = role.preview(&core, &pair.project, "resume").await;
    assert_eq!(shown["choice"]["account_id"], pair.second.id, "{shown}");
    assert_eq!(shown["choice"]["applies"], false, "{shown}");
    assert_eq!(shown["next"]["account_id"], pair.first.id, "{shown}");
    let same = json!({"session":"resume", "expect_account_id":pair.first.id});
    let response = role.relaunch(&mut owner, 1, same).await;
    assert_account(ok(&response), &pair.first);
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
    let kept = Some(pair.second.id.clone());
    assert_eq!(person_choice(&core, &role.started), kept);

    let shown = role.preview(&core, &pair.project, "new").await;
    assert_eq!(shown["choice"]["applies"], true, "{shown}");
    let new = json!({"expect_account_id":pair.second.id});
    let response = role.relaunch(&mut owner, 2, new).await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
    assert_eq!(person_choice(&core, &role.started), kept);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_session_goes_on_by_the_plan_when_its_account_has_no_room() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Nothing moves on its own here: the press does it.
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let args = role.args(
        1,
        json!({"session":"resume", "expect_account_id":pair.second.id}),
    );
    // The answer comes once the session is proven on the other account.
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.second, &role.launch);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, true).await;
    let response = pressed.await.unwrap();
    assert_account(ok(&response), &pair.second);
    assert_eq!(move_states(&core, role.terminal()), ["done"]);
    // The plan moved it, and the person chose nothing.
    assert_eq!(person_choice(&core, &role.started), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_after_an_interrupted_move_goes_by_the_plan() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    assert_resume(&last_launch(&core), &pair.second, &role.launch);
    let Working {
        started,
        launch,
        peer,
    } = role;
    drop(peer);
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    let role = Working {
        started,
        launch,
        peer: core.owner().await,
    };
    assert_eq!(person_choice(&core, &role.started), None);
    let response = role.relaunch(&mut owner, 2, json!({})).await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_of_the_model_alone_keeps_the_model_and_lets_the_plan_pick_the_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let response = role
        .relaunch(&mut owner, 1, json!({"model":"claude-sonnet-5-5"}))
        .await;
    assert_account(ok(&response), &pair.second);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_model(&launch, "claude-sonnet-5-5");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_without_a_plan_keeps_its_launch_order() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let second = Account::register(
        &core,
        &mut owner,
        "second",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let role = Working::start(&core, &mut owner, &project, Some(&second), &second).await;

    let refused = role.relaunch(&mut owner, 1, json!({"by_plan":true})).await;
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(refused["error"]["details"]["reason"], "no_account_plan");
    let shown = json!({"expect_account_id":first.id});
    let refused = role.relaunch(&mut owner, 1, shown).await;
    assert_changed(&refused, &first, &second);
    role.assert_untouched(&core, 1);

    // Its saved account, used up or not: the launch order looks at no limits.
    let response = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&response), &second);
    assert_home(&last_launch(&core), &second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_person_changes_their_choice_in_a_project_with_a_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let id = role.started["role"]["id"].as_str().unwrap();
    let binding = |account: &Account| AccountBinding {
        client: account.client,
        account_id: account.id.clone(),
        resolved_by: crate::wire::accounts::ResolvedBy::Explicit,
    };
    let write = |change: Change<'_>| {
        let store = core.service().store_handle().unwrap();
        let mut store: std::sync::MutexGuard<'_, Store> = store.lock().unwrap();
        store.apply(&[change]).unwrap();
        store.role_choice(id).unwrap().map(|(_, account)| account)
    };
    let (first, second) = (binding(&pair.first), binding(&pair.second));

    // Another writer names no choice, and does not replace one.
    let other = Change::PutRoleAccount {
        role: id,
        binding: &first,
    };
    assert_eq!(write(other), None);
    let chosen = Change::ChooseRoleAccount {
        role: id,
        binding: &second,
    };
    assert_eq!(write(chosen), Some(pair.second.id.clone()));
    let other = Change::PutRoleAccount {
        role: id,
        binding: &first,
    };
    assert_eq!(write(other), Some(pair.second.id.clone()));
    assert_eq!(write(Change::ClearRoleAccounts(id)), None);
}
