//! What a role's client may do without asking, through real launches (control.md 4.1 and 6.4).
use super::{
    role_profile::{language, opencode_refusal, relaunch, start_args},
    *,
};

const FORBID: &str = r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#;

fn full_access(launch: &Launch) -> bool {
    launch
        .args
        .windows(2)
        .any(|pair| pair == ["--permission-mode", "bypassPermissions"])
}

fn full() -> Value {
    json!({"answer_language":null,"permission":"full"})
}

fn forbid(account: &Account) -> PathBuf {
    let settings = account.home.join("settings.json");
    fs::write(&settings, FORBID).unwrap();
    settings
}

fn assert_blocked(response: &Value) {
    assert_eq!(response["error"]["code"], "unsupported", "{response}");
    assert_eq!(
        response["error"]["details"],
        json!({"what":"permission_profile_blocked","client":"claude_code"}),
        "{response}"
    );
}

async fn start_full(owner: &mut Client, pair: &Pair) -> Value {
    let mut args = start_args(pair, "worker");
    args["profile"] = json!({"permission":"full"});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

async fn profile(owner: &mut Client, pair: &Pair) -> Value {
    let response = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    ok(&response)["roles"][0]["profile"].clone()
}

/// The project's one tab, as the window reads it.
async fn tab(owner: &mut Client, pair: &Pair) -> Value {
    let response = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    ok(&response)["terminals"][0].clone()
}

async fn set(owner: &mut Client, role: &Value, patch: Value) -> Value {
    let mut args = patch;
    args["role_id"] = role.clone();
    owner.req("role.set_profile", args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_launch_carries_the_saved_full_access() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_full(&mut owner, &pair).await;
    let first = last_launch(&core);
    assert!(full_access(&first), "{:?}", first.args);
    assert_eq!(started["role"]["profile"], full());
    assert_eq!(
        started["terminal"]["agent"]["profile"],
        json!({"answer_language":"en","permission":"full"})
    );

    // A resume that brings only a language keeps the permission.
    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    let only = json!({"profile":{"answer_language":"ru"}});
    let resumed = relaunch(&mut owner, &started, "resume", only).await;
    let second = last_launch(&core);
    assert_resume(&second, &pair.first, &first);
    assert!(full_access(&second), "{:?}", second.args);
    assert_eq!(language(&second), "English");
    let both = json!({"answer_language":"ru","permission":"full"});
    assert_eq!(resumed["role"]["profile"], both);

    // So does the move of the session to the next account.
    let terminal = &resumed["terminal"];
    let mut peer = verified_claude(&core, terminal, &second, true).await;
    idle(&core, &mut peer, terminal, &second).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &pair.project);
    let moved = last_launch(&core);
    assert_resume(&moved, &pair.second, &second);
    assert!(full_access(&moved), "{:?}", moved.args);
    let current = json!({"id":terminal["id"],"generation":3});
    let peer = verified_claude(&core, &current, &moved, true).await;
    wait("the move to settle", || {
        (move_states(&core, terminal) == ["done"]).then_some(())
    })
    .await;

    // And a restart of the core.
    drop(peer);
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    assert_eq!(profile(&mut owner, &pair).await, both);
    let again = json!({"role_id":started["role"]["id"],"expect_generation":3,"session":"new",
        "account_id":pair.second.id});
    let response = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    let fresh = ok(&response).clone();
    assert!(full_access(&last_launch(&core)));

    // Taking it back leaves the language and passes nothing for the permission.
    let back = json!({"profile":{"permission":"default"}});
    relaunch(&mut owner, &fresh, "new", back).await;
    let launch = last_launch(&core);
    assert!(!full_access(&launch), "{:?}", launch.args);
    assert_eq!(language(&launch), "English");
    assert_eq!(
        profile(&mut owner, &pair).await,
        json!({"answer_language":"ru"})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reboot_recovery_carries_the_saved_full_access() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_full(&mut owner, &pair).await;
    let source = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    drop(peer);
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.first, &source);
    assert!(full_access(&successor), "{:?}", successor.args);
}

/// The tab says what its agent was launched with and the role what is saved, both ways, before a
/// restart of the core and after it. The next launch brings the two together.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_agent_keeps_the_permission_it_was_launched_with() {
    for (launched, saved) in [("full", "default"), ("default", "full")] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut args = start_args(&pair, "worker");
        args["profile"] = json!({"permission":launched});
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        assert_eq!(full_access(&last_launch(&core)), launched == "full");
        let role = &started["role"]["id"];
        ok(&set(&mut owner, role, json!({"permission":saved})).await);

        let recorded = |permission: &str| match permission {
            "full" => full(),
            _ => Value::Null,
        };
        let launch_profile = |permission: &str| match permission {
            "full" => json!({"answer_language":"en","permission":"full"}),
            _ => json!({"answer_language":"en"}),
        };
        let running = tab(&mut owner, &pair).await;
        assert_eq!(running["state"], "running", "{running}");
        assert_eq!(running["agent"]["profile"], launch_profile(launched));
        assert_eq!(profile(&mut owner, &pair).await, recorded(saved));

        drop(owner);
        core.restart();
        let mut owner = core.owner().await;
        let ended = tab(&mut owner, &pair).await;
        assert_ne!(ended["state"], "running", "{ended}");
        assert_eq!(ended["agent"]["profile"], launch_profile(launched));
        assert_eq!(profile(&mut owner, &pair).await, recorded(saved));

        let again = json!({"role_id":role,"expect_generation":1,"session":"new",
            "account_id":pair.first.id});
        let response = owner
            .mutation("agent.relaunch", again, Uuid::now_v7())
            .await;
        ok(&response);
        assert_eq!(full_access(&last_launch(&core)), saved == "full");
        let next = tab(&mut owner, &pair).await;
        assert_eq!(next["state"], "running", "{next}");
        assert_eq!(next["agent"]["profile"], launch_profile(saved));
    }
}

/// The setter changes the value it is given and leaves the other one as it was, in the answer and
/// in the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setter_changes_one_value_and_keeps_the_other() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let role = ok(&response)["role"]["id"].clone();
    last_launch(&core);
    let stored = || -> Option<(Option<String>, String)> {
        core.db()
            .query_row(
                "SELECT answer_language, permission FROM role_profiles",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()
    };

    for (patch, language, permission) in [
        (json!({"permission":"full"}), None, "full"),
        // The language is set, changed and cleared under full access.
        (json!({"answer_language":"ru"}), Some("ru"), "full"),
        (json!({"answer_language":"en"}), Some("en"), "full"),
        (json!({"answer_language":null}), None, "full"),
        // Full access is taken back and given again beside a language.
        (json!({"answer_language":"ru"}), Some("ru"), "full"),
        (json!({"permission":"default"}), Some("ru"), "default"),
        (json!({"permission":"full"}), Some("ru"), "full"),
    ] {
        let response = set(&mut owner, &role, patch.clone()).await;
        let mut expected = json!({"answer_language":language});
        if permission == "full" {
            expected["permission"] = json!("full");
        }
        assert_eq!(ok(&response)["role"]["profile"], expected, "{patch}");
        assert_eq!(profile(&mut owner, &pair).await, expected, "{patch}");
        let row = (language.map(str::to_owned), permission.to_owned());
        assert_eq!(stored(), Some(row), "{patch}");
    }

    // Once both are the defaults nothing is stored.
    ok(&set(&mut owner, &role, json!({"permission":"default"})).await);
    ok(&set(&mut owner, &role, json!({"answer_language":null})).await);
    assert_eq!(profile(&mut owner, &pair).await, Value::Null);
    assert_eq!(stored(), None);
    assert_no_launch(&core);
}

/// Event: the person's own Claude Code settings forbid the mode. Nothing starts and nothing stops;
/// the value itself can still be saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_settings_refuse_full_access_before_a_start_or_a_stop() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let settings = forbid(&pair.first);

    let mut args = start_args(&pair, "worker");
    args["profile"] = json!({"permission":"full"});
    let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_blocked(&refused);
    assert_no_launch(&core);

    // As the client it starts as before.
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response).clone();
    assert!(!full_access(&last_launch(&core)));
    let role = &started["role"]["id"];

    let mut args = stop(&started);
    args["session"] = json!("new");
    args["profile"] = json!({"permission":"full"});
    let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_blocked(&refused);
    assert_eq!(profile(&mut owner, &pair).await, Value::Null);

    // The setter does not read those settings; the next launch does.
    let saved = set(&mut owner, role, json!({"permission":"full"})).await;
    assert_eq!(ok(&saved)["role"]["profile"], full());
    let mut args = stop(&started);
    args["session"] = json!("new");
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_blocked(&refused);
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());

    fs::remove_file(settings).unwrap();
    relaunch(&mut owner, &started, "new", json!({})).await;
    assert!(full_access(&last_launch(&core)));
}

/// The next account's settings are the ones that count, and its home can hold what the present
/// one does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_an_account_that_forbids_full_access_keeps_the_agent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_full(&mut owner, &pair).await;
    let launch = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    forbid(&pair.second);

    let args = json!({"role_id":started["role"]["id"],"expect_generation":1,"session":"resume",
        "account_id":pair.second.id});
    let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_blocked(&refused);
    assert_no_launch(&core);
    assert_eq!(move_states(&core, terminal), Vec::<String>::new());
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert_eq!(profile(&mut owner, &pair).await, full());
}

/// Event: a PM that read a repository's text raises its own workers to work without prompts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_brings_or_saves_a_permission() {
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
    let outside = json!({"scheme":"cli-approval"});
    let (outside, _) = core.hello(core.owner_pid, Some(outside), FEATURES).await;
    callers.push(outside);
    let worker = &roles[2];
    let role = &worker["role"]["id"];
    // A saved value to lose, so an unchanged row is one that nobody wrote.
    ok(&set(&mut owner, role, json!({"answer_language":"ru"})).await);
    let row = || -> [Option<String>; 6] {
        core.db()
            .query_row(
                "SELECT client, model, effort, sandbox, answer_language, permission
                 FROM roles JOIN role_profiles ON role_id = id WHERE id = ?1",
                [role.as_str()],
                |row| {
                    let mut values = <[Option<String>; 6]>::default();
                    for (at, value) in values.iter_mut().enumerate() {
                        *value = row.get(at)?;
                    }
                    Ok(values)
                },
            )
            .unwrap()
    };
    let before = row();
    assert_eq!(before[4].as_deref(), Some("ru"));
    assert_eq!(before[5].as_deref(), Some("default"));

    for caller in &mut callers {
        // Taking it back is as much the owner's, and OpenCode is no other answer.
        for (permission, client, refusal) in [
            ("full", "claude_code", "permission_denied"),
            ("default", "claude_code", "permission_denied"),
            ("full", "open_code2", "permission_denied"),
            ("none", "claude_code", "invalid_argument"),
        ] {
            let patch = json!({"permission":permission});
            let mut start = start_args(&pair, "child");
            start["client"] = json!(client);
            start["profile"] = patch.clone();
            let mut again = stop(worker);
            again["session"] = json!("new");
            again["client"] = json!(client);
            again["profile"] = patch.clone();
            for (op, args) in [
                ("agent.start", start),
                ("agent.relaunch", again),
                ("role.set_profile", Value::Null),
            ] {
                let response = if op == "role.set_profile" {
                    set(caller, role, patch.clone()).await
                } else {
                    caller.mutation(op, args, Uuid::now_v7()).await
                };
                assert_eq!(response["error"]["code"], refusal, "{response}");
                // Refused for the right that is missing, never for the shape of the request.
                if refusal == "permission_denied" {
                    reason(&response, "owner_only");
                }
                assert_eq!(row(), before, "{response}");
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
    assert_eq!((count("roles"), count("role_profiles")), (3, 1));
}

/// A restart on OpenCode that is refused comes before anything stops and takes nothing from the role,
/// and a role that is on OpenCode takes full access like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_restart_on_opencode_stops_nothing_and_keeps_full_access() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_full(&mut owner, &pair).await;
    last_launch(&core);
    let role = &started["role"]["id"];

    let again = json!({"role_id":role,"expect_generation":1,"session":"new",
        "client":"open_code2","profile":{"permission":"default"}});
    let refused = owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await;
    let (code, reason) = opencode_refusal("no_account", "no_account_in_plan");
    assert_eq!(refused["error"]["code"], code, "{refused}");
    assert_eq!(refused["error"]["details"]["reason"], reason, "{refused}");
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
    assert_eq!(profile(&mut owner, &pair).await, full());

    core.db()
        .execute(
            "UPDATE roles SET client = 'open_code2' WHERE id = ?1",
            [role.as_str()],
        )
        .unwrap();
    ok(&set(&mut owner, role, json!({"permission":"default"})).await);
    assert_eq!(profile(&mut owner, &pair).await, Value::Null);
    ok(&set(&mut owner, role, json!({"permission":"full"})).await);
    assert_eq!(profile(&mut owner, &pair).await, full());
}
