//! Whether a client would ask, said before a start (adapters.md 2.1.3).
use super::{role_profile::start_args, *};

const ASK: &str = "agent.client_prompts";
/// Stands in the settings beside the mode and must not leave the core.
const MARK: &str = "marker-7f1c";

fn no_prompts(account: &Account) {
    let settings = json!({
        "permissions": {"defaultMode": "bypassPermissions", "allow": [format!("Bash({MARK})")]},
        "env": {"TOKEN": MARK},
    });
    fs::write(account.home.join("settings.json"), settings.to_string()).unwrap();
}

/// A core on a machine where the client can be asked for its version: that happens in the person's
/// home, which the fixture lacks.
fn start() -> Core {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    fs::create_dir_all(core.service().platform.paths.home()).unwrap();
    core
}

async fn prompts(owner: &mut Client, args: Value) -> Value {
    let response = owner.req(ASK, args).await;
    let told = ok(&response);
    assert_eq!(told.as_object().unwrap().len(), 1, "{response}");
    told["prompts"].clone()
}

/// Everything that a start writes about its account.
fn choices(core: &Core) -> [i64; 3] {
    ["pick_history", "pick_holds", "role_accounts"].map(|table| {
        core.db()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_is_of_the_account_that_the_start_would_take() {
    let core = start();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    no_prompts(&pair.first);
    let new = |more: Value| {
        let mut args = json!({"client":"claude_code","project_id":pair.project});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        args
    };
    let before = choices(&core);

    // The plan's first account, then the one the person names.
    assert_eq!(prompts(&mut owner, new(json!({}))).await, "does_not_ask");
    let second = json!({"account_id":pair.second.id,"cwd":{"kind":"project"}});
    assert_eq!(prompts(&mut owner, new(second.clone())).await, "reviews");
    // The file is read again each time.
    no_prompts(&pair.second);
    assert_eq!(
        prompts(&mut owner, new(second.clone())).await,
        "does_not_ask"
    );
    fs::write(pair.second.home.join("settings.json"), "{").unwrap();
    assert_eq!(prompts(&mut owner, new(second)).await, "unknown");
    // No start is possible there, so there is no answer.
    let missing = json!({"account_id":Uuid::now_v7()});
    assert_eq!(prompts(&mut owner, new(missing)).await, "unknown");

    assert_no_launch(&core);
    assert_eq!(choices(&core), before);

    // A role answers for its own account, not for the one that the project's next role would take.
    fs::write(pair.second.home.join("settings.json"), "{}").unwrap();
    let mut args = start_args(&pair, "worker");
    args["account_id"] = json!(pair.second.id);
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&response), &pair.second);
    let role = ok(&response)["role"]["id"].clone();
    last_launch(&core);
    let before = choices(&core);
    let its = new(json!({"role_id":role}));
    assert_eq!(prompts(&mut owner, its.clone()).await, "reviews");
    assert_eq!(prompts(&mut owner, new(json!({}))).await, "does_not_ask");
    no_prompts(&pair.second);
    fs::write(pair.first.home.join("settings.json"), "{}").unwrap();
    assert_eq!(prompts(&mut owner, its).await, "does_not_ask");
    assert_eq!(prompts(&mut owner, new(json!({}))).await, "reviews");
    assert_eq!(choices(&core), before);

    let told = format!("{:?}", core.trace.0.lock().unwrap());
    assert!(!told.contains(MARK));
    assert!(!told.contains("bypassPermissions"));
    assert!(!told.contains("settings.json"));
}

/// A resume names the rights of the person's settings, so they decide there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_role_with_a_session_is_told_what_its_settings_say() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let config = account.home.join("config.toml");
    let kept = fs::read_to_string(&config).unwrap_or_default();
    fs::write(config, format!("approval_policy = \"never\"\n{kept}")).unwrap();
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let launch = launches.recv_timeout(BOUND).unwrap();

    let new = json!({"client":"codex","project_id":project,"account_id":account.id});
    let mut its = new.clone();
    its["role_id"] = started["role"]["id"].clone();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, &started["terminal"], &launch, false).await;
    wait("the session of the role", || {
        (adapter(&core, &started["terminal"])?["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    assert_eq!(prompts(&mut owner, its).await, "does_not_ask");
    assert_eq!(prompts(&mut owner, new).await, "does_not_ask");
}

/// Event: the person chose another Codex in ADE than the older one that PATH reaches first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_version_is_of_the_codex_that_a_start_takes() {
    let core = start();
    let _launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex").await;
    let args = json!({"client":"codex","project_id":project,"account_id":account.id});
    // PATH's 0.177.0 is older than the rule for a file that says nothing.
    assert_eq!(prompts(&mut owner, args.clone()).await, "unknown");

    let folder = core.root.path().canonicalize().unwrap().join("chosen");
    fs::create_dir(&folder).unwrap();
    let chosen = folder.join("codex");
    fs::write(&chosen, "fixture Codex executable").unwrap();
    ade_platform::fake::set_unix_mode(&chosen, 0o755);
    core.machine.register_program(
        chosen.clone(),
        Arc::new(|ctx: ProcCtx, args| {
            assert_eq!(args, ["--version"]);
            ctx.write_out(b"codex-cli 0.180.0\n").unwrap();
        }),
    );
    let choice = Some(json!(chosen));
    core.service()
        .ui_preference("codex_launcher", None, choice)
        .unwrap();
    assert_eq!(prompts(&mut owner, args).await, "reviews");
}

/// Event: a role that looks for an account to work on without prompts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_learns_whether_a_client_asks() {
    let core = start();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut callers = Vec::new();
    for key in ["pm", "lead", "worker"] {
        let (_, process) = core
            .launch(&mut owner, &pair.project, &pair.first.id, key, key)
            .await;
        callers.push(core.capability(&process).await.0);
    }
    let outside = json!({"scheme":"cli-approval"});
    callers.push(core.hello(core.owner_pid, Some(outside), FEATURES).await.0);
    let args = json!({"client":"claude_code","project_id":pair.project});
    for caller in &mut callers {
        reason(&caller.req(ASK, args.clone()).await, "owner_only");
    }
    assert_eq!(prompts(&mut owner, args).await, "reviews");
}
