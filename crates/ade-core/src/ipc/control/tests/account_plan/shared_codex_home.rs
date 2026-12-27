//! A Codex account with its own history location and unused provider profiles.

use super::*;

const MODEL: &str = "gpt-6.2-sol";
const CATALOGUE: &str = "model_catalog_json = 'fixture-models.json'";

fn write_config(account: &Account, extra: &str) {
    fs::write(
        account.home.join("config.toml"),
        format!(
            "sqlite_home = 'shared-state'\n{extra}\n\
             [model_providers.local-ollama]\n\
             name = 'Local Ollama'\n\
             base_url = 'http://localhost:11434/v1'\n\
             wire_api = 'responses'\n\
             [profiles.local]\n\
             model_provider = 'local-ollama'\n"
        ),
    )
    .unwrap();
}

async fn planned_start(owner: &mut Client, project: &str) -> Value {
    owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"Worker"},
                "client":"codex","model":MODEL,"effort":"high",
                "cwd":{"kind":"project"},"control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_can_use_a_subscription_with_a_shared_sqlite_home() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "shared", AccountClient::Codex, false).await;
    let project = core.project("team");
    account.catalogue(&[MODEL]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], false);
    write_config(&account, CATALOGUE);

    let response = planned_start(&mut owner, &project).await;
    assert_eq!(
        response["ok"], true,
        "shared SQLite home refused: {response}"
    );
    assert_account(ok(&response), &account);
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(account.home.as_os_str())
    );
    assert_model(&launch, MODEL);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_codex_catalogue_is_read_when_two_paths_reach_the_same_launcher() {
    let core = Core::start(FakeContainment::Cgroup);
    let _launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "shared", AccountClient::Codex, false).await;
    write_config(&account, "");
    core.db()
        .execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in', \
             '$.method', 'chatgpt') WHERE id = ?1",
            [&account.id],
        )
        .unwrap();
    fs::write(
        account.home.join("models_cache.json"),
        json!({
            "client_version":"0.177.0","identity":"fixture-model-cache","fetched_at":timestamp(now()),
            "models":[{"slug":MODEL,"visibility":"list","supported_reasoning_levels":[{"effort":"high"}]}]
        })
        .to_string(),
    )
    .unwrap();

    let service = core.service();
    ade_platform::fake::set_unix_mode(&core.root.path().join("bin/codex"), 0o755);
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let program =
        crate::clients::start::find(&service.platform, AccountClient::Codex, &env).unwrap();
    #[cfg(unix)]
    let alias = {
        let link = program.with_file_name("chosen-codex");
        ade_platform::fake::fixture_file_symlink(&program, &link).unwrap();
        link
    };
    #[cfg(windows)]
    let alias = program.with_file_name("CODEX");
    assert_ne!(program, alias);
    let paths = &service.platform.paths;
    assert_eq!(
        paths.file_id(&program).unwrap(),
        paths.file_id(&alias).unwrap()
    );

    let (mut picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let args = json!({"client":"codex","account_id":account.id});
    let baseline = picker.req("account.model_options", args.clone()).await;
    assert_eq!(
        ok(&baseline)["models"][0]["id"],
        MODEL,
        "PATH catalogue: {baseline}"
    );
    service
        .ui_preference("codex_launcher", None, Some(json!(alias)))
        .unwrap();
    assert_eq!(service.preferred_codex_launcher(), Some(alias));

    let chosen = picker.req("account.model_options", args).await;
    assert_eq!(
        ok(&chosen)["models"][0]["id"],
        MODEL,
        "the same launcher's catalogue: {chosen}"
    );
}
