use super::*;

pub(super) fn enable_control(fixture: &mut Fixture) {
    let mut connection = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "control"]);
    fixture.core.write(&mut *connection, &greeting);
    assert_eq!(
        fixture.core.read(&mut *connection)["features"],
        greeting["features"]
    );
    fixture.connection = connection;
}

fn recorded_report(fixture: &mut Fixture, launch: &Value, key: &str) {
    let terminal = &launch["terminal"];
    let recordings: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
    let mut payload = recordings[key].clone();
    let event = payload["hook_event_name"].clone();
    payload["session_id"] = terminal["agent"]["session"]["id"].clone();
    payload["transcript_path"] = json!(fixture.transcript(launch));
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_hook",
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
        }}),
    );
}

fn watch(launch: &Value) -> Value {
    json!({"terminal_id":launch["terminal"]["id"],"generation":launch["terminal"]["generation"]})
}

fn wait(fixture: &mut Fixture, watch: Value, until: &[&str], wait_ms: u32) -> Value {
    ok(fixture.read(
        "terminal.wait",
        json!({"watch":[watch], "until":until, "wait_ms":wait_ms}),
    ))
}

#[test]
fn recorded_reports_drive_waits_and_old_generations_stay_ended() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    enable_control(&mut fixture);
    fixture.account();
    let mut args = fixture.start_args();
    args["prompt"] = json!("fixture brief");
    let first = ok(fixture.write("agent.start", args));
    assert_eq!(first["role"]["control"]["launch"]["state"], "spawned");
    fs::write(fixture.transcript(&first), "").unwrap();
    recorded_report(&mut fixture, &first, "SessionStart");
    let pending = wait(&mut fixture, watch(&first), &["launch_settled"], 0);
    assert_eq!(pending["met"], json!([]));
    assert_eq!(pending["tabs"][0]["launch"]["state"], "spawned");

    recorded_report(&mut fixture, &first, "UserPromptSubmit");
    let running = wait(&mut fixture, watch(&first), &["brief_running"], 1000);
    assert_eq!(running["met"][0]["condition"], "brief_running");
    assert_eq!(running["tabs"][0]["launch"]["evidence"], "UserPromptSubmit");
    let roles = ok(fixture.read("role.list", json!({})));
    assert_eq!(
        roles["roles"][0]["control"]["launch"],
        running["tabs"][0]["launch"]
    );

    recorded_report(&mut fixture, &first, "Stop");
    let turn = wait(&mut fixture, watch(&first), &["turn_ended"], 1000);
    assert_eq!(turn["met"][0]["condition"], "turn_ended");
    let mut later = watch(&first);
    later["after"] = turn["met"][0]["at"].clone();
    let stale = wait(&mut fixture, later.clone(), &["turn_ended"], 30);
    assert_eq!(stale["met"], json!([]));

    recorded_report(&mut fixture, &first, "idle_prompt");
    let rest = wait(&mut fixture, later, &["at_rest"], 1000);
    assert_eq!(rest["met"][0]["condition"], "at_rest");
    assert_eq!(rest["tabs"][0]["at_rest"], true);

    recorded_report(&mut fixture, &first, "PermissionRequest");
    let owner = wait(&mut fixture, watch(&first), &["needs_owner"], 1000);
    assert_eq!(owner["met"][0]["condition"], "needs_owner");
    assert_eq!(owner["tabs"][0]["at_rest"], false);

    let home = fixture.account_home.clone();
    let (finish, exit) = std::sync::mpsc::channel();
    let exit = std::sync::Mutex::new(exit);
    fixture.machine.register_program(
        fixture.bin.join("claude"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let status = json!({"configDirectory":home,"authMethod":"claude.ai"});
                process.write_out(status.to_string().as_bytes()).unwrap();
            } else if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
            } else if exit.lock().unwrap().recv_timeout(BOUND).is_ok() {
                process.exit(0);
            }
        }),
    );
    let second = ok(fixture.relaunch(&first, "new", json!({"prompt":"next fixture brief"})));
    assert_eq!(second["terminal"]["generation"], 2);
    assert_eq!(second["role"]["control"]["launch"]["state"], "spawned");
    recorded_report(&mut fixture, &first, "UserPromptSubmit");
    let replaced = wait(&mut fixture, watch(&first), &["brief_running", "ended"], 0);
    assert_eq!(replaced["met"].as_array().unwrap().len(), 1);
    assert_eq!(replaced["met"][0]["condition"], "ended");
    assert_eq!(replaced["met"][0]["generation"], 1);
    assert_eq!(replaced["tabs"][0]["launch"]["state"], "exited");

    let untouched = wait(&mut fixture, watch(&second), &["brief_running"], 0);
    assert_eq!(untouched["met"], json!([]));
    finish.send(()).unwrap();
    let exited = wait(&mut fixture, watch(&second), &["launch_settled"], 2000);
    assert_eq!(exited["met"][0]["condition"], "launch_settled");
    assert_eq!(exited["tabs"][0]["launch"]["state"], "exited");
}
