// Native protocol stub for the phone e2e. The relay and QUIC streams are real.
use std::{
    collections::HashSet,
    error::Error,
    sync::{Arc, Mutex},
    time::Duration,
};

use iroh::{
    Endpoint, EndpointId, RelayMode,
    endpoint::{Connection, RecvStream, SendStream, presets::Minimal},
};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use serde_json::{Value, json};

const ALPN: &[u8] = b"adehq/core/1";
const EPOCH: &str = "01a254bc-f780-7000-8000-5eed00000000";
const DEVICE: &str = "01a254bc-f780-7000-8000-5eed00000001";
const AT: &str = "2026-12-10T00:00:00.000Z";
const PROJECT: &str = "Relay projects fixture";
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

struct State {
    secret: Option<String>,
    paired: HashSet<EndpointId>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = Server::spawn(config).await?;
    let address = relay.http_addr().ok_or("Local relay has no address")?;
    let url = format!("http://{address}").parse::<iroh::RelayUrl>()?;
    if std::env::args().nth(1).as_deref() == Some("--relay-only") {
        println!("{}", json!({ "relay": url.to_string() }));
        return std::future::pending().await;
    }
    let endpoint = Endpoint::builder(Minimal)
        .relay_mode(RelayMode::Custom(url.clone().into()))
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    tokio::time::timeout(Duration::from_secs(15), endpoint.online()).await?;
    let state = Arc::new(Mutex::new(State {
        secret: Some(std::env::var("ADE_TEST_PAIR_SECRET")?),
        paired: HashSet::new(),
    }));
    let build = std::env::var("ADE_TEST_UI_BUILD")?;
    println!(
        "{}",
        json!({ "endpoint": endpoint.id().to_string(), "relay": url.to_string() })
    );

    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        let build = build.clone();
        tokio::spawn(async move {
            if let Ok(connection) = incoming.await {
                let _ = serve(connection, state, &build).await;
            }
        });
    }
    Ok(())
}

async fn read(recv: &mut RecvStream, limit: u32) -> Result<Value> {
    let mut header = [0; 4];
    recv.read_exact(&mut header).await?;
    let length = u32::from_be_bytes(header);
    if length == 0 || length > limit {
        return Err("invalid frame length".into());
    }
    let mut body = vec![0; length as usize];
    recv.read_exact(&mut body).await?;
    if body[0] != 0 {
        return Err("invalid frame type".into());
    }
    Ok(serde_json::from_slice(&body[1..])?)
}

async fn write(send: &mut SendStream, value: Value) -> Result<()> {
    let body = serde_json::to_vec(&value)?;
    send.write_all(&u32::try_from(body.len() + 1)?.to_be_bytes())
        .await?;
    send.write_all(&[0]).await?;
    send.write_all(&body).await?;
    Ok(())
}

async fn serve(connection: Connection, state: Arc<Mutex<State>>, build: &str) -> Result<()> {
    let peer = connection.remote_id();
    let (mut send, mut recv) = connection.accept_bi().await?;
    let hello = read(&mut recv, 65_537).await?;
    if hello["t"] != "hello"
        || hello["auth"].get("proof").is_some()
        || !hello["protocol"]["versions"]
            .as_array()
            .is_some_and(|versions| versions.contains(&json!(1)))
    {
        return Err("invalid hello".into());
    }

    let pairing = hello["auth"]["scheme"] == "remote-pairing";
    let paired = state
        .lock()
        .map_err(|_| "pairing state poisoned")?
        .paired
        .contains(&peer);
    if !pairing && !(hello["auth"]["scheme"] == "remote-session" && paired) {
        write(
            &mut send,
            json!({
                "t": "bye", "code": "unauthenticated", "message": "", "reconnect_after_ms": null
            }),
        )
        .await?;
        send.finish()?;
        let _ = send.stopped().await;
        return Ok(());
    }

    let core = json!({
        "instance_id": EPOCH, "version": "0.1.0", "build": build,
        "state": "ready", "boot": "test", "started_at": AT
    });
    let (principal, grants) = if pairing {
        (
            json!({"kind": "pairing", "via": "remote-pairing"}),
            json!([{"ops": ["remote.pair"], "scope": {"kind": "all"}}]),
        )
    } else {
        (
            json!({"kind": "phone", "via": "remote-session", "device_id": DEVICE}),
            json!([{"ops": ["core.status", "events.subscribe"], "scope": {"kind": "all"}}]),
        )
    };
    write(
        &mut send,
        json!({
            "t": "welcome", "protocol": 1, "core": core, "principal": principal,
            "features": [], "grants": grants,
            "limits": {
                "max_frame_bytes": 4194304, "max_inflight": 64, "max_input_bytes": 65536,
                "input_queue_bytes": 262144, "max_snapshot_bytes": 2097152,
                "journal_events": 8192, "journal_ms": 600000, "max_sub_pending": 1024,
                "max_outbound_bytes": 8388608, "hello_timeout_ms": 10000
            }
        }),
    )
    .await?;

    let mut cursor_expired = false;
    loop {
        let request = read(&mut recv, 4_194_305).await?;
        let id = request["id"].as_u64().ok_or("missing request id")?;
        let args = &request["args"];
        let result = match (pairing, request["op"].as_str()) {
            (true, Some("remote.pair")) => {
                let mut state = state.lock().map_err(|_| "pairing state poisoned")?;
                let secret = args["secret"].as_str();
                if secret.is_some()
                    && secret == state.secret.as_deref()
                    && args.get("code").is_none()
                    && args["name"].as_str().is_some_and(|name| !name.is_empty())
                {
                    state.secret = None;
                    state.paired.insert(peer);
                    Ok(json!({ "device_id": DEVICE }))
                } else {
                    Err("pairing_code_invalid")
                }
            }
            (false, Some("core.status")) => Ok(json!({"core": core, "projects_root": "/projects"})),
            (false, Some("events.subscribe")) if args.get("cursor").is_some() => {
                cursor_expired = true;
                Err("cursor_expired")
            }
            (false, Some("events.subscribe")) => Ok(json!({
                "sub": 0, "cursor": {"epoch": EPOCH, "ev": 0},
                "snapshot": { "projects": [{
                    "id": DEVICE, "key": "relay-fixture",
                    "name": if cursor_expired { "Relay projects after resync" } else { PROJECT },
                    "path": "/projects/relay-fixture",
                    "canonical_path": "/projects/relay-fixture", "common_dir": "/projects/relay-fixture/.git",
                    "default_branch": "main", "state": "ok", "origin": {"kind": "local"},
                    "summary": {
                        "worktrees": {"total": 1, "sibling": 0, "external": 0, "missing": 0, "possible_survivors": 0},
                        "terminals": {"running": 0}
                    },
                    "added_at": AT
                }] }
            })),
            (false, Some("events.unsubscribe")) => Ok(json!({})),
            _ => Err("permission_denied"),
        };
        let reply = match result {
            Ok(result) => json!({"t": "res", "id": id, "ev": 0, "ok": true, "result": result}),
            Err(code) => json!({
                "t": "res", "id": id, "ev": 0, "ok": false,
                "error": {"code": code, "message": "", "retryable": false, "admitted": false, "details": {}}
            }),
        };
        write(&mut send, reply).await?;
    }
}
