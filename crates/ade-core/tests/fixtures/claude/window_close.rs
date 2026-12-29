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
    send_prepare(fixture, id);
    let reply = fixture
        .core
        .read_with_timeout(&mut *fixture.connection, Duration::from_secs(25));
    assert_eq!(reply["id"], 10, "{reply}");
    ok(reply)
}

fn send_prepare(fixture: &mut Fixture, id: Uuid) {
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"req","id":10,"op":"core.prepare_window_close","op_id":id,"args":{}}),
    );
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

fn hook(fixture: &mut Fixture, role: &Value, event: &str) {
    hook_with(fixture, role, event, json!({"error":"rate_limit"}));
}

fn hook_with(fixture: &mut Fixture, role: &Value, event: &str, mut payload: Value) {
    let terminal = &role["terminal"];
    payload["session_id"] = terminal["agent"]["session"]["id"].clone();
    payload["hook_event_name"] = json!(event);
    fixture.core.write(&mut *fixture.connection, &json!({
        "t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_hook",
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
        },
    }));
    // The carrier applies each hook before servicing the following request.
    fixture.listed();
}

#[test]
fn deliberate_stop_reopens_same_tabs_without_sending_the_prompt_again() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    assert_eq!(status(&mut fixture)["close_behavior"], "keep");
    assert_eq!(
        ok(fixture.read("core.set_close_behavior", json!({"behavior":"stop"})))["behavior"],
        "stop"
    );
    let account = fixture.account();
    fixture
        .db()
        .execute("UPDATE projects SET agent_mode='team'", [])
        .unwrap();
    let continued = start(&mut fixture, "continue", "Continued");
    let interrupted = start(&mut fixture, "interrupted", "Interrupted");
    // A new answer with room would also release Limited on the shared account.
    let home = fixture.account_home.with_file_name("limited-home");
    fs::create_dir_all(home.join("projects/fixture")).unwrap();
    let separate = ok(fixture.write(
        "account.register",
        json!({
            "client":"claude_code","path":home,"kind":"subscription","label":"Limited",
        }),
    ))["account"]["id"]
        .clone();
    ok(fixture.read("account.set_default", json!({"account_id":separate})));
    let previous = std::mem::replace(&mut fixture.account_home, home);
    let limited = start(&mut fixture, "limited", "Limited");
    assert_eq!(limited["terminal"]["accounts"][0]["account_id"], separate);
    fixture.account_home = previous;
    ok(fixture.read("account.set_default", json!({"account_id":account})));
    let fresh = start(&mut fixture, "fresh", "Fresh");
    let removed = start(&mut fixture, "removed", "Removed");
    // This agent worked normally after an earlier rate limit. The adapter
    // retains the old limit data, but it is no longer at the limit.
    hook(&mut fixture, &continued, "StopFailure");
    let mut typist = super::move_by_hand::Typist::attach(&fixture, &continued["terminal"]["id"]);
    ok(typist.type_text(&fixture, 1, "A second turn\r"));
    drop(typist);
    hook(&mut fixture, &continued, "UserPromptSubmit");
    hook(&mut fixture, &continued, "Stop");
    let before = fixture.listed();
    let continued_tab = before
        .iter()
        .find(|tab| tab["id"] == terminal_id(&continued))
        .unwrap();
    assert_eq!(continued_tab["agent"]["state"], "waiting_input");
    assert_eq!(continued_tab["agent"]["limit"]["kind"], "rate_limit");

    // The interrupted fixture sends no Stop hook after Escape; its output
    // goes quiet, as a Claude turn can do after an interactive interrupt.
    set_binding(&fixture, &interrupted, "state", json!("running"));
    set_binding(&fixture, &interrupted, "idle_confirmed_at", Value::Null);
    set_binding(&fixture, &fresh, "notes", json!(["unsupported_version"]));
    set_binding(&fixture, &limited, "state", json!("at_limit"));
    set_binding(
        &fixture,
        &limited,
        "idle_confirmed_at",
        json!("2026-12-12T00:00:00Z"),
    );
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
    assert_eq!(result["stopped"].as_array().unwrap().len(), 5, "{result}");
    assert_eq!(result["failures"], json!([]));
    let stopped = result["stopped"].as_array().unwrap();
    assert!(
        stopped
            .iter()
            .any(|role| role["title"] == "Continued" && role["interrupted"] == false)
    );
    assert!(
        stopped
            .iter()
            .any(|role| role["title"] == "Interrupted" && role["interrupted"] == true)
    );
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
    let persisted: String = db
        .query_row(
            "SELECT restore_list FROM window_close WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let list: Value = serde_json::from_str(&persisted).unwrap();
    assert_eq!(list["committed"], true);
    let roles = list["roles"].as_array().unwrap();
    assert_eq!(roles.len(), 5);
    assert!(
        roles
            .iter()
            .any(|entry| entry["terminal_id"] == terminal_id(&continued)
                && entry["escape_sent"] == false
                && entry["stopped"] == "at_rest")
    );
    assert!(
        roles
            .iter()
            .any(|entry| entry["terminal_id"] == terminal_id(&interrupted)
                && entry["escape_sent"] == true
                && entry["stopped"] == "interrupted")
    );
    db.execute(
        "UPDATE roles SET removed_at=1 WHERE id=?1",
        [removed["role"]["id"].as_str().unwrap()],
    )
    .unwrap();
    let now = chrono::Utc::now();
    let room = json!({
        "source":"claude_usage_control","read_at":now.to_rfc3339(),"asked_at":now.timestamp_millis(),
        "verdict":"room","windows":[{"name":"five_hour","used_percent":20,
        "resets_at":(now + chrono::TimeDelta::hours(4)).to_rfc3339(),"window_minutes":300,"reached":false}]
    });
    db.execute(
        "INSERT INTO account_readings(account_id,reading,read_at) VALUES (?1,?2,?3)
        ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
        params![
            account.as_str().unwrap(),
            room.to_string(),
            now.timestamp_millis()
        ],
    )
    .unwrap();
    drop(db);

    restart(&mut fixture);
    let until = Instant::now() + BOUND;
    let after = loop {
        let after = status(&mut fixture);
        if after["restore_summary"]
            .as_array()
            .is_some_and(|entries| entries.len() == 5)
            || Instant::now() >= until
        {
            break after;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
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
            assert_eq!(tab["restore_limit"]["resets_at"], RESET);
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
    ok(fixture.read("account.set_default", json!({"account_id":separate})));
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
    let mut reader = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "window_close"]);
    fixture.core.write(&mut *reader, &greeting);
    assert_eq!(fixture.core.read(&mut *reader)["t"], "welcome");
    let tabs = ok(fixture
        .core
        .request(&mut *reader, 1, "terminal.list", json!({})));
    let limited_tab = tabs["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal_id(&limited))
        .unwrap();
    assert_eq!(limited_tab["restore_limit"]["resets_at"], RESET);
}

#[test]
fn a_lost_prepare_reply_cancels_the_close_without_restarting_the_core() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    set_binding(&fixture, &first, "state", json!("running"));
    send_prepare(&mut fixture, Uuid::now_v7());
    let bound = Instant::now() + BOUND;
    let db = fixture.db();
    loop {
        let admitted: bool = db
            .query_row(
                "SELECT restore_list IS NOT NULL FROM window_close WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        if admitted {
            break;
        }
        assert!(Instant::now() < bound, "prepare was never admitted");
        std::thread::sleep(Duration::from_millis(10));
    }
    let replacement = fixture.core.connect();
    drop(std::mem::replace(&mut fixture.connection, replacement));
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "window_close"]);
    fixture.core.write(&mut *fixture.connection, &greeting);
    assert_eq!(fixture.core.read(&mut *fixture.connection)["t"], "welcome");
    let bound = Instant::now() + Duration::from_secs(20);
    loop {
        let reply = fixture.read("terminal.list", json!({}));
        if reply["ok"] == true {
            assert_eq!(reply["result"]["terminals"][0]["generation"], 2);
            break;
        }
        assert_eq!(reply["error"]["code"], "shutting_down", "{reply}");
        assert!(
            Instant::now() < bound,
            "the lost reply kept the close pending"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        status(&mut fixture)["restore_summary"][0]["state"],
        "interrupted"
    );
}

#[test]
fn claude_transcript_settles_escape_and_cancel_reports_a_still_running_turn() {
    use std::{io::Write, sync::Mutex};

    use ade_platform::fake::Event;

    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    fixture
        .db()
        .execute("UPDATE projects SET agent_mode='team'", [])
        .unwrap();
    let record_for = Arc::new(Mutex::new(None::<String>));
    let marker = record_for.clone();
    let home = fixture.account_home.clone();
    fixture.machine.register_program(
        fixture.bin.join("claude"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                return;
            }
            if args == ["auth", "status"] {
                let status = json!({"configDirectory":home,"authMethod":"claude.ai"});
                process.write_out(status.to_string().as_bytes()).unwrap();
                return;
            }
            if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
                return;
            }
            while process.write_out(b"Working\n").is_ok() {
                match process.next_event(true, Duration::from_millis(100)) {
                    Ok(Event::Input(bytes)) if bytes == [0x1b] => {
                        let id = args
                            .windows(2)
                            .find(|pair| pair[0] == "--session-id")
                            .map(|pair| &pair[1]);
                        if let Some(id) = id
                            && marker.lock().unwrap().as_ref() == Some(id)
                        {
                            let mut transcript = fs::OpenOptions::new()
                                .append(true)
                                .open(home.join("projects/fixture").join(format!("{id}.jsonl")))
                                .unwrap();
                            writeln!(
                                transcript,
                                "{}",
                                json!({
                                    "type":"user","message":{"content":[
                                        {"type":"text","text":"[Request interrupted by user]"}
                                    ]}
                                })
                            )
                            .unwrap();
                        }
                    }
                    Ok(Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
        }),
    );
    let settled = start(&mut fixture, "acknowledged", "Acknowledged");
    let noisy = start(&mut fixture, "still-running", "Still running");
    *record_for.lock().unwrap() = settled["terminal"]["agent"]["session"]["id"]
        .as_str()
        .map(str::to_owned);
    for role in [&settled, &noisy] {
        set_binding(&fixture, role, "state", json!("running"));
        set_binding(&fixture, role, "idle_confirmed_at", Value::Null);
    }

    let result = prepare(&mut fixture, Uuid::now_v7());
    assert_eq!(result["stopped"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["stopped"][0]["title"], "Acknowledged");
    assert_eq!(result["stopped"][0]["interrupted"], true);
    assert_eq!(result["failures"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["failures"][0]["title"], "Still running");
    assert_eq!(result["failures"][0]["reason"], "not_idle");
    assert_eq!(result["failures"][0]["interrupted"], true);
    ok(fixture.read("core.cancel_window_close", json!({})));
    let after = status(&mut fixture);
    let summary = after["restore_summary"].as_array().unwrap();
    assert_eq!(summary.len(), 2);
    assert!(summary.iter().all(|entry| entry["state"] == "interrupted"));
    let tabs = fixture.listed();
    assert_eq!(
        tabs.iter()
            .find(|tab| tab["id"] == terminal_id(&settled))
            .unwrap()["generation"],
        2
    );
    assert_eq!(
        tabs.iter()
            .find(|tab| tab["id"] == terminal_id(&noisy))
            .unwrap()["generation"],
        1
    );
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

/// Event: the app is opened again while both windows of the account take no start, and only one
/// of them says when it resets. The other one could last longer, so no time is promised.
#[test]
fn two_full_windows_give_a_time_only_when_both_have_one() {
    for week_reset in [None, Some(RESET)] {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        fixture.account();
        let first = fixture.start();
        fixture.verify(&first, "startup");
        prepare(&mut fixture, Uuid::now_v7());
        fixture.core.stop(&mut *fixture.connection);
        let account = first["terminal"]["accounts"][0]["account_id"]
            .as_str()
            .unwrap();
        let read_at = chrono::Utc::now();
        let soon = read_at + chrono::TimeDelta::hours(1);
        let reading = json!({
            "source": "claude_statusline", "read_at": read_at.to_rfc3339(), "verdict": "full",
            "windows": [
                {"name":"five_hour","used_percent":98,"resets_at":soon.to_rfc3339(),
                 "window_minutes":null,"reached":false},
                {"name":"seven_day","used_percent":99,"resets_at":week_reset,
                 "window_minutes":null,"reached":false},
            ]
        });
        fixture
            .db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
                params![account, reading.to_string(), read_at.timestamp_millis()],
            )
            .unwrap();
        restart(&mut fixture);
        let line = &status(&mut fixture)["restore_summary"][0];
        assert_eq!(line["state"], "waiting_limit", "{line}");
        assert_eq!(
            fixture.listed()[0]["restore_limit"],
            json!({"resets_at": week_reset})
        );
    }
}

#[test]
fn a_full_reading_without_a_reset_blocks_resume_only_while_fresh() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    prepare(&mut fixture, Uuid::now_v7());
    fixture.core.stop(&mut *fixture.connection);
    let account = first["terminal"]["accounts"][0]["account_id"]
        .as_str()
        .unwrap();
    let db = fixture.db();
    let read_at = chrono::Utc::now();
    let reading = json!({
        "source": "claude_statusline", "read_at": read_at.to_rfc3339(), "verdict": "full",
        "windows": [{
            "name":"five_hour","used_percent":100,"resets_at":null,"window_minutes":null,"reached":true
        }]
    });
    db.execute(
        "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
        params![account, reading.to_string(), read_at.timestamp_millis()],
    )
    .unwrap();
    restart(&mut fixture);
    assert_eq!(
        status(&mut fixture)["restore_summary"][0]["state"],
        "waiting_limit"
    );
    assert_eq!(
        fixture.listed()[0]["restore_limit"],
        json!({"resets_at": null})
    );
    let refusal = failed(
        fixture.relaunch(&first, "resume", json!({})),
        "account_unusable",
        false,
    );
    assert_eq!(refusal["reason"], "restore_limit");
    let old = read_at - chrono::TimeDelta::minutes(10);
    db.execute(
        "UPDATE account_readings SET reading=json_set(reading,'$.read_at',?2), read_at=?3 WHERE account_id=?1",
        params![account, old.to_rfc3339(), old.timestamp_millis()],
    ).unwrap();
    let offer = failed(
        fixture.relaunch(&first, "resume", json!({})),
        "account_unusable",
        false,
    );
    assert_eq!(offer["reason"], "vendor_limit_reached");
    let terms = &offer["confirm_full_limit"];
    assert_eq!(terms["may_charge_extra"], true);
    assert_eq!(terms["stale_undated"], true);
    let shown = chrono::DateTime::parse_from_rfc3339(terms["read_at"].as_str().unwrap())
        .unwrap()
        .to_utc();
    assert_eq!(shown, old);
    let read_at = shown.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    ok(fixture.relaunch(
        &first,
        "resume",
        json!({"expect_account_id":account,
               "confirm_full_limit":{"read_at":read_at,"confirm_extra_charge":true}}),
    ));
}

#[test]
fn a_window_close_leaves_a_begun_line_and_stops_the_role_once_it_is_sent() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let role = start(&mut fixture, "agent", "Agent");
    hook(&mut fixture, &role, "UserPromptSubmit");
    let mut person = super::move_by_hand::Typist::attach(&fixture, &role["terminal"]["id"]);
    // Begun while the agent answered, and still there after its turn.
    ok(person.type_text(&fixture, 1, "And the "));
    hook(&mut fixture, &role, "Stop");
    // A background command ends, its turn passes, and a quiet minute follows.
    let notice = "<task-notification>\n<status>completed</status>\n</task-notification>";
    let notice = json!({"prompt":notice});
    hook_with(&mut fixture, &role, "UserPromptSubmit", notice);
    hook(&mut fixture, &role, "Stop");
    // Claude's idle report counts five seconds after the last input.
    std::thread::sleep(Duration::from_millis(5_100));
    let idle = json!({"notification_type":"idle_prompt"});
    hook_with(&mut fixture, &role, "Notification", idle);
    let quiet = fixture.listed()[0].clone();
    assert!(!quiet["agent"]["idle_confirmed_at"].is_null(), "{quiet}");
    assert_eq!(quiet["unsent_line"], true);
    let result = prepare(&mut fixture, Uuid::now_v7());
    assert_eq!(result["stopped"], json!([]));
    assert_eq!(result["failures"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["failures"][0]["title"], "Agent");
    assert_eq!(result["failures"][0]["reason"], "draft_possible");
    assert_eq!(result["failures"][0]["interrupted"], false);
    ok(fixture.read("core.cancel_window_close", json!({})));
    let kept = fixture.listed()[0].clone();
    assert_eq!(kept["state"], "running");
    assert_eq!(kept["generation"], 1);

    ok(person.type_text(&fixture, 1, "tests\r"));
    hook(&mut fixture, &role, "UserPromptSubmit");
    hook(&mut fixture, &role, "Stop");
    let result = prepare(&mut fixture, Uuid::now_v7());
    assert_eq!(result["failures"], json!([]));
    assert_eq!(result["stopped"][0]["interrupted"], false);
}

#[test]
fn a_shared_account_stop_keeps_its_reset_for_both_tabs_after_close() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let account = fixture.account();
    fixture
        .db()
        .execute("UPDATE projects SET agent_mode='team'", [])
        .unwrap();
    let neighbour = start(&mut fixture, "neighbour", "Neighbour");
    let limited = start(&mut fixture, "limited", "Limited");
    for role in [&neighbour, &limited] {
        assert_eq!(role["terminal"]["accounts"][0]["account_id"], account);
    }
    hook_with(
        &mut fixture,
        &limited,
        "UserPromptSubmit",
        json!({"prompt":"Fix the build"}),
    );
    hook(&mut fixture, &limited, "StopFailure");
    let reset = chrono::DateTime::parse_from_rfc3339(RESET).unwrap();
    let payload = json!({
        "session_id":limited["terminal"]["agent"]["session"]["id"],"prompt_id":"fixture-limit",
        "rate_limits":{"five_hour":{"used_percentage":100,"resets_at":reset.timestamp()}}
    });
    fixture.core.write(&mut *fixture.connection, &json!({
        "t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal_id(&limited),"generation":1,"source":"claude_statusline",
            "event":null,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
        }
    }));
    let tabs = fixture.listed();
    let stopped = tabs
        .iter()
        .find(|tab| tab["id"] == terminal_id(&limited))
        .unwrap();
    assert_eq!(stopped["agent"]["limit"]["resets_at"], RESET, "{stopped}");
    let result = prepare(&mut fixture, Uuid::now_v7());
    assert_eq!(result["failures"], json!([]));
    fixture.core.stop(&mut *fixture.connection);
    let db = fixture.db();
    let marked: i64 = db.query_row(
        "SELECT resets_at FROM recovery_marks WHERE terminal_id=?1 AND generation=1 AND at_limit=1",
        [terminal_id(&limited)], |row| row.get(0)).unwrap();
    assert_eq!(marked, reset.timestamp_millis());
    db.execute(
        "DELETE FROM account_readings WHERE account_id=?1",
        [account.as_str().unwrap()],
    )
    .unwrap();
    drop(db);
    restart(&mut fixture);
    let until = Instant::now() + BOUND;
    let summary = loop {
        let after = status(&mut fixture);
        if after["restore_summary"]
            .as_array()
            .is_some_and(|entries| entries.len() == 2)
        {
            break after;
        }
        assert!(Instant::now() < until, "{after}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let tabs = fixture.listed();
    for role in [&limited, &neighbour] {
        let id = terminal_id(role);
        let line = summary["restore_summary"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["terminal_id"] == id)
            .unwrap();
        assert_eq!(line["state"], "waiting_limit", "{line}");
        assert_eq!(line["resets_at"], RESET, "{line}");
        let tab = tabs.iter().find(|tab| tab["id"] == id).unwrap();
        assert_eq!(tab["generation"], 1);
        assert_ne!(tab["state"], "running");
    }
    fixture.core.stop(&mut *fixture.connection);
}
