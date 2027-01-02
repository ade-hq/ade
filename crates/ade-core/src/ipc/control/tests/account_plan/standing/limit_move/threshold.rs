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
            "DROP TABLE IF EXISTS spending_charges;
             DROP TABLE IF EXISTS spending_holds;
             DROP TABLE IF EXISTS account_spending;
             ALTER TABLE accounts DROP COLUMN key_binding;
             ALTER TABLE task_assignments DROP COLUMN review_slot;
             DROP TRIGGER IF EXISTS codex_task_starts_remove_project;
             DROP TRIGGER IF EXISTS codex_task_starts_remove_role;
             DROP TABLE IF EXISTS codex_task_starts;
             DROP TABLE IF EXISTS project_memory_sources;
             DROP TABLE IF EXISTS gate_continuations;
             DROP TABLE IF EXISTS project_threshold_stops;
             DROP TABLE IF EXISTS project_limit_policy;
             DROP TABLE IF EXISTS default_limit_policy;
             ALTER TABLE generations DROP COLUMN session_end_proof;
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

async fn threshold_idle(
    core: &Core,
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    phase: &str,
) {
    report_idle(peer, terminal, launch).await;
    let message = std::fmt::from_fn(|f| {
        let stored = adapter(core, terminal).unwrap_or(Value::Null);
        let binding = &stored["binding"];
        write!(
            f,
            "{phase} idle prompt on generation {} (state {}, verification {}, idle_confirmed_at {}, gate_stop {})",
            terminal["generation"],
            binding["state"],
            binding["session"]["verification"],
            binding["idle_confirmed_at"],
            binding["gate_stop"],
        )
    });
    wait(message, || {
        (!adapter(core, terminal)?["binding"]["idle_confirmed_at"].is_null()).then_some(())
    })
    .await;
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
    // The gate can consume the idle report and finish the generation before the next read.
    report_idle(&mut role.peer, &role.terminal, &role.launch).await;
    check_gates(&core, &pair.project);
    wait(
        "the source account gate to stop generation 1 after the turn",
        || {
            (gate_stop(&core, &role)["gate"] == "project_threshold"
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
    threshold_idle(&core, &mut successor, &current, &next, "verified successor").await;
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
async fn a_threshold_stopped_tab_receives_the_move_answer_and_later_room() {
    use std::collections::BTreeSet;

    async fn list_after_updates(
        window: &mut Client,
        project: &str,
        terminal: &str,
        phase: &str,
        last_update: &mut Option<Value>,
    ) -> Value {
        // The ordered outbox puts already queued events before this reply.
        let reply = window
            .req("terminal.list", json!({"project_id": project}))
            .await;
        for frame in window.pending_events.as_mut().unwrap().drain(..) {
            let data = &frame["data"];
            match frame["name"].as_str() {
                Some("terminal.updated") if data["terminal"]["id"] == terminal => {
                    eprintln!(
                        "{phase} ev={} terminal.updated state={} limit_goes_on={} limit_room={}",
                        frame["ev"],
                        data["terminal"]["state"],
                        data["terminal"]["limit_goes_on"],
                        data["terminal"]["limit_room"],
                    );
                    *last_update = Some(frame);
                }
                Some("terminal.exited") if data["terminal_id"] == terminal => {
                    eprintln!("{phase} ev={} terminal.exited", frame["ev"]);
                }
                Some("account.move.blocked") if data["block"]["terminal_id"] == terminal => {
                    eprintln!("{phase} ev={} account.move.blocked", frame["ev"]);
                }
                _ => {}
            }
        }
        ok(&reply)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal)
            .unwrap()
            .clone()
    }

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 99);
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "threshold-event").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;

    let terminal = role.terminal["id"].as_str().unwrap();
    let role_id = role.id.as_str().unwrap();
    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain([
            "account_limit_policy",
            "limit_goes_on",
            "restore_next_check_at",
        ])
        .collect();
    let (mut window, welcome) = core.hello(core.owner_pid, None, &features).await;
    for feature in [
        "account_limit_policy",
        "limit_goes_on",
        "restore_next_check_at",
    ] {
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!(feature))
        );
    }
    window.keep_events();
    let subscribed = window
        .req(
            "events.subscribe",
            json!({"topics": ["terminals", "accounts"], "project_id": pair.project, "snapshot": true}),
        )
        .await;
    let snapshot = &ok(&subscribed)["snapshot"]["terminals"];
    assert!(snapshot.as_array().unwrap().iter().any(|tab| {
        tab["id"] == terminal && tab["generation"] == 1 && tab["state"] == "running"
    }));

    let db = store(&core);
    let reset = in_an_hour();
    write_hold(&db, &pair.second.id, reset);
    pair.first.reading(&core, 99, reset);
    let scope = GateScope::Project(pair.project.clone());
    let ended_at = wait(
        "the synchronous threshold gate pass to finish the stop and move",
        || {
            service.pty.test_enforce_gate_scope(&service, scope.clone());
            db.lock()
                .unwrap()
                .generation(terminal, 1)
                .unwrap()?
                .ended_at
        },
    )
    .await;
    assert!(!service.pty.gate_moves(terminal));

    let mut last_update = None;
    let after_move = "after move refusal";
    let stopped = list_after_updates(
        &mut window,
        &pair.project,
        terminal,
        after_move,
        &mut last_update,
    )
    .await;
    let stopped_update = last_update.clone();

    let read_at = wait("the room reading to be later than the stop", || {
        let at = now();
        (at > ended_at).then_some(at)
    })
    .await;
    {
        use crate::wire::accounts::LimitVerdict;

        let mut db = db.lock().unwrap();
        let mut account = db.account(&pair.first.id).unwrap().unwrap();
        let mut reading = account.account.limits.clone().unwrap();
        reading.read_at = timestamp(read_at);
        reading.verdict = LimitVerdict::Room;
        reading.windows[0].used_percent = Some(20.into());
        // A lower percentage in the old window would still leave the threshold hold in force.
        reading.windows[0].resets_at = Some(timestamp(reset + FIVE_HOURS));
        assert!(
            db.save_limit_answer(&mut account, reading, None, read_at, read_at)
                .unwrap()
        );
        service
            .pty
            .follow_limit_account(&service, &db, &pair.first.id);
    }
    let after_room = "after room reading";
    let with_room = list_after_updates(
        &mut window,
        &pair.project,
        terminal,
        after_room,
        &mut last_update,
    )
    .await;

    let mut differences = Vec::new();
    for (phase, update, listed) in [
        (after_move, stopped_update.as_ref(), &stopped),
        (after_room, last_update.as_ref(), &with_room),
    ] {
        let Some(update) = update else {
            differences.push(format!("{phase}: no terminal.updated for the tab"));
            continue;
        };
        let event = update["data"]["terminal"].as_object().unwrap();
        let listed = listed.as_object().unwrap();
        let fields: BTreeSet<_> = event.keys().chain(listed.keys()).collect();
        for field in fields {
            let (published, fresh) = (event.get(field), listed.get(field));
            if published != fresh {
                differences.push(format!(
                    "{phase}.{field}: terminal.updated ev={} {published:?}, terminal.list {fresh:?}",
                    update["ev"],
                ));
            }
        }
    }
    for difference in &differences {
        eprintln!("{difference}");
    }

    for tab in [&stopped, &with_room] {
        assert_eq!(tab["generation"], 1);
        assert_eq!(tab["state"], "exited");
        assert_eq!(tab["agent"]["gate_stop"]["gate"], "project_threshold");
        assert_eq!(tab["agent"]["gate_stop"]["percent"], 99);
        assert_eq!(tab["limit_goes_on"], false);
        assert!(tab.get("next_check_at").is_none());
        let block = &tab["account_move_blocked"];
        assert_eq!(block["from_account_id"], pair.first.id);
        assert_eq!(
            block["skipped"],
            json!([{"account_id": pair.second.id, "reason": "account_held", "until": timestamp(reset)}]),
        );
        assert_eq!(tab["waits"]["reason"], "move_blocked");
        assert_eq!(tab["waits"]["id"], block["block_id"]);
    }
    assert!(stopped.get("limit_room").is_none());
    assert_eq!(with_room["limit_room"], true);
    {
        let db = db.lock().unwrap();
        assert!(db.task_open_for_role(role_id).unwrap().is_empty());
        assert!(db.open_episode(role_id).unwrap().is_none());
        assert!(
            db.recovery_policy(role_id)
                .unwrap()
                .is_none_or(|policy| { !policy.on_reset && !policy.on_reboot && !policy.on_crash })
        );
    }
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);
    assert!(
        differences.is_empty(),
        "stopped threshold terminal differs from the list:\n{}",
        differences.join("\n"),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_threshold_stopped_tab_stops_promising_a_move_when_switching_is_disabled() {
    use crate::ipc::control::tests::account_plan::choice::nearly_used;

    async fn read_after_events(
        window: &mut Client,
        project: &str,
        terminal: &str,
    ) -> (Value, Vec<Value>) {
        // This reply follows the events already queued on this connection.
        let reply = window
            .req("terminal.list", json!({"project_id": project}))
            .await;
        let events = window.pending_events.as_mut().unwrap().drain(..).collect();
        let listed = ok(&reply)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal)
            .unwrap()
            .clone();
        (listed, events)
    }

    fn last_tab_event<'a>(events: &'a [Value], terminal: &str) -> Option<&'a Value> {
        events.iter().rev().find(|event| {
            event["name"] == "terminal.updated" && event["data"]["terminal"]["id"] == terminal
        })
    }

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let mut owner = policy_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 99);
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "threshold-reserve").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    let terminal = role.terminal["id"].as_str().unwrap();

    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["account_limit_policy"])
        .collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    window.keep_events();
    let subscribed = window
        .req(
            "events.subscribe",
            json!({"topics": ["terminals", "accounts", "roles"], "project_id": pair.project, "snapshot": true}),
        )
        .await;
    assert!(
        ok(&subscribed)["snapshot"]["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tab| tab["id"] == terminal
                && tab["generation"] == 1
                && tab["state"] == "running")
    );

    let retry = in_an_hour();
    nearly_used(&core, &pair.second, 94, retry);
    pair.first.reading(&core, 99, retry + FIVE_HOURS);
    let scope = GateScope::Project(pair.project.clone());
    service.pty.test_enforce_gate_scope(&service, scope.clone());
    let (before, stop_events) = read_after_events(&mut window, &pair.project, terminal).await;
    let before_event = last_tab_event(&stop_events, terminal).expect("the stop published the tab");
    let before_tab = &before_event["data"]["terminal"];
    let promised = json!([{
        "account_id": pair.second.id, "reason": "slowed", "until": timestamp(retry),
    }]);
    assert_eq!(before["agent"]["gate_stop"]["gate"], "project_threshold");
    assert_eq!(before["state"], "exited");
    assert_eq!(before["generation"], 1);
    assert_eq!(before["waits"]["reason"], "move_blocked");
    assert_eq!(before["account_move_blocked"]["skipped"], promised);
    assert_eq!(
        before_tab["account_move_blocked"],
        before["account_move_blocked"]
    );
    assert_eq!(before_tab["waits"], before["waits"]);

    let current = policy(&mut owner, Some(&pair.project)).await;
    assert_eq!(
        current["effective"],
        json!({"used_percent": 99, "action": "move"})
    );
    let changed = save_policy(
        &mut owner,
        Some(&pair.project),
        &current["revision"],
        json!({"used_percent": 99, "action": "wait_for_reset"}),
    )
    .await;
    let saved = ok(&changed);
    assert_eq!(saved["effective"]["action"], "wait_for_reset");
    // Complete the project pass synchronously as well as the one the IPC request schedules.
    service.pty.test_enforce_gate_scope(&service, scope.clone());
    let (fresh, later_events) = read_after_events(&mut window, &pair.project, terminal).await;
    assert!(later_events.iter().any(|event| {
        event["name"] == "account.limit_policy.updated"
            && event["data"]["project_id"] == pair.project
            && event["data"]["revision"] == saved["revision"]
    }));
    let last = last_tab_event(&later_events, terminal).unwrap_or(before_event);
    let published = &last["data"]["terminal"];
    let expected = json!([{"account_id": pair.second.id, "reason": "slowed"}]);
    assert_eq!(fresh["state"], "exited");
    assert_eq!(fresh["generation"], 1);
    assert_eq!(fresh["agent"]["gate_stop"], before["agent"]["gate_stop"]);
    assert_eq!(fresh["waits"], before["waits"]);
    assert_eq!(
        fresh["account_move_blocked"]["block_id"],
        before["account_move_blocked"]["block_id"]
    );
    assert_eq!(fresh["account_move_blocked"]["skipped"], expected);
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);

    let published_skips = &published["account_move_blocked"]["skipped"];
    let fresh_skips = &fresh["account_move_blocked"]["skipped"];
    eprintln!(
        "after disabling switching: terminal.updated ev={} skipped={published_skips}; terminal.list skipped={fresh_skips}",
        last["ev"]
    );
    // RoleTabHeader uses this time for “adehq will try to move the agent there after …”.
    // Without the time the same notice says “No eligible account for an automatic move.”
    assert_eq!(
        published_skips, fresh_skips,
        "the open threshold-stopped tab must stop promising an automatic move"
    );

    let restored = save_policy(
        &mut owner,
        Some(&pair.project),
        &saved["revision"],
        current["effective"].clone(),
    )
    .await;
    assert_eq!(ok(&restored)["effective"], current["effective"]);
    service.pty.test_enforce_gate_scope(&service, scope);
    let (again, events) = read_after_events(&mut window, &pair.project, terminal).await;
    let event = last_tab_event(&events, terminal).expect("switching back on published the retry");
    assert_eq!(again["account_move_blocked"]["skipped"], promised);
    assert_eq!(
        event["data"]["terminal"]["account_move_blocked"], again["account_move_blocked"],
        "the open tab must show the reserve retry again when switching is enabled"
    );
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
async fn a_working_agent_without_a_pool_stops_at_its_turn_boundary_on_vendor_exhaustion() {
    let core = looks_often("");
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    let mut owner = core.owner().await;
    let project = core.project("no_pool_at_exhaustion");
    let account = Account::register(
        &core,
        &mut owner,
        "source",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let reset = in_an_hour();
    account.reading(&core, 20, reset);
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "no-pool-full", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    let scope = GateScope::Terminal(terminal["id"].as_str().unwrap().to_owned());

    hook(
        &mut peer,
        &terminal,
        "UserPromptSubmit",
        json!({
            "hook_event_name": "UserPromptSubmit", "session_id": launch.session,
            "prompt_id": "working-at-full", "prompt": "Finish this",
        }),
    )
    .await;
    wait("the verified source is in its turn", || {
        (adapter(&core, &terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;
    account.reading(&core, 100, reset);
    service.pty.test_enforce_gate_scope(&service, scope.clone());
    assert!(terminal_generation(&core, &terminal, 1).is_some());
    assert!(adapter(&core, &terminal).unwrap()["binding"]["gate_stop"].is_null());

    hook(
        &mut peer,
        &terminal,
        "Stop",
        json!({
            "hook_event_name": "Stop", "session_id": launch.session,
            "prompt_id": "working-at-full",
        }),
    )
    .await;
    report_idle(&mut peer, &terminal, &launch).await;
    let ended = wait("a vendor stop after an ordinary turn end", || {
        service.pty.test_enforce_gate_scope(&service, scope.clone());
        let state = adapter(&core, &terminal)?;
        (state["binding"]["state"] == "ended" && terminal_generation(&core, &terminal, 1).is_none())
            .then_some(state)
    })
    .await;
    assert_eq!(ended["ended_in"], "waiting_input", "{ended}");
    let stop = &ended["binding"]["gate_stop"];
    assert_eq!(stop["gate"], "vendor_limit", "{stop}");
    assert_eq!(stop["percent"], 100, "{stop}");
    assert!(move_states(&core, &terminal).is_empty());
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

fn remember_threshold(
    db: &Mutex<crate::store::Store>,
    row: &crate::store::AccountRecord,
    pair: &Pair,
    at: i64,
) -> crate::wire::accounts::AccountGateStop {
    use crate::accounts::gate::threshold;
    let remembered = {
        let store = db.lock().unwrap();
        let fresh_ms = store.account_reading_fresh_ms;
        threshold::check(&store, row, &pair.project, at, fresh_ms).and_then(|check| {
            let Some(check) = check else {
                return Ok(None);
            };
            threshold::remember(&store, row, &pair.project, &check, at, None)?;
            Ok(Some(check.stop_record()))
        })
    };
    remembered.unwrap().expect("usage at the project threshold")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_room_deletes_the_threshold_hold_even_with_an_unrelated_nonnumeric_window() {
    use crate::{
        accounts::gate::threshold,
        wire::accounts::{AccountLimitWindow, LimitVerdict},
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let at = now();
    let stopped = at - 10_000;
    pair.first.reading_at(&core, 99, stopped + 1_000, stopped);
    let db = store(&core);
    let row = db.lock().unwrap().account(&pair.first.id);
    let mut row = row.unwrap().unwrap();
    remember_threshold(&db, &row, &pair, stopped);
    let hold = db
        .lock()
        .unwrap()
        .threshold_stop(&pair.project, &pair.first.id);
    assert!(hold.unwrap().is_some());

    let mut reading = row.account.limits.clone().unwrap();
    reading.read_at = timestamp(at);
    reading.verdict = LimitVerdict::Room;
    reading.windows[0].used_percent = Some(10.into());
    reading.windows[0].resets_at = Some(timestamp(at + FIVE_HOURS));
    reading.windows.push(AccountLimitWindow {
        name: "spend_limit".into(),
        model: None,
        used_percent: None,
        resets_at: None,
        window_minutes: None,
        reached: false,
    });
    let saved = db
        .lock()
        .unwrap()
        .save_limit_answer(&mut row, reading, None, at, at);
    assert!(saved.unwrap());
    let hold = db
        .lock()
        .unwrap()
        .threshold_stop(&pair.project, &pair.first.id);
    assert!(hold.unwrap().is_none());
    let aged_check = {
        let db = db.lock().unwrap();
        let fresh_ms = db.account_reading_fresh_ms;
        threshold::check(&db, &row, &pair.project, at + fresh_ms + 1, fresh_ms)
    };
    assert!(
        aged_check.unwrap().is_none(),
        "the proved reset must stay relieved after the reading ages"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_threshold_stopped_account_has_no_room_at_vendor_exhaustion() {
    use crate::pty::lifecycle::managed_plan::room_since_stop;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let stopped = now() - 10_000;
    pair.first.reading_at(&core, 99, stopped + 1_000, stopped);
    let db = store(&core);
    let row = db.lock().unwrap().account(&pair.first.id);
    let stop = remember_threshold(&db, &row.unwrap().unwrap(), &pair, stopped);

    let at = now() - 1;
    let room = || {
        room_since_stop(
            &db.lock().unwrap(),
            &pair.project,
            (("synthetic-terminal", 1), Some(stopped)),
            &stop,
            &pair.first.id,
        )
    };
    pair.first.reading_at(&core, 100, at + FIVE_HOURS, at);
    let exhausted = room();
    assert!(
        !exhausted.unwrap(),
        "vendor exhaustion cannot be presented as room"
    );
    pair.first.reading_at(&core, 10, at + FIVE_HOURS, at);
    let below_threshold = room();
    assert!(
        below_threshold.unwrap(),
        "a fresh reading below the threshold proves room after the reset"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_jitter_preserves_named_permission_but_a_five_hour_shift_ends_it() {
    use crate::accounts::gate::threshold;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let at = now() - 10_000;
    let reset = at + FIVE_HOURS;
    pair.first.reading_at(&core, 99, reset, at);
    let db = store(&core);
    let (row, fresh_ms) = {
        let db = db.lock().unwrap();
        (db.account(&pair.first.id), db.account_reading_fresh_ms)
    };
    let mut row = row.unwrap().unwrap();
    remember_threshold(&db, &row, &pair, at);
    let permission = threshold::permission(
        &db.lock().unwrap(),
        &row,
        Some(&pair.project),
        (at, fresh_ms),
        false,
    );
    let mut permission = permission
        .unwrap()
        .expect("the person admitted this window");

    let next = at + 1_000;
    let mut reading = row.account.limits.clone().unwrap();
    reading.read_at = timestamp(next);
    reading.windows[0].resets_at = Some(timestamp(reset + 1_000));
    let saved = db
        .lock()
        .unwrap()
        .save_limit_answer(&mut row, reading.clone(), None, next, next);
    saved.unwrap();
    permission.update(&row, next, fresh_ms);
    assert!(threshold::running(&row, 99, (next, fresh_ms), Some(&permission)).is_none());
    assert!(threshold::running(&row, 99, (next, fresh_ms), None).is_some());

    let later = next + 1_000;
    reading.read_at = timestamp(later);
    reading.windows[0].used_percent = Some(10.into());
    let saved = db
        .lock()
        .unwrap()
        .save_limit_answer(&mut row, reading.clone(), None, later, later);
    saved.unwrap();
    let hold = threshold::check(&db.lock().unwrap(), &row, &pair.project, later, fresh_ms);
    assert!(
        hold.unwrap().is_some(),
        "a one-second reset change cannot clear the recorded stop"
    );

    let rollover = later + 1_000;
    reading.read_at = timestamp(rollover);
    reading.windows[0].resets_at = Some(timestamp(reset + FIVE_HOURS));
    reading.windows[0].used_percent = Some(99.into());
    let saved = db
        .lock()
        .unwrap()
        .save_limit_answer(&mut row, reading, None, rollover, rollover);
    saved.unwrap();
    permission.update(&row, rollover, fresh_ms);
    assert!(threshold::running(&row, 99, (rollover, fresh_ms), Some(&permission)).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_persons_named_account_passes_a_threshold_hold_without_a_fresh_crossing() {
    use crate::{
        accounts::gate::{Gates, asked_refusal_with_proof, threshold},
        wire::usage::UsageNoneWhy,
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let service = core.service();
    let stale = now() - service.accounts.limits.fresh_ms - 1_000;
    let reset = in_an_hour();
    pair.first.reading_at(&core, 99, reset, stale);
    let db = store(&core);
    let row = db.lock().unwrap().account(&pair.first.id);
    let mut row = row.unwrap().unwrap();
    row.limit_failure = Some((UsageNoneWhy::ClaudePlanUnsupported, stale));
    remember_threshold(&db, &row, &pair, stale);
    let read = |row: &crate::store::AccountRecord, named| {
        asked_refusal_with_proof(
            &service,
            &db.lock().unwrap(),
            row,
            Some(&pair.project),
            now(),
            Gates::Pressed,
            (None, named),
        )
    };
    let refusal = read(&row, false);
    let refusal = refusal.unwrap().expect("the automatic hold");
    assert_eq!(refusal.details["reason"], "project_threshold_reached");
    let named_refusal = read(&row, true);
    assert!(
        named_refusal.unwrap().is_none(),
        "the named person passes the threshold"
    );
    let permission = threshold::permission(
        &db.lock().unwrap(),
        &row,
        Some(&pair.project),
        (now(), service.accounts.limits.fresh_ms),
        false,
    );
    assert!(
        permission.unwrap().is_some(),
        "the standing window is admitted"
    );

    pair.first.reading_at(&core, 100, reset, stale);
    let row = db.lock().unwrap().account(&pair.first.id);
    let row = row.unwrap().unwrap();
    for named in [false, true] {
        let refusal = read(&row, named);
        let refusal = refusal.unwrap().expect("the vendor window still holds");
        assert_eq!(refusal.details["reason"], "vendor_limit_reached");
    }
}

async fn manual_rollback_fixture() -> (Core, Arc<Vendor>, Client, Pair, Role) {
    let (core, vendor, mut owner, pair) = with_pair(Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000
move_confirm_ms = 1000
",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    ))
    .await;
    let reset = in_an_hour();
    vendor.says(20, reset);
    pack_git(&core, true);
    core.service().pty.test_queue_turn_gates();
    let mut source = worker(&core, &mut owner, &pair, "manual-rollback").await;
    idle(&core, &mut source.peer, &source.terminal, &source.launch).await;
    pair.first.reading(&core, 99, reset);
    (core, vendor, owner, pair, source)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stricter_ceiling_wins_over_the_project_threshold() {
    use crate::accounts::gate::{Gates, asked_refusal};

    let (core, _vendor, _owner, pair, _source) = manual_rollback_fixture().await;
    let service = core.service();
    let db = store(&core);
    let row = db.lock().unwrap().account(&pair.first.id);
    let mut row = row.unwrap().unwrap();
    row.account.limit_ceiling_percent = Some(80);
    let refusal = asked_refusal(
        &service,
        &db.lock().unwrap(),
        &row,
        Some(&pair.project),
        now(),
        Gates::Pressed,
    );
    let refusal = refusal.unwrap().expect("the stricter ceiling still holds");
    assert_eq!(refusal.details["reason"], "ceiling_reached");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_move_can_roll_back_above_the_threshold() {
    let (core, _vendor, _owner, pair, source) = manual_rollback_fixture().await;
    let mut press_owner = core.owner().await;
    let args = json!({
        "role_id": source.id, "expect_generation": 1, "session": "resume",
        "account_id": pair.second.id, "grace_ms": 0,
    });
    let press = tokio::spawn(async move {
        press_owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await
    });
    let target = last_launch(&core);
    assert_resume(&target, &pair.second, &source.launch);

    // Without verification of the target, the original session must come back.
    let back = last_launch(&core);
    assert_resume(&back, &pair.first, &source.launch);
    let returned = json!({"id": source.terminal["id"], "generation": 3});
    let _peer = verified_claude(&core, &returned, &back, true).await;
    let result = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
    assert_eq!(result["ok"], false, "{result}");
    assert!(terminal_generation(&core, &returned, 3).is_some());
}

async fn stopped_for_named_continue() -> (Core, Client, Pair, Role, i64) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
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
    core.service().pty.test_queue_turn_gates();
    let mut role = worker(&core, &mut owner, &pair, "named-continue").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    let reset = in_an_hour();
    pair.first.reading(&core, 99, reset);
    check_gates(&core, &pair.project);
    wait("the named Continue's threshold stop", || {
        (terminal_generation(&core, &role.terminal, 1).is_none()
            && gate_stop(&core, &role)["gate"] == "project_threshold")
            .then_some(())
    })
    .await;
    assert_no_launch(&core);
    (core, owner, pair, role, reset)
}

fn named_continue(role: &Role, account: &Account) -> Value {
    json!({
        "role_id": role.id, "expect_generation": 1, "session": "resume",
        "account_id": account.id, "expect_account_id": account.id,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_continue_from_a_threshold_stop_asks_before_overage_at_exhaustion() {
    let (core, mut owner, pair, role, reset) = stopped_for_named_continue().await;
    crate::ipc::control::tests::account_plan::all_accounts::can_charge(&mut owner, &pair.first)
        .await;
    let read = now();
    pair.first.reading_at(&core, 100, reset, read);
    let mut args = named_continue(&role, &pair.first);

    let answer = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(answer["ok"], false, "{answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
    assert_eq!(details["account_id"], pair.first.id, "{answer}");
    let warning = json!({"read_at": timestamp(read), "may_charge_extra": true});
    assert_eq!(details["confirm_full_limit"], warning, "{answer}");
    assert_no_launch(&core);

    args["confirm_full_limit"] = json!({"read_at": timestamp(read)});
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(
        answer["error"]["details"]["confirm_full_limit"], warning,
        "{answer}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_unknown_limit_consent_resumes_with_a_standing_threshold_hold() {
    use crate::supervisor::duty::ASKABLE;

    struct Askable(String);
    impl Drop for Askable {
        fn drop(&mut self) {
            ASKABLE.lock().unwrap().retain(|id| id != &self.0);
        }
    }

    let (core, mut owner, pair, role, reset) = stopped_for_named_continue().await;
    ASKABLE.lock().unwrap().push(pair.first.id.clone());
    let _askable = Askable(pair.first.id.clone());
    // The cached reading is older than the stop. It cannot clear the threshold hold.
    pair.first.reading_at(&core, 20, reset, now() - 60 * MINUTE);
    let mut args = named_continue(&role, &pair.first);
    let question = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(question["ok"], false, "{question}");
    let details = &question["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{question}");
    assert_eq!(details["account_id"], pair.first.id, "{question}");
    let offer = &details["confirm_unknown_limit"];
    assert!(offer["offer_id"].is_string(), "{question}");
    assert_eq!(offer["may_charge_extra"], false, "{question}");
    assert_no_launch(&core);
    {
        let db = store(&core);
        let db = db.lock().unwrap();
        let row = db.account(&pair.first.id).unwrap().unwrap();
        assert!(
            db.threshold_stop(&pair.project, &pair.first.id)
                .unwrap()
                .is_some()
        );
        let hold = crate::accounts::gate::threshold::check(
            &db,
            &row,
            &pair.project,
            now(),
            db.account_reading_fresh_ms,
        )
        .unwrap()
        .expect("the threshold still holds when the person confirms");
        assert_eq!(hold.gate.percent, Some(99));
    }

    args["confirm_unknown_limit"] = json!({
        "offer_id": offer["offer_id"], "confirm_extra_charge": false,
    });
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(ok(&answer)["terminal"]["generation"], 2, "{answer}");
    assert_resume(&last_launch(&core), &pair.first, &role.launch);
}

#[derive(Clone, Copy)]
enum ContinuePlan {
    Listed,
    All,
    Legacy,
}

#[derive(Clone, Copy, Debug)]
enum ContinueAnswer {
    UnknownCost,
    NewlyPossible,
    Unread,
    Key,
    CodexKey,
    CodexOtherProvider,
    CodexKeyOnYes,
    CodexChangedSignIn,
    CodexChangesIdentityOnYes,
    CodexFullLimit(FullLimitSignIn),
    CodexSilentPayer,
    KnownNone,
    Token,
    SilentPayer,
}

#[derive(Clone, Copy, Debug)]
enum FullLimitSignIn {
    ChangedIdentity,
    ChangedPlan,
    Unchanged,
    Checked(FullLimitChange),
    RefreshedReading(u8),
}

#[derive(Clone, Copy, Debug)]
enum FullLimitChange {
    Status(Option<&'static str>),
    StatusAfterBreak,
    OwnerAnswerAfterBreak(&'static str, &'static str),
    FailedBreak,
    BreakBeforeAdmission,
}

fn full_yes_account(core: &Core, account: &Account) -> crate::store::AccountRecord {
    store(core)
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap()
}

fn break_full_yes_scope(core: &Core, account: &Account, project: &str) -> bool {
    let service = core.service();
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let row = full_yes_account(core, account);
    service
        .check_pressed_own_codex_payer(
            &row,
            &core.root.path().join(project),
            &env,
            std::time::Instant::now() + BOUND,
        )
        .is_err()
}

async fn threshold_continue_charges(
    client: AccountClient,
    plan_kind: ContinuePlan,
    answer: ContinueAnswer,
    confirm: bool,
) {
    let mut stale_yes_failure = None;
    threshold_continue_case(client, plan_kind, answer, confirm, &mut stale_yes_failure).await;
    assert!(stale_yes_failure.is_none(), "{stale_yes_failure:?}");
}

async fn threshold_continue_case(
    client: AccountClient,
    plan_kind: ContinuePlan,
    answer: ContinueAnswer,
    confirm: bool,
    stale_yes_failure: &mut Option<String>,
) {
    use crate::ipc::control::tests::account_plan::all_accounts::{person_choice, works_on_all};

    let case_began = std::time::Instant::now();
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let mut owner = policy_owner(&core).await;
    let project_key = "threshold-continue-charges";
    let project = core.project(project_key);
    let reads = Arc::new(AtomicUsize::new(0));
    let codex_statuses = Arc::new(AtomicUsize::new(0));
    let vendor = if client == AccountClient::ClaudeCode {
        let vendor = with_readings(&mut core);
        vendor.updated.store(true, Ordering::SeqCst);
        Some(vendor)
    } else {
        let reads = reads.clone();
        let statuses = codex_statuses.clone();
        core.launches = fake_codex_with_requests(&core, move |_, method| match method {
            "account/rateLimits/read" => {
                reads.fetch_add(1, Ordering::SeqCst);
            }
            "account/read" => {
                statuses.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        });
        None
    };
    let account = if vendor.is_some() {
        Account::register(&core, &mut owner, "source", client, false).await
    } else {
        let account = Account::create_codex(&mut owner, "source").await;
        account.catalogue(&["gpt-6.2-sol"]);
        account
    };
    let original_identity = "original@example.invalid";
    let set_fixture_sign_in = |identity: &str, plan: &str| {
        let reply = json!({
            "requiresOpenaiAuth": true,
            "account": {"type":"chatgpt","email":identity,"planType":plan},
        });
        fs::write(account.home.join(CODEX_ACCOUNT_ANSWER), reply.to_string()).unwrap();
    };
    let set_fixture_identity = |identity: &str| set_fixture_sign_in(identity, "plus");
    if matches!(
        answer,
        ContinueAnswer::CodexChangesIdentityOnYes | ContinueAnswer::CodexFullLimit(_)
    ) {
        set_fixture_identity(original_identity);
        let response = owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await;
        let sign_in = &ok(&response)["account"]["sign_in"];
        assert_eq!(sign_in["method"], "chatgpt", "{response}");
        assert_eq!(sign_in["plan"], "plus", "{response}");
        assert_eq!(sign_in["identity"], original_identity, "{response}");
    }
    if matches!(
        answer,
        ContinueAnswer::CodexKey
            | ContinueAnswer::CodexKeyOnYes
            | ContinueAnswer::CodexOtherProvider
            | ContinueAnswer::CodexSilentPayer
    ) {
        let subscription = owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await;
        assert_eq!(
            ok(&subscription)["account"]["sign_in"]["method"],
            "chatgpt",
            "{subscription}"
        );
    }
    match plan_kind {
        ContinuePlan::Listed => plan(&core, &project, &[(&account, None)], &[], false),
        ContinuePlan::All => works_on_all(&core, &project),
        ContinuePlan::Legacy => {}
    }
    let policy_before = policy(&mut owner, Some(&project)).await;
    ok(&save_policy(
        &mut owner,
        Some(&project),
        &policy_before["revision"],
        json!({"used_percent":99,"action":"wait_for_reset"}),
    )
    .await);
    let reset = in_an_hour();
    account.reading(&core, 20, reset);
    let (started, launch) = if vendor.is_some() {
        core.launch(&mut owner, &project, &account.id, "continued", "worker")
            .await
    } else {
        let started = start_codex(&mut owner, &project, &account, "continued").await;
        (started, last_launch(&core))
    };
    let terminal = &started["terminal"];
    if vendor.is_some() {
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        account.reading(&core, 99, reset);
        check_gates(&core, &project);
    } else {
        write_codex_rollout(&account, &launch);
        prove_codex(&core, terminal, &launch, false).await;
        account.reading(&core, 99, reset);
        codex_notify(&mut owner, terminal, &launch.session).await;
        for scope in service.pty.test_take_turn_gates() {
            service.pty.test_enforce_gate_scope(&service, scope);
        }
    }
    wait("the original generation stopped at 99 percent", || {
        let state = adapter(&core, terminal)?;
        let gate = &state["binding"]["gate_stop"];
        (gate["gate"] == "project_threshold"
            && gate["percent"] == 99
            && terminal_generation(&core, terminal, 1).is_none())
        .then_some(())
    })
    .await;
    // The verified session keeps its account. The temporary setup choice is
    // cleared to model a role that had been running under the project's plan.
    let role = started["role"]["id"].as_str().unwrap();
    core.db()
        .execute(
            "DELETE FROM role_accounts WHERE role_id = ?1 AND chosen_by = 'person'",
            [role],
        )
        .unwrap();
    assert_eq!(person_choice(&core, &started), None);

    let new_identity = "changed@example.invalid";
    if matches!(answer, ContinueAnswer::CodexChangedSignIn) {
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await);
        let update = owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":"none"}),
            )
            .await;
        let row = &ok(&update)["account"];
        assert_eq!(row["overage"], "none");
        assert_eq!(row["extra_charges"]["codex_top_up"], "off");
        assert_eq!(row["sign_in"]["method"], "chatgpt");
        assert_eq!(row["sign_in"]["plan"], "plus");
        assert!(row["sign_in"]["identity"].is_null());
        fs::write(
            account.home.join(CODEX_ACCOUNT_ANSWER),
            json!({
                "requiresOpenaiAuth": true,
                "account": {"type":"chatgpt","email":new_identity,"planType":"plus"},
            })
            .to_string(),
        )
        .unwrap();
    }

    if matches!(answer, ContinueAnswer::Key) {
        *vendor.as_ref().unwrap().method.lock().unwrap() = Some("api_key");
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await);
    } else {
        if !matches!(
            answer,
            ContinueAnswer::KnownNone
                | ContinueAnswer::CodexKey
                | ContinueAnswer::CodexChangedSignIn
                | ContinueAnswer::CodexOtherProvider
        ) {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":account.id,"overage":"unknown"}),
                )
                .await);
        }
        if matches!(answer, ContinueAnswer::Unread) {
            let stale = now() - 60 * MINUTE;
            account.reading_at(&core, 99, reset, stale);
        }
        if let Some(vendor) = &vendor {
            vendor.says(99, reset);
            match answer {
                ContinueAnswer::Token => {
                    let settings = json!({"env":{"CLAUDE_CODE_OAUTH_TOKEN":"fixture"}});
                    fs::write(account.home.join("settings.json"), settings.to_string()).unwrap();
                    *vendor.method.lock().unwrap() = Some("oauth_token");
                }
                ContinueAnswer::SilentPayer => *vendor.method.lock().unwrap() = Some("silent"),
                _ => {}
            }
            if matches!(
                answer,
                ContinueAnswer::NewlyPossible | ContinueAnswer::Token
            ) {
                vendor
                    .extra_usage
                    .lock()
                    .unwrap()
                    .insert(account.home.clone(), true);
                *vendor.charge_windows.lock().unwrap() = Some((99, reset));
            } else {
                *vendor.unanswered.lock().unwrap() = Some(account.home.clone());
            }
        } else {
            match answer {
                ContinueAnswer::CodexKey => {
                    fs::write(account.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
                }
                ContinueAnswer::CodexOtherProvider => {
                    fs::write(account.home.join(SIGNED_IN_WITH), ANOTHER_PROVIDER).unwrap();
                }
                ContinueAnswer::CodexSilentPayer => {
                    fs::write(account.home.join(TELLS_NO_PAYER), []).unwrap();
                }
                _ => {}
            }
            match answer {
                ContinueAnswer::UnknownCost | ContinueAnswer::Unread => {
                    fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
                }
                ContinueAnswer::NewlyPossible
                | ContinueAnswer::KnownNone
                | ContinueAnswer::CodexKey
                | ContinueAnswer::CodexOtherProvider
                | ContinueAnswer::CodexKeyOnYes
                | ContinueAnswer::CodexChangedSignIn
                | ContinueAnswer::CodexChangesIdentityOnYes
                | ContinueAnswer::CodexFullLimit(_)
                | ContinueAnswer::CodexSilentPayer => {
                    let percent = if matches!(answer, ContinueAnswer::CodexFullLimit(_)) {
                        100
                    } else {
                        99
                    };
                    let possible = matches!(
                        answer,
                        ContinueAnswer::NewlyPossible
                            | ContinueAnswer::CodexKeyOnYes
                            | ContinueAnswer::CodexFullLimit(_)
                            | ContinueAnswer::CodexSilentPayer
                    );
                    let reply = json!({"rateLimits":{
                        "limitId":"codex",
                        "primary":{"usedPercent":percent,"windowDurationMins":300,"resetsAt":reset / 1000},
                        "credits":{"hasCredits":possible,"unlimited":false,
                                   "balance":if possible { "5" } else { "0" }},
                    }});
                    fs::write(account.home.join(CODEX_LIMIT_ANSWER), reply.to_string()).unwrap();
                }
                ContinueAnswer::Key | ContinueAnswer::Token | ContinueAnswer::SilentPayer => {
                    unreachable!()
                }
            }
        }
    }

    let read_count = || {
        vendor.as_ref().map_or_else(
            || reads.load(Ordering::SeqCst),
            |vendor| vendor.asked_of(&account),
        )
    };
    let status_count = || {
        vendor.as_ref().map_or_else(
            || codex_statuses.load(Ordering::SeqCst),
            |vendor| vendor.status_after.lock().unwrap().len(),
        )
    };
    let assert_codex_payer_refused = |response: &Value, silence: bool| {
        assert_eq!(
            response["ok"], false,
            "the stopped session launched: {response}"
        );
        let error = &response["error"];
        let details = &error["details"];
        assert_eq!(details["account_id"], account.id, "{response}");
        let (code, reason) = if silence {
            ("conflict", "sign_in_unanswered")
        } else {
            ("account_unusable", "billing_unverified")
        };
        assert_eq!(details["reason"], reason, "{response}");
        assert_eq!(error["code"], code, "{response}");
        assert_eq!(error["retryable"], silence, "{response}");
        assert!(details.get("confirm_unknown_limit").is_none(), "{response}");
        assert!(details.get("confirm_full_limit").is_none(), "{response}");
        assert_no_launch(&core);
        let latest_generation: i64 = core
            .db()
            .query_row(
                "SELECT MAX(n) FROM generations WHERE terminal_id = ?1",
                [terminal["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(latest_generation, 1);
        assert_eq!(person_choice(&core, &started), None);
        let db = store(&core);
        let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
        assert_eq!(
            service.accounts.proofs.names_a_key(&row),
            matches!(
                answer,
                ContinueAnswer::CodexKey | ContinueAnswer::CodexKeyOnYes
            )
        );
    };
    let before = read_count();
    let statuses = status_count();
    let mut args = json!({
        "role_id":role, "expect_generation":1, "session":"resume",
        "expect_account_id":account.id,
    });
    let press_began = std::time::Instant::now();
    let pressed = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    if vendor.is_some() {
        println!(
            "ADE-1170 Claude Continue {answer:?} press_ms={} case_ms={} status_calls={} quota_calls={}",
            press_began.elapsed().as_millis(),
            case_began.elapsed().as_millis(),
            status_count() - statuses,
            read_count() - before,
        );
    }
    if matches!(answer, ContinueAnswer::Key) {
        assert_eq!(
            pressed["error"]["details"]["reason"], "billing_unverified",
            "{pressed}"
        );
        assert!(
            pressed["error"]["details"]
                .get("confirm_unknown_limit")
                .is_none(),
            "{pressed}"
        );
        assert_no_launch(&core);
        assert_eq!(person_choice(&core, &started), None);
        return;
    }
    if matches!(
        answer,
        ContinueAnswer::CodexKey
            | ContinueAnswer::CodexOtherProvider
            | ContinueAnswer::CodexSilentPayer
    ) {
        assert_codex_payer_refused(&pressed, matches!(answer, ContinueAnswer::CodexSilentPayer));
        assert_eq!(
            status_count() - statuses,
            1,
            "payer checks on the first press"
        );
        assert_eq!(
            read_count(),
            before,
            "quota was asked before proving the payer"
        );
        return;
    }
    if matches!(answer, ContinueAnswer::SilentPayer) {
        assert_eq!(pressed["ok"], false, "{pressed}");
        assert_eq!(pressed["error"]["code"], "conflict", "{pressed}");
        assert_eq!(
            pressed["error"]["details"]["reason"], "sign_in_unanswered",
            "{pressed}"
        );
        assert_eq!(pressed["error"]["retryable"], true, "{pressed}");
        assert!(
            pressed["error"]["details"]
                .get("confirm_unknown_limit")
                .is_none(),
            "{pressed}"
        );
        assert_no_launch(&core);
        assert!(terminal_generation(&core, terminal, 1).is_none());
        assert_eq!(person_choice(&core, &started), None);
        assert!(status_count() > statuses, "the core did not ask who pays");
        assert_eq!(
            read_count(),
            before,
            "the core asked quota before proving the payer"
        );
        return;
    }
    let started_again = if let ContinueAnswer::CodexFullLimit(sign_in) = answer {
        let full_offer = |response: &Value| {
            assert_eq!(response["ok"], false, "no start before consent: {response}");
            let details = &response["error"]["details"];
            assert_eq!(details["reason"], "vendor_limit_reached", "{response}");
            assert_eq!(details["account_id"], account.id, "{response}");
            let offer = &details["confirm_full_limit"];
            assert_eq!(offer["may_charge_extra"], true, "{response}");
            assert_eq!(offer["fresh"], true, "{response}");
            offer["read_at"]
                .as_str()
                .expect("a dated full reading")
                .to_owned()
        };
        let latest_generation = || -> i64 {
            core.db()
                .query_row(
                    "SELECT MAX(n) FROM generations WHERE terminal_id = ?1",
                    [terminal["id"].as_str().unwrap()],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let assert_still_stopped = || {
            assert_no_launch(&core);
            assert_eq!(latest_generation(), 1);
            assert!(terminal_generation(&core, terminal, 1).is_none());
            assert_eq!(person_choice(&core, &started), None);
        };
        let read_at = full_offer(&pressed);
        assert_still_stopped();
        assert_eq!(
            status_count() - statuses,
            1,
            "payer checks before the offer"
        );
        assert_eq!(read_count() - before, 1, "quota reads before the offer");
        {
            let db = store(&core);
            let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
            assert_eq!(
                row.account.sign_in.identity.as_deref(),
                Some(original_identity)
            );
            assert_eq!(row.account.sign_in.plan.as_deref(), Some("plus"));
            assert_eq!(row.account.limits.unwrap().read_at, read_at);
        }
        if let FullLimitSignIn::RefreshedReading(percent) = sign_in {
            let signed_in = full_yes_account(&core, &account).account.sign_in;
            let room = percent < 100;
            let reply = json!({"rateLimits":{
                "limitId":"codex",
                "primary":{"usedPercent":percent,"windowDurationMins":300,"resetsAt":reset / 1000},
                "credits":{"hasCredits":!room,"unlimited":false,
                           "balance":if room { "0" } else { "5" }},
            }});
            fs::write(account.home.join(CODEX_LIMIT_ANSWER), reply.to_string()).unwrap();
            let offered_at = crate::wire::accounts::parse_limit_timestamp(&read_at).unwrap();
            wait("a later quota reading time", || {
                (now() > offered_at).then_some(())
            })
            .await;
            let refreshed =
                tokio::task::block_in_place(|| service.read_limits_after_stop(&account.id, now()))
                    .unwrap()
                    .reading
                    .expect("Codex returned a replacement reading");
            assert_ne!(refreshed.read_at, read_at);
            assert_eq!(read_count() - before, 2, "one quota read after the offer");
            if room {
                let update = owner
                    .req(
                        "account.update",
                        json!({"account_id": account.id, "overage": "none"}),
                    )
                    .await;
                assert_eq!(ok(&update)["account"]["overage"], "none");
            }
            assert_eq!(full_yes_account(&core, &account).account.sign_in, signed_in);
            assert_still_stopped();

            let mut yes = args.clone();
            yes["confirm_full_limit"] = json!({"read_at":read_at,"confirm_extra_charge":true});
            let confirmed = owner.mutation("agent.relaunch", yes, Uuid::now_v7()).await;
            assert_eq!(
                status_count() - statuses,
                2,
                "one payer check on the old yes"
            );
            assert_eq!(read_count() - before, 2, "the old yes adds no quota read");
            let resumed = if room {
                assert_still_stopped();
                assert_eq!(confirmed["ok"], false, "{confirmed}");
                assert_eq!(
                    confirmed["error"]["details"]["reason"], "vendor_limit_unknown",
                    "the old yes has no quota answer of its own: {confirmed}"
                );
                let kept = full_yes_account(&core, &account).account;
                assert_eq!(kept.limits.as_ref(), Some(&refreshed));
                assert_eq!(kept.sign_in, signed_in);
                let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
                assert_eq!(status_count() - statuses, 3, "one payer check on retry");
                assert_eq!(read_count() - before, 3, "one quota read on retry");
                assert_eq!(resumed["ok"], true, "the plain press must start: {resumed}");
                resumed
            } else {
                assert_still_stopped();
                assert_eq!(confirmed["ok"], false, "{confirmed}");
                let details = &confirmed["error"]["details"];
                assert_eq!(details["reason"], "vendor_limit_reached", "{confirmed}");
                let offer = &details["confirm_full_limit"];
                assert_eq!(offer["read_at"], refreshed.read_at, "{confirmed}");
                assert_eq!(offer["may_charge_extra"], true, "{confirmed}");
                args["confirm_full_limit"] = json!({
                    "read_at":refreshed.read_at,"confirm_extra_charge":true,
                });
                let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
                assert_eq!(
                    status_count() - statuses,
                    3,
                    "one payer check on the new yes"
                );
                assert_eq!(read_count() - before, 2, "the new yes adds no quota read");
                resumed
            };
            assert_account(ok(&resumed), &account);
            assert_eq!(latest_generation(), 2);
            assert_eq!(last_launch(&core).session, launch.session);
            assert_eq!(person_choice(&core, &started), None);
            assert_no_launch(&core);
            return;
        }
        if let FullLimitSignIn::Checked(change) = sign_in {
            let signed_in = full_yes_account(&core, &account).account.sign_in;
            let reply_file = account.home.join(CODEX_ACCOUNT_ANSWER);
            let signed_out = json!({"requiresOpenaiAuth":true,"account":null}).to_string();
            let mut evidence_at_break = None;
            let (expected_plan, staged_break) = match change {
                FullLimitChange::Status(plan) => {
                    if let Some(plan) = plan {
                        set_fixture_sign_in(original_identity, plan);
                    } else {
                        let reply = json!({
                            "requiresOpenaiAuth": true,
                            "account": {"type":"chatgpt","email":original_identity},
                        });
                        fs::write(&reply_file, reply.to_string()).unwrap();
                    }
                    (plan, false)
                }
                FullLimitChange::StatusAfterBreak | FullLimitChange::OwnerAnswerAfterBreak(..) => {
                    let original: (String, i64) = core
                        .db()
                        .query_row(
                            "SELECT reading, read_at FROM account_readings WHERE account_id = ?1",
                            [&account.id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .unwrap();
                    fs::write(&reply_file, &signed_out).unwrap();
                    let closed = tokio::task::block_in_place(|| {
                        break_full_yes_scope(&core, &account, project_key)
                    });
                    assert!(closed, "the live payer must report signed out");
                    let broken = full_yes_account(&core, &account);
                    assert!(broken.charges.codex_scope_broken());
                    assert_eq!(broken.account.sign_in, signed_in);
                    evidence_at_break = broken.account.limits;
                    // Re-create an account left broken with a full reading by an older core.
                    under_lock(&core, || {
                        core.db()
                            .execute(
                                "INSERT INTO account_readings (account_id, reading, read_at)
                                 VALUES (?1, ?2, ?3) ON CONFLICT(account_id) DO NOTHING",
                                rusqlite::params![account.id, original.0, original.1],
                            )
                            .unwrap();
                    });
                    assert_eq!(
                        full_yes_account(&core, &account)
                            .account
                            .limits
                            .unwrap()
                            .read_at,
                        read_at,
                        "the broken row has the legacy reading before the heal"
                    );
                    set_fixture_identity(original_identity);
                    (Some("plus"), true)
                }
                FullLimitChange::FailedBreak => {
                    under_lock(&core, || {
                        core.db()
                            .execute_batch(&format!(
                                "CREATE TRIGGER refuse_full_yes_clear BEFORE DELETE ON account_readings
                                 WHEN OLD.account_id = '{}' BEGIN
                                 SELECT RAISE(ABORT, 'fixture cannot clear the full reading'); END",
                                account.id
                            ))
                            .unwrap();
                    });
                    fs::write(&reply_file, &signed_out).unwrap();
                    (Some("plus"), false)
                }
                FullLimitChange::BreakBeforeAdmission => (Some("plus"), false),
            };
            match change {
                FullLimitChange::Status(_) | FullLimitChange::StatusAfterBreak => {
                    let checked_at = crate::wire::accounts::parse_limit_timestamp(
                        signed_in.checked_at.as_deref().unwrap(),
                    )
                    .unwrap();
                    wait("the next status observation time", || {
                        (now() > checked_at).then_some(())
                    })
                    .await;
                    let response = owner
                        .req("account.check_sign_in", json!({"account_id":account.id}))
                        .await;
                    let status = &ok(&response)["account"]["sign_in"];
                    assert_eq!(status["state"], "signed_in", "{response}");
                    assert_eq!(status["method"], "chatgpt", "{response}");
                    assert_eq!(status["identity"], original_identity, "{response}");
                    assert_eq!(status["plan"], json!(expected_plan), "{response}");
                    assert_ne!(
                        status["checked_at"],
                        json!(signed_in.checked_at),
                        "{response}"
                    );
                }
                FullLimitChange::OwnerAnswerAfterBreak(field, value) => {
                    let mut update = json!({"account_id":account.id});
                    update[field] = json!(value);
                    let response = owner.req("account.update", update).await;
                    assert_eq!(
                        ok(&response)["account"]["overage"],
                        "possible",
                        "{response}"
                    );
                    assert_eq!(full_yes_account(&core, &account).account.sign_in, signed_in);
                }
                FullLimitChange::FailedBreak | FullLimitChange::BreakBeforeAdmission => {}
            }
            if staged_break {
                assert!(
                    !full_yes_account(&core, &account)
                        .charges
                        .codex_scope_broken()
                );
            }
            let mut yes = args.clone();
            yes["confirm_full_limit"] = json!({"read_at":read_at,"confirm_extra_charge":true});
            let before_yes = status_count();
            let reads_before_yes = read_count();
            let confirmed = if matches!(change, FullLimitChange::BreakBeforeAdmission) {
                let gate = service
                    .pty
                    .park_restart_of(terminal["id"].as_str().unwrap());
                let interrupt = async {
                    struct OpenOnDrop(Arc<crate::pty::tests_hook::Gate>);
                    impl Drop for OpenOnDrop {
                        fn drop(&mut self) {
                            self.0.open();
                        }
                    }
                    let _release = OpenOnDrop(Arc::clone(&gate));
                    let parked = tokio::time::timeout(BOUND, gate.arrived()).await.is_ok();
                    if parked {
                        // The first payer check and the check before stop have already passed.
                        // Record the break before launch_role makes its locked judgment.
                        fs::write(&reply_file, &signed_out)
                            .map(|()| {
                                tokio::task::block_in_place(|| {
                                    let refused =
                                        break_full_yes_scope(&core, &account, project_key);
                                    let broken = full_yes_account(&core, &account);
                                    assert!(broken.charges.codex_scope_broken());
                                    assert_eq!(broken.account.sign_in, signed_in);
                                    refused
                                })
                            })
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                };
                let (confirmed, interrupted) = tokio::join!(
                    owner.mutation("agent.relaunch", yes, Uuid::now_v7()),
                    interrupt
                );
                assert_eq!(
                    interrupted.unwrap(),
                    Some(true),
                    "the break must pass the parked launch"
                );
                confirmed
            } else {
                owner.mutation("agent.relaunch", yes, Uuid::now_v7()).await
            };
            let payer_checks = if matches!(change, FullLimitChange::BreakBeforeAdmission) {
                2 // The stale yes and the separate break observation.
            } else {
                1
            };
            assert_eq!(
                status_count() - before_yes,
                payer_checks,
                "payer checks on yes"
            );
            assert_eq!(read_count(), reads_before_yes, "yes does not read quota");
            if matches!(change, FullLimitChange::Status(Some("plus"))) {
                let resumed = ok(&confirmed);
                assert_eq!(latest_generation(), 2);
                assert_eq!(
                    full_yes_account(&core, &account)
                        .account
                        .limits
                        .unwrap()
                        .read_at,
                    read_at,
                    "an unchanged payer keeps the offered reading"
                );
                assert_account(resumed, &account);
                assert_eq!(last_launch(&core).session, launch.session);
                assert_eq!(person_choice(&core, &started), None);
                assert_no_launch(&core);
                return;
            }
            if confirmed["ok"] == true {
                assert_eq!(latest_generation(), 2, "{confirmed}");
                assert_eq!(last_launch(&core).session, launch.session);
                *stale_yes_failure = Some(format!(
                    "the old full-limit yes must leave the session stopped ({change:?}): {confirmed}"
                ));
                return;
            }
            assert_eq!(confirmed["ok"], false, "{confirmed}");
            assert_still_stopped();
            let after = full_yes_account(&core, &account);
            assert_eq!(after.account.sign_in.plan.as_deref(), expected_plan);
            if matches!(change, FullLimitChange::FailedBreak) {
                if after.charges.codex_scope_broken() {
                    *stale_yes_failure =
                        Some("a failed clear must not commit the payer scope break".into());
                    return;
                }
                assert_eq!(after.account.sign_in, signed_in);
                assert_eq!(after.account.limits.unwrap().read_at, read_at);
                under_lock(&core, || {
                    core.db()
                        .execute_batch("DROP TRIGGER refuse_full_yes_clear")
                        .unwrap();
                });
                let closed = tokio::task::block_in_place(|| {
                    break_full_yes_scope(&core, &account, project_key)
                });
                assert!(closed);
                let broken = full_yes_account(&core, &account);
                assert!(broken.charges.codex_scope_broken());
                assert!(broken.account.limits.is_none());
            } else {
                assert!(
                    after.account.limits.is_none(),
                    "the old reading must be cleared"
                );
                assert!(
                    evidence_at_break.is_none(),
                    "the break must clear the reading before any heal"
                );
            }
            if matches!(
                change,
                FullLimitChange::FailedBreak | FullLimitChange::BreakBeforeAdmission
            ) {
                set_fixture_identity(original_identity);
            }
            let before_retry = status_count();
            let requested = owner
                .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
                .await;
            let fresh_at = full_offer(&requested);
            assert_ne!(fresh_at, read_at, "the retry must offer a new reading");
            assert_still_stopped();
            assert_eq!(status_count() - before_retry, 1, "payer checks on retry");
            assert_eq!(read_count() - reads_before_yes, 1, "quota reads on retry");
            args["confirm_full_limit"] = json!({"read_at":fresh_at,"confirm_extra_charge":true});
            let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
            assert_account(ok(&resumed), &account);
            assert_eq!(latest_generation(), 2);
            assert_eq!(last_launch(&core).session, launch.session);
            assert_eq!(person_choice(&core, &started), None);
            assert_eq!(
                status_count() - before_retry,
                2,
                "payer checks through the new yes"
            );
            assert_eq!(
                read_count() - reads_before_yes,
                1,
                "the new yes uses the fresh reading"
            );
            assert_no_launch(&core);
            return;
        }
        let (identity, plan) = match sign_in {
            FullLimitSignIn::ChangedIdentity => (new_identity, "plus"),
            FullLimitSignIn::ChangedPlan => (original_identity, "pro"),
            FullLimitSignIn::Unchanged => (original_identity, "plus"),
            FullLimitSignIn::Checked(_) | FullLimitSignIn::RefreshedReading(_) => unreachable!(),
        };
        if !matches!(sign_in, FullLimitSignIn::Unchanged) {
            set_fixture_sign_in(identity, plan);
        }
        let mut yes = args.clone();
        yes["confirm_full_limit"] = json!({
            "read_at":read_at,"confirm_extra_charge":true,
        });
        let confirm_statuses = status_count();
        let confirm_reads = read_count();
        let confirmed = owner.mutation("agent.relaunch", yes, Uuid::now_v7()).await;
        if matches!(sign_in, FullLimitSignIn::Unchanged) {
            let resumed = ok(&confirmed);
            assert_eq!(status_count() - confirm_statuses, 1, "payer checks on yes");
            assert_eq!(read_count(), confirm_reads, "yes uses the offered reading");
            assert_eq!(latest_generation(), 2);
            resumed.clone()
        } else {
            assert_eq!(
                confirmed["ok"], false,
                "the old full-limit yes must leave the session stopped ({sign_in:?}): {confirmed}"
            );
            assert_still_stopped();
            assert_eq!(
                status_count() - confirm_statuses,
                1,
                "payer checks on old yes"
            );
            assert_eq!(read_count(), confirm_reads, "old yes does not read quota");
            {
                let db = store(&core);
                let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
                assert_eq!(row.account.sign_in.identity.as_deref(), Some(identity));
                assert_eq!(row.account.sign_in.plan.as_deref(), Some(plan));
                assert!(
                    row.account.limits.is_none(),
                    "the old reading must be cleared"
                );
            }
            let pressed_again = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
            full_offer(&pressed_again);
            assert_still_stopped();
            assert_eq!(
                status_count() - confirm_statuses,
                2,
                "payer checks on retry"
            );
            assert_eq!(read_count() - confirm_reads, 1, "quota reads on retry");
            return;
        }
    } else if matches!(answer, ContinueAnswer::KnownNone) {
        let resumed = ok(&pressed);
        assert_eq!(
            person_choice(&core, &started),
            None,
            "Continue pinned the account"
        );
        resumed.clone()
    } else {
        assert_eq!(pressed["ok"], false, "no start before consent: {pressed}");
        let details = &pressed["error"]["details"];
        assert_eq!(details["account_id"], account.id, "{pressed}");
        let offer = &details["confirm_unknown_limit"];
        assert!(offer["offer_id"].is_string(), "{pressed}");
        assert_eq!(offer["may_charge_extra"], true, "{pressed}");
        if matches!(answer, ContinueAnswer::Unread)
            || client == AccountClient::Codex && matches!(answer, ContinueAnswer::UnknownCost)
        {
            assert!(offer.get("used_percent").is_none(), "{pressed}");
        } else {
            assert_eq!(offer["used_percent"], 99, "{pressed}");
        }
        assert_no_launch(&core);
        assert_eq!(person_choice(&core, &started), None);
        assert!(read_count() > before, "the core did not ask the vendor");
        if matches!(answer, ContinueAnswer::CodexChangedSignIn) {
            let db = store(&core);
            let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
            assert_eq!(row.account.sign_in.identity.as_deref(), Some(new_identity));
            assert_eq!(json!(row.account.overage), "unknown");
            assert!(row.charges.codex_top_up.is_none());
            let limits = row.account.limits.as_ref().unwrap();
            assert_eq!(
                limits.codex_credits.as_ref().unwrap().has_credits,
                Some(false),
                "the quota reply was saved with zero credits"
            );
            assert_eq!(
                status_count() - statuses,
                1,
                "payer checks before the offer"
            );
        }
        if matches!(answer, ContinueAnswer::NewlyPossible) {
            let db = store(&core);
            let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
            assert_eq!(json!(row.account.overage), "possible");
        }
        if !confirm {
            return;
        }
        let retry_args = if matches!(answer, ContinueAnswer::CodexChangesIdentityOnYes) {
            let db = store(&core);
            let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
            assert_eq!(
                row.account.sign_in.identity.as_deref(),
                Some(original_identity)
            );
            assert_eq!(json!(row.account.overage), "unknown");
            assert_eq!(
                status_count() - statuses,
                1,
                "payer checks before the offer"
            );
            set_fixture_identity(new_identity);
            Some(args.clone())
        } else {
            None
        };
        args["confirm_unknown_limit"] = json!({
            "offer_id":offer["offer_id"],"confirm_extra_charge":true,
        });
        if matches!(answer, ContinueAnswer::CodexKeyOnYes) {
            // The offer was for the subscription. Only the client knows who pays now.
            fs::write(account.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
        }
        let confirm_statuses = status_count();
        let reads = read_count();
        let press_began = std::time::Instant::now();
        let confirmed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        if vendor.is_some() {
            println!(
                "ADE-1170 Claude Continue {answer:?} confirm_ms={} case_ms={} status_calls={} quota_calls={}",
                press_began.elapsed().as_millis(),
                case_began.elapsed().as_millis(),
                status_count() - confirm_statuses,
                read_count() - reads,
            );
        }
        if matches!(answer, ContinueAnswer::CodexKeyOnYes) {
            assert_codex_payer_refused(&confirmed, false);
            assert_eq!(
                confirm_statuses - statuses,
                1,
                "payer checks before the offer"
            );
            assert_eq!(status_count() - confirm_statuses, 1, "payer checks on yes");
            assert_eq!(read_count(), reads, "quota was asked after the switch");
            return;
        }
        if matches!(answer, ContinueAnswer::CodexChangedSignIn) {
            assert_eq!(status_count() - confirm_statuses, 1, "payer checks on yes");
        }
        if matches!(answer, ContinueAnswer::Token) {
            assert!(
                confirm_statuses > statuses,
                "the core did not check the payer before offering"
            );
            assert!(
                status_count() > confirm_statuses,
                "the core did not recheck the payer on yes"
            );
        }
        let confirmed = if let Some(mut retry_args) = retry_args {
            assert_eq!(
                confirmed["ok"], false,
                "the old yes must leave the session stopped: {confirmed}"
            );
            let error = &confirmed["error"];
            assert_eq!(error["code"], "conflict", "{confirmed}");
            assert_eq!(
                error["details"]["reason"], "unknown_limit_offer_changed",
                "{confirmed}"
            );
            assert_eq!(error["retryable"], true, "{confirmed}");
            assert!(
                error["details"].get("confirm_unknown_limit").is_none(),
                "{confirmed}"
            );
            assert!(
                error["details"].get("confirm_full_limit").is_none(),
                "{confirmed}"
            );
            assert_eq!(
                status_count() - confirm_statuses,
                1,
                "payer checks on old yes"
            );
            assert_eq!(read_count(), reads, "old yes did not need a quota read");
            let assert_still_stopped = || {
                assert_no_launch(&core);
                let latest_generation: i64 = core
                    .db()
                    .query_row(
                        "SELECT MAX(n) FROM generations WHERE terminal_id = ?1",
                        [terminal["id"].as_str().unwrap()],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(latest_generation, 1);
                assert!(terminal_generation(&core, terminal, 1).is_none());
                assert_eq!(person_choice(&core, &started), None);
            };
            assert_still_stopped();
            {
                let db = store(&core);
                let row = db.lock().unwrap().account(&account.id).unwrap().unwrap();
                assert_eq!(row.account.sign_in.identity.as_deref(), Some(new_identity));
                assert_eq!(json!(row.account.overage), "unknown");
            }

            let pressed_again = owner
                .mutation("agent.relaunch", retry_args.clone(), Uuid::now_v7())
                .await;
            assert_eq!(pressed_again["ok"], false, "{pressed_again}");
            assert_eq!(
                pressed_again["error"]["code"], "account_unusable",
                "{pressed_again}"
            );
            let details = &pressed_again["error"]["details"];
            assert_eq!(details["reason"], "vendor_limit_unknown", "{pressed_again}");
            assert_eq!(details["account_id"], account.id, "{pressed_again}");
            let fresh_offer = &details["confirm_unknown_limit"];
            assert_eq!(fresh_offer["may_charge_extra"], true, "{pressed_again}");
            assert_eq!(fresh_offer["used_percent"], 99, "{pressed_again}");
            let fresh_id = fresh_offer["offer_id"].as_str().expect("a fresh offer ID");
            assert_ne!(fresh_id, offer["offer_id"].as_str().unwrap());
            assert_still_stopped();

            retry_args["confirm_unknown_limit"] = json!({
                "offer_id":fresh_id,"confirm_extra_charge":true,
            });
            owner
                .mutation("agent.relaunch", retry_args, Uuid::now_v7())
                .await
        } else {
            confirmed
        };
        ok(&confirmed).clone()
    };
    assert!(read_count() > before, "the core did not ask the vendor");
    assert_eq!(started_again["terminal"]["generation"], 2);
    assert_account(&started_again, &account);
    let resumed = last_launch(&core);
    assert_eq!(resumed.session, launch.session);
    assert_eq!(person_choice(&core, &started), None);
    if matches!(answer, ContinueAnswer::CodexFullLimit(_)) {
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_claude_asks_after_unknown_cost_at_99() {
    if has_a_probe() {
        println!("ADE-1170 running threshold_continue_claude_asks_after_unknown_cost_at_99");
        threshold_continue_charges(
            AccountClient::ClaudeCode,
            ContinuePlan::Listed,
            ContinueAnswer::UnknownCost,
            false,
        )
        .await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_claude_asks_after_discovering_extra_charges_at_99() {
    if has_a_probe() {
        println!(
            "ADE-1170 running threshold_continue_claude_asks_after_discovering_extra_charges_at_99"
        );
        threshold_continue_charges(
            AccountClient::ClaudeCode,
            ContinuePlan::Listed,
            ContinueAnswer::NewlyPossible,
            false,
        )
        .await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_asks_after_unknown_cost_at_99() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::UnknownCost,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_asks_after_discovering_extra_charges_at_99() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::NewlyPossible,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_asks_about_an_unread_limit_with_a_listed_plan() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::Unread,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_asks_about_an_unread_limit_with_all_accounts() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::All,
        ContinueAnswer::Unread,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_asks_about_an_unread_limit_without_a_managed_plan() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Legacy,
        ContinueAnswer::Unread,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_refuses_a_key_switch() {
    threshold_continue_charges(
        AccountClient::ClaudeCode,
        ContinuePlan::Listed,
        ContinueAnswer::Key,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_refuses_a_key_switch_before_the_offer() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexKey,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_refuses_a_key_switch_on_yes() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexKeyOnYes,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_refuses_another_provider_before_quota() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexOtherProvider,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_refuses_a_silent_payer_before_quota() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexSilentPayer,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_retires_no_extra_charges_after_sign_in_changes() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexChangedSignIn,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_requires_a_new_offer_after_identity_changes_on_yes() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexChangesIdentityOnYes,
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_full_yes_rejects_changed_identity() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexFullLimit(FullLimitSignIn::ChangedIdentity),
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_full_yes_rejects_changed_plan() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexFullLimit(FullLimitSignIn::ChangedPlan),
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_codex_full_yes_resumes_unchanged_sign_in_once() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexFullLimit(FullLimitSignIn::Unchanged),
        true,
    )
    .await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConsentRoad {
    FirstStart,
    AllAccountsFirstStart,
    Plan,
    SavedChoice,
    NoPlan,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConsentLimit {
    Full,
    Unknown,
}

impl ConsentLimit {
    fn field(self) -> &'static str {
        match self {
            Self::Full => "confirm_full_limit",
            Self::Unknown => "confirm_unknown_limit",
        }
    }

    fn evidence(self) -> &'static str {
        match self {
            Self::Full => "read_at",
            Self::Unknown => "offer_id",
        }
    }
}

const CONSENT_ORIGINAL: &str = "original@example.invalid";
const CONSENT_OTHER: &str = "other@example.invalid";

struct ConsentCase {
    core: Core,
    owner: Client,
    account: Account,
    op: &'static str,
    args: Value,
    first: Option<Launch>,
    payer_reads: Arc<AtomicUsize>,
    quota_reads: Arc<AtomicUsize>,
    payer_reads_at_quota: Arc<AtomicUsize>,
}

impl ConsentCase {
    async fn codex(road: ConsentRoad, limit: ConsentLimit) -> Self {
        use crate::ipc::control::tests::account_plan::all_accounts::{person_choice, works_on_all};

        let mut core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let service = core.service();
        service.pty.test_park_periodic_gate_checks();
        // Hold turn and terminal checks so neither can stop the fixture before agent.stop.
        service.pty.test_queue_turn_gates();
        let payer_reads = Arc::new(AtomicUsize::new(0));
        let quota_reads = Arc::new(AtomicUsize::new(0));
        let payer_reads_at_quota = Arc::new(AtomicUsize::new(0));
        let payer = payer_reads.clone();
        let quota = quota_reads.clone();
        let payer_at_quota = payer_reads_at_quota.clone();
        core.launches = fake_codex_with_requests(&core, move |_, method| match method {
            "account/read" => {
                payer.fetch_add(1, Ordering::SeqCst);
            }
            "account/rateLimits/read" => {
                payer_at_quota.store(payer.load(Ordering::SeqCst), Ordering::SeqCst);
                quota.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        });
        let mut owner = consent_owner(&core).await;
        let project = core.project("consent");
        let account = Account::create_codex(&mut owner, "subscription").await;
        account.catalogue(&["gpt-6.2-sol"]);
        consent_codex_sign_in(&account, CONSENT_ORIGINAL, "plus");
        let before = payer_reads.load(Ordering::SeqCst);
        let quota_before = quota_reads.load(Ordering::SeqCst);
        let checked = owner
            .req("account.check_sign_in", json!({"account_id":account.id}))
            .await;
        assert_eq!(
            ok(&checked)["account"]["sign_in"]["identity"],
            CONSENT_ORIGINAL
        );
        assert_eq!(payer_reads.load(Ordering::SeqCst), before + 1);
        assert_eq!(quota_reads.load(Ordering::SeqCst), quota_before);
        let overage = if road == ConsentRoad::AllAccountsFirstStart {
            "unknown"
        } else {
            "none"
        };
        consent_account_request_with_gate(
            &mut owner,
            &account,
            "account.update",
            json!({"account_id":account.id,"overage":overage}),
        )
        .await;
        match road {
            ConsentRoad::AllAccountsFirstStart => works_on_all(&core, &project),
            ConsentRoad::NoPlan => {}
            _ => plan(&core, &project, &[(&account, None)], &[], false),
        }
        let reset = in_an_hour();
        let (op, args, first) = if matches!(
            road,
            ConsentRoad::FirstStart | ConsentRoad::AllAccountsFirstStart
        ) {
            let mut args = json!({
                "project_id":project, "role":{"key":"worker","title":"Worker"},
                "client":"codex", "model":"gpt-6.2-sol", "effort":"high",
                "cwd":{"kind":"project"}, "control":{"set":"worker"},
            });
            if road == ConsentRoad::FirstStart {
                args["account_id"] = json!(account.id);
            }
            ("agent.start", args, None)
        } else {
            account.reading(&core, 20, reset);
            let started = start_codex(&mut owner, &project, &account, "worker").await;
            let first = last_launch(&core);
            let terminal = &started["terminal"];
            write_codex_rollout(&account, &first);
            prove_codex(&core, terminal, &first, false).await;
            let native_limit = road != ConsentRoad::SavedChoice;
            if native_limit {
                for (event, error) in [
                    ("task_started", Value::Null),
                    (
                        "task_complete",
                        json!({"message":"Fixture limit","codex_error_info":"usage_limit_exceeded"}),
                    ),
                ] {
                    append_launch_record(
                        &account,
                        &first,
                        json!({"type":"event_msg","timestamp":timestamp(now()),
                            "payload":{"type":event,"turn_id":"vendor-limit","error":error}}),
                    );
                }
            }
            wait("the Codex conversation can be resumed", || {
                let state = adapter(&core, terminal)?;
                (state["binding"]["session"]["resumable"] == true
                    && (!native_limit
                        || (state["binding"]["state"] == "at_limit"
                            && state["turn"]["end"]["processes"] == "nothing")))
                    .then_some(())
            })
            .await;
            ok(&owner
                .mutation("agent.stop", stop(&started), Uuid::now_v7())
                .await);
            let saved = wait("generation one has ended", || {
                let state = adapter(&core, terminal)?;
                (state["binding"]["state"] == "ended"
                    && terminal_generation(&core, terminal, 1).is_none())
                .then_some(state)
            })
            .await;
            assert_ne!(saved["binding"]["gate_stop"]["gate"], "project_threshold");
            if native_limit {
                assert_eq!(saved["ended_in"], "at_limit", "{saved}");
            }
            let role = started["role"]["id"].as_str().unwrap();
            if road == ConsentRoad::Plan {
                core.db()
                    .execute(
                        "DELETE FROM role_accounts WHERE role_id = ?1 AND chosen_by = 'person'",
                        [role],
                    )
                    .unwrap();
                assert_eq!(person_choice(&core, &started), None);
            } else if road == ConsentRoad::SavedChoice {
                assert_eq!(person_choice(&core, &started), Some(account.id.clone()));
            }
            (
                "agent.relaunch",
                json!({"role_id":role,"session":"resume","expect_generation":1}),
                Some(first),
            )
        };
        match limit {
            ConsentLimit::Full => {
                let stopped_at = now();
                wait("the reading follows the stopped generation", || {
                    (now() > stopped_at).then_some(())
                })
                .await;
                account.reading(&core, 100, reset);
                fs::write(
                    account.home.join(CODEX_LIMIT_ANSWER),
                    json!({"rateLimits":{
                        "limitId":"codex",
                        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset / 1000},
                        "credits":{"hasCredits":false,"balance":"0","unlimited":false},
                    }})
                    .to_string(),
                )
                .unwrap();
            }
            ConsentLimit::Unknown => {
                let stale = now() - 60 * MINUTE;
                account.reading_at(&core, 20, reset, stale);
                fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
            }
        }
        Self {
            core,
            owner,
            account,
            op,
            args,
            first,
            payer_reads,
            quota_reads,
            payer_reads_at_quota,
        }
    }

    async fn plain_press(&mut self) -> Value {
        self.owner
            .mutation(self.op, self.args.clone(), Uuid::now_v7())
            .await
    }

    async fn check_sign_in(&mut self, identity: &str) {
        let (payer, quota) = self.requests();
        let checked = self
            .owner
            .req(
                "account.check_sign_in",
                json!({"account_id":self.account.id}),
            )
            .await;
        assert_eq!(ok(&checked)["account"]["sign_in"]["identity"], identity);
        // This RPC reads the payer synchronously. Its limit follower uses the parked clock.
        assert_eq!(self.requests(), (payer + 1, quota));
    }

    async fn read_quota(&mut self) {
        let (payer, quota) = self.requests();
        consent_account_request_with_gate(
            &mut self.owner,
            &self.account,
            "account.read_limits",
            json!({"account_id":self.account.id}),
        )
        .await;
        assert_eq!(self.requests().0, payer);
        // The route can reuse a reading the preceding plain press just stored.
        assert!((quota..=quota + 1).contains(&self.requests().1));
    }

    async fn answer_top_up_off(&mut self) {
        let before = self.requests();
        let answer = consent_account_request_with_gate(
            &mut self.owner,
            &self.account,
            "account.update",
            json!({"account_id":self.account.id,"codex_top_up":"off"}),
        )
        .await;
        assert_eq!(ok(&answer)["account"]["overage"], "none");
        assert_eq!(self.requests(), before);
    }

    fn requests(&self) -> (usize, usize) {
        (
            self.payer_reads.load(Ordering::SeqCst),
            self.quota_reads.load(Ordering::SeqCst),
        )
    }

    fn offer(&self, response: &Value, limit: ConsentLimit) -> Value {
        let details = &response["error"]["details"];
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(details["account_id"], self.account.id, "{response}");
        let offer = &details[limit.field()];
        assert!(offer[limit.evidence()].is_string(), "{response}");
        self.assert_no_start();
        offer.clone()
    }

    fn yes(&self, limit: ConsentLimit, offer: &Value) -> Value {
        let mut args = self.args.clone();
        args["expect_account_id"] = json!(self.account.id);
        let mut answer = json!({});
        answer[limit.evidence()] = offer[limit.evidence()].clone();
        if offer["may_charge_extra"] == true {
            answer["confirm_extra_charge"] = json!(true);
        }
        args[limit.field()] = answer;
        args
    }

    fn assert_generation_count(&self, expected: i64) {
        let generations: i64 = self
            .core
            .db()
            .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(generations, expected);
    }

    fn assert_no_start(&self) {
        self.assert_generation_count(if self.first.is_some() { 1 } else { 0 });
        assert_no_launch(&self.core);
    }

    fn assert_started(&self, response: &Value) {
        let result = ok(response);
        assert_account(result, &self.account);
        let launch = last_launch(&self.core);
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_HOME")),
            Some(self.account.home.as_os_str()),
        );
        if let Some(first) = &self.first {
            assert_eq!(result["terminal"]["generation"], 2);
            assert_eq!(launch.session, first.session);
            self.assert_generation_count(2);
        } else {
            assert_eq!(result["terminal"]["generation"], 1);
            self.assert_generation_count(1);
        }
        assert_no_launch(&self.core);
    }
}

async fn consent_owner(core: &Core) -> Client {
    drop(core.owner().await);
    let features = [FEATURES, &["confirm_full_limit", "confirm_unknown_limit"]].concat();
    let (owner, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert_eq!(welcome["principal"]["kind"], "owner");
    let features = welcome["features"].as_array().unwrap();
    assert!(features.contains(&json!("confirm_full_limit")));
    assert!(features.contains(&json!("confirm_unknown_limit")));
    owner
}

async fn consent_account_request_with_gate(
    owner: &mut Client,
    account: &Account,
    op: &str,
    args: Value,
) -> Value {
    // Update and Read limits dispatch a detached account check. Finish its sweep before
    // taking the count for a person's press or starting another generation.
    let returned = crate::pty::tests_hook::park_at("account check returned", &account.id);
    let answer = owner.req(op, args).await;
    let swept = answer["ok"] == true && returned.parks_within(BOUND);
    returned.open();
    ok(&answer);
    assert!(swept, "{op}'s account gate did not finish");
    answer
}

fn consent_codex_sign_in(account: &Account, identity: &str, plan: &str) {
    let answer = json!({
        "requiresOpenaiAuth":true,
        "account":{"type":"chatgpt","email":identity,"planType":plan},
    });
    fs::write(account.home.join(CODEX_ACCOUNT_ANSWER), answer.to_string()).unwrap();
}

#[derive(Clone, Copy)]
enum ConsentChange {
    Identity,
    Plan,
    Key,
    Silent,
}

async fn refuse_codex_yes(
    case: &mut ConsentCase,
    limit: ConsentLimit,
    change: ConsentChange,
) -> Value {
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);
    match change {
        ConsentChange::Identity => {
            consent_codex_sign_in(&case.account, CONSENT_OTHER, "plus");
        }
        ConsentChange::Plan => consent_codex_sign_in(&case.account, CONSENT_ORIGINAL, "pro"),
        ConsentChange::Key => fs::write(
            case.account.home.join(CODEX_ACCOUNT_ANSWER),
            r#"{"requiresOpenaiAuth":true,"account":{"type":"apiKey"}}"#,
        )
        .unwrap(),
        ConsentChange::Silent => fs::write(case.account.home.join(TELLS_NO_PAYER), []).unwrap(),
    }
    let (payer, quota) = case.requests();
    let refused = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    assert_eq!(
        refused["ok"], false,
        "the old yes must start nothing: {refused}"
    );
    case.assert_no_start();
    let error = &refused["error"];
    let details = &error["details"];
    assert!(details.get("confirm_full_limit").is_none(), "{refused}");
    assert!(details.get("confirm_unknown_limit").is_none(), "{refused}");
    let (code, reason) = match (limit, change) {
        (_, ConsentChange::Key) => ("account_unusable", "billing_unverified"),
        (_, ConsentChange::Silent) => ("conflict", "sign_in_unanswered"),
        (ConsentLimit::Full, _) => ("account_unusable", "reading_unknown"),
        (ConsentLimit::Unknown, _) => ("conflict", "unknown_limit_offer_changed"),
    };
    assert_eq!(error["code"], code, "{refused}");
    assert_eq!(details["reason"], reason, "{refused}");
    assert_eq!(case.requests().1, quota, "quota reads on the old yes");
    assert_eq!(case.requests().0 - payer, 1, "payer checks on the old yes");
    let row = full_yes_account(&case.core, &case.account);
    match change {
        ConsentChange::Identity => {
            assert_eq!(row.account.sign_in.identity.as_deref(), Some(CONSENT_OTHER));
            assert!(
                row.account.limits.is_none(),
                "the old reading must be retired"
            );
        }
        ConsentChange::Plan => {
            assert_eq!(
                row.account.sign_in.identity.as_deref(),
                Some(CONSENT_ORIGINAL)
            );
            assert_eq!(row.account.sign_in.plan.as_deref(), Some("pro"));
            assert!(
                row.account.limits.is_none(),
                "the old reading must be retired"
            );
        }
        ConsentChange::Key => assert!(row.charges.codex_scope_broken()),
        ConsentChange::Silent => {
            assert_eq!(error["retryable"], true, "{refused}");
            assert_eq!(
                error["message"],
                "The client on the account did not say who is signed in. Try again in a minute",
                "{refused}",
            );
            assert_eq!(
                row.account.sign_in.identity.as_deref(),
                Some(CONSENT_ORIGINAL)
            );
            assert!(!row.charges.codex_scope_broken());
        }
    }
    offer
}

async fn already_saved_codex_yes(road: ConsentRoad, limit: ConsentLimit) {
    let mut case = ConsentCase::codex(road, limit).await;
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);

    consent_codex_sign_in(&case.account, CONSENT_OTHER, "plus");
    case.check_sign_in(CONSENT_OTHER).await;
    assert!(
        full_yes_account(&case.core, &case.account)
            .account
            .limits
            .is_none()
    );

    let (payer_before, quota_before) = case.requests();
    let refused = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    let (payer_after, quota_after) = case.requests();
    let payer_reads_before_quota = (quota_after > quota_before)
        .then(|| case.payer_reads_at_quota.load(Ordering::SeqCst) - payer_before);
    let details = &refused["error"]["details"];
    let replacement = &details[limit.field()];
    eprintln!(
        "change_already_saved {}: {}",
        limit.field(),
        json!({
            "old": {
                "read_at": offer["read_at"], "offer_id": offer["offer_id"],
                "may_charge_extra": offer["may_charge_extra"],
            },
            "new": {
                "read_at": replacement["read_at"], "offer_id": replacement["offer_id"],
                "may_charge_extra": replacement["may_charge_extra"],
            },
            "payer_reads": payer_after - payer_before,
            "quota_reads": quota_after - quota_before,
            "payer_reads_before_quota": payer_reads_before_quota,
        })
    );

    let replacement = case.offer(&refused, limit);
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    let reason = match limit {
        ConsentLimit::Full => "vendor_limit_reached",
        ConsentLimit::Unknown => "vendor_limit_unknown",
    };
    assert_eq!(details["reason"], reason, "{refused}");
    assert_eq!(replacement["may_charge_extra"], true, "{refused}");
    assert_ne!(
        replacement[limit.evidence()],
        offer[limit.evidence()],
        "the old yes must receive a different question: {refused}"
    );
    assert_eq!(payer_after - payer_before, 1, "payer checks on the old yes");
    let (quota_reads, payer_before_quota) = match limit {
        ConsentLimit::Full => (1, Some(1)),
        ConsentLimit::Unknown => (0, None),
    };
    assert_eq!(
        quota_after - quota_before,
        quota_reads,
        "quota reads on the old yes"
    );
    assert_eq!(
        payer_reads_before_quota, payer_before_quota,
        "payer checks before quota on the old yes"
    );
    let row = full_yes_account(&case.core, &case.account);
    assert_eq!(row.account.sign_in.identity.as_deref(), Some(CONSENT_OTHER));
}

async fn unchanged_codex_yes(road: ConsentRoad, limit: ConsentLimit) {
    let mut case = ConsentCase::codex(road, limit).await;
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);
    let (payer, quota) = case.requests();
    let started = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    case.assert_started(&started);
    assert_eq!(
        case.requests().0 - payer,
        1,
        "payer checks on an unchanged yes"
    );
    assert_eq!(case.requests().1, quota, "quota reads on an unchanged yes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_all_accounts_codex_full_yes_refuses_an_unsaved_payer_without_quota() {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::AllAccountsFirstStart, limit).await;
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);

    // The cached window has become stale while the question is open.
    case.account
        .reading_at(&case.core, 20, in_an_hour(), now() - 60 * MINUTE);
    consent_codex_sign_in(&case.account, CONSENT_OTHER, "plus");
    let (payer, quota) = case.requests();
    let refused = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;

    assert_eq!(case.requests().1 - quota, 0, "quota reads on the old yes");
    assert_eq!(case.requests().0 - payer, 1, "payer checks on the old yes");
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "reading_unknown",
        "{refused}"
    );
    case.assert_no_start();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_all_accounts_codex_full_yes_checks_a_saved_payer_before_quota() {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::AllAccountsFirstStart, limit).await;
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);

    consent_codex_sign_in(&case.account, CONSENT_OTHER, "plus");
    case.check_sign_in(CONSENT_OTHER).await;
    let saved = full_yes_account(&case.core, &case.account);
    assert!(saved.account.limits.is_none());
    assert!(crate::accounts::moves::unchecked(&saved));

    let (payer, quota) = case.requests();
    let refused = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    let (payer_after, quota_after) = case.requests();
    assert!(quota_after - quota <= 1, "quota reads on the old yes");
    if quota_after > quota {
        assert_eq!(
            case.payer_reads_at_quota.load(Ordering::SeqCst) - payer,
            1,
            "payer checks before quota on the old yes"
        );
    }
    assert_eq!(payer_after - payer, 1, "payer checks on the old yes");
    assert_eq!(refused["ok"], false, "{refused}");
    case.assert_no_start();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_all_accounts_codex_full_yes_starts_once_on_the_same_payer() {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::AllAccountsFirstStart, limit).await;
    let offered = case.plain_press().await;
    let offer = case.offer(&offered, limit);
    let yes = case.yes(limit, &offer);
    let (payer, _) = case.requests();
    let started = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;

    case.assert_started(&started);
    assert_eq!(case.requests().0 - payer, 1, "payer checks on the yes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_first_codex_full_yes_refuses_a_changed_identity() {
    let mut case = ConsentCase::codex(ConsentRoad::FirstStart, ConsentLimit::Full).await;
    refuse_codex_yes(&mut case, ConsentLimit::Full, ConsentChange::Identity).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_first_codex_unknown_yes_refuses_a_changed_plan() {
    let mut case = ConsentCase::codex(ConsentRoad::FirstStart, ConsentLimit::Unknown).await;
    refuse_codex_yes(&mut case, ConsentLimit::Unknown, ConsentChange::Plan).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_saved_codex_full_yes_refuses_a_changed_plan() {
    let mut case = ConsentCase::codex(ConsentRoad::SavedChoice, ConsentLimit::Full).await;
    refuse_codex_yes(&mut case, ConsentLimit::Full, ConsentChange::Plan).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_saved_codex_unknown_yes_checks_the_same_payer_once() {
    unchanged_codex_yes(ConsentRoad::SavedChoice, ConsentLimit::Unknown).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_unplanned_codex_full_yes_refuses_a_key() {
    let mut case = ConsentCase::codex(ConsentRoad::NoPlan, ConsentLimit::Full).await;
    refuse_codex_yes(&mut case, ConsentLimit::Full, ConsentChange::Key).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_unplanned_codex_unknown_yes_checks_the_same_payer_once() {
    unchanged_codex_yes(ConsentRoad::NoPlan, ConsentLimit::Unknown).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_plan_codex_unknown_yes_refuses_a_silent_payer() {
    let mut case = ConsentCase::codex(ConsentRoad::Plan, ConsentLimit::Unknown).await;
    refuse_codex_yes(&mut case, ConsentLimit::Unknown, ConsentChange::Silent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_plan_codex_full_yes_checks_the_same_payer_once() {
    unchanged_codex_yes(ConsentRoad::Plan, ConsentLimit::Full).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_plan_codex_full_yes_refuses_a_change_already_saved() {
    already_saved_codex_yes(ConsentRoad::Plan, ConsentLimit::Full).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_plan_codex_full_yes_starts_once_for_a_saved_payer_with_new_room() {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::Plan, limit).await;
    let asked = case.plain_press().await;
    let offer = case.offer(&asked, limit);
    let yes = case.yes(limit, &offer);

    consent_codex_sign_in(&case.account, CONSENT_OTHER, "plus");
    case.check_sign_in(CONSENT_OTHER).await;
    assert!(
        full_yes_account(&case.core, &case.account)
            .account
            .limits
            .is_none()
    );
    let offer_at = offer["read_at"].as_str().unwrap();
    let offer_at = crate::wire::accounts::parse_limit_timestamp(offer_at).unwrap();
    wait("the new payer's room is measured after the offer", || {
        (now() > offer_at).then_some(())
    })
    .await;
    fs::write(
        case.account.home.join(CODEX_LIMIT_ANSWER),
        json!({"rateLimits":{
            "limitId":"codex",
            "primary":{"usedPercent":20,"windowDurationMins":300,"resetsAt":in_an_hour() / 1000},
            "credits":{"hasCredits":false,"balance":"0","unlimited":false},
        }})
        .to_string(),
    )
    .unwrap();
    case.read_quota().await;
    case.answer_top_up_off().await;
    let current = full_yes_account(&case.core, &case.account)
        .account
        .limits
        .unwrap();
    assert_ne!(json!(current.read_at), offer["read_at"]);
    assert_eq!(json!(current.verdict), "room");

    let (payer, quota) = case.requests();
    let started = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    case.assert_started(&started);
    assert_eq!(case.requests().0 - payer, 1, "payer checks with fresh room");
    assert_eq!(case.requests().1, quota, "quota reads with fresh room");
}

async fn next_codex_offer_after_change(identity: &str) -> (ConsentCase, Value, Value) {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::Plan, limit).await;
    let old = refuse_codex_yes(&mut case, limit, ConsentChange::Identity).await;
    consent_codex_sign_in(&case.account, identity, "plus");

    let quota = case.requests().1;
    let retry = case.plain_press().await;
    let offered_again = case.offer(&retry, limit);
    assert_ne!(offered_again["read_at"], old["read_at"]);
    assert_eq!(offered_again["may_charge_extra"], true, "{retry}");
    assert_eq!(
        case.requests().1 - quota,
        1,
        "quota reads on the plain press"
    );
    assert_eq!(offered_again["fresh"], true, "{retry}");
    let before_check = full_yes_account(&case.core, &case.account);
    assert_eq!(
        before_check.account.sign_in.identity.as_deref(),
        Some(CONSENT_OTHER)
    );

    (case, old, offered_again)
}

async fn resume_without_settings(identity: &str) {
    let limit = ConsentLimit::Full;
    let (mut case, old, mut offer) = next_codex_offer_after_change(identity).await;
    if identity == CONSENT_ORIGINAL {
        let (payer, quota) = case.requests();
        let yes = case.yes(limit, &offer);
        let refused = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
        assert_eq!(refused["ok"], false, "the payer changed back: {refused}");
        assert_eq!(
            refused["error"]["details"]["reason"], "reading_unknown",
            "{refused}"
        );
        assert_eq!(case.requests(), (payer + 1, quota));
        case.assert_no_start();
        let row = full_yes_account(&case.core, &case.account);
        assert_eq!(row.account.sign_in.identity.as_deref(), Some(identity));
        assert!(row.account.limits.is_none());
        let retry = case.plain_press().await;
        let current = case.offer(&retry, limit);
        assert_eq!(case.requests().1, quota + 1);
        assert_ne!(current["read_at"], old["read_at"]);
        assert_ne!(current["read_at"], offer["read_at"]);
        assert_eq!(current["may_charge_extra"], true, "{retry}");
        offer = current;
    }
    let yes = case.yes(limit, &offer);
    let (payer, quota) = case.requests();
    let resumed = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    case.assert_started(&resumed);
    assert_eq!(case.requests(), (payer + 1, quota));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_codex_new_person_can_confirm_the_charge_warning_without_settings() {
    resume_without_settings(CONSENT_OTHER).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_codex_returning_person_can_confirm_after_a_second_refusal_without_settings() {
    resume_without_settings(CONSENT_ORIGINAL).await;
}

async fn resume_after_codex_payer_change(identity: &str) {
    let limit = ConsentLimit::Full;
    let (mut case, old, offered_again) = next_codex_offer_after_change(identity).await;
    // Settings, Accounts, Check sign-in. For the returning person this retires the
    // reading the plain press obtained under the other saved sign-in.
    case.check_sign_in(identity).await;
    if identity == CONSENT_ORIGINAL {
        assert!(
            full_yes_account(&case.core, &case.account)
                .account
                .limits
                .is_none()
        );
        let read_at = offered_again["read_at"].as_str().unwrap();
        let read_at = crate::wire::accounts::parse_limit_timestamp(read_at).unwrap();
        wait("the repaired reading will have a later timestamp", || {
            (now() > read_at).then_some(())
        })
        .await;
    }
    case.read_quota().await;
    let account = full_yes_account(&case.core, &case.account).account;
    assert!(account.extra_charges.unwrap().ask_codex_top_up);
    // The fixture reports zero credits and top-up is off for the checked payer.
    case.answer_top_up_off().await;
    case.assert_no_start();

    let retry = case.plain_press().await;
    let repaired = case.offer(&retry, limit);
    assert_ne!(repaired["read_at"], old["read_at"]);
    if identity == CONSENT_ORIGINAL {
        assert_ne!(repaired["read_at"], offered_again["read_at"]);
    }
    assert!(repaired.get("may_charge_extra").is_none(), "{retry}");
    let yes = case.yes(limit, &repaired);
    let (payer, quota) = case.requests();
    let resumed = case.owner.mutation(case.op, yes, Uuid::now_v7()).await;
    case.assert_started(&resumed);
    assert_eq!(case.requests(), (payer + 1, quota));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_codex_same_person_back_checks_sign_in_before_a_new_yes() {
    resume_after_codex_payer_change(CONSENT_ORIGINAL).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_codex_new_person_stays_answers_top_up_before_a_new_yes() {
    resume_after_codex_payer_change(CONSENT_OTHER).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_claude_full_yes_refuses_a_live_key() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let vendor = with_readings(&mut core);
    vendor.updated.store(true, Ordering::SeqCst);
    let mut owner = consent_owner(&core).await;
    let project = core.project("consent");
    let account = Account::register(
        &core,
        &mut owner,
        "source",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let checked = owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await;
    assert_eq!(ok(&checked)["account"]["sign_in"]["method"], "claude.ai");
    assert!(ok(&checked)["account"]["sign_in"]["identity"].is_null());
    let read = now();
    account.reading_at(&core, 100, in_an_hour(), read);
    let mut args = json!({
        "project_id":project,"role":{"key":"worker","title":"Worker"},
        "client":"claude_code","account_id":account.id,
        "cwd":{"kind":"project"},"control":{"set":"worker"},
    });
    let asked = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let offer = &asked["error"]["details"]["confirm_full_limit"];
    assert_eq!(offer["read_at"], timestamp(read), "{asked}");
    assert_no_launch(&core);
    *vendor.method.lock().unwrap() = Some("api_key");
    args["expect_account_id"] = json!(account.id);
    args["confirm_full_limit"] = json!({"read_at":offer["read_at"]});
    let statuses = vendor.status_after.lock().unwrap().len();
    let quota = vendor.asked_of(&account);
    let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        refused["ok"], false,
        "the subscription yes must not start on a key: {refused}"
    );
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "billing_unverified", "{refused}");
    assert!(details.get("confirm_full_limit").is_none(), "{refused}");
    assert!(details.get("confirm_unknown_limit").is_none(), "{refused}");
    let generations: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(generations, 0);
    assert_eq!(vendor.status_after.lock().unwrap().len() - statuses, 1);
    assert_eq!(vendor.asked_of(&account), quota);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_claude_full_yes_starts_once_with_an_unchanged_configured_token() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    core.service().pty.test_park_periodic_gate_checks();
    let vendor = with_readings(&mut core);
    vendor.updated.store(true, Ordering::SeqCst);
    *vendor.method.lock().unwrap() = Some("oauth_token");
    vendor.says(20, in_an_hour());
    let mut owner = consent_owner(&core).await;
    let project = core.project("consent");
    let account = Account::register(
        &core,
        &mut owner,
        "source",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let settings = json!({"env":{"CLAUDE_CODE_OAUTH_TOKEN":"fixture"}});
    fs::write(account.home.join("settings.json"), settings.to_string()).unwrap();
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await);
    let service = core.service();
    assert!(service.signed_in_by_token(&full_yes_account(&core, &account)));
    let read = now();
    account.reading_at(&core, 100, in_an_hour(), read);
    let mut args = json!({
        "project_id":project,"role":{"key":"worker","title":"Worker"},
        "client":"claude_code","account_id":account.id,
        "cwd":{"kind":"project"},"control":{"set":"worker"},
    });
    let offered = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let offer = &offered["error"]["details"]["confirm_full_limit"];
    assert_eq!(offer["read_at"], timestamp(read), "{offered}");
    assert_no_launch(&core);

    args["expect_account_id"] = json!(account.id);
    args["confirm_full_limit"] = json!({
        "read_at":offer["read_at"],"confirm_extra_charge":offer["may_charge_extra"] == true,
    });
    let statuses = vendor.status_after.lock().unwrap().len();
    let quota = vendor.asked_of(&account);
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(ok(&started)["terminal"]["generation"], 1);
    assert_account(ok(&started), &account);
    assert_home(&last_launch(&core), &account);
    assert_no_launch(&core);
    assert_eq!(vendor.status_after.lock().unwrap().len() - statuses, 1);
    assert_eq!(vendor.asked_of(&account), quota);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_mailbox_full_yes_with_fresh_room_still_refuses_possible_or_unknown_charges() {
    use crate::{
        store::{Change, tasks::NewMail},
        wire::tasks::{TaskActor, TaskMailKind, TaskMailbox},
    };

    // The third scenario learns of the switch from the usage reply itself. Windows does not
    // have that usage probe, and still exercises both refusals when the state is already saved.
    let saved = [Some("possible"), Some("unknown")];
    let live = (ade_platform::host_os() != ade_platform::HostOs::Windows).then_some(None);
    for overage in saved.into_iter().chain(live) {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let service = core.service();
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
        drop(core.owner().await);
        let features = [
            FEATURES,
            &["unread_wait", "read_waiting_mail", "confirm_full_limit"],
        ]
        .concat();
        let (mut owner, _) = core.hello(core.owner_pid, None, &features).await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (pm, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
            .await;
        let terminal = &pm["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        hook(&mut peer, terminal, "UserPromptSubmit", json!({
            "hook_event_name":"UserPromptSubmit","session_id":launch.session,"prompt":"Take ALPHA-1",
        })).await;
        hook(
            &mut peer,
            terminal,
            "Stop",
            json!({
                "hook_event_name":"Stop","session_id":launch.session,"background_tasks":[],
            }),
        )
        .await;
        wait("the inbox role's turn ended", || {
            (!adapter(&core, terminal)?["last_stop"].is_null()).then_some(())
        })
        .await;
        idle(&core, &mut peer, terminal, &launch).await;

        let role = pm["role"]["id"].as_str().unwrap();
        let id = terminal["id"].as_str().unwrap();
        store(&core)
            .lock()
            .unwrap()
            .apply(&[Change::PutMail(&NewMail {
                id: Uuid::now_v7().to_string(),
                project_id: pair.project.clone(),
                task_id: None,
                from: TaskActor::Owner,
                owner_source: None,
                to: TaskMailbox::Role {
                    role_id: role.into(),
                },
                kind: TaskMailKind::Note,
                text: "Read the build result.".into(),
                reply_to: None,
                sent_at: now(),
            })])
            .unwrap();
        service.pty.test_look_for_wait(&service, id, now() + 61_000);
        let account = &pair.first;
        let read = now();
        let reset = in_an_hour();
        account.reading_at(&core, 100, reset, read);
        let mut args = json!({
            "role_id":role,"expect_generation":1,"session":"resume",
            "read_mail":launch.session,"expect_account_id":account.id,
        });
        let offered = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        let offer = &offered["error"]["details"]["confirm_full_limit"];
        assert_eq!(offer["read_at"], timestamp(read), "{offered}");
        assert_ne!(offer["may_charge_extra"], true, "{offered}");
        assert!(terminal_generation(&core, terminal, 1).is_some());
        assert_no_launch(&core);

        wait("a room reading newer than the offer", || {
            (now() > read).then_some(())
        })
        .await;
        account.reading(&core, 20, reset);
        let vendor = with_readings(&mut core);
        vendor.updated.store(true, Ordering::SeqCst);
        if let Some(overage) = overage {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":account.id,"overage":overage}),
                )
                .await);
            *vendor.unanswered.lock().unwrap() = Some(account.home.clone());
        } else {
            assert_eq!(
                service.start_verdict(&full_yes_account(&core, account)),
                crate::wire::accounts::LimitVerdict::Room
            );
            assert!(service.extra_charges_need_reading(&full_yes_account(&core, account)));
            vendor
                .extra_usage
                .lock()
                .unwrap()
                .insert(account.home.clone(), true);
            *vendor.charge_windows.lock().unwrap() = Some((20, reset));
        }
        args["confirm_full_limit"] =
            json!({"read_at":offer["read_at"],"confirm_extra_charge":false});
        let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        let error = &refused["error"];
        assert_eq!(error["code"], "metered_target", "{overage:?}: {refused}");
        assert_eq!(error["admitted"], false, "{refused}");
        assert_eq!(
            error["details"]["missing"],
            json!(["enforced_cap", "confirm_spend"])
        );
        assert!(terminal_generation(&core, terminal, 1).is_some());
        assert_eq!(
            adapter(&core, terminal).unwrap()["binding"]["session"]["id"],
            launch.session
        );
        assert_no_launch(&core);
        assert_eq!(vendor.status_after.lock().unwrap().len(), 1);
        if overage.is_none() {
            assert_eq!(
                vendor.asked_of(account),
                1,
                "the mailbox must renew the charge reading"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_saved_codex_unknown_yes_refuses_a_change_already_saved() {
    already_saved_codex_yes(ConsentRoad::SavedChoice, ConsentLimit::Unknown).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_phone_full_yes_fences_the_owners_old_generation() {
    let limit = ConsentLimit::Full;
    let mut case = ConsentCase::codex(ConsentRoad::Plan, limit).await;
    case.owner.listen_on_lan().await;
    let code = ok(&case.owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let connect = |auth: Value| {
        let service = case.core.service();
        async move {
            let (stream, server) = tokio::io::duplex(65_536);
            let mut client = Client::new(stream);
            tokio::spawn(ipc::connection(
                service,
                Local::new(server),
                Authentication::Lan,
                BOUND,
            ));
            client
                .send(&json!({
                    "t":"hello","protocol":{"versions":[1]},
                    "client":{"name":"consent-phone-fixture","version":"1"},
                    "features":["agents","control","accounts","confirm_full_limit"],
                    "auth":auth,
                }))
                .await;
            let welcome = client.read().await;
            assert_eq!(welcome["t"], "welcome");
            (client, welcome)
        }
    };
    let (mut pairing, welcome) = connect(json!({"scheme":"phone-pairing"})).await;
    assert_eq!(welcome["principal"]["kind"], "pairing");
    let paired = pairing
        .req("device.pair", json!({"name":"Fixture phone","code":code}))
        .await;
    let (mut phone, welcome) = connect(json!({
        "scheme":"phone-session","proof":ok(&paired)["token"],
    }))
    .await;
    assert_eq!(welcome["principal"]["kind"], "phone");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("confirm_full_limit"))
    );

    assert!(
        welcome["grants"].as_array().unwrap().iter().any(|grant| {
            grant["ops"]
                .as_array()
                .unwrap()
                .contains(&json!("agent.relaunch"))
        }),
        "{welcome}"
    );

    let asked = case.plain_press().await;
    let owner_offer = case.offer(&asked, limit);
    let asked = phone
        .mutation(case.op, case.args.clone(), Uuid::now_v7())
        .await;
    let phone_offer = case.offer(&asked, limit);
    assert_eq!(owner_offer["read_at"], phone_offer["read_at"]);
    let phone_yes = case.yes(limit, &phone_offer);
    let started = phone.mutation(case.op, phone_yes, Uuid::now_v7()).await;
    case.assert_started(&started);

    let owner_yes = case.yes(limit, &owner_offer);
    let before = case.requests();
    let refused = case
        .owner
        .mutation(case.op, owner_yes, Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "generation_mismatch", "{refused}");
    assert_eq!(refused["error"]["details"]["current"], 2, "{refused}");
    assert_eq!(case.requests(), before);
    case.assert_generation_count(2);
    assert_no_launch(&case.core);
}

async fn checked_codex_full_yes(changes: &[FullLimitChange]) {
    let mut failures = Vec::new();
    for &change in changes {
        let mut failure = None;
        threshold_continue_case(
            AccountClient::Codex,
            ContinuePlan::Listed,
            ContinueAnswer::CodexFullLimit(FullLimitSignIn::Checked(change)),
            true,
            &mut failure,
        )
        .await;
        failures.extend(failure);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_checked_plan_change_retires_the_full_yes() {
    checked_codex_full_yes(&[FullLimitChange::Status(Some("pro"))]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_sign_in_check_after_scope_break_retires_the_full_yes() {
    checked_codex_full_yes(&[FullLimitChange::StatusAfterBreak]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_owner_answer_after_break_retires_the_full_yes() {
    checked_codex_full_yes(&[
        FullLimitChange::OwnerAnswerAfterBreak("overage", "possible"),
        FullLimitChange::OwnerAnswerAfterBreak("codex_top_up", "on"),
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_missing_and_unknown_checked_plans_retire_the_full_yes() {
    checked_codex_full_yes(&[
        FullLimitChange::Status(None),
        FullLimitChange::Status(Some("unknown")),
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_unchanged_status_check_keeps_the_full_yes() {
    checked_codex_full_yes(&[FullLimitChange::Status(Some("plus"))]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_full_yes_refuses_failed_clear_and_break_before_admission() {
    checked_codex_full_yes(&[
        FullLimitChange::FailedBreak,
        FullLimitChange::BreakBeforeAdmission,
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_full_yes_resumes_when_newer_quota_has_room() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexFullLimit(FullLimitSignIn::RefreshedReading(40)),
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_codex_full_yes_reoffers_newer_full_reading() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::CodexFullLimit(FullLimitSignIn::RefreshedReading(100)),
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_known_none_resumes_in_one_press_without_saving_a_choice() {
    threshold_continue_charges(
        AccountClient::Codex,
        ContinuePlan::Listed,
        ContinueAnswer::KnownNone,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_claude_token_in_settings_asks_by_its_cost() {
    if has_a_probe() {
        println!("ADE-1170 running threshold_continue_claude_token_in_settings_asks_by_its_cost");
        threshold_continue_charges(
            AccountClient::ClaudeCode,
            ContinuePlan::Listed,
            ContinueAnswer::Token,
            true,
        )
        .await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_claude_silent_payer_refuses_without_an_offer() {
    println!("ADE-1170 running threshold_continue_claude_silent_payer_refuses_without_an_offer");
    threshold_continue_charges(
        AccountClient::ClaudeCode,
        ContinuePlan::Listed,
        ContinueAnswer::SilentPayer,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threshold_continue_expected_account_requires_a_person_and_matches_the_stopped_account() {
    let (core, mut owner, pair, role, reset) = stopped_for_named_continue().await;
    pair.second.reading(&core, 20, reset);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "pm", "pm")
        .await;
    let (mut agent, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["kind"], "role");
    let mut args = json!({
        "role_id":role.id, "expect_generation":1, "session":"resume",
        "expect_account_id":pair.first.id,
    });
    let refused = agent
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 1).is_none());

    args["expect_account_id"] = json!(pair.second.id);
    let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &role.terminal, 1).is_none());
    assert_eq!(gate_stop(&core, &role)["gate"], "project_threshold");
}

async fn named_move_after_gate(exhausted: bool) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_park_periodic_gate_checks();
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    let reset = in_an_hour();
    vendor.says(20, reset);
    pack_git(&core, true);
    set_project_threshold(&core, &pair.project, if exhausted { 100 } else { 99 });
    let mut role = worker(&core, &mut owner, &pair, "named-move-after-gate").await;
    if exhausted {
        stops(&core, &mut role, "vendor-prompt", |_| {}).await;
        shows_full(&mut role, "vendor-prompt", reset).await;
        is_proved(&core, &role).await;
    }
    pair.first
        .reading(&core, if exhausted { 100 } else { 99 }, reset);
    report_idle(&mut role.peer, &role.terminal, &role.launch).await;
    let service = core.service();
    let scope = GateScope::Terminal(role.terminal["id"].as_str().unwrap().into());
    let stop = wait("generation one ended at the gate", || {
        service.pty.test_enforce_gate_scope(&service, scope.clone());
        let state = adapter(&core, &role.terminal)?;
        (state["binding"]["state"] == "ended"
            && terminal_generation(&core, &role.terminal, 1).is_none())
        .then(|| state["binding"]["gate_stop"].clone())
    })
    .await;
    let gate = if exhausted {
        "vendor_limit"
    } else {
        "project_threshold"
    };
    assert_eq!(stop["gate"], gate, "{stop}");
    use std::io::Write as _;
    writeln!(
        std::io::stderr(),
        "ADE1170 gate generation=1 saved_pool=true kind={gate}"
    )
    .unwrap();
    assert!(move_states(&core, &role.terminal).is_empty());
    assert_no_launch(&core);

    let args = json!({
        "role_id": role.id, "expect_generation": 1, "session": "resume",
        "account_id": pair.second.id,
    });
    let press =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    let _peer = arrives(&core, &role, &next).await;
    let reply = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
    let result = ok(&reply);
    assert_eq!(
        result["role"]["session"]["id"], role.launch.session,
        "{reply}"
    );
    let moved = &result["move"];
    assert_eq!(moved["trigger"], "relaunch", "{reply}");
    assert_eq!(moved["state"], "done", "{reply}");
    assert_eq!(moved["outcome"], "moved", "{reply}");
    assert_eq!(moved["from_account_id"], pair.first.id, "{reply}");
    assert_eq!(moved["to_account_id"], pair.second.id, "{reply}");
    let departures: i64 = core
        .db()
        .query_row(
            "SELECT count(*) FROM account_departures WHERE role_key = ?1",
            [role.id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    if exhausted {
        assert_eq!(
            moved["evidence"]["signal"], "claude_stop_failure_rate_limit",
            "{reply}"
        );
        assert_eq!(departures, 1);
        assert_eq!(departure_reset(&core, &pair.first), reset);
    } else {
        assert!(moved["evidence"].is_null(), "{reply}");
        assert_eq!(departures, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_move_after_a_saved_pool_vendor_stop_keeps_the_prompt_proof() {
    if has_a_probe() {
        named_move_after_gate(true).await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_move_after_a_project_threshold_stop_records_no_vendor_proof() {
    if has_a_probe() {
        named_move_after_gate(false).await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_a_threshold_stopped_dialogue_asks_before_resuming_its_own_account() {
    use crate::{
        ipc::control::tests::account_plan::team_dialogue::dialogue_package,
        wire::agents::AdapterNote,
    };

    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let vendor = with_readings(&mut core);
    vendor.updated.store(true, Ordering::SeqCst);
    let mut owner = policy_owner(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let policy_before = policy(&mut owner, Some(&pair.project)).await;
    ok(&save_policy(
        &mut owner,
        Some(&pair.project),
        &policy_before["revision"],
        json!({"used_percent":99, "action":"wait_for_reset"}),
    )
    .await);
    let reset = in_an_hour();
    vendor.says(20, reset);
    pair.first.reading(&core, 20, reset);
    let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
    let (started, original) = if windows {
        core.launch(&mut owner, &pair.project, &pair.first.id, "mode", "worker")
            .await
    } else {
        let (program, version) = dialogue_package(&core)
            .await
            .expect("the managed Claude package fixture");
        let (send, launches) = mpsc::channel();
        core.machine.register_program(
            program,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                    return;
                }
                let session = args
                    .windows(2)
                    .find(|pair| pair[0] == "--session-id")
                    .expect("managed start names its new session")[1]
                    .clone();
                let init = protocol_line(&ctx, &mut Vec::new()).expect("managed initialization");
                let ready = json!({"type":"control_response","response":{"subtype":"success",
                    "request_id":init["request_id"],"response":{"session_state":"idle"}}});
                ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
                while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                    ctx.next_event(true, BOUND)
                {}
            }),
        );
        let started = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":pair.project, "client":"claude_code", "managed":true,
                    "account_id":pair.first.id, "role":{"key":"mode","title":"Mode"},
                    "cwd":{"kind":"project"}, "control":{"set":"worker"},
                }),
                Uuid::now_v7(),
            )
            .await;
        let started = ok(&started).clone();
        let launch = launches
            .recv_timeout(BOUND)
            .expect("managed Claude started");
        assert!(launch.args.iter().any(|arg| arg == "--print"));
        (started, launch)
    };
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let role = started["role"]["id"].as_str().unwrap();
    assert_account(&started, &pair.first);
    let mut peer = verified_claude(&core, terminal, &original, false).await;
    idle(&core, &mut peer, terminal, &original).await;
    pair.first.reading(&core, 99, reset);
    check_gates(&core, &pair.project);
    let stopped = wait("the generation to stop at the project threshold", || {
        let state = adapter(&core, terminal)?;
        let binding = &state["binding"];
        (binding["gate_stop"]["gate"] == "project_threshold"
            && binding["state"] == "ended"
            && terminal_generation(&core, terminal, 1).is_none())
        .then(|| binding["gate_stop"].clone())
    })
    .await;
    assert_eq!(stopped["percent"], 99, "{stopped}");
    assert_eq!(stopped["resets_at"], timestamp(reset), "{stopped}");

    let handle = store(&core);
    if windows {
        // Windows can continue a saved Dialogue in Terminal but has no managed Claude package.
        // Model that saved mode on the verified, stopped generation from the real gate above.
        let mut db = handle.lock().unwrap();
        let mut generation = db.claude_generation(id, 1).unwrap().unwrap();
        generation.binding.notes.push(AdapterNote::ManagedDialogue);
        db.save_claude(id, &generation).unwrap();
    }
    assert!(
        adapter(&core, terminal).unwrap()["binding"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("managed_dialogue"))
    );
    // Clear the explicit setup choice and make a different account the default and first in plan.
    core.db()
        .execute(
            "DELETE FROM role_accounts WHERE role_id = ?1 AND chosen_by = 'person'",
            [role],
        )
        .unwrap();
    ok(&owner
        .req("account.set_default", json!({"account_id":pair.second.id}))
        .await);
    let accounts = [(&pair.second, None), (&pair.first, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let saved_choice = || {
        handle
            .lock()
            .unwrap()
            .role_account(role, AccountClient::ClaudeCode)
            .unwrap()
    };
    assert_eq!(saved_choice(), None);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":pair.first.id, "overage":"possible"}),
        )
        .await);
    vendor.says(99, reset);
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(pair.first.home.clone(), true);
    *vendor.charge_windows.lock().unwrap() = Some((99, reset));

    let request = json!({
        "role_id":role, "expect_generation":1, "session":"resume",
        "managed":false, "expect_account_id":pair.first.id,
    });
    let generation = || {
        core.db()
            .query_row(
                "SELECT MAX(n) FROM generations WHERE terminal_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let statuses = || vendor.status_after.lock().unwrap().len();
    let reads = vendor.asked_of(&pair.first);
    let mut first_offer = None;
    for _ in 0..2 {
        let before = statuses();
        let pressed = owner
            .mutation("agent.relaunch", request.clone(), Uuid::now_v7())
            .await;
        assert_eq!(pressed["error"]["code"], "account_unusable", "{pressed}");
        assert_eq!(pressed["error"]["admitted"], false, "{pressed}");
        let details = &pressed["error"]["details"];
        assert_eq!(details["account_id"], pair.first.id, "{pressed}");
        assert_eq!(details["reason"], "vendor_limit_unknown", "{pressed}");
        assert!(details.get("confirm_full_limit").is_none(), "{pressed}");
        let offer = &details["confirm_unknown_limit"];
        assert_eq!(offer["may_charge_extra"], true, "{pressed}");
        assert_eq!(offer["used_percent"], 99, "{pressed}");
        let offer = offer["offer_id"].as_str().expect("a charge offer");
        assert_no_launch(&core);
        assert_eq!(generation(), 1);
        assert_eq!(saved_choice(), None);
        assert!(statuses() > before, "the press must check the source payer");
        if let Some(cancelled) = first_offer.replace(offer.to_owned()) {
            assert_ne!(offer, cancelled, "a new press issues a new offer");
        }
        // Cancelling the first page question sends no confirmation.
    }
    if !windows {
        assert!(
            vendor.asked_of(&pair.first) > reads,
            "the press must read the source quota"
        );
    }

    let mut confirmed = request;
    confirmed["confirm_unknown_limit"] = json!({
        "offer_id":first_offer.unwrap(), "confirm_extra_charge":true,
    });
    let before = statuses();
    let answer = owner
        .mutation("agent.relaunch", confirmed, Uuid::now_v7())
        .await;
    let resumed = ok(&answer);
    assert!(statuses() > before, "yes must recheck the source payer");
    assert_eq!(resumed["terminal"]["id"], terminal["id"]);
    assert_eq!(resumed["terminal"]["generation"], 2);
    assert_account(resumed, &pair.first);
    assert!(
        !resumed["terminal"]["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("managed_dialogue"))
    );
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &original);
    assert!(!next.args.iter().any(|arg| arg == "--print"));
    let _peer = verified_claude(&core, &resumed["terminal"], &next, true).await;
    assert_eq!(generation(), 2);
    assert_eq!(saved_choice(), None);
    assert_no_launch(&core);
    println!("ADE-1170 stopped alternate mode, saved mode fixture on Windows: {windows}");
}
