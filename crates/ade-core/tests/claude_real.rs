//! The official Claude Code through the real core. ADE-721: the core asks it for the limits of an
//! account on which no session runs, and no sign-in is lost by that (accounts.md 1.5 and 4.1).
//! ADE-715: agents that stand at their limit go on with another account (accounts.md 5.2).
//! ADE-741: so does an agent in the dialogue view, which runs a build of its own.
//!
//! Claude Code is the vendor's release, unchanged, and signs in with a made-up word. The service it
//! talks to is the stand-in below: `api.anthropic.com` on loopback, with a certificate that
//! `.github/workflows/claude-real.yml` makes for the run and lets only its own machine trust. So no
//! account, no sign-in and nothing to pay, and neither the client nor the core is told of another
//! address. The workflow checks the release's hash and runs these cases without a network, on
//! Linux. They are ignored in every other run.
#![cfg(feature = "test-loopback")]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use flate2::read::GzDecoder;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};

// The cases of other clients use the rest of it.
#[allow(dead_code)]
#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::{Core, PROJECTS};

#[path = "fixtures/claude/ownership_recording.rs"]
mod ownership_recording;

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const ORGANIZATION: &str = "00000000-0000-4000-8000-000000000002";
/// The name under which Claude Code keeps the last limits it was given, and their time in it.
const KEPT: &str = "cachedUsageUtilization";
const GIVEN: &str = "fetchedAtMs";
/// The command with which a role of a team waits for its messages (tasks.md 3.3).
const WAIT: &str = "ade event wait";
/// The one build that the dialogue view runs (adapters.md 13.6).
const PINNED: &str = include_str!("../runtime/claude-managed-version.txt");

/// The one address that Claude Code asks, so all cases of a run share it. An account is known by
/// the made-up word it signs in with.
struct StandIn {
    /// The used percent that each account was told last. Each answer carries another one, so that
    /// a number the core shows can be traced to the answer it comes from.
    told: Mutex<HashMap<String, u64>>,
    answers: Mutex<u64>,
    /// Each request, as the account and the path.
    seen: Mutex<Vec<(String, String)>>,
    /// The accounts that are not treated well.
    manners: Mutex<HashMap<String, Manner>>,
    /// How often each account's sign-in was renewed. Only the last renewal can be renewed again:
    /// "A refresh token works once, because the exchange replaces it", says the vendor.
    renewals: Mutex<HashMap<String, u64>>,
    /// The accounts whose first sign-in has run out.
    ran_out: Mutex<Vec<String>>,
    /// The accounts whose window is used up.
    used_up: Mutex<Vec<String>>,
    /// What the model was asked in the agents' turns, as the account and the whole conversation.
    turns: Mutex<Vec<(String, Vec<Value>)>>,
    /// How many answers the model has given. Each has ids of its own, as at the real service: the
    /// client takes answers with one id for one.
    spoken: Mutex<u64>,
    reset: DateTime<Utc>,
}

/// How the stand-in treats one account.
#[derive(Clone, Copy, Default)]
struct Manner {
    /// Whether the question for the limits is refused.
    refuses: bool,
    /// How long a renewed sign-in is on its way. The old one is used up from the start.
    renewal_waits: Duration,
    /// Whether the model opens the wait for messages when it is told to.
    opens_wait: bool,
    /// Whether each turn is refused with a 429 while the windows are open.
    refuses_turns: bool,
}

/// The word that renews a sign-in after that many renewals.
fn renewal(word: &str, number: u64) -> String {
    format!("{word}~{number}")
}

struct Request {
    path: String,
    account: String,
    /// The sign-in as it was shown, with the number of its renewal.
    shown: String,
    body: Value,
}

fn stand_in() -> &'static StandIn {
    static STAND_IN: OnceLock<StandIn> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let stand_in = STAND_IN.get_or_init(|| StandIn {
        told: Mutex::default(),
        answers: Mutex::default(),
        seen: Mutex::default(),
        manners: Mutex::default(),
        renewals: Mutex::default(),
        ran_out: Mutex::default(),
        used_up: Mutex::default(),
        turns: Mutex::default(),
        spoken: Mutex::default(),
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
    let mut shown = String::new();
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
            "authorization" => shown = value.trim_start_matches("Bearer ").to_owned(),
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
    if let Some(renews) = body["refresh_token"].as_str() {
        shown = renews.to_owned();
    }
    let path = line.split(' ').nth(1).unwrap_or_default();
    Ok(Request {
        path: path.split('?').next().unwrap_or_default().to_owned(),
        account: shown.split('~').next().unwrap_or_default().to_owned(),
        shown,
        body,
    })
}

fn answer(status: &str, body: &Value) -> String {
    whole_answer(status, "application/json", "", &body.to_string())
}

fn whole_answer(status: &str, kind: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n{headers}\
         connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn refusal(status: &str, kind: &str) -> String {
    let error = json!({"type": kind, "message": "No."});
    answer(status, &json!({"type": "error", "error": error}))
}

impl StandIn {
    fn treat(&self, account: &str, manner: Manner) {
        let mut manners = self.manners.lock().unwrap();
        manners.insert(account.to_owned(), manner);
    }

    fn manner(&self, account: &str) -> Manner {
        let manners = self.manners.lock().unwrap();
        manners.get(account).copied().unwrap_or_default()
    }

    fn told(&self, account: &str) -> Option<u64> {
        self.told.lock().unwrap().get(account).copied()
    }

    /// How often the account's sign-in was renewed.
    fn renewed(&self, account: &str) -> u64 {
        let renewals = self.renewals.lock().unwrap();
        renewals.get(account).copied().unwrap_or_default()
    }

    /// Renews the sign-in for somebody else, which leaves the saved one good for nothing.
    fn uses_up(&self, account: &str) {
        let mut renewals = self.renewals.lock().unwrap();
        *renewals.entry(account.to_owned()).or_default() += 1;
    }

    /// Whether the account has had a turn, which counts against its limits.
    fn worked(&self, account: &str) -> bool {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .any(|(who, path)| who == account && path.starts_with("/v1/messages"))
    }

    fn uses_up_window(&self, account: &str) {
        self.used_up.lock().unwrap().push(account.to_owned());
    }

    fn is_used_up(&self, account: &str) -> bool {
        let used_up = self.used_up.lock().unwrap();
        used_up.iter().any(|one| one == account)
    }

    /// The conversations of the account that have these words, oldest first.
    fn turns(&self, account: &str, words: &str) -> Vec<Vec<Value>> {
        let turns = self.turns.lock().unwrap();
        turns
            .iter()
            .filter(|(who, asked)| who == account && json!(asked).to_string().contains(words))
            .map(|(_, asked)| asked.clone())
            .collect()
    }

    /// What the service says with each answer about the windows of the account.
    fn windows(&self, account: &str) -> String {
        let reset = self.reset.timestamp();
        let week = reset + TimeDelta::days(5).num_seconds();
        let (status, used) = if self.is_used_up(account) {
            ("rejected", "1.0")
        } else {
            ("allowed", "0.1")
        };
        [
            ("status", status),
            ("reset", &reset.to_string()),
            ("representative-claim", "five_hour"),
            ("5h-status", status),
            ("5h-reset", &reset.to_string()),
            ("5h-utilization", used),
            ("7d-status", "allowed"),
            ("7d-reset", &week.to_string()),
            ("7d-utilization", "0.05"),
            ("fallback-percentage", "0.5"),
            ("overage-status", "rejected"),
            ("overage-disabled-reason", "org_level_disabled"),
        ]
        .map(|(name, value)| format!("anthropic-ratelimit-unified-{name}: {value}\r\n"))
        .concat()
    }

    /// The model's turn: always the same word, but for the wait it is told to open.
    fn speaks(&self, request: &Request) -> String {
        let (account, asked) = (&request.account, &request.body);
        let windows = self.windows(account);
        let mut spoken = self.spoken.lock().unwrap();
        *spoken += 1;
        let number = *spoken;
        drop(spoken);
        // The client's own small questions, a title for one, carry no tools.
        let mut opens_wait = false;
        if asked["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
        {
            let messages = asked["messages"].as_array().cloned().unwrap_or_default();
            let news = news(&messages);
            opens_wait = self.manner(account).opens_wait
                && news.contains(WAIT)
                && !news.contains("tool_result");
            println!("stand-in: a turn of {account:?} opens the wait: {opens_wait}");
            self.turns.lock().unwrap().push((account.clone(), messages));
        }
        let used_up = self.is_used_up(account);
        if used_up || self.manner(account).refuses_turns {
            let wait = (self.reset - Utc::now()).num_seconds();
            let headers = if used_up {
                format!("{windows}retry-after: {wait}\r\n")
            } else {
                windows
            };
            let error = json!({"type": "error", "error": {"type": "rate_limit_error",
                "message": "This request would exceed your account's rate limit."}});
            let status = "429 Too Many Requests";
            return whole_answer(status, "application/json", &headers, &error.to_string());
        }
        let (block, empty, delta, end) = if opens_wait {
            let input = json!({"command": WAIT, "description": "Wait for messages",
                "run_in_background": true});
            let block = |input: &Value| {
                json!({"type": "tool_use", "id": format!("toolu_{number}"),
                "name": "Bash", "input": input})
            };
            let delta = json!({"type": "input_json_delta", "partial_json": input.to_string()});
            (block(&input), block(&json!({})), delta, "tool_use")
        } else {
            let block = |text: &str| json!({"type": "text", "text": text});
            let delta = json!({"type": "text_delta", "text": "ok"});
            (block("ok"), block(""), delta, "end_turn")
        };
        let usage = json!({"input_tokens": 1, "output_tokens": 1});
        let mut message = json!({"id": format!("msg_{number}"), "type": "message",
            "role": "assistant", "model": asked["model"], "stop_reason": null,
            "stop_sequence": null, "content": [], "usage": usage});
        if asked["stream"] != true {
            message["stop_reason"] = json!(end);
            message["content"] = json!([block]);
            let body = message.to_string();
            return whole_answer("200 OK", "application/json", &windows, &body);
        }
        let events = [
            json!({"type": "message_start", "message": message}),
            json!({"type": "content_block_start", "index": 0, "content_block": empty}),
            json!({"type": "content_block_delta", "index": 0, "delta": delta}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "usage": usage,
                "delta": {"stop_reason": end, "stop_sequence": null}}),
            json!({"type": "message_stop"}),
        ]
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        });
        whole_answer("200 OK", "text/event-stream", &windows, &events.concat())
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
        let mut renewals = self.renewals.lock().unwrap();
        let number = renewals.entry(request.account.clone()).or_default();
        if request.shown != renewal(&request.account, *number) {
            let why = "Refresh token is used up";
            let body = json!({"error": "invalid_grant", "error_description": why});
            return answer("400 Bad Request", &body);
        }
        *number += 1;
        let word = renewal(&request.account, *number);
        let (account, organization, email) = ownership_recording::identity(&request.account);
        let body = json!({"token_type": "Bearer", "access_token": word, "refresh_token": word,
            "expires_in": 28_800,
            "scope": "user:inference user:profile user:sessions:claude_code",
            "account": {"uuid": account, "email_address": email},
            "organization": {"uuid": organization, "name": "Stand-in"}});
        answer("200 OK", &body)
    }

    fn serve(&self, stream: TcpStream, config: Arc<ServerConfig>) -> std::io::Result<()> {
        let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut stream = BufReader::new(StreamOwned::new(connection, stream));
        let request = read_request(&mut stream)?;
        let answer = self.answers(&request);
        println!(
            "stand-in: {} from {:?}: {}",
            request.path,
            request.account,
            answer.lines().next().unwrap_or_default()
        );
        if request.path.ends_with("/oauth/token") {
            thread::sleep(self.manner(&request.account).renewal_waits);
        }
        let tls = stream.get_mut();
        tls.write_all(answer.as_bytes())?;
        tls.conn.send_close_notify();
        tls.flush()
    }

    fn answers(&self, request: &Request) -> String {
        let (account, path) = (&request.account, request.path.as_str());
        let mut seen = self.seen.lock().unwrap();
        seen.push((account.clone(), path.to_owned()));
        drop(seen);
        let renews = path.ends_with("/oauth/token");
        if !renews && path != "/api/hello" && !self.takes(request) {
            return refusal("401 Unauthorized", "authentication_error");
        }
        match path {
            _ if renews => self.renews(request),
            "/api/hello" => answer("200 OK", &json!({})),
            "/api/oauth/usage" if self.manner(account).refuses => {
                refusal("429 Too Many Requests", "rate_limit_error")
            }
            "/api/oauth/usage" => {
                let mut answers = self.answers.lock().unwrap();
                *answers += 1;
                let used = if self.is_used_up(account) {
                    100
                } else {
                    10 + *answers
                };
                self.told.lock().unwrap().insert(account.clone(), used);
                let window = |used: u64, days: i64| {
                    let reset = self.reset + TimeDelta::days(days);
                    json!({"utilization": used,
                        "resets_at": reset.to_rfc3339_opts(SecondsFormat::Secs, true)})
                };
                let row = |kind: &str, group: &str, used: u64, days: i64| {
                    json!({"kind": kind, "group": group, "percent": used, "scope": null,
                        "resets_at": window(used, days)["resets_at"],
                        "severity": "normal", "is_active": days == 0})
                };
                let body = json!({
                    "five_hour": window(used, 0),
                    "seven_day": window(5, 5), "seven_day_oauth_apps": null,
                    "seven_day_opus": null, "seven_day_sonnet": null,
                    "limits": [row("session", "session", used, 0),
                        row("weekly_all", "weekly", 5, 5)],
                    "extra_usage": {"is_enabled": false, "monthly_limit": null,
                        "used_credits": null, "utilization": null},
                });
                answer("200 OK", &body)
            }
            "/api/oauth/profile" => {
                let (account, organization, email) = ownership_recording::identity(account);
                let body = json!({
                    "account": {"uuid": account, "full_name": "Stand-in",
                        "display_name": "Stand-in", "email": email,
                        "has_claude_max": true, "has_claude_pro": false,
                        "created_at": "2026-01-01T00:00:00Z"},
                    "organization": {"uuid": organization, "name": "Stand-in",
                        "organization_type": "claude_max",
                        "billing_type": "stripe_subscription",
                        "rate_limit_tier": "default_claude_max_5x",
                        "has_extra_usage_enabled": false, "subscription_status": "active"},
                });
                answer("200 OK", &body)
            }
            "/v1/messages/count_tokens" => answer("200 OK", &json!({"input_tokens": 1})),
            "/v1/messages" => self.speaks(request),
            _ => answer("404 Not Found", &json!({})),
        }
    }
}

/// What came after the model's last answer.
fn news(messages: &[Value]) -> String {
    let last = messages
        .iter()
        .rposition(|message| message["role"] == "assistant");
    json!(messages[last.map_or(0, |at| at + 1)..]).to_string()
}

fn saved(file: &Path) -> Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

/// Whether the sign-in in `home` is the one that the service still takes.
fn holds(home: &Path, word: &str) -> bool {
    let held = &saved(&home.join(".credentials.json"))["claudeAiOauth"]["refreshToken"];
    *held == renewal(word, stand_in().renewed(word))
}

/// When the client says that it was given the limits it keeps.
fn given(home: &Path) -> i64 {
    let state = saved(&home.join(".claude.json"));
    let given = &state[KEPT][GIVEN];
    given
        .as_i64()
        .unwrap_or_else(|| panic!("no {KEPT}.{GIVEN} in {}", state[KEPT]))
}

/// Saves a made-up sign-in with `word` that lasts so much longer.
fn save_sign_in(home: &Path, word: &str, lasts: TimeDelta) {
    let expires = (Utc::now() + lasts).timestamp_millis();
    let (_, organization, _) = ownership_recording::identity(word);
    let sign_in = json!({"organizationUuid": organization, "claudeAiOauth": {
        "accessToken": word, "refreshToken": renewal(word, 0), "expiresAt": expires,
        "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
        "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}});
    fs::write(home.join(".credentials.json"), sign_in.to_string()).unwrap();
}

/// The sign-in of an account that nobody has worked with for a day.
fn runs_out(home: &Path, word: &str) {
    let mut ran_out = stand_in().ran_out.lock().unwrap();
    ran_out.push(word.to_owned());
    drop(ran_out);
    save_sign_in(home, word, TimeDelta::days(-1));
}

/// Changes what the client keeps of its last limits.
fn change_kept(home: &Path, change: impl FnOnce(&mut Value)) {
    let file = home.join(".claude.json");
    let mut state = saved(&file);
    change(&mut state[KEPT]);
    fs::write(file, state.to_string()).unwrap();
}

fn core() -> Core {
    let vendor = std::env::var("ADE_CLAUDE").expect("ADE_CLAUDE is set by claude-real.yml");
    stand_in();
    Core::start("claude", Path::new(&vendor))
}

/// A new account in whose home `word` is signed in, not asked about yet: its id and its home.
fn signs_in(core: &mut Core, word: &str) -> (Value, PathBuf) {
    let args = json!({"client": "claude_code", "label": word, "kind": "subscription",
        "overage": "none"});
    let account = core.write("account.create", args)["account"].clone();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    save_sign_in(&home, word, TimeDelta::days(1));
    // The questions of a first start, answered beforehand, and the account that a real sign-in
    // writes beside them.
    let (account_uuid, organization, email) = ownership_recording::identity(word);
    let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "oauthAccount": {
        "accountUuid": account_uuid, "emailAddress": email,
        "displayName": "Stand-in", "organizationUuid": organization,
        "organizationName": "Stand-in", "organizationRole": "admin", "workspaceRole": null,
        "organizationType": "claude_max", "billingType": "stripe_subscription",
        "hasExtraUsageEnabled": false,
    }});
    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    (account["id"].clone(), home)
}

/// An account that is signed in with `word`: its id and its home. The check has asked the client
/// once, so the client keeps the limits of that answer.
fn account(core: &mut Core, word: &str) -> (Value, PathBuf) {
    let (id, home) = signs_in(core, word);
    assert_eq!(check(core, &id), "signed_in");
    // New numbers leave nothing to renew, so nothing holds the client.
    assert!(given(&home) > 0);
    assert!(asked(&home).is_empty(), "the client is held");
    (id, home)
}

/// The state of the sign-in after a check by hand.
fn checked(core: &mut Core, id: &Value) -> Value {
    core.read("account.check_sign_in", json!({"account_id": id}))["account"]["sign_in"].clone()
}

fn check(core: &mut Core, id: &Value) -> Value {
    checked(core, id)["state"].clone()
}

fn limits(core: &mut Core, id: &Value) -> Value {
    core.read("account.read_limits", json!({"account_id": id}))["reading"].clone()
}

/// The reading as the page of limits gets it.
fn page(core: &mut Core, id: &Value) -> Value {
    let limits = core.read("usage.limits", json!({}));
    let mut accounts = limits["accounts"].as_array().unwrap().iter();
    let account = accounts.find(|account| account["account_id"] == *id);
    account.unwrap()["reading"].clone()
}

fn millis(time: &Value) -> i64 {
    DateTime::parse_from_rfc3339(time.as_str().unwrap())
        .unwrap()
        .timestamp_millis()
}

fn renews_after(seconds: u64) -> Manner {
    Manner {
        renewal_waits: Duration::from_secs(seconds),
        ..Manner::default()
    }
}

/// The processes with these words in their command line and in their environment.
fn processes(command: &str, environment: &str) -> Vec<u32> {
    let holds = |pid: u32, file: &str, words: &str| {
        let text = fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
        String::from_utf8_lossy(&text).contains(words)
    };
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().to_str()?.parse().ok())
        .filter(|pid| holds(*pid, "cmdline", command) && holds(*pid, "environ", environment))
        .collect()
}

/// The clients that are asked for the limits in `home` now.
fn asked(home: &Path) -> Vec<u32> {
    let folder = format!("CLAUDE_CONFIG_DIR={}\0", home.display());
    processes("--input-format\0stream-json", &folder)
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_slow_renewal_ends_whole_and_its_late_answer_is_stored() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = account(&mut core, "slow");
    // With a copy of the last minute the client would answer from it.
    change_kept(&home, |kept| *kept = Value::Null);
    runs_out(&home, "slow");
    service.treat("slow", renews_after(20));

    // The core waits 15 s and then goes without an answer.
    let since = Instant::now();
    assert!(limits(&mut core, &id).is_null());
    assert!(since.elapsed() < Duration::from_secs(20));
    let nothing = json!({"state": "none", "why": "claude_no_answer"});
    assert_eq!(page(&mut core, &id), nothing);
    assert_eq!(service.renewed("slow"), 1);
    let client = asked(&home);
    assert_eq!(client.len(), 1, "{client:?}");

    // Another press waits for nobody and starts no second client.
    let since = Instant::now();
    assert!(limits(&mut core, &id).is_null());
    assert_eq!(check(&mut core, &id), "signed_in");
    assert!(since.elapsed() < Duration::from_secs(3));
    assert_eq!(asked(&home), client);

    let view = core.until("the late answer is stored", |core| {
        let view = page(core, &id);
        (view["state"] == "fresh").then_some(view)
    });
    assert_eq!(
        view["windows"][0]["used_percent"],
        json!(service.told("slow")),
        "{view}"
    );
    assert_eq!(millis(&view["read_at"]), given(&home), "{view}");
    assert!(view["no_new_data"].is_null(), "{view}");
    assert!(holds(&home, "slow"), "the sign-in is lost");
    assert_eq!(service.renewed("slow"), 1);
    assert_eq!(check(&mut core, &id), "signed_in");
    assert!(!service.worked("slow"), "the question has started a turn");
}

/// The client gives its copy of the last minute before the renewal is over, and would lose the
/// sign-in if it left then.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn numbers_from_the_copy_come_at_once_and_the_renewal_ends_whole() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = account(&mut core, "copied");
    let then = given(&home);
    runs_out(&home, "copied");
    service.treat("copied", renews_after(12));

    let since = Instant::now();
    let reading = limits(&mut core, &id);
    assert!(since.elapsed() < Duration::from_secs(10));
    assert_eq!(millis(&reading["read_at"]), then, "{reading}");
    let client = asked(&home);
    assert_eq!(client.len(), 1, "{client:?}");
    assert_eq!(check(&mut core, &id), "signed_in");
    assert_eq!(asked(&home), client);

    core.until("the client has left", |_| {
        asked(&home).is_empty().then_some(())
    });
    assert!(holds(&home, "copied"), "the sign-in is lost");
    assert_eq!(service.renewed("copied"), 1);
    assert_eq!(check(&mut core, &id), "signed_in");
}

/// The first check of an account asks for its models too. A client that is asked for them alone,
/// and left once it has answered, loses the sign-in during a renewal, so they are asked of the
/// client that has just brought the limits (accounts.md 1.5, rule 10).
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn list_and_limits_in_one_run_keep_a_sign_in_under_a_slow_renewal() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = signs_in(&mut core, "listed");
    runs_out(&home, "listed");
    service.treat("listed", renews_after(8));
    let file = format!("cache/model-lists/{}.json", id.as_str().unwrap());
    let list = core.root.join(file);
    assert!(!list.exists());

    assert_eq!(check(&mut core, &id), "signed_in");
    core.until("the client has left", |_| {
        asked(&home).is_empty().then_some(())
    });
    // A renewal this slow has the check take its numbers before the list, which the core stores
    // once the client has ended.
    core.until("the list is stored", |_| list.exists().then_some(()));
    let models = saved(&list)["models"].as_array().unwrap().len();
    assert!(models > 0);
    assert!(holds(&home, "listed"), "the sign-in is lost");
    assert_eq!(service.renewed("listed"), 1);
    assert_eq!(check(&mut core, &id), "signed_in");
    assert!(!service.worked("listed"), "a question has started a turn");
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_core_that_is_stopped_during_a_renewal_waits_for_the_sign_in() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = account(&mut core, "stopped");
    runs_out(&home, "stopped");
    service.treat("stopped", renews_after(7));
    let own = format!("--service\0--test-loopback\0{}", core.root.display());
    let found = processes(&own, "");
    let [pid] = found[..] else {
        panic!("one core belongs to {}: {found:?}", core.root.display());
    };
    // As the unit stops it: the signal goes to the core alone.
    let stopping = thread::spawn(move || {
        let since = Instant::now();
        while service.renewed("stopped") == 0 {
            assert!(since.elapsed() < Duration::from_secs(20), "nothing renews");
            thread::sleep(Duration::from_millis(50));
        }
        let since = Instant::now();
        let status = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        assert!(status.unwrap().success());
        let lives = || {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            let state = stat.rsplit(')').next().unwrap_or_default().trim_start();
            !state.is_empty() && !state.starts_with('Z')
        };
        while lives() {
            assert!(since.elapsed() < Duration::from_secs(45), "the unit's end");
            thread::sleep(Duration::from_millis(20));
        }
        since.elapsed()
    });
    // A core that ends takes the connection with it.
    let ask = AssertUnwindSafe(|| limits(&mut core, &id));
    let _ = panic::catch_unwind(ask);
    let took = stopping.join().unwrap();
    println!("the core ended {took:?} after the signal");
    assert_eq!(asked(&home), [0; 0], "the core has left its client");
    assert!(holds(&home, "stopped"), "the sign-in is lost");

    // The core that comes after it finds the account signed in.
    service.treat("stopped", Manner::default());
    let mut next = self::core();
    let args = json!({"client": "claude_code", "label": "stopped", "kind": "subscription",
        "overage": "none", "path": home});
    let account = next.write("account.register", args)["account"]["id"].clone();
    assert_eq!(check(&mut next, &account), "signed_in");
    assert_eq!(service.renewed("stopped"), 1);
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_refusing_service_leaves_the_numbers_their_own_time() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = account(&mut core, "refused");
    let told = service.told("refused");
    let then = given(&home) - TimeDelta::minutes(45).num_milliseconds();
    change_kept(&home, |kept| kept[GIVEN] = json!(then));
    let refuses = Manner {
        refuses: true,
        ..Manner::default()
    };
    service.treat("refused", refuses);

    let reading = limits(&mut core, &id);
    assert_eq!(millis(&reading["read_at"]), then, "{reading}");
    let view = page(&mut core, &id);
    assert_eq!(view["state"], "stale", "{view}");
    assert_eq!(view["no_new_data"], true, "{view}");
    assert_eq!(view["windows"][0]["used_percent"], json!(told), "{view}");
    assert_eq!(service.told("refused"), told);
}

/// The input is closed for an old copy, since the client asks the service before it gives one, and
/// for that it needs the renewed sign-in.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn an_old_copy_comes_only_after_the_renewal() {
    let service = stand_in();
    let mut core = core();
    let (id, home) = account(&mut core, "refused-late");
    let then = given(&home) - TimeDelta::minutes(45).num_milliseconds();
    change_kept(&home, |kept| kept[GIVEN] = json!(then));
    runs_out(&home, "refused-late");
    let refuses = Manner {
        refuses: true,
        ..renews_after(7)
    };
    service.treat("refused-late", refuses);

    let reading = limits(&mut core, &id);
    assert_eq!(millis(&reading["read_at"]), then, "{reading}");
    assert!(holds(&home, "refused-late"), "the sign-in is lost");
    assert_eq!(service.renewed("refused-late"), 1);
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_lost_sign_in_is_not_signed_in() {
    let service = stand_in();
    let mut core = core();
    for (word, keeps) in [("lost", false), ("lost-kept", true)] {
        let (id, home) = account(&mut core, word);
        if !keeps {
            change_kept(&home, |kept| *kept = Value::Null);
        }
        runs_out(&home, word);
        service.uses_up(word);

        let reading = limits(&mut core, &id);
        if keeps {
            // The client gives its copy of the last minute without a word of the refusal.
            assert_eq!(millis(&reading["read_at"]), given(&home), "{reading}");
            // It is held now, so a check tells nothing new, neither a state nor a time.
            let held = checked(&mut core, &id);
            assert_eq!(held["state"], "signed_in");
            assert_eq!(checked(&mut core, &id), held);
            // The folder is free a moment after its client has left.
            core.until("the client has left and the sign-in is lost", |core| {
                (asked(&home).is_empty() && check(core, &id) == "signed_out").then_some(())
            });
        } else {
            assert!(reading.is_null(), "{word}: {reading}");
        }
        let nothing = json!({"state": "none", "why": "signed_out"});
        assert_eq!(page(&mut core, &id), nothing, "{word}");
        // Only where our own question met the refusal does the core know that the sign-in was
        // refused. Later nobody is signed in, and a person can have signed out as well.
        let state = if keeps { "signed_out" } else { "expired" };
        assert_eq!(check(&mut core, &id), state, "{word}");
    }
}

/// A team project with the person's own settings of Claude Code in it. The core moves its agents
/// between these accounts.
fn team(core: &mut Core, name: &str, accounts: &[&Value], settings: &Value) -> Value {
    let project = core.project(name);
    let folder = core.root.join(PROJECTS).join(name).join(".claude");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
    let mode = json!({"project_id": project, "mode": "team"});
    core.read("project.set_agent_mode", mode);
    let allowed: Vec<_> = (accounts.iter())
        .map(|id| json!({"account_id": id, "spend_cap": null}))
        .collect();
    let args = json!({"project_id": project, "auto_move": true, "allowed": allowed});
    core.read("account.project.set", args);
    project
}

/// The first message of a role, by which the stand-in knows its conversation.
fn greeting(set: &str) -> String {
    format!("Say hello as the {set}")
}

/// Starts a role in the project's folder and returns its tab.
fn start(core: &mut Core, project: &Value, account: &Value, set: &str) -> Value {
    let args = json!({"project_id": project, "role": {"key": set, "title": set},
        "client": "claude_code", "account_id": account, "cwd": {"kind": "project"},
        "control": {"set": set}, "prompt": greeting(set)});
    core.write("agent.start", args)["terminal"]["id"].clone()
}

/// The tab of a role whose turn is over, in this generation.
fn rests(core: &mut Core, id: &Value, generation: u64) -> Option<Value> {
    let tab = core.tab(id);
    let agent = &tab["agent"];
    (tab["generation"] == generation
        && agent["session"]["verification"] == "verified"
        && agent["state"] == "waiting_input")
        .then_some(tab)
}

/// The open waits for messages of the agents in `home`.
fn waits(home: &Path) -> usize {
    let folder = format!("CLAUDE_CONFIG_DIR={}\0", home.display());
    processes("event\0wait", &folder).len()
}

/// Claude Code says 60 s after a turn that it is idle, and never at a limit. So a role that is on
/// the other account within that time did not go by it.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_team_at_its_limit_goes_on_with_the_second_account() {
    let service = stand_in();
    let mut core = core();
    let (first, first_home) = account(&mut core, "team-first");
    let (second, second_home) = account(&mut core, "team-second");
    // With a copy of the last minute the client would stay in the folder for 31 s, and the agents
    // would wait for its end (accounts.md 1.5).
    let then = given(&second_home) - TimeDelta::minutes(10).num_milliseconds();
    change_kept(&second_home, |kept| kept[GIVEN] = json!(then));
    for word in ["team-first", "team-second"] {
        let opens = Manner {
            opens_wait: true,
            ..Manner::default()
        };
        service.treat(word, opens);
    }
    let settings = json!({"permissions": {"allow": [format!("Bash({WAIT})")]}});
    let project = team(&mut core, "team", &[&first, &second], &settings);
    let roles = ["pm", "lead", "worker"].map(|set| {
        let id = start(&mut core, &project, &first, set);
        (set, id)
    });
    let sessions = roles.each_ref().map(|(_, id)| {
        let tab = core.until("the first turn is over", |core| rests(core, id, 1));
        tab["agent"]["session"]["id"].clone()
    });
    core.until("each role has its wait open", |_| {
        (waits(&first_home) == roles.len()).then_some(())
    });

    service.uses_up_window("team-first");
    let since = Instant::now();
    for (_, id) in &roles {
        core.types(id, "Go on");
        thread::sleep(Duration::from_secs(1));
        core.types(id, "\r");
    }
    for (set, id) in &roles {
        // A move that goes back starts the second generation on the first account.
        core.until("the role is on the second account", |core| {
            let tab = core.tab(id);
            (tab["generation"] == 2 && tab["accounts"][0]["account_id"] == second).then_some(())
        });
        println!("the {set} moved {:?} after the limit", since.elapsed());
        assert!(since.elapsed() < Duration::from_secs(55), "{set}");
    }
    for ((set, id), session) in roles.iter().zip(&sessions) {
        let heard = core.until("the role has had its turn there", |core| {
            let heard = service
                .turns("team-second", &greeting(set))
                .into_iter()
                .next()?;
            rests(core, id, 2).map(|_| heard)
        });
        let tab = core.tab(id);
        assert_eq!(tab["accounts"][0]["account_id"], second, "{set}: {tab}");
        assert_eq!(tab["limit_move"]["from_account_id"], first, "{set}: {tab}");
        assert_eq!(tab["agent"]["session"]["id"], *session, "{set}");
        let told = news(&heard);
        assert!(told.contains("Cause: a limit"), "{set}: {told}");
        // Its wait is no work that was cut: the line has the agent open it again.
        assert!(!told.contains("was stopped by the move"), "{set}: {told}");
    }
    core.until("each role has its wait open again", |_| {
        (waits(&second_home) == roles.len()).then_some(())
    });
    assert_eq!(waits(&first_home), 0);
    for (set, _) in &roles {
        let turns = service.turns("team-second", &greeting(set));
        let asked = (turns.iter()).any(|turn| news(turn).contains("You have no open wait"));
        let how = if asked {
            "asked at Stop"
        } else {
            "opened by our line"
        };
        println!("the {set} has its wait open again: {how}");
    }
}

/// Puts the vendor's build where the core keeps the package of the dialogue view, as a download
/// leaves it.
fn keeps_dialogue_package(core: &Core) {
    let version = std::env::var("VERSION").expect("VERSION is set by claude-real.yml");
    assert_eq!(version, PINNED.trim(), "claude-real.yml names another pin");
    let vendor = std::env::var("ADE_CLAUDE").unwrap();
    let store = core.root.join("data/runtimes/claude-code");
    let directory = "00000000-0000-4000-8000-000000000003";
    let program = store
        .join("packages")
        .join(directory)
        .join("package/claude");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    if fs::hard_link(&vendor, &program).is_err() {
        fs::copy(&vendor, &program).unwrap();
    }
    let package = json!({"version": version, "sha256": vec![0; 32], "download_bytes": 1,
        "executable": "package/claude", "directory": directory});
    let inventory = json!({"active": package, "previous": null, "staged": null});
    fs::write(store.join("inventory.json"), inventory.to_string()).unwrap();
}

/// With `--print` Claude Code draws no status line, so its stream has to prove the limit. The
/// outer status of its frame is the same for both agents, and only the window's own entry differs.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn dialogue_at_its_limit_goes_on_with_the_second_account_and_after_another_429_stays() {
    let service = stand_in();
    let mut core = core();
    keeps_dialogue_package(&core);
    let (first, _) = account(&mut core, "dialogue-first");
    let (open, _) = account(&mut core, "dialogue-open");
    let (second, second_home) = account(&mut core, "dialogue-second");
    let then = given(&second_home) - TimeDelta::minutes(10).num_milliseconds();
    change_kept(&second_home, |kept| kept[GIVEN] = json!(then));
    let [moves, stays] = [("moves", &first), ("stays", &open)].map(|(name, id)| {
        let project = team(&mut core, name, &[id, &second], &json!({}));
        let args = json!({"project_id": project, "client": "claude_code", "managed": true,
            "role": {"key": name, "title": name}, "account_id": id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}, "prompt": greeting(name)});
        core.write("agent.start", args)["terminal"]["id"].clone()
    });
    for id in [&moves, &stays] {
        core.until("the first turn is over", |core| rests(core, id, 1));
    }

    let refuses = Manner {
        refuses_turns: true,
        ..Manner::default()
    };
    service.treat("dialogue-open", refuses);
    service.uses_up_window("dialogue-first");
    for id in [&stays, &moves] {
        let action = json!({"kind": "submit", "id": "00000000-0000-4000-8000-000000000004",
            "text": "Go on"});
        let args = json!({"terminal_id": id, "expect_generation": 1, "action": action});
        core.read("dialogue.turn", args);
    }
    let heard = core.until("the agent has had its turn on the second account", |core| {
        let heard = service.turns("dialogue-second", &greeting("moves"));
        let tab = rests(core, &moves, 2)?;
        assert_eq!(tab["accounts"][0]["account_id"], second, "{tab}");
        assert_eq!(tab["limit_move"]["from_account_id"], first, "{tab}");
        heard.into_iter().next()
    });
    let told = news(&heard);
    assert!(told.contains("Cause: a limit"), "{told}");

    // Its refusal is older than the one that has led to a move.
    let tab = core.tab(&stays);
    assert_eq!(tab["generation"], 1, "{tab}");
    assert_eq!(tab["accounts"][0]["account_id"], open, "{tab}");
    assert_eq!(tab["agent"]["state"], "at_limit", "{tab}");
    assert_eq!(tab["agent"]["limit"]["kind"], "rate_limit", "{tab}");
    let turns = service.turns("dialogue-second", &greeting("stays"));
    assert!(turns.is_empty());
}

/// Both hold the same stop back: theirs with exit code 2, ours with a line for the agent
/// (tasks.md 3.3).
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_persons_stop_hook_with_exit_code_2_is_heard_beside_the_question_for_the_wait() {
    let service = stand_in();
    let mut core = core();
    let (account, _) = account(&mut core, "checked");
    let (script, log) = (core.root.join("check.sh"), core.root.join("check.log"));
    let check = format!(
        "active=$(jq -r .stop_hook_active)\necho \"$active\" >> '{}'\n\
         [[ $active == true ]] || {{ echo 'run the linter first' >&2; exit 2; }}\n",
        log.display()
    );
    fs::write(&script, check).unwrap();
    let command = format!("bash '{}'", script.display());
    let hook = json!({"hooks": [{"type": "command", "command": command}]});
    let settings = json!({"hooks": {"Stop": [hook]}});
    let project = team(&mut core, "checked", &[&account], &settings);
    let id = start(&mut core, &project, &account, "worker");
    let ran = core.until("both stops are over", |core| {
        let ran = fs::read_to_string(&log).unwrap_or_default();
        rests(core, &id, 1).filter(|_| ran.lines().count() > 1)?;
        Some(ran)
    });
    assert_eq!(ran.lines().collect::<Vec<_>>(), ["false", "true"]);
    let turns = service.turns("checked", &greeting("worker"));
    let after = turns.get(1).expect("the first stop was held back");
    let told = news(after);
    assert!(told.contains("run the linter first"), "{told}");
    assert!(told.contains("You have no open wait"), "{told}");
    assert_eq!(turns.len(), 2, "one more turn answers both");
}
