use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde_json::{Value, json};

use super::real_client::Core;

const TRUST: &str = "Trust all and continue";
/// The name Codex has for rights that it can choose again by name.
const NAME: &str = "active_permission_profile";
/// What Codex records for a turn of what it may do.
const RIGHTS: [&str; 5] = [
    "approval_policy",
    "approvals_reviewer",
    "sandbox_policy",
    "permission_profile",
    NAME,
];
// The service, account check and terminal lifecycle come from codex_real.rs.
// Only the scripted pressure replies vary the usage on the original Responses stream.
fn model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            thread::spawn(move || answers(stream.unwrap()));
        }
    });
    format!("http://{address}/v1")
}

/// One request of the client. A client that goes away in between is no failure of the case.
fn answers(mut stream: TcpStream) -> Option<()> {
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
    let prompt = request["input"]
        .as_array()
        .and_then(|entries| entries.iter().rev().find(|entry| entry["role"] == "user"))
        .and_then(|last| last["content"].as_array())
        .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
        .unwrap_or_default();
    let input = match prompt {
        "Pressure100000" => 100000,
        "Pressure210000" => 210000,
        "Pressure325000" => 325000,
        "Pressure420000" => 420000,
        _ => 1,
    };
    if input > 1 {
        println!("stand-in input={input}");
    }
    let said = json!({"type": "message", "role": "assistant", "id": "m1",
        "content": [{"type": "output_text", "text": "the stand-in's answer"}]});
    let usage = json!({"input_tokens": input, "output_tokens": 1, "total_tokens": input + 1,
        "input_tokens_details": null, "output_tokens_details": null});
    let mut answer =
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n"
            .to_owned();
    for event in [
        json!({"type": "response.created", "response": {"id": "r1"}}),
        json!({"type": "response.output_item.done", "item": said}),
        json!({"type": "response.completed", "response": {"id": "r1", "usage": usage}}),
    ] {
        let kind = event["type"].as_str()?;
        answer += &format!("event: {kind}\ndata: {event}\n\n");
    }
    stream.write_all(answer.as_bytes()).ok()
}

/// The core, a Codex account in it and the account's one agent.
pub(super) struct Bench {
    pub(super) core: Core,
    pub(super) account: Value,
    pub(super) home: PathBuf,
    provider: String,
}

/// One launch of the agent: its tab, its session and the rights of its turn.
pub(super) struct Turn {
    pub(super) started: Value,
    pub(super) session: String,
    pub(super) rights: Value,
}

impl Bench {
    pub(super) fn start() -> Self {
        let vendor = std::env::var("ADE_CODEX").expect("ADE_CODEX is set by codex-real.yml");
        let provider = model();
        let mut core = Core::start("codex", Path::new(&vendor));
        let args = json!({"client": "codex", "label": "Stand-in", "kind": "subscription"});
        let account = core.write("account.create", args)["account"].clone();
        let mut bench = Self {
            core,
            home: PathBuf::from(account["home"]["path"].as_str().unwrap()),
            account: account["id"].clone(),
            provider,
        };
        bench.own_settings("");
        // Without a sign-in an account starts only when its provider asks for none.
        let args = json!({"account_id": bench.account});
        let account = bench.core.read("account.check_sign_in", args)["account"].clone();
        assert_eq!(account["sign_in"]["state"], "unknown", "{account}");
        bench
    }

    /// The person writes `own` into their Codex settings, over what they had under the same names.
    /// What Codex keeps there itself stays.
    pub(super) fn own_settings(&self, own: &str) {
        let file = self.home.join("config.toml");
        let text = fs::read_to_string(&file).unwrap_or_default();
        let mut settings: toml::Table = toml::from_str(&text).unwrap();
        let provider = &self.provider;
        let stand_in = format!(
            "model = 'gpt-6-sol'\nmodel_provider = 'standin'\ncheck_for_update_on_startup = false\n\
             [model_providers.standin]\nname = 'standin'\nbase_url = '{provider}'\n\
             wire_api = 'responses'\nrequires_openai_auth = false\n"
        );
        for part in [&stand_in, own] {
            settings.extend(toml::from_str::<toml::Table>(part).unwrap());
        }
        fs::write(file, settings.to_string()).unwrap();
    }

    /// Codex's own record of this session, including usage and compaction rows.
    pub(super) fn rollout(&self, session: &str) -> Vec<Value> {
        let mut folders = vec![self.home.join("sessions")];
        let mut text = String::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path
                    .to_str()
                    .unwrap()
                    .ends_with(&format!("{session}.jsonl"))
                {
                    text = fs::read_to_string(path).unwrap();
                }
            }
        }

        // Codex may be in the middle of its last line.
        text.lines()
            .filter_map(|row| serde_json::from_str(row).ok())
            .collect()
    }

    /// The rights of each turn, and how many turns are over.
    fn record(&self, session: &str) -> (Vec<Value>, usize) {
        let (mut rights, mut over) = (Vec::new(), 0);
        for row in self.rollout(session) {
            let said = &row["payload"];
            if row["type"] == "turn_context" {
                let held = RIGHTS.map(|name| (name.to_owned(), said[name].clone()));
                rights.push(Value::Object(held.into_iter().collect()));
            } else if said["type"] == "task_complete" {
                over += 1;
            }
        }
        (rights, over)
    }

    /// Waits for the turn that a launch began with, as the `turns`th of its session.
    pub(super) fn turn(&mut self, started: Value, turns: usize) -> Turn {
        let id = started["terminal"]["id"].clone();
        // Codex asks once whether adehq's hooks may run. Until then no session is proven.
        let session = self.core.until("a session that can go on", |core| {
            if core.screen(&id).contains(TRUST) {
                core.types(&id, "2");
                thread::sleep(Duration::from_secs(1));
                let screen = core.screen(&id);
                if screen.lines().any(|line| {
                    line.trim_start()
                        .strip_prefix('›')
                        .is_some_and(|selected| selected.contains(TRUST))
                }) {
                    core.types(&id, "\r");
                }
            }
            let tab = core.tab(&id);
            assert_eq!(tab["state"], "running", "{tab}\n{}", core.screen(&id));
            let session = &tab["agent"]["session"];
            (session["verification"] == "verified" && session["resumable"] == true)
                .then(|| session["id"].as_str().unwrap().to_owned())
        });
        let mut rights = Vec::new();
        let mut over = 0;
        for _ in 0..150 {
            (rights, over) = self.record(&session);
            if over >= turns {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(over, turns, "{rights:?}\n{}", self.core.screen(&id));
        let rights = rights.pop().unwrap();
        println!(
            "{} of {session}: {rights}",
            started["terminal"]["generation"]
        );
        Turn {
            started,
            session,
            rights,
        }
    }

    /// Starts the agent again, as a role that works as the client.
    pub(super) fn again(&mut self, last: &Turn, session: &str, turns: usize) -> Turn {
        let role = &last.started["role"]["id"];
        let generation = &last.started["terminal"]["generation"];
        let stopped = json!({"role_id": role, "expect_generation": generation});
        self.core.write("agent.stop", stopped);
        let args = json!({"role_id": role, "expect_generation": generation, "session": session,
            "prompt": "Go on", "profile": {"permission": "default"}});
        let started = self.core.write("agent.relaunch", args);
        self.turn(started, turns)
    }
}
