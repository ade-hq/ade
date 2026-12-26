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

    fn start_with(limits: Limits, seed: impl FnOnce(&mut Platform, &FakeHandle)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let port_file = root.path().join("port.json");
        let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        seed(&mut platform, &machine);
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
                    set: None,
                    session: None,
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

#[test]
fn control_sets_mode_and_consent_over_the_owner_connection() {
    use ade_platform::{BaseEnvironment, Environment, PlatformError, ShellInfo, Shells};
    use rusqlite::{Connection, params};
    use std::{ffi::OsStr, fs, path::PathBuf};
    use uuid::Uuid;

    struct FixtureShells {
        delegate: Arc<dyn Shells>,
        claude: PathBuf,
    }

    impl Shells for FixtureShells {
        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.delegate.default_shell()
        }
        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.delegate.available()
        }
        fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
            self.delegate.base_environment(refresh)
        }
        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<PathBuf, PlatformError> {
            if name == "claude" {
                Ok(self.claude.clone())
            } else {
                self.delegate.resolve_program(name, env)
            }
        }
    }

    let project_id = Uuid::now_v7().to_string();
    let mut registry = None;
    let fixture = Fixture::start_with(default_limits(), |platform, machine| {
        let paths = &platform.paths;
        let cwd = paths.projects_root_default().join("fixture");
        let git = cwd.join(".git");
        fs::create_dir_all(&git).unwrap();
        let home = paths.home().join(".claude");
        fs::create_dir_all(&home).unwrap();
        let claude = machine.root().join("bin").join("claude");
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        fs::write(&claude, "").unwrap();
        let config_directory = home.clone();
        machine.register_program(
            &claude,
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                } else if args == ["auth", "status"] {
                    let status =
                        json!({"configDirectory":config_directory,"authMethod":"claude.ai"});
                    process.write_out(status.to_string().as_bytes()).unwrap();
                } else if crate::claude_answers::asked(&args) {
                    crate::claude_answers::answer(&process);
                } else {
                    let _ = process.sleep(Duration::from_secs(60));
                }
            }),
        );

        let guard = platform.lifetime.acquire_instance().unwrap();
        let _store = crate::store::Store::open(paths.as_ref(), &guard).unwrap();
        let database = Connection::open(paths.dirs().state.join("ade.sqlite3")).unwrap();
        database.busy_timeout(BOUND).unwrap();
        let cwd = paths.canonicalize(&cwd).unwrap();
        let git = paths.canonicalize(&git).unwrap();
        database.execute(
            "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
             VALUES (?1,'fixture','Fixture',?2,?2,?3,?4,?5,'ok',1,1)",
            params![project_id,cwd.as_str(),paths.file_id(cwd.as_path()).unwrap().as_str(),git.as_str(),
                    paths.file_id(git.as_path()).unwrap().as_str()],
        ).unwrap();
        registry = Some((database, home));
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells.clone(),
            claude,
        });
    });
    let (database, home) = registry.unwrap();
    let mut plain = fixture.connect(ORIGIN).unwrap();
    let mut old_hello = hello(&fixture.token, json!([1]));
    old_hello["features"] = json!(["agents", "control"]);
    send(&mut plain, &old_hello);
    assert_eq!(read(&mut plain)["features"], json!(["agents"]));
    let mut control = fixture.connect(ORIGIN).unwrap();
    let mut control_hello = hello(&fixture.token, json!([1]));
    control_hello["features"] = json!(["agents", "accounts", "control"]);
    send(&mut control, &control_hello);
    assert_eq!(read(&mut control)["features"], control_hello["features"]);
    let deadline = Instant::now() + BOUND;
    loop {
        let status = request(&mut control, 1, "core.status", json!({}));
        if status["result"]["core"]["state"] == "ready" {
            break;
        }
        assert_eq!(status["result"]["core"]["state"], "starting", "{status}");
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(10));
    }

    let read_ok = |socket: &mut WebSocket<TcpStream>, op, args| {
        let response = request(socket, 2, op, args);
        assert_eq!(response["ok"], true, "{response}");
        response["result"].clone()
    };
    let write = |socket: &mut WebSocket<TcpStream>, op, args| {
        send(
            socket,
            &json!({"t":"req","id":3,"op":op,"op_id":Uuid::now_v7(),"args":args}),
        );
        read(socket)
    };
    let registered = write(
        &mut control,
        "account.register",
        json!({
            "client":"claude_code","path":home,"kind":"subscription","label":"Fixture",
        }),
    );
    assert_eq!(registered["ok"], true, "{registered}");
    let account_id = registered["result"]["account"]["id"].as_str().unwrap();
    let first_args = json!({"project_id":project_id,"role":{"key":"agent","title":"Agent"},
                            "client":"claude_code","account_id":account_id});
    let first = write(&mut control, "agent.start", first_args.clone());
    assert_eq!(first["ok"], true, "{first}");
    let role_id = &first["result"]["role"]["id"];
    let started_at: i64 = database
        .query_row(
            "SELECT started_at FROM generations WHERE terminal_id = ?1 AND n = 1",
            [first["result"]["terminal"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let spawned_at = crate::supervisor::timestamp(started_at);
    assert_eq!(
        first["result"]["role"]["control"],
        json!({
            "set":"agent","started_by":{"kind":"owner"},"keep":null,
            "launch":{"generation":1,"state":"spawned","spawned_at":spawned_at,"at":spawned_at},
        })
    );
    let list = read_ok(&mut plain, "role.list", json!({"project_id":project_id}));
    assert!(list["roles"][0].get("control").is_none());
    let unknown = request(
        &mut plain,
        2,
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"team"}),
    );
    assert_eq!(unknown["error"]["code"], "unknown_op", "{unknown}");
    let screen = read_ok(
        &mut control,
        "terminal.read",
        json!({"terminal_id": first["result"]["terminal"]["id"]}),
    );
    assert_eq!(screen["terminal"]["id"], first["result"]["terminal"]["id"]);
    assert_eq!(screen["screen"], "normal");
    assert!(screen["seq"].is_u64());
    assert!(
        screen["lines"]
            .as_array()
            .is_some_and(|lines| lines.iter().all(Value::is_string))
    );
    assert_eq!(screen["truncated"], false);

    let team = read_ok(
        &mut control,
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"team"}),
    );
    assert_eq!(team["project"]["agent_mode"], "team");
    let mut wrong_set = first_args;
    wrong_set["control"] = json!({"set":"lead"});
    let fixed = write(&mut control, "agent.start", wrong_set);
    assert_eq!(fixed["error"]["code"], "invalid_argument", "{fixed}");
    assert_eq!(fixed["error"]["details"]["reason"], "set_fixed");
    let second = write(
        &mut control,
        "agent.start",
        json!({
            "project_id":project_id,"role":{"key":"design","title":"Design"},"client":"claude_code",
            "account_id":account_id,"control":{"set":"reviewer"},
        }),
    );
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["result"]["role"]["control"]["set"], "reviewer");
    let conflict = request(
        &mut control,
        2,
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"single"}),
    );
    assert_eq!(conflict["error"]["code"], "conflict", "{conflict}");
    assert_eq!(conflict["error"]["details"]["state"], "several_roles");
    let projects = read_ok(&mut control, "project.list", json!({}));
    assert_eq!(projects["projects"][0]["agent_mode"], "team");
    assert_eq!(
        projects["projects"][0]["summary"]["terminals"]["running"],
        2
    );
    let role = read_ok(
        &mut control,
        "role.set_control",
        json!({"role_id":role_id,"set":"lead"}),
    );
    assert_eq!(role["role"]["control"]["set"], "lead");
    let status = read_ok(&mut control, "core.status", json!({}));
    assert_eq!(status["sandbox"]["worktree"]["available"], false);
    let enabled = read_ok(
        &mut control,
        "role.set_sandbox",
        json!({"role_id":role_id,"sandbox":"worktree"}),
    );
    assert_eq!(enabled["role"]["sandbox"], "worktree");
    let disabled = read_ok(
        &mut plain,
        "role.set_sandbox",
        json!({"role_id":role_id,"sandbox":"off"}),
    );
    assert_eq!(disabled["role"]["sandbox"], "off");
    let keep = read_ok(
        &mut control,
        "role.keep",
        json!({"role_id":role_id,"keep":true}),
    );
    assert_eq!(keep["role"]["control"]["keep"], json!({"until":null}));
    let unkeep = read_ok(
        &mut control,
        "role.keep",
        json!({"role_id":role_id,"keep":false}),
    );
    assert_eq!(unkeep["role"]["control"]["keep"], Value::Null);

    database
        .execute(
            "UPDATE accounts SET overage = 'unknown' WHERE id = ?1",
            [account_id],
        )
        .unwrap();
    let consent = read_ok(
        &mut control,
        "control.overage.set",
        json!({"project_id":project_id,"account_id":account_id,"allowed":true}),
    );
    assert_eq!(consent["consents"][0]["overage"], "unknown");
    assert_eq!(consent["consents"][0]["in_force"], true);
    database
        .execute(
            "UPDATE accounts SET overage = 'possible' WHERE id = ?1",
            [account_id],
        )
        .unwrap();
    let changed = read_ok(
        &mut control,
        "control.overage.list",
        json!({"project_id":project_id}),
    );
    assert_eq!(changed["consents"][0]["overage"], "unknown");
    assert_eq!(changed["consents"][0]["in_force"], false);
    let renewed = read_ok(
        &mut control,
        "control.overage.set",
        json!({"project_id":project_id,"account_id":account_id,"allowed":true}),
    );
    assert_eq!(renewed["consents"][0]["overage"], "possible");
    assert_eq!(renewed["consents"][0]["in_force"], true);
    database
        .execute(
            "UPDATE accounts SET kind = 'api_key' WHERE id = ?1",
            [account_id],
        )
        .unwrap();
    let changed_kind = read_ok(
        &mut control,
        "control.overage.list",
        json!({"project_id":project_id}),
    );
    assert_eq!(changed_kind["consents"], json!([]));
    let api = request(
        &mut control,
        2,
        "control.overage.set",
        json!({"project_id":project_id,"account_id":account_id,"allowed":true}),
    );
    assert_eq!(
        api["error"]["details"]["reason"], "not_a_subscription",
        "{api}"
    );
}

#[tokio::test]
async fn the_test_loopback_listener_accepts_a_connection_and_reads_a_request() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let root = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
    let port_file = root.path().join("descriptor.json");
    let settings = LoopbackOptions {
        test_root: root.path().into(),
        port_file: port_file.clone(),
        origin: ORIGIN.to_owned(),
    };
    let listener = Listener::bind(&settings, platform.paths.as_ref()).unwrap();
    let socket = listener.socket().unwrap();
    let descriptor: Value = serde_json::from_slice(&std::fs::read(port_file).unwrap()).unwrap();
    let port = descriptor["port"].as_u64().unwrap().try_into().unwrap();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    assert_eq!(socket.local_addr().unwrap(), address.into());

    let mut client = timeout(BOUND, tokio::net::TcpStream::connect(address))
        .await
        .expect("TCP connect completed")
        .unwrap();
    let (mut server, _) = timeout(BOUND, socket.accept())
        .await
        .expect("the cloned socket accepted the pending connection")
        .unwrap();
    client.write_all(b"fixture").await.unwrap();
    let mut bytes = [0; 7];
    timeout(BOUND, server.read_exact(&mut bytes))
        .await
        .expect("the cloned listener's socket read the incoming bytes")
        .unwrap();
    assert_eq!(&bytes, b"fixture");
}

#[test]
fn a_real_test_service_answers_on_its_recorded_loopback_port() {
    let fixture = Fixture::start(default_limits());
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, fixture.port);
    eprintln!("client read test loopback record: {address}");
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        let output = std::process::Command::new("netstat.exe")
            .args(["-ano", "-p", "tcp"])
            .output()
            .unwrap();
        assert!(output.status.success(), "netstat: {}", output.status);
        let address = address.to_string();
        for row in String::from_utf8_lossy(&output.stdout).lines() {
            if row.split_whitespace().any(|value| value == address) {
                eprintln!("matching netstat row: {row}");
            }
        }
    }
    let stream = TcpStream::connect_timeout(&address.into(), BOUND).unwrap();
    assert_eq!(
        stream.peer_addr().unwrap(),
        std::net::SocketAddr::V4(address)
    );
    eprintln!(
        "client established TCP to {address} from {}",
        stream.local_addr().unwrap()
    );
    stream.set_read_timeout(Some(BOUND)).unwrap();
    stream.set_write_timeout(Some(BOUND)).unwrap();
    let mut request = format!("ws://{address}/").into_client_request().unwrap();
    request
        .headers_mut()
        .insert(header::ORIGIN, HeaderValue::from_static(ORIGIN));
    request.headers_mut().insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("ade-core.1"),
    );
    let (mut socket, response) = client(request, stream).expect("HTTP response after TCP connects");
    eprintln!("client saw HTTP reply: {}", response.status());
    fixture.greet(&mut socket);
}
