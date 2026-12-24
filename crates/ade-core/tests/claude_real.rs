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
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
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
    /// How often the limits were given. Each answer carries its own number as the used percent, so
    /// that a number the client says can be traced to the answer it comes from.
    given: Mutex<u64>,
    /// The requests since the last look, of every account.
    seen: Mutex<Vec<String>>,
    /// The accounts that are not treated well.
    manners: Mutex<HashMap<String, Manner>>,
    /// How often each account's sign-in was renewed. Only the last renewal can be renewed again:
    /// "A refresh token works once, because the exchange replaces it", says the vendor.
    renewals: Mutex<HashMap<String, u64>>,
    /// The accounts whose first sign-in has run out.
    ran_out: Mutex<Vec<String>>,
    /// Whether every connection is dropped, as without a network.
    gone: AtomicBool,
    reset: chrono::DateTime<Utc>,
}

/// How the stand-in treats one account.
#[derive(Clone, Copy)]
struct Manner {
    /// The refusal that the question for the limits gets.
    refuses: Option<&'static str>,
    /// How long the answer to that question takes.
    limits_wait: Duration,
    /// How long a renewed sign-in is on its way. The old one is used up from the start.
    renewal_waits: Duration,
    renewal_fails: Option<Fails>,
}

/// How a renewal fails at once.
#[derive(Clone, Copy)]
enum Fails {
    /// The service says 500 and has taken nothing.
    Refused,
    /// The service has taken the word, and the connection drops before its answer.
    Dropped,
}

const WELL: Manner = Manner {
    refuses: None,
    limits_wait: Duration::ZERO,
    renewal_waits: Duration::ZERO,
    renewal_fails: None,
};

/// The word that renews a sign-in after that many renewals.
fn renewal(word: &str, number: u64) -> String {
    format!("{word}~{number}")
}

struct Request {
    line: String,
    account: String,
    /// The sign-in as it was shown, with the number of its renewal.
    shown: String,
    body: Value,
}

fn stand_in() -> &'static StandIn {
    static STAND_IN: OnceLock<StandIn> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let stand_in = STAND_IN.get_or_init(|| StandIn {
        limited: Mutex::default(),
        asked: Mutex::default(),
        given: Mutex::default(),
        seen: Mutex::default(),
        manners: Mutex::default(),
        renewals: Mutex::default(),
        ran_out: Mutex::default(),
        gone: AtomicBool::new(false),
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
                if stand_in.gone.load(Ordering::SeqCst) {
                    continue;
                }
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
    // A question for a renewal can come as a form.
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| {
        let text = String::from_utf8_lossy(&body);
        let fields = text.split('&').filter_map(|field| field.split_once('='));
        fields
            .map(|(name, value)| (name.to_owned(), json!(value.replace("%7E", "~"))))
            .collect()
    });
    if let Some(shown) = body["refresh_token"].as_str() {
        account = shown.to_owned();
    }
    let word = account.split('~').next().unwrap_or_default().to_owned();
    Ok(Request {
        line: line.trim_end().to_owned(),
        account: word,
        shown: account,
        body,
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

    fn treat(&self, account: &str, manner: Manner) {
        let mut manners = self.manners.lock().unwrap();
        manners.insert(account.to_owned(), manner);
    }

    fn manner(&self, account: &str) -> Manner {
        let manners = self.manners.lock().unwrap();
        manners.get(account).copied().unwrap_or(WELL)
    }

    /// How often the account's sign-in was renewed.
    fn renewed(&self, account: &str) -> u64 {
        let renewals = self.renewals.lock().unwrap();
        renewals.get(account).copied().unwrap_or_default()
    }

    /// Whether the service takes this sign-in: the last renewed one, or the first one until it
    /// runs out.
    fn takes(&self, request: &Request) -> bool {
        let number = self.renewed(&request.account);
        if number > 0 {
            return request.shown == renewal(&request.account, number);
        }
        let ran_out = self.ran_out.lock().unwrap();
        !ran_out.contains(&request.account)
    }

    /// Gives a new sign-in for the last one, and for no older one.
    fn renews(&self, request: &Request) -> String {
        let shown = request.body["refresh_token"].as_str().unwrap_or_default();
        let fails = self.manner(&request.account).renewal_fails;
        if matches!(fails, Some(Fails::Refused)) {
            let body = r#"{"error":"server_error"}"#;
            return answer("500 Internal Server Error", &[], "application/json", body);
        }
        let mut renewals = self.renewals.lock().unwrap();
        let number = renewals.entry(request.account.clone()).or_default();
        if shown != renewal(&request.account, *number) {
            println!("stand-in: {shown} is used up, {number} renewals before it");
            let body =
                r#"{"error":"invalid_grant","error_description":"Refresh token is used up"}"#;
            return answer("400 Bad Request", &[], "application/json", body);
        }
        *number += 1;
        if matches!(fails, Some(Fails::Dropped)) {
            return String::new();
        }
        let word = renewal(&request.account, *number);
        let body = json!({"token_type": "Bearer", "access_token": word, "refresh_token": word,
            "expires_in": 28_800,
            "scope": "user:inference user:profile user:sessions:claude_code",
            "account": {"uuid": "00000000-0000-4000-8000-000000000001",
                "email_address": "owner@example.invalid"},
            "organization": {"uuid": "00000000-0000-4000-8000-000000000002",
                "name": "Stand-in"}});
        answer("200 OK", &[], "application/json", &body.to_string())
    }

    /// Whether the sign-in in `home` is the one that the service still takes.
    fn holds(&self, home: &Path, word: &str) -> String {
        let renewals = self.renewals.lock().unwrap();
        let number = renewals.get(word).copied().unwrap_or_default();
        let saved = fs::read(home.join(".credentials.json")).unwrap_or_default();
        let saved: Value = serde_json::from_slice(&saved).unwrap_or(Value::Null);
        let held = &saved["claudeAiOauth"]["refreshToken"];
        let left = fs::read_dir(home).unwrap().map(|entry| {
            let name = entry.unwrap().file_name();
            name.to_string_lossy().into_owned()
        });
        let locks: Vec<_> = left.filter(|name| name.contains("lock")).collect();
        let whole = *held == renewal(word, number);
        format!(
            "{}, renewed {number} times, saved {held}, locks left {locks:?}",
            if whole { "WHOLE" } else { "LOST" }
        )
    }

    /// The requests since the last call.
    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().unwrap())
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
        let manner = self.manner(&request.account);
        if request.line.contains("/oauth/token") {
            thread::sleep(manner.renewal_waits);
        } else if request.line.contains("/api/oauth/usage") {
            thread::sleep(manner.limits_wait);
        }
        let tls = stream.get_mut();
        tls.write_all(answer.as_bytes())?;
        tls.conn.send_close_notify();
        tls.flush()
    }

    fn answers(&self, request: &Request) -> String {
        let limited = self.is_limited(&request.account);
        let path = request.line.split(' ').nth(1).unwrap_or_default();
        let path = path.split('?').next().unwrap_or_default();
        self.seen.lock().unwrap().push(path.to_owned());
        let open = path == "/api/hello" || path.ends_with("/oauth/token");
        if !open && !self.takes(request) {
            let body = r#"{"type":"error","error":{"type":"authentication_error","message":"OAuth token has expired."}}"#;
            return answer("401 Unauthorized", &[], "application/json", body);
        }
        match path {
            path if path.ends_with("/oauth/token") => self.renews(request),
            "/api/oauth/usage" => {
                if let Some(status) = self.manner(&request.account).refuses {
                    let body = r#"{"type":"error","error":{"type":"api_error","message":"No."}}"#;
                    return answer(status, &[], "application/json", body);
                }
                let number = {
                    let mut given = self.given.lock().unwrap();
                    *given += 1;
                    *given
                };
                let window = |used: u64, days: i64| {
                    let reset = self.reset + TimeDelta::days(days);
                    json!({"utilization": used,
                        "resets_at": reset.to_rfc3339_opts(SecondsFormat::Secs, true)})
                };
                let used = if limited { 100 } else { number };
                // The same as rows, which `/usage` gives on as they are.
                let row = |kind: &str, group: &str, used: u64, days: i64| {
                    let window = window(used, days);
                    json!({"kind": kind, "group": group, "percent": used,
                        "resets_at": window["resets_at"], "scope": null,
                        "severity": "normal", "is_active": days == 0})
                };
                let body = json!({
                    "five_hour": window(used, 0),
                    "seven_day": window(20, 5), "seven_day_oauth_apps": null,
                    "seven_day_opus": null, "seven_day_sonnet": null,
                    "limits": [row("session", "session", used, 0),
                        row("weekly_all", "weekly", 20, 5)],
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

/// A made-up sign-in with `word` that lasts so much longer, and the account that a real one writes
/// beside it.
fn sign_in(home: &Path, word: &str, lasts: TimeDelta) {
    let organization = "00000000-0000-4000-8000-000000000002";
    let expires = (Utc::now() + lasts).timestamp_millis();
    let sign_in = json!({"organizationUuid": organization, "claudeAiOauth": {
        "accessToken": word, "refreshToken": renewal(word, 0), "expiresAt": expires,
        "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
        "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}});
    // The questions of a first start, answered beforehand.
    let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "oauthAccount": {
        "accountUuid": "00000000-0000-4000-8000-000000000001",
        "emailAddress": "owner@example.invalid", "displayName": "Stand-in",
        "organizationUuid": organization, "organizationName": "Stand-in",
        "organizationRole": "admin", "workspaceRole": null,
        "organizationType": "claude_max", "billingType": "stripe_subscription",
        "hasExtraUsageEnabled": false,
    }});
    let mut ran_out = stand_in().ran_out.lock().unwrap();
    ran_out.retain(|one| one != word);
    if lasts < TimeDelta::zero() {
        ran_out.push(word.to_owned());
    }
    drop(ran_out);
    fs::create_dir_all(home).unwrap();
    fs::write(home.join(".credentials.json"), sign_in.to_string()).unwrap();
    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
}

/// The name under which Claude Code keeps the last limits it was given.
const KEPT: &str = "cachedUsageUtilization";
/// The switch that the core sets for its probe.
const SWITCH: &str = "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC";
/// The vendor's switches for the parts of it that a probe has to keep off.
const SINGLE: [&str; 3] = [
    "DISABLE_AUTOUPDATER",
    "DISABLE_TELEMETRY",
    "DISABLE_ERROR_REPORTING",
];

fn state(home: &Path) -> Value {
    let text = fs::read(home.join(".claude.json")).unwrap();
    serde_json::from_slice(&text).unwrap()
}

/// Makes the kept answer older, with every time in it. Gives how many times that were.
fn age(home: &Path, by: TimeDelta) -> usize {
    fn back(value: &mut Value, by: TimeDelta) -> usize {
        match value {
            Value::Array(items) => items.iter_mut().map(|item| back(item, by)).sum(),
            Value::Object(items) => items.values_mut().map(|item| back(item, by)).sum(),
            Value::Number(number) => {
                // Milliseconds of this century, and no percent.
                let Some(at) = number.as_i64().filter(|at| *at > 1_500_000_000_000) else {
                    return 0;
                };
                *value = json!(at - by.num_milliseconds());
                1
            }
            Value::String(text) => {
                let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) else {
                    return 0;
                };
                let at = at.with_timezone(&Utc) - by;
                *value = json!(at.to_rfc3339_opts(SecondsFormat::Millis, true));
                1
            }
            _ => 0,
        }
    }
    let mut whole = state(home);
    let times = back(&mut whole[KEPT], by);
    fs::write(home.join(".claude.json"), whole.to_string()).unwrap();
    times
}

/// What a look runs. The core runs all three for one reading, the sign-in first.
#[derive(Clone, Copy, Debug)]
enum Way {
    Status,
    Control,
    Command,
}

/// One look at the client's limits, with the words and the environment of the core
/// (`accounts/claude_usage.rs`) but for the `switches`. After `cut` the client is stopped as the
/// core stops it: asked to end, and killed 2 s later.
fn look(root: &Path, trial: &str, home: &Path, switches: &[&str], way: Way, cut: Duration) {
    let service = stand_in();
    let folder = root.join("empty");
    let log = root.join(format!("{trial}.log"));
    fs::create_dir_all(&folder).unwrap();
    let mut client = Command::new("timeout");
    client
        .args(["--signal=TERM", "--kill-after=2"])
        .arg(cut.as_secs().to_string())
        .arg(root.join("bin/claude"));
    if matches!(way, Way::Status) {
        client.args(["--safe-mode", "auth", "status"]);
    } else {
        client
            .arg("--debug-file")
            .arg(&log)
            .args(["--safe-mode", "--setting-sources", "", "--settings"])
            .args([r#"{"disableAllHooks":true}"#, "--strict-mcp-config"])
            .args(["--tools", "", "--print", "--output-format", "stream-json"])
            .args(["--verbose", "--no-session-persistence"]);
    }
    match way {
        Way::Status => {}
        Way::Control => {
            client.args(["--input-format", "stream-json"]);
        }
        Way::Command => {
            client.arg("/usage");
        }
    }
    client
        .current_dir(&folder)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", root.join("home"))
        .env("LANG", "C.UTF-8")
        .env("CI", "1")
        .env("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1")
        .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        .env("CLAUDE_CONFIG_DIR", home)
        .envs(switches.iter().map(|name| (name, "1")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let before = state(home)[KEPT].clone();
    service.seen();
    let since = Instant::now();
    let mut child = client.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    if matches!(way, Way::Control) {
        let request = json!({"type": "control_request", "request_id": "ade-usage",
            "request": {"subtype": "get_usage", "skip_behaviors": true}});
        // A client that ends before it reads has said why in its log.
        let _ = input.write_all(format!("{request}\n").as_bytes());
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let events = said
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    // The limits, and what the client answers besides them.
    let (limits, besides) = events.fold((Value::Null, Value::Null), |last, mut event| {
        let mut whole = if event["type"] == "control_response" {
            event["response"].take()
        } else {
            event["usage_report"].take()
        };
        if !whole.is_object() {
            return last;
        }
        let part = if whole["response"].is_object() {
            &mut whole["response"]
        } else {
            &mut whole
        };
        let limits = part["rate_limits"].take();
        (limits, whole)
    });
    let seen = service.seen();
    // In one piece, since two looks can run at once.
    let mut told = format!(
        "RESULT {trial}: {way:?}, {} after {:?}, now {}\n",
        output.status,
        since.elapsed(),
        Utc::now().timestamp_millis(),
    );
    if matches!(way, Way::Status) {
        let said = said.split_whitespace().collect::<String>();
        told += &format!("  the client {said}\n");
    } else {
        told += &format!("  the client {limits}\n");
        let besides = besides.to_string();
        let besides = besides.chars().take(900).collect::<String>();
        told += &format!("  besides    {besides}\n");
    }
    told += &format!(
        "  server     limits asked {}, renewed {}, a turn {}, all {seen:?}\n",
        seen.iter().any(|path| path == "/api/oauth/usage"),
        seen.iter().any(|path| path.ends_with("/oauth/token")),
        seen.iter().any(|path| path == "/v1/messages"),
    );
    told += &format!("  kept then  {before}\n");
    told += &format!("  kept now   {}\n", state(home)[KEPT]);
    let log = fs::read_to_string(log).unwrap_or_default();
    let telling = log.lines().filter(|line| {
        let line = line.to_lowercase();
        ["utiliz", "usage", "oauth", "token", "lock", "[error]"]
            .iter()
            .any(|word| line.contains(word))
    });
    for line in telling.take(24) {
        let line = line.chars().take(300).collect::<String>();
        told += &format!("  log        {line}\n");
    }
    let error = String::from_utf8_lossy(&output.stderr);
    told += &format!("  said       {}", error.trim());
    println!("{told}");
}

/// ADE-721: what becomes of a sign-in that has run out, as in an account that nobody has worked
/// with for a day, when the client is asked for its limits.
fn run_out(core: &mut Core) {
    let service = stand_in();
    let root = core.root.clone();
    let after = |seconds| Manner {
        renewal_waits: Duration::from_secs(seconds),
        ..WELL
    };
    let slow_limits = Manner {
        limits_wait: Duration::from_secs(8),
        ..WELL
    };
    let gone_by = TimeDelta::days(-1);
    let soon = Duration::from_secs(20);

    // Nobody is signed in: is that told apart from a sign-in that was lost?
    let home = root.join("signed-out");
    sign_in(&home, "signed-out", TimeDelta::days(1));
    fs::remove_file(home.join(".credentials.json")).unwrap();
    look(&root, "signed-out", &home, &SINGLE, Way::Control, soon);
    look(&root, "signed-out-then", &home, &SINGLE, Way::Status, soon);

    for (trial, way, switches, manner, cut) in [
        ("expired", Way::Control, &SINGLE[..], WELL, 20),
        ("expired-switch", Way::Control, &[SWITCH][..], WELL, 20),
        ("expired-status", Way::Status, &SINGLE[..], WELL, 20),
        // Slow, and nobody cuts the client off.
        ("patient", Way::Control, &SINGLE[..], after(12), 40),
        ("patient-status", Way::Status, &SINGLE[..], after(12), 40),
        // The answer comes between the request to end and the kill.
        ("grace", Way::Control, &SINGLE[..], after(4), 3),
        ("grace-status", Way::Status, &SINGLE[..], after(4), 3),
        // The answer comes when the client is gone.
        ("cut", Way::Control, &SINGLE[..], after(8), 3),
        ("cut-switch", Way::Control, &[SWITCH][..], after(8), 3),
        ("cut-status", Way::Status, &SINGLE[..], after(8), 3),
        // Renewed at once, and cut off while it waits for the limits.
        ("cut-limits", Way::Control, &SINGLE[..], slow_limits, 3),
    ] {
        let home = root.join(trial);
        sign_in(&home, trial, gone_by);
        service.treat(trial, manner);
        let cut = Duration::from_secs(cut);
        look(&root, trial, &home, switches, way, cut);
        println!("SIGN-IN {trial}: {}", service.holds(&home, trial));
        service.treat(trial, WELL);
        let next = format!("{trial}-next");
        look(&root, &next, &home, &SINGLE, Way::Control, soon);
        let held = service.holds(&home, trial);
        println!("SIGN-IN {next}: {held}");
        let then = format!("{trial}-then");
        look(&root, &then, &home, &SINGLE, Way::Status, soon);
        if held.starts_with("LOST") {
            let again = format!("{trial}-again");
            look(&root, &again, &home, &SINGLE, Way::Control, soon);
        }
    }

    // Two at once in one home.
    let home = root.join("both");
    sign_in(&home, "both", gone_by);
    service.treat("both", after(3));
    thread::scope(|scope| {
        for (trial, way) in [("both-status", Way::Status), ("both-control", Way::Control)] {
            let (root, home) = (&root, &home);
            let cut = Duration::from_secs(20);
            scope.spawn(move || look(root, trial, home, &SINGLE, way, cut));
        }
    });
    println!("SIGN-IN both: {}", service.holds(&home, "both"));

    // The core itself, which gives a whole reading 15 s, and half of what is left to its question.
    for (word, seconds) in [
        ("core-expired", 0),
        ("core-expired-9s", 9),
        ("core-expired-20s", 20),
    ] {
        let (id, home) = create(core, word);
        checked(core, &id);
        sign_in(&home, word, gone_by);
        service.treat(word, after(seconds));
        service.seen();
        let since = Instant::now();
        let read = core.read("account.read_limits", json!({"account_id": id}));
        println!("CORE {word}: after {:?}", since.elapsed());
        println!("  the core   {}", read["reading"]);
        println!("  server     {:?}", service.seen());
        println!("SIGN-IN {word}: {}", service.holds(&home, word));
        service.treat(word, WELL);
        let args = json!({"account_id": id});
        let account = core.read("account.check_sign_in", args)["account"].clone();
        println!("  after it   {}", account["sign_in"]);
        println!("SIGN-IN {word}-next: {}", service.holds(&home, word));
    }
}

/// ADE-721: a renewal that fails at once. What does the client say of the sign-in, and what does
/// `auth status` make of it afterwards?
fn fails_at_once(root: &Path) {
    let service = stand_in();
    let long = Duration::from_secs(60);
    let slow = Manner {
        renewal_waits: Duration::from_secs(12),
        ..WELL
    };
    let fails = |how| Manner {
        renewal_fails: Some(how),
        ..WELL
    };
    for (trial, how, then) in [
        ("refused-then-slow", Fails::Refused, slow),
        ("refused-then-well", Fails::Refused, WELL),
        ("refused-twice", Fails::Refused, fails(Fails::Refused)),
        ("dropped-then-well", Fails::Dropped, WELL),
    ] {
        let home = root.join(trial);
        sign_in(&home, trial, TimeDelta::days(-1));
        service.treat(trial, fails(how));
        look(root, trial, &home, &SINGLE, Way::Control, long);
        println!("SIGN-IN {trial}: {}", service.holds(&home, trial));
        service.treat(trial, then);
        for (after, way) in [("status", Way::Status), ("next", Way::Control)] {
            let name = format!("{trial}-{after}");
            look(root, &name, &home, &SINGLE, way, long);
            println!("SIGN-IN {name}: {}", service.holds(&home, trial));
        }
        service.treat(trial, WELL);
    }
}

/// The processes whose `file` in `/proc` has these words in it.
fn processes(file: &str, words: &str) -> Vec<u32> {
    let found = fs::read_dir("/proc").unwrap().filter_map(|entry| {
        let pid = entry.unwrap().file_name().to_str()?.parse::<u32>().ok()?;
        let text = fs::read(format!("/proc/{pid}/{file}")).ok()?;
        String::from_utf8_lossy(&text)
            .contains(words)
            .then_some(pid)
    });
    found.collect()
}

fn signal(name: &str, pid: u32) {
    let mut kill = Command::new("kill");
    let status = kill.arg(format!("-{name}")).arg(pid.to_string()).status();
    println!("  {name} to {pid}: {status:?}");
}

/// Stops the core as its unit does (`KillMode=mixed`): the signal goes to the core alone, and what
/// it leaves behind is killed when it has ended.
fn stops_like_the_unit(core: u32, word: &str, home: &Path) {
    let since = Instant::now();
    while stand_in().renewed(word) == 0 {
        assert!(since.elapsed() < Duration::from_secs(20), "nothing renews");
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(500));
    let since = Instant::now();
    signal("TERM", core);
    let lives = || {
        let stat = fs::read_to_string(format!("/proc/{core}/stat")).unwrap_or_default();
        let state = stat.rsplit(')').next().unwrap_or_default().trim_start();
        !state.is_empty() && !state.starts_with('Z')
    };
    while lives() {
        let limit = Duration::from_secs(45);
        assert!(since.elapsed() < limit, "past the unit's TimeoutStopSec");
        thread::sleep(Duration::from_millis(20));
    }
    println!("CORE {word}: ended {:?} after the signal", since.elapsed());
    for client in processes(
        "environ",
        &format!("CLAUDE_CONFIG_DIR={}\0", home.display()),
    ) {
        signal("KILL", client);
    }
}

/// ADE-721: the core is stopped, as at each update, while a client renews the sign-in for it. The
/// same renewal with a core that goes on shows what the stop alone does.
fn stopped(vendor: &Path) {
    let service = stand_in();
    let slow = Manner {
        renewal_waits: Duration::from_secs(7),
        ..WELL
    };
    for (word, stops) in [("core-goes-on", false), ("core-stopped", true)] {
        let mut core = Core::start("claude", vendor);
        let root = core.root.clone();
        let (id, home) = create(&mut core, word);
        checked(&mut core, &id);
        sign_in(&home, word, TimeDelta::days(-1));
        service.treat(word, slow);
        let started = format!("--service\0--test-loopback\0{}", root.display());
        let found = processes("cmdline", &started);
        let [pid] = found[..] else {
            panic!("one core belongs to {}: {found:?}", root.display());
        };
        let since = Instant::now();
        let read = thread::scope(|scope| {
            let home = &home;
            if stops {
                scope.spawn(move || stops_like_the_unit(pid, word, home));
            }
            // A core that ends takes the connection with it.
            let ask = || core.read("account.read_limits", json!({"account_id": id}));
            panic::catch_unwind(AssertUnwindSafe(ask))
        });
        match read {
            Ok(read) => println!(
                "CORE {word}: {} after {:?}",
                read["reading"],
                since.elapsed()
            ),
            Err(_) => println!("CORE {word}: gone after {:?}", since.elapsed()),
        }
        // Until the renewed sign-in would have come.
        thread::sleep(Duration::from_secs(9).saturating_sub(since.elapsed()));
        println!("SIGN-IN {word}: {}", service.holds(&home, word));
        service.treat(word, WELL);
        let soon = Duration::from_secs(20);
        for (after, way) in [("next", Way::Control), ("then", Way::Status)] {
            let trial = format!("{word}-{after}");
            look(&root, &trial, &home, &SINGLE, way, soon);
            println!("SIGN-IN {trial}: {}", service.holds(&home, word));
        }
    }
}

/// A project of a team, which may use these accounts and moves nobody by itself unless told to.
fn team(core: &mut Core, name: &str, accounts: &[&Value], auto_move: bool) -> Value {
    let project = core.project(name);
    let args = json!({"project_id": project, "mode": "team"});
    let changed = core.read("project.set_agent_mode", args);
    assert_eq!(changed["project"]["agent_mode"], "team", "{changed}");
    let allowed: Vec<_> = accounts
        .iter()
        .map(|id| json!({"account_id": id, "spend_cap": null}))
        .collect();
    let args = json!({"project_id": project, "auto_move": auto_move, "allowed": allowed});
    core.read("account.project.set", args);
    project
}

/// ADE-721: a role starts in a folder where the client is still renewing the sign-in for a look at
/// the limits. In another folder the renewal never comes, which shows when the client gives it up.
fn meanwhile(core: &mut Core) {
    let service = stand_in();
    let root = core.root.clone();
    let after = |seconds| Manner {
        renewal_waits: Duration::from_secs(seconds),
        ..WELL
    };
    let gone_by = TimeDelta::days(-1);
    let (id, home) = create(core, "start");
    let project = team(core, "meanwhile", &[&id], false);
    // The core has just checked the sign-in and read the limits, so the start asks for neither.
    let soon = Duration::from_secs(20);
    look(&root, "start-first", &home, &SINGLE, Way::Control, soon);
    checked(core, &id);
    let read = core.read("account.read_limits", json!({"account_id": id}));
    assert_eq!(read["reading"]["verdict"], "room", "{read}");
    sign_in(&home, "start", gone_by);
    service.treat("start", after(25));
    let silent = root.join("silent");
    sign_in(&silent, "silent", gone_by);
    service.treat("silent", after(400));
    thread::scope(|scope| {
        let (root, home, silent) = (&root, &home, &silent);
        let far = Duration::from_secs(240);
        scope.spawn(move || look(root, "silent", silent, &SINGLE, Way::Control, far));
        scope.spawn(move || look(root, "start-asked", home, &SINGLE, Way::Control, far));
        thread::sleep(Duration::from_secs(2));
        let args = json!({"project_id": project, "role": {"key": "worker", "title": "Worker"},
            "client": "claude_code", "account_id": id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}, "prompt": "Say hello"});
        let started = core.write("agent.start", args);
        let terminal = started["terminal"]["id"].clone();
        println!("ROLE started, {}", service.holds(home, "start"));
        let since = Instant::now();
        let mut last = Value::Null;
        while since.elapsed() < Duration::from_secs(60) {
            let tab = core.tab(&terminal);
            let now = json!([tab["state"], tab["agent"]["state"]]);
            if now != last {
                println!("ROLE after {:?}: {now}", since.elapsed());
                last = now;
            }
            thread::sleep(Duration::from_millis(500));
        }
        println!("ROLE'S SCREEN\n{}", core.screen(&terminal));
        println!("SIGN-IN start: {}", service.holds(home, "start"));
    });
    println!("SIGN-IN silent: {}", service.holds(&silent, "silent"));
}

/// ADE-721: what the client says when the server does not give the limits.
fn refused(root: &Path) {
    let service = stand_in();
    let refuses = |status| Manner {
        refuses: Some(status),
        ..WELL
    };
    let (busy, broken) = ("429 Too Many Requests", "500 Internal Server Error");
    let silent = Manner {
        limits_wait: Duration::from_secs(12),
        ..WELL
    };
    let day = TimeDelta::days(1);
    let (hours, minutes) = (Some(TimeDelta::hours(2)), Some(TimeDelta::minutes(45)));
    // The core's own time for its question, when the sign-in was checked at once.
    let cut = Duration::from_secs(7);
    let (asked, usage) = (Way::Control, Way::Command);
    for (trial, way, manner, by) in [
        ("busy-none", asked, Some(refuses(busy)), None),
        ("busy-45m", asked, Some(refuses(busy)), minutes),
        ("busy-2h", asked, Some(refuses(busy)), hours),
        ("broken-45m", asked, Some(refuses(broken)), minutes),
        ("broken-2h", asked, Some(refuses(broken)), hours),
        ("silent-45m", asked, Some(silent), minutes),
        ("gone-45m", asked, None, minutes),
        ("gone-2h", asked, None, hours),
        ("usage-well", usage, Some(WELL), hours),
        ("usage-busy-45m", usage, Some(refuses(busy)), minutes),
    ] {
        let home = root.join(trial);
        sign_in(&home, trial, day);
        if let Some(by) = by {
            // A look that the server answers leaves the answer in the home.
            let first = format!("{trial}-first");
            look(root, &first, &home, &SINGLE, Way::Control, cut);
            println!("AGED {trial}: {} times by {by}", age(&home, by));
        }
        service.treat(trial, manner.unwrap_or(WELL));
        service.gone.store(manner.is_none(), Ordering::SeqCst);
        look(root, trial, &home, &SINGLE, way, cut);
        service.gone.store(false, Ordering::SeqCst);
        service.treat(trial, WELL);
        // Does it ask again at once, now that the server answers?
        let next = format!("{trial}-next");
        look(root, &next, &home, &SINGLE, Way::Control, cut);
    }
}

/// An account that the core made and that signs in with `word`: its id and its home.
fn create(core: &mut Core, word: &str) -> (Value, PathBuf) {
    let args = json!({"client": "claude_code", "label": word, "kind": "subscription",
        "overage": "none"});
    let account = core.write("account.create", args)["account"].clone();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    sign_in(&home, word, TimeDelta::days(1));
    (account["id"].clone(), home)
}

fn checked(core: &mut Core, id: &Value) {
    let args = json!({"account_id": id});
    let account = core.read("account.check_sign_in", args)["account"].clone();
    assert_eq!(account["sign_in"]["state"], "signed_in", "{account}");
    assert_eq!(account["sign_in"]["method"], "claude.ai", "{account}");
}

/// An account whose limits the core has read. Until ADE-721 its probe says them only from the
/// client's kept answer, so the client gets one first.
fn account(core: &mut Core, word: &str) -> Value {
    let (id, home) = create(core, word);
    let cut = Duration::from_secs(20);
    look(&core.root, word, &home, &SINGLE, Way::Control, cut);
    checked(core, &id);
    let read = core.read("account.read_limits", json!({"account_id": id}));
    if read["reading"]["verdict"] != "room" {
        println!("LIMITS {:#}", core.read("usage.limits", json!({})));
        panic!("{word}: the core has no reading with room: {read}");
    }
    id
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_worker_at_its_limit_goes_on_with_the_second_account() {
    let vendor = std::env::var("ADE_CLAUDE").expect("ADE_CLAUDE is set by claude-real.yml");
    let service = stand_in();
    let mut core = Core::start("claude", Path::new(&vendor));
    fails_at_once(&core.root);
    println!("TRIALS OVER");
    // The scenes below have been read (run 51659383421).
    if std::env::var_os("ADE_STAND_ALL").is_none() {
        return;
    }
    stopped(Path::new(&vendor));
    meanwhile(&mut core);
    run_out(&mut core);
    refused(&core.root);
    println!("TRIALS OVER");
    let first = account(&mut core, "worker-first");
    let second = account(&mut core, "worker-second");
    let project = team(&mut core, "one", &[&first, &second], true);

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
