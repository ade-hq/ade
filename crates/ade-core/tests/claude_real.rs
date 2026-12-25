//! ADE-713, a probe that is never merged: does a person's own `Stop` hook still run and get heard
//! on Claude Code when ADE's hook asks for the open wait at the same `Stop`?
//!
//! Claude Code is the vendor's release, unchanged, and signs in with a made-up word. The service it
//! talks to is the stand-in below: `api.anthropic.com` on loopback, with a certificate that
//! `.github/workflows/claude-real.yml` makes for the run and lets only its own machine trust. What
//! the model is told is read in the requests that reach it.
#![cfg(all(feature = "test-loopback", unix))]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use chrono::{SecondsFormat, TimeDelta, Utc};
use flate2::read::GzDecoder;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::{Core, PROJECTS};

const ORGANIZATION: &str = "00000000-0000-4000-8000-000000000002";
const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
/// What the person's own check says.
const THEIRS: &str = "run the linter first";
/// How ADE's request begins (tasks.md 3.3).
const OURS: &str = "You have no open wait, so you will not hear your messages";
/// A turn is over when the model was asked nothing more for so long. The slow check takes 3 s.
const QUIET: Duration = Duration::from_secs(8);

/// One request of the conversation.
#[derive(Clone)]
struct Turn {
    at: Instant,
    messages: Vec<Value>,
}

/// The one address that Claude Code asks. An account is known by the made-up word it signs in with.
#[derive(Default)]
struct StandIn {
    turns: Mutex<HashMap<String, Vec<Turn>>>,
}

struct Request {
    path: String,
    account: String,
    body: Value,
}

fn stand_in() -> &'static StandIn {
    static STAND_IN: OnceLock<StandIn> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let stand_in = STAND_IN.get_or_init(StandIn::default);
    STARTED.get_or_init(|| {
        let files = PathBuf::from(std::env::var("ADE_STAND_IN").expect("set by claude-real.yml"));
        let read = |name: &str| fs::read(files.join(name)).unwrap();
        #[expect(deprecated, reason = "the provider that ADE itself is built with")]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(read("certificate.der"))],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(read("key.der"))),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:443").unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let config = config.clone();
                thread::spawn(move || {
                    // A client that goes away in between is no failure of the case.
                    if let Err(error) = stand_in.serve(stream.unwrap(), config) {
                        println!("stand-in: a connection ended early: {error}");
                    }
                });
            }
        });
    });
    stand_in
}

/// One request, whole. Claude Code compresses a long body on its way to this address.
fn read_request(stream: &mut impl BufRead) -> std::io::Result<Request> {
    let (mut line, mut length, mut packed) = (String::new(), 0, false);
    let mut account = String::new();
    stream.read_line(&mut line)?;
    loop {
        let mut header = String::new();
        stream.read_line(&mut header)?;
        let Some((name, value)) = header.split_once(':') else {
            break;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().unwrap_or(0),
            "content-encoding" if value == "gzip" => packed = true,
            "content-encoding" | "transfer-encoding" => {
                println!("stand-in: a body that it cannot read: {name} {value}");
            }
            "authorization" => account = value.trim_start_matches("Bearer ").to_owned(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    if packed {
        let mut whole = Vec::new();
        GzDecoder::new(&body[..]).read_to_end(&mut whole)?;
        body = whole;
    }
    let path = line.split(' ').nth(1).unwrap_or_default();
    Ok(Request {
        path: path.split('?').next().unwrap_or_default().to_owned(),
        account,
        body: serde_json::from_slice(&body).unwrap_or_default(),
    })
}

fn answer(status: &str, headers: &[(String, String)], kind: &str, body: &str) -> String {
    let mut text = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        text += &format!("{name}: {value}\r\n");
    }
    text + "\r\n" + body
}

impl StandIn {
    /// The requests of the account's conversation so far.
    fn turns(&self, account: &str) -> Vec<Turn> {
        let turns = self.turns.lock().unwrap();
        turns.get(account).cloned().unwrap_or_default()
    }

    fn serve(&self, stream: TcpStream, config: Arc<ServerConfig>) -> std::io::Result<()> {
        let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut stream = BufReader::new(StreamOwned::new(connection, stream));
        let request = read_request(&mut stream)?;
        let answer = self.answers(&request);
        let tls = stream.get_mut();
        tls.write_all(answer.as_bytes())?;
        tls.conn.send_close_notify();
        tls.flush()
    }

    fn answers(&self, request: &Request) -> String {
        let json = |body: Value| answer("200 OK", &[], "application/json", &body.to_string());
        let window = |used: u64, hours: i64| {
            let reset = Utc::now() + TimeDelta::hours(hours);
            json!({"utilization": used,
                "resets_at": reset.to_rfc3339_opts(SecondsFormat::Secs, true)})
        };
        match request.path.as_str() {
            "/api/hello" => json(json!({})),
            "/api/oauth/usage" => json(json!({
                "five_hour": window(10, 3), "seven_day": window(20, 100),
                "seven_day_oauth_apps": null, "seven_day_opus": null, "seven_day_sonnet": null,
                "extra_usage": {"is_enabled": false, "monthly_limit": null,
                    "used_credits": null, "utilization": null},
            })),
            "/api/oauth/profile" => json(json!({
                "account": {"uuid": ACCOUNT, "full_name": "Stand-in", "display_name": "Stand-in",
                    "email": "owner@example.invalid", "has_claude_max": true,
                    "has_claude_pro": false, "created_at": "2026-01-01T00:00:00Z"},
                "organization": {"uuid": ORGANIZATION, "name": "Stand-in",
                    "organization_type": "claude_max", "billing_type": "stripe_subscription",
                    "rate_limit_tier": "default_claude_max_5x",
                    "has_extra_usage_enabled": false, "subscription_status": "active"},
            })),
            "/v1/messages/count_tokens" => json(json!({"input_tokens": 1})),
            "/v1/messages" => {
                let body = &request.body;
                let tools = body["tools"].as_array().map_or(0, Vec::len);
                println!(
                    "stand-in: {} asks {} with {tools} tools and {} messages",
                    request.account,
                    body["model"],
                    body["messages"].as_array().map_or(0, Vec::len),
                );
                // The client's own small questions, a title for one, carry no tools.
                if tools > 0 {
                    let turn = Turn {
                        at: Instant::now(),
                        messages: body["messages"].as_array().cloned().unwrap_or_default(),
                    };
                    let mut turns = self.turns.lock().unwrap();
                    turns.entry(request.account.clone()).or_default().push(turn);
                }
                words(body)
            }
            _ => answer("404 Not Found", &[], "application/json", "{}"),
        }
    }
}

/// The model's answer, always the same.
fn words(asked: &Value) -> String {
    let usage = json!({"input_tokens": 1, "output_tokens": 1});
    let mut message = json!({"id": "msg_standin", "type": "message", "role": "assistant",
        "model": asked["model"], "stop_reason": null, "stop_sequence": null,
        "content": [], "usage": usage});
    if asked["stream"] != true {
        message["stop_reason"] = json!("end_turn");
        message["content"] = json!([{"type": "text", "text": "ok"}]);
        return answer("200 OK", &[], "application/json", &message.to_string());
    }
    let mut events = String::new();
    for event in [
        json!({"type": "message_start", "message": message}),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "ok"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "usage": usage,
            "delta": {"stop_reason": "end_turn", "stop_sequence": null}}),
        json!({"type": "message_stop"}),
    ] {
        let kind = event["type"].as_str().unwrap();
        events += &format!("event: {kind}\ndata: {event}\n\n");
    }
    answer("200 OK", &[], "text/event-stream", &events)
}

/// An account that is signed in with `word`: its id and its home.
fn account(core: &mut Core, word: &str) -> (Value, PathBuf) {
    let args = json!({"client": "claude_code", "label": word, "kind": "subscription",
        "overage": "none"});
    let account = core.write("account.create", args)["account"].clone();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    let expires = (Utc::now() + TimeDelta::days(1)).timestamp_millis();
    let sign_in = json!({"organizationUuid": ORGANIZATION, "claudeAiOauth": {
        "accessToken": word, "refreshToken": format!("{word}~0"), "expiresAt": expires,
        "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
        "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}});
    fs::write(home.join(".credentials.json"), sign_in.to_string()).unwrap();
    // The questions of a first start, answered beforehand.
    let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "oauthAccount": {
        "accountUuid": ACCOUNT, "emailAddress": "owner@example.invalid",
        "displayName": "Stand-in", "organizationUuid": ORGANIZATION,
        "organizationName": "Stand-in", "organizationRole": "admin", "workspaceRole": null,
        "organizationType": "claude_max", "billingType": "stripe_subscription",
        "hasExtraUsageEnabled": false,
    }});
    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    let id = account["id"].clone();
    let checked = core.read("account.check_sign_in", json!({"account_id": id}));
    println!("SIGN-IN {word}: {}", checked["account"]["sign_in"]);
    (id, home)
}

/// Where the person has their hook.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// `.claude/settings.json` of the project.
    Project,
    /// `settings.json` of the account's folder.
    Account,
}

/// What the person's hook does at the first `Stop` of a turn.
#[derive(Clone, Copy, Debug)]
enum Check {
    /// It blocks after so many seconds.
    Blocks(u64),
    Passes,
}

/// The person's hook in the form that the vendor advises: it leaves at once when
/// `stop_hook_active` is true. It writes down when it ran and when it spoke.
fn hook(settings: &Path, script: &Path, log: &Path, check: Check) {
    let speaks = match check {
        Check::Blocks(slow) => format!(
            "sleep {slow}\necho \"spoke $(date +%s%3N)\" >> '{}'\n\
             jq -n '{{decision: \"block\", reason: \"{THEIRS}\"}}'\n",
            log.display()
        ),
        Check::Passes => String::new(),
    };
    let text = format!(
        "#!/bin/bash\nINPUT=$(cat)\nACTIVE=$(echo \"$INPUT\" | jq -r '.stop_hook_active')\n\
         echo \"ran $(date +%s%3N) $ACTIVE\" >> '{}'\n\
         if [ \"$ACTIVE\" = \"true\" ]; then\n  exit 0\nfi\n{speaks}exit 0\n",
        log.display()
    );
    fs::write(script, text).unwrap();
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    let kept = fs::read(settings).ok();
    let mut whole: Value = kept.map_or_else(
        || json!({}),
        |kept| serde_json::from_slice(&kept).expect("settings that ADE wrote"),
    );
    println!("SETTINGS before the person's hook: {whole}");
    whole["hooks"]["Stop"] = json!([{"hooks": [{"type": "command", "command": script}]}]);
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(settings, whole.to_string()).unwrap();
}

/// What came after the model's last answer.
fn news(turn: &Turn) -> String {
    let is_answer = |message: &Value| message["role"] == "assistant";
    let from = turn.messages.iter().rposition(is_answer);
    json!(turn.messages[from.map_or(0, |at| at + 1)..]).to_string()
}

/// The client's own record of its hooks at each `Stop`.
fn records(home: &Path) {
    let Ok(projects) = fs::read_dir(home.join("projects")) else {
        return println!("RECORD none");
    };
    for folder in projects.flatten() {
        for file in fs::read_dir(folder.path()).unwrap().flatten() {
            let text = fs::read_to_string(file.path()).unwrap_or_default();
            for line in text
                .lines()
                .filter(|line| line.contains("stop_hook_summary"))
            {
                println!("RECORD {}", line.chars().take(1500).collect::<String>());
            }
        }
    }
}

/// One turn of a role with the person's hook in `place`. `asks`: whether the role is one that ADE
/// asks for its open wait, else it is the single agent of a project.
fn scene(word: &str, place: Place, check: Check, asks: bool) {
    let version = std::env::var("VERSION").unwrap_or_default();
    let vendor = std::env::var("ADE_CLAUDE").expect("ADE_CLAUDE is set by claude-real.yml");
    let service = stand_in();
    let mut core = Core::start("claude", Path::new(&vendor));
    let (account, home) = account(&mut core, word);
    let project = core.project(word);
    let settings = match place {
        Place::Project => core
            .root
            .join(PROJECTS)
            .join(word)
            .join(".claude/settings.json"),
        Place::Account => home.join("settings.json"),
    };
    let log = core.root.join("check.log");
    hook(&settings, &core.root.join("check.sh"), &log, check);

    let mut args = json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "claude_code", "account_id": account, "cwd": {"kind": "project"},
        "prompt": "Say hello"});
    if asks {
        let mode = json!({"project_id": project, "mode": "team"});
        core.read("project.set_agent_mode", mode);
        let allowed = json!({"project_id": project, "auto_move": false,
            "allowed": [{"account_id": account, "spend_cap": null}]});
        core.read("account.project.set", allowed);
        args["role"] = json!({"key": "worker", "title": "Worker"});
        args["control"] = json!({"set": "worker"});
    }
    let since = Instant::now();
    let started = core.write("agent.start", args);
    let id = started["terminal"]["id"].clone();
    core.until("the turn is over", |core| {
        let agent = core.tab(&id)["agent"].clone();
        let turns = service.turns(word);
        let quiet = turns.last().is_some_and(|turn| turn.at.elapsed() > QUIET);
        let rests =
            agent["session"]["verification"] == "verified" && agent["state"] == "waiting_input";
        (quiet && rests).then_some(())
    });

    let turns = service.turns(word);
    for (number, turn) in turns.iter().enumerate() {
        let news = news(turn);
        // The first request begins with the client's own long texts.
        let from = news.chars().count().saturating_sub(1800);
        println!(
            "REQUEST {number} of {word} after {:?}: {}",
            turn.at.duration_since(since),
            news.chars().skip(from).collect::<String>()
        );
    }
    records(&home);
    let log = fs::read_to_string(&log).unwrap_or_default();
    println!("CHECK of {word}:\n{log}\nSCREEN\n{}", core.screen(&id));

    let ran: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("ran "))
        .collect();
    let flags: Vec<_> = ran
        .iter()
        .filter_map(|line| line.split(' ').nth(2))
        .collect();
    let spoke = log
        .lines()
        .filter(|line| line.starts_with("spoke "))
        .count();
    let answered = |turn: &&Turn| turn.messages.iter().any(|one| one["role"] == "assistant");
    let next = turns.iter().find(answered).map(news).unwrap_or_default();
    let (theirs, ours) = (next.contains(THEIRS), next.contains(OURS));
    println!(
        "POINT {word}: Claude Code {version}, hook in {place:?}, {check:?}, ADE asks: {asks}. \
         The person's hook ran at {} stops with stop_hook_active {flags:?} and spoke {spoke} \
         times. The request after the first Stop has theirs: {theirs}, ours: {ours}. \
         Requests in all: {}",
        ran.len(),
        turns.len()
    );
    let blocks = matches!(check, Check::Blocks(_));
    assert_eq!(
        flags,
        ["false", "true"],
        "the person's hook runs at both stops"
    );
    assert_eq!(spoke, usize::from(blocks));
    assert_eq!((theirs, ours), (blocks, asks), "theirs and ours: {next}");
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn point_1_a_check_in_the_project() {
    scene("point-1", Place::Project, Check::Blocks(0), true);
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn point_2_a_check_in_the_accounts_folder() {
    scene("point-2", Place::Account, Check::Blocks(0), true);
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn point_3_a_check_where_ade_asks_for_nothing() {
    scene("point-3", Place::Project, Check::Blocks(0), false);
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn point_4_a_check_that_is_slower_by_3_s() {
    scene("point-4", Place::Project, Check::Blocks(3), true);
}

/// Beside the four points: ADE's question alone continues the turn. What is the person's hook told
/// at the next `Stop`?
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn point_5_a_check_that_let_the_first_stop_pass() {
    scene("point-5", Place::Project, Check::Passes, true);
}
