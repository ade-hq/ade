use super::*;

async fn policy_owner(core: &Core) -> Client {
    drop(core.owner().await);
    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["account_limit_policy"])
        .collect();
    let (mut owner, _) = core.hello(core.owner_pid, None, &features).await;
    ok(&owner.req("core.status", json!({})).await);
    owner
}

async fn policy(owner: &mut Client, project: Option<&str>) -> Value {
    let args = project.map_or_else(|| json!({}), |id| json!({"project_id": id}));
    let response = owner.req("account.limit_policy.get", args).await;
    assert_eq!(response["ok"], true, "limit policy read: {response}");
    response["result"].clone()
}

async fn save_policy(
    owner: &mut Client,
    project: Option<&str>,
    revision: &Value,
    value: Value,
) -> Value {
    let mut args = json!({"expected_revision": revision, "policy": value});
    if let Some(project) = project {
        args["project_id"] = json!(project);
    }
    owner.req("account.limit_policy.set", args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inherited_limits_and_explicit_wait_survive_upgrade() {
    let mut core = looks_often("");
    drop(core.owner().await);
    let moving = core.project("moving");
    let waiting = core.project("waiting");
    let absent = core.project("absent");
    let path = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ade.sqlite3");
    stop_core(&mut core);
    {
        let db = Connection::open(path).unwrap();
        // Re-create the step 46 schema, before project thresholds.
        db.execute_batch(
            "DROP TABLE IF EXISTS project_threshold_stops;
             DROP TABLE IF EXISTS project_limit_policy;
             DROP TABLE IF EXISTS default_limit_policy;
             PRAGMA user_version = 46;",
        )
        .unwrap();
        for (id, moves) in [(&moving, true), (&waiting, false)] {
            db.execute(
                "INSERT INTO project_account_settings (project_id, auto_move)
                 VALUES (?1, ?2) ON CONFLICT (project_id) DO UPDATE SET auto_move = excluded.auto_move",
                params![id, moves],
            )
            .unwrap();
        }
        db.execute(
            "DELETE FROM project_account_settings WHERE project_id = ?1",
            [&absent],
        )
        .unwrap();
    }
    start_again(&mut core);
    let mut owner = policy_owner(&core).await;
    let global = policy(&mut owner, None).await;
    assert_eq!(
        global["effective"],
        json!({"used_percent": 99, "action": "move"})
    );
    let updated = json!({"used_percent": 87, "action": "move"});
    ok(&save_policy(&mut owner, None, &global["revision"], updated.clone()).await);
    for id in [&moving, &absent] {
        let inherited = policy(&mut owner, Some(id)).await;
        assert!(inherited["override"].is_null(), "{inherited}");
        assert_eq!(inherited["effective"], updated);
    }
    let kept = policy(&mut owner, Some(&waiting)).await;
    assert_eq!(
        kept["override"],
        json!({"used_percent": 99, "action": "wait_for_reset"})
    );
    assert_eq!(kept["effective"], kept["override"]);

    let custom = json!({"used_percent": 75, "action": "wait_for_reset"});
    let set = save_policy(&mut owner, Some(&moving), &json!(0), custom.clone()).await;
    assert_eq!(ok(&set)["effective"], custom);
    let inherited = save_policy(
        &mut owner,
        Some(&moving),
        &ok(&set)["revision"],
        Value::Null,
    )
    .await;
    assert_eq!(ok(&inherited)["effective"], updated);
    let stale = save_policy(&mut owner, Some(&moving), &json!(0), custom).await;
    assert_eq!(stale["error"]["code"], "conflict", "{stale}");
    drop(owner);
    core.restart();
    let mut owner = policy_owner(&core).await;
    assert_eq!(
        policy(&mut owner, Some(&moving)).await["effective"],
        updated
    );
}

fn gate_stop(core: &Core, role: &Role) -> Value {
    adapter(core, &role.terminal).unwrap()["binding"]["gate_stop"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_threshold_waits_for_the_turn_and_moves_once() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "threshold").await;
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": "threshold", "prompt": "Continue"}),
    )
    .await;
    wait("the source is in its turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;

    pair.first.reading(&core, 99, in_an_hour());
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Project(pair.project.clone()));
    assert!(terminal_generation(&core, &role.terminal, 1).is_some());
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);

    role.reports("Stop", json!({"prompt_id": "threshold"}))
        .await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    check_gates(&core, &pair.project);
    wait(
        "the source account gate to stop generation 1 after the turn",
        || {
            (!gate_stop(&core, &role).is_null()
                && terminal_generation(&core, &role.terminal, 1).is_none())
            .then_some(())
        },
    )
    .await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    let mut successor = arrives(&core, &role, &next).await;
    let evidence: String = core
        .db()
        .query_row(
            "SELECT evidence FROM account_moves WHERE terminal_id = ?1",
            [role.terminal["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let evidence: Value = serde_json::from_str(&evidence).unwrap();
    assert_eq!(evidence["signal"], "project_threshold", "{evidence}");
    assert_eq!(evidence["gate_stop"]["percent"], 99, "{evidence}");
    assert_no_launch(&core);

    // The successor hits its own limit while the first account still has the same evidence.
    let current = json!({"id": role.terminal["id"], "generation": 2});
    idle(&core, &mut successor, &current, &next).await;
    pair.second.reading(&core, 99, in_an_hour());
    check_gates(&core, &pair.project);
    wait(
        "the successor stopped without returning to the source",
        || {
            (terminal_generation(&core, &current, 2).is_none()
                && adapter(&core, &current).unwrap()["binding"]["gate_stop"]["gate"]
                    == "project_threshold")
                .then_some(())
        },
    )
    .await;
    assert_eq!(move_states(&core, &current), ["done"]);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_does_not_move_to_possible_overage_or_restart_above_it() {
    let mut core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "threshold").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id": role.id, "on_reboot": false, "on_reset": true,
                "on_crash": false, "authority": "ade", "expect_revision": 0
            }),
        )
        .await);
    under_lock(&core, || {
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE accounts SET overage = 'possible' WHERE id = ?1",
                    [&pair.second.id],
                )
                .unwrap(),
            1
        );
    });
    let setting_owner = &mut policy_owner(&core).await;
    let current = policy(setting_owner, Some(&pair.project)).await;
    ok(&save_policy(
        setting_owner,
        Some(&pair.project),
        &current["revision"],
        json!({"used_percent": 100, "action": "move"}),
    )
    .await);
    pair.first.reading(&core, 100, in_an_hour());
    check_gates(&core, &pair.project);
    let stopped = wait("the recorded vendor limit stop", || {
        let stop = gate_stop(&core, &role);
        (!stop.is_null() && terminal_generation(&core, &role.terminal, 1).is_none()).then_some(stop)
    })
    .await;
    assert_eq!(stopped["gate"], "vendor_limit", "{stopped}");
    assert_eq!(stopped["percent"], 100, "{stopped}");
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
    wait("the recovery to wait on the exhausted account", || {
        let waiting: bool = core
            .db()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM recovery_episodes
                 WHERE role_id = ?1 AND closed_at IS NULL AND wait_reason = 'limit')",
                [role.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        waiting.then_some(())
    })
    .await;

    // The vendor stop remains, but the reading is gone before a later recovery pass.
    under_lock(&core, || {
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&pair.first.id],
            )
            .unwrap();
    });
    drop(role.peer);
    drop(owner);

    core.restart();
    drop(policy_owner(&core).await);
    let service = core.service();
    under_lock(&core, || {
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE recovery_episodes SET due_at = 0
                     WHERE role_id = ?1 AND closed_at IS NULL",
                    [role.id.as_str()],
                )
                .unwrap(),
            1
        );
    });
    let begun = service.recovery.passes_begun();
    wait("a completed recovery pass without a fresh reading", || {
        (service.recovery.passes_begun() >= begun + 2).then_some(())
    })
    .await;
    assert_eq!(
        adapter(&core, &role.terminal).unwrap()["binding"]["gate_stop"],
        stopped
    );
    assert!(terminal_generation(&core, &role.terminal, 1).is_none());
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fractional_weekly_use_crosses_only_at_the_project_threshold() {
    let core = looks_often("");
    let mut owner = policy_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let saved = policy(&mut owner, Some(&pair.project)).await;
    ok(&save_policy(
        &mut owner,
        Some(&pair.project),
        &saved["revision"],
        json!({"used_percent": 88, "action": "wait_for_reset"}),
    )
    .await);
    let mut role = worker(&core, &mut owner, &pair, "weekly").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;

    let write = |weekly: f64| {
        under_lock(&core, || {
            let at = now();
            let db = core.db();
            pair.first.write_reading_to(&db, 12, in_an_hour(), at);
            let changed = db.execute(
            "UPDATE account_readings SET reading = json_insert(reading, '$.windows[#]', json(?2))
             WHERE account_id = ?1",
            params![pair.first.id, json!({
                "name": "seven_day", "used_percent": weekly,
                "resets_at": timestamp(in_an_hour() + 60 * MINUTE),
                "window_minutes": 10080, "reached": false
            }).to_string()]
        ).unwrap();
            assert_eq!(changed, 1);
        })
    };
    write(87.999);
    check_gates(&core, &pair.project);
    assert_no_launch(&core);
    assert!(gate_stop(&core, &role).is_null());
    assert!(terminal_generation(&core, &role.terminal, 1).is_some());
    write(88.125);
    check_gates(&core, &pair.project);
    let stop = wait("the weekly threshold stop", || {
        let stop = gate_stop(&core, &role);
        (!stop.is_null() && terminal_generation(&core, &role.terminal, 1).is_none()).then_some(stop)
    })
    .await;
    assert_eq!(stop["gate"], "project_threshold", "{stop}");
    assert_eq!(stop["window"], "seven_day", "{stop}");
    assert_eq!(stop["percent"], 88, "{stop}");
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_project_pool_never_moves_to_an_unselected_subscription() {
    let core = looks_often("");
    let mut owner = policy_owner(&core).await;
    let project = core.project("no_accounts_selected");
    let first =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let unselected = Account::register(
        &core,
        &mut owner,
        "unselected",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    first.reading(&core, 20, in_an_hour());
    unselected.reading(&core, 20, in_an_hour());
    let pair = Pair {
        project,
        first,
        second: unselected,
    };
    let mut role = worker(&core, &mut owner, &pair, "empty-pool").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    pair.first.reading(&core, 99, in_an_hour());
    check_gates(&core, &pair.project);
    wait("an empty pool leaves the role stopped", || {
        (terminal_generation(&core, &role.terminal, 1).is_none()
            && gate_stop(&core, &role)["gate"] == "project_threshold")
            .then_some(())
    })
    .await;
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_exhausted_window_is_a_vendor_stop_at_a_hundred_percent_threshold() {
    let core = looks_often("");
    let mut owner = policy_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = Some(pair.project.as_str());
    let saved = policy(&mut owner, project).await;
    ok(&save_policy(
        &mut owner,
        project,
        &saved["revision"],
        json!({"used_percent": 100, "action": "wait_for_reset"}),
    )
    .await);
    let mut role = worker(&core, &mut owner, &pair, "vendor-limit").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;

    pair.first.reading(&core, 100, in_an_hour());
    check_gates(&core, &pair.project);
    let stop = wait("the exhausted window to stop the generation", || {
        let stop = gate_stop(&core, &role);
        (!stop.is_null() && terminal_generation(&core, &role.terminal, 1).is_none()).then_some(stop)
    })
    .await;
    assert_eq!(stop["gate"], "vendor_limit", "{stop}");
    assert_eq!(stop["percent"], 100, "{stop}");
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_can_start_at_the_threshold_after_restart_but_a_role_cannot() {
    let mut core = looks_often("");
    let mut owner = policy_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = Some(pair.project.as_str());
    let saved = policy(&mut owner, project).await;
    ok(&save_policy(
        &mut owner,
        project,
        &saved["revision"],
        json!({"used_percent": 99, "action": "wait_for_reset"}),
    )
    .await);

    let mut stopped = worker(&core, &mut owner, &pair, "before-restart").await;
    idle(&core, &mut stopped.peer, &stopped.terminal, &stopped.launch).await;
    let reset = in_an_hour();
    pair.first.reading(&core, 99, reset);
    check_gates(&core, &pair.project);
    wait("the threshold stop before restart", || {
        (terminal_generation(&core, &stopped.terminal, 1).is_none()
            && gate_stop(&core, &stopped)["gate"] == "project_threshold")
            .then_some(())
    })
    .await;
    drop(stopped);
    drop(owner);
    core.restart();

    let mut owner = policy_owner(&core).await;
    pair.first.reading(&core, 99, reset);
    pair.second.reading(&core, 20, reset);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    let (mut caller, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["kind"], "role");

    let mut named = worker(&core, &mut owner, &pair, "person-named").await;
    assert_home(&named.launch, &pair.first);
    named
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id": "named-turn", "prompt": "Continue"}),
        )
        .await;
    wait("the named generation to enter its turn", || {
        (named.state(&core) == "running").then_some(())
    })
    .await;
    named
        .reports("Stop", json!({"prompt_id": "named-turn"}))
        .await;
    idle(&core, &mut named.peer, &named.terminal, &named.launch).await;
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Project(pair.project.clone()));
    assert!(terminal_generation(&core, &named.terminal, 1).is_some());
    assert!(gate_stop(&core, &named).is_null());

    let response = caller
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project, "role": {"key": "role-named", "title": "Role named"},
                "client": "claude_code", "account_id": pair.first.id,
                "cwd": {"kind": "project"}, "control": {"set": "worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(response["error"]["code"], "account_unusable", "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], "project_threshold_reached",
        "{response}"
    );
    assert_no_launch(&core);
}
