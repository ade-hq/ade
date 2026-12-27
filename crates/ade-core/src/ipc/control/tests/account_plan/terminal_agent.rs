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
    client: AccountClient,
    name: &str,
) -> mpsc::Receiver<(Environment, Vec<String>)> {
    let program = core.root.path().join("bin").join(name);
    fs::write(&program, "").unwrap();
    let (send, received) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                let version = match client {
                    AccountClient::OpenCode2 => "opencode v2.5.1\n",
                    AccountClient::ClaudeCode => "2.1.341 (Claude Code)\n",
                    AccountClient::Codex => "codex-cli 0.122.0\n",
                    AccountClient::QwenCode => "0.16.0\n",
                    AccountClient::Antigravity => unreachable!(),
                };
                ctx.write_out(version.as_bytes()).unwrap();
            } else if args.is_empty() || args.first().is_some_and(|arg| arg == "--model") {
                send.send((ctx.environment().clone(), args)).unwrap();
            }
        }),
    );
    received
}

fn own_tab(response: &Value, account: &Account) -> Value {
    let terminal = &ok(response)["terminal"];
    assert!(terminal["agent"].is_null(), "{terminal}");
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
    for (client, home_variable) in [
        (AccountClient::ClaudeCode, "CLAUDE_CONFIG_DIR"),
        (AccountClient::Codex, "CODEX_HOME"),
        (AccountClient::QwenCode, "QWEN_HOME"),
    ] {
        let launches = stand_in(&core, client, client.program());
        let first_name = format!("{}-first", client.program());
        let selected_name = format!("{}-selected", client.program());
        let fallback = Account::register(&core, &mut owner, &first_name, client, false).await;
        let selected = Account::register(&core, &mut owner, &selected_name, client, false).await;
        if client != AccountClient::QwenCode {
            fallback.reading(&core, 30, now() + FIVE_HOURS);
            selected.reading(&core, 30, now() + FIVE_HOURS);
        }
        own_tab(
            &start(&mut owner, &project, client, &selected.id, None).await,
            &selected,
        );
        let (env, args) = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(
            env.get(OsStr::new(home_variable)),
            Some(selected.home.as_os_str())
        );
        assert!(args.is_empty());

        if client == AccountClient::ClaudeCode {
            selected.reading(&core, 100, now() + FIVE_HOURS);
            let refused = start(&mut owner, &project, client, &selected.id, None).await;
            assert_eq!(
                refused["error"]["details"]["reason"], "vendor_limit_reached",
                "{refused}"
            );
            assert!(launches.try_recv().is_err());
        }
    }
    let (selected, _, launches) = agy(&core, &mut owner).await;
    own_tab(
        &start(&mut owner, &project, selected.client, &selected.id, None).await,
        &selected,
    );
    launches.recv_timeout(BOUND).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_separate_opencode_tab_requires_its_model_and_reuses_its_account() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let client = AccountClient::OpenCode2;
    let launches = stand_in(&core, client, "opencode");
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
        refused["error"]["details"]["pointer"], "/args/agent/model",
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
