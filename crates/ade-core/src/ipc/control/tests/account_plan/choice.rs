//! Which account a role starts on when a person presses (accounts.md 3.4): the account they chose,
//! then the one the session lives on while it has room, then the plan's pick.
use super::*;
use crate::{store::Store, wire::accounts::AccountBinding};

const HOUR: i64 = 3_600_000;

/// A role of the plan with a verified, idle first session.
pub(super) struct Working {
    pub(super) started: Value,
    pub(super) launch: Launch,
    pub(super) peer: Client,
}

impl Working {
    /// `named`: the person names the account; without it the plan picks one.
    pub(super) async fn start(
        core: &Core,
        owner: &mut Client,
        project: &str,
        named: Option<&Account>,
        on: &Account,
    ) -> Self {
        // The idle report below starts a gate check on a thread of its own. A late one would meet
        // the reading that the case writes next, and stop the role before the press.
        core.service().pty.test_queue_turn_gates();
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

    pub(super) fn terminal(&self) -> &Value {
        &self.started["terminal"]
    }

    pub(super) fn args(&self, generation: u64, extra: Value) -> Value {
        let mut args = json!({"role_id":self.started["role"]["id"],
            "expect_generation":generation, "grace_ms":0, "session":"new"});
        for (name, value) in extra.as_object().unwrap() {
            args[name] = value.clone();
        }
        args
    }

    pub(super) async fn relaunch(
        &self,
        owner: &mut Client,
        generation: u64,
        extra: Value,
    ) -> Value {
        let args = self.args(generation, extra);
        owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
    }

    pub(super) async fn preview(&self, core: &Core, project: &str, session: &str) -> Value {
        let mut picker = directory_test_picker(core).await;
        let args = json!({"project_id":project, "role_id":self.started["role"]["id"],
            "session":session});
        ok(&picker.req("account.plan.preview", args).await).clone()
    }

    /// Nothing started and nothing stopped.
    pub(super) fn assert_untouched(&self, core: &Core, generation: u64) {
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
    assert!(
        refused["error"]["details"]["confirm_full_limit"]["read_at"].is_string(),
        "{refused}"
    );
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
        let offers_confirmation = press.get("handover").is_none();
        let refused = role.relaunch(&mut owner, 1, press).await;
        assert_refused_choice(&refused, second, "vendor_limit_reached");
        if offers_confirmation {
            assert!(
                refused["error"]["details"]["confirm_full_limit"]["read_at"].is_string(),
                "{refused}"
            );
        } else {
            assert!(
                refused["error"]["details"]["confirm_full_limit"].is_null(),
                "{refused}"
            );
        }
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
    let mut presses = vec![
        json!({"sandbox":"worktree"}),
        json!({"session":"resume", "sandbox":"worktree"}),
        json!({"sandbox":"worktree", "handover":handover}),
    ];
    // Where OpenCode starts, no client is refused for itself.
    let sandboxes = presses.len();
    if !AccountClient::OpenCode2.definition().launch_available {
        presses.push(json!({"client":"open_code2"}));
        presses.push(json!({"client":"open_code2", "handover":handover}));
    }
    let mut with_room = Vec::new();
    for press in &presses {
        with_room.push(role.relaunch(&mut owner, 1, press.clone()).await["error"].clone());
    }
    for refused in &with_room[sandboxes..] {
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
    let org = Uuid::now_v7();
    claude_copy_organizations(&role.launch, &pair.second, org, org);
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

/// A reading above the move bound that has not reached the vendor's limit, as the reader stores it.
pub(super) fn nearly_used(core: &Core, account: &Account, percent: u8, reset: i64) {
    account.reading(core, percent, reset);
    let changed = core
        .db()
        .execute(
            "UPDATE account_readings SET reading=json_set(reading, '$.verdict', 'full')
             WHERE account_id=?1",
            [&account.id],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// Event: a person presses to go on in the same session while its account is at 99%.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_session_leaves_its_account_at_the_start_bound() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let org = Uuid::now_v7();
    claude_copy_organizations(&role.launch, &pair.second, org, org);
    // Between the two bounds the session stays, though the other account has more room.
    nearly_used(&core, &pair.first, 94, now() + HOUR);
    let shown = role.preview(&core, &pair.project, "resume").await;
    assert_eq!(shown["next"]["account_id"], pair.first.id, "{shown}");

    nearly_used(&core, &pair.first, 99, now() + HOUR);
    let shown = role.preview(&core, &pair.project, "resume").await;
    assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
    let args = role.args(
        1,
        json!({"session":"resume", "expect_account_id":pair.second.id}),
    );
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.second, &role.launch);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, true).await;
    assert_account(ok(&pressed.await.unwrap()), &pair.second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_session_with_no_room_anywhere_is_told_why_and_until_when() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let (soon, later) = (now() + HOUR, now() + 2 * HOUR);
    nearly_used(&core, &pair.second, 99, later);
    let same = || json!({"session":"resume"});

    nearly_used(&core, &pair.first, 99, soon);
    let shown = role.preview(&core, &pair.project, "resume").await;
    assert!(shown["next"].is_null(), "{shown}");
    assert_eq!(shown["reason"], "no_room", "{shown}");
    assert_eq!(shown["retry_at"], timestamp(soon), "{shown}");
    let refused = role.relaunch(&mut owner, 1, same()).await;
    let said = no_account(&refused, &[&pair.first, &pair.second]);
    assert_eq!(said, [json!(["no_room"]), json!(["no_room"])], "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["retry_at"], timestamp(soon), "{refused}");
    role.assert_untouched(&core, 1);

    // The vendor's own limit is named the same way.
    pair.first.reading(&core, 100, soon);
    let refused = role.relaunch(&mut owner, 1, same()).await;
    let said = no_account(&refused, &[&pair.first]);
    assert_eq!(said, [json!(["vendor_limit_reached"])], "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["retry_at"], timestamp(soon), "{refused}");
    assert!(
        details["confirm_full_limit"]["read_at"].is_string(),
        "{refused}"
    );
    role.assert_untouched(&core, 1);
}

/// Event: the session's account is at 99% and the only other one may cost money, so it never
/// takes the session. Then the person is told when their own account is free again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_never_takes_the_session_hides_no_time() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let soon = now() + HOUR;
    nearly_used(&core, &pair.first, 99, soon);
    let overage = |overage: &str| json!({"account_id":pair.second.id, "overage":overage});
    ok(&owner.req("account.update", overage("possible")).await);
    let same = || json!({"session":"resume"});
    let refused = role.relaunch(&mut owner, 1, same()).await;
    let said = no_account(&refused, &[&pair.first, &pair.second]);
    assert_eq!(said[0], json!(["no_room"]), "{refused}");
    let never = said[1].as_array().unwrap();
    assert!(never.contains(&json!("metered")), "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["retry_at"], timestamp(soon), "{refused}");

    // One that is full until nobody knows when could be free sooner.
    ok(&owner.req("account.update", overage("none")).await);
    nearly_used(&core, &pair.second, 99, soon);
    core.db()
        .execute(
            "UPDATE account_readings SET reading=json_set(reading, '$.windows[0].resets_at', null)
             WHERE account_id=?1",
            [&pair.second.id],
        )
        .unwrap();
    let refused = role.relaunch(&mut owner, 1, same()).await;
    let said = no_account(&refused, &[&pair.first, &pair.second]);
    assert_eq!(said, [json!(["no_room"]), json!(["no_room"])], "{refused}");
    let details = &refused["error"]["details"];
    assert!(details["retry_at"].is_null(), "{refused}");
    role.assert_untouched(&core, 1);
}

/// The person's own choice is not replaced because of the bound: only the vendor's limit, a hold
/// or a share refuses it, and with that reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_account_keeps_the_same_session_at_99_percent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    nearly_used(&core, second, 99, now() + HOUR);
    let same = json!({"session":"resume", "expect_account_id":second.id});
    let response = role.relaunch(&mut owner, 1, same).await;
    assert_account(ok(&response), second);
    assert_resume(&last_launch(&core), second, &role.launch);
    assert_eq!(person_choice(&core, &role.started), Some(second.id.clone()));
}

/// Event: the first account is used up, and the settings of the only other one forbid the full
/// access that the same press asks for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_that_forbid_full_access_are_the_reason_and_not_a_lack_of_room() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let forbid = r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#;
    fs::write(pair.second.home.join("settings.json"), forbid).unwrap();

    let press = json!({"session":"resume", "profile":{"permission":"full"}});
    let refused = role.relaunch(&mut owner, 1, press).await;
    assert_eq!(refused["error"]["code"], "unsupported", "{refused}");
    assert_eq!(
        refused["error"]["details"]["what"], "permission_profile_blocked",
        "{refused}"
    );
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_after_a_finished_move_goes_by_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let moved = last_launch(&core);
    assert_resume(&moved, &pair.second, &role.launch);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let mut peer = verified_claude(&core, &current, &moved, true).await;
    wait("the move to settle", || {
        (move_states(&core, role.terminal()) == ["done"]).then_some(())
    })
    .await;
    idle(&core, &mut peer, &current, &moved).await;
    assert_eq!(person_choice(&core, &role.started), None);

    let shown = role.preview(&core, &pair.project, "new").await;
    assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
    assert!(shown["choice"].is_null(), "{shown}");
    let new = json!({"expect_account_id":pair.second.id});
    let response = role.relaunch(&mut owner, 2, new).await;
    assert_account(ok(&response), &pair.second);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_ne!(launch.session, moved.session);
    assert_eq!(person_choice(&core, &role.started), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_after_an_interrupted_move_goes_by_the_plan() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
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
async fn a_handover_of_the_model_alone_starts_that_model_on_the_plans_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Nothing moves on its own here: the press does it.
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    assert_model(&role.launch, "claude-sonnet-5-5");
    pair.first.reading(&core, 100, now() + HOUR);
    let args = role.args(
        1,
        json!({"model":"claude-opus-5-5", "expect_account_id":pair.second.id,
            "handover":{"note":"skip", "confirm":false}}),
    );
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_model(&launch, "claude-opus-5-5");
    assert_ne!(launch.session, role.launch.session);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, false).await;
    assert_account(ok(&pressed.await.unwrap()), &pair.second);
    let finished = wait("the handover", || finished_handover(&core, &role.started)).await;
    assert_eq!(finished.0, "fresh_session");
    assert_eq!(person_choice(&core, &role.started), None);
}

/// Event: the person replaces an agent, picks an effort and leaves the model on its default.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_of_the_effort_alone_starts_the_plans_model_with_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Nothing moves on its own here: the press does it.
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    // The table has no such effort for the model it gives, so the effort is the person's.
    let wanted = ["claude-sonnet-5-5", "low"];
    super::keep_model::assert_unlisted(&core, &pair.project, wanted);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let args = role.args(
        1,
        json!({"client":"claude_code", "model":null, "effort":wanted[1],
            "expect_account_id":pair.second.id,
            "handover":{"note":"skip", "confirm":false}}),
    );
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, false).await;
    assert_account(ok(&pressed.await.unwrap()), &pair.second);
    super::keep_model::assert_on(&core, &role.started, &launch, wanted).await;
}

/// What a start or a relaunch says when the plan gives no account: the code, and the reasons of
/// each account.
fn no_account(response: &Value, accounts: &[&Account]) -> Vec<Value> {
    let error = &response["error"];
    assert_eq!(error["code"], "no_account", "{response}");
    let candidates = error["details"]["candidates"].as_array().unwrap();
    accounts
        .iter()
        .map(|account| {
            let reasons = candidates
                .iter()
                .find(|candidate| candidate["account_id"] == account.id)
                .map(|candidate| candidate["reasons"].clone());
            reasons.unwrap_or_else(|| panic!("the account is weighed: {response}"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_usage_gives_a_relaunch_the_answer_of_a_first_start() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, second) = (&pair.first, &pair.second);
    let accounts = [(first, None), (second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, first).await;
    first.reading(&core, 100, now() + HOUR);

    // The second account can go on past its limit for money: the plan starts nothing there.
    let paid = json!({"account_id":second.id, "overage":"possible"});
    ok(&owner.req("account.update", paid).await);
    let started = start(&mut owner, &pair.project, "paid").await;
    let relaunched = role.relaunch(&mut owner, 1, json!({})).await;
    let said = no_account(&started, &[first, second]);
    assert!(said[1].as_array().unwrap().contains(&json!("metered")));
    assert_eq!(no_account(&relaunched, &[first, second]), said);
    role.assert_untouched(&core, 1);

    // Once the owner rules that out, both start there.
    let free = json!({"account_id":second.id, "overage":"none"});
    ok(&owner.req("account.update", free).await);
    let started = start(&mut owner, &pair.project, "free").await;
    assert_account(ok(&started), second);
    assert_home(&last_launch(&core), second);
    let relaunched = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&relaunched), second);
    assert_home(&last_launch(&core), second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_request_on_another_account_leaves_the_persons_choice() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, second) = (&pair.first, &pair.second);
    let (_, process) = core
        .launch(&mut owner, &pair.project, &first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    let chosen = Some(second.id.clone());
    assert_eq!(person_choice(&core, &role.started), chosen);

    let named = json!({"account_id":first.id});
    let response = role.relaunch(&mut pm, 1, named).await;
    assert_account(ok(&response), first);
    assert_home(&last_launch(&core), first);
    assert_eq!(person_choice(&core, &role.started), chosen);

    // The next press of the person goes back to their account.
    let response = role.relaunch(&mut owner, 2, json!({})).await;
    assert_account(ok(&response), second);
    assert_home(&last_launch(&core), second);
}

/// A role on the account its person chose, which has no room left when the core comes back.
async fn restarted_without_room(
    auto_move: bool,
    approve_copy_to_second: bool,
) -> (Core, Pair, Value, Launch) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], auto_move);
    let first = &pair.first;
    let role = Working::start(&core, &mut owner, &pair.project, Some(first), first).await;
    let Working {
        started,
        launch,
        peer,
    } = role;
    assert_eq!(person_choice(&core, &started), Some(first.id.clone()));
    reboot_policy(&mut owner, &started).await;
    if approve_copy_to_second {
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
    }
    first.reading(&core, 100, now() + HOUR);
    drop((peer, owner));
    core.restart();
    (core, pair, started, launch)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_with_moves_off_waits_for_the_chosen_account() {
    let approve_copy_to_second = false;
    let (core, pair, started, _) = restarted_without_room(false, approve_copy_to_second).await;
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let args = json!({"project_id":pair.project});
        let response = owner.req("role.list", args).await;
        let role = &ok(&response)["roles"][0];
        if role["recovery"]["waiting"] == "limit" {
            break;
        }
        assert!(Instant::now() < until, "waiting for the limit: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_no_launch(&core);
    assert_eq!(person_choice(&core, &started), Some(pair.first.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_with_moves_on_goes_by_the_plan_and_keeps_the_choice() {
    let approve_copy_to_second = true;
    let (core, pair, started, source) = restarted_without_room(true, approve_copy_to_second).await;
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &successor, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    assert_no_launch(&core);
    assert_eq!(person_choice(&core, &started), Some(pair.first.id));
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_full_account_is_offered_beside_a_held_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + HOUR;
    let read = now();
    pair.first.reading_at(&core, 100, reset, read);
    pair.second.reading(&core, 100, reset);
    ok(&owner
        .mutation(
            "pick.hold.set",
            json!({"project_id":pair.project,"account_id":pair.second.id,
                   "until":timestamp(reset),"why":"Kept for the release"}),
            Uuid::now_v7(),
        )
        .await);
    assert_a_full_account_is_offered(&core, &mut owner, &pair, read).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_full_account_is_offered_beside_a_signed_out_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + HOUR;
    let read = now();
    pair.first.reading_at(&core, 100, reset, read);
    pair.second.reading(&core, 100, reset);
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out') WHERE id = ?1",
                [&pair.second.id],
            )
            .unwrap(),
        1
    );
    assert_a_full_account_is_offered(&core, &mut owner, &pair, read).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_full_account_is_offered_beside_a_project_share_refusal() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, Some(0))],
        &[],
        false,
    );
    let reset = now() + HOUR;
    let read = now();
    pair.first.reading_at(&core, 100, reset, read);
    pair.second.reading(&core, 100, reset);
    assert_a_full_account_is_offered(&core, &mut owner, &pair, read).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_full_accounts_without_a_choice_still_refuse_the_start() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + HOUR;
    for account in [&pair.first, &pair.second] {
        account.reading(&core, 100, reset);
    }
    let response = start(&mut owner, &pair.project, "worker").await;
    assert_eq!(
        no_account(&response, &[&pair.first, &pair.second]),
        [
            json!(["vendor_limit_reached", "no_room"]),
            json!(["vendor_limit_reached", "no_room"])
        ],
        "{response}"
    );
    assert!(response["error"]["details"]["confirm_full_limit"].is_null());
    assert_eq!(response["error"]["details"]["choose_full_account"], true);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_full_unchecked_accounts_require_a_persons_choice() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    super::all_accounts::works_on_all(&core, &pair.project);
    let reset = now() + HOUR;
    for account in [&pair.first, &pair.second] {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"unknown"}),
            )
            .await);
        account.reading(&core, 100, reset);
    }
    let response = start(&mut owner, &pair.project, "worker").await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    let details = &response["error"]["details"];
    assert_eq!(details["choose_full_account"], true, "{response}");
    assert_eq!(details["retry_at"], timestamp(reset), "{response}");
    assert!(details["confirm_full_limit"].is_null(), "{response}");
    assert_no_launch(&core);
}

async fn assert_a_full_account_is_offered(core: &Core, owner: &mut Client, pair: &Pair, read: i64) {
    let mut args = json!({
        "project_id":pair.project, "role":{"key":"worker","title":"Worker"},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}
    });
    let response = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let details = &response["error"]["details"];
    assert_eq!(
        details["confirm_full_limit"]["read_at"],
        timestamp(read),
        "the only eligible account should be offered: {response}"
    );
    assert_eq!(details["account_id"], pair.first.id, "{response}");
    assert_no_launch(core);

    args["account_id"] = json!(pair.first.id);
    args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(core), &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_codex_subscription_without_a_plan_reports_possible_or_unknown_credits() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    account.catalogue(&["gpt-6.2-sol"]);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"none"}),
        )
        .await);

    for (key, credits, may_charge_extra) in [
        (
            "credit-balance",
            json!({"balance":10,"unlimited":false}),
            true,
        ),
        ("credit-unlimited", json!({"unlimited":true}), true),
        ("credit-unknown", Value::Null, true),
        (
            "credit-empty",
            json!({"balance":0,"unlimited":false}),
            false,
        ),
    ] {
        let read = now() - 1_000;
        account.reading_at(&core, 100, read + HOUR, read);
        if !credits.is_null() {
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE account_readings SET reading = json_set(reading, '$.codex_credits', json(?2)) WHERE account_id = ?1",
                        params![account.id, credits.to_string()],
                    )
                    .unwrap(),
                1,
            );
        }
        let mut press = json!({
            "project_id":project, "role":{"key":key,"title":key},
            "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
            "cwd":{"kind":"project"}, "control":{"set":"worker"},
        });
        let refused = owner
            .mutation("agent.start", press.clone(), Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(
            details["confirm_full_limit"]["read_at"],
            timestamp(read),
            "a named no-plan start must offer the stored Codex reading: {refused}"
        );
        assert_eq!(
            details["confirm_full_limit"]["may_charge_extra"] == true,
            may_charge_extra,
            "{refused}"
        );
        assert!(launches.try_recv().is_err());

        press["confirm_full_limit"] = json!({"read_at":timestamp(read)});
        let confirmed = owner
            .mutation("agent.start", press.clone(), Uuid::now_v7())
            .await;
        if may_charge_extra {
            assert_eq!(
                confirmed["error"]["details"]["confirm_full_limit"]["may_charge_extra"], true,
                "limit consent without the extra charge must be refused: {confirmed}"
            );
            assert!(launches.try_recv().is_err());
            press["confirm_full_limit"]["confirm_extra_charge"] = json!(true);
            let confirmed = owner.mutation("agent.start", press, Uuid::now_v7()).await;
            assert_account(ok(&confirmed), &account);
        } else {
            assert_account(ok(&confirmed), &account);
        }
        assert_eq!(
            launches
                .recv_timeout(BOUND)
                .unwrap()
                .env
                .get(OsStr::new("CODEX_HOME")),
            Some(account.home.as_os_str())
        );
    }
}

fn remove_plan(core: &Core, project: &str) {
    let changed = core
        .db()
        .execute(
            "DELETE FROM project_account_settings WHERE project_id = ?1",
            [project],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_without_a_plan_offers_only_its_sole_eligible_full_account() {
    for neighbour in ["room", "held", "full"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        remove_plan(&core, &pair.project);
        let cleared_preferences = core
            .db()
            .execute(
                "DELETE FROM project_accounts WHERE project_id = ?1",
                [&pair.project],
            )
            .unwrap();
        assert_eq!(cleared_preferences, 2);
        // Registration made the first account the client default.
        let cleared = core
            .db()
            .execute(
                "UPDATE accounts SET is_default = 0 WHERE id = ?1 AND is_default = 1",
                [&pair.first.id],
            )
            .unwrap();
        assert_eq!(cleared, 1);
        let at = now();
        let reset = at + HOUR;
        pair.first.reading_at(&core, 100, reset, at);
        if neighbour == "held" {
            ok(&owner
                .mutation(
                    "pick.hold.set",
                    json!({"project_id":pair.project,"account_id":pair.second.id,
                               "until":timestamp(reset),"why":"Reserved"}),
                    Uuid::now_v7(),
                )
                .await);
        } else if neighbour == "full" {
            pair.second.reading(&core, 100, reset);
        }
        let refused = start(&mut owner, &pair.project, "worker").await;
        let details = &refused["error"]["details"];
        assert_eq!(
            refused["error"]["code"], "no_account",
            "{neighbour}: {refused}"
        );
        assert_eq!(details["reason"], "no_default", "{neighbour}: {refused}");
        if neighbour == "held" {
            assert_eq!(details["account_id"], pair.first.id, "{refused}");
            assert_eq!(
                details["confirm_full_limit"]["read_at"],
                timestamp(at),
                "{refused}"
            );
        } else {
            assert!(
                details["confirm_full_limit"].is_null(),
                "{neighbour}: {refused}"
            );
            assert_eq!(
                details["choose_full_account"] == true,
                neighbour == "full",
                "{refused}"
            );
        }
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_all_accounts_start_offers_no_full_account_beside_room() {
    for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let other_launches = (client == AccountClient::Codex).then(|| fake_codex(&core));
        let mut owner = core.owner().await;
        let project = core.project("team");
        let full =
            Account::register(&core, &mut owner, "full", AccountClient::ClaudeCode, false).await;
        let room = Account::register(&core, &mut owner, "room", client, false).await;
        if client == AccountClient::Codex {
            room.catalogue(&["gpt-6.2-sol"]);
        }
        for account in [&full, &room] {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":account.id,"overage":"unknown"}),
                )
                .await);
        }
        super::all_accounts::works_on_all(&core, &project);
        let reset = now() + HOUR;
        full.reading(&core, 100, reset);
        room.reading(&core, 20, reset);
        let refused = owner
            .mutation(
                "agent.start",
                json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
                       "cwd":{"kind":"project"},"control":{"set":"worker"}}),
                Uuid::now_v7(),
            )
            .await;
        assert!(
            refused["error"]["details"]["confirm_full_limit"].is_null(),
            "{client:?} room candidate must suppress the full offer: {refused}"
        );
        assert_eq!(
            refused["error"]["code"], "no_account",
            "{client:?}: {refused}"
        );
        assert_no_launch(&core);
        if let Some(launches) = other_launches {
            assert!(launches.try_recv().is_err());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_names_the_by_hand_account_instead_of_offering_a_full_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    super::all_accounts::works_on_all(&core, &pair.project);
    let reset = now() + HOUR;
    pair.first.reading(&core, 100, reset);
    pair.second.reading(&core, 20, reset);
    super::all_accounts::can_charge(&mut owner, &pair.second).await;
    let refused = start(&mut owner, &pair.project, "worker").await;
    let details = &refused["error"]["details"];
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert_eq!(details["by_hand"], pair.second.id, "{refused}");
    assert!(
        details["confirm_full_limit"].is_null(),
        "a by-hand room account must suppress the full offer: {refused}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_undated_qwen_limit_uses_the_persons_charge_terms() {
    assert_old_undated_limit_press(AccountClient::QwenCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_undated_unaskable_claude_limit_uses_the_persons_charge_terms() {
    assert_old_undated_limit_press(AccountClient::ClaudeCode).await;
}

async fn assert_old_undated_limit_press(client: AccountClient) {
    use crate::accounts::{gate::Gates, limits::apply_qwen_effect};
    use crate::agents::qwen::Effect;

    for planned in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let home = core.root.path().join("subscription");
        fs::create_dir_all(&home).unwrap();
        let registered = owner
            .mutation(
                "account.register",
                json!({"client":client,"kind":"subscription","path":home,"label":"Subscription"}),
                Uuid::now_v7(),
            )
            .await;
        let account = Account::from_response(&registered, client);
        assert_eq!(ok(&registered)["account"]["overage"], "unknown");
        let read = now() - HOUR / 10;
        let qwen_launches = if client == AccountClient::QwenCode {
            let program = core.root.path().canonicalize().unwrap().join("bin/qwen");
            fs::write(&program, "").unwrap();
            let (send, launches) = mpsc::channel();
            core.machine.register_program(
                program,
                Arc::new(move |ctx: ProcCtx, args| {
                    if args == ["--version"] {
                        ctx.write_out(b"0.31.1\n").unwrap();
                        return;
                    }
                    send.send(()).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }),
            );
            let service = core.service();
            let handle = service.store_handle().unwrap();
            let mut store = handle.lock().unwrap();
            let mut row = store.account(&account.id).unwrap().unwrap();
            assert!(
                apply_qwen_effect(
                    &service.accounts.limits,
                    &mut store,
                    &mut row,
                    Effect::QuotaExhausted,
                    read,
                )
                .unwrap()
            );
            Some(launches)
        } else {
            fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
            let reading = json!({
                "source":"claude_statusline","read_at":timestamp(read),"verdict":"full",
                "windows":[{"name":"five_hour","used_percent":100,"resets_at":null,
                            "window_minutes":300,"reached":true}]
            });
            core.db().execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
                params![account.id, reading.to_string(), read],
            ).unwrap();
            let service = core.service();
            let handle = service.store_handle().unwrap();
            let store = handle.lock().unwrap();
            let row = store.account(&account.id).unwrap().unwrap();
            assert!(crate::supervisor::duty::cannot_be_asked(&row));
            None
        };
        if planned {
            plan(&core, &project, &[(&account, None)], &[], false);
        }

        let mut args = json!({
            "project_id":project,"role":{"key":"paid","title":"Paid worker"},
            "client":client,"account_id":account.id,"cwd":{"kind":"project"},
            "control":{"set":"worker"}
        });
        let refused = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(
            details["confirm_full_limit"],
            json!({"read_at":timestamp(read),"may_charge_extra":true,"stale_undated":true}),
            "the stale undated reading must be offered with its original time: {refused}"
        );
        assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
        assert_eq!(details["account_id"], account.id, "{refused}");
        assert_no_launch(&core);
        if let Some(launches) = &qwen_launches {
            assert!(launches.try_recv().is_err());
        }
        args["confirm_full_limit"] = json!({"read_at":timestamp(read),"confirm_extra_charge":true});
        let started = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        assert_account(ok(&started), &account);
        if let Some(launches) = &qwen_launches {
            launches.recv_timeout(BOUND).unwrap();
        } else {
            assert_home(&last_launch(&core), &account);
        }

        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"none"}),
            )
            .await);
        if planned {
            let automatic = core
                .service()
                .check_start_gates(&account.id, Some(&project), Gates::Strict)
                .expect_err("the vendor gate still holds a start nobody pressed");
            let reason = if client == AccountClient::QwenCode {
                "vendor_limit_reached"
            } else {
                "vendor_limit_unknown"
            };
            assert_eq!(automatic.details["reason"], reason);
        }
        args.as_object_mut().unwrap().remove("confirm_full_limit");
        args["role"] = json!({"key":"free","title":"Free worker"});
        let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        assert_eq!(
            started["ok"], true,
            "a known free account must start without confirmation: {started}"
        );
        assert_account(ok(&started), &account);
        if let Some(launches) = &qwen_launches {
            launches.recv_timeout(BOUND).unwrap();
        } else {
            assert_home(&last_launch(&core), &account);
        }
    }
}

fn assert_no_saved_account(core: &Core, started: &Value, phase: &str) {
    assert_eq!(person_choice(core, started), None);
    let rows: i64 = core
        .db()
        .query_row(
            "SELECT COUNT(*) FROM role_accounts WHERE role_id = ?1",
            [started["role"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0, "a confirmed {phase} must save no role account");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_full_account_outside_the_plan_can_start_without_saving_a_choice() {
    for keep_plan in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
        let account = &pair.first;
        let read = now();
        account.reading_at(&core, 100, read + HOUR, read);
        let mut args = json!({
            "project_id":pair.project,"role":{"key":"worker","title":"Worker"},
            "client":"claude_code","account_id":account.id,
            "cwd":{"kind":"project"},"control":{"set":"worker"}
        });
        let offered = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        assert_eq!(
            offered["error"]["details"]["confirm_full_limit"]["read_at"],
            timestamp(read),
            "{offered}"
        );
        assert_no_launch(&core);
        args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
        let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&started);
        assert_account(started, account);
        let launch = last_launch(&core);
        assert_home(&launch, account);
        assert_no_saved_account(&core, started, "start");

        let terminal = &started["terminal"];
        core.service().pty.test_queue_turn_gates();
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        if !keep_plan {
            remove_plan(&core, &pair.project);
        }
        let resumed = owner
            .mutation(
                "agent.relaunch",
                json!({
                    "role_id":started["role"]["id"],"expect_generation":terminal["generation"],
                    "session":"resume","account_id":account.id,"grace_ms":0,
                    "confirm_full_limit":{"read_at":timestamp(read)}
                }),
                Uuid::now_v7(),
            )
            .await;
        assert_account(ok(&resumed), account);
        assert_resume(&last_launch(&core), account, &launch);
        assert_no_saved_account(&core, started, "relaunch");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirming_a_full_reading_does_not_lift_the_ceiling_share_or_hold() {
    for (blocker, reason) in [
        ("ceiling", "ceiling_reached"),
        ("share", "share_reached"),
        ("hold", "account_held"),
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let account = &pair.first;
        let read = now();
        let reset = read + HOUR;
        account.reading_at(&core, 100, reset, read);
        match blocker {
            "ceiling" => {
                core.db()
                    .execute(
                        "UPDATE accounts SET limit_ceiling_percent = 80 WHERE id = ?1",
                        [&account.id],
                    )
                    .unwrap();
            }
            "share" => plan(&core, &pair.project, &[(account, Some(0))], &[], false),
            _ => {
                ok(&owner
                    .mutation(
                        "pick.hold.set",
                        json!({"project_id":pair.project,"account_id":account.id,
                           "until":timestamp(reset),"why":"Reserved"}),
                        Uuid::now_v7(),
                    )
                    .await);
            }
        }
        let mut args = json!({
            "project_id":pair.project,"role":{"key":"worker","title":"Worker"},
            "client":"claude_code","account_id":account.id,
            "cwd":{"kind":"project"},"control":{"set":"worker"}
        });
        for confirm in [false, true] {
            if confirm {
                args["confirm_full_limit"] = json!({"read_at":timestamp(read)});
            }
            let refused = owner
                .mutation("agent.start", args.clone(), Uuid::now_v7())
                .await;
            let details = &refused["error"]["details"];
            assert_eq!(
                details["reason"], reason,
                "{blocker}, confirm={confirm}: {refused}"
            );
            assert!(details["confirm_full_limit"].is_null(), "{refused}");
            assert_no_launch(&core);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_handover_target_without_a_plan_is_refused_before_the_stop() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    remove_plan(&core, &pair.project);
    let terminal = role.terminal().clone();
    let prompt = json!({"hook_event_name":"UserPromptSubmit",
        "session_id":role.launch.session,"prompt":"Keep working"});
    hook(&mut role.peer, &terminal, "UserPromptSubmit", prompt).await;
    let working = || adapter(&core, &terminal).unwrap()["binding"]["state"] == "running";
    wait("the turn", || working().then_some(())).await;
    pair.second.reading(&core, 100, now() + HOUR);
    let refused = role
        .relaunch(
            &mut owner,
            1,
            json!({
                "account_id":pair.second.id, "wait_ms":0,
                "handover":{"note":"skip","confirm":true},
            }),
        )
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(
        details["reason"], "vendor_limit_reached",
        "the handover must stop at the vendor gate: {refused}"
    );
    assert!(details["confirm_full_limit"].is_null(), "{refused}");
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    role.assert_untouched(&core, 1);
    assert!(working(), "the outgoing turn goes on");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relaunch_naming_another_full_account_leaves_the_agent_running() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    remove_plan(&core, &pair.project);
    let read = now();
    pair.second.reading_at(&core, 100, read + HOUR, read);

    let refused = role
        .relaunch(
            &mut owner,
            1,
            json!({"account_id":pair.second.id, "wait_ms":0}),
        )
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(details["account_id"], pair.second.id, "{refused}");
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_implicit_move_cannot_use_full_consent_from_a_resume() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    remove_plan(&core, &pair.project);
    choose(&core, &role.started["role"]["id"], &pair.second);
    let read = now();
    pair.second.reading_at(&core, 100, read + HOUR, read);
    let first = role
        .relaunch(&mut owner, 1, json!({"session":"resume"}))
        .await;
    let details = &first["error"]["details"];
    assert_eq!(
        details["reason"], "vendor_limit_reached",
        "the full target must refuse the implicit move before checking its transcript: {first}"
    );
    assert_eq!(details["account_id"], pair.second.id, "{first}");
    assert!(
        details["confirm_full_limit"].is_null(),
        "an unconfirmed implicit move must not offer full-limit confirmation: {first}"
    );
    role.assert_untouched(&core, 1);

    let refused = role
        .relaunch(
            &mut owner,
            1,
            json!({
                "session":"resume", "expect_account_id":pair.second.id,
                "confirm_full_limit":{"read_at":timestamp(read)},
            }),
        )
        .await;
    assert_eq!(
        refused["error"]["details"]["at"], "/args/confirm_full_limit",
        "{refused}"
    );
    assert!(
        refused["error"]["details"]["confirm_full_limit"].is_null(),
        "{refused}"
    );
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_by_the_plan_refuses_a_stale_full_unchecked_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(
        &core,
        &mut owner,
        "subscription",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    super::all_accounts::works_on_all(&core, &project);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":"unknown"}),
        )
        .await);
    account.reading_at(&core, 100, now() + HOUR, now() - HOUR / 10);

    let refused = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker","title":"Worker"},
                "client":"claude_code","cwd":{"kind":"project"},"control":{"set":"worker"},
                "by_plan":true
            }),
            Uuid::now_v7(),
        )
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(
        details["reason"], "vendor_limit_reached",
        "a stale full account still blocks the plan: {refused}"
    );
    assert!(details["confirm_full_limit"].is_null(), "{refused}");
    assert!(details["confirm_unknown_limit"].is_null(), "{refused}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_rechecks_a_named_or_default_account_after_confirmation() {
    for named in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
        remove_plan(&core, &pair.project);
        let target = if named { &pair.second } else { &pair.first };
        target.reading(&core, 90, now() + HOUR);
        let mut args = json!({"handover":{"note":"skip","confirm":true}});
        if named {
            args["account_id"] = json!(target.id);
        }
        let admitted = worker.relaunch(&mut owner, 1, args).await;
        let pack = &ok(&admitted)["handover"];
        assert_eq!(pack["phase"], "confirming", "{admitted}");
        let terminal = worker.terminal()["id"].as_str().unwrap();
        let saved = || {
            let handle = core.service().store_handle().unwrap();
            let store = handle.lock().unwrap();
            let tab = store.terminal(terminal).unwrap().unwrap();
            let binding = store.claude_account(terminal, 1).unwrap().unwrap();
            (tab.generation, tab.state, binding.account_id)
        };
        let before = saved();
        assert_eq!(before.0, 1);
        assert_eq!(before.2, pair.first.id);
        target.reading(&core, 100, now() + HOUR);

        let args = json!({
            "role_id":worker.started["role"]["id"], "handover_id":pack["id"],
            "action":"start", "pack_sha256":pack["pack_sha256"]
        });
        let refused = owner
            .mutation("agent.handover_confirm", args, Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(
            details["reason"], "vendor_limit_reached",
            "a full account must refuse after reading the pack (named={named}): {refused}"
        );
        assert_eq!(details["account_id"], target.id, "{refused}");
        assert!(details["confirm_full_limit"].is_null(), "{refused}");
        assert_eq!(
            saved(),
            before,
            "the outgoing tab keeps its generation and account"
        );
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_names_the_ceiling_before_the_full_window() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    remove_plan(&core, &pair.project);
    pair.second.reading(&core, 100, now() + HOUR);
    ok(&owner
        .req(
            "account.update",
            json!({
                "account_id":pair.second.id, "limit_ceiling_percent":90
            }),
        )
        .await);

    let refused = worker
        .relaunch(
            &mut owner,
            1,
            json!({
                "account_id":pair.second.id,
                "handover":{"note":"skip","confirm":true}
            }),
        )
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "ceiling_reached",
        "the account's ceiling must take precedence over the full window: {refused}"
    );
    assert!(refused["error"]["details"]["confirm_full_limit"].is_null());
    worker.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirming_resume_keeps_the_saved_choice_outside_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Removing the account from the plan clears earlier choices. Name it after that edit.
    plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
    let worker = Working::start(
        &core,
        &mut owner,
        &pair.project,
        Some(&pair.first),
        &pair.first,
    )
    .await;
    assert_eq!(
        person_choice(&core, &worker.started).as_deref(),
        Some(pair.first.id.as_str())
    );
    let at = now();
    pair.first.reading_at(&core, 100, at + HOUR, at);

    let offered = worker
        .relaunch(&mut owner, 1, json!({"session":"resume"}))
        .await;
    let details = &offered["error"]["details"];
    assert_eq!(details["account_id"], pair.first.id, "{offered}");
    assert_eq!(
        details["confirm_full_limit"]["read_at"],
        timestamp(at),
        "{offered}"
    );
    worker.assert_untouched(&core, 1);

    let started = worker
        .relaunch(
            &mut owner,
            1,
            json!({
                "session":"resume", "expect_account_id":pair.first.id,
                "confirm_full_limit":{"read_at":timestamp(at)}
            }),
        )
        .await;
    assert_eq!(
        started["ok"], true,
        "confirmation must use the role's saved choice: {started}"
    );
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
    assert_eq!(person_choice(&core, &worker.started), Some(pair.first.id));
    assert_no_launch(&core);
}
