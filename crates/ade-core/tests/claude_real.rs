//! ADE-715: the official Claude Code through the real core. An agent whose account has reached its
//! usage limit goes on with the project's second account.
//!
//! Claude Code is the vendor's release, unchanged, and signs in with a made-up word. The service it
//! talks to is the stand-in below: `api.anthropic.com` on loopback, with a certificate that
//! `.github/workflows/claude-real.yml` makes for the run and lets only its own machine trust. So no
//! account, no sign-in and nothing to pay, and neither the client nor the core is told of another
//! address. The workflow checks the release's hash and runs these cases without a network, on
//! Linux. They are ignored in every other run.
//!
//! What the stand-in answers at a limit is what ADE-705 recorded: the client takes it for the
//! limit of its plan, ends the turn with `StopFailure` and shows the full window in its status line.
#![cfg(feature = "test-loopback")]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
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
use real_client::Core;

/// The one address that Claude Code asks, so all cases of a run share it. An account is known by
/// the made-up word it signs in with.
struct StandIn {
    /// The accounts whose limit is reached.
    limited: Mutex<Vec<String>>,
    /// The messages that each account was asked to answer, the last request only.
    asked: Mutex<HashMap<String, Value>>,
    reset: chrono::DateTime<Utc>,
}

struct Request {
    line: String,
    account: String,
    body: Value,
}

fn stand_in() -> &'static StandIn {
    static STAND_IN: OnceLock<StandIn> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let stand_in = STAND_IN.get_or_init(|| StandIn {
        limited: Mutex::default(),
        asked: Mutex::default(),
        reset: Utc::now() + TimeDelta::hours(3),
    });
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
            "content-encoding" => packed = value == "gzip",
            "authorization" => account = value.trim_start_matches("Bearer ").to_owned(),
            "transfer-encoding" => println!("stand-in: a body without a length: {value}"),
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
    Ok(Request {
        line: line.trim_end().to_owned(),
        account,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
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
    fn limit(&self, account: &str) {
        self.limited.lock().unwrap().push(account.to_owned());
    }

    fn is_limited(&self, account: &str) -> bool {
        let limited = self.limited.lock().unwrap();
        limited.iter().any(|one| one == account)
    }

    /// What the account was last asked, as text.
    fn asked(&self, account: &str) -> Option<String> {
        let asked = self.asked.lock().unwrap();
        asked.get(account).map(Value::to_string)
    }

    fn serve(&self, stream: TcpStream, config: Arc<ServerConfig>) -> std::io::Result<()> {
        let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut stream = BufReader::new(StreamOwned::new(connection, stream));
        let request = read_request(&mut stream);
        let host = format!("{:?}", stream.get_ref().conn.server_name());
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                println!("stand-in: a connection for {host} ended early: {error}");
                return Ok(());
            }
        };
        let answer = self.answers(&request);
        println!(
            "stand-in: {host} {} from {:?}: {}",
            request.line,
            request.account,
            answer.lines().next().unwrap_or_default()
        );
        let tls = stream.get_mut();
        tls.write_all(answer.as_bytes())?;
        tls.conn.send_close_notify();
        tls.flush()
    }

    fn answers(&self, request: &Request) -> String {
        let limited = self.is_limited(&request.account);
        let path = request.line.split(' ').nth(1).unwrap_or_default();
        let path = path.split('?').next().unwrap_or_default();
        match path {
            "/api/oauth/usage" => {
                let window = |used: u8, days: i64| {
                    let reset = self.reset + TimeDelta::days(days);
                    json!({"utilization": used,
                        "resets_at": reset.to_rfc3339_opts(SecondsFormat::Secs, true)})
                };
                let body = json!({
                    "five_hour": window(if limited { 100 } else { 10 }, 0),
                    "seven_day": window(20, 5), "seven_day_oauth_apps": null,
                    "seven_day_opus": null, "seven_day_sonnet": null,
                    "extra_usage": {"is_enabled": false, "monthly_limit": null,
                        "used_credits": null, "utilization": null},
                });
                answer("200 OK", &[], "application/json", &body.to_string())
            }
            "/api/hello" => answer("200 OK", &[], "application/json", "{}"),
            "/api/oauth/profile" => {
                let body = json!({
                    "account": {"uuid": "00000000-0000-4000-8000-000000000001",
                        "full_name": "Stand-in", "display_name": "Stand-in",
                        "email": "owner@example.invalid",
                        "has_claude_max": true, "has_claude_pro": false,
                        "created_at": "2026-01-01T00:00:00Z"},
                    "organization": {"uuid": "00000000-0000-4000-8000-000000000002",
                        "name": "Stand-in", "organization_type": "claude_max",
                        "billing_type": "stripe_subscription",
                        "rate_limit_tier": "default_claude_max_5x",
                        "has_extra_usage_enabled": false, "subscription_status": "active"},
                });
                answer("200 OK", &[], "application/json", &body.to_string())
            }
            "/v1/messages/count_tokens" => {
                answer("200 OK", &[], "application/json", r#"{"input_tokens":1}"#)
            }
            "/v1/messages" => {
                let messages = request.body["messages"].clone();
                let mut asked = self.asked.lock().unwrap();
                asked.insert(request.account.clone(), messages);
                drop(asked);
                if limited {
                    self.refusal()
                } else {
                    self.words(&request.body)
                }
            }
            _ => answer("404 Not Found", &[], "application/json", "{}"),
        }
    }

    /// What the service says about the windows of a subscription.
    fn plan(&self, status: &str) -> Vec<(String, String)> {
        let reset = self.reset.timestamp();
        let week = (reset + 5 * 86_400).to_string();
        let reset = reset.to_string();
        let used = if status == "rejected" { "1.0" } else { "0.1" };
        [
            ("status", status),
            ("reset", &reset),
            ("representative-claim", "five_hour"),
            ("5h-status", status),
            ("5h-reset", &reset),
            ("5h-utilization", used),
            ("7d-status", "allowed"),
            ("7d-reset", &week),
            ("7d-utilization", "0.2"),
            ("fallback-percentage", "0.5"),
            ("overage-status", "rejected"),
            ("overage-disabled-reason", "org_level_disabled"),
        ]
        .map(|(name, value)| {
            let name = format!("anthropic-ratelimit-unified-{name}");
            (name, value.to_owned())
        })
        .into()
    }

    fn refusal(&self) -> String {
        let mut headers = self.plan("rejected");
        let wait = (self.reset - Utc::now()).num_seconds();
        headers.push(("retry-after".into(), wait.to_string()));
        headers.push(("request-id".into(), "req_standin".into()));
        let body = json!({"type": "error", "request_id": "req_standin", "error": {
            "type": "rate_limit_error",
            "message": "This request would exceed your account's rate limit. Please try again later.",
        }});
        let status = "429 Too Many Requests";
        answer(status, &headers, "application/json", &body.to_string())
    }

    /// The model's answer, always the same.
    fn words(&self, asked: &Value) -> String {
        let usage = json!({"input_tokens": 1, "output_tokens": 1});
        let mut message = json!({"id": "msg_standin", "type": "message", "role": "assistant",
            "model": asked["model"], "stop_reason": null, "stop_sequence": null,
            "content": [], "usage": usage});
        let headers = self.plan("allowed");
        if asked["stream"] != true {
            message["stop_reason"] = json!("end_turn");
            message["content"] = json!([{"type": "text", "text": "ok"}]);
            return answer("200 OK", &headers, "application/json", &message.to_string());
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
        answer("200 OK", &headers, "text/event-stream", &events)
    }
}

/// What a made-up sign-in holds. The client says that limits are there for the first form, and never
/// asks for them, so the probe finds the form that makes it ask.
#[derive(Clone, Copy, Debug)]
enum Form {
    /// As ADE-705 recorded the limits of a session with it.
    Recorded,
    /// With every scope that the vendor's documents name.
    Scopes,
    /// The same, and the account that a sign-in writes beside it.
    Account,
}

fn sign_in(home: &Path, word: &str, form: Form) {
    let mut scopes = vec!["user:inference", "user:profile"];
    if !matches!(form, Form::Recorded) {
        scopes.push("user:sessions:claude_code");
    }
    let expires = (Utc::now() + TimeDelta::days(1)).timestamp_millis();
    let mut sign_in = json!({"claudeAiOauth": {"accessToken": word, "refreshToken": word,
        "expiresAt": expires, "scopes": scopes,
        "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}});
    // The questions of a first start, answered beforehand.
    let mut state = json!({"hasCompletedOnboarding": true, "theme": "dark"});
    if matches!(form, Form::Account) {
        let organization = "00000000-0000-4000-8000-000000000002";
        sign_in["organizationUuid"] = json!(organization);
        state["oauthAccount"] = json!({
            "accountUuid": "00000000-0000-4000-8000-000000000001",
            "emailAddress": "owner@example.invalid", "displayName": "Stand-in",
            "organizationUuid": organization, "organizationName": "Stand-in",
            "organizationRole": "admin", "workspaceRole": null,
            "organizationType": "claude_max", "billingType": "stripe_subscription",
            "hasExtraUsageEnabled": false,
        });
    }
    fs::write(home.join(".credentials.json"), sign_in.to_string()).unwrap();
    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
}

/// Asks the client for its limits with the words and the environment of the core
/// (`accounts/claude_usage.rs`), and gives what it says of them.
fn asks(core: &Core, name: &str, form: Form, switch: bool, hold: Duration) -> Value {
    let folder = core.root.join("empty");
    let home = core.root.join(name);
    let log = core.root.join(format!("{name}.log"));
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&home).unwrap();
    sign_in(&home, name, form);
    let mut client = Command::new("timeout");
    client
        .arg("20")
        .arg(core.root.join("bin/claude"))
        .arg("--debug-file")
        .arg(&log)
        .args(["--safe-mode", "--setting-sources", "", "--settings"])
        .args([r#"{"disableAllHooks":true}"#, "--strict-mcp-config"])
        .args(["--tools", "", "--print", "--output-format", "stream-json"])
        .args(["--verbose", "--no-session-persistence"])
        .args(["--input-format", "stream-json"])
        .current_dir(&folder)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", core.root.join("home"))
        .env("LANG", "C.UTF-8")
        .env("CI", "1")
        .env("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1")
        .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        .env("CLAUDE_CONFIG_DIR", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if switch {
        client.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    }
    let mut child = client.spawn().unwrap();
    let request = json!({"type": "control_request", "request_id": "ade-usage",
        "request": {"subtype": "get_usage", "skip_behaviors": true}});
    let mut input = child.stdin.take().unwrap();
    // A client that ends before it reads has said why in its log.
    let _ = input.write_all(format!("{request}\n").as_bytes());
    thread::sleep(hold);
    drop(input);
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let limits = said
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["type"] == "control_response")
        .map_or(Value::Null, |event| {
            event["response"]["response"]["rate_limits"].clone()
        });
    println!("TRIAL {name}: {}, rate_limits {limits}", output.status);
    println!("{}", String::from_utf8_lossy(&output.stderr));
    let log = fs::read_to_string(log).unwrap_or_default();
    for line in log.lines().take(200) {
        println!("  {name}| {}", line.chars().take(400).collect::<String>());
    }
    limits
}

/// The first form of a sign-in with which the client gives its limits.
fn working_form(core: &Core) -> Form {
    let at_once = Duration::ZERO;
    let forms = [
        ("trial-recorded", Form::Recorded),
        ("trial-scopes", Form::Scopes),
        ("trial-account", Form::Account),
    ];
    let found = forms.map(|(name, form)| {
        let limits = asks(core, name, form, true, at_once);
        limits["five_hour"].is_object().then_some(form)
    });
    // The core asks in neither of these ways. They say why the forms fail.
    asks(core, "trial-traffic", Form::Account, false, at_once);
    let held = Duration::from_secs(4);
    asks(core, "trial-held", Form::Account, true, held);
    let form = found.into_iter().flatten().next();
    println!("FORM {form:?}");
    form.expect("the client gives its limits with one of these sign-ins")
}

/// An account that the core made and that signs in with `word`.
fn account(core: &mut Core, word: &str, form: Form) -> Value {
    let args = json!({"client": "claude_code", "label": word, "kind": "subscription",
        "overage": "none"});
    let account = core.write("account.create", args)["account"].clone();
    sign_in(
        Path::new(account["home"]["path"].as_str().unwrap()),
        word,
        form,
    );

    let args = json!({"account_id": account["id"]});
    let checked = core.read("account.check_sign_in", args.clone())["account"].clone();
    assert_eq!(checked["sign_in"]["state"], "signed_in", "{checked}");
    assert_eq!(checked["sign_in"]["method"], "claude.ai", "{checked}");
    let read = core.read("account.read_limits", args);
    if read["reading"]["verdict"] != "room" {
        println!("LIMITS {:#}", core.read("usage.limits", json!({})));
        panic!("{word}: the core has no reading with room: {read}");
    }
    account["id"].clone()
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_worker_at_its_limit_goes_on_with_the_second_account() {
    let vendor = std::env::var("ADE_CLAUDE").expect("ADE_CLAUDE is set by claude-real.yml");
    let service = stand_in();
    let mut core = Core::start("claude", Path::new(&vendor));
    let form = working_form(&core);
    let first = account(&mut core, "worker-first", form);
    let second = account(&mut core, "worker-second", form);
    let project = core.project("one");
    let allowed = [&first, &second].map(|id| json!({"account_id": id, "spend_cap": null}));
    let args = json!({"project_id": project, "auto_move": true, "allowed": allowed});
    core.read("account.project.set", args);

    let args = json!({"project_id": project, "role": {"key": "worker", "title": "Worker"},
        "client": "claude_code", "account_id": first, "cwd": {"kind": "project"},
        "control": {"set": "worker"}, "prompt": "Say hello"});
    let started = core.write("agent.start", args);
    let id = started["terminal"]["id"].clone();
    core.until("the first turn is over", |core| {
        let agent = core.tab(&id)["agent"].clone();
        (agent["session"]["verification"] == "verified" && agent["state"] == "waiting_input")
            .then_some(())
    });

    service.limit("worker-first");
    core.types(&id, "Go on");
    thread::sleep(Duration::from_secs(1));
    core.types(&id, "\r");
    let stopped = core.until("the turn has met the limit", |core| {
        let tab = core.tab(&id);
        let agent = &tab["agent"];
        (agent["state"] == "at_limit" && agent["limit"]["kind"] == "usage_limit").then_some(tab)
    });
    println!("AT THE LIMIT {stopped:#}\n{}", core.screen(&id));

    // The probe: does the agent move by itself, and what does the core say to a move by hand?
    // An idle client says so 60 s after its turn, so a shorter look would prove nothing.
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(75) {
        let tab = core.tab(&id);
        if tab["generation"] != stopped["generation"] {
            println!("MOVED after {:?}: {tab:#}", since.elapsed());
            println!("ASKED {:?}", service.asked("worker-second"));
            return;
        }
        thread::sleep(Duration::from_millis(500));
    }
    let tab = core.tab(&id);
    println!(
        "STANDS for {:?}: {tab:#}\n{}",
        since.elapsed(),
        core.screen(&id)
    );
    println!("ASKED THE SECOND {:?}", service.asked("worker-second"));
    let route = json!({"terminal_id": id, "expect_generation": tab["generation"],
        "to_account_id": second});
    println!(
        "PREVIEW {}",
        core.read("account.move.preview", route.clone())
    );
    let limits = core.read("account.read_limits", json!({"account_id": second}));
    println!("THE SECOND ACCOUNT {limits}");
    // Refused at this head: the call itself fails and names the reason.
    let moved = core.write("account.move", route);
    panic!("the worker stood at its limit, and only the move by hand was taken: {moved}");
}
