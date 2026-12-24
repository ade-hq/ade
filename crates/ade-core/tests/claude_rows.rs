//! ADE-697, a probe that is never merged: how the official Claude Code breaks a long path and a
//! long web address in the rows of ADE's own terminal, at 41 and 100 columns.
//!
//! The real core opens a plain tab for each scene, with the environment every tab gets. The model is
//! the stand-in below, on loopback, and the sign-in a made-up word. `script` keeps the bytes that
//! Claude Code writes, so the unit tests can draw them again.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

/// Longer than a row of 41 columns, and shorter than one of 100.
const FILE: &str = "/home/user/project/demo/docs/reports/2041/release-notes.md";
/// Longer than a row of 100 columns.
const LONG: &str = "/home/user/project/demo/docs/reports/2041/the-second-quarter/\
    everything-that-changed-since-the-first-release/notes-for-the-people-who-use-it.md";
const SITE: &str = "https://example.org/reports/2041/the-second-quarter/\
    everything-that-changed-since-the-first-release/notes-for-the-people-who-use-it.html?lang=en";
const END: &str = "That is all.";

fn words() -> String {
    format!(
        "Report: {FILE}\n\nSaved in `{FILE}:42`, and nothing else has changed.\n\n\
         - {FILE}\n- see {LONG}\n\n{LONG}\n\nPage: {SITE}\n\n\
         In code `{SITE}` and as [a label]({SITE}).\n\n```text\n{LONG}\n{SITE}\n```\n\n{END}"
    )
}

/// First a command that prints the same paths, then the words. Requests without tools are the
/// client's own, for a title.
fn answer(asked: &Value) -> (&'static str, String) {
    let tools = asked["tools"].as_array().is_some_and(|all| !all.is_empty());
    let ran = asked["messages"]
        .to_string()
        .contains(r#""type":"tool_result""#);
    let (block, delta, stop) = if tools && !ran {
        let call = json!({"command": "cat found.txt", "description": "Show the found paths"});
        (
            json!({"type": "tool_use", "id": "toolu_standin", "name": "Bash", "input": {}}),
            json!({"type": "input_json_delta", "partial_json": call.to_string()}),
            "tool_use",
        )
    } else {
        let words = if tools { words() } else { "ok".to_owned() };
        (
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": words}),
            "end_turn",
        )
    };
    let usage = json!({"input_tokens": 1, "output_tokens": 1});
    let mut message = json!({"id": "msg_standin", "type": "message", "role": "assistant",
        "model": asked["model"], "stop_reason": null, "stop_sequence": null, "content": [],
        "usage": usage});
    if asked["stream"] != true {
        message["stop_reason"] = json!("end_turn");
        message["content"] = json!([{"type": "text", "text": "ok"}]);
        return ("application/json", message.to_string());
    }
    let mut events = String::new();
    for event in [
        json!({"type": "message_start", "message": message}),
        json!({"type": "content_block_start", "index": 0, "content_block": block}),
        json!({"type": "content_block_delta", "index": 0, "delta": delta}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "usage": usage,
            "delta": {"stop_reason": stop, "stop_sequence": null}}),
        json!({"type": "message_stop"}),
    ] {
        let kind = event["type"].as_str().unwrap();
        events += &format!("event: {kind}\ndata: {event}\n\n");
    }
    ("text/event-stream", events)
}

fn serve(stream: TcpStream) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let (mut line, mut length) = (String::new(), 0);
    stream.read_line(&mut line)?;
    loop {
        let mut header = String::new();
        stream.read_line(&mut header)?;
        let Some((name, value)) = header.split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    let asked = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let path = line.split(' ').nth(1).unwrap_or_default();
    let (status, (kind, text)) = if path.contains("count_tokens") {
        let count = r#"{"input_tokens":1}"#.to_owned();
        ("200 OK", ("application/json", count))
    } else if path.starts_with("/v1/messages") {
        ("200 OK", answer(&asked))
    } else {
        ("404 Not Found", ("application/json", "{}".to_owned()))
    };
    println!("stand-in: {} {status}", line.trim_end());
    write!(
        stream.get_mut(),
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{text}",
        text.len()
    )
}

#[test]
#[ignore = "needs the official Claude Code build; the probe's workflow runs it"]
fn long_paths_and_addresses_in_the_rows() {
    let vendor = std::env::var("ADE_CLAUDE").expect("ADE_CLAUDE is set by the workflow");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let service = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            thread::spawn(move || {
                if let Err(error) = serve(stream.unwrap()) {
                    println!("stand-in: a connection ended early: {error}");
                }
            });
        }
    });

    let mut core = Core::start("claude", Path::new(&vendor));
    let root = core.root.clone();
    let project = core.project("one");
    let folder = root.join(real_client::PROJECTS).join("one");
    fs::write(
        folder.join("found.txt"),
        format!("{FILE}\n{LONG}\n{SITE}\n"),
    )
    .unwrap();
    let run = root.join("run.sh");
    let client = root.join("bin/claude");
    // The made-up sign-in is set in the tab, as a person types it: `terminal.create` takes no
    // variable that chooses an account.
    let command = format!(
        "export CLAUDE_CODE_OAUTH_TOKEN=made-up-word\n\
         exec '{}' 'Where is the report?' --model sonnet --allowedTools Bash\n",
        client.display()
    );
    fs::write(&run, command).unwrap();

    // All tabs at once. The last two ask for every link that Claude Code can write.
    let mut scenes = Vec::new();
    for (name, cols, links) in [
        ("41", 41, None),
        ("100", 100, None),
        ("41-links", 41, Some("1")),
        ("100-links", 100, Some("1")),
    ] {
        let home = root.join(format!("home-{name}"));
        fs::create_dir(&home).unwrap();
        // The questions of a first start, answered beforehand.
        let mut state = json!({"hasCompletedOnboarding": true, "theme": "dark", "projects": {}});
        state["projects"][folder.to_str().unwrap()] = json!({"hasTrustDialogAccepted": true});
        fs::write(home.join(".claude.json"), state.to_string()).unwrap();
        let mut env = vec![
            json!({"name": "HOME", "value": home}),
            json!({"name": "ANTHROPIC_BASE_URL", "value": service}),
            json!({"name": "DISABLE_AUTOUPDATER", "value": "1"}),
            json!({"name": "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "value": "1"}),
        ];
        if let Some(links) = links {
            env.push(json!({"name": "FORCE_HYPERLINK", "value": links}));
        }
        let raw = root.join(format!("{name}.raw"));
        let args = json!({
            "cwd": {"kind": "project", "project_id": project},
            "size": {"cols": cols, "rows": 40},
            "env": env,
            "shell": {"program": "/usr/bin/script", "args": ["--quiet", "--flush", "--log-out", raw,
                "--command", format!("bash '{}'", run.display())]},
        });
        let id = core.write("terminal.create", args)["terminal"]["id"].clone();
        scenes.push((name, id, raw));
    }
    for (name, id, _) in &scenes {
        core.until(&format!("{name}: the answer is drawn"), |core| {
            core.screen(id).contains(END).then_some(())
        });
    }
    // What the client still draws after the last word.
    thread::sleep(Duration::from_secs(2));
    for (name, id, raw) in &scenes {
        println!("SCENE {name}\n{}\nEND {name}", core.screen(id));
        let bytes = STANDARD.encode(fs::read(raw).unwrap());
        for piece in bytes.as_bytes().chunks(160) {
            println!("RAW {name} {}", str::from_utf8(piece).unwrap());
        }
    }
}
