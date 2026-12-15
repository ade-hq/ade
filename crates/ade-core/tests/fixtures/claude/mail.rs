//! Role mail through the real dispatcher with fake clients (tasks.md 3.3): the
//! nudge typed into a tab at rest, the rest rule of control.md 7.1, and what a
//! handover takes along.

use std::sync::{
    Mutex,
    mpsc::{Receiver, channel},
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
    lines: Receiver<String>,
    /// Every byte that reached the client, a line or not.
    received: Arc<Mutex<Vec<u8>>>,
    keys: Option<(Box<dyn IpcStream>, Value)>,
}

impl Tab {
    fn start() -> Self {
        let traces = Arc::new(Traces::default());
        let mut fixture = mail_fixture(traces.clone());
        fixture.account();
        let (line, lines) = channel();
        let line = Mutex::new(line);
        let received = Arc::new(Mutex::new(Vec::new()));
        let seen = received.clone();
        let home = fixture.account_home.clone();
        fixture.machine.register_program(
            fixture.bin.join("claude"),
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                } else if args == ["auth", "status"] {
                    let status = json!({"configDirectory":home,"authMethod":"claude.ai"});
                    process.write_out(status.to_string().as_bytes()).unwrap();
                } else {
                    // It prints nothing, so an attached stream stays empty.
                    let mut typed = Vec::new();
                    let end = Instant::now() + Duration::from_secs(90);
                    while Instant::now() < end {
                        match process.next_event(true, Duration::from_millis(100)) {
                            Ok(Event::Input(bytes)) => {
                                seen.lock().unwrap().extend_from_slice(&bytes);
                                typed.extend(bytes);
                            }
                            Ok(Event::Tick | Event::Resize(_)) => {}
                            _ => return,
                        }
                        while let Some(at) = typed.iter().position(|byte| *byte == b'\r') {
                            let entered: Vec<u8> = typed.drain(..=at).collect();
                            let _ = line
                                .lock()
                                .unwrap()
                                .send(String::from_utf8_lossy(&entered[..at]).into_owned());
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
            lines,
            received,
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

    fn line(&self) -> String {
        self.lines.recv_timeout(BOUND).expect("a line was typed")
    }

    fn nothing_is_typed(&self) {
        let line = self.lines.recv_timeout(QUIET);
        assert!(line.is_err(), "{line:?}");
    }

    fn wait_nudge(&mut self, result: &str, bound: Duration) {
        let end = Instant::now() + bound;
        loop {
            let found = messages(&mut self.fixture);
            if found
                .iter()
                .any(|message| message["delivery"]["nudge"]["result"] == result)
            {
                return;
            }
            assert!(Instant::now() < end, "no nudge is {result}: {found:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn terminal_focus_preserves_confirmed_rest() {
    let mut tab = Tab::start();
    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    assert!(tab.at_rest(0));
    for focus in ["\x1b[I", "\x1b[O"] {
        tab.type_keys(focus);
        assert!(tab.at_rest(0), "a focus report cleared confirmed rest");
    }
}

#[test]
fn terminal_send_refuses_a_running_turn_without_typing() {
    let mut tab = Tab::start();
    let terminal = &tab.launch["terminal"];
    let reply = tab.fixture.write(
        "terminal.send",
        json!({"terminal_id":terminal["id"],"expect_generation":terminal["generation"],"text":TEXT}),
    );
    assert_eq!(reply["error"]["code"], "not_idle", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "working", "{reply}");
    tab.nothing_is_typed();
    assert!(tab.received.lock().unwrap().is_empty());
}

#[test]
fn terminal_send_refuses_a_dialog_and_an_unsent_draft() {
    let mut tab = Tab::start();
    let terminal = tab.launch["terminal"].clone();
    let args = json!({"terminal_id":terminal["id"],"text":TEXT});
    tab.report("PermissionRequest", json!({}));
    let details = failed(
        tab.fixture.write("terminal.send", args.clone()),
        "not_idle",
        false,
    );
    assert_eq!(details["reason"], "needs_owner");
    tab.nothing_is_typed();
    assert!(tab.received.lock().unwrap().is_empty());

    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    tab.type_keys("unfinished draft");
    let details = failed(tab.fixture.write("terminal.send", args), "not_idle", false);
    assert_eq!(details["reason"], "draft_possible");
    tab.nothing_is_typed();
    assert_eq!(*tab.received.lock().unwrap(), b"unfinished draft");
}

#[test]
fn terminal_send_refuses_clients_without_claude_idle_evidence() {
    let mut fixture = mail_fixture(Arc::default());
    fs::create_dir_all(&fixture.bin).unwrap();
    for (client, program, version) in [
        ("codex", "codex", "codex-cli 0.175.0\n"),
        ("qwen_code", "qwen", "qwen 0.29.9\n"),
        ("antigravity", "agy", "1.5.28\n"),
    ] {
        let home = if client == "antigravity" {
            fixture
                .account_home
                .with_file_name(".gemini")
                .join("antigravity-cli")
        } else {
            fixture.account_home.with_file_name(program)
        };
        fs::create_dir_all(&home).unwrap();
        let executable = fixture.bin.join(program);
        fs::write(&executable, "").unwrap();
        let (input, received) = channel();
        fixture.machine.register_program(
            executable,
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(version.as_bytes()).unwrap();
                } else if args == ["usage", "--json"] {
                    process
                        .write_out(include_bytes!("../antigravity/usage/recorded.json"))
                        .unwrap();
                } else if !args.is_empty() && args != ["app-server"] {
                    while let Ok(event) = process.next_event(true, BOUND) {
                        match event {
                            Event::Input(bytes) => {
                                let _ = input.send(bytes);
                            }
                            Event::Tick | Event::Resize(_) => {}
                            _ => break,
                        }
                    }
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
        let details = failed(
            fixture.write(
                "terminal.send",
                json!({"terminal_id":started["terminal"]["id"],"text":TEXT}),
            ),
            "not_idle",
            false,
        );
        assert_eq!(details["reason"], "no_source", "{client}");
        assert!(
            received.recv_timeout(Duration::from_millis(400)).is_err(),
            "{client}"
        );
    }
}

#[test]
fn one_nudge_covers_five_messages_and_only_its_own_prompt_proves_it() {
    let mut tab = Tab::start();
    for _ in 0..5 {
        let message = tab.send(TEXT);
        assert_eq!(message["delivery"]["state"], "queued", "{message}");
        assert_eq!(message["delivery"]["reach"], "nudge", "{message}");
    }
    // A running turn is not rest, and neither is an open dialog.
    tab.nothing_is_typed();
    tab.report("PermissionRequest", json!({}));
    tab.nothing_is_typed();
    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    let line = tab.line();
    let id = line
        .strip_prefix("[adehq mail ")
        .and_then(|rest| rest.split(']').next())
        .unwrap()
        .to_owned();
    assert_eq!(id.len(), 12, "{line}");
    assert_eq!(
        line,
        format!("[adehq mail {id}] You have 5 new message(s). Run: ade mail inbox")
    );
    tab.wait_nudge("pending", BOUND);
    tab.report(
        "UserPromptSubmit",
        json!({"prompt":"[adehq message 0197] another prompt"}),
    );
    std::thread::sleep(QUIET);
    tab.wait_nudge("pending", Duration::ZERO);
    tab.report("UserPromptSubmit", json!({"prompt":line}));
    tab.wait_nudge("confirmed", BOUND);
    // The line delivers nothing: the role reads its inbox itself.
    assert!(
        messages(&mut tab.fixture)
            .iter()
            .all(|message| message["delivery"]["state"] == "queued")
    );

    // The role was active and rests again, but a minute has not passed.
    tab.send(TEXT);
    tab.report("Stop", json!({}));
    std::thread::sleep(INPUT_GUARD);
    tab.report("idle_prompt", json!({}));
    assert!(tab.at_rest(2_000));
    tab.nothing_is_typed();
    let traced = format!("{:?}", tab.traces.0.lock().unwrap());
    assert!(!traced.contains(TEXT), "a message's text is in the log");
}

#[test]
fn a_nudge_without_its_prompt_report_is_unconfirmed_and_not_repeated() {
    let mut tab = Tab::start();
    tab.send(TEXT);
    tab.report("Stop", json!({}));
    tab.report("idle_prompt", json!({}));
    assert!(tab.line().starts_with("[adehq mail "));
    tab.wait_nudge("unconfirmed", Duration::from_secs(25));
    tab.nothing_is_typed();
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
    std::thread::sleep(INPUT_GUARD);
    tab.report("idle_prompt", json!({}));
    assert!(!tab.at_rest(500));
    tab.send(TEXT);
    tab.nothing_is_typed();
    // Only the draft: a nudge typed over it would have added its line and Enter.
    assert_eq!(*tab.received.lock().unwrap(), b"x");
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
