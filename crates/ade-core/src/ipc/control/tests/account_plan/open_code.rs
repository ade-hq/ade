//! What the replacement of an OpenCode role says before it starts (adapters.md 6.8). OpenCode keeps
//! a session in the database of the account's home, so there is no file for ADE to look for.
use super::{
    role_profile::start_args,
    unknown_cost::{MODEL, fake_opencode_with},
    *,
};

/// The role's running agent and its accounts, as the store has them for OpenCode.
pub(super) fn on_opencode(core: &Core, started: &Value, pair: &Pair) {
    let mut db = core.db();
    let stored = db.transaction().unwrap();
    for account in [&pair.first, &pair.second] {
        let changed = stored.execute(
            "UPDATE accounts SET client = 'open_code2' WHERE id = ?1",
            [&account.id],
        );
        assert_eq!(changed.unwrap(), 1);
    }
    let role = stored.execute(
        "UPDATE roles SET client = 'open_code2' WHERE id = ?1",
        [started["role"]["id"].as_str()],
    );
    let generation = stored.execute(
        "UPDATE generations SET launch = json_set(launch,
           '$.client', 'open_code2', '$.session_id', 'ses_fixture',
           '$.adapter.binding.client', 'open_code2',
           '$.adapter.binding.session.client', 'open_code2',
           '$.adapter.binding.session.id', 'ses_fixture')
         WHERE terminal_id = ?1 AND n = 1",
        [started["terminal"]["id"].as_str()],
    );
    assert_eq!((role.unwrap(), generation.unwrap()), (1, 1));
    stored.commit().unwrap();
}

/// Event: the person opens the replacement of a working OpenCode role and goes on with its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_calls_no_opencode_session_missing() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = owner
        .mutation("agent.start", start_args(&pair, "worker"), Uuid::now_v7())
        .await;
    let started = ok(&response).clone();
    let launch = last_launch(&core);
    let _peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    on_opencode(&core, &started, &pair);

    // On another account the session is not there, and the words for it are not Codex's.
    for (account, available, via, reasons) in [
        (&pair.first, true, json!("relaunch"), json!([])),
        (&pair.second, false, Value::Null, json!(["plain_home"])),
    ] {
        let response = owner
            .req(
                "agent.handover_pack",
                json!({"role_id":started["role"]["id"],
                    "target":{"session":"resume", "account_id":account.id}}),
            )
            .await;
        let resume = &ok(&response)["resume"];
        assert_eq!(resume["reasons"], reasons, "{response}");
        assert_eq!(resume["available"], available, "{response}");
        assert_eq!(resume["via"], via, "{response}");
    }
}

/// Event: the person took the model out of their settings file while the agent worked, and only the
/// settings of the account's sign-in still name one. ADE does not see those, and the role's own
/// server, which does, ends before the new agent starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_does_not_count_on_the_server_that_it_ends() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let named = json!({"model":MODEL});
    let (servers, launches) =
        fake_opencode_with(&core, vec![json!({"type":"document", "info":named})]);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    let settings = account.home.join("config/opencode/opencode.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, named.to_string()).unwrap();
    let mut args = start_args(&pair, "worker");
    args["client"] = json!(client);
    args["account_id"] = json!(account.id);
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    launches.recv_timeout(BOUND).unwrap();

    fs::remove_file(&settings).unwrap();
    let press = json!({"role_id":started["role"]["id"], "expect_generation":1, "grace_ms":0,
        "session":"new", "client":client, "account_id":account.id,
        "handover":{"note":"skip", "confirm":true}});
    let refused = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let error = &refused["error"];
    assert_eq!(error["code"], "unsupported", "{refused}");
    let reason = &error["details"]["reason"];
    assert_eq!(reason, "opencode_model_not_chosen", "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
    assert_eq!(servers.load(Ordering::SeqCst), 1);
    assert!(launches.try_recv().is_err());
    let handovers = "SELECT count(*) FROM role_handovers";
    let handovers: i64 = core
        .db()
        .query_row(handovers, [], |row| row.get(0))
        .unwrap();
    assert_eq!(handovers, 0);
}

/// Event: the person closes the sign-in with Ctrl+C, tries again and signs in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_counts_once_its_command_has_stored_one() {
    use ade_platform::ExitStatus;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let changed = core.db().execute(
        "UPDATE accounts SET client = 'open_code2', sign_in = json_object('state', 'unknown',
           'source', 'none', 'method', NULL, 'identity', NULL, 'plan', NULL, 'expires_at', NULL,
           'checked_at', NULL) WHERE id = ?1",
        [&pair.first.id],
    );
    assert_eq!(changed.unwrap(), 1);
    for (status, state, source) in [
        (Some(ExitStatus::UnixCode { code: 130 }), "unknown", "none"),
        (Some(ExitStatus::UnixCode { code: 1 }), "unknown", "none"),
        (None, "unknown", "none"),
        (
            Some(ExitStatus::UnixCode { code: 0 }),
            "configured",
            "credential_present",
        ),
        // Signed in once, a later attempt that is left does not undo it.
        (
            Some(ExitStatus::UnixCode { code: 130 }),
            "configured",
            "credential_present",
        ),
    ] {
        core.service()
            .sign_in_tab_exited(&pair.first.id, status.as_ref());
        let listed = owner.req("account.list", json!({})).await;
        let account = ok(&listed)["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|account| account["id"] == pair.first.id.as_str())
            .unwrap()
            .clone();
        assert_eq!(account["sign_in"]["state"], state, "{status:?} {account}");
        assert_eq!(account["sign_in"]["source"], source, "{status:?}");
    }
}

/// Event: the person types a provider's key in the sign-in tab of an account that pays by use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_typed_in_the_tab_counts_and_the_account_stays_metered() {
    use ade_platform::ExitStatus;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let id = pair.first.id.as_str();
    for kind in ["api_key", "prepaid"] {
        let changed = core.db().execute(
            "UPDATE accounts SET client = 'open_code2', kind = ?2, sign_in = json_object(
               'state', 'unknown', 'source', 'none', 'method', NULL, 'identity', NULL,
               'plan', NULL, 'expires_at', NULL, 'checked_at', NULL) WHERE id = ?1",
            [id, kind],
        );
        assert_eq!(changed.unwrap(), 1);
        core.service()
            .sign_in_tab_exited(id, Some(&ExitStatus::UnixCode { code: 0 }));

        let listed = owner.req("account.list", json!({})).await;
        let limits = owner.req("usage.limits", json!({})).await;
        let row = |response: &Value, name: &str| {
            let accounts = ok(response)["accounts"].as_array().unwrap().clone();
            let mut accounts = accounts.into_iter();
            accounts.find(|account| account[name] == id).unwrap()
        };
        let account = row(&listed, "id");
        assert_eq!(account["sign_in"]["state"], "configured", "{account}");
        assert_eq!(account["kind"], kind, "{account}");
        assert_eq!(row(&limits, "account_id")["metered"], true, "{kind}");
    }
}

/// Event: the person stops an agent that ran on their own model server and starts its role by key
/// on Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_role_of_a_persons_server_starts_by_key_on_claude_code() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = ok(&start(&mut owner, &pair.project, "worker").await).clone();
    last_launch(&core);
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    let local = json!({"address":"http://127.0.0.1:1/v1", "model":"work"});
    kept_on_server(&core, &started, &local);

    let response = start(&mut owner, &pair.project, "worker").await;
    let role = &ok(&response)["role"];
    assert_eq!(role["client"], "claude_code", "{response}");
    assert_eq!(role["local"], Value::Null, "{response}");
    let launch = last_launch(&core);
    assert!(
        !launch.args.iter().any(|arg| arg.contains("ade-local")),
        "{:?}",
        launch.args
    );
}

/// Event: the same on an OpenCode account, with no model named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_role_of_a_persons_server_takes_no_local_model_to_an_account() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let named = json!({"model":MODEL});
    let (_, launches) = fake_opencode_with(&core, vec![json!({"type":"document", "info":named})]);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    let settings = account.home.join("config/opencode/opencode.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, named.to_string()).unwrap();
    let started = ok(&start(&mut owner, &pair.project, "worker").await).clone();
    last_launch(&core);
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    let local = json!({"address":"http://127.0.0.1:1/v1", "model":"work"});
    kept_on_server(&core, &started, &local);

    let mut args = start_args(&pair, "worker");
    args["client"] = json!(client);
    args["account_id"] = json!(account.id);
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let role = &ok(&response)["role"];
    launches.recv_timeout(BOUND).unwrap();
    assert_eq!(role["local"], Value::Null, "{response}");
    let model = role["model"].as_str().unwrap_or_default();
    assert!(!model.starts_with("ade-local/"), "{response}");
}

/// Event: an agent starts by key a role that the wizard saved on the person's server and that has
/// not started yet. It is asked for on that server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_role_of_a_persons_server_is_started_on_it() {
    if crate::agents::opencode::local::available().is_err() {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let (worker, _) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.second.id,
            "worker",
            "worker",
        )
        .await;
    ok(&owner
        .mutation("agent.stop", stop(&worker), Uuid::now_v7())
        .await);
    let local = json!({"address":"http://127.0.0.1:1/v1", "model":"work"});
    kept_on_server(&core, &worker, &local);
    let waiting = "UPDATE roles SET state = 'never_started' WHERE id = ?1";
    let role = worker["role"]["id"].as_str();
    core.db().execute(waiting, [role]).unwrap();

    let args = json!({"project_id":pair.project, "role":{"key":"worker","title":"worker"},
        "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    let pending = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
    let listed = owner.req("control.approval.list", json!({})).await;
    let card = &ok(&listed)["approvals"][0];
    assert_eq!(card["subject"]["terms"]["local"], local, "{listed}");
}
