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

pub(super) fn put_thread(database: &Path, session: &str, provider: &str) {
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute_batch("CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT)")
        .unwrap();
    db.execute("INSERT INTO threads VALUES (?1, ?2)", [session, provider])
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

async fn refused_payer(config: &str, overage: &str, reason: &str) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "shared", AccountClient::Codex, false).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":overage}),
        )
        .await);
    let project = core.project("team");
    account.catalogue(&[MODEL]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], false);
    write_config(&account, &format!("{CATALOGUE}\n{config}"));

    let response = planned_start(&mut owner, &project).await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    let candidates = response["error"]["details"]["candidates"]
        .as_array()
        .unwrap();
    assert!(
        candidates.iter().any(|row| row["account_id"] == account.id
            && row["reasons"].as_array().unwrap().contains(&json!(reason))),
        "{reason}: {response}"
    );
    assert!(launches.try_recv().is_err());
}

async fn claude_at_its_limit(
    core: &Core,
    owner: &mut Client,
) -> (String, Value, Launch, Client, Account) {
    let project = core.project("team");
    pack_git(core, true);
    let source = Account::register(core, owner, "claude", AccountClient::ClaudeCode, false).await;
    source.reading(core, 20, now() + FIVE_HOURS);
    super::all_accounts::works_on_all(core, &project);
    core.service().pty.test_queue_turn_gates();

    let started = ok(&start(owner, &project, "worker").await).clone();
    assert_account(&started, &source);
    let launch = last_launch(core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(core, terminal, &launch, false).await;
    idle(core, &mut peer, terminal, &launch).await;

    // The all-accounts plan includes the second subscription as soon as it is connected.
    let target = Account::register(core, owner, "codex", AccountClient::Codex, false).await;
    target.catalogue(&[MODEL]);
    write_config(&target, CATALOGUE);
    target.reading(core, 20, now() + FIVE_HOURS);
    source.reading(core, 100, now() + FIVE_HOURS);
    (project, started, launch, peer, target)
}

async fn handover_preview(core: &Core, project: &str, started: &Value) -> Value {
    let mut picker = directory_test_picker(core).await;
    ok(&picker
        .req(
            "account.plan.preview",
            json!({"project_id":project,"role_id":started["role"]["id"]}),
        )
        .await)
    .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_claude_role_hands_over_to_codex_with_sqlite_home() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, started, first, _peer, target) = claude_at_its_limit(&core, &mut owner).await;

    check_gates(&core, &project);
    let launch = launches
        .recv_timeout(BOUND)
        .expect("the full Claude role must launch its Codex handover");
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
    assert_model(&launch, MODEL);
    assert_ne!(launch.session, first.session);
    assert!(
        launch
            .args
            .iter()
            .all(|arg| arg != "resume" && arg != "--resume")
    );
    let terminal = json!({"id":started["terminal"]["id"],"generation":2});
    prove_codex(&core, &terminal, &launch, false).await;
    assert_eq!(
        wait("the Codex handover", || finished_handover(&core, &started)).await,
        ("other_client".into(), 1)
    );

    let response = handover_preview(&core, &project, &started).await;
    assert_eq!(response["active"]["client"], "codex", "{response}");
    assert_eq!(response["active"]["account_id"], target.id, "{response}");
    assert!(launches.try_recv().is_err(), "Codex started twice");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_claude_roles_preview_offers_a_codex_handover_with_sqlite_home() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, started, _first, _peer, target) = claude_at_its_limit(&core, &mut owner).await;

    let response = handover_preview(&core, &project, &started).await;
    assert_eq!(
        response["next"]["account_id"], target.id,
        "the preview must offer the Codex handover: {response}"
    );
    assert_eq!(response["next"]["transition"], "handover", "{response}");
    assert!(launches.try_recv().is_err(), "the preview launched Codex");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_refuses_a_key_in_the_home_with_a_shared_sqlite_database() {
    refused_payer("forced_login_method = 'api'", "none", "billing_unverified").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_refuses_another_address_in_the_home_with_a_shared_sqlite_database() {
    refused_payer(
        "openai_base_url = 'https://billing-fixture.invalid/v1'",
        "none",
        "billing_unverified",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_refuses_another_provider_in_the_home_with_a_shared_sqlite_database() {
    refused_payer(
        "model_provider = 'local-ollama'",
        "none",
        "billing_unverified",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_refuses_a_selected_profile_beside_sqlite_home() {
    refused_payer("profile = 'local'", "none", "billing_unverified").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_refuses_unchecked_overage_in_the_home_with_a_shared_sqlite_database() {
    refused_payer("", "unknown", "metered").await;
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

async fn vendor_catalogue(core: &Core, owner: &mut Client) -> Account {
    let account = Account::register(core, owner, "shared", AccountClient::Codex, false).await;
    write_config(&account, "");
    core.db()
        .execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in', \
             '$.method', 'chatgpt', '$.plan', 'plus') WHERE id = ?1",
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
    account
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_codex_catalogue_is_read_when_two_paths_reach_the_same_launcher() {
    let core = Core::start(FakeContainment::Cgroup);
    let _launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = vendor_catalogue(&core, &mut owner).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_path_catalogue_does_not_prove_a_different_codex_with_the_same_name() {
    let core = Core::start(FakeContainment::Cgroup);
    let _launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = vendor_catalogue(&core, &mut owner).await;
    let service = core.service();
    let on_path = core.root.path().join("bin/codex");
    let other = core.root.path().join("another/codex");
    fs::create_dir(other.parent().unwrap()).unwrap();
    fs::write(&other, "different Codex executable").unwrap();
    ade_platform::fake::set_unix_mode(&on_path, 0o755);
    ade_platform::fake::set_unix_mode(&other, 0o755);
    let paths = &service.platform.paths;
    assert_ne!(
        paths.file_id(&on_path).unwrap(),
        paths.file_id(&other).unwrap()
    );

    let (mut picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let args = json!({"client":"codex","account_id":account.id});
    let baseline = picker.req("account.model_options", args.clone()).await;
    assert_eq!(ok(&baseline)["models"][0]["id"], MODEL, "{baseline}");
    service
        .ui_preference("codex_launcher", None, Some(json!(other)))
        .unwrap();
    assert_eq!(service.preferred_codex_launcher(), Some(other));

    let chosen = picker.req("account.model_options", args).await;
    let chosen = ok(&chosen);
    assert_eq!(chosen["catalog"]["error"], "unsupported", "{chosen}");
    assert_eq!(chosen["models"], json!([]), "{chosen}");
}

fn codex_behind_a_path_wrapper(
    core: &Core,
) -> (PathBuf, mpsc::Receiver<Launch>, mpsc::Receiver<Launch>) {
    use crate::homes::codex_process::{Shape, platform_package, shape};

    let launches = fake_codex(core);
    let wrapper = core.root.path().join("bin/codex");
    let (platform, triple) = platform_package().expect("Codex's platform package");
    let package = core.root.path().join("node_modules/@openai/codex");
    let launcher = package.join("bin/codex.js");
    core.machine.move_program(&wrapper, &launcher);
    fs::write(&launcher, "#!/usr/bin/env node\n").unwrap();
    fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
    let native = package
        .join("node_modules")
        .join(platform)
        .join("vendor")
        .join(triple)
        .join("bin")
        .join(if cfg!(windows) { "codex.exe" } else { "codex" });
    fs::create_dir_all(native.parent().unwrap()).unwrap();
    fs::write(&native, "fixture native Codex executable").unwrap();
    assert!(matches!(shape(&launcher), Shape::NpmLauncher(_)));

    // The fake process table supplies the answers. The files give each launcher its real shape.
    let wrapper_launches = fake_codex_at_version(core, "0.176.0", |_, _| {}, |_, _| {});
    fs::write(&wrapper, "#!/bin/sh\n").unwrap();
    ade_platform::fake::set_unix_mode(&wrapper, 0o755);
    assert_eq!(shape(&wrapper), Shape::Unresolved);
    (launcher, launches, wrapper_launches)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_picks_codex_from_the_selected_npm_launchers_catalogue() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launcher, launches, wrapper_launches) = codex_behind_a_path_wrapper(&core);
    let mut owner = core.owner().await;
    let account = vendor_catalogue(&core, &mut owner).await;
    let project = core.project("team");
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], false);
    let service = core.service();
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let on_path =
        crate::clients::start::find(&service.platform, AccountClient::Codex, &env).unwrap();
    assert_eq!(
        fs::canonicalize(on_path).unwrap(),
        fs::canonicalize(core.root.path().join("bin/codex")).unwrap()
    );
    service
        .ui_preference("codex_launcher", None, Some(json!(launcher)))
        .unwrap();
    assert_eq!(
        service
            .preferred_codex_launcher()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(launcher).unwrap())
    );

    let response = planned_start(&mut owner, &project).await;
    assert_eq!(
        response["ok"], true,
        "the plan did not pick the account from the selected Codex launcher's catalogue: {response}"
    );
    assert_account(ok(&response), &account);
    let launch = launches
        .recv_timeout(BOUND)
        .expect("the selected npm launcher did not start Codex");
    assert_model(&launch, MODEL);
    assert!(
        wrapper_launches.try_recv().is_err(),
        "the PATH wrapper started"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_selected_codex_does_not_accept_a_cache_of_the_path_wrappers_version() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launcher, launches, wrapper_launches) = codex_behind_a_path_wrapper(&core);
    let mut owner = core.owner().await;
    let account = vendor_catalogue(&core, &mut owner).await;
    let cache = account.home.join("models_cache.json");
    let mut document: Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    document["client_version"] = json!("0.176.0");
    fs::write(&cache, document.to_string()).unwrap();
    core.service()
        .ui_preference("codex_launcher", None, Some(json!(launcher)))
        .unwrap();

    let (mut picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let answer = picker
        .req(
            "account.model_options",
            json!({"client":"codex","account_id":account.id}),
        )
        .await;
    let options = ok(&answer);
    assert_eq!(options["catalog"]["error"], "unsupported", "{options}");
    assert_eq!(options["models"], json!([]), "{options}");
    assert!(launches.try_recv().is_err());
    assert!(wrapper_launches.try_recv().is_err());
}

async fn stopped_session(
    core: &Core,
    owner: &mut Client,
    launches: &mpsc::Receiver<Launch>,
    account: &Account,
    project: &str,
) -> (Client, Value, String) {
    let seat = Account::register(core, owner, "seat", AccountClient::ClaudeCode, false).await;
    seat.reading(core, 20, now() + FIVE_HOURS);
    account.catalogue(&[MODEL]);
    account.reading(core, 20, now() + FIVE_HOURS);
    plan(core, project, &[(account, None), (&seat, None)], &[], false);
    let (_, process) = core.launch(owner, project, &seat.id, "pm", "pm").await;
    let (mut pm, _) = core.capability(&process).await;

    core.service().pty.test_queue_turn_gates();
    let started = planned_start(owner, project).await;
    let started = ok(&started);
    assert_account(started, account);
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(account, &launch);
    let terminal = &started["terminal"];
    prove_codex(core, terminal, &launch, false).await;
    wait("the Codex session is resumable", || {
        (adapter(core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    codex_notify(owner, terminal, &launch.session).await;
    ok(&pm
        .mutation("agent.stop", stop(started), Uuid::now_v7())
        .await);
    let mut args = stop(started);
    args["session"] = json!("resume");
    args["by_plan"] = json!(true);
    (pm, args, launch.session)
}

async fn assert_named_payer_question(pm: &mut Client, mut args: Value, account: &Account) {
    args.as_object_mut().unwrap().remove("by_plan");
    args["account_id"] = json!(account.id);
    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        response["error"]["code"], "approval_required",
        "a named continuation must ask about the payer: {response}"
    );
    assert_eq!(
        response["error"]["details"]["reasons"],
        json!(["payer_unknown"]),
        "{response}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_codex_home_uses_its_configured_sqlite_payer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::in_the_default_folder(&core, &mut owner, AccountClient::Codex).await;
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    write_config(&account, CATALOGUE);
    put_thread(
        &account.home.join("shared-state/state_5.sqlite"),
        &session,
        "local-ollama",
    );

    let response = pm
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        response["error"]["code"], "no_account",
        "the plan must use the default Codex home's payer: {response}"
    );
    assert_named_payer_question(&mut pm, args, &account).await;
    assert!(launches.try_recv().is_err(), "it started before approval");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_by_plan_relaunch_continues_the_adopted_codex_conversation_on_its_own_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account =
        Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        response["ok"], true,
        "the plan declined the adopted conversation: {response}"
    );
    assert_account(ok(&response), &account);
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, session);
    assert_eq!(
        resumed.env.get(OsStr::new("CODEX_HOME")),
        Some(account.home.as_os_str())
    );
}

async fn project_codex_payer(config: &[u8]) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(&store.join("sqlite/state_5.sqlite"), &session, "openai");
    let project_config = core.root.path().join("team/.codex");
    fs::create_dir(&project_config).unwrap();
    fs::write(project_config.join("config.toml"), config).unwrap();

    assert_named_payer_question(&mut pm, args, &account).await;
    assert!(launches.try_recv().is_err(), "it started before approval");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_continuation_asks_when_the_project_overrides_its_sqlite_home() {
    project_codex_payer(b"sqlite_home = 'project-state'").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_continuation_asks_when_the_project_codex_config_is_unreadable() {
    project_codex_payer(b"sqlite_home = [").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_with_a_broken_store_link_has_an_unproven_payer() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    core.project("team");
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let row = handle
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let cwd = core.root.path().join("team");
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let sessions = account.home.join("sessions");
    fs::rename(&sessions, account.home.join("displaced-sessions")).unwrap();

    assert_eq!(
        service.paid_elsewhere(&row, Some("fixture-thread"), &cwd, &env),
        Some(crate::wire::accounts::PaidElsewhere::unnamed()),
        "a broken Codex store link must leave the payer unproven"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_reads_its_provider_from_the_configured_sqlite_home() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(
        &store.join("sqlite/state_5.sqlite"),
        &session,
        "local-ollama",
    );
    put_thread(
        &account.home.join("shared-state/state_5.sqlite"),
        &session,
        "openai",
    );
    write_config(&account, CATALOGUE);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        response["ok"], true,
        "configured OpenAI continuation refused: {response}"
    );
    assert_account(ok(&response), &account);
    assert_eq!(launches.recv_timeout(BOUND).unwrap().session, session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_home_without_explicit_sqlite_storage_can_continue() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    assert!(!account.home.join("state_5.sqlite").exists());
    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(response["ok"], true, "plain Codex continuation: {response}");
    assert_account(ok(&response), &account);
    assert_eq!(launches.recv_timeout(BOUND).unwrap().session, session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_continuation_refuses_another_provider_in_an_adopted_home() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    assert_eq!(
        fs::read_to_string(account.home.join("config.toml"))
            .unwrap()
            .trim(),
        CATALOGUE
    );
    put_thread(
        &account.home.join("state_5.sqlite"),
        &session,
        "local-ollama",
    );

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        response["error"]["code"], "no_account",
        "the plan must not resume a thread with an unproven payer: {response}"
    );
    assert!(launches.try_recv().is_err(), "the plan launched Codex");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_resume_warns_about_its_own_payer_before_start() {
    for (provider, expected) in [
        ("local-ollama", json!({"kind":"way"})),
        ("openai", Value::Null),
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account =
            Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
        let (_pm, args, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        put_thread(&account.home.join("state_5.sqlite"), &session, provider);

        let set_plan_mode =
            "UPDATE project_account_settings SET plan_mode = ?1 WHERE project_id = ?2";
        assert_eq!(
            core.db()
                .execute(set_plan_mode, params!["legacy", project])
                .unwrap(),
            1
        );
        let mut picker = directory_test_picker(&core).await;
        let request = json!({"project_id":project,"role_id":args["role_id"],
            "client":"codex","account_id":account.id});
        let resolved = picker.req("account.resolve", request).await;
        assert_eq!(ok(&resolved)["binding"]["account_id"], account.id);
        assert_eq!(
            ok(&resolved)["paid_elsewhere"],
            expected,
            "the ordinary Resume must describe the thread's payer: {resolved}"
        );
        assert_eq!(
            core.db()
                .execute(set_plan_mode, params!["managed", project])
                .unwrap(),
            1
        );
        for mode in ["resume", "new"] {
            let preview = picker.req("account.plan.preview", json!({
                "project_id":project,"role_id":args["role_id"],"session":mode,"client":"codex",
            })).await;
            let shown = if mode == "resume" {
                &expected
            } else {
                &Value::Null
            };
            assert_eq!(&ok(&preview)["paid_elsewhere"], shown, "{preview}");
        }
        assert!(
            launches.try_recv().is_err(),
            "these two reads started Codex"
        );
        let mut press = args;
        press.as_object_mut().unwrap().remove("by_plan");
        press["account_id"] = json!(account.id);
        let response = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_account(ok(&response), &account);
        assert_eq!(launches.recv_timeout(BOUND).unwrap().session, session);
    }
}

async fn codex_payer_at_a_limit(full: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let (_pm, mut args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let without_plan = || {
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1",
                    [&project],
                )
                .unwrap(),
            1
        );
    };
    if full {
        without_plan();
    }
    args.as_object_mut().unwrap().remove("by_plan");
    args["account_id"] = json!(account.id);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"none"}),
        )
        .await);

    let database = account.home.join("state_5.sqlite");
    put_thread(&database, &session, "local-ollama");
    let mut picker = directory_test_picker(&core).await;
    let shown = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":args["role_id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    let payer = &ok(&shown)["paid_elsewhere"];
    assert_eq!(payer, &json!({"kind":"way"}), "{shown}");

    if !full {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"possible"}),
            )
            .await);
    }
    let at = now() - FIVE_HOURS;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    let mut limits = json!({"rateLimits":{
        "limitId":"codex", "credits":{"hasCredits":false,"balance":"0","unlimited":false},
    }});
    if full {
        limits["rateLimits"]["rateLimitReachedType"] = json!("primary");
        limits["rateLimits"]["primary"] = json!({
            "usedPercent":100,"windowDurationMins":300,"resetsAt":now()/1000+3600,
        });
    }
    fs::write(account.home.join(CODEX_LIMIT_ANSWER), limits.to_string()).unwrap();
    let read = owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await;
    let reading = &ok(&read)["reading"];
    assert_eq!(reading["verdict"], if full { "full" } else { "unknown" });
    assert_eq!(reading["codex_credits"]["balance"], 0, "{read}");
    let offer = if full {
        "confirm_full_limit"
    } else {
        "confirm_unknown_limit"
    };

    let mut answers = Vec::new();
    for (mode, expected) in [("new", &Value::Null), ("resume", payer)] {
        args["session"] = json!(mode);
        let answer = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        answers.push((answer, expected));
    }
    let db = rusqlite::Connection::open(&database).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE threads SET model_provider = 'openai' WHERE id = ?1",
            [&session],
        )
        .unwrap(),
        1
    );
    drop(db);
    let verified = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    answers.push((verified, &Value::Null));

    assert!(
        launches.try_recv().is_err(),
        "a limit question must not start a process"
    );
    for (answer, expected) in answers {
        let details = &answer["error"]["details"];
        assert_eq!(answer["error"]["admitted"], false, "{answer}");
        assert!(details[offer].is_object(), "expected {offer}: {answer}");
        assert_eq!(details["account_id"], account.id, "{answer}");
        assert_eq!(
            details[offer]["may_charge_extra"]
                .as_bool()
                .unwrap_or(false),
            !full,
            "{answer}"
        );
        assert_eq!(
            &details[offer]["paid_elsewhere"], expected,
            "the limit offer must show the conversation payer: {answer}"
        );
    }
    if !full {
        without_plan();
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"none"}),
            )
            .await);
        args["session"] = json!("new");
        let free = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        assert_account(ok(&free), &account);
        assert_ne!(launches.recv_timeout(BOUND).unwrap().session, session);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_codex_limit_offer_names_the_conversation_payer() {
    codex_payer_at_a_limit(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_codex_limit_offer_names_the_conversation_payer() {
    codex_payer_at_a_limit(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_keeps_the_agent_when_its_payer_changes() {
    waiting_codex_replacement(PauseChange::ForeignPayer).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_starts_once_when_its_payer_is_unchanged() {
    waiting_codex_replacement(PauseChange::None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_starts_when_the_plan_takes_over_from_a_key() {
    waiting_codex_replacement(PauseChange::PlanTakesOver).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_wins_during_a_waiting_codex_replacements_payer_read() {
    waiting_codex_replacement(PauseChange::Stop).await;
}

#[derive(Clone, Copy)]
enum PauseChange {
    None,
    ForeignPayer,
    PlanTakesOver,
    Stop,
}

async fn waiting_codex_replacement(change: PauseChange) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    account.catalogue(&[MODEL]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let launch = launches.recv_timeout(BOUND).unwrap();
    let original = core.machine.identity_of(launch.pid).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    wait("the Codex rollout is resumable", || {
        (adapter(&core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;

    let database = account.home.join("state_5.sqlite");
    put_thread(&database, &launch.session, "openai");
    let resolve = json!({
        "project_id": project, "role_id": started["role"]["id"],
        "client": "codex", "account_id": account.id,
    });
    let mut other = core.owner().await;
    if matches!(change, PauseChange::PlanTakesOver) {
        ok(&other
            .req(
                "account.update",
                json!({"account_id":account.id,"kind":"api_key"}),
            )
            .await);
    }
    let mut picker = directory_test_picker(&core).await;
    let before = picker.req("account.resolve", resolve.clone()).await;
    if matches!(change, PauseChange::PlanTakesOver) {
        assert_eq!(
            ok(&before)["paid_elsewhere"],
            json!({"kind":"key"}),
            "{before}"
        );
    } else {
        assert!(ok(&before).get("paid_elsewhere").is_none(), "{before}");
    }

    let mut args = stop(&started);
    args["session"] = json!("resume");
    args["expect_account_id"] = json!(account.id);
    args["wait_ms"] = json!(20_000);
    let replacement =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let service = core.service();
    wait("replacement waiting for a pause", || {
        (service.pty.test_pending_stops(id) == 1).then_some(())
    })
    .await;
    match change {
        PauseChange::ForeignPayer => assert_eq!(
            rusqlite::Connection::open(&database)
                .unwrap()
                .execute(
                    "UPDATE threads SET model_provider = 'local-ollama' WHERE id = ?1",
                    [&launch.session],
                )
                .unwrap(),
            1
        ),
        PauseChange::PlanTakesOver => {
            ok(&other
                .req(
                    "account.update",
                    json!({"account_id":account.id,"kind":"subscription","overage":"none"}),
                )
                .await);
            let next = picker.req("account.resolve", resolve.clone()).await;
            assert!(ok(&next).get("paid_elsewhere").is_none(), "{next}");
        }
        _ => {}
    }
    let held = matches!(change, PauseChange::Stop).then(|| service.pty.park_read());
    {
        // Exercise the core wait fence directly. Codex completion currently records a separate
        // turn-end marker, while this fence waits for the adapter's idle observation.
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(id, 1).unwrap().unwrap();
        if let Some(last_write) = service.pty.test_prompt_last_write(id) {
            adapter.input(last_write);
        }
        adapter.binding.idle_confirmed_at = Some(crate::supervisor::timestamp(now()));
        store.save_claude(id, &adapter).unwrap();
    }

    if let Some(gate) = held {
        let parked = gate.parks_within(BOUND);
        let mut args = stop(&started);
        args["stop_now"] = json!(true);
        let stopped = if parked {
            Some(
                tokio::time::timeout(BOUND, other.mutation("agent.stop", args, Uuid::now_v7()))
                    .await,
            )
        } else {
            None
        };
        gate.open();
        let stopped = stopped.expect("the replacement reached its payer read");
        let stopped = stopped.expect("Stop finished while the payer read was held");
        assert!(
            matches!(
                ok(&stopped)["outcome"].as_str(),
                Some("graceful" | "forced")
            ),
            "{stopped}"
        );
        assert_eq!(ok(&stopped)["terminal"]["generation"], 1);
        let reply = replacement.await.unwrap();
        assert_eq!(reply["error"]["code"], "interrupted", "{reply}");
        assert_eq!(reply["error"]["details"]["phase"], "checking", "{reply}");
        assert!(launches.try_recv().is_err());
        return;
    }

    let reply = replacement.await.unwrap();
    if !matches!(change, PauseChange::ForeignPayer) {
        assert_eq!(ok(&reply)["terminal"]["generation"], 2, "{reply}");
        assert_eq!(
            launches.recv_timeout(BOUND).unwrap().session,
            launch.session
        );
        assert!(core.machine.identity_of(launch.pid).is_none());
        assert!(launches.try_recv().is_err());
        return;
    }
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    assert_eq!(
        reply["error"]["details"]["state"], "terms_changed",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["message"],
        "The Codex conversation's payer changed while waiting for a pause. Nothing was stopped or started. Review the payer and confirm the replacement again."
    );
    assert_eq!(core.machine.identity_of(launch.pid), Some(original));
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert!(launches.try_recv().is_err());
    let next = picker.req("account.resolve", resolve).await;
    assert_eq!(ok(&next)["paid_elsewhere"], json!({"kind":"way"}), "{next}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_managed_codex_limit_offer_names_the_payer_after_its_rollout_returns() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    account.catalogue(&[MODEL]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    wait("the Codex rollout is resumable", || {
        (adapter(&core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    codex_notify(&mut owner, terminal, &launch.session).await;

    let rollout = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let hidden = core.root.path().join("rollout-away.jsonl");
    fs::rename(&rollout, &hidden).unwrap();
    let mut args = stop(&started);
    ok(&owner
        .mutation("agent.stop", args.clone(), Uuid::now_v7())
        .await);
    let binding = core
        .service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .role(args["role_id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .session
        .unwrap();
    assert_eq!(binding.id.as_deref(), Some(launch.session.as_str()));
    assert_eq!(
        binding.verification,
        crate::wire::agents::AdapterVerification::Verified
    );
    assert!(!binding.resumable, "the last drain had no rollout");
    put_thread(
        &account.home.join("state_5.sqlite"),
        &launch.session,
        "local-ollama",
    );
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"none"}),
        )
        .await);
    args["session"] = json!("resume");
    let resolve = json!({
        "project_id":project, "role_id":args["role_id"], "client":"codex", "account_id":account.id,
    });
    let mut picker = directory_test_picker(&core).await;
    let missing = picker.req("account.resolve", resolve.clone()).await;
    assert!(ok(&missing).get("paid_elsewhere").is_none(), "{missing}");
    let plan_preview = json!({
        "project_id":project, "role_id":args["role_id"], "session":"resume", "client":"codex",
    });
    let missing = picker
        .req("account.plan.preview", plan_preview.clone())
        .await;
    assert!(ok(&missing).get("paid_elsewhere").is_none(), "{missing}");
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "missing",
        "{refused}"
    );
    assert!(launches.try_recv().is_err());

    fs::rename(&hidden, &rollout).unwrap();
    let preview = picker.req("account.resolve", resolve).await;
    assert_eq!(
        ok(&preview)["binding"]["account_id"],
        account.id,
        "{preview}"
    );
    let managed_preview = picker.req("account.plan.preview", plan_preview).await;
    let reset = now() + FIVE_HOURS;
    account.reading(&core, 100, reset);
    fs::write(
        account.home.join(CODEX_LIMIT_ANSWER),
        json!({"rateLimits":{
            "limitId":"codex","rateLimitReachedType":"primary",
            "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset/1000},
            "credits":{"hasCredits":false,"balance":"0","unlimited":false},
        }})
        .to_string(),
    )
    .unwrap();

    let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let details = &refused["error"]["details"];
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    assert_eq!(details["account_id"], account.id, "{refused}");
    let offer = &details["confirm_full_limit"];
    assert!(offer["read_at"].is_string(), "{refused}");
    assert_eq!(
        offer["paid_elsewhere"],
        json!({"kind":"way"}),
        "the route's full-limit offer must name the restored conversation's payer: {refused}"
    );
    assert_eq!(
        ok(&preview)["paid_elsewhere"],
        offer["paid_elsewhere"],
        "the preview must name the same payer for the restored rollout: {preview}; {refused}"
    );
    assert_eq!(
        ok(&managed_preview)["paid_elsewhere"],
        offer["paid_elsewhere"],
        "the plan preview must name the payer for the restored rollout: {managed_preview}; {refused}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_managed_codex_preview_names_an_unknown_payer_when_the_account_home_is_gone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let (_pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let database = account.home.join("state_5.sqlite");
    put_thread(&database, &session, "openai");
    let mut picker = directory_test_picker(&core).await;
    let request = json!({
        "project_id":project, "role_id":args["role_id"], "session":"resume", "client":"codex",
    });
    let subscription = picker.req("account.plan.preview", request.clone()).await;
    assert!(
        ok(&subscription).get("paid_elsewhere").is_none(),
        "the verified subscription does not need a payer warning: {subscription}"
    );

    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE threads SET model_provider = 'local-ollama' WHERE id = ?1",
            [&session],
        )
        .unwrap();
    let foreign = picker.req("account.plan.preview", request.clone()).await;
    assert_eq!(ok(&foreign)["paid_elsewhere"], json!({"kind":"way"}));
    let mut fresh = request.clone();
    fresh["session"] = json!("new");
    let fresh = picker.req("account.plan.preview", fresh).await;
    assert!(
        ok(&fresh).get("paid_elsewhere").is_none(),
        "a new session must not take the saved conversation's payer: {fresh}"
    );

    fs::rename(&account.home, core.root.path().join("codex-home-away")).unwrap();
    let missing = picker.req("account.plan.preview", request).await;
    assert_eq!(
        ok(&missing)["paid_elsewhere"],
        json!({"kind":"way"}),
        "the plan preview must report an unknown payer when the account home is gone: {missing}"
    );
    assert!(launches.try_recv().is_err());
}

fn fake_codex_with_default_limit_home(core: &Core) -> mpsc::Receiver<Launch> {
    let program = core.root.path().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    let test_home = core.service().platform.paths.home().to_owned();
    let (send, receive) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
            } else if args.last().is_some_and(|last| last == "app-server") {
                let env = ctx.environment();
                let home = Path::new(env.get(OsStr::new("HOME")).expect("the core's test HOME"));
                assert_eq!(home, test_home);
                let codex_home = env
                    .get(OsStr::new("CODEX_HOME"))
                    .map_or_else(|| home.join(".codex"), PathBuf::from);
                let mut buffer = Vec::new();
                while let Some(request) = protocol_line(&ctx, &mut buffer) {
                    let result = match request["method"].as_str().unwrap_or_default() {
                        "initialize" => json!({"userAgent":"fixture"}),
                        "account/read" => codex_account(&ctx),
                        "account/rateLimits/read" => {
                            match fs::read(codex_home.join(CODEX_LIMIT_ANSWER)) {
                                Ok(answer) => serde_json::from_slice(&answer).unwrap(),
                                Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => {
                                    json!({"rateLimits":{"limitId":"codex","primary":{
                                        "usedPercent":20,"windowDurationMins":300,
                                        "resetsAt":now()/1000+3600,
                                    }}})
                                }
                                Err(cause) => {
                                    panic!("could not read the fixture's limits: {cause}")
                                }
                            }
                        }
                        "config/read" => {
                            let Some(settings) = codex_settings(&ctx) else {
                                return;
                            };
                            settings
                        }
                        _ => continue,
                    };
                    let response = json!({"id":request["id"],"result":result});
                    if ctx.write_out(format!("{response}\n").as_bytes()).is_err() {
                        return;
                    }
                }
            } else {
                let resume = args.windows(2).find(|pair| pair[0] == "resume");
                let session =
                    resume.map_or_else(|| Uuid::now_v7().to_string(), |pair| pair[1].clone());
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    args,
                    session,
                    input_bytes: Default::default(),
                })
                .unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    receive
}

async fn codex_resume_offer_after_adopting_or_before_first_turn(
    adopted: bool,
    full: bool,
    provider: &str,
) {
    codex_resume_offer(adopted, full, Some(provider), false).await;
}

async fn codex_resume_offer(adopted: bool, full: bool, provider: Option<&str>, compare: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = if adopted {
        fake_codex_with_default_limit_home(&core)
    } else {
        fake_codex(&core)
    };
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, mut args, session) = if adopted {
        let home = core.service().platform.paths.home().join(".codex");
        let session = Uuid::now_v7().to_string();
        let dir = home.join("sessions/2026/01/02");
        fs::create_dir_all(&dir).unwrap();
        let cwd = core.root.path().join("team").canonicalize().unwrap();
        let meta = json!({"type":"session_meta","payload":{
            "id":session,"cwd":cwd,"model_provider":"openai",
        }});
        fs::write(
            dir.join(format!("rollout-{session}.jsonl")),
            format!("{meta}\n"),
        )
        .unwrap();
        let started = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":project,"role":{"key":"worker","title":"Worker"},
                    "client":"codex","model":MODEL,"effort":"high",
                    "resume_past":{"client":"codex","session_id":session,"account_id":null},
                }),
                Uuid::now_v7(),
            )
            .await;
        let started = ok(&started);
        let terminal = &started["terminal"];
        assert!(
            core.service()
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .claude_account(
                    terminal["id"].as_str().unwrap(),
                    terminal["generation"].as_u64().unwrap(),
                )
                .unwrap()
                .is_none(),
            "{started}"
        );
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(launch.session, session);
        prove_codex(&core, terminal, &launch, true).await;
        codex_notify(&mut owner, terminal, &session).await;
        ok(&owner
            .mutation("agent.stop", stop(started), Uuid::now_v7())
            .await);
        let account = Account::in_the_default_folder(&core, &mut owner, AccountClient::Codex).await;
        let mut args = stop(started);
        args["account_id"] = json!(account.id);
        (account, args, session)
    } else {
        let account =
            Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
        let (_pm, mut args, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        args.as_object_mut().unwrap().remove("by_plan");
        args["account_id"] = json!(account.id);
        let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        let resumed = ok(&resumed);
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(launch.session, session);
        let terminal = &resumed["terminal"];
        let generation = terminal["generation"].as_u64().unwrap();
        wait("the pending Codex resume is running", || {
            terminal_generation(&core, terminal, generation)?;
            let state = adapter(&core, terminal)?;
            (state["binding"]["session"]["verification"] == "pending").then_some(())
        })
        .await;
        (account, stop(resumed), session)
    };
    account.catalogue(&[MODEL]);
    plan(&core, &project, &[(&account, None)], &[], false);
    if full {
        core.db()
            .execute(
                "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1",
                [&project],
            )
            .unwrap();
    } else {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"possible"}),
            )
            .await);
    }
    let database = account.home.join("state_5.sqlite");
    if let Some(provider) = provider {
        put_thread(&database, &session, provider);
    } else {
        fs::write(&database, "unreadable payer database").unwrap();
    }
    let preview = if compare {
        account.reading(&core, 20, now() + FIVE_HOURS);
        let mut picker = directory_test_picker(&core).await;
        let preview = picker
            .req(
                "account.resolve",
                json!({"project_id":project,"role_id":args["role_id"],
                    "client":"codex","account_id":account.id}),
            )
            .await;
        assert_eq!(ok(&preview)["binding"]["account_id"], account.id);
        Some(preview)
    } else {
        None
    };
    let at = now() - FIVE_HOURS;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    let mut limits = json!({"rateLimits":{
        "limitId":"codex", "credits":{"hasCredits":false,"balance":"0","unlimited":false},
    }});
    if full {
        limits["rateLimits"]["rateLimitReachedType"] = json!("primary");
        limits["rateLimits"]["primary"] = json!({
            "usedPercent":100,"windowDurationMins":300,"resetsAt":now()/1000+3600,
        });
    }
    fs::write(account.home.join(CODEX_LIMIT_ANSWER), limits.to_string()).unwrap();
    let read = owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await;
    assert_eq!(
        ok(&read)["reading"]["verdict"],
        if full { "full" } else { "unknown" },
        "{read}"
    );
    args["session"] = json!("resume");
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let details = &response["error"]["details"];
    assert_eq!(response["error"]["admitted"], false, "{response}");
    assert_eq!(details["account_id"], account.id, "{response}");
    let offer = if full {
        "confirm_full_limit"
    } else {
        "confirm_unknown_limit"
    };
    assert!(details[offer].is_object(), "expected {offer}: {response}");
    assert!(
        launches.try_recv().is_err(),
        "the offer must not launch Codex"
    );
    if let Some(preview) = preview {
        assert_eq!(
            ok(&preview)["paid_elsewhere"],
            details[offer]["paid_elsewhere"],
            "the line before Resume and the limit offer must name the same payer: {preview}; {response}"
        );
    }
    if provider == Some("openai") {
        assert!(details[offer].get("paid_elsewhere").is_none(), "{response}");
    } else {
        assert_eq!(
            details[offer]["paid_elsewhere"],
            json!({"kind":"way"}),
            "the resumed conversation's payer must be in the offer: {response}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_codex_resume_names_the_payer_at_a_full_limit() {
    codex_resume_offer_after_adopting_or_before_first_turn(false, true, "local-ollama").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_codex_resume_names_the_payer_at_an_unknown_limit() {
    codex_resume_offer_after_adopting_or_before_first_turn(false, false, "local-ollama").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_codex_resume_omits_a_verified_subscription_payer() {
    codex_resume_offer_after_adopting_or_before_first_turn(false, true, "openai").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_resume_after_adoption_names_the_payer_at_a_full_limit() {
    codex_resume_offer_after_adopting_or_before_first_turn(true, true, "local-ollama").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_resume_after_adoption_names_the_payer_at_an_unknown_limit() {
    codex_resume_offer_after_adopting_or_before_first_turn(true, false, "local-ollama").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_resume_after_adoption_omits_a_verified_subscription_payer() {
    codex_resume_offer_after_adopting_or_before_first_turn(true, false, "openai").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pristine_codex_preview_and_offer_name_the_same_foreign_payer() {
    codex_resume_offer(false, true, Some("local-ollama"), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_adopted_codex_preview_and_offer_name_the_same_foreign_payer() {
    codex_resume_offer(true, true, Some("local-ollama"), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pristine_codex_preview_and_offer_omit_the_verified_subscription_payer() {
    codex_resume_offer(false, true, Some("openai"), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_adopted_codex_preview_and_offer_omit_the_verified_subscription_payer() {
    codex_resume_offer(true, true, Some("openai"), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pristine_codex_preview_and_offer_report_an_unreadable_payer() {
    codex_resume_offer(false, true, None, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_adopted_codex_preview_and_offer_report_an_unreadable_payer() {
    codex_resume_offer(true, true, None, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_codex_preview_keeps_quiet_before_a_fresh_session_is_verified() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    account.catalogue(&[MODEL]);
    account.reading(&core, 20, now() + FIVE_HOURS);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    launches.recv_timeout(BOUND).unwrap();
    let terminal = &started["terminal"];
    wait("the fresh Codex session is pending", || {
        let state = adapter(&core, terminal)?;
        let session = &state["binding"]["session"];
        (session["id"].is_null() && session["verification"] == "pending").then_some(())
    })
    .await;

    let mut picker = directory_test_picker(&core).await;
    let args = stop(&started);
    let response = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":args["role_id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    let preview = ok(&response);
    assert_eq!(preview["binding"]["account_id"], account.id);
    assert!(
        preview.get("paid_elsewhere").is_none(),
        "a new session with no resumable conversation needs no payer warning: {response}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_codex_preview_names_an_unknown_payer_when_the_agents_directory_is_gone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let (_pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    put_thread(&account.home.join("state_5.sqlite"), &session, "openai");
    let mut picker = directory_test_picker(&core).await;
    let request = json!({"project_id":project,"role_id":args["role_id"],
        "client":"codex","account_id":account.id});
    let before = picker.req("account.resolve", request.clone()).await;
    assert_eq!(ok(&before)["binding"]["account_id"], account.id);
    assert!(ok(&before).get("paid_elsewhere").is_none(), "{before}");

    fs::rename(
        core.root.path().join("team"),
        core.root.path().join("team-moved"),
    )
    .unwrap();

    let after = picker.req("account.resolve", request).await;
    assert_eq!(ok(&after)["binding"]["account_id"], account.id);
    assert_eq!(
        ok(&after)["paid_elsewhere"],
        json!({"kind":"way"}),
        "a missing working directory must leave the payer unknown: {after}"
    );
    assert!(launches.try_recv().is_err());
}

async fn codex_history_at_a_limit(full: bool, single: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "plain", AccountClient::Codex, false).await;
    let session = Uuid::now_v7().to_string();
    let dir = account.home.join("sessions/2026/01/02");
    fs::create_dir_all(&dir).unwrap();
    let cwd = core.root.path().join("team").canonicalize().unwrap();
    let meta = json!({"type":"session_meta","payload":{
        "id":session,"cwd":cwd,"model_provider":"openai",
    }});
    fs::write(
        dir.join(format!("rollout-{session}.jsonl")),
        format!("{meta}\n"),
    )
    .unwrap();
    put_thread(
        &account.home.join("state_5.sqlite"),
        &session,
        "local-ollama",
    );

    if full {
        account.reading(&core, 100, now() + FIVE_HOURS);
    } else {
        plan(&core, &project, &[(&account, None)], &[], false);
        let at = now() - FIVE_HOURS;
        account.reading_at(&core, 20, at + FIVE_HOURS, at);
        fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
    }
    let history = json!({"client":"codex","session_id":session,"account_id":account.id});
    let (operation, args) = if single {
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[Change::SetAgentMode {
                project: &project,
                mode: AdapterAgentMode::Single,
            }])
            .unwrap();
        (
            "terminal.create",
            json!({"cwd":{"kind":"project","project_id":project},"resume_past":history}),
        )
    } else {
        (
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"Worker"},
                "client":"codex","model":MODEL,"effort":"high","resume_past":history,
            }),
        )
    };
    let answer = owner.mutation(operation, args, Uuid::now_v7()).await;
    let details = &answer["error"]["details"];
    assert_eq!(answer["error"]["admitted"], false, "{answer}");
    assert_eq!(details["account_id"], account.id, "{answer}");
    if full {
        assert!(
            details["confirm_full_limit"]["read_at"].is_string(),
            "{answer}"
        );
        assert_eq!(
            details["confirm_full_limit"]["paid_elsewhere"],
            json!({"kind":"way"}),
            "the limit offer must show the conversation payer: {answer}"
        );
    } else {
        assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
        assert!(details.get("confirm_unknown_limit").is_none(), "{answer}");
        assert!(details.get("paid_elsewhere").is_none(), "{answer}");
    }
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_start_from_history_names_the_payer_at_a_full_limit() {
    codex_history_at_a_limit(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_start_from_history_offers_no_consent_at_an_unknown_limit() {
    codex_history_at_a_limit(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_codex_agent_from_history_names_the_payer_at_a_full_limit() {
    codex_history_at_a_limit(true, true).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_opens_a_database_inside_a_linked_sqlite_directory() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let folder = core.root.path().join("sqlite-state");
    put_thread(&folder.join("state_5.sqlite"), &session, "openai");
    assert!(
        ade_platform::fake::fixture_file_symlink(&folder, &account.home.join("shared-state"))
            .unwrap()
    );
    write_config(&account, CATALOGUE);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(response["ok"], true, "linked directory refused: {response}");
    assert_account(ok(&response), &account);
    assert_eq!(launches.recv_timeout(BOUND).unwrap().session, session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_continuation_refuses_another_provider_in_the_configured_database() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(&store.join("sqlite/state_5.sqlite"), &session, "openai");
    put_thread(
        &account.home.join("shared-state/state_5.sqlite"),
        &session,
        "local-ollama",
    );
    write_config(&account, CATALOGUE);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        response["error"]["code"], "no_account",
        "the plan must exclude the configured thread's payer: {response}"
    );
    assert!(launches.try_recv().is_err(), "the plan launched Codex");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_with_an_unreadable_configured_database_is_refused() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(&store.join("sqlite/state_5.sqlite"), &session, "openai");
    let folder = account.home.join("shared-state");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("state_5.sqlite"), "not a database").unwrap();
    write_config(&account, CATALOGUE);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_with_no_thread_in_the_configured_database_is_refused() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(&store.join("sqlite/state_5.sqlite"), &session, "openai");
    put_thread(
        &account.home.join("shared-state/state_5.sqlite"),
        "another-session",
        "openai",
    );
    write_config(&account, CATALOGUE);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert!(launches.try_recv().is_err());
}

async fn assert_named_continuation_asks_about_payer(write_database: impl FnOnce(&Path, &str)) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "shared").await;
    let project = core.project("team");
    let (mut pm, mut args, session) =
        stopped_session(&core, &mut owner, &launches, &account, &project).await;
    let store = core.service().ensure_codex_store().unwrap();
    put_thread(&store.join("sqlite/state_5.sqlite"), &session, "openai");
    let folder = account.home.join("shared-state");
    fs::create_dir(&folder).unwrap();
    write_database(&folder.join("state_5.sqlite"), &session);
    write_config(&account, CATALOGUE);
    args.as_object_mut().unwrap().remove("by_plan");
    args["account_id"] = json!(account.id);

    let response = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let error = &response["error"];
    assert_eq!(error["code"], "approval_required", "{response}");
    assert_eq!(error["details"]["reasons"], json!(["payer_unknown"]));
    let list = owner
        .req("control.approval.list", json!({"project_id":project}))
        .await;
    let card = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == error["details"]["approval_id"])
        .expect("the pending question about the payer");
    assert_eq!(
        card["subject"]["terms"]["paid_elsewhere"],
        json!({"kind":"way"}),
        "{card}"
    );
    assert!(launches.try_recv().is_err(), "it started before approval");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_continuation_asks_when_the_configured_thread_uses_another_provider() {
    assert_named_continuation_asks_about_payer(|database, session| {
        put_thread(database, session, "local-ollama");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_continuation_asks_when_the_configured_database_is_unreadable() {
    assert_named_continuation_asks_about_payer(|database, _| {
        fs::write(database, "not a database").unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_automatic_account_preview_refuses_the_same_subscription_as_the_plan() {
    let core = Core::start(FakeContainment::Cgroup);
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&requests);
    let launches = fake_codex_with_requests(&core, move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let mut owner = core.owner().await;
    let refused =
        Account::register(&core, &mut owner, "refused", AccountClient::Codex, false).await;
    let eligible =
        Account::register(&core, &mut owner, "eligible", AccountClient::Codex, false).await;
    let project = core.project("team");
    for account in [&refused, &eligible] {
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await);
        account.catalogue(&[MODEL]);
        account.reading(&core, 20, now() + FIVE_HOURS);
    }
    write_config(
        &refused,
        &format!("{CATALOGUE}\nopenai_base_url = 'https://billing-fixture.invalid/v1'"),
    );
    plan(
        &core,
        &project,
        &[(&refused, None), (&eligible, None)],
        &[],
        false,
    );
    let mut picker = directory_test_picker(&core).await;

    let before = requests.load(Ordering::SeqCst);
    let preview = picker
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"automatic_accounts"}),
        )
        .await;
    let rows = ok(&preview)["automatic_accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{preview}");
    let reason = |account: &Account| {
        &rows
            .iter()
            .find(|row| row["account_id"] == account.id)
            .unwrap()["reason"]
    };
    assert_eq!(reason(&refused), "billing_unverified", "{preview}");
    assert!(reason(&eligible).is_null(), "{preview}");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        before,
        "the preview asked Codex"
    );
    assert!(launches.try_recv().is_err(), "the preview launched Codex");

    let response = planned_start(&mut owner, &project).await;
    assert_account(ok(&response), &eligible);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_automatic_account_preview_leaves_a_cold_codex_catalogue_pending() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    ade_platform::fake::set_unix_mode(&core.root.path().join("bin/codex"), 0o755);
    let mut owner = core.owner().await;
    let account = vendor_catalogue(&core, &mut owner).await;
    let project = core.project("team");
    account.reading(&core, 20, now() + FIVE_HOURS);
    plan(&core, &project, &[(&account, None)], &[], false);
    let mut picker = directory_test_picker(&core).await;
    let args = json!({"project_id":project, "target":"automatic_accounts"});

    let cold = picker.req("account.plan.preview", args.clone()).await;
    let rows = ok(&cold)["automatic_accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{cold}");
    assert_eq!(rows[0]["account_id"], account.id, "{cold}");
    assert_eq!(
        rows[0]["catalogue_pending"], true,
        "the cold catalogue must be pending: {cold}"
    );
    assert!(
        rows[0]["reason"].is_null(),
        "the cold catalogue got a refusal: {cold}"
    );

    let (mut reader, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let models = reader
        .req(
            "account.model_options",
            json!({"client":"codex", "account_id":account.id}),
        )
        .await;
    assert_eq!(ok(&models)["models"][0]["id"], MODEL, "{models}");
    let warm = picker.req("account.plan.preview", args).await;
    let row = &ok(&warm)["automatic_accounts"][0];
    assert!(row["catalogue_pending"].is_null(), "{warm}");
    assert!(row["reason"].is_null(), "{warm}");
    assert!(launches.try_recv().is_err(), "the preview launched Codex");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_automatic_account_preview_accepts_a_spare_while_the_main_has_room() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let main = Account::register(&core, &mut owner, "main", AccountClient::Codex, false).await;
    let spare = Account::register(&core, &mut owner, "spare", AccountClient::Codex, false).await;
    let project = core.project("team");
    for account in [&main, &spare] {
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await);
        account.catalogue(&[MODEL]);
        account.reading(&core, 20, now() + FIVE_HOURS);
    }
    plan(&core, &project, &[(&main, None)], &[&spare], true);
    let mut picker = directory_test_picker(&core).await;

    let preview = picker
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"automatic_accounts"}),
        )
        .await;
    let rows = ok(&preview)["automatic_accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{preview}");
    for account in [&main, &spare] {
        let row = rows
            .iter()
            .find(|row| row["account_id"] == account.id)
            .unwrap();
        assert!(
            row["reason"].is_null(),
            "an eligible primary or spare must have no refusal: {preview}"
        );
    }
    assert!(launches.try_recv().is_err(), "the preview launched Codex");
    let launched = planned_start(&mut owner, &project).await;
    assert_account(ok(&launched), &main);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_automatic_account_preview_keeps_the_charge_note_while_a_project_is_paused() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let account =
        Account::register(&core, &mut owner, "unchecked", AccountClient::Codex, false).await;
    core.db()
        .execute(
            "UPDATE accounts SET overage = 'unknown' WHERE id = ?1",
            [&account.id],
        )
        .unwrap();
    let project = core.project("team");
    plan(&core, &project, &[(&account, None)], &[], false);
    core.pause_project(&project);
    let mut picker = directory_test_picker(&core).await;
    let preview = picker
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"automatic_accounts"}),
        )
        .await;
    let row = &ok(&preview)["automatic_accounts"][0];
    assert_eq!(
        row["reason"], "project_paused",
        "the row must report the pause: {preview}"
    );
    assert_eq!(row["charge_note"], "unchecked", "{preview}");
}

async fn started_with_shared_payer(
    core: &Core,
    owner: &mut Client,
    launches: &mpsc::Receiver<Launch>,
) -> (String, Account, Value, Launch, PathBuf) {
    let project = core.project("team");
    let account = Account::create_codex(owner, "shared").await;
    account.catalogue(&[MODEL]);
    account.reading(core, 20, now() + FIVE_HOURS);
    let started = start_codex(owner, &project, &account, "worker").await;
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    let terminal = &started["terminal"];
    prove_codex(core, terminal, &launch, false).await;
    wait("the shared Codex rollout is resumable", || {
        (adapter(core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    let store = core.service().ensure_codex_store().unwrap();
    let rollout = store.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    assert_eq!(
        crate::dialogue::codex::session_meta(&rollout).unwrap()["model_provider"],
        "openai"
    );
    let database = store.join("sqlite/state_5.sqlite");
    put_thread(&database, &launch.session, "openai");
    (project, account, started, launch, database)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_shared_codex_database_names_an_unknown_payer_in_both_previews() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, _, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    fs::write(database, "unreadable payer database").unwrap();

    let mut picker = directory_test_picker(&core).await;
    let resolve = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    let planned = picker
        .req(
            "account.plan.preview",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","session":"resume"}),
        )
        .await;
    let unknown = json!({"kind":"way"});
    assert_eq!(
        (
            &ok(&resolve)["paid_elsewhere"],
            &ok(&planned)["paid_elsewhere"]
        ),
        (&unknown, &unknown),
        "both previews must report the unreadable payer: {resolve}; {planned}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_shared_codex_database_names_an_unknown_payer_in_the_limit_offer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    codex_notify(&mut owner, &started["terminal"], &launch.session).await;
    let mut args = stop(&started);
    ok(&owner
        .mutation("agent.stop", args.clone(), Uuid::now_v7())
        .await);
    fs::write(database, "unreadable payer database").unwrap();

    let reset = now() + FIVE_HOURS;
    account.reading(&core, 100, reset);
    fs::write(
        account.home.join(CODEX_LIMIT_ANSWER),
        json!({"rateLimits":{
            "limitId":"codex","rateLimitReachedType":"primary",
            "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset/1000},
            "credits":{"hasCredits":false,"balance":"0","unlimited":false},
        }})
        .to_string(),
    )
    .unwrap();
    args["session"] = json!("resume");
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let details = &response["error"]["details"];
    assert_eq!(response["error"]["admitted"], false, "{response}");
    assert_eq!(details["account_id"], account.id, "{response}");
    let offer = &details["confirm_full_limit"];
    assert!(offer["read_at"].is_string(), "{response}");
    assert_eq!(
        offer["paid_elsewhere"],
        json!({"kind":"way"}),
        "the limit offer must report the unreadable payer: {response}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_keeps_the_agent_when_its_shared_payer_becomes_unreadable() {
    waiting_with_unreadable_payer(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_starts_once_when_its_payer_stays_unknown() {
    waiting_with_unreadable_payer(true).await;
}

async fn waiting_with_unreadable_payer(unknown_at_press: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let original = core.machine.identity_of(launch.pid).unwrap();
    let resolve = json!({"project_id":project,"role_id":started["role"]["id"],
        "client":"codex","account_id":account.id});
    if unknown_at_press {
        // The explicit database already disclosed an unreadable payer on the 415 port.
        let folder = account.home.join("shared-state");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("state_5.sqlite"), "unreadable payer database").unwrap();
        write_config(&account, CATALOGUE);
    }
    let mut picker = directory_test_picker(&core).await;
    let before = picker.req("account.resolve", resolve.clone()).await;
    if unknown_at_press {
        assert_eq!(
            ok(&before)["paid_elsewhere"],
            json!({"kind":"way"}),
            "{before}"
        );
    } else {
        assert!(ok(&before).get("paid_elsewhere").is_none(), "{before}");
    }

    let mut args = stop(&started);
    args["session"] = json!("resume");
    args["expect_account_id"] = json!(account.id);
    args["wait_ms"] = json!(20_000);
    let replacement =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let service = core.service();
    wait("replacement waiting for a pause", || {
        (service.pty.test_pending_stops(id) == 1).then_some(())
    })
    .await;
    if !unknown_at_press {
        fs::write(database, "unreadable payer database").unwrap();
    }
    {
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(id, 1).unwrap().unwrap();
        if let Some(last_write) = service.pty.test_prompt_last_write(id) {
            adapter.input(last_write);
        }
        adapter.binding.idle_confirmed_at = Some(crate::supervisor::timestamp(now()));
        store.save_claude(id, &adapter).unwrap();
    }

    let response = replacement.await.unwrap();
    if unknown_at_press {
        assert_eq!(ok(&response)["terminal"]["generation"], 2, "{response}");
        assert_eq!(
            launches.recv_timeout(BOUND).unwrap().session,
            launch.session
        );
        assert!(core.machine.identity_of(launch.pid).is_none());
    } else {
        assert_eq!(response["error"]["code"], "conflict", "{response}");
        assert_eq!(
            response["error"]["details"]["state"], "terms_changed",
            "{response}"
        );
        assert_eq!(core.machine.identity_of(launch.pid), Some(original));
        assert!(terminal_generation(&core, terminal, 1).is_some());
        let next = picker.req("account.resolve", resolve).await;
        assert_eq!(ok(&next)["paid_elsewhere"], json!({"kind":"way"}), "{next}");
    }
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_briefly_busy_shared_codex_database_still_names_the_provider() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let mut picker = directory_test_picker(&core).await;
    let request = json!({"project_id":project,"role_id":started["role"]["id"],
        "client":"codex","account_id":account.id});
    let writer = rusqlite::Connection::open(database).unwrap();
    writer
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    assert_eq!(
        writer
            .execute(
                "UPDATE threads SET model_provider = 'local-ollama' WHERE id = ?1",
                [&launch.session],
            )
            .unwrap(),
        1
    );
    let before = picker.req("account.resolve", request.clone()).await;
    assert_eq!(
        ok(&before)["paid_elsewhere"],
        json!({"kind":"way"}),
        "{before}"
    );

    writer.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    assert_eq!(
        writer
            .execute(
                "UPDATE threads SET model_provider = 'openai' WHERE id = ?1",
                [&launch.session],
            )
            .unwrap(),
        1
    );
    let gate = core.service().pty.park_codex_payer_busy();
    let mut preview = tokio::spawn(async move { picker.req("account.resolve", request).await });
    let deadline = tokio::time::Instant::now() + BOUND;
    let first = tokio::time::timeout_at(deadline, async {
        tokio::select! {
            answer = &mut preview => Some(answer.unwrap()),
            () = gate.arrived() => None,
        }
    })
    .await;
    let committed = writer.execute_batch("COMMIT;");
    gate.open();
    committed.unwrap();
    if let Some(early) = first.expect("the payer read returned or reached SQLite busy within BOUND")
    {
        panic!("payer read returned while the database was busy: {early}");
    }
    let answer = tokio::time::timeout_at(deadline, preview)
        .await
        .unwrap()
        .unwrap();
    assert!(
        ok(&answer).get("paid_elsewhere").is_none(),
        "the preview must read the provider after the writer commits: {answer}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sustained_busy_shared_codex_database_names_an_unknown_payer_without_launching() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, _, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let writer = rusqlite::Connection::open(database).unwrap();
    writer
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    writer.execute_batch("BEGIN EXCLUSIVE;").unwrap();

    let mut picker = directory_test_picker(&core).await;
    let asked = Instant::now();
    let answer = tokio::time::timeout(
        BOUND,
        picker.req(
            "account.resolve",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","account_id":account.id}),
        ),
    )
    .await;
    let elapsed = asked.elapsed();
    writer.execute_batch("ROLLBACK;").unwrap();
    let answer = answer.expect("payer disclosure gave way while SQLite was still locked");
    assert_eq!(
        ok(&answer)["paid_elsewhere"],
        json!({"kind":"way"}),
        "{answer}"
    );
    assert!(
        elapsed >= Duration::from_millis(200),
        "payer disclosure gave way before the SQLite retry budget: {elapsed:?}"
    );
    assert!(launches.try_recv().is_err());
}

fn missing_shared_rollout(core: &Core, session: &str) -> PathBuf {
    let store = core.service().ensure_codex_store().unwrap();
    let rollout = store
        .join("sessions/2026/12/18")
        .join(format!("rollout-2026-12-18T00-00-00-{session}.jsonl"));
    fs::remove_file(&rollout).unwrap();
    rollout
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumable_codex_preview_names_the_key_without_its_rollout() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, _) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited", "{stopped}");
    assert_eq!(
        ok(&stopped)["role"]["session"]["resumable"],
        true,
        "{stopped}"
    );
    missing_shared_rollout(&core, &launch.session);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key"}),
        )
        .await);
    assert_eq!(
        adapter(&core, &started["terminal"]).unwrap()["binding"]["session"]["resumable"],
        true
    );

    let mut picker = directory_test_picker(&core).await;
    let answer = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    assert_eq!(
        ok(&answer)["paid_elsewhere"],
        json!({"kind":"key"}),
        "{answer}"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_codex_replacement_refuses_plan_to_key_without_its_rollout() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, _) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let original = core.machine.identity_of(launch.pid).unwrap();
    let request = json!({"project_id":project,"role_id":started["role"]["id"],
        "client":"codex","account_id":account.id});
    let mut picker = directory_test_picker(&core).await;
    let before = picker.req("account.resolve", request.clone()).await;
    assert!(ok(&before).get("paid_elsewhere").is_none(), "{before}");

    let mut args = stop(&started);
    args["session"] = json!("resume");
    args["expect_account_id"] = json!(account.id);
    args["wait_ms"] = json!(20_000);
    let replacement =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let service = core.service();
    wait("replacement waiting for a pause", || {
        (service.pty.test_pending_stops(id) == 1).then_some(())
    })
    .await;
    missing_shared_rollout(&core, &launch.session);
    let mut other = core.owner().await;
    ok(&other
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key"}),
        )
        .await);

    {
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(id, 1).unwrap().unwrap();
        if let Some(last_write) = service.pty.test_prompt_last_write(id) {
            adapter.input(last_write);
        }
        adapter.binding.idle_confirmed_at = Some(crate::supervisor::timestamp(now()));
        store.save_claude(id, &adapter).unwrap();
    }

    let answer = tokio::time::timeout(BOUND, replacement)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    assert_eq!(
        answer["error"]["details"]["state"], "terms_changed",
        "{answer}"
    );
    assert_eq!(core.machine.identity_of(launch.pid), Some(original));
    assert!(terminal_generation(&core, terminal, 1).is_some());
    wait(
        "the same verified Codex session to become non-resumable",
        || {
            let adapter = adapter(&core, terminal)?;
            let session = &adapter["binding"]["session"];
            (session["id"].as_str() == Some(launch.session.as_str())
                && session["verification"] == "verified"
                && session["resumable"] == false)
                .then_some(())
        },
    )
    .await;
    let next = picker.req("account.resolve", request).await;
    assert!(ok(&next).get("paid_elsewhere").is_none(), "{next}");
    let preview = picker
        .req(
            "agent.handover_pack",
            json!({"role_id":started["role"]["id"],
                "target":{"client":"codex","account_id":account.id,"session":"resume"}}),
        )
        .await;
    let resume = &ok(&preview)["resume"];
    assert_eq!(resume["available"], false, "{preview}");
    assert_eq!(resume["reasons"], json!(["missing"]), "{preview}");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrelated_codex_rollouts_leave_a_missing_payer_line_quiet() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, account, started, launch, _) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let removed = missing_shared_rollout(&core, &launch.session);
    let directory = removed.parent().unwrap();
    // A different session's invalid UTF-8 fails the header read. Check it
    // before adding enough files to make the directory order matter.
    fs::write(directory.join("rollout-foreign.jsonl"), [0xff]).unwrap();
    let mut picker = directory_test_picker(&core).await;
    let first = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    assert!(ok(&first).get("paid_elsewhere").is_none(), "{first}");
    for number in 0..2_001 {
        let id = format!("unrelated-{number}");
        let meta = json!({"type":"session_meta","payload":{"id":id,"model_provider":"openai"}});
        fs::write(
            directory.join(format!("rollout-{id}.jsonl")),
            format!("{meta}\n"),
        )
        .unwrap();
    }

    let mut picker = directory_test_picker(&core).await;
    let answer = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":started["role"]["id"],
                "client":"codex","account_id":account.id}),
        )
        .await;
    assert!(ok(&answer).get("paid_elsewhere").is_none(), "{answer}");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_managed_codex_replacement_refuses_a_foreign_target_payer() {
    waiting_for_a_routed_codex_replacement(true, RoutedCodexPayer::ForeignProvider).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_default_codex_replacement_refuses_a_foreign_target_payer() {
    waiting_for_a_routed_codex_replacement(false, RoutedCodexPayer::ForeignProvider).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_default_codex_replacement_refuses_a_target_that_becomes_a_key() {
    waiting_for_a_routed_codex_replacement(false, RoutedCodexPayer::TargetKey).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_managed_codex_replacement_starts_once_on_an_unchanged_target() {
    waiting_for_a_routed_codex_replacement(true, RoutedCodexPayer::Unchanged).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_default_codex_replacement_starts_once_on_an_unchanged_target() {
    waiting_for_a_routed_codex_replacement(false, RoutedCodexPayer::Unchanged).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_codex_resume_can_return_to_the_old_default_after_an_unapproved_resume() {
    legacy_codex_resume_back_to_the_old_default(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_codex_resume_can_return_to_the_old_default_after_an_approved_resume() {
    legacy_codex_resume_back_to_the_old_default(true).await;
}

async fn set_legacy_codex_default(
    owner: &mut Client,
    picker: &mut Client,
    project: &str,
    role: &str,
    account: &Account,
) {
    ok(&owner
        .req("account.set_default", json!({"account_id":account.id}))
        .await);
    let resolution = picker
        .req(
            "account.resolve",
            json!({"project_id":project,"role_id":role,"client":"codex"}),
        )
        .await;
    let binding = &ok(&resolution)["binding"];
    assert_eq!(binding["resolved_by"], "client_default", "{resolution}");
    assert_eq!(binding["account_id"], account.id, "{resolution}");
}

fn assert_legacy_codex_resume(launch: &Launch, account: &Account, session: &str) {
    assert_eq!(launch.session, session);
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(account.home.as_os_str())
    );
    assert!(
        launch
            .args
            .windows(2)
            .any(|pair| pair[0] == "resume" && pair[1] == session),
        "the Codex fixture must receive the original session in the resume argv"
    );
}

async fn legacy_codex_resume_back_to_the_old_default(approved: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::create_codex(&mut owner, "source").await;
    let target = Account::create_codex(&mut owner, "target").await;
    for account in [&source, &target] {
        account.catalogue(&[MODEL]);
        if account.id == source.id || approved {
            super::paid_sign_in::trust_hooks(&core, account);
        }
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await);
        account.reading(&core, 20, now() + FIVE_HOURS);
    }
    let started = start_codex(&mut owner, &project, &source, "worker").await;
    assert_account(&started, &source);
    let terminal = &started["terminal"];
    let terminal_id = terminal["id"].as_str().unwrap();
    let role_id = started["role"]["id"].as_str().unwrap();
    assert_eq!(terminal["generation"], 1, "{started}");
    let first = launches.recv_timeout(BOUND).unwrap();
    let original = core.machine.identity_of(first.pid).unwrap();
    write_codex_rollout(&source, &first);
    let service = core.service();
    let history = service.ensure_codex_store().unwrap();
    let rollout = history.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        first.session
    ));
    put_thread(
        &history.join("sqlite/state_5.sqlite"),
        &first.session,
        "openai",
    );
    prove_codex(&core, terminal, &first, false).await;
    wait("generation 1 has the verified shared Codex session", || {
        let state = adapter(&core, terminal)?;
        let session = &state["binding"]["session"];
        (session["id"] == first.session
            && session["verification"] == "verified"
            && session["resumable"] == true)
            .then_some(())
    })
    .await;

    let shared = service.store_handle().unwrap();
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .project_account_plan(&project)
            .unwrap()
            .mode,
        crate::store::account_plan::AccountPlanMode::Legacy
    );
    under_lock(&core, || {
        core.db()
            .execute("DELETE FROM role_accounts WHERE role_id = ?1", [role_id])
            .unwrap();
    });
    let mut picker = directory_test_picker(&core).await;
    for account in [&source, &target] {
        set_legacy_codex_default(&mut owner, &mut picker, &project, role_id, account).await;
    }
    assert!(!service.codex_trust_pending(&source.id, true));
    assert_eq!(service.codex_trust_pending(&target.id, true), !approved);
    assert_eq!(core.machine.identity_of(first.pid), Some(original));

    let resume_args = |generation, account: &Account| {
        json!({"role_id":role_id,"expect_generation":generation,
            "session":"resume","expect_account_id":account.id})
    };
    let replacement = owner
        .mutation("agent.relaunch", resume_args(1, &target), Uuid::now_v7())
        .await;
    let replacement = ok(&replacement);
    let second_terminal = &replacement["terminal"];
    assert_eq!(replacement["role"]["id"], role_id);
    assert_eq!(second_terminal["id"], terminal_id);
    assert_eq!(second_terminal["generation"], 2);
    assert_account(replacement, &target);
    let second = launches.recv_timeout(BOUND).unwrap();
    assert_legacy_codex_resume(&second, &target, &first.session);
    assert!(core.machine.identity_of(first.pid).is_none());
    assert!(move_states(&core, terminal).is_empty());
    wait(
        "generation 2 is running with the pending Codex session",
        || {
            terminal_generation(&core, second_terminal, 2)?;
            let state = adapter(&core, second_terminal)?;
            let session = &state["binding"]["session"];
            (session["id"] == first.session && session["verification"] == "pending").then_some(())
        },
    )
    .await;
    if approved {
        prove_codex(&core, second_terminal, &second, true).await;
        wait("the approved replacement confirms its session", || {
            let state = adapter(&core, second_terminal)?;
            (state["binding"]["session"]["verification"] == "verified").then_some(())
        })
        .await;
    }

    let stopped = owner
        .mutation(
            "agent.stop",
            json!({"role_id":role_id,"expect_generation":2}),
            Uuid::now_v7(),
        )
        .await;
    let stopped = ok(&stopped);
    assert_eq!(stopped["terminal"]["state"], "exited", "{stopped}");
    let ended = shared
        .lock()
        .unwrap()
        .generation(terminal_id, 2)
        .unwrap()
        .unwrap();
    assert!(ended.ended_at.is_some(), "{ended:?}");
    assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
    assert!(core.machine.identity_of(second.pid).is_none());
    assert!(launches.try_recv().is_err());
    assert_eq!(
        crate::dialogue::codex::session_meta(&rollout).unwrap()["id"],
        first.session
    );
    let stopped_binding = adapter(&core, second_terminal).unwrap()["binding"]["session"].clone();

    set_legacy_codex_default(&mut owner, &mut picker, &project, role_id, &source).await;
    let answer = owner
        .mutation("agent.relaunch", resume_args(2, &source), Uuid::now_v7())
        .await;
    if answer["ok"] != true {
        let rows = shared
            .lock()
            .unwrap()
            .generations(Some(terminal_id))
            .unwrap();
        let launched_after_stop = launches.try_recv().is_ok();
        let refusal = &answer["error"];
        let refused_session = refusal["code"] == "not_resumable"
            && matches!(
                refusal["details"]["reason"].as_str(),
                Some("pending" | "unverified")
            )
            && rows.len() == 2
            && rows[1].ended_at.is_some()
            && !launched_after_stop;
        assert!(
            !refused_session,
            "the old default must resume the same Codex session after ordinary Stop: {answer}; stopped session: {stopped_binding}; two generations, no third launch"
        );
        panic!(
            "unexpected post-Stop result: {answer}; stopped session: {stopped_binding}; generations: {}; extra launch: {launched_after_stop}",
            rows.len()
        );
    }
    let resumed = ok(&answer);
    let third_terminal = &resumed["terminal"];
    assert_eq!(resumed["role"]["id"], role_id);
    assert_eq!(third_terminal["id"], terminal_id);
    assert_eq!(third_terminal["generation"], 3);
    assert_account(resumed, &source);
    let third = launches.recv_timeout(BOUND).unwrap();
    assert_legacy_codex_resume(&third, &source, &first.session);
    prove_codex(&core, third_terminal, &third, true).await;
    wait(
        "the old default has the same verified Codex session again",
        || {
            let state = adapter(&core, third_terminal)?;
            let session = &state["binding"]["session"];
            (session["id"] == first.session
                && session["verification"] == "verified"
                && session["resumable"] == true)
                .then_some(())
        },
    )
    .await;
    assert!(move_states(&core, terminal).is_empty());
    assert!(launches.try_recv().is_err());
}

enum RoutedCodexPayer {
    ForeignProvider,
    TargetKey,
    Unchanged,
}

async fn waiting_for_a_routed_codex_replacement(by_plan: bool, change: RoutedCodexPayer) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (project, source, started, launch, database) =
        started_with_shared_payer(&core, &mut owner, &launches).await;
    let terminal = &started["terminal"];
    let terminal_id = terminal["id"].as_str().unwrap();
    let role_id = started["role"]["id"].as_str().unwrap();
    let original = core.machine.identity_of(launch.pid).unwrap();
    let target = Account::create_codex(&mut owner, "target").await;
    target.catalogue(&[MODEL]);
    super::paid_sign_in::trust_hooks(&core, &target);
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":target.id}))
        .await);
    target.reading(&core, 20, now() + FIVE_HOURS);
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let mut picker = directory_test_picker(&core).await;
    if by_plan {
        plan(&core, &project, &[(&target, None)], &[], false);
        let preview = picker
            .req(
                "account.plan.preview",
                json!({"project_id":project,"role_id":role_id,"client":"codex","session":"resume"}),
            )
            .await;
        assert_eq!(ok(&preview)["next"]["account_id"], target.id, "{preview}");
        assert_eq!(ok(&preview)["next"]["transition"], "resume", "{preview}");
    } else {
        assert_eq!(
            shared
                .lock()
                .unwrap()
                .project_account_plan(&project)
                .unwrap()
                .mode,
            crate::store::account_plan::AccountPlanMode::Legacy
        );
        under_lock(&core, || {
            core.db()
                .execute("DELETE FROM role_accounts WHERE role_id = ?1", [role_id])
                .unwrap();
        });
        for account in [&source, &target] {
            ok(&owner
                .req("account.set_default", json!({"account_id":account.id}))
                .await);
            let resolved = picker
                .req(
                    "account.resolve",
                    json!({"project_id":project,"role_id":role_id,"client":"codex"}),
                )
                .await;
            assert_eq!(
                ok(&resolved)["binding"]["resolved_by"],
                "client_default",
                "{resolved}"
            );
            assert_eq!(
                ok(&resolved)["binding"]["account_id"],
                account.id,
                "{resolved}"
            );
        }
    }

    let cwd = core.root.path().canonicalize().unwrap().join("team");
    let mut env = crate::pty::lifecycle::terminal_environment(&service).unwrap();
    crate::accounts::billing_route::subscription_environment(AccountClient::Codex, &mut env);
    let read_payers = || {
        let accounts = {
            let store = shared.lock().unwrap();
            [&source, &target].map(|account| store.account(&account.id).unwrap().unwrap())
        };
        accounts.map(|account| {
            service
                .codex_conversation_payer(&account, &launch.session, &cwd, &env)
                .map(|payer| json!(payer))
        })
    };
    assert_eq!(
        read_payers(),
        [None, None],
        "both accounts are on the plan at the press"
    );
    assert!(move_states(&core, terminal).is_empty());

    let mut args = stop(&started);
    args["session"] = json!("resume");
    args["expect_account_id"] = json!(target.id);
    args["by_plan"] = json!(by_plan);
    args["wait_ms"] = json!(20_000);
    let mut replacement =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    tokio::select! {
        response = &mut replacement => panic!("replacement answered before waiting: {:?}", response.unwrap()),
        () = wait("the target replacement is waiting for the source to pause", || {
            (service.pty.test_pending_stops(terminal_id) == 1).then_some(())
        }) => {}
    }
    assert_eq!(core.machine.identity_of(launch.pid), Some(original.clone()));
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert!(launches.try_recv().is_err());

    let target_payer = match change {
        RoutedCodexPayer::ForeignProvider => {
            // Both accounts were admitted on the shared store. Give the source separate OpenAI
            // evidence now, so a fresh read of the source would miss the target's new payer.
            put_thread(
                &source.home.join("shared-state/state_5.sqlite"),
                &launch.session,
                "openai",
            );
            write_config(&source, CATALOGUE);
            assert_eq!(
                rusqlite::Connection::open(database)
                    .unwrap()
                    .execute(
                        "UPDATE threads SET model_provider = 'local-ollama' WHERE id = ?1",
                        [&launch.session],
                    )
                    .unwrap(),
                1
            );
            Some(json!({"kind":"way"}))
        }
        RoutedCodexPayer::TargetKey => {
            let mut other = core.owner().await;
            let updated = other
                .req(
                    "account.update",
                    json!({"account_id":target.id,"kind":"api_key"}),
                )
                .await;
            assert_eq!(ok(&updated)["account"]["kind"], "api_key", "{updated}");
            Some(json!({"kind":"key"}))
        }
        RoutedCodexPayer::Unchanged => None,
    };
    assert_eq!(
        read_payers(),
        [None, target_payer.clone()],
        "only the target's current payer decides whether the replacement may start"
    );

    {
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(terminal_id, 1).unwrap().unwrap();
        if let Some(last_write) = service.pty.test_prompt_last_write(terminal_id) {
            adapter.input(last_write);
        }
        adapter.binding.idle_confirmed_at = Some(crate::supervisor::timestamp(now()));
        store.save_claude(terminal_id, &adapter).unwrap();
    }

    let response = tokio::time::timeout(BOUND, replacement)
        .await
        .unwrap()
        .unwrap();
    assert!(move_states(&core, terminal).is_empty(), "{response}");
    if target_payer.is_none() || response["ok"] == true {
        // A baseline failure counts only after the target has actually launched.
        let result = ok(&response);
        assert_account(result, &target);
        assert_eq!(&result["terminal"]["id"], &terminal["id"], "{response}");
        assert_eq!(result["terminal"]["generation"], 2, "{response}");
        let resumed = launches
            .recv_timeout(BOUND)
            .expect("the replacement launched on the target");
        assert_eq!(resumed.session, launch.session, "{response}");
        assert_eq!(
            resumed.env.get(OsStr::new("CODEX_HOME")),
            Some(target.home.as_os_str())
        );
        assert!(core.machine.identity_of(launch.pid).is_none());
        assert!(launches.try_recv().is_err(), "{response}");
        assert!(
            target_payer.is_none(),
            "replacement started on the target with the changed payer {target_payer:?}: {response}"
        );
        return;
    }

    assert_eq!(core.machine.identity_of(launch.pid), Some(original));
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert_eq!(response["error"]["code"], "conflict", "{response}");
    assert_eq!(response["error"]["admitted"], true, "{response}");
    assert_eq!(
        response["error"]["details"]["state"], "terms_changed",
        "{response}"
    );
    assert!(
        shared
            .lock()
            .unwrap()
            .claude_generation(terminal_id, 2)
            .unwrap()
            .is_none()
    );
    assert!(launches.try_recv().is_err(), "{response}");
}

mod linked_payer {
    use super::*;
    use ade_platform::{HostOs, fake::fixture_file_symlink, host_os};

    #[derive(Clone, Copy, Debug)]
    enum History {
        OpenAi,
        ForeignRollout,
        ForeignRow,
        ForeignRowWithoutRollout,
        ThirdDirectory,
        LinkedRollout,
        LinkedUserHome,
        MissingRollout,
        WrongRolloutId,
        Unlinked,
        NoRow,
        Unreadable,
        OnlyOwnOpenAi,
        BothOpenAi,
        OwnForeign,
        NeitherRow,
        OwnUnreadable,
    }

    fn write_rollout(path: &Path, session: &str, provider: &str) {
        let meta = json!({"type":"session_meta","payload":{
            "id":session, "model_provider":provider,
        }});
        fs::write(path, format!("{meta}\n")).unwrap();
    }

    fn link_directory(target: &Path, link: &Path) {
        if host_os() != HostOs::Windows {
            assert!(fixture_file_symlink(target, link).unwrap());
        } else {
            let junction_paths = [link, target].map(|path| {
                ade_platform::portable::paths::strip_final_path(path.to_str().unwrap())
                    .unwrap()
                    .replace('/', "\\")
            });
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .args(junction_paths)
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J {}", link.display());
            assert!(ade_platform::is_junction(link, &link.symlink_metadata().unwrap()).unwrap());
        }
    }

    fn linked_history(core: &Core, account: &Account, session: &str, history: History) -> PathBuf {
        let service = core.service();
        let user_home = service.platform.paths.home();
        if matches!(history, History::LinkedUserHome) {
            let physical_home = user_home.with_file_name("physical-home");
            fs::rename(user_home, &physical_home).unwrap();
            link_directory(&physical_home, user_home);
            assert_eq!(user_home.canonicalize().unwrap(), physical_home);
        }
        let default = user_home.join(".codex");
        fs::create_dir(&default).unwrap();
        fs::write(
            account.home.join("config.toml"),
            format!("sqlite_home = '~/.codex'\n{CATALOGUE}\n"),
        )
        .unwrap();
        let original = account.home.join("sessions");
        let sessions = match history {
            History::Unlinked => original.clone(),
            History::ThirdDirectory => core.root.path().join("third/sessions"),
            _ => default.join("sessions"),
        };
        if !matches!(history, History::Unlinked) {
            fs::create_dir_all(sessions.parent().unwrap()).unwrap();
            fs::rename(&original, &sessions).unwrap();
            link_directory(&sessions, &original);
            for name in ["archived_sessions", "thread-writer-locks"] {
                fs::create_dir(default.join(name)).unwrap();
                link_directory(&default.join(name), &account.home.join(name));
            }
        }
        let rollout = sessions.join(format!(
            "2026/12/18/rollout-2026-12-18T00-00-00-{session}.jsonl"
        ));
        assert!(
            rollout.is_file(),
            "the fixture must start with its own rollout"
        );
        let database = default.join("state_5.sqlite");
        let own_database = account.home.join("state_5.sqlite");
        match history {
            History::ForeignRow | History::ForeignRowWithoutRollout => {
                put_thread(&database, session, "local-ollama");
            }
            History::NoRow => {
                put_thread(&database, "another-session", "openai");
                put_thread(&own_database, session, "local-ollama");
            }
            History::Unreadable => {
                fs::write(&database, "unreadable payer database").unwrap();
                put_thread(&own_database, session, "openai");
            }
            History::OnlyOwnOpenAi => {
                put_thread(&database, "another-session", "openai");
                put_thread(&own_database, session, "openai");
            }
            History::BothOpenAi => {
                put_thread(&database, session, "openai");
                put_thread(&own_database, session, "openai");
            }
            History::OwnForeign => {
                put_thread(&database, session, "openai");
                put_thread(&own_database, session, "local-ollama");
            }
            History::NeitherRow => {
                put_thread(&database, "another-session", "openai");
                put_thread(&own_database, "another-session", "local-ollama");
            }
            History::OwnUnreadable => {
                put_thread(&database, session, "openai");
                fs::write(&own_database, "unreadable payer database").unwrap();
            }
            _ => put_thread(&database, session, "openai"),
        }
        match history {
            History::ForeignRollout => write_rollout(&rollout, session, "local-ollama"),
            History::WrongRolloutId => write_rollout(&rollout, "another-session", "openai"),
            History::ForeignRowWithoutRollout | History::MissingRollout => {
                fs::remove_file(&rollout).unwrap();
            }
            History::LinkedRollout => {
                let target = core.root.path().join(format!("rollout-{session}.jsonl"));
                fs::rename(&rollout, &target).unwrap();
                assert!(fixture_file_symlink(&target, &rollout).unwrap());
            }
            _ => {}
        }
        rollout
    }

    async fn payer_at_a_limit(history: History, full: bool, subscription: bool) {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account =
            Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await;
        let (mut pm, automatic, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        linked_history(&core, &account, &session, history);

        let service = core.service();
        let (row, terminal) = {
            let shared = service.store_handle().unwrap();
            let store = shared.lock().unwrap();
            let role = store
                .role(automatic["role_id"].as_str().unwrap())
                .unwrap()
                .unwrap();
            let binding = role.session.unwrap();
            assert_eq!(binding.id.as_deref(), Some(session.as_str()));
            assert!(
                binding.resumable,
                "the fixture must retain its saved binding"
            );
            (
                store.account(&account.id).unwrap().unwrap(),
                role.terminal_id.unwrap(),
            )
        };
        assert!(
            crate::accounts::plain_home(&row.account),
            "the payer must use the adopted account"
        );
        let mut env = Environment::new();
        env.set("HOME", service.platform.paths.home().as_os_str());
        let billing = service.codex_resume_billing(&row, &session, true).unwrap();
        let admitted = service.prepare_plan_billing(
            &row,
            &core.root.path().join("team"),
            &mut env,
            billing,
            true,
        );

        let mut picker = directory_test_picker(&core).await;
        let resolve = picker
            .req(
                "account.resolve",
                json!({"project_id":project,"role_id":automatic["role_id"],
                    "client":"codex","account_id":account.id}),
            )
            .await;
        let planned = picker
            .req(
                "account.plan.preview",
                json!({"project_id":project,"role_id":automatic["role_id"],
                    "client":"codex","session":"resume"}),
            )
            .await;

        if full {
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1",
                        [&project],
                    )
                    .unwrap(),
                1
            );
        } else {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":account.id,"overage":"possible"}),
                )
                .await);
        }
        let at = now() - FIVE_HOURS;
        account.reading_at(&core, 20, at + FIVE_HOURS, at);
        let mut limits = json!({"rateLimits":{
            "limitId":"codex", "credits":{"hasCredits":false,"balance":"0","unlimited":false},
        }});
        if full {
            limits["rateLimits"]["rateLimitReachedType"] = json!("primary");
            limits["rateLimits"]["primary"] = json!({
                "usedPercent":100,"windowDurationMins":300,"resetsAt":now()/1000+3600,
            });
        }
        let limit_file = account.home.join(CODEX_LIMIT_ANSWER);
        fs::write(&limit_file, limits.to_string()).unwrap();
        let read = owner
            .req("account.read_limits", json!({"account_id":account.id}))
            .await;
        assert_eq!(
            ok(&read)["reading"]["verdict"],
            if full { "full" } else { "unknown" },
            "{read}"
        );

        let mut named = automatic.clone();
        named.as_object_mut().unwrap().remove("by_plan");
        named["account_id"] = json!(account.id);
        let response = owner
            .mutation("agent.relaunch", named.clone(), Uuid::now_v7())
            .await;
        assert!(
            launches.try_recv().is_err(),
            "the unconfirmed limit offer launched Codex"
        );
        let generation: i64 = core
            .db()
            .query_row(
                "SELECT generation FROM terminals WHERE id = ?1",
                [&terminal],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(generation, automatic["expect_generation"].as_i64().unwrap());
        let absent = matches!(
            history,
            History::MissingRollout
                | History::ForeignRowWithoutRollout
                | History::WrongRolloutId
                | History::LinkedRollout
        );
        let followup = if absent {
            fs::remove_file(&limit_file).unwrap();
            account.reading(&core, 20, now() + FIVE_HOURS);
            let reply = owner
                .mutation("agent.relaunch", named, Uuid::now_v7())
                .await;
            Some(reply)
        } else if matches!(
            history,
            History::NoRow
                | History::Unreadable
                | History::OnlyOwnOpenAi
                | History::BothOpenAi
                | History::OwnForeign
                | History::NeitherRow
                | History::OwnUnreadable
        ) {
            fs::remove_file(&limit_file).unwrap();
            account.reading(&core, 20, now() + FIVE_HOURS);
            plan(&core, &project, &[(&account, None)], &[], false);
            let reply = pm
                .mutation("agent.relaunch", automatic, Uuid::now_v7())
                .await;
            Some(reply)
        } else {
            None
        };
        let offer_key = if full {
            "confirm_full_limit"
        } else {
            "confirm_unknown_limit"
        };
        let details = &response["error"]["details"];
        let offer = &details[offer_key];
        println!(
            "{history:?} {offer_key}: admission={admitted}; resolve={resolve}; plan={planned}; offer={response}; continuation={followup:?}"
        );
        assert_eq!(
            ok(&resolve)["binding"]["account_id"],
            account.id,
            "{resolve}"
        );
        assert_eq!(response["error"]["admitted"], false, "{response}");
        assert_eq!(details["account_id"], account.id, "{response}");
        let offer_id_field = if full { "read_at" } else { "offer_id" };
        assert!(
            offer[offer_id_field].is_string(),
            "expected {offer_key}.{offer_id_field}: {response}"
        );

        if absent {
            let reply = followup.as_ref().unwrap();
            assert_eq!(reply["error"]["code"], "not_resumable", "{reply}");
            assert_eq!(reply["error"]["details"]["reason"], "missing", "{reply}");
        }
        let way = json!({"kind":"way"});
        let payer = if subscription { None } else { Some(&way) };
        let continued = followup.as_ref().map(|reply| reply["ok"] == true);
        assert_eq!(
            (
                ok(&resolve).get("paid_elsewhere"),
                ok(&planned).get("paid_elsewhere"),
                offer.get("paid_elsewhere"),
                admitted,
                continued,
            ),
            (
                payer,
                payer,
                payer,
                subscription,
                followup.as_ref().map(|_| subscription)
            ),
            "saved thread {session}: preview, plan preview, limit payer, subscription admission and continuation"
        );
        if let Some(reply) = followup {
            if subscription {
                assert_account(ok(&reply), &account);
                let resumed = launches.recv_timeout(BOUND).unwrap();
                assert_eq!(resumed.session, session);
                assert_eq!(
                    resumed.env.get(OsStr::new("CODEX_HOME")),
                    Some(account.home.as_os_str())
                );
            } else if !absent {
                assert_eq!(reply["error"]["code"], "no_account", "{reply}");
            }
        }
        assert!(
            launches.try_recv().is_err(),
            "unexpected additional Codex launch"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_openai_history_omits_the_payer_at_a_full_limit() {
        payer_at_a_limit(History::OpenAi, true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_openai_history_omits_the_payer_when_the_user_home_is_a_symlink() {
        if host_os() == HostOs::Linux {
            payer_at_a_limit(History::LinkedUserHome, true, true).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_openai_history_omits_the_payer_at_an_unknown_limit() {
        payer_at_a_limit(History::OpenAi, false, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_keeps_the_foreign_rollout_payer_over_an_openai_row() {
        payer_at_a_limit(History::ForeignRollout, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_keeps_the_foreign_row_over_an_openai_rollout() {
        payer_at_a_limit(History::ForeignRow, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_keeps_the_foreign_row_without_a_rollout() {
        payer_at_a_limit(History::ForeignRowWithoutRollout, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_does_not_prove_the_payer_from_a_third_directory() {
        payer_at_a_limit(History::ThirdDirectory, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_does_not_prove_the_payer_through_a_rollout_link() {
        if host_os() != HostOs::Windows {
            payer_at_a_limit(History::LinkedRollout, true, false).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_does_not_prove_the_payer_without_a_rollout() {
        payer_at_a_limit(History::MissingRollout, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_does_not_prove_the_payer_with_the_wrong_rollout_id() {
        payer_at_a_limit(History::WrongRolloutId, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unlinked_openai_history_keeps_its_payer_at_a_full_limit() {
        payer_at_a_limit(History::Unlinked, true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_keeps_the_foreign_own_row_when_the_configured_database_has_no_row() {
        payer_at_a_limit(History::NoRow, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_openai_history_warns_and_refuses_when_the_database_cannot_be_read() {
        payer_at_a_limit(History::Unreadable, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_payer_with_an_openai_row_only_in_the_account_database() {
        payer_at_a_limit(History::OnlyOwnOpenAi, true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_payer_with_openai_rows_in_both_databases() {
        payer_at_a_limit(History::BothOpenAi, true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_payer_keeps_the_other_provider_when_the_databases_disagree() {
        payer_at_a_limit(History::OwnForeign, true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_payer_uses_the_openai_rollout_with_no_row_in_either_database() {
        payer_at_a_limit(History::NeitherRow, true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_payer_warns_when_the_account_database_is_unreadable() {
        payer_at_a_limit(History::OwnUnreadable, true, false).await;
    }

    async fn replacement_at_a_pause(changes: bool) {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account =
            Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await;
        account.catalogue(&[MODEL]);
        account.reading(&core, 20, now() + FIVE_HOURS);
        let started = start_codex(&mut owner, &project, &account, "worker").await;
        let terminal = &started["terminal"];
        let id = terminal["id"].as_str().unwrap();
        let launch = launches.recv_timeout(BOUND).unwrap();
        let original = core.machine.identity_of(launch.pid).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, terminal, &launch, false).await;
        wait("the exact Codex session is resumable", || {
            let state = adapter(&core, terminal)?;
            let session = &state["binding"]["session"];
            (session["id"].as_str() == Some(launch.session.as_str())
                && session["verification"] == "verified"
                && session["resumable"] == true)
                .then_some(())
        })
        .await;
        let rollout = linked_history(&core, &account, &launch.session, History::OpenAi);
        let resolve = json!({
            "project_id":project,"role_id":started["role"]["id"],
            "client":"codex","account_id":account.id,
        });
        let mut picker = directory_test_picker(&core).await;
        let before = picker.req("account.resolve", resolve.clone()).await;

        let mut args = stop(&started);
        args["session"] = json!("resume");
        args["expect_account_id"] = json!(account.id);
        args["wait_ms"] = json!(20_000);
        let replacement =
            tokio::spawn(
                async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await },
            );
        let service = core.service();
        wait("replacement waiting for a pause", || {
            (service.pty.test_pending_stops(id) == 1).then_some(())
        })
        .await;
        if changes {
            write_rollout(&rollout, &launch.session, "local-ollama");
        }
        {
            let shared = service.store_handle().unwrap();
            let mut store = shared.lock().unwrap();
            let mut binding = store.claude_generation(id, 1).unwrap().unwrap();
            if let Some(last_write) = service.pty.test_prompt_last_write(id) {
                binding.input(last_write);
            }
            binding.binding.idle_confirmed_at = Some(crate::supervisor::timestamp(now()));
            store.save_claude(id, &binding).unwrap();
        }

        let reply = tokio::time::timeout(BOUND, replacement)
            .await
            .unwrap()
            .unwrap();
        let original_alive = core.machine.identity_of(launch.pid) == Some(original);
        let original_generation = terminal_generation(&core, terminal, 1).is_some();
        let next = if changes {
            Some(picker.req("account.resolve", resolve).await)
        } else {
            None
        };
        println!(
            "changed={changes}; before={before}; replacement={reply}; original_alive={original_alive}; generation_one_running={original_generation}; next={next:?}"
        );
        assert_eq!(ok(&before)["binding"]["account_id"], account.id);
        assert_eq!(
            (
                ok(&before).get("paid_elsewhere"),
                reply["ok"].as_bool(),
                original_alive,
                original_generation,
            ),
            (None, Some(!changes), changes, changes),
            "the press must have subscription proof and only an unchanged payer may replace its agent"
        );
        assert!(move_states(&core, terminal).is_empty());
        if let Some(next) = next {
            assert_eq!(reply["error"]["code"], "conflict", "{reply}");
            assert_eq!(
                reply["error"]["details"]["state"], "terms_changed",
                "{reply}"
            );
            assert_eq!(ok(&next)["paid_elsewhere"], json!({"kind":"way"}), "{next}");
        } else {
            assert_account(ok(&reply), &account);
            assert_eq!(ok(&reply)["terminal"]["generation"], 2, "{reply}");
            let resumed = launches.recv_timeout(BOUND).unwrap();
            assert_eq!(resumed.session, launch.session);
        }
        assert!(
            launches.try_recv().is_err(),
            "unexpected additional Codex launch"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_keeps_the_agent_when_the_rollout_payer_changes_at_a_pause() {
        replacement_at_a_pause(true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linked_history_replaces_once_when_the_rollout_payer_holds_at_a_pause() {
        replacement_at_a_pause(false).await;
    }

    async fn resume_linked_history_by_plan(history: History, subscription: bool) {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account =
            Account::register(&core, &mut owner, "adopted", AccountClient::Codex, false).await;
        let (mut pm, args, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        linked_history(&core, &account, &session, history);
        plan(&core, &project, &[(&account, None)], &[], false);

        let reply = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        if subscription {
            assert_eq!(reply["ok"], true, "{history:?}: {reply}");
            assert_account(ok(&reply), &account);
            let resumed = launches.recv_timeout(BOUND).unwrap();
            assert_eq!(resumed.session, session);
            assert_eq!(
                resumed.env.get(OsStr::new("CODEX_HOME")),
                Some(account.home.as_os_str())
            );
        } else {
            assert_eq!(reply["error"]["code"], "no_account", "{history:?}: {reply}");
        }
        assert!(launches.try_recv().is_err(), "{history:?}: {reply}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_plan_refuses_a_linked_foreign_rollout_with_an_openai_row() {
        resume_linked_history_by_plan(History::ForeignRollout, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_plan_resumes_linked_history_with_openai_in_both_databases() {
        resume_linked_history_by_plan(History::BothOpenAi, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_plan_resumes_linked_history_with_openai_only_in_the_own_database() {
        resume_linked_history_by_plan(History::OnlyOwnOpenAi, true).await;
    }
}

mod configured_sqlite_payer {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Home {
        Adopted,
        Assigned,
        Legacy,
    }

    async fn account_with_home(core: &Core, owner: &mut Client, home: Home) -> Account {
        if matches!(home, Home::Adopted) {
            return Account::register(core, owner, "adopted", AccountClient::Codex, false).await;
        }
        let account = Account::create_codex(owner, "created").await;
        let store = core.service().ensure_codex_store().unwrap();
        let marker = store.join("homes").join(&account.id);
        assert!(marker.is_dir(), "created Codex store marker is missing");
        for name in ["sessions", "archived_sessions"] {
            let link = account.home.join(name);
            assert!(link.symlink_metadata().unwrap().is_symlink());
            assert_eq!(
                link.canonicalize().unwrap(),
                store.join(name).canonicalize().unwrap()
            );
            if matches!(home, Home::Legacy) {
                fs::rename(&link, core.root.path().join(format!("former-{name}"))).unwrap();
                fs::create_dir(&link).unwrap();
            }
        }
        if matches!(home, Home::Legacy) {
            // Pre-store created homes have real history directories and no list entry.
            fs::remove_dir(marker).unwrap();
        }
        account
    }

    fn rollout_path(account: &Account, session: &str) -> PathBuf {
        account.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{session}.jsonl"
        ))
    }

    #[derive(Clone, Copy, Debug)]
    enum History {
        OpenAi,
        Foreign,
        Unreadable,
        MissingProvider,
    }

    async fn check_payer(home: Home, history: History) {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_home(&core, &mut owner, home).await;
        let (mut pm, automatic, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        plan(&core, &project, &[(&account, None)], &[], false);
        write_config(&account, CATALOGUE);
        put_thread(
            &account.home.join("shared-state/state_5.sqlite"),
            &session,
            "openai",
        );
        let rollout = rollout_path(&account, &session);
        assert!(rollout.is_file());
        let record = match history {
            History::OpenAi => None,
            History::Foreign => Some(
                json!({"type":"session_meta","payload":{
                    "id":session,"model_provider":"local-ollama",
                }})
                .to_string(),
            ),
            History::Unreadable => Some("not-json".to_owned()),
            History::MissingProvider => Some(
                json!({"type":"session_meta","payload":{
                    "id":session,
                }})
                .to_string(),
            ),
        };
        if let Some(record) = record {
            fs::write(rollout, format!("{record}\n")).unwrap();
        }

        let mut picker = directory_test_picker(&core).await;
        let named_preview = picker
            .req(
                "account.resolve",
                json!({"project_id":project,"role_id":automatic["role_id"],
                    "client":"codex","account_id":account.id}),
            )
            .await;
        let plan_preview = picker
            .req(
                "account.plan.preview",
                json!({"project_id":project,"role_id":automatic["role_id"],
                    "client":"codex","session":"resume"}),
            )
            .await;
        assert_eq!(ok(&named_preview)["binding"]["account_id"], account.id);

        assert_eq!(
            core.db()
                .execute(
                    "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1",
                    [&project],
                )
                .unwrap(),
            1
        );
        let at = now() - FIVE_HOURS;
        account.reading_at(&core, 20, at + FIVE_HOURS, at);
        let limit_file = account.home.join(CODEX_LIMIT_ANSWER);
        fs::write(
            &limit_file,
            json!({"rateLimits":{
                "limitId":"codex","rateLimitReachedType":"primary",
                "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":now()/1000+3600},
                "credits":{"hasCredits":false,"balance":"0","unlimited":false},
            }})
            .to_string(),
        )
        .unwrap();
        let read = owner
            .req("account.read_limits", json!({"account_id":account.id}))
            .await;
        assert_eq!(ok(&read)["reading"]["verdict"], "full", "{read}");

        let mut named = automatic.clone();
        named.as_object_mut().unwrap().remove("by_plan");
        named["account_id"] = json!(account.id);
        let offer_reply = owner
            .mutation("agent.relaunch", named, Uuid::now_v7())
            .await;
        let details = &offer_reply["error"]["details"];
        let offer = &details["confirm_full_limit"];
        assert_eq!(offer_reply["error"]["admitted"], false, "{offer_reply}");
        assert_eq!(details["account_id"], account.id, "{offer_reply}");
        assert!(offer["read_at"].is_string(), "{offer_reply}");
        assert!(
            launches.try_recv().is_err(),
            "the limit offer launched Codex"
        );

        fs::remove_file(&limit_file).unwrap();
        account.reading(&core, 20, now() + FIVE_HOURS);
        plan(&core, &project, &[(&account, None)], &[], false);
        let reply = pm
            .mutation("agent.relaunch", automatic, Uuid::now_v7())
            .await;
        let launched = if reply["ok"] == true {
            Some(launches.recv_timeout(BOUND).unwrap())
        } else {
            launches.try_recv().ok()
        };
        let unknown = json!({"kind":"way"});
        let blocked = !matches!(history, History::OpenAi);
        let expected_payer = blocked.then_some(&unknown);
        assert_eq!(
            (
                ok(&named_preview).get("paid_elsewhere"),
                ok(&plan_preview).get("paid_elsewhere"),
                offer.get("paid_elsewhere"),
                reply["ok"].as_bool(),
                launched.as_ref().map(|launch| launch.session.as_str()),
            ),
            (
                expected_payer,
                expected_payer,
                expected_payer,
                Some(!blocked),
                (!blocked).then_some(session.as_str()),
            ),
            "{home:?} {history:?} session {session}: named preview={named_preview}; plan preview={plan_preview}; limit offer={offer_reply}; unattended reply={reply}"
        );
        if blocked {
            assert_eq!(reply["error"]["code"], "no_account", "{reply}");
        } else {
            assert_account(ok(&reply), &account);
        }
        assert!(
            launches.try_recv().is_err(),
            "unexpected Codex launch: {reply}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_home_with_configured_sqlite_rejects_a_foreign_rollout() {
        check_payer(Home::Adopted, History::Foreign).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_assigned_home_with_configured_sqlite_rejects_a_foreign_rollout() {
        check_payer(Home::Assigned, History::Foreign).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_legacy_home_with_configured_sqlite_rejects_a_foreign_rollout() {
        check_payer(Home::Legacy, History::Foreign).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_home_with_configured_sqlite_resumes_an_openai_rollout_silently() {
        check_payer(Home::Adopted, History::OpenAi).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_assigned_home_with_configured_sqlite_resumes_an_openai_rollout_silently() {
        check_payer(Home::Assigned, History::OpenAi).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_legacy_home_with_configured_sqlite_resumes_an_openai_rollout_silently() {
        check_payer(Home::Legacy, History::OpenAi).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_home_with_configured_sqlite_rejects_an_unreadable_rollout() {
        check_payer(Home::Adopted, History::Unreadable).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_home_with_configured_sqlite_rejects_a_rollout_without_a_provider() {
        check_payer(Home::Adopted, History::MissingProvider).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_home_with_configured_sqlite_cannot_resume_a_missing_rollout() {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_home(&core, &mut owner, Home::Adopted).await;
        let (_, mut args, session) =
            stopped_session(&core, &mut owner, &launches, &account, &project).await;
        write_config(&account, CATALOGUE);
        put_thread(
            &account.home.join("shared-state/state_5.sqlite"),
            &session,
            "openai",
        );
        fs::remove_file(rollout_path(&account, &session)).unwrap();

        args.as_object_mut().unwrap().remove("by_plan");
        args["account_id"] = json!(account.id);
        let reply = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        assert_eq!(reply["error"]["code"], "not_resumable", "{reply}");
        assert_eq!(reply["error"]["details"]["reason"], "missing", "{reply}");
        assert!(launches.try_recv().is_err(), "{reply}");
    }
}
