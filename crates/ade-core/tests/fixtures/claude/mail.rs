//! Role mail through the real dispatcher with fake clients, including the
//! bytes that reach a terminal and the mail included in a handover.

use std::sync::{
    Mutex,
    mpsc::{Receiver, RecvTimeoutError, channel},
};

use ade_platform::{TraceEvent, TraceSink, fake::Event};
use base64::{Engine, engine::general_purpose::STANDARD};

use super::*;

const TEXT: &str = "Fixture message body 7f3a";
/// Long enough for several ticks of the core's mail clock.
const QUIET: Duration = Duration::from_millis(1_500);
/// Claude Code's idle report confirms rest only once the tab had no input for
/// five seconds.
const INPUT_GUARD: Duration = Duration::from_millis(5_300);

#[derive(Default)]
struct Traces(Mutex<Vec<TraceEvent>>);

impl TraceSink for Traces {
    fn event(&self, event: &TraceEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

/// A fixture whose owner connection speaks tasks and control.
fn mail_fixture(traces: Arc<Traces>) -> Fixture {
    let mut fixture = Fixture::with_config(FakeContainment::Cgroup, None, move |config| {
        config.trace_sinks.push(traces);
    });
    let mut connection = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "tasks", "control"]);
    fixture.core.write(&mut *connection, &greeting);
    assert_eq!(
        fixture.core.read(&mut *connection)["features"],
        greeting["features"]
    );
    fixture.connection = connection;
    // Roles that write to each other need a team project.
    fixture
        .db()
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            params![fixture.project],
        )
        .unwrap();
    fixture
}

fn send(fixture: &mut Fixture, role: &Value, text: &str) -> Value {
    let project = fixture.project.clone();
    ok(fixture.write(
        "mail.send",
        json!({"project_id":project,"to":{"kind":"role","role_id":role},"text":text}),
    ))["message"]
        .clone()
}

fn messages(fixture: &mut Fixture) -> Vec<Value> {
    let project = fixture.project.clone();
    ok(fixture.read("mail.list", json!({"project_id":project})))["messages"]
        .as_array()
        .unwrap()
        .clone()
}

/// A Claude Code role in its first turn, with what reaches its tab.
struct Tab {
    fixture: Fixture,
    traces: Arc<Traces>,
    launch: Value,
    input: Receiver<Vec<u8>>,
    keys: Option<(Box<dyn IpcStream>, Value)>,
}

impl Tab {
    fn start() -> Self {
        let traces = Arc::new(Traces::default());
        let mut fixture = mail_fixture(traces.clone());
        fixture.account();
        let (seen, input) = channel();
        let home = fixture.account_home.clone();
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
                } else {
                    // It prints nothing, so an attached stream stays empty.
                    let end = Instant::now() + Duration::from_secs(90);
                    while Instant::now() < end {
                        match process.next_event(true, Duration::from_millis(100)) {
                            Ok(Event::Input(bytes)) => {
                                if seen.send(bytes).is_err() {
                                    return;
                                }
                            }
                            Ok(Event::Tick | Event::Resize(_)) => {}
                            _ => return,
                        }
                    }
                }
            }),
        );
        let mut args = fixture.start_args();
        args["prompt"] = json!("fixture brief");
        let launch = ok(fixture.write("agent.start", args));
        fs::write(fixture.transcript(&launch), "").unwrap();
        let mut tab = Self {
            fixture,
            traces,
            launch,
            input,
            keys: None,
        };
        tab.report("SessionStart", json!({}));
        tab.report("UserPromptSubmit", json!({"prompt":"fixture brief"}));
        tab
    }

    /// One recorded report of the role, applied when this returns.
    fn report(&mut self, key: &str, extra: Value) {
        let terminal = &self.launch["terminal"];
        let recordings: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
        let mut payload = recordings[key].clone();
        payload["session_id"] = terminal["agent"]["session"]["id"].clone();
        payload["transcript_path"] = json!(self.fixture.transcript(&self.launch));
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let event = payload["hook_event_name"].clone();
        self.fixture.core.write(
            &mut *self.fixture.connection,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_hook",
                "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
            }}),
        );
        ok(self.fixture.read("core.status", json!({})));
        // Later input gets a later millisecond than this report.
        std::thread::sleep(Duration::from_millis(10));
    }

    fn type_keys(&mut self, text: &str) {
        if self.keys.is_none() {
            let mut connection = self.fixture.core.connect();
            let mut greeting = hello();
            greeting["features"] = json!(["agents", "accounts"]);
            self.fixture.core.write(&mut *connection, &greeting);
            assert_eq!(self.fixture.core.read(&mut *connection)["t"], "welcome");
            let attached = ok(self.fixture.core.request(
                &mut *connection,
                30,
                "terminal.attach",
                json!({"terminal_id":self.launch["terminal"]["id"],"mode":"control"}),
            ));
            let snapshot = self.fixture.core.read(&mut *connection);
            assert_eq!(snapshot["name"], "stream.snapshot", "{snapshot}");
            self.keys = Some((connection, attached["stream"].clone()));
        }
        let (connection, stream) = self.keys.as_mut().unwrap();
        ok(self.fixture.core.request(
            &mut **connection,
            31,
            "terminal.input",
            json!({
                "stream":stream,
                "expect_generation":self.launch["terminal"]["generation"],
                "data":STANDARD.encode(text),
            }),
        ));
    }

    fn at_rest(&mut self, wait_ms: u32) -> bool {
        let watch = json!({
            "terminal_id":self.launch["terminal"]["id"],
            "generation":self.launch["terminal"]["generation"],
        });
        let answer = ok(self.fixture.read(
            "terminal.wait",
            json!({"watch":[watch],"until":["at_rest"],"wait_ms":wait_ms}),
        ));
        answer["tabs"][0]["at_rest"].as_bool().unwrap()
    }

    fn send(&mut self, text: &str) -> Value {
        send(&mut self.fixture, &self.launch["role"]["id"], text)
    }

    fn nothing_is_typed(&self) {
        let bytes = self.input.recv_timeout(QUIET);
        assert_eq!(bytes, Err(RecvTimeoutError::Timeout));
    }
}

#[test]
fn mail_reaches_the_inbox_without_writing_to_an_active_dialog_or_idle_tab() {
    let mut tab = Tab::start();
    let active = tab.send(TEXT);
    assert_eq!(active["delivery"]["state"], "queued");
    assert_eq!(active["delivery"]["reach"], "on_read");
    tab.nothing_is_typed();

    tab.report("PermissionRequest", json!({}));
    assert!(!tab.at_rest(0));
    tab.send(TEXT);
    tab.nothing_is_typed();

    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    assert!(tab.at_rest(2_000));
    tab.send(TEXT);
    let refused = tab.fixture.write(
        "terminal.send",
        json!({"terminal_id":tab.launch["terminal"]["id"], "text":TEXT}),
    );
    assert_eq!(refused["error"]["code"], "unsupported");
    tab.nothing_is_typed();

    let queued = messages(&mut tab.fixture);
    assert_eq!(queued.len(), 3);
    for message in queued {
        assert_eq!(message["text"], TEXT);
        assert_eq!(message["delivery"]["state"], "queued");
        assert_eq!(message["delivery"]["reach"], "on_read");
        assert!(message["delivery"]["nudge"].is_null());
    }
    let traced = format!("{:?}", tab.traces.0.lock().unwrap());
    assert!(!traced.contains(TEXT), "a message's text is in the log");
}

#[test]
fn a_dialog_answer_during_a_turn_is_no_draft_once_the_turn_ended() {
    let mut tab = Tab::start();
    tab.report("PermissionRequest", json!({}));
    tab.type_keys("1");
    tab.report("Stop", json!({}));
    std::thread::sleep(INPUT_GUARD);
    tab.report("idle_prompt", json!({}));
    assert!(tab.at_rest(2_000));
}

#[test]
fn a_key_after_the_turn_ended_is_a_draft_and_nothing_is_typed_over_it() {
    let mut tab = Tab::start();
    tab.report("Stop", json!({}));
    tab.type_keys("x");
    assert_eq!(tab.input.recv_timeout(BOUND).unwrap(), b"x");
    std::thread::sleep(INPUT_GUARD);
    tab.report("idle_prompt", json!({}));
    assert!(!tab.at_rest(500));
    tab.send(TEXT);
    tab.nothing_is_typed();
    assert!(messages(&mut tab.fixture)[0]["delivery"]["nudge"].is_null());
}

#[test]
fn a_codex_and_a_qwen_role_are_never_typed_into() {
    let mut fixture = mail_fixture(Arc::default());
    fs::create_dir_all(&fixture.bin).unwrap();
    for (client, program, version) in [
        ("codex", "codex", "codex-cli 0.175.0\n"),
        ("qwen_code", "qwen", "qwen 0.29.9\n"),
    ] {
        let home = fixture
            .account_home
            .with_file_name(format!("{program}-mail"));
        fs::create_dir(&home).unwrap();
        fs::write(fixture.bin.join(program), "").unwrap();
        fixture.machine.register_program(
            fixture.bin.join(program),
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(version.as_bytes()).unwrap();
                } else if !args.is_empty() && args != ["app-server"] {
                    let _ = process.sleep(Duration::from_secs(60));
                }
            }),
        );
        let account = ok(fixture.write(
            "account.register",
            json!({"client":client,"path":home,"kind":"subscription","label":program}),
        ))["account"]["id"]
            .clone();
        let mut args = fixture.start_args();
        args["role"] = json!({"key":program,"title":program});
        args["client"] = json!(client);
        args["account_id"] = account;
        let started = ok(fixture.write("agent.start", args));
        let message = send(&mut fixture, &started["role"]["id"], TEXT);
        assert_eq!(message["delivery"]["reach"], "on_read", "{message}");
    }
    std::thread::sleep(QUIET);
    let found = messages(&mut fixture);
    assert_eq!(found.len(), 2);
    for message in found {
        assert_eq!(message["delivery"]["state"], "queued", "{message}");
        assert!(message["delivery"]["nudge"].is_null(), "{message}");
    }
}

#[test]
fn a_handover_packs_unread_messages_and_leaves_them_in_the_inbox() {
    let mut tab = Tab::start();
    tab.send("Fixture first handover message");
    tab.send("Fixture second handover message");
    let preview = ok(tab.fixture.read(
        "agent.handover_pack",
        json!({"role_id":tab.launch["role"]["id"],"target":{"session":"new"},"text":true}),
    ));
    let files = preview["files"].to_string();
    assert!(
        files.contains("Fixture first handover message"),
        "{preview}"
    );
    assert!(
        files.contains("Fixture second handover message"),
        "{preview}"
    );
    let left = messages(&mut tab.fixture);
    assert_eq!(left.len(), 2);
    for message in left {
        assert_eq!(message["delivery"]["state"], "queued", "{message}");
        assert_eq!(message["delivery"]["deliveries"], 0, "{message}");
    }
}

#[test]
fn a_stopped_role_shows_its_unread_mail() {
    let mut tab = Tab::start();
    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    ok(tab.fixture.write("agent.stop", target(&tab.launch)));
    assert!(tab.fixture.listed()[0].get("unread_mail").is_none());
    assert!(tab.fixture.listed()[0].get("unread_mail_count").is_none());

    let mut subscriber = tab.fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents"]);
    tab.fixture.core.write(&mut *subscriber, &greeting);
    assert_eq!(tab.fixture.core.read(&mut *subscriber)["t"], "welcome");
    ok(tab.fixture.core.request(
        &mut *subscriber,
        20,
        "events.subscribe",
        json!({"topics":["terminals"],"project_id":tab.fixture.project}),
    ));

    assert_eq!(tab.send(TEXT)["delivery"]["reach"], "stopped");
    // Each read is bounded, so a missing event fails here.
    let marked = loop {
        let event = tab.fixture.core.read(&mut *subscriber);
        if event["data"]["terminal"]["unread_mail"] == true {
            break event;
        }
    };
    assert_eq!(marked["name"], "terminal.updated", "{marked}");
    assert_eq!(marked["data"]["terminal"]["state"], "exited");
    assert_eq!(marked["data"]["terminal"]["unread_mail_count"], 1);
    tab.send(TEXT);
    let listed = tab.fixture.listed();
    assert_eq!(listed[0]["unread_mail"], true);
    assert_eq!(listed[0]["unread_mail_count"], 2);
}
