//! One local service per named case. The two arms run in separate ADE homes.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{TimeDelta, Utc};
use flate2::read::GzDecoder;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    Claude,
    Codex,
}

impl Client {
    pub fn command(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn account(self) -> &'static str {
        match self {
            Self::Claude => "claude_code",
            Self::Codex => "codex",
        }
    }
}

// No real identities. The service accepts only these two local fixture labels.
const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const ORG: &str = "00000000-0000-4000-8000-000000000002";

pub fn sign_in(client: Client, home: &Path, label: &str, cap: bool) {
    let now = Utc::now();
    match client {
        Client::Claude => {
            let auth = json!({"organizationUuid": ORG, "claudeAiOauth": {
                "accessToken": label, "refreshToken": "unused", "expiresAt": (now + TimeDelta::days(1)).timestamp_millis(),
                "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
                "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}});
            fs::write(home.join(".credentials.json"), auth.to_string()).unwrap();
            let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "oauthAccount": {
                "accountUuid": ACCOUNT, "emailAddress": "owner@example.invalid",
                "displayName": "Stand-in", "organizationUuid": ORG, "organizationName": "Stand-in",
                "organizationRole": "admin", "organizationType": "claude_max",
                "billingType": "stripe_subscription", "hasExtraUsageEnabled": false}});
            fs::write(home.join(".claude.json"), state.to_string()).unwrap();
            let file = home.join("settings.json");
            let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(settings["autoCompactWindow"], 400000);
            settings["idleCompaction"] = json!(false);
            settings["autoCompactEnabled"] = json!(true);
            settings["statusLine"] = json!({"type":"command", "command":format!(
                "jq -c '[.context_window.context_window_size,.context_window.used_percentage,.context_window.current_usage.input_tokens]' >> '{}' ", home.join("window").display())});
            for (event, matcher) in [("PreCompact", "auto"), ("SessionStart", "compact")] {
                settings["hooks"][event] = json!([{"matcher":matcher,"hooks":[{"type":"command",
                    "command":format!("echo {event} >> '{}'", home.join("auto").display())}]}]);
            }
            fs::write(file, settings.to_string()).unwrap();
        }
        Client::Codex => {
            let claims = json!({"email":"owner@example.invalid", "https://api.openai.com/auth":{
                "chatgpt_account_id":label, "chatgpt_plan_type":"plus", "chatgpt_user_id":label}});
            let dummy = format!("e30.{}.fixture", URL_SAFE_NO_PAD.encode(claims.to_string()));
            let auth = json!({"auth_mode":"chatgpt", "last_refresh":now.to_rfc3339(),
                "tokens":{"id_token":dummy,"access_token":dummy,"refresh_token":"unused","account_id":label}});
            fs::write(home.join("auth.json"), auth.to_string()).unwrap();
            let file = home.join("config.toml");
            let mut config: toml_edit::DocumentMut = fs::read_to_string(&file)
                .unwrap_or_default()
                .parse()
                .unwrap();
            config["model"] = toml_edit::value("gpt-6-sol");
            config["model_provider"] = toml_edit::value("openai");
            config["log_dir"] = toml_edit::value(home.join("probe-log").to_str().unwrap());
            config["model_context_window"] = toml_edit::value(if cap { 200000 } else { 500000 });
            config["model_auto_compact_token_limit"] = toml_edit::value(400000);
            config["model_auto_compact_token_limit_scope"] = toml_edit::value("total");
            config["model_post_turn_compact_threshold_percent"] = toml_edit::value(0);
            config["check_for_update_on_startup"] = toml_edit::value(false);
            config["features"]["async_compaction"] = toml_edit::value(false);
            // Seed just the target's prior SessionStart approval, as in the manual move fixture.
            if label == "second" {
                let key = "/<session-flags>/config.toml:session_start:0:0";
                config["hooks"]["state"][key]["trusted_hash"] =
                    toml_edit::value("fixture approval");
            }
            fs::write(file, config.to_string()).unwrap();
        }
    }
}

pub fn check_default(client: Client, home: &Path) {
    match client {
        Client::Claude => {
            let settings: Value =
                serde_json::from_slice(&fs::read(home.join("settings.json")).unwrap()).unwrap();
            assert_eq!(settings["autoCompactWindow"], 400000);
        }
        Client::Codex => {
            let settings: toml::Table = fs::read_to_string(home.join("config.toml"))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                settings["model_auto_compact_token_limit"].as_integer(),
                Some(400000)
            );
        }
    }
}

#[derive(Default)]
struct State {
    // A fresh marker for each prompt keeps auxiliary requests from counting as a turn.
    marker: String,
    input: u64,
    answered: bool,
    account: String,
    history: bool,
    compacted: usize,
    full: bool,
    number: usize,
}

pub struct Service(Mutex<State>);

pub fn service() -> &'static Service {
    static SERVICE: OnceLock<Service> = OnceLock::new();
    SERVICE.get_or_init(|| {
        let files = PathBuf::from(std::env::var("ADE_STAND_IN").unwrap());
        let read = |name: &str| fs::read(files.join(name)).unwrap();
        #[expect(deprecated, reason = "use the core's TLS provider")]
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
        let listener = TcpListener::bind("127.0.0.1:443").unwrap();
        let config = Arc::new(config);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = config.clone();
                thread::spawn(move || {
                    let _ = service().serve(stream, config);
                });
            }
        });
        Service(Mutex::default())
    })
}

impl Service {
    pub fn reset(&self) {
        *self.0.lock().unwrap() = State::default();
    }

    pub fn expect(&self, marker: &str, tokens: u64) {
        let mut state = self.0.lock().unwrap();
        state.marker = marker.to_owned();
        state.input = tokens;
        state.answered = false;
        state.history = false;
        state.account.clear();
    }

    pub fn answered(&self, account: &str, history: bool) -> bool {
        let state = self.0.lock().unwrap();
        state.answered && state.account == account && (!history || state.history)
    }

    pub fn full(&self) -> bool {
        self.0.lock().unwrap().full
    }

    pub fn compactions(&self) -> usize {
        self.0.lock().unwrap().compacted
    }

    fn serve(&self, stream: TcpStream, config: Arc<ServerConfig>) -> std::io::Result<()> {
        let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut stream = BufReader::new(StreamOwned::new(connection, stream));
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let path = line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap();
        let (mut length, mut encoding, mut account) = (0, String::new(), String::new());
        loop {
            let mut header = String::new();
            stream.read_line(&mut header)?;
            let Some((name, value)) = header.split_once(':') else {
                break;
            };
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse().unwrap_or(0),
                "content-encoding" => encoding = value.to_owned(),
                "authorization" if matches!(value, "Bearer first" | "Bearer second") => {
                    account = value.trim_start_matches("Bearer ").to_owned();
                }
                "chatgpt-account-id" if matches!(value, "first" | "second") => {
                    account = value.to_owned()
                }
                _ => {}
            }
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body)?;
        let body = decode(&encoding, body)?;
        let data = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let response = if line.starts_with("GET ") && path == "/backend-api/codex/responses" {
            // The pinned client falls back to HTTP for this session on a rejected upgrade.
            json_reply("426 Upgrade Required", &json!({}))
        } else {
            self.answer(path, &account, &data, line.starts_with("POST "))
        };
        let tls = stream.get_mut();
        tls.write_all(response.as_bytes())?;
        tls.conn.send_close_notify();
        tls.flush()
    }
}

fn decode(encoding: &str, body: Vec<u8>) -> std::io::Result<Vec<u8>> {
    match encoding {
        "gzip" => {
            let mut whole = Vec::new();
            GzDecoder::new(&body[..]).read_to_end(&mut whole)?;
            Ok(whole)
        }
        "zstd" => {
            let mut child = Command::new("zstd")
                .args(["-d", "-q", "-c"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            child.stdin.take().unwrap().write_all(&body)?;
            let result = child.wait_with_output()?;
            if !result.status.success() {
                return Err(std::io::Error::other("compressed request"));
            }
            Ok(result.stdout)
        }
        _ => Ok(body),
    }
}

fn http(status: &str, kind: &str, headers: &str, data: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n{headers}connection: close\r\n\r\n{data}",
        data.len()
    )
}

fn json_reply(status: &str, data: &Value) -> String {
    http(status, "application/json", "", &data.to_string())
}

fn events(headers: &str, frames: &[Value]) -> String {
    let mut data = String::new();
    for frame in frames {
        data.push_str(&format!(
            "event: {}\ndata: {frame}\n\n",
            frame["type"].as_str().unwrap()
        ));
    }
    http("200 OK", "text/event-stream", headers, &data)
}

impl Service {
    fn answer(&self, path: &str, account: &str, data: &Value, post: bool) -> String {
        let mut state = self.0.lock().unwrap();
        let reset = Utc::now() + TimeDelta::hours(3);
        let full = state.full && account == "first";
        let used = if full { 100 } else { 10 };
        match path {
            "/api/hello" => json_reply("200 OK", &json!({})),
            "/api/oauth/profile" => json_reply(
                "200 OK",
                &json!({
                "account":{"uuid":ACCOUNT,"full_name":"Stand-in","display_name":"Stand-in",
                    "email":"owner@example.invalid","has_claude_max":true,"has_claude_pro":false,
                    "created_at":"2026-01-01T00:00:00Z"},
                "organization":{"uuid":ORG,"name":"Stand-in","organization_type":"claude_max",
                    "billing_type":"stripe_subscription","rate_limit_tier":"default_claude_max_5x",
                    "has_extra_usage_enabled":false,"subscription_status":"active"}}),
            ),
            "/api/oauth/usage" => {
                let window = |n, days| json!({"utilization":n,"resets_at":(reset+TimeDelta::days(days)).to_rfc3339()});
                json_reply(
                    "200 OK",
                    &json!({
                    "five_hour":window(used,0),"seven_day":window(5,5),
                    "seven_day_oauth_apps":null,"seven_day_opus":null,"seven_day_sonnet":null,
                    "limits":[{"kind":"session","group":"session","percent":used,"scope":null,
                        "resets_at":window(used,0)["resets_at"],"severity":"normal","is_active":true},
                        {"kind":"weekly_all","group":"weekly","percent":5,"scope":null,
                        "resets_at":window(5,5)["resets_at"],"severity":"normal","is_active":false}],
                    "extra_usage":{"is_enabled":false,"monthly_limit":null,"used_credits":null,"utilization":null}}),
                )
            }
            "/backend-api/wham/usage" | "/backend-api/api/codex/usage" => {
                let window = |n, seconds| {
                    json!({"used_percent":n,"limit_window_seconds":seconds,
                    "reset_after_seconds":10800,"reset_at":reset.timestamp()})
                };
                json_reply(
                    "200 OK",
                    &json!({"plan_type":"plus","rate_limit":{
                    "allowed":!full,"limit_reached":full,"primary_window":window(used,18000),
                    "secondary_window":window(5,604800)},
                    "credits":{"has_credits":false,"unlimited":false,"balance":"0"}}),
                )
            }
            "/v1/messages/count_tokens" => json_reply("200 OK", &json!({"input_tokens":1})),
            "/v1/messages" | "/backend-api/codex/responses" if post && !account.is_empty() => {
                let claude = path == "/v1/messages";
                let messages = if claude {
                    &data["messages"]
                } else {
                    &data["input"]
                };
                let last = messages
                    .as_array()
                    .and_then(|items| items.iter().rev().find(|item| item["role"] == "user"));
                let prompt = last.map(Value::to_string).unwrap_or_default();
                let compact = !claude
                    && messages.as_array().is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item["type"] == "compaction_trigger")
                    });
                if account == "first" && !compact && (state.full || prompt.contains("ProbeLimit")) {
                    state.full = true;
                    return if claude {
                        let reset = reset.timestamp();
                        let headers = format!(
                            "retry-after: 10800\r\n\
                            anthropic-ratelimit-unified-status: rejected\r\n\
                            anthropic-ratelimit-unified-reset: {reset}\r\n\
                            anthropic-ratelimit-unified-representative-claim: five_hour\r\n\
                            anthropic-ratelimit-unified-5h-status: rejected\r\n\
                            anthropic-ratelimit-unified-5h-reset: {reset}\r\n\
                            anthropic-ratelimit-unified-5h-utilization: 1.0\r\n\
                            anthropic-ratelimit-unified-7d-status: allowed\r\n\
                            anthropic-ratelimit-unified-7d-reset: {}\r\n\
                            anthropic-ratelimit-unified-7d-utilization: 0.05\r\n\
                            anthropic-ratelimit-unified-overage-status: rejected\r\n\
                            anthropic-ratelimit-unified-overage-disabled-reason: org_level_disabled\r\n",
                            reset + 432000
                        );
                        let body = json!({"type":"error","error":{"type":"rate_limit_error",
                            "message":"This request would exceed your account's rate limit."}});
                        http(
                            "429 Too Many Requests",
                            "application/json",
                            &headers,
                            &body.to_string(),
                        )
                    } else {
                        json_reply(
                            "429 Too Many Requests",
                            &json!({"error":{"type":"usage_limit_reached",
                            "message":"Usage limit reached","plan_type":"plus","resets_at":reset.timestamp()}}),
                        )
                    };
                }
                state.number += 1;
                let main = !compact && !state.marker.is_empty() && prompt.contains(&state.marker);
                let tokens = if main { state.input } else { 1 };
                let text = if main {
                    state.answered = true;
                    state.history = messages.to_string().contains("ProbeOrigin");
                    state.account = account.to_owned();
                    format!("Reply{}", state.marker)
                } else {
                    "Checkpoint".to_owned()
                };
                if compact {
                    state.compacted += 1;
                }
                if main || compact {
                    println!(
                        "loopback {account} model={} marker={} input={tokens} compaction={compact}",
                        data["model"],
                        if main {
                            state.marker.as_str()
                        } else {
                            "summary"
                        }
                    );
                }
                if claude {
                    claude_reply(data, state.number, tokens, &text, reset.timestamp())
                } else {
                    codex_reply(state.number, tokens, &text, compact)
                }
            }
            _ => json_reply("404 Not Found", &json!({})),
        }
    }
}

fn claude_reply(data: &Value, number: usize, tokens: u64, text: &str, reset: i64) -> String {
    let usage = json!({"input_tokens":tokens,"output_tokens":1,
        "cache_creation_input_tokens":0,"cache_read_input_tokens":0});
    let mut message = json!({"id":format!("msg_{number}"),"type":"message","role":"assistant",
        "model":data["model"],"stop_reason":null,"stop_sequence":null,"content":[],"usage":usage});
    let headers = format!(
        "anthropic-ratelimit-unified-status: allowed\r\n\
        anthropic-ratelimit-unified-reset: {reset}\r\n\
        anthropic-ratelimit-unified-representative-claim: five_hour\r\n\
        anthropic-ratelimit-unified-5h-status: allowed\r\n\
        anthropic-ratelimit-unified-5h-reset: {reset}\r\n\
        anthropic-ratelimit-unified-5h-utilization: 0.1\r\n\
        anthropic-ratelimit-unified-7d-status: allowed\r\n\
        anthropic-ratelimit-unified-7d-reset: {}\r\n\
        anthropic-ratelimit-unified-7d-utilization: 0.05\r\n\
        anthropic-ratelimit-unified-overage-status: rejected\r\n\
        anthropic-ratelimit-unified-overage-disabled-reason: org_level_disabled\r\n",
        reset + 432000
    );
    if data["stream"] != true {
        message["stop_reason"] = json!("end_turn");
        message["content"] = json!([{"type":"text","text":text}]);
        return http("200 OK", "application/json", &headers, &message.to_string());
    }
    events(
        &headers,
        &[
            json!({"type":"message_start","message":message}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","usage":usage,"delta":{"stop_reason":"end_turn","stop_sequence":null}}),
            json!({"type":"message_stop"}),
        ],
    )
}

fn codex_reply(number: usize, tokens: u64, text: &str, compact: bool) -> String {
    let id = format!("r{number}");
    let item = if compact {
        json!({"type":"compaction","id":format!("cmp_{number}"),"encrypted_content":"checkpoint"})
    } else {
        json!({"type":"message","role":"assistant","id":format!("m{number}"),
            "content":[{"type":"output_text","text":text}]})
    };
    let usage = json!({"input_tokens":tokens,"output_tokens":1,"total_tokens":tokens+1,
        "input_tokens_details":null,"output_tokens_details":null});
    events(
        "",
        &[
            json!({"type":"response.created","response":{"id":id}}),
            json!({"type":"response.output_item.done","item":item}),
            json!({"type":"response.completed","response":{"id":id,"usage":usage}}),
        ],
    )
}
