//! The loopback Anthropic service for the isolated ADE-1206 carrier.

use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Instant,
};

use chrono::{SecondsFormat, TimeDelta, Utc};
use flate2::read::GzDecoder;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};

use super::Core;

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const ORGANIZATION: &str = "00000000-0000-4000-8000-000000000002";
const WORD: &str = "attachment-proof";
static NEXT_MESSAGE: AtomicU64 = AtomicU64::new(1);

pub(super) fn account(core: &mut Core) -> Value {
    let created = core.write(
        "account.create",
        json!({"client": "claude_code", "label": WORD, "kind": "subscription", "overage": "none"}),
    );
    let account = &created["account"];
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    let expires = (Utc::now() + TimeDelta::days(1)).timestamp_millis();
    let saved = json!({"organizationUuid": ORGANIZATION, "claudeAiOauth": {
        "accessToken": WORD, "refreshToken": WORD, "expiresAt": expires,
        "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
        "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"
    }});
    fs::write(home.join(".credentials.json"), saved.to_string()).unwrap();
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
    assert_eq!(checked["account"]["sign_in"]["state"], "signed_in");
    id
}

type Observe = dyn Fn(Instant, &str, &Value) -> Option<Value> + Send + Sync;

pub(super) fn start(
    observe: impl Fn(Instant, &str, &Value) -> Option<Value> + Send + Sync + 'static,
) {
    let files = PathBuf::from(
        std::env::var("ADE_STAND_IN").expect("the isolated Claude carrier sets ADE_STAND_IN"),
    );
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
    let observe: Arc<Observe> = Arc::new(observe);
    let listener = TcpListener::bind("127.0.0.1:443").unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let config = config.clone();
            let observe = observe.clone();
            thread::spawn(move || {
                if let Err(error) = serve(stream.unwrap(), config, &*observe) {
                    eprintln!(
                        "Claude attachment stand-in connection ended: {:?}",
                        error.kind()
                    );
                }
            });
        }
    });
}

fn serve(stream: TcpStream, config: Arc<ServerConfig>, observe: &Observe) -> io::Result<()> {
    let connection = ServerConnection::new(config).map_err(io::Error::other)?;
    let mut stream = BufReader::new(StreamOwned::new(connection, stream));
    let mut request = String::new();
    stream.read_line(&mut request)?;
    let received_at = Instant::now();
    let Some(target) = request.split_whitespace().nth(1) else {
        return Ok(());
    };
    let path = target.split('?').next().unwrap_or_default();
    let (mut length, mut gzip) = (0, false);
    loop {
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "content-encoding" => gzip = value.trim() == "gzip",
            _ => {}
        }
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    if gzip {
        let mut decoded = Vec::new();
        GzDecoder::new(&bytes[..]).read_to_end(&mut decoded)?;
        bytes = decoded;
    }
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let tool = observe(received_at, path, &body);
    let reply = match path {
        "/api/hello" => json_answer("200 OK", json!({})),
        "/api/oauth/profile" => json_answer(
            "200 OK",
            json!({
                "account": {"uuid": ACCOUNT, "full_name": "Stand-in",
                    "display_name": "Stand-in", "email": "owner@example.invalid",
                    "has_claude_max": true, "has_claude_pro": false,
                    "created_at": "2026-01-01T00:00:00Z"},
                "organization": {"uuid": ORGANIZATION, "name": "Stand-in",
                    "organization_type": "claude_max", "billing_type": "stripe_subscription",
                    "rate_limit_tier": "default_claude_max_5x", "subscription_status": "active"}
            }),
        ),
        "/api/oauth/usage" => {
            let window = |utilization: u64, duration: TimeDelta| {
                json!({"utilization": utilization,
                "resets_at": (Utc::now() + duration).to_rfc3339_opts(SecondsFormat::Secs, true)})
            };
            let row = |kind: &str, group: &str, percent, reset| {
                json!({
                    "kind": kind, "group": group, "percent": percent, "resets_at": reset,
                    "severity": "normal", "is_active": group == "session", "scope": null
                })
            };
            let five_hour = window(10, TimeDelta::hours(3));
            let seven_day = window(5, TimeDelta::days(5));
            json_answer(
                "200 OK",
                json!({
                    "limits": [row("session", "session", 10, &five_hour["resets_at"]),
                        row("weekly", "all", 5, &seven_day["resets_at"])],
                    "five_hour": five_hour,
                    "seven_day": seven_day,
                    "seven_day_oauth_apps": null, "seven_day_opus": null,
                    "extra_usage": {"is_enabled": false, "monthly_limit": null,
                        "used_credits": null, "utilization": null}
                }),
            )
        }
        "/v1/messages/count_tokens" => json_answer("200 OK", json!({"input_tokens": 1})),
        "/v1/messages" => messages(&body, tool),
        _ => json_answer("404 Not Found", json!({})),
    };
    let tls = stream.get_mut();
    tls.write_all(reply.as_bytes())?;
    tls.conn.send_close_notify();
    tls.flush()
}

fn json_answer(status: &str, body: Value) -> String {
    answer(status, "application/json", "", &body.to_string())
}

fn answer(status: &str, kind: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n{headers}connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn messages(body: &Value, tool: Option<Value>) -> String {
    let number = NEXT_MESSAGE.fetch_add(1, Ordering::Relaxed);
    let (block, empty, delta, end) = if let Some(tool) = tool {
        let delta = json!({"type": "input_json_delta", "partial_json": tool["input"].to_string()});
        let mut empty = tool.clone();
        empty["input"] = json!({});
        (tool, empty, delta, "tool_use")
    } else {
        (
            json!({"type": "text", "text": "ok"}),
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": "ok"}),
            "end_turn",
        )
    };
    let usage = json!({"input_tokens": 1, "output_tokens": 1});
    let mut message = json!({"id": format!("msg_{number}"), "type": "message",
        "role": "assistant", "model": body["model"], "stop_reason": null,
        "stop_sequence": null, "content": [], "usage": usage});
    let reset = (Utc::now() + TimeDelta::hours(3)).timestamp();
    let week = (Utc::now() + TimeDelta::days(5)).timestamp();
    let windows = format!(
        "anthropic-ratelimit-unified-status: allowed\r\n\
         anthropic-ratelimit-unified-reset: {reset}\r\n\
         anthropic-ratelimit-unified-representative-claim: 0.1\r\n\
         anthropic-ratelimit-unified-5h-status: allowed\r\n\
         anthropic-ratelimit-unified-5h-reset: {reset}\r\n\
         anthropic-ratelimit-unified-5h-utilization: 0.1\r\n\
         anthropic-ratelimit-unified-7d-status: allowed\r\n\
         anthropic-ratelimit-unified-7d-reset: {week}\r\n\
         anthropic-ratelimit-unified-7d-utilization: 0.05\r\n\
         anthropic-ratelimit-unified-fallback-percentage: 0.5\r\n\
         anthropic-ratelimit-unified-overage-status: rejected\r\n\
         anthropic-ratelimit-unified-overage-disabled-reason: org_level_disabled\r\n"
    );
    if body["stream"] != true {
        message["stop_reason"] = json!(end);
        message["content"] = json!([block]);
        return answer("200 OK", "application/json", &windows, &message.to_string());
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
    answer("200 OK", "text/event-stream", &windows, &events.concat())
}
