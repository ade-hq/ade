//! The language a role answers in, through real launches (control.md 4.1, adapters.md 2.1.2).
use super::*;
use crate::{
    ipc::control::grants,
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        requests::Request,
    },
};

/// What the launch asks Claude Code for, in the settings file ADE wrote for it.
pub(super) fn language(launch: &Launch) -> Value {
    let at = launch
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .expect("the launch has ADE's settings");
    let settings = fs::read_to_string(&launch.args[at + 1]).unwrap();
    serde_json::from_str::<Value>(&settings).unwrap()["language"].clone()
}

pub(super) fn start_args(pair: &Pair, key: &str) -> Value {
    json!({"project_id":pair.project, "role":{"key":key,"title":key}, "client":"claude_code",
           "cwd":{"kind":"project"}, "control":{"set":"worker"}})
}

/// Where OpenCode does not start, that is the reason of every refusal, whatever else is wrong.
pub(super) fn opencode_refusal<'a>(code: &'a str, reason: &'a str) -> (&'a str, &'a str) {
    if AccountClient::OpenCode2.definition().launch_available {
        (code, reason)
    } else {
        ("unsupported", "qualification_pending")
    }
}

pub(super) async fn relaunch(
    owner: &mut Client,
    launch: &Value,
    session: &str,
    more: Value,
) -> Value {
    ok(&owner
        .mutation("agent.stop", stop(launch), Uuid::now_v7())
        .await);
    let mut args = stop(launch);
    args["session"] = json!(session);
    args.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

async fn saved(owner: &mut Client, project: &str, role: &Value) -> Value {
    let response = owner.req("role.list", json!({"project_id":project})).await;
    let roles = ok(&response)["roles"].as_array().unwrap();
    let role = roles.iter().find(|row| &row["id"] == role).unwrap();
    role["profile"]["answer_language"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_launch_asks_for_the_saved_language() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let settings = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ui-settings.json");
    fs::write(settings, r#"{"language":"en"}"#).unwrap();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;

    // A PM without a saved language launches in the interface's language.
    let mut args = start_args(&pair, "plain");
    args["control"]["set"] = json!("pm");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let plain = ok(&response).clone();
    assert_eq!(language(&last_launch(&core)), "English");
    assert!(plain["role"].get("profile").is_none());
    assert_eq!(
        plain["terminal"]["agent"]["profile"],
        json!({"answer_language":"en"})
    );

    let mut args = start_args(&pair, "pm");
    args["control"]["set"] = json!("pm");
    args["profile"] = json!({"answer_language":"ru"});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let first = last_launch(&core);
    assert_eq!(language(&first), "Russian");
    let asked = json!({"answer_language":"ru"});
    assert_eq!(started["role"]["profile"], asked);
    assert_eq!(started["terminal"]["agent"]["profile"], asked);

    // A resume that names no language keeps it.
    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    let resumed = relaunch(&mut owner, &started, "resume", json!({})).await;
    let second = last_launch(&core);
    assert_resume(&second, &pair.first, &first);
    assert_eq!(language(&second), "Russian");

    // So does the move of the session to the next account.
    let terminal = &resumed["terminal"];
    let mut peer = verified_claude(&core, terminal, &second, true).await;
    idle(&core, &mut peer, terminal, &second).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &pair.project);
    let moved = last_launch(&core);
    assert_resume(&moved, &pair.second, &second);
    assert_eq!(language(&moved), "Russian");
    let current = json!({"id":terminal["id"],"generation":3});
    let peer = verified_claude(&core, &current, &moved, true).await;
    wait("the move to settle", || {
        (move_states(&core, terminal) == ["done"]).then_some(())
    })
    .await;

    // The core forgets nothing over its own restart, and a clear returns to the interface's language.
    drop(peer);
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    let role = &started["role"]["id"];
    assert_eq!(saved(&mut owner, &pair.project, role).await, "ru");
    // The plan's move saved no account for the role, and the project's first one is full.
    let again = json!({"role_id":role,"expect_generation":3,"session":"new",
        "account_id":pair.second.id});
    let response = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    let fresh = ok(&response).clone();
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_eq!(language(&launch), "Russian");
    let cleared = relaunch(
        &mut owner,
        &fresh,
        "new",
        json!({"profile":{"answer_language":null}}),
    )
    .await;
    assert_eq!(language(&last_launch(&core)), "English");
    assert!(cleared["role"].get("profile").is_none());
    assert_eq!(saved(&mut owner, &pair.project, role).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_russian_interface_gives_the_pm_and_worker_their_audience_language() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let settings = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ui-settings.json");
    fs::write(settings, r#"{"language":"ru"}"#).unwrap();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;

    for (set, effective, instruction) in [
        (
            "pm",
            "Russian",
            "Speak with the owner in Russian, unless they write to you in another language.",
        ),
        (
            "worker",
            "English",
            "When the owner writes to you directly, reply in their language.",
        ),
    ] {
        let mut args = start_args(&pair, set);
        args["control"]["set"] = json!(set);
        if set == "worker" {
            args["profile"] = json!({"answer_language":"ru"});
        }
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response);
        let launch = last_launch(&core);
        assert_eq!(language(&launch), effective);
        let text = launch
            .args
            .windows(2)
            .find(|pair| pair[0] == "--append-system-prompt")
            .unwrap()[1]
            .as_str();
        assert_eq!(text.matches(instruction).count(), 1);
        assert_eq!(
            text.matches("Use English if that file gives no clear language for this work.")
                .count(),
            1
        );
        assert!(!launch.args.iter().any(|arg| arg == "--"));
        if set == "worker" {
            assert_eq!(started["role"]["profile"]["answer_language"], "ru");
            let same = relaunch(&mut owner, started, "new", json!({})).await;
            assert_eq!(language(&last_launch(&core)), "English");
            assert_eq!(same["role"]["profile"]["answer_language"], "ru");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reboot_recovery_asks_for_the_saved_language() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut args = start_args(&pair, "worker");
    args["profile"] = json!({"answer_language":"en"});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let source = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    drop(peer);
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.first, &source);
    assert_eq!(language(&successor), "English");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_change_waits_for_the_next_launch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    fs::write(
        core.service()
            .platform
            .paths
            .dirs()
            .state
            .join("ui-settings.json"),
        r#"{"language":"en"}"#,
    )
    .unwrap();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut args = start_args(&pair, "pm");
    args["control"]["set"] = json!("pm");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    last_launch(&core);
    assert_eq!(
        started["terminal"]["agent"]["profile"]["answer_language"],
        "en"
    );
    let role = &started["role"]["id"];

    let set = |language: Value| json!({"role_id":role,"answer_language":language});
    let response = owner.req("role.set_profile", set(json!("ru"))).await;
    let first = ok(&response)["role"].clone();
    assert_eq!(first["profile"], json!({"answer_language":"ru"}));
    // The same value again writes nothing.
    let response = owner.req("role.set_profile", set(json!("ru"))).await;
    assert_eq!(ok(&response)["role"]["updated_at"], first["updated_at"]);
    // The running generation keeps what it was started with.
    assert_eq!(
        adapter(&core, &started["terminal"]).unwrap()["binding"]["profile"],
        started["terminal"]["agent"]["profile"],
    );
    assert_no_launch(&core);

    let next = relaunch(&mut owner, &started, "new", json!({})).await;
    assert_eq!(language(&last_launch(&core)), "Russian");
    assert_eq!(
        next["terminal"]["agent"]["profile"],
        json!({"answer_language":"ru"})
    );

    let response = owner.req("role.set_profile", set(Value::Null)).await;
    assert!(ok(&response)["role"].get("profile").is_none());
    let rows: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM role_profiles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);

    let missing = json!({"role_id":Uuid::now_v7(),"answer_language":"ru"});
    let response = owner.req("role.set_profile", missing).await;
    assert_eq!(response["error"]["code"], "not_found", "{response}");
}

/// Event: a PM that read a repository's text raises its own workers with what the text asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_brings_or_saves_a_language() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut callers = Vec::new();
    let mut roles = Vec::new();
    for key in ["pm", "lead", "worker"] {
        let (started, process) = core
            .launch(&mut owner, &pair.project, &pair.first.id, key, key)
            .await;
        callers.push(core.capability(&process).await.0);
        roles.push(started);
    }
    let (outside, _) = core
        .hello(
            core.owner_pid,
            Some(json!({"scheme":"cli-approval"})),
            FEATURES,
        )
        .await;
    callers.push(outside);
    let worker = &roles[2];
    let role = &worker["role"]["id"];

    for caller in &mut callers {
        // The shape is judged first and for everyone alike.
        for profile in [
            json!({}),
            json!({"answer_language":"de"}),
            json!({"permission":"none"}),
        ] {
            let mut start = start_args(&pair, "child");
            start["profile"] = profile.clone();
            let mut set = profile;
            set["role_id"] = role.clone();
            for response in [
                caller.mutation("agent.start", start, Uuid::now_v7()).await,
                caller.req("role.set_profile", set).await,
            ] {
                assert_eq!(response["error"]["code"], "invalid_argument", "{response}");
            }
        }
        // A clear is as much the owner's as a language, and OpenCode is no other answer.
        for (language, client) in [
            (json!("ru"), "claude_code"),
            (Value::Null, "claude_code"),
            (json!("en"), "open_code2"),
        ] {
            let mut start = start_args(&pair, "child");
            start["client"] = json!(client);
            start["profile"] = json!({"answer_language":language});
            let mut again = stop(worker);
            again["session"] = json!("new");
            again["client"] = json!(client);
            again["profile"] = json!({"answer_language":language});
            let set = json!({"role_id":role,"answer_language":language});
            for response in [
                caller.mutation("agent.start", start, Uuid::now_v7()).await,
                caller
                    .mutation("agent.relaunch", again, Uuid::now_v7())
                    .await,
                caller.req("role.set_profile", set).await,
            ] {
                reason(&response, "owner_only");
            }
        }
    }
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &worker["terminal"], 1).is_some());
    let count = |table: &str| -> i64 {
        core.db()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(count("roles"), 3);
    assert_eq!(count("role_profiles"), 0);
    let approvals = owner.req("control.approval.list", json!({})).await;
    assert_eq!(ok(&approvals)["approvals"], json!([]), "{approvals}");

    // The paired phone is the owner too.
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        ..ipc::owner_principal(AuthScheme::Peer)
    };
    let request: Request = serde_json::from_value(json!({
        "t":"req","id":1,"op":"role.set_profile","args":{"role_id":role,"answer_language":"ru"},
    }))
    .unwrap();
    grants::coarse(&Caller::Owner, &phone, "role.set_profile", &request, true).unwrap();
}

/// A start on OpenCode that is refused comes before anything stops and saves no language, and a role
/// that is on OpenCode takes one like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_start_on_opencode_stops_nothing_and_saves_no_language() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut args = start_args(&pair, "pm");
    args["control"]["set"] = json!("pm");
    args["profile"] = json!({"answer_language":"ru"});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    last_launch(&core);
    let role = &started["role"]["id"];

    let mut start = start_args(&pair, "child");
    start["client"] = json!("open_code2");
    // With an account of its own the start does not ask the plan for another client.
    start["account_id"] = json!(pair.first.id);
    start["profile"] = json!({"answer_language":"en"});
    let mut again = json!({"role_id":role,"expect_generation":1,"session":"new",
        "client":"open_code2","profile":{"answer_language":"en"}});
    let plain = owner
        .mutation("agent.relaunch", again.clone(), Uuid::now_v7())
        .await;
    again["handover"] = json!({"confirm":true,"note":"skip"});
    let handover = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    let new = owner
        .mutation("agent.start", start.clone(), Uuid::now_v7())
        .await;
    for (response, code, reason) in [
        (&plain, "no_account", "no_account_in_plan"),
        (&handover, "no_account", "no_account_in_plan"),
        (&new, "invalid_argument", "client_mismatch"),
    ] {
        let expected = opencode_refusal(code, reason);
        assert_eq!(response["error"]["code"], expected.0, "{response}");
        let given = &response["error"]["details"]["reason"];
        assert_eq!(given, expected.1, "{response}");
    }
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
    assert_eq!(saved(&mut owner, &pair.project, role).await, "ru");

    core.db()
        .execute(
            "UPDATE roles SET client = 'open_code2' WHERE id = ?1",
            [role.as_str()],
        )
        .unwrap();
    let set = |language: Value| json!({"role_id":role,"answer_language":language});
    ok(&owner.req("role.set_profile", set(json!("en"))).await);
    assert_eq!(saved(&mut owner, &pair.project, role).await, "en");
    ok(&owner.req("role.set_profile", set(Value::Null)).await);
    assert_eq!(saved(&mut owner, &pair.project, role).await, Value::Null);
}
