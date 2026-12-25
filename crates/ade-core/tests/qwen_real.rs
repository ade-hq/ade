//! ADE-712: the official Qwen Code through the real core. A lead keeps `ade event wait` open in the
//! background, and a letter begins its next turn while nobody types (docs/contracts/tasks.md 3.3).
//!
//! The client is the vendor's release, unchanged. Its model is the stand-in below, on loopback, so
//! there is no account, no sign-in, no real key and nothing to pay. `.github/workflows/qwen-real.yml`
//! downloads the release, checks its hash and runs this case without a network, on Linux. It is
//! ignored in every other run.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use uuid::Uuid;

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

const PROMPT: &str = "ade-open-wait please";
/// The words with which the turns end.
const READY: &str = "The lead is ready.";
const WAITS: &str = "The lead waits for its mail.";
/// Only the core's request says this.
const REQUEST: &str = "You have no open wait";
const NOTICE: &str = "<task-notification>";
const DRAFT: &str = "unsent-draft";
const SUFFIX: &str = "-still-editable";
/// How long an idle client has to begin a turn after a letter.
const WAKE_WINDOW: Duration = Duration::from_secs(20);
/// The longest that the stand-in keeps an answer back.
const HOLD: Duration = Duration::from_secs(60);

/// A hook of the person's own, which keeps the client's words to its hooks beside the core's.
const RECORDER: &str = r#"event=$(mktemp "$1/hook.XXXXXX")
cat > "$event"
mv "$event" "$event.json"
"#;

/// The model of the case.
struct StandIn {
    /// Where the case hears of each woken turn, with the request that began it.
    woken: Mutex<Sender<Value>>,
    /// The answer to such a request waits until the case has looked.
    held: Mutex<Receiver<()>>,
}

impl StandIn {
    /// Returns its address.
    fn start(self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let model = Arc::new(self);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let model = model.clone();
                thread::spawn(move || model.answers(stream.unwrap()));
            }
        });
        format!("http://{address}/v1")
    }

    /// One request over the Chat Completions protocol. A client that goes away in between is no
    /// failure of the case.
    fn answers(&self, mut stream: TcpStream) -> Option<()> {
        let mut request = BufReader::new(stream.try_clone().ok()?);
        let (mut first, mut length) = (String::new(), 0);
        request.read_line(&mut first).ok()?;
        loop {
            let mut line = String::new();
            request.read_line(&mut line).ok()?;
            let Some((name, value)) = line.split_once(':') else {
                break;
            };
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok()?;
            }
        }
        let mut body = vec![0; length];
        request.read_exact(&mut body).ok()?;
        if !first.starts_with("POST") {
            let none = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            return stream.write_all(none.as_bytes()).ok();
        }
        let request: Value = serde_json::from_slice(&body).unwrap_or_default();
        let (message, finish) = self.next(&request);
        let usage = json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
        let part = |kind: &str, choices: Value, usage: &Value| {
            json!({"id": "stand-in", "object": kind, "created": 1, "model": "stand-in",
                "choices": choices, "usage": usage})
        };
        let (kind, answer) = if request["stream"] == true {
            let choices = json!([{"index": 0, "delta": message, "finish_reason": finish}]);
            let said = part("chat.completion.chunk", choices, &Value::Null);
            // The protocol names the usage alone, after the last words.
            let used = part("chat.completion.chunk", json!([]), &usage);
            (
                "text/event-stream",
                format!("data: {said}\n\ndata: {used}\n\ndata: [DONE]\n\n"),
            )
        } else {
            let choices = json!([{"index": 0, "message": message, "finish_reason": finish}]);
            (
                "application/json",
                part("chat.completion", choices, &usage).to_string(),
            )
        };
        let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nconnection: close");
        stream
            .write_all(format!("{head}\r\n\r\n{answer}").as_bytes())
            .ok()
    }

    /// What the model does next, by the last message. It forgets the wait in its first turn, and
    /// does as it is told afterwards.
    fn next(&self, request: &Value) -> (Value, &'static str) {
        let says = |text: &str| (json!({"role": "assistant", "content": text}), "stop");
        let runs = |id: &str, command: &str, background: bool| {
            let arguments = json!({"command": command, "description": "Hear the team",
                "is_background": background});
            let call = json!({"index": 0, "id": format!("{id}-{}", Uuid::now_v7().simple()),
                "type": "function", "function":
                    {"name": "run_shell_command", "arguments": arguments.to_string()}});
            let message = json!({"role": "assistant", "content": null, "tool_calls": [call]});
            (message, "tool_calls")
        };
        let messages = &request["messages"];
        // The client also has a model name the conversation, and offers it no tools.
        if !request["tools"].to_string().contains("run_shell_command")
            || !messages.to_string().contains(PROMPT)
        {
            return says("the stand-in's answer");
        }
        let last = messages.as_array().unwrap().last().unwrap();
        let (text, call) = (last.to_string(), last["tool_call_id"].as_str());
        if call.is_some_and(|id| id.starts_with("wait")) {
            says(WAITS)
        } else if call.is_some() || text.contains(REQUEST) {
            runs("wait", "ade event wait", true)
        } else if text.contains(NOTICE) {
            let _ = self.woken.lock().unwrap().send(last.clone());
            let _ = self.held.lock().unwrap().recv_timeout(HOLD);
            runs("inbox", "ade mail inbox", false)
        } else {
            says(READY)
        }
    }
}

/// What the client told its hooks so far, in its own order.
fn hooks(folder: &Path) -> Vec<Value> {
    let mut hooks: Vec<Value> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
        .collect();
    hooks.sort_by_key(|hook| hook["timestamp"].as_str().unwrap().to_owned());
    hooks
}

/// What each `Stop` said: the id of its turn, whether a hook had sent the agent on, and the
/// agent's last words.
fn stops(folder: &Path) -> Vec<(String, bool, String)> {
    let stops = hooks(folder).into_iter();
    stops
        .filter(|hook| hook["hook_event_name"] == "Stop")
        .map(|hook| {
            let text = |name: &str| hook[name].as_str().unwrap().to_owned();
            let sent_on = hook["stop_hook_active"].as_bool().unwrap();
            (text("prompt_id"), sent_on, text("last_assistant_message"))
        })
        .collect()
}

/// The agent's state once it is this one.
fn stands_at(core: &mut Core, id: &Value, state: &str) {
    core.until(state, |core| {
        (core.tab(id)["agent"]["state"] == state).then_some(())
    });
}

/// Event: a lead has ended its turn, a colleague writes, and nobody types in the lead's tab.
#[test]
#[ignore = "needs the official Qwen Code build; qwen-real.yml runs it"]
fn a_letter_wakes_an_idle_lead_twice_in_a_row_and_a_draft_stays() {
    let vendor = std::env::var("ADE_QWEN").expect("set by qwen-real.yml");
    let mut core = Core::start("qwen", Path::new(&vendor));
    let folder = core.root.join("probe");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("recorder.sh"), RECORDER).unwrap();
    let (woken, wakes) = mpsc::channel();
    let (go_on, held) = mpsc::channel::<()>();
    let model = StandIn {
        woken: Mutex::new(woken),
        held: Mutex::new(held),
    };

    // The person has a provider of their own. What would send requests beside the conversation, or
    // look for an update, is off.
    let home = core.root.join("home/.qwen");
    fs::create_dir_all(&home).unwrap();
    let recorder = format!("bash {}/recorder.sh {}", folder.display(), folder.display());
    let recorder = json!([{"hooks": [{"type": "command", "command": recorder}]}]);
    let settings = json!({
        "$version": 4,
        "security": {"auth": {"selectedType": "openai"}},
        "model": {"name": "stand-in", "catalogRefresh": false},
        "modelProviders": {"openai": [{"id": "stand-in", "name": "Stand-in",
            "baseUrl": model.start(), "envKey": "ADE_STAND_IN_KEY"}]},
        "env": {"ADE_STAND_IN_KEY": "not-a-key"},
        "general": {"enableAutoUpdate": false},
        "privacy": {"usageStatisticsEnabled": false},
        "memory": {"enableManagedAutoMemory": false, "enableManagedAutoDream": false},
        "ui": {"hideBanner": true, "hideTips": true, "enableFollowupSuggestions": false},
        "hooks": {"UserPromptSubmit": recorder, "Stop": recorder, "StopFailure": recorder,
            "Notification": recorder},
    });
    fs::write(home.join("settings.json"), settings.to_string()).unwrap();
    let args = json!({"client": "qwen_code", "path": home, "kind": "api_key"});
    let account = core.write("account.register", args)["account"]["id"].clone();
    let project = core.project("one");
    let team = json!({"project_id": project, "mode": "team"});
    core.read("project.set_agent_mode", team);
    let started = core.write(
        "agent.start",
        json!({"project_id": project, "role": {"key": "lead", "title": "Lead"},
            "client": "qwen_code", "account_id": account, "prompt": PROMPT,
            "profile": {"permission": "full"}, "control": {"set": "lead"}}),
    );
    let id = &started["terminal"]["id"];

    // 1. The lead forgets its wait. The core asks for it once, in the same turn.
    let first = core.until("the end of the first turn", |_| {
        let stops = stops(&folder);
        stops.iter().any(|stop| stop.2 == WAITS).then_some(stops)
    });
    println!("the first turn: {first:?}");
    let turn = first[0].0.clone();
    let expected = [(false, READY), (true, WAITS)];
    assert_eq!(
        first,
        expected.map(|(sent_on, words)| (turn.clone(), sent_on, words.to_owned()))
    );
    stands_at(&mut core, id, "waiting_input");

    // 2. Two letters, each to an idle lead, the second over a draft.
    for (count, letter) in ["the fence is painted", "the gate is open"]
        .iter()
        .enumerate()
    {
        let drafts = count == 1;
        if drafts {
            core.types(id, DRAFT);
            core.until("the draft in the input line", |core| {
                core.screen(id).contains(DRAFT).then_some(())
            });
        }
        assert!(wakes.try_recv().is_err(), "a turn before the letter");
        let sent = Instant::now();
        let to = json!({"kind": "role", "role_id": started["role"]["id"]});
        let letter = json!({"project_id": project, "to": to, "text": letter});
        core.write("mail.send", letter.clone());
        let notice = wakes.recv_timeout(WAKE_WINDOW);
        let notice = notice.expect("the letter began no turn").to_string();
        println!(
            "letter {count}: a turn after {} ms",
            sent.elapsed().as_millis()
        );
        // The client gives the end of the command's output with its notice.
        assert!(
            notice.contains(letter["text"].as_str().unwrap()),
            "{notice}"
        );
        // The answer is kept back, so the client stands in the middle of its turn here.
        assert_eq!(core.tab(id)["agent"]["state"], "running");
        go_on.send(()).unwrap();
        let all = core.until("the end of the woken turn", |_| {
            let stops = stops(&folder);
            (stops.len() == 3 + count).then_some(stops)
        });
        let (own, sent_on, words) = all.last().unwrap();
        assert!(all[..all.len() - 1].iter().all(|stop| stop.0 != *own));
        // Its new wait was open, so nobody asked.
        assert_eq!((*sent_on, words.as_str()), (false, WAITS));
        stands_at(&mut core, id, "waiting_input");
        if drafts {
            // Typing on tells a draft that is still in the input line from one that is only on
            // the screen. Nothing here presses Enter.
            core.types(id, SUFFIX);
            core.until("the rest of the draft", |core| {
                let whole = format!("{DRAFT}{SUFFIX}");
                core.screen(id).contains(&whole).then_some(())
            });
        }
    }
    let prompts = hooks(&folder).into_iter();
    let prompts = prompts.filter(|hook| hook["hook_event_name"] == "UserPromptSubmit");
    assert_eq!(prompts.count(), 1, "only the first message was a prompt");
}
