use std::{net::TcpStream, thread, time::Duration};

use ade_platform::{
    Platform,
    fake::{FakeConfig, FakeHandle, platform},
};
use serde_json::{Value, json};
use tungstenite::{client, client::IntoClientRequest, http::HeaderMap};

use super::*;
use crate::{
    ipc::default_limits,
    supervisor::{LoopbackOptions, Options, StartError, run_with_limits},
    wire::session::Limits,
};

const ORIGIN: &str = "http://ade-test.invalid";
const BOUND: Duration = Duration::from_secs(5);

struct Fixture {
    _root: tempfile::TempDir,
    machine: FakeHandle,
    task: Option<thread::JoinHandle<Result<(), StartError>>>,
    port: u16,
    token: String,
}

impl Fixture {
    fn start(limits: Limits) -> Self {
        Self::start_with(limits, |_, _| {})
    }

    fn start_with(limits: Limits, seed: impl FnOnce(&Platform, &FakeHandle)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let port_file = root.path().join("port.json");
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        seed(&platform, &machine);
        let loopback = LoopbackOptions {
            test_root: root.path().into(),
            port_file: port_file.clone(),
            origin: ORIGIN.into(),
        };
        let task = thread::Builder::new()
            .name("service-test-websocket".into())
            .spawn(move || {
                run_with_limits(
                    platform,
                    Options {
                        loopback: Some(loopback),
                    },
                    limits,
                )
            })
            .unwrap();
        let deadline = Instant::now() + BOUND;
        let record = loop {
            if let Ok(bytes) = std::fs::read(&port_file)
                && let Ok(record) = serde_json::from_slice::<Value>(&bytes)
            {
                break record;
            }
            assert!(
                !task.is_finished(),
                "service exited before publishing its port file"
            );
            assert!(
                Instant::now() < deadline,
                "loopback port file was not published"
            );
            thread::sleep(Duration::from_millis(10));
        };
        Self {
            _root: root,
            machine,
            task: Some(task),
            port: record["port"].as_u64().unwrap().try_into().unwrap(),
            token: record["token"].as_str().unwrap().into(),
        }
    }

    fn connect(
        &self,
        origin: &str,
    ) -> Result<
        WebSocket<TcpStream>,
        Box<HandshakeError<tungstenite::handshake::client::ClientHandshake<TcpStream>>>,
    > {
        self.connect_with_headers(origin, |_| {})
    }

    fn connect_with_headers(
        &self,
        origin: &str,
        edit_headers: impl FnOnce(&mut HeaderMap),
    ) -> Result<
        WebSocket<TcpStream>,
        Box<HandshakeError<tungstenite::handshake::client::ClientHandshake<TcpStream>>>,
    > {
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port);
        let stream = TcpStream::connect_timeout(&addr.into(), BOUND).unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        stream.set_write_timeout(Some(BOUND)).unwrap();
        stream.set_nodelay(true).unwrap();
        let mut request = format!("ws://{addr}/").into_client_request().unwrap();
        request
            .headers_mut()
            .insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        edit_headers(request.headers_mut());
        client(request, stream)
            .map(|(socket, response)| {
                assert_eq!(
                    response.headers()[header::SEC_WEBSOCKET_PROTOCOL],
                    "ade-core.1"
                );
                socket
            })
            .map_err(Box::new)
    }

    fn greet(&self, socket: &mut WebSocket<TcpStream>) -> Value {
        send(socket, &hello(&self.token, json!([1])));
        let response = read(socket);
        assert_eq!(response["t"], "welcome", "{response}");
        response
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished() {
                let _ = self.machine.another_instance().lifetime.stop(BOUND);
            }
            if task.is_finished() {
                let _ = task.join();
            }
        }
    }
}

fn hello(token: &str, versions: Value) -> Value {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/core-ipc/session.valid.json"
    ))
    .unwrap();
    let mut hello = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "hello from a test browser over the loopback carrier")
        .unwrap()["message"]
        .clone();
    hello["protocol"]["versions"] = versions;
    hello["features"] = json!(["future-thing"]);
    hello["auth"]["proof"] = json!(token);
    hello
}

fn send(socket: &mut WebSocket<TcpStream>, frame: &Value) {
    socket
        .send(Message::Text(frame.to_string().into()))
        .unwrap();
}

fn read(socket: &mut WebSocket<TcpStream>) -> Value {
    let frame = socket.read().expect("server frame");
    serde_json::from_str(frame.to_text().expect("JSON text frame")).unwrap()
}

fn request(socket: &mut WebSocket<TcpStream>, id: u32, op: &str, args: Value) -> Value {
    send(
        socket,
        &json!({"t": "req", "id": id, "op": op, "args": args}),
    );
    let response = read(socket);
    assert_eq!(response["id"], id, "{response}");
    response
}

fn closed(socket: &mut WebSocket<TcpStream>, code: &str, websocket_code: u16) -> Value {
    let bye = read(socket);
    assert_eq!(bye["t"], "bye");
    assert_eq!(bye["code"], code, "{bye}");
    let frame = socket.read().expect("close frame");
    assert!(
        matches!(frame, Message::Close(Some(frame)) if u16::from(frame.code) == websocket_code)
    );
    bye
}

fn status(fixture: &Fixture, socket: &mut WebSocket<TcpStream>) -> Value {
    let welcome = fixture.greet(socket);
    let deadline = Instant::now() + BOUND;
    loop {
        let response = request(socket, 1, "core.status", json!({}));
        if response["result"]["core"]["state"] != "starting" {
            assert_eq!(
                response["result"]["core"]["instance_id"],
                welcome["core"]["instance_id"]
            );
            return response;
        }
        assert!(
            Instant::now() < deadline,
            "core did not finish opening the store"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn websocket_hello_checks_origin_token_and_version() {
    let fixture = Fixture::start(default_limits());
    let denied = fixture.connect("http://other.invalid").unwrap_err();
    assert!(
        matches!(*denied, HandshakeError::Failure(WsError::Http(response)) if response.status() == 403)
    );

    let mut unauthorized = fixture.connect(ORIGIN).unwrap();
    send(
        &mut unauthorized,
        &hello("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", json!([1])),
    );
    closed(&mut unauthorized, "unauthenticated", 1008);

    let mut bad_version = fixture.connect(ORIGIN).unwrap();
    send(&mut bad_version, &hello(&fixture.token, json!([2, 3])));
    assert_eq!(
        closed(&mut bad_version, "unsupported_version", 4002)["details"]["supported"],
        json!([1])
    );

    let mut socket = fixture.connect(ORIGIN).unwrap();
    let welcome = fixture.greet(&mut socket);
    assert_eq!(welcome["protocol"], 1);
    assert_eq!(welcome["features"], json!([]));
    assert_eq!(
        welcome["principal"],
        json!({"kind": "owner", "via": "loopback-token"})
    );
}

#[test]
fn websocket_refuses_a_wrong_host() {
    let fixture = Fixture::start(default_limits());
    let error = fixture
        .connect_with_headers(ORIGIN, |headers| {
            headers.insert(header::HOST, HeaderValue::from_static("other.invalid"));
        })
        .unwrap_err();
    assert!(
        matches!(*error, HandshakeError::Failure(WsError::Http(response)) if response.status() == StatusCode::FORBIDDEN)
    );
}

#[test]
fn websocket_requires_the_subprotocol_header() {
    let fixture = Fixture::start(default_limits());
    let error = fixture
        .connect_with_headers(ORIGIN, |headers| {
            headers.remove(header::SEC_WEBSOCKET_PROTOCOL);
        })
        .unwrap_err();
    assert!(
        matches!(*error, HandshakeError::Failure(WsError::Http(response)) if response.status() == StatusCode::BAD_REQUEST)
    );
}

#[test]
fn websocket_reports_unknown_and_invalid_requests_without_closing() {
    let fixture = Fixture::start(default_limits());
    let mut socket = fixture.connect(ORIGIN).unwrap();
    fixture.greet(&mut socket);
    let denied = request(&mut socket, 1, "unavailable.operation", json!({}));
    assert_eq!(denied["error"]["code"], "unknown_op");
    let invalid = request(&mut socket, 2, "core.status", json!({"verbose": true}));
    assert_eq!(invalid["error"]["code"], "invalid_argument");
    // The empty-object constraint applies to the whole args object.
    assert_eq!(invalid["error"]["details"]["pointer"], "/args");
    assert_eq!(
        request(&mut socket, 3, "core.status", json!({}))["ok"],
        true
    );
}

#[test]
fn websocket_enforces_pre_and_post_welcome_limits_and_rejects_client_binary() {
    let fixture = Fixture::start(Limits {
        max_frame_bytes: 4096,
        ..default_limits()
    });
    let mut oversized_hello = fixture.connect(ORIGIN).unwrap();
    oversized_hello
        .send(Message::Text("x".repeat(65_537).into()))
        .unwrap();
    assert_eq!(
        closed(&mut oversized_hello, "frame_too_large", 1009)["details"]["limit"],
        65_536
    );

    let mut socket = fixture.connect(ORIGIN).unwrap();
    let welcome = fixture.greet(&mut socket);
    assert_eq!(welcome["limits"]["max_frame_bytes"], 4096);
    socket.send(Message::Text("x".repeat(4097).into())).unwrap();
    assert_eq!(
        closed(&mut socket, "frame_too_large", 1009)["details"]["limit"],
        4096
    );

    let mut binary = fixture.connect(ORIGIN).unwrap();
    fixture.greet(&mut binary);
    binary.send(Message::Binary(vec![1, 2, 3].into())).unwrap();
    assert_eq!(
        closed(&mut binary, "bad_frame", 4003)["details"]["reason"],
        "client_binary"
    );
}

#[test]
fn websocket_snapshot_replay_live_and_lag_fence_share_the_response_order() {
    let fixture = Fixture::start(Limits {
        max_sub_pending: 2,
        ..default_limits()
    });
    let mut writer = fixture.connect(ORIGIN).unwrap();
    status(&fixture, &mut writer);
    let mut reader = fixture.connect(ORIGIN).unwrap();
    fixture.greet(&mut reader);

    let snapshot = request(
        &mut reader,
        1,
        "events.subscribe",
        json!({"topics": ["core"], "snapshot": true}),
    );
    assert_eq!(
        snapshot["result"]["snapshot"]["core"]["core"]["state"],
        request(&mut writer, 2, "core.status", json!({}))["result"]["core"]["state"]
    );
    let initial = snapshot["result"]["cursor"].clone();
    assert_eq!(snapshot["ev"], initial["ev"]);

    let latest = request(&mut writer, 3, "core.reload_environment", json!({}));
    let live = read(&mut reader);
    assert_eq!(live["name"], "core.updated");
    assert_eq!(live["ev"], latest["ev"]);
    let sub = snapshot["result"]["sub"].clone();
    assert_eq!(
        request(&mut reader, 2, "events.unsubscribe", json!({"sub": sub}))["result"]["sub"],
        sub
    );

    let resume = request(
        &mut reader,
        3,
        "events.subscribe",
        json!({"topics": ["core"], "cursor": initial}),
    );
    assert_eq!(resume["result"]["cursor"], initial);
    let replayed = read(&mut reader);
    assert_eq!(replayed["ev"], live["ev"]);
    let latest = request(&mut writer, 4, "core.reload_environment", json!({}));
    assert_eq!(read(&mut reader)["ev"], latest["ev"]);
    let sub = resume["result"]["sub"].clone();
    request(&mut reader, 4, "events.unsubscribe", json!({"sub": sub}));
    request(&mut writer, 5, "core.reload_environment", json!({}));

    send(
        &mut reader,
        &json!({"t": "req", "id": 5, "op": "events.subscribe", "args": {"topics": ["core"], "cursor": initial}}),
    );
    send(
        &mut reader,
        &json!({"t": "req", "id": 6, "op": "core.status", "args": {}}),
    );
    assert_eq!(read(&mut reader)["id"], 5);
    let fence = read(&mut reader);
    assert_eq!(fence["name"], "events.lagged");
    assert_eq!(fence["data"]["cursor"], initial);
    assert_eq!(read(&mut reader)["id"], 6);
    let expired = request(
        &mut reader,
        7,
        "events.subscribe",
        json!({
            "topics": ["core"], "cursor": {"epoch": "01a254bc-f780-7000-8000-5eed00000000", "ev": 0}
        }),
    );
    assert_eq!(expired["error"]["code"], "cursor_expired");
}

#[test]
fn websocket_oversized_snapshot_returns_a_small_error_without_subscribing() {
    let fixture = Fixture::start(Limits {
        max_frame_bytes: 380,
        ..default_limits()
    });
    let mut socket = fixture.connect(ORIGIN).unwrap();
    fixture.greet(&mut socket);
    let response = request(
        &mut socket,
        1,
        "events.subscribe",
        json!({"topics": ["core"], "snapshot": true}),
    );
    assert_eq!(
        response["error"]["code"], "response_too_large",
        "{response}"
    );
    assert_eq!(response["error"]["details"]["limit"], 380);
    let unsubscribed = request(&mut socket, 2, "events.unsubscribe", json!({"sub": 1}));
    assert_eq!(unsubscribed["error"]["code"], "not_found");
}

#[test]
fn websocket_retry_reads_the_committed_receipt_after_the_worktree_is_gone() {
    use crate::{
        ipc::Receipt,
        store::{
            Completion, OperationProgress, OperationRequest, OperationScope, OperationTarget,
            Store, hash_arguments,
        },
        supervisor::now,
        wire::{
            common::{Principal, PrincipalKind},
            terminals::Survivors,
        },
    };
    use uuid::Uuid;

    let operation = Uuid::now_v7();
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/core-ipc/worktrees.valid.json"
    ))
    .unwrap();
    let fixture = |name: &str| {
        examples["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap()["message"]
            .clone()
    };
    let mut remove = fixture("worktree.remove request");
    remove["op_id"] = json!(operation);
    let result = fixture("worktree.remove response, merged and branch deleted")["result"].clone();
    let core = Fixture::start_with(default_limits(), |platform, _| {
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let worktree = remove["args"]["worktree_id"].as_str().unwrap();
        assert!(store.worktree(worktree).unwrap().is_none());
        let receipt = Receipt {
            request: OperationRequest {
                op_id: operation,
                op: "worktree.remove".into(),
                args_hash: hash_arguments(remove["args"].as_object().unwrap()).unwrap(),
                target: Some(OperationTarget {
                    kind: "worktree".into(),
                    id: worktree.into(),
                }),
                scope: OperationScope::default(),
                principal: Principal {
                    kind: PrincipalKind::Owner,
                    via: crate::wire::common::AuthScheme::Peer,
                    role_id: None,
                    project_id: None,
                    generation: None,
                    device_id: None,
                },
                core_instance: Uuid::now_v7().to_string(),
            },
        };
        let progress = OperationProgress {
            phase: Some("removed".into()),
            plan: None,
            trees: vec![],
            unit_kind: None,
            survivors: Survivors::None,
        };
        assert_eq!(receipt.admit(&mut store, &progress, &[]).unwrap(), None);
        let completion = Completion::Succeeded(result.as_object().unwrap().clone());
        store
            .update_operation(operation, &progress, Some(&completion), now(), &[])
            .unwrap();
    });
    let mut lost = core.connect(ORIGIN).unwrap();
    assert_eq!(status(&core, &mut lost)["result"]["core"]["state"], "ready");
    send(&mut lost, &remove);
    drop(lost);

    let mut retry = core.connect(ORIGIN).unwrap();
    core.greet(&mut retry);
    let updated = request(&mut retry, 10, "core.reload_environment", json!({}));
    send(&mut retry, &remove);
    let response = read(&mut retry);
    assert_eq!(response["result"], result, "{response}");
    assert_eq!(response["ev"], updated["ev"]);
    let state = request(&mut retry, 11, "operation.get", json!({"op_id": operation}));
    assert_eq!(state["result"]["operation"]["state"], "succeeded");
    assert_eq!(state["result"]["operation"]["result"], result);

    remove["args"]["delete_branch"] = json!(false);
    send(&mut retry, &remove);
    let conflict = read(&mut retry);
    assert_eq!(conflict["error"]["code"], "op_id_conflict", "{conflict}");
    assert_eq!(conflict["error"]["details"]["op"], "worktree.remove");
    assert_eq!(conflict["error"]["admitted"], false);
}
