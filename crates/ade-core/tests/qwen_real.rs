//! ADE-712: the official Qwen Code through the real core. Does the end of a command that the agent
//! left in the background begin a turn by itself, and what becomes of a draft in the input line?
//!
//! The client is the vendor's release, unchanged. Its model is the stand-in below, on loopback, so
//! there is no account, no sign-in, no real key and nothing to pay. `.github/workflows/qwen-real.yml`
//! downloads the release, checks its hash and runs these cases without a network, on Linux. They
//! are ignored in every other run.
//!
//! A client that is not woken is a result too: the cases print what they saw and fail only when
//! they could not look.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

const PROMPT: &str = "ade-background-probe please";
const HELD_REPLY: &str = "The probe command is waiting.";
const WAKE_REPLY: &str = "The probe received another request.";
const DRAFT: &str = "unsent-probe-draft";
const SUFFIX: &str = "-still-editable";
/// How long an idle client has to begin a turn after its command has ended.
const WAKE_WINDOW: Duration = Duration::from_secs(20);
/// The longest that the stand-in keeps the answer to that turn back.
const HOLD: Duration = Duration::from_secs(60);

/// Says its PID, waits for the case, and leaves a mark right before its end.
const COMMAND: &str = r#"set -eu
printf '%s\n' "$$" > "$1/pid.new"
mv "$1/pid.new" "$1/pid"
while [ ! -f "$1/release" ]; do sleep 0.05; done
printf 'background probe command completed\n'
touch "$1/done"
"#;

/// A hook of the person's own, which keeps the client's words to its hooks beside the core's.
const RECORDER: &str = r#"event=$(mktemp "$1/hook.XXXXXX")
cat > "$event"
mv "$event" "$event.json"
"#;

/// One request of the agent's own conversation.
struct Request {
    at: Instant,
    messages: Value,
}

/// The model of one case.
struct StandIn {
    folder: PathBuf,
    /// The requests so far, and where the case hears of them.
    asked: Mutex<(usize, Sender<Request>)>,
    /// The answer to the third request waits until the case drops the other end.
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

    /// What the model says next: the command, then the end of the turn, then words.
    fn next(&self, request: &Value) -> (Value, &'static str) {
        let at = Instant::now();
        let says = |text: &str| (json!({"role": "assistant", "content": text}), "stop");
        let messages = &request["messages"];
        // The client also has a model name the conversation, and offers it no tools.
        if !request["tools"].to_string().contains("run_shell_command")
            || !messages.to_string().contains(PROMPT)
        {
            return says("the stand-in's answer");
        }
        let count = {
            let mut asked = self.asked.lock().unwrap();
            asked.0 += 1;
            let messages = messages.clone();
            let _ = asked.1.send(Request { at, messages });
            asked.0
        };
        match count {
            1 => {
                let folder = self.folder.display();
                let arguments = json!({
                    "command": format!("timeout 180 bash {folder}/command.sh {folder}"),
                    "description": "Wait for the probe to release the command",
                    "is_background": true,
                });
                let call = json!({"index": 0, "id": "call_probe", "type": "function", "function":
                    {"name": "run_shell_command", "arguments": arguments.to_string()}});
                let message = json!({"role": "assistant", "content": null, "tool_calls": [call]});
                (message, "tool_calls")
            }
            2 => says(HELD_REPLY),
            _ => {
                let _ = self.held.lock().unwrap().recv_timeout(HOLD);
                says(WAKE_REPLY)
            }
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

/// The `Stop` of the turn that ended with these words.
fn stop(folder: &Path, words: &str) -> Option<Value> {
    hooks(folder)
        .into_iter()
        .find(|hook| hook["hook_event_name"] == "Stop" && hook["last_assistant_message"] == words)
}

fn names(folder: &Path) -> Vec<Value> {
    hooks(folder)
        .iter()
        .map(|hook| match &hook["notification_type"] {
            Value::Null => hook["hook_event_name"].clone(),
            kind => json!(format!("Notification {}", kind.as_str().unwrap())),
        })
        .collect()
}

#[test]
#[ignore = "needs the official Qwen Code build; qwen-real.yml runs it"]
fn background_command_completion_is_observed_at_an_empty_prompt() {
    probe(false);
}

#[test]
#[ignore = "needs the official Qwen Code build; qwen-real.yml runs it"]
fn background_command_completion_is_observed_with_an_unsent_draft() {
    probe(true);
}

fn probe(with_draft: bool) {
    let say = |what: &str, seen: Value| println!("probe (draft={with_draft}) {what}: {seen}");
    let vendor = std::env::var("ADE_QWEN").expect("set by qwen-real.yml");
    let mut core = Core::start("qwen", Path::new(&vendor));
    let folder = core.root.join("probe");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("command.sh"), COMMAND).unwrap();
    fs::write(folder.join("recorder.sh"), RECORDER).unwrap();
    let (tx, requests) = mpsc::channel();
    let (answer, held) = mpsc::channel::<()>();
    let model = StandIn {
        folder: folder.clone(),
        asked: Mutex::new((0, tx)),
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
    let started = core.write(
        "agent.start",
        json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
            "client": "qwen_code", "account_id": account, "prompt": PROMPT,
            "profile": {"permission": "full"}}),
    );
    let id = &started["terminal"]["id"];

    // 1. The turn is over and its command still runs.
    let pid = core.until("the command started", |_| {
        let pid = fs::read_to_string(folder.join("pid")).ok()?;
        pid.trim().parse::<u32>().ok()
    });
    let process = PathBuf::from(format!("/proc/{pid}"));
    let first = core.until("the Stop hook of the first turn", |_| {
        stop(&folder, HELD_REPLY)
    });
    say("the Stop hook while the command runs", first.clone());
    // The core's own hook runs beside the recorder.
    let agent = core.until("the core heard of the first turn's end", |core| {
        let agent = core.tab(id)["agent"].clone();
        (agent["state"] != "running").then_some(agent)
    });
    say("the core while the command runs", agent.clone());
    assert_eq!(agent["session"]["verification"], "verified");
    assert_eq!(agent["session"]["id"], first["session_id"]);
    requests.try_recv().expect("the request with the prompt");
    let result = requests.try_recv().expect("the request with the result");
    let result = result.messages.as_array().unwrap().last().cloned();
    say("the tool's result", json!(result));

    if with_draft {
        core.types(id, DRAFT);
        core.until("the draft in the input line", |core| {
            core.screen(id).contains(DRAFT).then_some(())
        });
    }
    assert!(process.exists(), "the command ended before its release");
    assert!(!folder.join("done").exists(), "the command did not wait");
    assert!(requests.try_recv().is_err(), "a request before the release");

    // 2. The command ends, and nobody types.
    let released = Instant::now();
    fs::write(folder.join("release"), []).unwrap();
    core.until("the end of the command", |_| {
        (folder.join("done").exists() && !process.exists()).then_some(())
    });
    let mut later = Vec::new();
    match requests.recv_timeout(WAKE_WINDOW) {
        Ok(request) => {
            // The answer is kept back, so the client stands in the middle of its turn here.
            say("the core in the new turn", core.tab(id)["agent"].clone());
            say("the hooks up to the new turn", json!(names(&folder)));
            later.push(request);
            drop(answer);
            let last = core.until("the Stop hook of the new turn", |_| {
                stop(&folder, WAKE_REPLY)
            });
            say("the Stop hook of the new turn", last);
        }
        Err(RecvTimeoutError::Timeout) => {
            let waited = json!({"seconds": WAKE_WINDOW.as_secs()});
            say("NO request after the command's end", waited);
        }
        Err(RecvTimeoutError::Disconnected) => panic!("the stand-in is gone"),
    }
    later.extend(requests.try_iter());
    for request in &later {
        let after = request.at.checked_duration_since(released);
        let after = after.expect("a request before the release").as_millis();
        let messages = request.messages.as_array().unwrap();
        let known = messages
            .iter()
            .rposition(|message| message.to_string().contains(HELD_REPLY))
            .expect("the same conversation");
        let news = &messages[known + 1..];
        say(
            "a request after the command's end",
            json!({"ms": after, "news": news}),
        );
    }

    // 3. Typing on tells a draft that is still in the input line from one that is only on the
    // screen. Nothing here presses Enter.
    if with_draft {
        core.types(id, SUFFIX);
        let screen = core.until("the rest of the draft", |core| {
            let screen = core.screen(id);
            screen.contains(SUFFIX).then_some(screen)
        });
        let sent = later
            .iter()
            .any(|request| request.messages.to_string().contains(DRAFT));
        let stays = screen.contains(&format!("{DRAFT}{SUFFIX}"));
        say("the draft", json!({"stays": stays, "sent": sent}));
        println!("{screen}");
    }
    say("the hooks in the end", json!(names(&folder)));
    say("the core in the end", core.tab(id)["agent"].clone());
}
