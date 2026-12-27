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
    owner
        .mutation("terminal.create", args, Uuid::now_v7())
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
    let core = Core::start(FakeContainment::Cgroup);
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
    let restarted = owner
        .mutation(
            "terminal.respawn",
            json!({"terminal_id":id,"expect_generation":1}),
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
    let selected = Account::register(&core, &mut owner, "isolated", client, false).await;
    let path_program = core.root.path().join("bin/opencode");
    let old = stand_in(&core, path_program.clone(), "1.4.0\n");

    let detect = |response: &Value| {
        ok(response)["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|info| info["client"] == "open_code2")
            .unwrap()
            .clone()
    };
    let found = detect(&owner.req("account.detect", json!({})).await);
    assert_eq!(found["installed"], false, "{found}");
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
    let competing = stand_in(&core, path_program, "opencode v2.4.1\n");
    let found = detect(&owner.req("account.detect", json!({})).await);
    assert_eq!(found["installed"], true, "{found}");
    assert_eq!(found["program"], vendor.to_str().unwrap(), "{found}");
    let response = start(&mut owner, &project, client, &selected.id, Some(MODEL)).await;
    own_tab(&response, &selected);
    vendor_launch.recv_timeout(BOUND).unwrap();
    assert!(competing.try_recv().is_err());
}
