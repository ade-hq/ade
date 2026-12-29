//! ADE-1142, through real core IPC with synthetic clients and accounts.
use super::{failed_answers::agy, role_profile::start_args, unknown_cost, *};

async fn rules_owner(core: &Core) -> Client {
    drop(core.owner().await);
    let features = [FEATURES, &["pick_rules"]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

fn unbound(project: &str, key: &str, set: &str) -> Value {
    json!({"project_id": project, "role": {"key": key, "title": key},
        "cwd": {"kind": "project"}, "control": {"set": set}})
}

async fn preview(owner: &mut Client, project: &str) -> Value {
    let answer = owner
        .req("pick.rules.preview", json!({"project_id": project}))
        .await;
    ok(&answer).clone()
}

fn configure_opencode(account: &Account, model: &str) {
    let file = account.home.join("config/opencode/opencode.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut config = json!({"model": model});
    if let Some((provider, name)) = model.split_once('/') {
        config["provider"] = json!({(provider): {
            "name": provider,
            "npm": "@ai-sdk/openai-compatible",
            "options": {"baseURL": format!("https://{provider}.invalid")},
            "models": {(name): {"name": name}}
        }});
    }
    fs::write(file, config.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_antigravity_starts_a_pm_without_naming_a_model() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("only-antigravity");
    let (account, _, launches) = agy(&core, &mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": account.id, "overage": "none"}),
        )
        .await);
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let checked = owner
        .req("account.check_sign_in", json!({"account_id": account.id}))
        .await;
    ok(&checked);
    plan(&core, &project, &[(&account, None)], &[], false);

    let answer = owner
        .mutation("agent.start", unbound(&project, "pm", "pm"), Uuid::now_v7())
        .await;
    assert_account(ok(&answer), &account);
    launches
        .recv_timeout(BOUND)
        .expect("the PM's Antigravity session starts");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_and_start_agree_and_review_without_a_task_is_conditional() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = rules_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let initial = preview(&mut owner, &pair.project).await;
    assert_eq!(initial["revision"]["engine"], 6);
    assert_eq!(initial["kinds"].as_object().unwrap().len(), 9);
    for kind in [
        "standing",
        "client",
        "helper",
        "routine",
        "research",
        "implementation",
        "critical",
        "design",
    ] {
        let row = &initial["kinds"][kind];
        assert_eq!(row["state"], "qualified", "{kind}: {row}");
        assert_eq!(row["first"]["client"], "claude_code", "{kind}: {row}");
        if !row["next"].is_null() {
            assert_ne!(
                (&row["first"]["model"], &row["first"]["effort"]),
                (&row["next"]["model"], &row["next"]["effort"]),
                "{kind}: {row}"
            );
        }
    }
    let review = &initial["kinds"]["review"];
    assert_eq!(review["state"], "depends_on_author", "{review}");
    assert_eq!(review["first_rule"]["client"], "claude_code", "{review}");
    assert!(review.get("first").is_none(), "{review}");
    let task = owner
        .mutation(
            "task.create",
            json!({"project_id": pair.project,
        "kind": "implementation", "title": "Review needs an author's work"}),
            Uuid::now_v7(),
        )
        .await;
    let task_preview = owner
        .req(
            "pick.rules.preview",
            json!({"project_id":pair.project,
        "task_id": ok(&task)["task"]["id"]}),
        )
        .await;
    let review = &ok(&task_preview)["kinds"]["review"];
    assert_eq!(review["state"], "blocked", "{review}");
    assert_eq!(review["action"], "review_task", "{review}");
    assert!(review.get("first").is_none(), "{review}");
    assert!(
        !core
            .service()
            .platform
            .paths
            .dirs()
            .config
            .join(crate::pick::POLICY_FILE)
            .exists()
    );

    let started = owner
        .mutation(
            "agent.start",
            unbound(&pair.project, "pm", "pm"),
            Uuid::now_v7(),
        )
        .await;
    let role = &ok(&started)["role"];
    let advertised = &initial["kinds"]["standing"]["first"];
    assert_eq!(role["model"], advertised["model"], "{started}");
    assert_eq!(role["effort"], advertised["effort"], "{started}");
    assert!(
        ok(&started)["terminal"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|binding| { binding["account_id"] == advertised["account_id"] }),
        "{started}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_keeps_overrides_and_reset_only_removes_the_selected_scope() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = rules_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let exact = |model: &str| json!([{"client": "claude_code", "model": model, "effort": "high", "tier": 4}]);
    let prior = owner.req("pick.policy.get", json!({})).await;
    let mut policy =
        json!({"version": 2, "kinds": {"standing": exact("claude-opus-5-5")}, "projects": {}});
    policy["projects"][pair.project.as_str()] = json!({"kinds": {"standing": exact("claude-sonnet-5-5"), "client": exact("claude-opus-5-5")}});
    let save = owner
        .mutation(
            "pick.policy.replace",
            json!({"policy": policy,
        "expected_revision":ok(&prior)["revision"]}),
            Uuid::now_v7(),
        )
        .await;
    let revision = &ok(&save)["revision"];
    let path = core
        .service()
        .platform
        .paths
        .dirs()
        .config
        .join(crate::pick::POLICY_FILE);
    let saved_file = fs::read(&path).unwrap();
    let codex = Account::create_codex(&mut owner, "added-codex").await;
    codex.catalogue(&["gpt-6.2-sol"]);
    codex.reading(&core, 20, now() + 3_600_000);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&codex, None)],
        &[],
        false,
    );
    let connected = preview(&mut owner, &pair.project).await;
    assert_eq!(connected["revision"], *revision);
    assert_eq!(connected["kinds"]["standing"]["ownership"], "project");
    assert_eq!(
        connected["kinds"]["standing"]["first"]["model"],
        "claude-sonnet-5-5"
    );
    assert_eq!(fs::read(&path).unwrap(), saved_file);

    let args = json!({"project_id":pair.project, "kind":"standing", "expected_revision":revision});
    let id = Uuid::now_v7();
    let cleared = owner.mutation("pick.rules.reset", args.clone(), id).await;
    assert_ne!(ok(&cleared)["revision"], *revision);
    assert_eq!(
        ok(&owner.mutation("pick.rules.reset", args.clone(), id).await),
        ok(&cleared)
    );
    let stale = owner
        .mutation("pick.rules.reset", args, Uuid::now_v7())
        .await;
    assert_eq!(stale["error"]["code"], "conflict", "{stale}");
    let rebased = preview(&mut owner, &pair.project).await;
    assert_eq!(rebased["kinds"]["standing"]["ownership"], "owner");
    assert_eq!(
        rebased["kinds"]["standing"]["first"]["model"],
        "claude-opus-5-5"
    );
    assert_eq!(rebased["kinds"]["client"]["ownership"], "project");
}

fn shown_route<'a>(preview: &'a Value, account: &Account) -> &'a Value {
    preview["configured_routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["account_id"] == account.id)
        .unwrap_or_else(|| panic!("missing configured route for the planned account: {preview}"))
}

async fn allow_provider(
    owner: &mut Client,
    project: &str,
    account: &Account,
    route: &Value,
) -> Value {
    let args = json!({"project_id": project, "account_id": account.id,
        "route_token": route["route_token"], "allow": true});
    owner
        .mutation("pick.rules.provider_consent.set", args, Uuid::now_v7())
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_opencode_uses_its_configured_model_without_a_table() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (_, launches) = unknown_cost::fake_opencode(&core);
    let mut owner = core.owner().await;
    let project = core.project("only-opencode");
    let account = Account::register(&core, &mut owner, "opencode", client, false).await;
    configure_opencode(&account, unknown_cost::MODEL);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = owner
        .mutation("agent.start", unbound(&project, "pm", "pm"), Uuid::now_v7())
        .await;
    assert_account(ok(&started), &account);
    assert_eq!(
        ok(&started)["role"]["model"],
        unknown_cost::MODEL,
        "{started}"
    );
    launches
        .recv_timeout(BOUND)
        .expect("the configured OpenCode session starts");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_provider_choice_covers_two_agents_but_not_a_new_provider_or_project() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (servers, launches) = unknown_cost::fake_opencode(&core);
    let mut owner = rules_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let open = Account::register(&core, &mut owner, "opencode", client, false).await;
    configure_opencode(&open, unknown_cost::MODEL);
    let primary = [(&pair.first, None), (&open, None)];
    plan(&core, &pair.project, &primary, &[], false);
    let other = core.project("second-project");
    plan(&core, &other, &primary, &[], false);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let (mut lead, _) = core.capability(&launch).await;
    let mut args = start_args(&pair, "before-consent");
    args["client"] = json!(client);
    args["account_id"] = json!(open.id);
    args["model"] = json!(unknown_cost::MODEL);
    let asked = lead
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(asked["error"]["details"]["reasons"], json!(["api_account"]));
    assert_eq!(servers.load(Ordering::SeqCst), 0);

    let before = preview(&mut owner, &pair.project).await;
    let route = shown_route(&before, &open);
    assert_eq!(route["consent"], "required");
    assert_eq!(
        ok(&allow_provider(&mut owner, &pair.project, &open, route).await)["allowed"],
        true
    );
    assert_eq!(
        shown_route(&preview(&mut owner, &other).await, &open)["consent"],
        "required"
    );
    for name in ["first-worker", "second-worker"] {
        args["role"] = json!({"key": name, "title": name});
        let started = lead
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        assert_account(ok(&started), &open);
        launches.recv_timeout(BOUND).unwrap();
    }
    assert_eq!(servers.load(Ordering::SeqCst), 2);

    configure_opencode(&open, "second/one");
    let changed = preview(&mut owner, &pair.project).await;
    let current = shown_route(&changed, &open);
    assert_eq!(current["consent"], "required");
    assert_ne!(current["route_token"], route["route_token"]);
    let old = allow_provider(&mut owner, &pair.project, &open, route).await;
    assert_eq!(old["error"]["code"], "conflict", "{old}");
    args["role"] = json!({"key": "after-provider-change", "title": "after-provider-change"});
    args["model"] = json!("second/one");
    let asked = lead.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(servers.load(Ordering::SeqCst), 2);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_provider_grant_keeps_api_approval_and_paid_recovery_blocked() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (servers, launches) = unknown_cost::fake_opencode(&core);
    let mut owner = rules_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let paid = Account::register(&core, &mut owner, "paid-opencode", client, true).await;
    configure_opencode(&paid, unknown_cost::MODEL);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&paid, None)],
        &[],
        false,
    );
    let view = preview(&mut owner, &pair.project).await;
    let route = shown_route(&view, &paid);
    ok(&allow_provider(&mut owner, &pair.project, &paid, route).await);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let (mut lead, _) = core.capability(&launch).await;
    let mut args = start_args(&pair, "paid-worker");
    args["client"] = json!(client);
    args["account_id"] = json!(paid.id);
    args["model"] = json!(unknown_cost::MODEL);
    args["prompt"] = json!("Count the rows");
    let asked = lead
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(asked["error"]["details"]["reasons"], json!(["api_account"]));
    assert_eq!(servers.load(Ordering::SeqCst), 0);

    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    assert_account(&started, &paid);
    launches.recv_timeout(BOUND).unwrap();
    let settled = owner
        .req(
            "terminal.wait",
            json!({"watch":[{
        "terminal_id":started["terminal"]["id"], "generation":started["terminal"]["generation"]
    }], "until":["brief_running"], "wait_ms":8000}),
        )
        .await;
    assert_eq!(
        ok(&settled)["met"][0]["condition"],
        "brief_running",
        "{settled}"
    );
    reboot_policy(&mut owner, &started).await;
    core.restart();
    let mut owner = rules_owner(&core).await;
    let last = wait_recovery(&mut owner, &pair.project, &started, "failed").await;
    assert_eq!(last["reason"], "billing_route", "{last}");
    assert_eq!(
        shown_route(&preview(&mut owner, &pair.project).await, &paid)["consent"],
        "allowed"
    );
    assert_eq!(servers.load(Ordering::SeqCst), 1);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unusable_planned_subscription_does_not_make_opencode_the_only_program() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (servers, launches) = unknown_cost::fake_opencode(&core);
    let mut owner = rules_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let open = Account::register(&core, &mut owner, "opencode", client, false).await;
    configure_opencode(&open, unknown_cost::MODEL);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&open, None)],
        &[],
        false,
    );

    let paused = holds::hold(&core, &pair.project, &pair.first).await;
    let view = preview(&mut owner, &pair.project).await;
    assert_eq!(shown_route(&view, &open)["consent"], "required", "{view}");
    assert_eq!(view["kinds"]["standing"]["state"], "blocked", "{view}");
    holds::lift(&core, &pair.project, &paused).await;

    pair.first.reading(&core, 100, now() + 3_600_000);
    let view = preview(&mut owner, &pair.project).await;
    assert_eq!(shown_route(&view, &open)["consent"], "required", "{view}");
    assert_eq!(view["kinds"]["standing"]["state"], "blocked", "{view}");

    pair.first.reading(&core, 20, now() + 3_600_000);
    under_lock(&core, || {
        assert_eq!(core.db().execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out') WHERE id = ?1",
            [&pair.first.id],
        ).unwrap(), 1);
    });
    let view = preview(&mut owner, &pair.project).await;
    assert_eq!(shown_route(&view, &open)["consent"], "required", "{view}");
    assert_eq!(view["kinds"]["standing"]["state"], "blocked", "{view}");
    assert_eq!(servers.load(Ordering::SeqCst), 0);
    assert!(launches.try_recv().is_err());

    plan(&core, &pair.project, &[(&open, None)], &[], false);
    let view = preview(&mut owner, &pair.project).await;
    assert_eq!(
        shown_route(&view, &open)["consent"],
        "sole_program",
        "{view}"
    );
    assert_eq!(
        view["kinds"]["standing"]["first"]["account_id"], open.id,
        "{view}"
    );
    assert_eq!(
        servers.load(Ordering::SeqCst),
        0,
        "preview started the client"
    );
}
