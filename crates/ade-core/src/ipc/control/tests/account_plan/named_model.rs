//! A model or an effort that a start names counts, or the start is refused with the reason
//! (pick.md, "A start that names a model"). The plan picks the account for it.
use super::keep_model::{
    CLAUDE, HOUR, OPUS, SOL, assert_on, assert_unlisted, decisions, policy, reasons,
};
use super::*;

/// A start as a lead asks for it: a model, an effort, no account.
async fn start_named(owner: &mut Client, project: &str, named: Value) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":"worker","title":"worker"},
        "client":CLAUDE, "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    for (name, value) in named.as_object().unwrap() {
        args[name] = value.clone();
    }
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

/// The start is refused, nothing runs, and no role is left behind. Each account of the refusal
/// was weighed for the named model alone.
fn assert_refused(core: &Core, response: &Value, model: &str, weighed: &[(&Account, &str)]) {
    let error = &response["error"];
    assert_eq!(error["code"], "no_account", "{response}");
    let candidates = error["details"]["candidates"].as_array().unwrap();
    assert!(!candidates.is_empty(), "{response}");
    for candidate in candidates {
        assert_eq!(candidate["model"], model, "{response}");
    }
    for (account, reason) in weighed {
        let reasons = candidates
            .iter()
            .find(|candidate| candidate["account_id"] == account.id)
            .map(|candidate| candidate["reasons"].as_array().unwrap());
        let reasons = reasons.unwrap_or_else(|| panic!("not weighed: {response}"));
        assert!(reasons.iter().any(|said| said == reason), "{response}");
    }
    assert_no_launch(core);
    let roles: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM roles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(roles, 0);
}

/// Event: a lead starts a worker on a model and an effort that the table does not have.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_runs_on_the_model_and_effort_it_names() {
    for pair in [[OPUS, "medium"], ["claude-opus-5-6", "high"]] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        assert_unlisted(&core, &two.project, pair);
        two.first.reading(&core, 100, now() + HOUR);
        let named = json!({"model":pair[0], "effort":pair[1]});
        let response = start_named(&mut owner, &two.project, named).await;
        let started = ok(&response);
        assert_account(started, &two.second);
        let launch = last_launch(&core);
        assert_home(&launch, &two.second);
        assert_on(&core, started, &launch, pair).await;
        let made = decisions(&core, started);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0]["intent"], "new");
        assert!(reasons(&made[0], &two.first, pair).contains(&"vendor_limit_reached"));
    }
}

/// Event: a lead names the model and leaves the effort to the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_names_the_model_alone_gets_the_tables_effort_for_it() {
    // The second one is not in the table, so it gets the effort of an option without one.
    for pair in [[OPUS, "high"], ["claude-opus-5-6", "medium"]] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        let named = json!({"model":pair[0]});
        let response = start_named(&mut owner, &two.project, named).await;
        let started = ok(&response);
        assert_account(started, &two.first);
        assert_on(&core, started, &last_launch(&core), pair).await;
    }
}

/// Event: a lead asks for less effort and leaves the model to the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_names_the_effort_alone_gets_it_on_the_tables_model() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let pair = ["claude-sonnet-5-5", "low"];
    assert_unlisted(&core, &two.project, pair);
    let response = start_named(&mut owner, &two.project, json!({"effort":"low"})).await;
    let started = ok(&response);
    assert_on(&core, started, &last_launch(&core), pair).await;
}

/// Event: every account with the named model is used up, and another client of the plan has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_an_account_for_its_model_is_refused_with_the_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let named = json!({"client":"codex", "model":SOL, "effort":"high"});
    let response = start_named(&mut owner, &two.project, named).await;
    assert_refused(&core, &response, SOL, &[]);
    assert_eq!(
        response["error"]["details"]["candidates"][0]["reasons"],
        json!(["no_account_in_plan"])
    );

    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&[SOL]);
    other.reading(&core, 20, now() + HOUR);
    plan(
        &core,
        &two.project,
        &[(&two.first, None), (&two.second, None), (&other, None)],
        &[],
        true,
    );
    let reset = now() + HOUR;
    for account in [&two.first, &two.second] {
        account.reading(&core, 100, reset);
    }
    let named = json!({"model":OPUS, "effort":"medium"});
    let response = start_named(&mut owner, &two.project, named).await;
    let full = "vendor_limit_reached";
    let weighed = [(&two.first, full), (&two.second, full)];
    assert_refused(&core, &response, OPUS, &weighed);
    assert_eq!(
        response["error"]["details"]["retry_at"],
        timestamp(reset),
        "{response}"
    );
    assert!(codex.recv_timeout(Duration::from_millis(500)).is_err());
}

/// Event: the owner limits the effort, pauses a model or keeps one back, and a lead names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_ceiling_and_pauses_refuse_what_a_start_names() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    policy(&core, |policy| {
        policy["owner"]["effort_ceiling"] = json!("high");
        policy["paused_models"] = json!([{"client":CLAUDE, "model":"claude-sonnet-5-5",
            "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]);
    });
    for (model, effort, reason) in [
        (OPUS, "xhigh", "effort_above_ceiling"),
        (OPUS, "ultracode", "effort_above_ceiling"),
        ("claude-sonnet-5-5", "high", "model_paused"),
        ("claude-fable-5-2", "high", "fable_not_allowed"),
    ] {
        let named = json!({"model":model, "effort":effort});
        let response = start_named(&mut owner, &two.project, named).await;
        let weighed = [(&two.first, reason), (&two.second, reason)];
        assert_refused(&core, &response, model, &weighed);
    }
    let named = json!({"model":OPUS, "effort":"hihg"});
    let response = start_named(&mut owner, &two.project, named).await;
    assert_eq!(response["error"]["code"], "invalid_argument", "{response}");
    assert_no_launch(&core);
}

/// Event: the owner pauses a model by its full name, and a lead names the family alone. Claude Code
/// chooses the version for it, and that may be the paused one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_name_does_not_start_while_a_model_of_its_family_is_paused() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    policy(&core, |policy| {
        policy["paused_models"] = json!([{"client":CLAUDE, "model":OPUS,
            "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]);
    });
    for name in ["opus", "opus[1m]"] {
        let named = json!({"model":name, "effort":"high"});
        let response = start_named(&mut owner, &two.project, named).await;
        let paused = "model_paused";
        let weighed = [(&two.first, paused), (&two.second, paused)];
        assert_refused(&core, &response, name, &weighed);
    }

    policy(&core, |_| {});
    let named = json!({"model":"opus", "effort":"high"});
    let response = start_named(&mut owner, &two.project, named).await;
    let started = ok(&response);
    assert_account(started, &two.first);
    assert_on(&core, started, &last_launch(&core), ["opus", "high"]).await;
}

/// Event: the named model has room only on an overflow account, while another model has it on a
/// primary one. An account that can charge past its plan takes no named model either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_model_takes_an_overflow_account_and_none_that_can_charge() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    let key = Account::register(&core, &mut owner, "key", AccountClient::ClaudeCode, true).await;
    other.catalogue(&[SOL]);
    for account in [&other, &key] {
        account.reading(&core, 20, now() + HOUR);
    }
    let primary = [(&other, None), (&key, None)];
    let named = json!({"model":OPUS, "effort":"medium"});

    plan(&core, &two.project, &primary, &[], true);
    let response = start_named(&mut owner, &two.project, named.clone()).await;
    assert_refused(&core, &response, OPUS, &[(&key, "metered")]);

    plan(&core, &two.project, &primary, &[&two.first], true);
    let response = start_named(&mut owner, &two.project, named).await;
    let started = ok(&response);
    assert_account(started, &two.first);
    assert_on(&core, started, &last_launch(&core), [OPUS, "medium"]).await;
    assert!(codex.recv_timeout(Duration::from_millis(500)).is_err());
}

/// Event: the person chose a Codex account for the role once, and a lead starts it again on a
/// Claude model. The choice cannot run that model; it stays for the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_model_goes_before_the_persons_choice_of_another_client() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&[SOL]);
    other.reading(&core, 20, now() + HOUR);
    let response = start(&mut owner, &two.project, "worker").await;
    let started = ok(&response).clone();
    let _ = last_launch(&core);
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    ok(&stopped);
    super::choice::choose(&core, &started["role"]["id"], &other);

    let named = json!({"model":OPUS, "effort":"medium"});
    let response = start_named(&mut owner, &two.project, named).await;
    let again = ok(&response);
    assert_account(again, &two.first);
    assert_on(&core, again, &last_launch(&core), [OPUS, "medium"]).await;
    assert!(codex.recv_timeout(Duration::from_millis(500)).is_err());
    let store = core.service().store_handle().unwrap();
    let chosen = store
        .lock()
        .unwrap()
        .role_choice(started["role"]["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(chosen.map(|(_, account)| account), Some(other.id));
}

/// Event: a role waits with the model that the project's wizard gave it. Its row shows the
/// account of a start on that model, and the press starts it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_names_the_account_that_a_start_on_the_model_takes() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&[SOL]);
    other.reading(&core, 20, now() + HOUR);
    let response = start(&mut owner, &two.project, "worker").await;
    let started = ok(&response).clone();
    let _ = last_launch(&core);
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    ok(&stopped);
    // The table's first model has room, and the named one has it in the overflow alone.
    plan(&core, &two.project, &[(&other, None)], &[&two.second], true);
    let mut asked = json!({"project_id":two.project, "role_id":started["role"]["id"],
        "session":"new"});
    let mut picker = directory_test_picker(&core).await;
    let by_table = picker.req("account.plan.preview", asked.clone()).await;
    assert_eq!(ok(&by_table)["next"]["account_id"], other.id, "{by_table}");
    asked["model"] = json!(OPUS);
    asked["effort"] = json!("medium");
    let shown = picker.req("account.plan.preview", asked).await;
    assert_eq!(ok(&shown)["next"]["account_id"], two.second.id, "{shown}");
    assert_eq!(ok(&shown)["next"]["model"], OPUS, "{shown}");

    let named = json!({"model":OPUS, "effort":"medium", "expect_account_id":two.second.id});
    let response = start_named(&mut owner, &two.project, named).await;
    let again = ok(&response);
    assert_account(again, &two.second);
    assert_on(&core, again, &last_launch(&core), [OPUS, "medium"]).await;
    assert!(codex.recv_timeout(Duration::from_millis(500)).is_err());
}
