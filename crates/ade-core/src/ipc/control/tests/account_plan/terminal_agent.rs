//! Account-bound tabs through the owner IPC with stand-in client processes.

use super::{failed_answers::agy, unknown_cost::MODEL, *};

async fn owner(core: &Core) -> Client {
    drop(core.owner().await);
    let features = [FEATURES, &["terminal_agent_launch"]].concat();
    let (client, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("terminal_agent_launch"))
    );
    client
}

async fn start(
    owner: &mut Client,
    project: &str,
    client: AccountClient,
    account: &str,
    model: Option<&str>,
) -> Value {
    let mut args = json!({
        "cwd": {"kind":"project", "project_id": project},
        "agent": {"client": client, "account_id": account},
    });
    if let Some(model) = model {
        args["agent"]["model"] = json!(model);
    }
    if let Some(terms) = terms(owner, project, client, account).await {
        args["agent"]["terms"] = terms;
    }
    owner
        .mutation("terminal.create", args, Uuid::now_v7())
        .await
}

async fn terms(
    owner: &mut Client,
    project: &str,
    client: AccountClient,
    account: &str,
) -> Option<Value> {
    owner
        .req(
            "account.resolve",
            json!({
                "project_id":project, "client":client, "account_id":account,
                "terminal_cwd":{"kind":"project", "project_id":project},
            }),
        )
        .await["result"]
        .get("terminal_terms")
        .cloned()
}

fn restart_with_environment(core: &mut Core, entries: &[(&str, &str)]) {
    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let mut platform = core.machine.another_instance();
    let mut env = platform.shells.base_environment(false).unwrap().env;
    for (name, value) in entries {
        env.set(*name, *value);
    }
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        git: Some((bin.join("git"), env)),
        refresh_pause: None,
    });
    let (service, thread) = Core::serve(
        platform,
        &bin,
        core.program_files.as_deref(),
        core.without_program_files,
        None,
    );
    core.service = service;
    core.thread = Some(thread);
}

async fn start_role(owner: &mut Client, project: &str, account: &Account, key: &str) -> Value {
    owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":key,"title":key},
                "client":account.client, "account_id":account.id, "cwd":{"kind":"project"},
                "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await
}

fn stand_in(
    core: &Core,
    program: PathBuf,
    version: &'static str,
) -> mpsc::Receiver<(Environment, Vec<String>)> {
    fs::write(&program, "").unwrap();
    let (send, received) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(version.as_bytes()).unwrap();
            } else if ctx
                .environment()
                .get(OsStr::new("ADE_TERMINAL_ID"))
                .is_some()
            {
                send.send((ctx.environment().clone(), args)).unwrap();
            }
        }),
    );
    received
}

fn own_tab(response: &Value, account: &Account) -> Value {
    let terminal = &ok(response)["terminal"];
    assert!(terminal["agent"].is_null(), "{terminal}");
    assert_eq!(terminal["agent_tab"], true, "{terminal}");
    assert_eq!(
        terminal["accounts"],
        json!([{"client":account.client,"account_id":account.id,"resolved_by":"explicit"}]),
        "{terminal}"
    );
    terminal.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_and_codex_subscription_roles_and_tabs_remove_the_shell_key() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    restart_with_environment(
        &mut core,
        &[
            ("ANTHROPIC_API_KEY", "fixture-placeholder"),
            ("CODEX_API_KEY", "fixture-placeholder"),
        ],
    );
    let mut owner = owner(&core).await;
    let project = core.project("team");
    for (client, version, variable, key, method) in [
        (
            AccountClient::ClaudeCode,
            "2.1.341 (Claude Code)\n",
            "ANTHROPIC_API_KEY",
            "claude",
            "claude.ai",
        ),
        (
            AccountClient::Codex,
            "codex-cli 0.177.0\n",
            "CODEX_API_KEY",
            "codex",
            "chatgpt",
        ),
    ] {
        let launches = stand_in(
            &core,
            core.root.path().join("bin").join(client.program()),
            version,
        );
        let account = Account::register(&core, &mut owner, key, client, false).await;
        assert_eq!(
            core.db().execute(
                "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in', '$.method', ?1, '$.checked_at', ?2) WHERE id = ?3",
                params![method, timestamp(now()), account.id],
            ).unwrap(),
            1
        );
        account.reading(&core, 20, now() + FIVE_HOURS);
        let preview = terms(&mut owner, &project, client, &account.id)
            .await
            .unwrap();
        assert!(preview["route"].is_null(), "{preview}");
        assert_eq!(preview["payer"], "subscription", "{preview}");
        own_tab(
            &start(&mut owner, &project, client, &account.id, None).await,
            &account,
        );
        let (terminal_env, _) = launches.recv_timeout(BOUND).unwrap();
        assert!(terminal_env.get(OsStr::new(variable)).is_none());
        let role = start_role(&mut owner, &project, &account, key).await;
        assert_account(ok(&role), &account);
        let (role_env, _) = launches.recv_timeout(BOUND).unwrap();
        assert!(role_env.get(OsStr::new(variable)).is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qwen_subscription_roles_and_tabs_override_a_different_provider_in_settings() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::QwenCode;
    let launches = stand_in(&core, core.root.path().join("bin/qwen"), "0.16.0\n");
    let account = Account::register(&core, &mut owner, "qwen", client, false).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"security":{"auth":{"selectedType":"openai"}}}"#,
    )
    .unwrap();
    own_tab(
        &start(&mut owner, &project, client, &account.id, None).await,
        &account,
    );
    let tab = launches.recv_timeout(BOUND).unwrap();
    let role = start_role(&mut owner, &project, &account, "qwen").await;
    assert_account(ok(&role), &account);
    let role = launches.recv_timeout(BOUND).unwrap();
    for (environment, args) in [tab, role] {
        assert_eq!(
            environment.get(OsStr::new("QWEN_HOME")),
            Some(account.home.as_os_str())
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--auth-type", "qwen-subscription"]),
            "{args:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_subscription_roles_and_tabs_override_the_owner_payer() {
    use crate::agents::antigravity::KEY_AND_ADC_VARIABLES;

    let mut core = Core::start(FakeContainment::Cgroup);
    let entries: Vec<_> = KEY_AND_ADC_VARIABLES
        .iter()
        .map(|name| (*name, "fixture-placeholder"))
        .collect();
    restart_with_environment(&mut core, &entries);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"modelProvider":"other-provider"}"#,
    )
    .unwrap();
    let owner_home = core.service().platform.paths.home().to_owned();
    let cloud = owner_home.join(".gemini/config");
    fs::create_dir_all(&cloud).unwrap();
    fs::write(
        cloud.join("config.json"),
        r#"{"userSettings":{"enableAdc":true}}"#,
    )
    .unwrap();
    let program = core.root.path().join("bin/agy");
    let (send, launches) = mpsc::channel();
    let version = Arc::new(AtomicBool::new(true));
    let supported = version.clone();
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                let answer: &[u8] = if supported.load(Ordering::Acquire) {
                    b"1.5.32\n"
                } else {
                    b"1.0.0\n"
                };
                ctx.write_out(answer).unwrap();
            } else if ctx
                .environment()
                .get(OsStr::new("ADE_TERMINAL_ID"))
                .is_some()
            {
                let settings = args
                    .windows(2)
                    .find(|pair| pair[0] == "--settings")
                    .map(|pair| fs::read(&pair[1]));
                send.send((ctx.environment().clone(), settings)).unwrap();
            }
        }),
    );
    account.reading(&core, 20, now() + FIVE_HOURS);
    assert!(
        core.service()
            .observed_client_version(account.client)
            .is_none()
    );
    let preview = terms(&mut owner, &project, account.client, &account.id)
        .await
        .unwrap();
    assert_eq!(preview["payer"], "unknown", "{preview}");
    own_tab(
        &start(&mut owner, &project, account.client, &account.id, None).await,
        &account,
    );
    let tab = launches.recv_timeout(BOUND).unwrap();
    let role = start_role(&mut owner, &project, &account, "agy").await;
    assert_account(ok(&role), &account);
    let role = launches.recv_timeout(BOUND).unwrap();
    for (source, (environment, settings)) in [("tab", tab), ("role", role)] {
        for name in KEY_AND_ADC_VARIABLES {
            assert!(environment.get(OsStr::new(name)).is_none(), "{name}");
        }
        let settings = settings
            .unwrap_or_else(|| panic!("the {source} did not pass --settings"))
            .unwrap_or_else(|error| {
                panic!("the {source} settings could not be read at launch: {error}")
            });
        let settings: Value = serde_json::from_slice(&settings).unwrap();
        assert_eq!(settings["modelProvider"], "", "the {source} payer override");
    }
    version.store(false, Ordering::Release);
    let tab = owner
        .mutation(
            "terminal.create",
            json!({
                "cwd":{"kind":"project", "project_id":project},
                "agent":{"client":account.client,"account_id":account.id,"terms":preview},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(tab["error"]["details"]["reason"], "billing_route", "{tab}");
    let role = start_role(&mut owner, &project, &account, "agy-old").await;
    assert_eq!(
        role["error"]["details"]["reason"], "billing_route",
        "{role}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_tab_discloses_its_own_api_address_and_overage() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let address = "https://api.example.invalid/v1";
    restart_with_environment(&mut core, &[("OPENAI_BASE_URL", address)]);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::Codex;
    let launches = fake_codex(&core);
    let account = Account::register(&core, &mut owner, "codex", client, false).await;
    account.reading(&core, 20, now() + FIVE_HOURS);
    let updated = owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"possible"}),
        )
        .await;
    assert_eq!(ok(&updated)["account"]["overage"], "possible");
    let terms = terms(&mut owner, &project, client, &account.id)
        .await
        .unwrap();
    assert_eq!(
        terms,
        json!({
            "payer":"unknown", "overage":"possible", "route":{"kind":"way","variable":"OPENAI_BASE_URL"}
        })
    );
    own_tab(
        &start(&mut owner, &project, client, &account.id, None).await,
        &account,
    );
    let tab = launches.recv_timeout(BOUND).unwrap();
    let role = start_role(&mut owner, &project, &account, "codex").await;
    assert_account(ok(&role), &account);
    let role = launches.recv_timeout(BOUND).unwrap();
    for launch in [tab, role] {
        assert_eq!(
            launch.env.get(OsStr::new("OPENAI_BASE_URL")),
            Some(OsStr::new(address))
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_opens_separate_claude_codex_qwen_and_antigravity_tabs() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    for (client, home_variable, version) in [
        (
            AccountClient::ClaudeCode,
            "CLAUDE_CONFIG_DIR",
            "2.1.341 (Claude Code)\n",
        ),
        (AccountClient::Codex, "CODEX_HOME", "codex-cli 0.122.0\n"),
        (AccountClient::QwenCode, "QWEN_HOME", "0.16.0\n"),
    ] {
        let launches = stand_in(
            &core,
            core.root.path().join("bin").join(client.program()),
            version,
        );
        let first_name = format!("{}-first", client.program());
        let selected_name = format!("{}-selected", client.program());
        let fallback = Account::register(&core, &mut owner, &first_name, client, false).await;
        let selected = Account::register(&core, &mut owner, &selected_name, client, false).await;
        if client != AccountClient::QwenCode {
            fallback.reading(&core, 30, now() + FIVE_HOURS);
            selected.reading(&core, 30, now() + FIVE_HOURS);
        }
        let tab = own_tab(
            &start(&mut owner, &project, client, &selected.id, None).await,
            &selected,
        );
        let (env, _) = launches.recv_timeout(BOUND).unwrap_or_else(|error| {
            panic!("{} did not open its terminal: {error}", client.program())
        });
        assert_eq!(
            env.get(OsStr::new(home_variable)),
            Some(selected.home.as_os_str())
        );
        assert_eq!(tab["shell"]["args"], json!([]));
    }
    let (selected, _, launches) = agy(&core, &mut owner).await;
    own_tab(
        &start(&mut owner, &project, selected.client, &selected.id, None).await,
        &selected,
    );
    launches.recv_timeout(BOUND).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_tab_refuses_a_full_account_listed_in_the_project_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::ClaudeCode;
    let launches = stand_in(
        &core,
        core.root.path().join("bin").join(client.program()),
        "2.1.341 (Claude Code)\n",
    );
    let full = Account::register(&core, &mut owner, "full", client, false).await;
    full.reading(&core, 100, now() + FIVE_HOURS);
    plan(&core, &project, &[(&full, None)], &[], false);

    let refused = start(&mut owner, &project, client, &full.id, None).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "vendor_limit_reached",
        "{refused}"
    );
    assert!(launches.try_recv().is_err());
    let count: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM terminals", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_account_cannot_start_a_new_tab_or_restart_an_existing_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::ClaudeCode;
    let launches = stand_in(
        &core,
        core.root.path().join("bin/claude"),
        "2.1.341 (Claude Code)\n",
    );
    let selected = Account::register(&core, &mut owner, "held", client, false).await;
    selected.reading(&core, 30, now() + FIVE_HOURS);
    let other = Account::register(&core, &mut owner, "available", client, false).await;
    other.reading(&core, 30, now() + FIVE_HOURS);
    plan(
        &core,
        &project,
        &[(&selected, None), (&other, None)],
        &[],
        false,
    );
    let terms = terms(&mut owner, &project, client, &selected.id)
        .await
        .unwrap();
    let fresh = json!({
        "cwd":{"kind":"project", "project_id":project},
        "agent":{"client":client, "account_id":selected.id, "terms":terms},
    });
    let started = owner
        .mutation("terminal.create", fresh.clone(), Uuid::now_v7())
        .await;
    let tab = own_tab(&started, &selected);
    let id = tab["id"].as_str().unwrap();
    launches.recv_timeout(BOUND).unwrap();
    wait("the tab has exited", || {
        let state: String = core
            .db()
            .query_row("SELECT state FROM terminals WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        (state == "exited").then_some(())
    })
    .await;
    super::holds::hold(&core, &project, &selected).await;
    let refused = owner
        .mutation("terminal.create", fresh, Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "account_held",
        "{refused}"
    );
    let refused = owner
        .mutation(
            "terminal.respawn",
            json!({
                "terminal_id":id, "expect_generation":1, "agent_terms":terms,
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "account_held",
        "{refused}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_terminals_account_must_be_confirmed_again_when_its_settings_name_a_key() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::ClaudeCode;
    let launches = stand_in(
        &core,
        core.root.path().join("bin/claude"),
        "2.1.341 (Claude Code)\n",
    );
    let selected = Account::register(&core, &mut owner, "selected", client, false).await;
    selected.reading(&core, 30, now() + FIVE_HOURS);
    let old = terms(&mut owner, &project, client, &selected.id)
        .await
        .unwrap();
    assert_ne!(old["payer"], "key", "{old}");
    fs::write(
        selected.home.join("settings.json"),
        r#"{"apiKeyHelper":"test-helper"}"#,
    )
    .unwrap();
    let mut args = json!({
        "cwd":{"kind":"project", "project_id":project},
        "agent":{"client":client, "account_id":selected.id, "terms":old},
    });
    let refused = owner
        .mutation("terminal.create", args.clone(), Uuid::now_v7())
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "agent_launch_terms_changed", "{refused}");
    assert_eq!(details["account_id"], selected.id, "{details}");
    assert_eq!(details["terms"]["payer"], "key", "{details}");
    assert_eq!(
        details["terms"]["route"]["kind"], "key_command",
        "{details}"
    );
    assert!(launches.try_recv().is_err());
    assert_eq!(
        core.db()
            .query_row("SELECT COUNT(*) FROM terminals", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    args["agent"]["terms"] = details["terms"].clone();
    own_tab(
        &owner
            .mutation("terminal.create", args, Uuid::now_v7())
            .await,
        &selected,
    );
    let (env, _) = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(selected.home.as_os_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_project_plan_a_full_claude_account_starts_a_tab_and_a_role() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::ClaudeCode;
    let launches = stand_in(
        &core,
        core.root.path().join("bin").join(client.program()),
        "2.1.341 (Claude Code)\n",
    );
    let full = Account::register(&core, &mut owner, "full", client, false).await;
    full.reading(&core, 100, now() + FIVE_HOURS);

    let tab = own_tab(
        &start(&mut owner, &project, client, &full.id, None).await,
        &full,
    );
    let (env, _) = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        env.get(OsStr::new("ADE_TERMINAL_ID")),
        Some(OsStr::new(tab["id"].as_str().unwrap()))
    );

    let role = owner
        .mutation(
            "agent.start",
            json!({
                "project_id": project, "role": {"key":"worker","title":"Worker"},
                "client": client, "account_id": full.id,
                "cwd": {"kind":"project"}, "control": {"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_account(ok(&role), &full);
    let (env, _) = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        env.get(OsStr::new("ADE_TERMINAL_ID")),
        Some(OsStr::new(ok(&role)["terminal"]["id"].as_str().unwrap()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_separate_opencode_tab_requires_its_model_and_reuses_its_account() {
    let mut core = Core::start(FakeContainment::Cgroup);
    restart_with_environment(&mut core, &[("OPENCODE_CONFIG_CONTENT", " ")]);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::OpenCode2;
    let launches = stand_in(
        &core,
        core.root.path().join("bin/opencode"),
        "opencode v2.5.1\n",
    );
    if !client.definition().launch_available {
        let refused = start(&mut owner, &project, client, &project, Some(MODEL)).await;
        assert_eq!(
            refused["error"]["details"]["reason"], "qualification_pending",
            "{refused}"
        );
        assert!(launches.try_recv().is_err());
        return;
    }
    let selected = Account::register(&core, &mut owner, "isolated", client, false).await;
    let refused = start(&mut owner, &project, client, &selected.id, None).await;
    assert_eq!(
        refused["error"]["details"]["at"], "/args/agent/model",
        "{refused}"
    );
    assert!(launches.try_recv().is_err());
    let started = start(&mut owner, &project, client, &selected.id, Some(MODEL)).await;
    let tab = own_tab(&started, &selected);
    let check_launch = || {
        let (env, args) = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(args, ["--model", MODEL, "--standalone"]);
        assert_eq!(
            env.get(OsStr::new("XDG_CONFIG_HOME")),
            Some(selected.home.join("config").as_os_str())
        );
        let settings: Value = serde_json::from_str(
            env.get(OsStr::new("OPENCODE_CONFIG_CONTENT"))
                .unwrap()
                .to_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(settings["model"], MODEL);
    };
    check_launch();
    let id = tab["id"].as_str().unwrap();
    wait("the separate client exited", || {
        let state: String = core
            .db()
            .query_row("SELECT state FROM terminals WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        (state == "exited").then_some(())
    })
    .await;
    let confirmed_terms = terms(&mut owner, &project, selected.client, &selected.id)
        .await
        .unwrap();
    let restarted = owner
        .mutation(
            "terminal.respawn",
            json!({"terminal_id":id,"expect_generation":1,"agent_terms":confirmed_terms}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(own_tab(&restarted, &selected)["generation"], 2);
    check_launch();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_one_on_path_is_unavailable_and_the_vendor_install_takes_precedence() {
    if std::env::consts::OS != "linux" {
        eprintln!("OpenCode 2 vendor-path launch is Linux-only; no client was started.");
        return;
    }

    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::OpenCode2;
    let absent = opencode_info(
        &owner
            .req("account.detect", json!({"launch_versions":true}))
            .await,
    );
    assert_eq!(absent["installed"], false, "{absent}");
    assert!(absent["launch_version_status"].is_null(), "{absent}");
    let selected = Account::register(&core, &mut owner, "isolated", client, false).await;
    let path_program = core.root.path().join("bin/opencode");
    let old = stand_in(&core, path_program.clone(), "1.4.0\n");
    let ordinary = opencode_info(&owner.req("account.detect", json!({})).await);
    assert_eq!(ordinary["installed"], false, "{ordinary}");
    assert_eq!(ordinary["program"], json!(path_program), "{ordinary}");
    assert_eq!(ordinary["launch_version_status"], "checking", "{ordinary}");
    let found = opencode_detection(&mut owner, "unsupported").await;
    assert_eq!(found["installed"], false, "{found}");
    assert_eq!(found["program"], json!(path_program), "{found}");
    assert_eq!(found["version"], "1.4.0", "{found}");
    let refused = start(&mut owner, &project, client, &selected.id, Some(MODEL)).await;
    assert_eq!(
        refused["error"]["code"], "client_not_installed",
        "{refused}"
    );
    assert!(old.try_recv().is_err());

    let vendor = core
        .service()
        .platform
        .paths
        .home()
        .join(".local/bin/opencode2");
    fs::create_dir_all(vendor.parent().unwrap()).unwrap();
    let vendor_launch = stand_in(&core, vendor.clone(), "opencode v2.5.1\n");
    let chmod = std::process::Command::new("chmod")
        .arg("700")
        .arg(&vendor)
        .status()
        .unwrap();
    assert!(chmod.success(), "could not make the stand-in executable");
    let found = opencode_detection(&mut owner, "supported").await;
    assert_eq!(found["program"], json!(vendor), "{found}");
    let competing = stand_in(&core, path_program, "opencode v2.4.1\n");
    let found = opencode_detection(&mut owner, "supported").await;
    assert_eq!(found["installed"], true, "{found}");
    assert_eq!(found["program"], vendor.to_str().unwrap(), "{found}");
    let response = start(&mut owner, &project, client, &selected.id, Some(MODEL)).await;
    own_tab(&response, &selected);
    vendor_launch.recv_timeout(BOUND).unwrap();
    assert!(competing.try_recv().is_err());
}

fn opencode_info(response: &Value) -> Value {
    ok(response)["clients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|info| info["client"] == "open_code2")
        .unwrap()
        .clone()
}

async fn opencode_detection(owner: &mut Client, version_status: &str) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let response = owner
            .req("account.detect", json!({"launch_versions":true}))
            .await;
        let found = opencode_info(&response);
        if found["launch_version_status"] == version_status {
            return found;
        }
        assert!(
            Instant::now() < until,
            "waiting for {version_status}: {found}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_opencode_with_no_version_reply_is_installed_but_unverified() {
    if std::env::consts::OS != "linux" {
        eprintln!("OpenCode 2 version qualification is Linux-only; no client was started.");
        return;
    }
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    let program = core.root.path().join("bin/opencode2");
    let _launches = stand_in(&core, program.clone(), "opencode v2.5.1\n");
    assert_eq!(
        opencode_detection(&mut owner, "supported").await["version"],
        "2.5.1"
    );
    let _replacement = stand_in(&core, program.clone(), "");
    fs::write(&program, "replacement").unwrap();
    let found = opencode_detection(&mut owner, "unknown").await;
    assert_eq!(found["installed"], true, "{found}");
    assert_eq!(found["program"], json!(program), "{found}");
    assert!(found["version"].is_null(), "{found}");
}
