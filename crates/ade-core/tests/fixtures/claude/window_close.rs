use super::*;

const RESET: &str = "2099-01-12T08:00:00.000Z";

fn start(fixture: &mut Fixture, key: &str, title: &str) -> Value {
    let mut args = fixture.start_args();
    args["role"] = json!({"key":key,"title":title});
    args["prompt"] = json!("Original prompt");
    let role = ok(fixture.write("agent.start", args));
    fixture.verify(&role, "startup");
    set_binding(fixture, &role, "state", json!("waiting_input"));
    role
}

fn prepare(fixture: &mut Fixture, id: Uuid) -> Value {
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"req","id":10,"op":"core.prepare_window_close","op_id":id,"args":{}}),
    );
    let reply = fixture
        .core
        .read_with_timeout(&mut *fixture.connection, Duration::from_secs(25));
    assert_eq!(reply["id"], 10, "{reply}");
    ok(reply)
}

fn status(fixture: &mut Fixture) -> Value {
    ok(fixture.read("core.status", json!({})))
}

fn restart(fixture: &mut Fixture) {
    fixture
        .machine
        .set_boot(BootId::parse("window-close-reboot"));
    let platform = fixture.machine.another_instance();
    (fixture.core, fixture.connection) = connect(platform, &fixture.machine, &fixture.bin);
}

fn terminal_id(role: &Value) -> &str {
    role["terminal"]["id"].as_str().unwrap()
}

fn launch(fixture: &Fixture, role: &Value, generation: i64) -> Value {
    let json: String = fixture
        .db()
        .query_row(
            "SELECT launch FROM generations WHERE terminal_id=?1 AND n=?2",
            params![terminal_id(role), generation],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

fn set_binding(fixture: &Fixture, role: &Value, field: &str, value: Value) {
    assert_eq!(
        fixture
            .db()
            .execute(
                "UPDATE generations SET launch=json_set(launch, ?2, json(?3))
             WHERE terminal_id=?1 AND n=1",
                params![
                    terminal_id(role),
                    format!("$.adapter.binding.{field}"),
                    value.to_string()
                ],
            )
            .unwrap(),
        1,
    );
}

#[test]
fn deliberate_stop_reopens_same_tabs_without_sending_the_prompt_again() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    assert_eq!(status(&mut fixture)["close_behavior"], "keep");
    assert_eq!(
        ok(fixture.read("core.set_close_behavior", json!({"behavior":"stop"})))["behavior"],
        "stop"
    );
    fixture.account();
    fixture
        .db()
        .execute("UPDATE projects SET agent_mode='team'", [])
        .unwrap();
    let continued = start(&mut fixture, "continue", "Continued");
    let interrupted = start(&mut fixture, "interrupted", "Interrupted");
    let limited = start(&mut fixture, "limited", "Limited");
    let fresh = start(&mut fixture, "fresh", "Fresh");
    let removed = start(&mut fixture, "removed", "Removed");
    // Model adapter evidence at the instant the window is closed. The fake
    // process for the interrupted role deliberately never confirms the Escape.
    set_binding(&fixture, &interrupted, "state", json!("running"));
    set_binding(&fixture, &interrupted, "idle_confirmed_at", Value::Null);
    set_binding(&fixture, &fresh, "notes", json!(["unsupported_version"]));
    set_binding(
        &fixture,
        &limited,
        "limit",
        json!({
            "kind":"usage_limit","source":"forwarder","resets_at":RESET
        }),
    );

    let op_id = Uuid::now_v7();
    let result = prepare(&mut fixture, op_id);
    assert_eq!(result["stopped"].as_array().unwrap().len(), 4, "{result}");
    assert_eq!(result["failures"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["failures"][0]["title"], "Interrupted");
    assert_eq!(prepare(&mut fixture, op_id), result);
    assert_eq!(
        launch(&fixture, &continued, 1)["args"]
            .as_array()
            .unwrap()
            .last(),
        Some(&json!("<prompt>"))
    );
    fixture.core.stop(&mut *fixture.connection);
    let db = fixture.db();
    let reason: String = db
        .query_row(
            "SELECT end_reason FROM generations WHERE terminal_id=?1 AND n=1",
            [terminal_id(&interrupted)],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reason, "core_stop");
    let persisted: String = db
        .query_row(
            "SELECT restore_list FROM window_close WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let list: Value = serde_json::from_str(&persisted).unwrap();
    assert_eq!(list["committed"], true);
    assert_eq!(list["roles"].as_array().unwrap().len(), 5);
    db.execute(
        "UPDATE roles SET removed_at=1 WHERE id=?1",
        [removed["role"]["id"].as_str().unwrap()],
    )
    .unwrap();
    drop(db);

    restart(&mut fixture);
    let after = status(&mut fixture);
    assert_eq!(after["close_behavior"], "stop");
    let summary = after["restore_summary"].as_array().unwrap();
    assert_eq!(summary.len(), 5, "{summary:?}");
    let tabs = fixture.listed();
    for (role, state) in [
        (&continued, "continued"),
        (&interrupted, "interrupted"),
        (&limited, "waiting_limit"),
        (&fresh, "started_new"),
        (&removed, "removed"),
    ] {
        let id = terminal_id(role);
        let line = summary
            .iter()
            .find(|entry| entry["terminal_id"] == id)
            .unwrap();
        assert_eq!(line["state"], state, "{line}");
        assert_eq!(line["role_id"], role["role"]["id"]);
        if state == "removed" {
            continue;
        }
        let tab = tabs.iter().find(|tab| tab["id"] == id).unwrap();
        assert_eq!(tab["position"], role["terminal"]["position"]);
        let original_id = &role["terminal"]["agent"]["session"]["id"];
        if state == "waiting_limit" {
            assert_eq!(line["resets_at"], RESET);
            assert_eq!(tab["generation"], 1);
            assert_ne!(tab["state"], "running");
            assert_eq!(tab["agent"]["session"]["id"], *original_id);
            continue;
        }
        assert_eq!(tab["generation"], 2, "{tab}");
        let recorded = launch(&fixture, role, 2);
        let args = recorded["args"].as_array().unwrap();
        assert!(!args.contains(&json!("<prompt>")), "{args:?}");
        assert_eq!(
            recorded["account_id"],
            launch(&fixture, role, 1)["account_id"]
        );
        if state == "started_new" {
            assert_eq!(line["client"], "claude_code");
            assert_ne!(tab["agent"]["session"]["id"], *original_id);
        } else {
            assert!(
                args.windows(2)
                    .any(|pair| pair[0] == "--resume" && pair[1] == *original_id)
            );
            assert_eq!(tab["agent"]["session"]["id"], *original_id);
        }
    }
    let refusal = failed(
        fixture.relaunch(&limited, "resume", json!({})),
        "account_unusable",
        false,
    );
    assert_eq!(refusal["resets_at"], RESET);
    let cleared: bool = fixture
        .db()
        .query_row(
            "SELECT restore_list IS NULL FROM window_close WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(cleared);
    ok(fixture.read("core.dismiss_restore_summary", json!({})));
    assert!(status(&mut fixture).get("restore_summary").is_none());
}

#[test]
fn leaving_the_window_open_restores_the_roles_that_already_stopped() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let result = prepare(&mut fixture, Uuid::now_v7());
    assert_eq!(result["stopped"][0]["title"], "Fixture role");
    assert_eq!(result["failures"], json!([]));
    ok(fixture.read("core.cancel_window_close", json!({})));
    let tabs = fixture.listed();
    assert_eq!(tabs[0]["id"], first["terminal"]["id"]);
    assert_eq!(tabs[0]["generation"], 2);
    assert_eq!(
        tabs[0]["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    assert_eq!(
        status(&mut fixture)["restore_summary"][0]["state"],
        "continued"
    );
}
