use std::{
    io::{Read as _, Write as _},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    sync::{
        Arc, Weak,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_platform::{
    CanonicalPath, Environment, InterfaceAddress, IpcStream, Platform, PlatformConfig, Stopped,
    fake::{FakeConfig, ProcCtx, platform},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use tungstenite::{
    Message, WebSocket, client,
    client::IntoClientRequest,
    http::{HeaderValue, header},
    protocol::frame::coding::CloseCode,
};

use super::{
    pairing::{CODE_ATTEMPTS, CODE_LIFETIME_MS, Pairings, Refusal},
    records::{DeviceRecord, FILE, LanFile, hash_token},
    *,
};
use crate::{
    store::{Change, ProjectRecord},
    supervisor::{Options, Service, StartError, dispatch_tests::FixtureShells, now, run_service},
    wire::projects::{ProjectOrigin, ProjectState},
};

const BOUND: Duration = Duration::from_secs(5);
const T0: i64 = 1_765_270_800_000;

#[test]
fn a_pairing_code_expires_five_minutes_after_it_is_shown() {
    let mut pairings = Pairings::default();
    let code = pairings.issue(T0, 482_913).code;
    assert_eq!(code, "482913");
    assert!(pairings.current(T0 + CODE_LIFETIME_MS - 1).is_some());
    assert_eq!(
        pairings.redeem(&code, T0 + CODE_LIFETIME_MS),
        Err(Refusal::Expired)
    );
    assert_eq!(pairings.current(T0 + CODE_LIFETIME_MS), None);

    let code = pairings.issue(T0, 7).code;
    assert_eq!(code, "000007", "codes keep six digits");
    assert_eq!(pairings.redeem(&code, T0 + CODE_LIFETIME_MS - 1), Ok(()));
}

#[test]
fn a_pairing_code_pairs_one_device_only() {
    let mut pairings = Pairings::default();
    let code = pairings.issue(T0, 482_913).code;
    assert_eq!(pairings.redeem(&code, T0 + 1_000), Ok(()));
    assert_eq!(pairings.redeem(&code, T0 + 2_000), Err(Refusal::None));
    assert_eq!(pairings.current(T0 + 2_000), None);
}

#[test]
fn a_pairing_code_takes_five_attempts_at_most() {
    let mut pairings = Pairings::default();
    let code = pairings.issue(T0, 482_913).code;
    for left in (1..CODE_ATTEMPTS).rev() {
        assert_eq!(
            pairings.redeem("000000", T0),
            Err(Refusal::Wrong {
                attempts_left: left
            })
        );
        assert_eq!(
            pairings.current(T0).map(|code| code.attempts_left),
            Some(left)
        );
    }
    assert_eq!(
        pairings.redeem("000000", T0),
        Err(Refusal::Wrong { attempts_left: 0 })
    );
    // The right code no longer helps once the attempts ran out.
    assert_eq!(pairings.redeem(&code, T0), Err(Refusal::None));

    let code = pairings.issue(T0, 482_913).code;
    for _ in 1..CODE_ATTEMPTS {
        assert!(pairings.redeem("000000", T0).is_err());
    }
    assert_eq!(
        pairings.redeem(&code, T0),
        Ok(()),
        "the last attempt still counts"
    );
}

#[test]
fn a_device_is_found_by_its_token_and_never_by_the_stored_hash() {
    let token = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE=";
    let stored = hash_token(token);
    assert_eq!(
        stored, "f52736664dce6f5c50b550dd2bcf67165fd5512479c037236fca62586e9a5cf9",
        "SHA-256 in lowercase hex"
    );
    let file = LanFile {
        devices: vec![DeviceRecord {
            id: "01a254bc-f780-700a-800a-5eed0000000a".into(),
            name: "Телефон".into(),
            token_sha256: stored.clone(),
            paired_at: T0,
            last_seen_at: None,
        }],
        ..LanFile::default()
    };
    assert_eq!(
        file.device_for_token(token)
            .map(|device| device.name.as_str()),
        Some("Телефон")
    );
    assert!(
        file.device_for_token(&stored).is_none(),
        "a copied state file lets nobody in"
    );
    assert!(file.device_for_token(&token.replace('Q', "R")).is_none());
}

#[test]
fn the_listener_takes_home_network_addresses_only() {
    let candidate = |interface: &str, address: [u8; 4]| InterfaceAddress {
        interface: interface.into(),
        address: Ipv4Addr::from(address),
    };
    assert_eq!(
        home_addresses(&[
            candidate("enp6s0", [192, 168, 1, 20]),
            candidate("enp1s0", [203, 0, 113, 7]),
            candidate("wlp2s0", [10, 0, 0, 5]),
            candidate("enp3s0", [169, 254, 10, 1]),
            candidate("enp4s0", [172, 16, 1, 2]),
            candidate("enp5s0", [100, 64, 0, 9]),
        ]),
        [
            Ipv4Addr::new(10, 0, 0, 5),
            Ipv4Addr::new(172, 16, 1, 2),
            Ipv4Addr::new(192, 168, 1, 20),
        ]
    );
    assert!(
        home_addresses(&[candidate("eth0", [203, 0, 113, 7])]).is_empty(),
        "a machine with a public address only gets no listener"
    );
}

/// A core whose LAN listener binds loopback, and the owner's local endpoint.
struct Core {
    root: tempfile::TempDir,
    state: std::path::PathBuf,
    client: Platform,
    runtime: Runtime,
    task: Option<JoinHandle<Result<(), StartError>>>,
    service: Weak<Service>,
}

impl Core {
    fn start() -> Self {
        Self::launch(false)
    }

    /// The machine's endpoint, processes and `/usr/bin/git`, as the dispatch tests' `SocketGit`:
    /// Git runs for the worktree registry, and the owner's peer is the machine's user that the
    /// core compares it with. The rest stays fake.
    fn with_git() -> Self {
        Self::launch(true)
    }

    fn launch(git: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = if git {
            root.path().canonicalize().unwrap()
        } else {
            root.path().to_owned()
        };
        let (mut platform, machine) = platform(FakeConfig::new(&base)).unwrap();
        let mut client = machine.another_instance();
        if git {
            let native = ade_platform::native(PlatformConfig {
                root_override: Some(base),
                instance_suffix: Some(uuid::Uuid::now_v7().simple().to_string()[16..].into()),
                paths_override: Some(platform.paths.clone()),
                ..PlatformConfig::default()
            })
            .unwrap();
            platform.ipc = native.ipc;
            client.ipc = platform.ipc.clone();
            platform.processes = native.processes;
            let environment = git_environment(&platform);
            platform.shells = Arc::new(FixtureShells {
                delegate: platform.shells,
                git: Some(("/usr/bin/git".into(), environment)),
                refresh_pause: None,
            });
        }
        // The fake shell a terminal starts, at the default shell's path: it waits until the core
        // ends it.
        machine.register_program(
            platform.shells.default_shell().unwrap().program,
            Arc::new(|ctx: ProcCtx, _| while ctx.next_event(true, BOUND).is_ok() {}),
        );
        let state = platform.paths.dirs().state.clone();
        let (serving, served) = mpsc::channel();
        let task = thread::Builder::new()
            .name("service-test-lan".into())
            .spawn(move || {
                run_service(
                    platform,
                    Options::default(),
                    crate::ipc::default_limits(),
                    Some(vec![Ipv4Addr::LOCALHOST]),
                    move |service| {
                        let _ = serving.send(service.clone());
                    },
                )
            })
            .unwrap();
        Self {
            root,
            state,
            client,
            runtime: Builder::new_current_thread().enable_all().build().unwrap(),
            task: Some(task),
            service: Arc::downgrade(&served.recv_timeout(BOUND).expect("the core serves")),
        }
    }

    /// The running core. The fixture holds it weakly: `stop` waits until the service is gone.
    fn service(&self) -> Arc<Service> {
        self.service.upgrade().expect("the core runs")
    }

    /// A registered project with its own repository lane.
    fn seed_project(&self, key: &str) -> (String, CanonicalPath) {
        let path = self.root.path().join(key);
        std::fs::create_dir_all(path.join(".git")).unwrap();
        let service = self.service();
        let paths = service.platform.paths.as_ref();
        let canonical_path = paths.canonicalize(&path).unwrap();
        let common_dir = paths.canonicalize(&path.join(".git")).unwrap();
        let id = uuid::Uuid::now_v7().to_string();
        let record = ProjectRecord {
            id: id.clone(),
            key: key.into(),
            name: key.into(),
            path: path.to_str().unwrap().into(),
            file_id: paths.file_id(canonical_path.as_path()).unwrap(),
            common_dir_file_id: paths.file_id(common_dir.as_path()).unwrap(),
            canonical_path,
            common_dir: common_dir.clone(),
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: now(),
            updated_at: now(),
            removed_at: None,
        };
        service
            .store_handle()
            .expect("the store is open")
            .lock()
            .unwrap()
            .apply(&[Change::PutProject(&record)])
            .unwrap();
        (id, common_dir)
    }

    /// Waits until `turns` requests hold or wait for the repository lane.
    fn until_queued(&self, common_dir: &CanonicalPath, turns: usize) {
        let service = self.service();
        let deadline = Instant::now() + BOUND;
        while service.repositories.queued(common_dir) != turns {
            assert!(
                Instant::now() < deadline,
                "{} turns in the lane, not {turns}",
                service.repositories.queued(common_dir)
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn owner(&self) -> Box<dyn IpcStream> {
        let mut stream = self
            .runtime
            .block_on(self.client.ipc.connect(BOUND))
            .expect("owner endpoint")
            .stream;
        self.write(
            &mut *stream,
            &json!({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "lan-test", "version": "1"}, "features": []}),
        );
        assert_eq!(self.read(&mut *stream)["t"], "welcome");
        let deadline = Instant::now() + BOUND;
        while self.request(&mut *stream, 1, "core.status", json!({}))["result"]["core"]["state"]
            == "starting"
        {
            assert!(
                Instant::now() < deadline,
                "the core did not finish starting"
            );
            thread::sleep(Duration::from_millis(10));
        }
        stream
    }

    fn write(&self, stream: &mut dyn IpcStream, message: &Value) {
        let body = serde_json::to_vec(message).unwrap();
        self.runtime.block_on(async {
            timeout(BOUND, async {
                stream
                    .write_u32((body.len() + 1).try_into().unwrap())
                    .await?;
                stream.write_u8(0).await?;
                stream.write_all(&body).await
            })
            .await
            .expect("bounded write")
            .expect("owner write")
        });
    }

    fn read(&self, stream: &mut dyn IpcStream) -> Value {
        self.runtime.block_on(async {
            timeout(BOUND, async {
                let length = stream.read_u32().await?;
                assert_eq!(stream.read_u8().await?, 0);
                let mut body = vec![0; length as usize - 1];
                stream.read_exact(&mut body).await?;
                std::io::Result::Ok(serde_json::from_slice::<Value>(&body).unwrap())
            })
            .await
            .expect("bounded read")
            .expect("owner read")
        })
    }

    fn request(&self, stream: &mut dyn IpcStream, id: u32, op: &str, args: Value) -> Value {
        self.write(
            stream,
            &json!({"t": "req", "id": id, "op": op, "args": args}),
        );
        let response = self.read(stream);
        assert_eq!(response["id"], id, "{response}");
        response
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished()
                && matches!(self.client.lifetime.stop(BOUND), Ok(Stopped::Forced))
            {
                // The stop waited out its whole bound: something still holds the service.
                assert!(thread::panicking(), "the core did not stop by itself");
                return;
            }
            if task.is_finished() {
                let _ = task.join();
            }
        }
    }
}

/// The port of one test's LAN listener. A port the OS handed out and the test let go could be
/// taken by any socket before the core bound it. These lie below 32768, outside the ephemeral
/// range of every supported OS (Linux 32768-60999, Windows and macOS 49152-65535), so no
/// `bind(0)` or `connect()` gets one. Each test takes the next port of its process's block, and
/// the block starts at an offset from the process id, so two test processes do not walk the same
/// ports.
fn lan_port() -> u16 {
    const FIRST: u32 = 20_000;
    const BLOCK: u32 = 32;
    const BLOCKS: u32 = (32_768 - FIRST) / BLOCK;
    static TAKEN: AtomicU32 = AtomicU32::new(0);
    let taken = TAKEN.fetch_add(1, Ordering::Relaxed);
    assert!(
        taken < BLOCK,
        "more LAN listeners than a block of {BLOCK} ports"
    );
    let block = std::process::id() % BLOCKS;
    u16::try_from(FIRST + block * BLOCK + taken).expect("below 32768")
}

fn browser(port: u16, origin: &str) -> WebSocket<TcpStream> {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let stream = TcpStream::connect_timeout(&address.into(), BOUND).unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    stream.set_write_timeout(Some(BOUND)).unwrap();
    let mut request = format!("ws://{address}/core")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
    headers.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("ade-core.1"),
    );
    client(request, stream).expect("WebSocket upgrade").0
}

fn hello(socket: &mut WebSocket<TcpStream>, auth: Value) -> Value {
    send(
        socket,
        &json!({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "ade-ui", "version": "0.1.0"}, "features": [], "auth": auth}),
    );
    receive(socket)
}

fn send(socket: &mut WebSocket<TcpStream>, frame: &Value) {
    socket
        .send(Message::Text(frame.to_string().into()))
        .unwrap();
}

fn receive(socket: &mut WebSocket<TcpStream>) -> Value {
    let frame = socket.read().expect("a frame from the core");
    serde_json::from_str(frame.to_text().expect("a JSON text frame")).unwrap()
}

fn call(socket: &mut WebSocket<TcpStream>, id: u32, op: &str, args: Value) -> Value {
    send(
        socket,
        &json!({"t": "req", "id": id, "op": op, "args": args}),
    );
    let response = receive(socket);
    assert_eq!(response["id"], id, "{response}");
    response
}

/// The bye and the WebSocket close that end a connection the core refused or closed.
fn refused(socket: &mut WebSocket<TcpStream>, bye: &Value, code: &str) {
    assert_eq!(bye["t"], "bye", "{bye}");
    assert_eq!(bye["code"], code, "{bye}");
    let close = socket.read().expect("the close frame");
    assert!(
        matches!(&close, Message::Close(Some(frame)) if frame.code == CloseCode::Policy),
        "{close:?}"
    );
}

fn http_get(port: u16, path: &str) -> String {
    let mut stream =
        TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(), BOUND)
            .unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn git_environment(platform: &Platform) -> Environment {
    let mut environment = Environment::new();
    environment.set("HOME", platform.paths.home());
    environment.set("PATH", "/usr/bin:/bin");
    environment.set("GIT_CONFIG_NOSYSTEM", "1");
    environment.set("GIT_CONFIG_GLOBAL", "/dev/null");
    environment.set("GIT_AUTHOR_NAME", "ADE test");
    environment.set("GIT_AUTHOR_EMAIL", "ade@example.invalid");
    environment.set("GIT_COMMITTER_NAME", "ADE test");
    environment.set("GIT_COMMITTER_EMAIL", "ade@example.invalid");
    environment
}

/// Runs `/usr/bin/git` in `dir` with the core's Git environment.
fn git(core: &Core, dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(git_environment(&core.service().platform).iter())
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// Pairs a browser with a code the owner shows; returns the device's token and id.
fn pair_device(
    core: &Core,
    owner: &mut dyn IpcStream,
    id: u32,
    port: u16,
    origin: &str,
) -> (String, String) {
    let code = core.request(owner, id, "lan.pairing_code", json!({}))["result"]["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut pairing = browser(port, origin);
    let welcome = hello(&mut pairing, json!({"scheme": "phone-pairing"}));
    assert_eq!(welcome["principal"]["kind"], "pairing", "{welcome}");
    let paired = call(
        &mut pairing,
        1,
        "device.pair",
        json!({"code": code, "name": "Телефон"}),
    );
    (
        paired["result"]["token"].as_str().unwrap().to_owned(),
        paired["result"]["device_id"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn revoking_a_device_closes_its_connection_and_refuses_its_token() {
    let core = Core::start();
    let mut owner = core.owner();
    let port = lan_port();
    let origin = format!("http://127.0.0.1:{port}");

    let status = core.request(
        &mut *owner,
        2,
        "lan.configure",
        json!({"enabled": true, "port": port}),
    );
    assert_eq!(status["result"]["state"], "listening", "{status}");
    assert_eq!(status["result"]["urls"], json!([format!("{origin}/")]));

    let page = http_get(port, "/");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains(super::assets::MARKER), "{page}");

    let code = core.request(&mut *owner, 3, "lan.pairing_code", json!({}))["result"]["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut pairing = browser(port, &origin);
    let welcome = hello(&mut pairing, json!({"scheme": "phone-pairing"}));
    assert_eq!(welcome["principal"]["kind"], "pairing", "{welcome}");
    let wrong = if code == "000000" { "000001" } else { "000000" };
    let refusal = call(
        &mut pairing,
        1,
        "device.pair",
        json!({"code": wrong, "name": "Телефон"}),
    );
    assert_eq!(
        refusal["error"]["code"], "pairing_code_invalid",
        "{refusal}"
    );
    assert_eq!(refusal["error"]["details"]["attempts_left"], 4);
    let paired = call(
        &mut pairing,
        2,
        "device.pair",
        json!({"code": code, "name": "Телефон"}),
    );
    let token = paired["result"]["token"].as_str().unwrap().to_owned();
    let device = paired["result"]["device_id"].as_str().unwrap().to_owned();
    let stored = std::fs::read_to_string(core.state.join(FILE)).unwrap();
    assert!(
        !stored.contains(&token),
        "the core keeps no token: {stored}"
    );
    assert!(stored.contains(&hash_token(&token)), "{stored}");

    let mut phone = browser(port, &origin);
    let welcome = hello(
        &mut phone,
        json!({"scheme": "phone-session", "proof": token}),
    );
    assert_eq!(
        welcome["principal"]["device_id"],
        device.as_str(),
        "{welcome}"
    );
    let projects = call(&mut phone, 1, "project.list", json!({}));
    assert_eq!(projects["ok"], true, "{projects}");
    let listed = core.request(&mut *owner, 4, "device.list", json!({}));
    assert_eq!(
        listed["result"]["devices"][0]["connected"], true,
        "{listed}"
    );

    let revoked = core.request(
        &mut *owner,
        5,
        "device.revoke",
        json!({"device_id": device}),
    );
    assert_eq!(revoked["ok"], true, "{revoked}");
    let bye = receive(&mut phone);
    refused(&mut phone, &bye, "capability_revoked");

    let mut again = browser(port, &origin);
    let bye = hello(
        &mut again,
        json!({"scheme": "phone-session", "proof": token}),
    );
    refused(&mut again, &bye, "unauthenticated");
    let listed = core.request(&mut *owner, 6, "device.list", json!({}));
    assert_eq!(listed["result"]["devices"], json!([]), "{listed}");
}

#[test]
fn a_page_from_another_origin_cannot_open_the_protocol() {
    let core = Core::start();
    let mut owner = core.owner();
    let port = lan_port();
    let status = core.request(
        &mut *owner,
        2,
        "lan.configure",
        json!({"enabled": true, "port": port}),
    );
    assert_eq!(status["result"]["state"], "listening", "{status}");
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let stream = TcpStream::connect_timeout(&address.into(), BOUND).unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let mut request = format!("ws://{address}/core")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("http://attacker.example"),
    );
    request.headers_mut().insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("ade-core.1"),
    );
    let refused = client(request, stream).expect_err("a foreign origin");
    assert!(
        matches!(&refused, tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) if response.status() == 403),
        "{refused:?}"
    );

    let off = core.request(
        &mut *owner,
        3,
        "lan.configure",
        json!({"enabled": false, "port": port}),
    );
    assert_eq!(off["result"]["state"], "off", "{off}");
    // The accepting task ends on the core's runtime right after the answer.
    let deadline = Instant::now() + BOUND;
    while TcpStream::connect_timeout(&address.into(), BOUND).is_ok() {
        assert!(
            Instant::now() < deadline,
            "something still listens once the switch is off"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_terminal_the_device_queued_before_its_revoke_is_never_admitted() {
    let core = Core::start();
    let mut owner = core.owner();
    let port = lan_port();
    let origin = format!("http://127.0.0.1:{port}");
    let status = core.request(
        &mut *owner,
        2,
        "lan.configure",
        json!({"enabled": true, "port": port}),
    );
    assert_eq!(status["result"]["state"], "listening", "{status}");
    let (token, device) = pair_device(&core, &mut *owner, 3, port, &origin);
    let mut phone = browser(port, &origin);
    let welcome = hello(
        &mut phone,
        json!({"scheme": "phone-session", "proof": token}),
    );
    assert_eq!(welcome["t"], "welcome", "{welcome}");

    // The test holds the project's repository lane, so the phone's terminal waits in it.
    let (project, common_dir) = core.seed_project("alpha");
    let service = core.service();
    let turn = service.repositories.enter(&common_dir).unwrap();
    let phone_op = uuid::Uuid::now_v7().to_string();
    send(
        &mut phone,
        &json!({"t": "req", "id": 1, "op": "terminal.create", "op_id": phone_op,
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    core.until_queued(&common_dir, 2);

    let revoked = core.request(
        &mut *owner,
        4,
        "device.revoke",
        json!({"device_id": device}),
    );
    assert_eq!(revoked["ok"], true, "{revoked}");
    let bye = receive(&mut phone);
    refused(&mut phone, &bye, "capability_revoked");
    // The owner's own terminal waits behind the phone's and starts as usual.
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 5, "op": "terminal.create", "op_id": uuid::Uuid::now_v7(),
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    core.until_queued(&common_dir, 3);
    drop(turn);
    let created = core.read(&mut *owner);
    assert_eq!(created["id"], 5, "{created}");
    assert_eq!(created["ok"], true, "{created}");

    let listed = core.request(
        &mut *owner,
        6,
        "terminal.list",
        json!({"project_id": project}),
    );
    let terminals = listed["result"]["terminals"].as_array().unwrap();
    assert_eq!(
        terminals
            .iter()
            .map(|terminal| &terminal["id"])
            .collect::<Vec<_>>(),
        [&created["result"]["terminal"]["id"]],
        "only the owner's terminal: {listed}"
    );
    let receipt = core.request(&mut *owner, 7, "operation.get", json!({"op_id": phone_op}));
    assert_eq!(receipt["error"]["code"], "not_found", "{receipt}");
}

#[test]
fn a_page_under_another_host_name_cannot_open_the_protocol() {
    let core = Core::start();
    let mut owner = core.owner();
    let port = lan_port();
    let status = core.request(
        &mut *owner,
        2,
        "lan.configure",
        json!({"enabled": true, "port": port}),
    );
    assert_eq!(status["result"]["state"], "listening", "{status}");
    // A name that resolves to the listener's address, as DNS rebinding makes one: the browser
    // sends that name as Host and as Origin, and the two match.
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let stream = TcpStream::connect_timeout(&address.into(), BOUND).unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let mut request = format!("ws://rebound.example:{port}/core")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_str(&format!("http://rebound.example:{port}")).unwrap(),
    );
    headers.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("ade-core.1"),
    );
    let refused = client(request, stream).expect_err("a host name the listener did not bind");
    assert!(
        matches!(&refused, tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) if response.status() == 403),
        "{refused:?}"
    );
}

#[test]
fn a_worktree_listing_the_device_queued_before_its_revoke_changes_no_registry() {
    // The machine's Git and processes, as the dispatch tests' SocketGit: Linux only.
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the supervisor fixture needs native Git, PTY, and process supervision",
        );
        return;
    }
    let core = Core::with_git();
    let mut owner = core.owner();
    let port = lan_port();
    let origin = format!("http://127.0.0.1:{port}");
    let status = core.request(
        &mut *owner,
        2,
        "lan.configure",
        json!({"enabled": true, "port": port}),
    );
    assert_eq!(status["result"]["state"], "listening", "{status}");

    let projects = core.service().platform.paths.projects_root_default();
    let path = projects.join("alpha");
    std::fs::create_dir_all(&path).unwrap();
    git(&core, &path, &["init", "-b", "main"]);
    git(
        &core,
        &path,
        &["commit", "--allow-empty", "-m", "lan fixture"],
    );
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 3, "op": "project.register", "op_id": uuid::Uuid::now_v7(),
                "args": {"path": path}}),
    );
    let registered = core.read(&mut *owner);
    assert_eq!(registered["ok"], true, "{registered}");
    let project = registered["result"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let store = core.service().store_handle().expect("the store is open");
    let registry = || {
        let mut paths: Vec<_> = store
            .lock()
            .unwrap()
            .worktrees(&project)
            .unwrap()
            .into_iter()
            .map(|row| row.path)
            .collect();
        paths.sort();
        paths
    };
    let before = registry();
    assert_eq!(before.len(), 1, "the main checkout: {before:?}");
    // A checkout made outside ADE: a reconciliation would add it to the registry.
    let side = core.root.path().join("outside").join("alpha-side");
    git(
        &core,
        &path,
        &["worktree", "add", "-b", "side", side.to_str().unwrap()],
    );

    let (token, device) = pair_device(&core, &mut *owner, 4, port, &origin);
    let mut phone = browser(port, &origin);
    let welcome = hello(
        &mut phone,
        json!({"scheme": "phone-session", "proof": token}),
    );
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    // The test holds the repository lane, so the phone's listing waits in it.
    let common_dir = store
        .lock()
        .unwrap()
        .project(&project)
        .unwrap()
        .unwrap()
        .common_dir;
    let service = core.service();
    let turn = service.repositories.enter(&common_dir).unwrap();
    send(
        &mut phone,
        &json!({"t": "req", "id": 1, "op": "worktree.list", "args": {"project_id": project}}),
    );
    core.until_queued(&common_dir, 2);
    let revoked = core.request(
        &mut *owner,
        5,
        "device.revoke",
        json!({"device_id": device}),
    );
    assert_eq!(revoked["ok"], true, "{revoked}");
    let bye = receive(&mut phone);
    refused(&mut phone, &bye, "capability_revoked");
    drop(turn);
    core.until_queued(&common_dir, 0);
    assert_eq!(
        registry(),
        before,
        "the revoked device's listing changed the registry"
    );

    // The owner's own listing reconciles and finds the checkout.
    let listed = core.request(
        &mut *owner,
        6,
        "worktree.list",
        json!({"project_id": project}),
    );
    assert_eq!(
        listed["result"]["worktrees"].as_array().map(Vec::len),
        Some(2),
        "{listed}"
    );
    assert_eq!(registry().len(), 2);
}

#[test]
fn a_fenced_or_closing_attachment_does_not_inherit_the_terminal_size() {
    use crate::wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::{AttachArgs, Mode, ResizeArgs},
    };

    let core = Core::start();
    let mut owner = core.owner();
    let (project, _) = core.seed_project("alpha");
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 2, "op": "terminal.create", "op_id": uuid::Uuid::now_v7(),
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    let created = core.read(&mut *owner);
    assert_eq!(created["ok"], true, "{created}");
    let terminal = created["result"]["terminal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let service = &core.service();
    let store = service.store_handle().expect("the store is open");
    let local = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let device = uuid::Uuid::now_v7().to_string();
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        device_id: Some(device.clone()),
        set: None,
        session: None,
        ..local.clone()
    };
    // Each seat is a connection with one control attachment, stream 1.
    let seat = |principal: &Principal| {
        let (connection, _) = service.hub.attach_with_features(false, false);
        service
            .pty
            .attach(
                service,
                &store,
                connection,
                1,
                &AttachArgs {
                    terminal_id: terminal.clone(),
                    mode: Some(Mode::Control),
                    resume: None,
                    window_bytes: None,
                },
                principal,
            )
            .expect("attach");
        connection
    };
    let resize = |connection, principal: &Principal, cols, rows| {
        service
            .pty
            .resize(
                service,
                &store,
                connection,
                &ResizeArgs {
                    stream: 1,
                    expect_generation: 1,
                    cols,
                    rows,
                    claim: None,
                },
                principal,
            )
            .expect("resize");
    };
    let published = |owner: &mut dyn IpcStream, id: u32| {
        core.request(owner, id, "terminal.list", json!({"project_id": project}))["result"]
            ["terminals"][0]["size"]
            .clone()
    };

    // The first attachment owns the size; the others only say what they want,
    // the phone and the closing one last.
    let first = seat(&local);
    resize(first, &local, 120, 40);
    let legit = seat(&local);
    resize(legit, &local, 70, 20);
    let revoked = seat(&phone);
    resize(revoked, &phone, 44, 30);
    let closing = seat(&local);
    resize(closing, &local, 33, 11);
    assert_eq!(published(&mut *owner, 3), json!({"cols": 120, "rows": 40}));

    // One device is revoked and one connection is closing, both still attached.
    service.lan.fence.revoke(&device);
    service.hub.close(closing, Fault::ShuttingDown);
    service
        .pty
        .detach(service, &store, (first, 1))
        .expect("detach");
    // The size passes to the attachment that is still entitled to it.
    assert_eq!(
        published(&mut *owner, 4),
        json!({"cols": 70, "rows": 20}),
        "the handover skipped a revoked or closing attachment"
    );
}

#[test]
fn a_connection_takes_the_terminal_size_from_the_one_it_replaced_unless_a_desktop_claimed_it() {
    use crate::wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::{AttachArgs, Mode, ResizeArgs},
    };

    let core = Core::start();
    let mut owner = core.owner();
    let (project, _) = core.seed_project("alpha");
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 2, "op": "terminal.create", "op_id": uuid::Uuid::now_v7(),
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    let created = core.read(&mut *owner);
    assert_eq!(created["ok"], true, "{created}");
    let terminal = created["result"]["terminal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let service = &core.service();
    let store = service.store_handle().expect("the store is open");
    let local = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::RemoteSession,
        device_id: Some(uuid::Uuid::now_v7().to_string()),
        ..local.clone()
    };
    // A connection may take the place of older ones before it attaches. Each has at most one
    // control attachment, stream 1.
    let arrive = |older: &[u64]| {
        let (connection, _) = service.hub.attach_with_features(false, false);
        service.hub.replace(older, connection);
        connection
    };
    let attach = |connection, principal: &Principal| {
        service
            .pty
            .attach(
                service,
                &store,
                connection,
                1,
                &AttachArgs {
                    terminal_id: terminal.clone(),
                    mode: Some(Mode::Control),
                    resume: None,
                    window_bytes: None,
                },
                principal,
            )
            .expect("attach");
    };
    let seat = |principal: &Principal, older: &[u64]| {
        let connection = arrive(older);
        attach(connection, principal);
        connection
    };
    let resize = |connection, principal: &Principal, cols, rows, claim: Option<bool>| {
        service
            .pty
            .resize(
                service,
                &store,
                connection,
                &ResizeArgs {
                    stream: 1,
                    expect_generation: 1,
                    cols,
                    rows,
                    claim,
                },
                principal,
            )
            .expect("resize");
    };
    let published = |owner: &mut dyn IpcStream, id: u32| {
        core.request(owner, id, "terminal.list", json!({"project_id": project}))["result"]
            ["terminals"][0]["size"]
            .clone()
    };

    let desktop = seat(&local, &[]);
    resize(desktop, &local, 120, 40, None);
    let first = seat(&phone, &[]);
    resize(first, &phone, 44, 30, Some(true));
    assert_eq!(published(&mut *owner, 3), json!({"cols": 44, "rows": 30}));

    // The phone comes back while its first connection is still open. It owns the size at once:
    // the size it asks for reaches the PTY without a claim.
    let second = seat(&phone, &[first]);
    assert_eq!(published(&mut *owner, 4), json!({"cols": 44, "rows": 30}));
    resize(second, &phone, 60, 20, None);
    assert_eq!(published(&mut *owner, 5), json!({"cols": 60, "rows": 20}));
    // The end of the replaced connection gives the desktop nothing.
    service.hub.close_replaced_by(second);
    assert!(!service.hub.is_open(first));
    service.pty.disconnect(service, first);
    assert_eq!(published(&mut *owner, 6), json!({"cols": 60, "rows": 20}));

    // Someone uses the desktop, and only then the phone comes back: the desktop keeps the size.
    resize(desktop, &local, 120, 40, Some(true));
    let third = seat(&phone, &[second]);
    resize(third, &phone, 60, 20, None);
    assert_eq!(published(&mut *owner, 7), json!({"cols": 120, "rows": 40}));

    // The phone has the size and comes back twice in a moment. The connection in the middle ends
    // before the newest one has attached: it closes nothing that the newest one replaces too, so
    // the desktop gets nothing and the size waits for the phone.
    resize(third, &phone, 44, 30, Some(true));
    let middle = arrive(&[second, third]);
    let newest = arrive(&[second, third, middle]);
    service.hub.close_replaced_by(middle);
    assert!(service.hub.is_open(third), "it is the newest one's to end");
    service.pty.disconnect(service, middle);
    assert_eq!(published(&mut *owner, 8), json!({"cols": 44, "rows": 30}));
    attach(newest, &phone);
    resize(newest, &phone, 60, 20, None);
    assert_eq!(published(&mut *owner, 9), json!({"cols": 60, "rows": 20}));
    service.hub.close_replaced_by(newest);
    assert!(!service.hub.is_open(third));
}

#[test]
fn a_successor_that_became_fenced_before_its_size_is_applied_is_replaced() {
    use crate::wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::{AttachArgs, Mode, ResizeArgs},
    };

    let core = Core::start();
    let mut owner = core.owner();
    let (project, _) = core.seed_project("alpha");
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 2, "op": "terminal.create", "op_id": uuid::Uuid::now_v7(),
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    let created = core.read(&mut *owner);
    assert_eq!(created["ok"], true, "{created}");
    let terminal = created["result"]["terminal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let service = &core.service();
    let store = service.store_handle().expect("the store is open");
    let local = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let device = uuid::Uuid::now_v7().to_string();
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        device_id: Some(device.clone()),
        set: None,
        session: None,
        ..local.clone()
    };
    // Each seat is a connection with one control attachment, stream 1.
    let seat = |principal: &Principal| {
        let (connection, _) = service.hub.attach_with_features(false, false);
        service
            .pty
            .attach(
                service,
                &store,
                connection,
                1,
                &AttachArgs {
                    terminal_id: terminal.clone(),
                    mode: Some(Mode::Control),
                    resume: None,
                    window_bytes: None,
                },
                principal,
            )
            .expect("attach");
        connection
    };
    let resize = |connection, principal: &Principal, cols, rows| {
        service
            .pty
            .resize(
                service,
                &store,
                connection,
                &ResizeArgs {
                    stream: 1,
                    expect_generation: 1,
                    cols,
                    rows,
                    claim: None,
                },
                principal,
            )
            .expect("resize");
    };
    let published = |owner: &mut dyn IpcStream, id: u32| {
        core.request(owner, id, "terminal.list", json!({"project_id": project}))["result"]
            ["terminals"][0]["size"]
            .clone()
    };

    // The first attachment owns the size; the others only say what they want,
    // the phone and the closing one last.
    let first = seat(&local);
    resize(first, &local, 120, 40);
    let legit = seat(&local);
    resize(legit, &local, 70, 20);
    let revoked = seat(&phone);
    resize(revoked, &phone, 44, 30);
    assert_eq!(published(&mut *owner, 3), json!({"cols": 120, "rows": 40}));

    // The owner detaches and the phone, the most recent attachment, is chosen.
    // Before its size is applied its device is revoked: the next eligible
    // attachment is chosen instead, and its size is the one applied.
    let gate = crate::pty::tests_hook::park_handover_of(&terminal);
    thread::scope(|scope| {
        let detaching = scope.spawn(|| {
            service
                .pty
                .detach(service, &store, (first, 1))
                .expect("detach")
        });
        gate.wait_parked();
        service.lan.fence.revoke(&device);
        gate.open();
        detaching.join().expect("the detach finishes");
    });
    assert_eq!(
        published(&mut *owner, 4),
        json!({"cols": 70, "rows": 20}),
        "the handover kept a successor that was revoked after the choice"
    );
}

#[test]
fn a_claim_committed_while_a_successor_is_chosen_is_not_overwritten_by_the_choice() {
    use crate::wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::{AttachArgs, Mode, ResizeArgs},
    };

    let core = Core::start();
    let mut owner = core.owner();
    let (project, _) = core.seed_project("alpha");
    core.write(
        &mut *owner,
        &json!({"t": "req", "id": 2, "op": "terminal.create", "op_id": uuid::Uuid::now_v7(),
                "args": {"cwd": {"kind": "project", "project_id": project}}}),
    );
    let created = core.read(&mut *owner);
    assert_eq!(created["ok"], true, "{created}");
    let terminal = created["result"]["terminal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let service = &core.service();
    let store = service.store_handle().expect("the store is open");
    let local = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    // Each seat is a connection with one control attachment, stream 1.
    let seat = |principal: &Principal| {
        let (connection, _) = service.hub.attach_with_features(false, false);
        service
            .pty
            .attach(
                service,
                &store,
                connection,
                1,
                &AttachArgs {
                    terminal_id: terminal.clone(),
                    mode: Some(Mode::Control),
                    resume: None,
                    window_bytes: None,
                },
                principal,
            )
            .expect("attach");
        connection
    };
    let resize = |connection, principal: &Principal, cols, rows, claim: Option<bool>| {
        service
            .pty
            .resize(
                service,
                &store,
                connection,
                &ResizeArgs {
                    stream: 1,
                    expect_generation: 1,
                    cols,
                    rows,
                    claim,
                },
                principal,
            )
            .expect("resize");
    };
    let published = |owner: &mut dyn IpcStream, id: u32| {
        core.request(owner, id, "terminal.list", json!({"project_id": project}))["result"]
            ["terminals"][0]["size"]
            .clone()
    };

    // A owns the size at 120x40. B asked last for 44x30, so B is the
    // successor; C, a desktop view, wants 120x40 and asked before B.
    let first = seat(&local);
    resize(first, &local, 120, 40, None);
    let desktop = seat(&local);
    resize(desktop, &local, 120, 40, None);
    let narrow = seat(&local);
    resize(narrow, &local, 44, 30, None);
    assert_eq!(published(&mut *owner, 3), json!({"cols": 120, "rows": 40}));

    // A leaves. The election has snapshotted the others and chosen B when C
    // claims the size by a tap: C is the owner now, the PTY already has its
    // size. The election must not take the size away from C afterwards.
    let gate = crate::pty::tests_hook::park_election_of(&terminal);
    thread::scope(|scope| {
        let detaching = scope.spawn(|| {
            service
                .pty
                .detach(service, &store, (first, 1))
                .expect("detach")
        });
        gate.wait_parked();
        resize(desktop, &local, 120, 40, Some(true));
        gate.open();
        detaching.join().expect("the detach finishes");
    });
    assert_eq!(
        published(&mut *owner, 4),
        json!({"cols": 120, "rows": 40}),
        "the election overwrote a claim committed after its snapshot"
    );
}
