//! ADE-589: the official Codex through the real core. A session that began with full access goes on
//! with the rights a new session would get, and Codex's own record of the turn says so.
//!
//! Codex is the vendor's release, unchanged. Its model provider is the stand-in below, on loopback,
//! so there is no account, no sign-in and nothing to pay. `.github/workflows/codex-real.yml`
//! downloads the release, checks its hash and runs these cases without a network, on Linux. They
//! are ignored in every other run.
//!
//! Each case compares the resumed session with a new one under the same settings, so a default that
//! changes in Codex turns it red. The reviewer that Codex takes by itself with OpenAI's own provider
//! needs an account and is not among them.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

#[path = "fixtures/codex_attachments.rs"]
mod attachments;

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

/// Answers every message with the same words, over the Responses protocol. Returns its address.
fn model(reply: impl Fn(&str, &[u8]) -> Option<Value> + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let reply = Arc::new(reply);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let reply = Arc::clone(&reply);
            thread::spawn(move || answers(stream.unwrap(), &*reply));
        }
    });
    format!("http://{address}/v1")
}

/// One request of the client. A client that goes away in between is no failure of the case.
fn answers(mut stream: TcpStream, reply: impl FnOnce(&str, &[u8]) -> Option<Value>) -> Option<()> {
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
    let said = reply(&first, &body).unwrap_or_else(|| {
        json!({"type": "message", "role": "assistant", "id": "m1",
            "content": [{"type": "output_text", "text": "the stand-in's answer"}]})
    });
    let usage = json!({"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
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
struct Bench {
    core: Core,
    account: Value,
    home: PathBuf,
    provider: String,
}

/// One launch of the agent: its tab, its session and the rights of its turn.
struct Turn {
    started: Value,
    session: String,
    rights: Value,
}

impl Bench {
    fn start() -> Self {
        Self::with_provider(model(|_, _| None))
    }

    fn with_provider(provider: String) -> Self {
        let vendor = std::env::var("ADE_CODEX").expect("ADE_CODEX is set by codex-real.yml");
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
    fn own_settings(&self, own: &str) {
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

    /// Codex's own record of a session: the rights of each turn, and how many turns are over.
    fn record(&self, session: &str) -> (Vec<Value>, usize) {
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
        let (mut rights, mut over) = (Vec::new(), 0);
        // Codex may be in the middle of its last line.
        for row in text
            .lines()
            .filter_map(|row| serde_json::from_str::<Value>(row).ok())
        {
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
    fn turn(&mut self, started: Value, turns: usize) -> Turn {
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
    fn again(&mut self, last: &Turn, session: &str, turns: usize) -> Turn {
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

/// A role begins with full access, the person takes it back and has `own` in their settings. The
/// same session goes on with what a new one gets, and with every word of `held`.
fn goes_on_as_a_new_session_would(own: &str, held: &[&str]) {
    goes_on_after("", own, held);
}

/// The same for a session begun while the person had `before` in their settings.
fn goes_on_after(before: &str, own: &str, held: &[&str]) {
    let mut bench = Bench::start();
    bench.own_settings(before);
    let project = bench.core.project("one");
    let args = json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "codex", "account_id": bench.account, "prompt": "Begin",
        "profile": {"permission": "full"}});
    let started = bench.core.write("agent.start", args);
    let full = bench.turn(started, 1);
    assert_eq!(full.rights["approval_policy"], "never");
    assert_eq!(full.rights["sandbox_policy"]["type"], "danger-full-access");

    bench.own_settings(own);
    let resumed = bench.again(&full, "resume", 2);
    assert_eq!(resumed.session, full.session, "the same session");
    let new = bench.again(&resumed, "new", 1);
    assert_ne!(new.session, full.session, "another session");
    let mut expected = new.rights;
    if own.is_empty() {
        // With no sandbox settings of the person's a new session has the name of Codex's own
        // profile, and one whose launch says a word on the sandbox has the same rights without it.
        // The name decides nothing in a session. Codex shows it, gives it to commands in
        // `CODEX_PERMISSION_PROFILE` and finds the profile by it when a launch says nothing.
        assert_eq!(expected[NAME]["id"], ":workspace");
        expected[NAME] = Value::Null;
    }
    assert_eq!(resumed.rights, expected, "resumed and new");
    assert_ne!(resumed.rights, full.rights, "no full access is left");
    let said = resumed.rights.to_string();
    for word in held {
        assert!(said.contains(word), "{word}: {said}");
    }
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_person_with_no_settings_of_their_own_gets_what_codex_does_by_itself() {
    goes_on_as_a_new_session_would("", &["on-request", "workspace-write"]);
}

/// The folders and the network of the person's own sandbox come through too.
#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn the_persons_own_reviewer_and_workspace_come_through() {
    let own = "approval_policy = 'on-request'\napprovals_reviewer = 'auto_review'\n\
               sandbox_mode = 'workspace-write'\n[sandbox_workspace_write]\n\
               writable_roots = ['/var/made-up-folder']\nnetwork_access = true\n";
    let held = [
        "auto_review",
        "/var/made-up-folder",
        "\"network_access\":true",
    ];
    goes_on_as_a_new_session_would(own, &held);
}

/// Codex saves the folders in the session, so without a word on them it would go on writing there.
#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_folder_that_the_person_took_back_is_gone() {
    let sandbox = "sandbox_mode = 'workspace-write'\n[sandbox_workspace_write]\n";
    let before = format!("{sandbox}writable_roots = ['/var/made-up-folder']\n");
    goes_on_after(&before, sandbox, &["on-request", "workspace-write"]);
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_policy_with_parts_comes_through() {
    let own = "sandbox_mode = 'read-only'\napprovals_reviewer = 'user'\n\
               [approval_policy.granular]\nsandbox_approval = true\nrules = false\n\
               mcp_elicitations = true\n";
    goes_on_as_a_new_session_would(own, &["granular", "\"rules\":false", "read-only"]);
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_named_permission_profile_comes_through() {
    let own = "approval_policy = 'never'\ndefault_permissions = ':read-only'\n";
    goes_on_as_a_new_session_would(own, &["\"never\"", ":read-only"]);
}
