//! ADE-721: the official Claude Code through the real core. The core asks it for the limits of an
//! account on which no session runs, and no sign-in is lost by that (accounts.md 1.5 and 4.1).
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
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock, mpsc},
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
use real_client::Core;

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const ORGANIZATION: &str = "00000000-0000-4000-8000-000000000002";
/// The name under which Claude Code keeps the last limits it was given, and their time in it.
const KEPT: &str = "cachedUsageUtilization";
const GIVEN: &str = "fetchedAtMs";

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
    reset: DateTime<Utc>,
}

/// How the stand-in treats one account.
#[derive(Clone, Copy, Default)]
struct Manner {
    /// Whether the question for the limits is refused.
    refuses: bool,
    /// How long a renewed sign-in is on its way. The old one is used up from the start.
    renewal_waits: Duration,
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
    })
}

fn answer(status: &str, body: &Value) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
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
        let body = json!({"token_type": "Bearer", "access_token": word, "refresh_token": word,
            "expires_in": 28_800,
            "scope": "user:inference user:profile user:sessions:claude_code",
            "account": {"uuid": ACCOUNT, "email_address": "owner@example.invalid"},
            "organization": {"uuid": ORGANIZATION, "name": "Stand-in"}});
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
                let used = 10 + *answers;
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
                let body = json!({
                    "account": {"uuid": ACCOUNT, "full_name": "Stand-in",
                        "display_name": "Stand-in", "email": "owner@example.invalid",
                        "has_claude_max": true, "has_claude_pro": false,
                        "created_at": "2026-01-01T00:00:00Z"},
                    "organization": {"uuid": ORGANIZATION, "name": "Stand-in",
                        "organization_type": "claude_max",
                        "billing_type": "stripe_subscription",
                        "rate_limit_tier": "default_claude_max_5x",
                        "has_extra_usage_enabled": false, "subscription_status": "active"},
                });
                answer("200 OK", &body)
            }
            _ => answer("404 Not Found", &json!({})),
        }
    }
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
    let sign_in = json!({"organizationUuid": ORGANIZATION, "claudeAiOauth": {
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

/// An account that is signed in with `word`: its id and its home. The check has asked the client
/// once, so the client keeps the limits of that answer.
fn account(core: &mut Core, word: &str) -> (Value, PathBuf) {
    let args = json!({"client": "claude_code", "label": word, "kind": "subscription",
        "overage": "none"});
    let account = core.write("account.create", args)["account"].clone();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    save_sign_in(&home, word, TimeDelta::days(1));
    // The questions of a first start, answered beforehand, and the account that a real sign-in
    // writes beside them.
    let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "oauthAccount": {
        "accountUuid": ACCOUNT, "emailAddress": "owner@example.invalid",
        "displayName": "Stand-in", "organizationUuid": ORGANIZATION,
        "organizationName": "Stand-in", "organizationRole": "admin", "workspaceRole": null,
        "organizationType": "claude_max", "billingType": "stripe_subscription",
        "hasExtraUsageEnabled": false,
    }});
    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    let id = account["id"].clone();
    assert_eq!(check(core, &id), "signed_in");
    (id, home)
}

/// The state of the sign-in after a check by hand.
fn check(core: &mut Core, id: &Value) -> Value {
    let checked = core.read("account.check_sign_in", json!({"account_id": id}));
    checked["account"]["sign_in"]["state"].clone()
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

        assert!(limits(&mut core, &id).is_null(), "{word}");
        let nothing = json!({"state": "none", "why": "signed_out"});
        assert_eq!(page(&mut core, &id), nothing, "{word}");
        assert_eq!(check(&mut core, &id), "expired", "{word}");
    }
}

/// The probe: what this version answers and what it keeps, asked by the core and then by hand with
/// the same words.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_version_shows_what_it_answers_and_keeps() {
    let mut core = core();
    let (id, home) = account(&mut core, "version");
    let kept = |home: &Path| saved(&home.join(".claude.json"))[KEPT].clone();
    println!("RESULT kept after the check: {}", kept(&home));
    println!("RESULT the core reads: {}", limits(&mut core, &id));
    println!("RESULT the page: {}", page(&mut core, &id));
    let folder = core.root.join("empty");
    fs::create_dir_all(&folder).unwrap();
    for round in 1..=2 {
        let mut client = Command::new(std::env::var("ADE_CLAUDE").unwrap())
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
            .env("DISABLE_AUTOUPDATER", "1")
            .env("DISABLE_TELEMETRY", "1")
            .env("DISABLE_ERROR_REPORTING", "1")
            .env("CLAUDE_CONFIG_DIR", &home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"type": "control_request", "request_id": "ade-usage",
            "request": {"subtype": "get_usage", "skip_behaviors": true}});
        let mut input = client.stdin.take().unwrap();
        let _ = input.write_all(format!("{request}\n").as_bytes());
        drop(input);
        let output = client.wait_with_output().unwrap();
        println!("RESULT round {round}: {}", output.status);
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            println!(
                "RESULT says {}",
                line.chars().take(3_000).collect::<String>()
            );
        }
        let error = String::from_utf8_lossy(&output.stderr);
        println!(
            "RESULT error {}",
            error.chars().take(500).collect::<String>()
        );
        println!(
            "RESULT told {:?}, keeps {}",
            stand_in().told("version"),
            kept(&home)
        );
    }
}

/// The probe: what becomes of a sign-in that has run out at one reading of the core, by the age of
/// the copy that the client keeps and by the time that the renewal takes.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn a_reading_shows_what_becomes_of_the_sign_in() {
    let service = stand_in();
    let mut core = core();
    for seconds in [4, 12] {
        for (copy, minutes) in [
            ("none", None),
            ("now", Some(0)),
            ("45min", Some(45)),
            ("2h", Some(120)),
        ] {
            let word = format!("{copy}-{seconds}");
            let (id, home) = account(&mut core, &word);
            let text = fs::read_to_string(home.join(".claude.json")).unwrap();
            let state: Value = serde_json::from_str(&text).unwrap();
            let had = state[KEPT][GIVEN].as_i64();
            change_kept(&home, |kept| match (minutes, had) {
                (Some(minutes), Some(had)) => kept[GIVEN] = json!(had - minutes * 60_000),
                _ => *kept = Value::Null,
            });
            runs_out(&home, &word);
            service.treat(&word, renews_after(seconds));
            let since = Instant::now();
            let reading = limits(&mut core, &id);
            let answered = since.elapsed();
            let folder = format!("CLAUDE_CONFIG_DIR={}\0", home.display());
            while !processes("claude", &folder).is_empty()
                && since.elapsed() < Duration::from_secs(60)
            {
                thread::sleep(Duration::from_millis(100));
            }
            let gone = since.elapsed();
            thread::sleep(Duration::from_secs(1));
            println!(
                "RESULT copy {copy} (had one: {}), renewal {seconds} s: the core has {} after \
                 {answered:.1?}, no client after {gone:.1?}, renewed {}, the sign-in is {}",
                had.is_some(),
                reading["windows"][0]["used_percent"],
                service.renewed(&word),
                if holds(&home, &word) { "whole" } else { "LOST" },
            );
        }
    }
}

/// Claude Code in `home` as the core starts it, without the words that say what it shall do.
fn client(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(std::env::var("ADE_CLAUDE").unwrap());
    command
        .current_dir(root.join("empty"))
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", root.join("home"))
        .env("LANG", "C.UTF-8")
        .env("CI", "1")
        .env("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1")
        .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_TELEMETRY", "1")
        .env("DISABLE_ERROR_REPORTING", "1")
        .env("CLAUDE_CONFIG_DIR", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn question(id: &str) -> String {
    let request = json!({"type": "control_request", "request_id": id,
        "request": {"subtype": "get_usage", "skip_behaviors": true}});
    format!("{request}\n")
}

/// What is done once the client has answered while its input stays open.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Nothing,
    /// `claude auth status` in the same folder.
    Status,
    /// The same question again, to the same client.
    Again,
}

/// Asks the client for the limits, closes its input after `hold` seconds and shows what came when.
fn look(root: &Path, home: &Path, word: &str, hold: u64, then: Then) {
    let service = stand_in();
    let begun = Utc::now().timestamp_millis();
    let since = Instant::now();
    let mut child = client(root, home)
        .args(["--safe-mode", "--setting-sources", "", "--settings"])
        .args([r#"{"disableAllHooks":true}"#, "--strict-mcp-config"])
        .args(["--tools", "", "--print", "--output-format", "stream-json"])
        .args(["--verbose", "--no-session-persistence"])
        .args(["--input-format", "stream-json"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take();
    let first = question("one");
    input.as_mut().unwrap().write_all(first.as_bytes()).unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let _ = tx.send((since.elapsed(), line));
        }
    });
    let mut status = None;
    let (mut answered, mut saved_at, mut ended) = (false, None, None);
    loop {
        if since.elapsed() >= Duration::from_secs(hold) {
            drop(input.take());
        }
        while let Ok((at, line)) = rx.try_recv() {
            let event: Value = serde_json::from_str(&line).unwrap_or_default();
            if event["type"] != "control_response" {
                println!(
                    "RESULT {word}: {at:.1?} {} {}",
                    event["type"], event["subtype"]
                );
                continue;
            }
            let told = &event["response"]["response"];
            println!(
                "RESULT {word}: {at:.1?} answer {}: plan {}, available {}, used {}, its time is \
                 {} ms after the question",
                event["response"]["request_id"],
                told["subscription_type"],
                told["rate_limits_available"],
                told["rate_limits"]["five_hour"]["utilization"],
                given(home) - begun,
            );
            if answered {
                continue;
            }
            answered = true;
            if then == Then::Again
                && let Some(input) = input.as_mut()
            {
                input.write_all(question("two").as_bytes()).unwrap();
            }
            if then == Then::Status {
                let mut command = client(root, home);
                command.args(["auth", "status"]);
                status = Some(thread::spawn(move || {
                    let from = since.elapsed();
                    (from, command.output().unwrap(), since.elapsed())
                }));
            }
        }
        if ended.is_some() {
            break;
        }
        // The client can be writing the file.
        let held = fs::read(home.join(".credentials.json"))
            .ok()
            .and_then(|text| serde_json::from_slice::<Value>(&text).ok());
        if saved_at.is_none()
            && held.is_some_and(|held| {
                held["claudeAiOauth"]["refreshToken"].as_str() == Some(&renewal(word, 1))
            })
        {
            saved_at = Some(since.elapsed());
        }
        if since.elapsed() > Duration::from_secs(80) {
            println!("RESULT {word}: ended by the case");
            child.kill().unwrap();
        }
        ended = child
            .try_wait()
            .unwrap()
            .map(|code| (code, since.elapsed()));
        thread::sleep(Duration::from_millis(50));
    }
    if let Some(status) = status {
        let (from, output, to) = status.join().unwrap();
        let told: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
        println!(
            "RESULT {word}: auth status from {from:.1?} to {to:.1?}, {}: loggedIn {}, {}",
            output.status, told["loggedIn"], told["authMethod"]
        );
    }
    thread::sleep(Duration::from_secs(1));
    println!(
        "RESULT {word}: ended {ended:.1?}, saved {saved_at:.1?}, renewed {}, the sign-in is {}",
        service.renewed(word),
        if holds(home, word) { "whole" } else { "LOST" },
    );
}

/// The probe: does a client that has answered from its copy save the sign-in that it renews, if
/// its input stays open?
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn an_open_input_shows_what_the_client_saves() {
    let service = stand_in();
    let mut core = core();
    let root = core.root.clone();
    fs::create_dir_all(root.join("empty")).unwrap();
    for scenes in [
        &[
            ("closed-1", 1, 0, Then::Nothing),
            ("closed-4", 4, 0, Then::Nothing),
        ][..],
        &[
            ("open-4", 4, 35, Then::Nothing),
            ("open-12", 12, 35, Then::Nothing),
            ("open-25", 25, 35, Then::Nothing),
            ("open-12-status", 12, 35, Then::Status),
            ("open-12-again", 12, 35, Then::Again),
        ][..],
    ] {
        let homes: Vec<_> = scenes
            .iter()
            .map(|(word, ..)| account(&mut core, word).1)
            .collect();
        thread::scope(|scope| {
            for (home, &(word, seconds, hold, then)) in homes.iter().zip(scenes) {
                let root = &root;
                scope.spawn(move || {
                    let now = Utc::now().timestamp_millis();
                    change_kept(home, |kept| kept[GIVEN] = json!(now));
                    runs_out(home, word);
                    service.treat(word, renews_after(seconds));
                    look(root, home, word, hold, then);
                });
            }
        });
    }
    // Until which age does the client answer from its copy?
    for age in [30, 55, 65, 80] {
        let word = format!("age-{age}");
        let (_, home) = account(&mut core, &word);
        let told = service.told(&word);
        let then = Utc::now().timestamp_millis() - age * 1_000;
        change_kept(&home, |kept| kept[GIVEN] = json!(then));
        look(&root, &home, &word, 0, Then::Nothing);
        println!(
            "RESULT {word}: the service was asked: {}",
            service.told(&word) != told
        );
    }
}
