//! The remote endpoint through a relay that runs in this process on loopback, never n0's or ours.
//! The phone is a native iroh endpoint that knows only the core's endpoint id and the relay URL.

use std::{
    net::Ipv4Addr,
    str::FromStr,
    sync::{Arc, Weak, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_platform::{
    IpcStream, Platform, Stopped,
    fake::{FakeConfig, platform, set_unix_mode, unix_mode},
};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl,
    endpoint::{
        Connection, ConnectionError, QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
    },
};
use iroh_relay::server::{RelayConfig, RelayUrls, Server, ServerConfig};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Runtime,
    time::timeout,
};

use super::{
    ALPN, Refusal, Settings,
    offer::{LINK_LIFETIME_MS, Offers},
};
use crate::{
    ipc::REPLACED_BOUND,
    lan::pairing::{CODE_ATTEMPTS, CODE_LIFETIME_MS},
    supervisor::{Options, Service, StartError, run_service},
    wire::remote::PairArgs,
};

const BOUND: Duration = Duration::from_secs(10);
const T0: i64 = 1_765_270_800_000;
const ENDPOINT: &str = "4e3ab1ffde9a1c0b6b1a3e8f9e7a0d2c5b4a39281706f5e4d3c2b1a098f7e6d5";

#[test]
fn terminal_link_carries_project_id_and_terminal_in_its_query() {
    let scratch = tempfile::tempdir().unwrap();
    let remote = super::Remote::open(scratch.path());
    let key = iroh::SecretKey::from_bytes(&[7; 32]);
    remote.lock().key = Some(key);
    let project_id = uuid::Uuid::now_v7().to_string();
    let terminal_id = uuid::Uuid::now_v7().to_string();
    let link = remote.terminal_link(&terminal_id, &project_id).unwrap();
    let url = url::Url::parse(&link).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(query.len(), 3);
    assert_eq!(query["project"], project_id);
    assert_eq!(query["tab"], "worktree");
    assert_eq!(query["terminal"], terminal_id);
    assert!(!url.fragment().unwrap().contains("&c="));
}

#[test]
fn waiting_link_opens_the_row_in_the_overview() {
    let scratch = tempfile::tempdir().unwrap();
    let remote = super::Remote::open(scratch.path());
    let row = uuid::Uuid::now_v7().to_string();
    assert_eq!(remote.waiting_link(&row), None);
    remote.lock().key = Some(iroh::SecretKey::from_bytes(&[7; 32]));
    let url = url::Url::parse(&remote.waiting_link(&row).unwrap()).unwrap();
    let query: Vec<_> = url.query_pairs().into_owned().collect();
    assert_eq!(
        query,
        [
            ("section".to_owned(), "overview".to_owned()),
            ("waiting".to_owned(), row),
        ]
    );
    assert!(!url.fragment().unwrap().contains("&c="));
}

#[test]
fn the_window_and_a_paired_browser_get_one_address_of_a_row() {
    let scratch = tempfile::tempdir().unwrap();
    let remote = super::Remote::open(scratch.path());
    let row = uuid::Uuid::now_v7().to_string();
    let address = super::waiting_address(&row);
    assert_eq!(address, format!("?section=overview&waiting={row}"));
    remote.lock().key = Some(iroh::SecretKey::from_bytes(&[7; 32]));
    let url = url::Url::parse(&remote.waiting_link(&row).unwrap()).unwrap();
    assert_eq!(format!("?{}", url.query().unwrap()), address);
}

#[test]
fn a_wait_and_a_finished_turn_have_one_address_in_the_window_and_the_browser() {
    let scratch = tempfile::tempdir().unwrap();
    let remote = super::Remote::open(scratch.path());
    remote.lock().key = Some(iroh::SecretKey::from_bytes(&[7; 32]));
    let query = |link: Option<String>| {
        let url = url::Url::parse(&link.unwrap()).unwrap();
        format!("?{}", url.query().unwrap())
    };
    let wait = super::wait_address("tab-1", "permission:3:request-1");
    assert_eq!(
        wait,
        "?section=overview&waiting=tab-1&wait=permission%3A3%3Arequest-1"
    );
    assert_eq!(
        query(remote.wait_link("tab-1", "permission:3:request-1")),
        wait
    );
    let tab = super::terminal_address("tab-1", "project-1");
    assert_eq!(tab, "?project=project-1&tab=worktree&terminal=tab-1");
    assert_eq!(query(remote.terminal_link("tab-1", "project-1")), tab);
}

fn secret(value: &str) -> PairArgs {
    PairArgs {
        secret: Some(value.into()),
        code: None,
        name: "Телефон".into(),
    }
}

fn code(value: &str) -> PairArgs {
    PairArgs {
        secret: None,
        code: Some(value.into()),
        name: "Телефон".into(),
    }
}

fn issue(offers: &mut Offers, now: i64) {
    offers.issue(
        now,
        "QUFBQUFBQUFBQUFBQUFBQQ".into(),
        "https://app.adehq.dev/#v=1".into(),
        vec![],
        482_913,
    );
}

#[test]
fn a_link_secret_pairs_once_and_not_after_ten_minutes() {
    let mut offers = Offers::default();
    issue(&mut offers, T0);
    assert_eq!(
        offers.redeem(&secret("QUFBQUFBQUFBQUFBQUFBQR"), T0),
        Err(Refusal::Wrong {
            attempts_left: None
        }),
        "a wrong secret is refused and spends nothing"
    );
    assert_eq!(
        offers.redeem(&secret("QUFBQUFBQUFBQUFBQUFBQQ"), T0 + 1),
        Ok(())
    );
    assert_eq!(
        offers.redeem(&secret("QUFBQUFBQUFBQUFBQUFBQQ"), T0 + 2),
        Err(Refusal::None),
        "the secret pairs one device"
    );
    assert_eq!(
        offers.redeem(&code("482913"), T0 + 2),
        Err(Refusal::None),
        "the code ends with the secret"
    );

    issue(&mut offers, T0);
    assert!(offers.view(T0 + LINK_LIFETIME_MS - 1).is_some());
    assert_eq!(
        offers.redeem(&secret("QUFBQUFBQUFBQUFBQUFBQQ"), T0 + LINK_LIFETIME_MS),
        Err(Refusal::Expired)
    );
    assert_eq!(offers.view(T0 + LINK_LIFETIME_MS), None);
}

#[test]
fn the_typed_code_takes_five_attempts_and_five_minutes() {
    let mut offers = Offers::default();
    issue(&mut offers, T0);
    for left in (0..CODE_ATTEMPTS).rev() {
        assert_eq!(
            offers.redeem(&code("000000"), T0),
            Err(Refusal::Wrong {
                attempts_left: Some(left)
            })
        );
    }
    assert_eq!(
        offers.redeem(&code("482913"), T0),
        Err(Refusal::None),
        "the right code no longer helps"
    );
    let view = offers.view(T0).expect("the link stays in force");
    assert_eq!((view.code, view.attempts_left), (None, 0));
    assert_eq!(
        offers.redeem(&secret("QUFBQUFBQUFBQUFBQUFBQQ"), T0),
        Ok(()),
        "guessed codes do not stop the QR link"
    );

    issue(&mut offers, T0);
    assert_eq!(
        offers.redeem(&code("482913"), T0 + CODE_LIFETIME_MS),
        Err(Refusal::Expired)
    );
    issue(&mut offers, T0);
    assert_eq!(
        offers.redeem(&code("482913"), T0 + CODE_LIFETIME_MS - 1),
        Ok(())
    );
    assert!(offers.view(T0).is_none(), "the code ends the link too");
}

#[test]
fn the_link_carries_the_endpoint_relay_and_secret() {
    let settings = Settings::parse("https://relay.adehq.dev/", "https://app.adehq.dev").unwrap();
    assert_eq!(
        settings.link(ENDPOINT, "QUFBQUFBQUFBQUFBQUFBQQ"),
        format!(
            "https://app.adehq.dev/#v=1&n={ENDPOINT}&r=https%3A%2F%2Frelay.adehq.dev&c=QUFBQUFBQUFBQUFBQUFBQQ"
        )
    );
    let local = Settings::parse("http://127.0.0.1:47301", "http://127.0.0.1:47302/").unwrap();
    assert_eq!(
        local.link(ENDPOINT, "QUFBQUFBQUFBQUFBQUFBQQ"),
        format!(
            "http://127.0.0.1:47302/#v=1&n={ENDPOINT}&r=http%3A%2F%2F127.0.0.1%3A47301&c=QUFBQUFBQUFBQUFBQUFBQQ"
        )
    );
    for (relay, app) in [
        ("https://relay.adehq.dev.", "https://app.adehq.dev"),
        ("https://relay.adehq.dev", "https://app.adehq.dev./"),
        ("https://relay.adehq.dev/relay", "https://app.adehq.dev"),
        ("ftp://relay.adehq.dev", "https://app.adehq.dev"),
        ("https://relay.adehq.dev", "https://app.adehq.dev/?pair"),
    ] {
        assert!(
            Settings::parse(relay, app).is_err(),
            "{relay} {app} must be refused"
        );
    }
}

/// The phone (ADE-43b) takes an http relay only on a loopback host and only from a page on one,
/// and a relay host only of letters, digits and hyphens: the core takes the same, so it never
/// shows a QR code the phone refuses.
#[test]
fn config_takes_only_origins_the_phone_accepts() {
    for (relay, app) in [
        ("https://relay.adehq.dev", "https://app.adehq.dev"),
        ("https://relay.adehq.dev", "http://localhost:47302"),
        ("https://[::1]:47301", "https://app.adehq.dev"),
        ("http://localhost:47301", "https://localhost:47302"),
        ("http://[::1]:47301", "http://[::1]:47302"),
        ("http://127.0.0.1:47301", "http://127.0.0.1:47302"),
    ] {
        assert!(
            Settings::parse(relay, app).is_ok(),
            "{relay} {app} must be taken"
        );
    }
    for (relay, app) in [
        ("http://relay.adehq.dev", "http://127.0.0.1:47302"),
        ("http://127.0.0.2:47301", "http://127.0.0.1:47302"),
        ("https://relay.adehq.dev", "http://app.adehq.dev"),
        ("https://relay.adehq.dev", "http://192.168.1.20:8080"),
        ("http://127.0.0.1:47301", "https://app.adehq.dev"),
        ("https://relay_1.adehq.dev", "https://app.adehq.dev"),
        ("https://[2001:db8::1]", "https://app.adehq.dev"),
    ] {
        assert!(
            Settings::parse(relay, app).is_err(),
            "{relay} {app} must be refused"
        );
    }
}

#[test]
fn the_core_key_is_kept_and_a_damaged_file_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
    let path = platform.paths.dirs().state.join(super::key::FILE);
    let first = super::key::load_or_create(platform.paths.as_ref(), &path).unwrap();
    let again = super::key::load_or_create(platform.paths.as_ref(), &path).unwrap();
    assert_eq!(
        first.public(),
        again.public(),
        "the endpoint id survives a restart"
    );
    // Unix permission bits; an OS without them has nothing to read here.
    if let Some(created) = unix_mode(&path) {
        assert_eq!(created, 0o600, "a new key file is owner-only");
        set_unix_mode(&path, 0o644);
        let narrowed = super::key::load_or_create(platform.paths.as_ref(), &path).unwrap();
        assert_eq!(
            unix_mode(&path),
            Some(0o600),
            "a key file with looser bits is narrowed"
        );
        assert_eq!(
            narrowed.public(),
            first.public(),
            "narrowing keeps the endpoint id"
        );
    }
    std::fs::write(&path, "not a key\n").unwrap();
    assert!(super::key::load_or_create(platform.paths.as_ref(), &path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key\n");
}

/// A relay on loopback over plain HTTP, as `config.toml` may name one.
async fn relay() -> (Server, RelayUrl) {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url: RelayUrl = format!("http://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let mut relay = RelayConfig::from_http_listener(listener).unwrap();
    relay.relay_urls = Some(RelayUrls::new([url.clone()]).unwrap());
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    (Server::spawn(config).await.unwrap(), url)
}

/// A core with `relay_url` in its `config.toml`, and the owner's local endpoint. The relay is
/// plain http on loopback, so `app_url` is on loopback too (§4.8); nothing serves it here.
struct Core {
    _root: tempfile::TempDir,
    state: std::path::PathBuf,
    client: Platform,
    service: Weak<Service>,
    task: Option<JoinHandle<Result<(), StartError>>>,
}

impl Core {
    fn start(relay: &RelayUrl) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let client = machine.another_instance();
        let config = platform.paths.dirs().config.clone();
        platform.paths.ensure_private_dir(&config).unwrap();
        let origin = relay.to_string();
        std::fs::write(
            config.join("config.toml"),
            format!(
                "relay_url = {:?}\napp_url = \"http://127.0.0.1:47398\"\n",
                origin.trim_end_matches('/')
            ),
        )
        .unwrap();
        let state = platform.paths.dirs().state.clone();
        let (serving, served) = mpsc::channel();
        let task = thread::Builder::new()
            .name("service-test-remote".into())
            .spawn(move || {
                run_service(
                    platform,
                    Options::default(),
                    crate::ipc::default_limits(),
                    None,
                    move |service| {
                        let _ = serving.send(service.clone());
                    },
                )
            })
            .unwrap();
        let service = Arc::downgrade(&served.recv_timeout(BOUND).expect("the core serves"));
        Self {
            _root: root,
            state,
            client,
            service,
            task: Some(task),
        }
    }

    /// The running core. The fixture holds it weakly: `stop` waits until the service is gone.
    fn service(&self) -> Arc<Service> {
        self.service.upgrade().expect("the core runs")
    }

    async fn owner(&self) -> Owner {
        let mut owner = Owner {
            stream: self.client.ipc.connect(BOUND).await.unwrap().stream,
            next: 0,
        };
        owner
            .write(&json!({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "remote-test", "version": "1"}, "features": []}))
            .await;
        assert_eq!(owner.read().await["t"], "welcome");
        let deadline = Instant::now() + BOUND;
        while owner.call("core.status", json!({})).await["result"]["core"]["state"] == "starting" {
            assert!(
                Instant::now() < deadline,
                "the core did not finish starting"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        owner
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

struct Owner {
    stream: Box<dyn IpcStream>,
    next: u32,
}

impl Owner {
    async fn write(&mut self, frame: &Value) {
        let body = serde_json::to_vec(frame).unwrap();
        let length = u32::try_from(body.len() + 1).unwrap();
        timeout(BOUND, async {
            self.stream.write_u32(length).await?;
            self.stream.write_u8(0).await?;
            self.stream.write_all(&body).await
        })
        .await
        .unwrap()
        .unwrap();
    }

    async fn read(&mut self) -> Value {
        timeout(BOUND, async {
            let length = self.stream.read_u32().await?;
            assert_eq!(self.stream.read_u8().await?, 0);
            let mut body = vec![0; length as usize - 1];
            self.stream.read_exact(&mut body).await?;
            std::io::Result::Ok(serde_json::from_slice::<Value>(&body).unwrap())
        })
        .await
        .unwrap()
        .unwrap()
    }

    async fn call(&mut self, op: &str, args: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.write(&json!({"t": "req", "id": id, "op": op, "args": args}))
            .await;
        let response = self.read().await;
        assert_eq!(response["id"], id, "{response}");
        response
    }
}

/// The phone: its own key, our relay only, and the core known by endpoint id alone.
struct Phone {
    endpoint: Endpoint,
    core: EndpointAddr,
}

impl Phone {
    async fn new(relay: &RelayUrl, core: &str) -> Self {
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::custom([relay.clone()]))
            .bind()
            .await
            .unwrap();
        let core =
            EndpointAddr::new(EndpointId::from_str(core).unwrap()).with_relay_url(relay.clone());
        Self { endpoint, core }
    }

    async fn dial(&self) -> Session {
        let connection = timeout(BOUND, self.endpoint.connect(self.core.clone(), ALPN))
            .await
            .expect("bounded connect")
            .expect("the core accepts the ALPN");
        let (send, recv) = connection.open_bi().await.unwrap();
        Session {
            connection,
            send,
            recv,
            next: 0,
        }
    }
}

struct Session {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
    next: u32,
}

impl Session {
    /// Core IPC §2.2 framing: length (1 + payload), type, payload.
    async fn raw(&mut self, length: u32, kind: u8, payload: &[u8]) {
        let mut frame = length.to_be_bytes().to_vec();
        frame.push(kind);
        frame.extend_from_slice(payload);
        timeout(BOUND, self.send.write_all(&frame))
            .await
            .unwrap()
            .unwrap();
    }

    async fn write(&mut self, frame: &Value) {
        let body = serde_json::to_vec(frame).unwrap();
        self.raw(u32::try_from(body.len() + 1).unwrap(), 0, &body)
            .await;
    }

    async fn read(&mut self) -> Value {
        timeout(BOUND, async {
            let mut header = [0; 5];
            self.recv.read_exact(&mut header).await.unwrap();
            assert_eq!(header[4], 0, "a JSON frame");
            let length = u32::from_be_bytes(header[..4].try_into().unwrap());
            let mut body = vec![0; length as usize - 1];
            self.recv.read_exact(&mut body).await.unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()
        })
        .await
        .expect("a frame from the core")
    }

    async fn hello(&mut self, scheme: &str) -> Value {
        self.write(&json!({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "ade-ui", "version": "0.1.0"}, "features": [], "auth": {"scheme": scheme}}))
            .await;
        self.read().await
    }

    async fn call(&mut self, op: &str, args: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.write(&json!({"t": "req", "id": id, "op": op, "args": args}))
            .await;
        let response = self.read().await;
        assert_eq!(response["id"], id, "{response}");
        response
    }

    /// The bye that ends the connection, then the QUIC close with the matching code.
    async fn refused(&mut self, bye: &Value, code: &str, close: u32) {
        assert_eq!(bye["t"], "bye", "{bye}");
        assert_eq!(bye["code"], code, "{bye}");
        let closed = timeout(BOUND, self.connection.closed())
            .await
            .expect("the core closes the connection");
        match closed {
            ConnectionError::ApplicationClosed(close_frame) => {
                assert_eq!(
                    close_frame.error_code,
                    VarInt::from_u32(close),
                    "{close_frame:?}"
                )
            }
            other => panic!("closed with {other:?}, not code {close}"),
        }
    }
}

/// The link's `n` and `c`.
fn link_parts(link: &str) -> (String, String) {
    let fragment = link.split_once('#').unwrap().1;
    let field = |name: &str| {
        fragment
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .unwrap()
            .to_owned()
    };
    (field("n"), field("c"))
}

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn an_unpaired_endpoint_gets_only_the_pairing_exchange() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let status = owner.call("remote.status", json!({})).await;
        assert_eq!(
            status["result"]["state"], "off",
            "no offer, no paired device: {status}"
        );
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, _) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;

        let mut stranger = phone.dial().await;
        let bye = stranger.hello("remote-session").await;
        stranger.refused(&bye, "unauthenticated", 1008).await;

        let mut pairing = phone.dial().await;
        let welcome = pairing.hello("remote-pairing").await;
        assert_eq!(
            welcome["principal"],
            json!({"kind": "pairing", "via": "remote-pairing"}),
            "{welcome}"
        );
        assert_eq!(
            welcome["grants"],
            json!([{"ops": ["remote.pair"], "scope": {"kind": "all"}}])
        );
        for (op, args) in [
            ("project.list", json!({})),
            ("device.pair", json!({"code": "000000", "name": "Телефон"})),
            ("remote.pairing_offer", json!({})),
        ] {
            let refused = pairing.call(op, args).await;
            assert_eq!(
                refused["error"]["code"], "permission_denied",
                "{op}: {refused}"
            );
        }
        let devices = owner.call("device.list", json!({})).await;
        assert_eq!(devices["result"]["devices"], json!([]), "{devices}");
    });
}

#[test]
fn a_paired_endpoint_gets_the_core_protocol_and_a_secret_pairs_once() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;

        // A link left on screen for its 10 minutes no longer pairs, unused or not.
        let stale = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, stale) = link_parts(stale["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        core.service().remote.advance_clock(LINK_LIFETIME_MS);
        let expired = pairing
            .call("remote.pair", json!({"secret": stale, "name": "Телефон"}))
            .await;
        assert_eq!(
            expired["error"]["code"], "pairing_code_invalid",
            "{expired}"
        );
        assert_eq!(
            expired["error"]["details"]["reason"], "expired",
            "{expired}"
        );

        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (_, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let paired = pairing
            .call(
                "remote.pair",
                json!({"secret": secret, "name": " Телефон "}),
            )
            .await;
        let device = paired["result"]["device_id"]
            .as_str()
            .expect("paired")
            .to_owned();
        let again = pairing
            .call("remote.pair", json!({"secret": secret, "name": "Второй"}))
            .await;
        assert_eq!(again["error"]["code"], "pairing_code_invalid", "{again}");
        assert_eq!(again["error"]["details"]["reason"], "none", "{again}");

        let mut session = phone.dial().await;
        let welcome = session.hello("remote-session").await;
        assert_eq!(
            welcome["principal"],
            json!({"kind": "phone", "via": "remote-session", "device_id": device}),
            "{welcome}"
        );
        let projects = session.call("project.list", json!({})).await;
        assert_eq!(projects["ok"], true, "{projects}");
        let denied = session.call("remote.pairing_offer", json!({})).await;
        assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");

        let listed = owner.call("device.list", json!({})).await;
        let devices = &listed["result"]["devices"];
        assert_eq!(devices.as_array().unwrap().len(), 1, "{listed}");
        assert_eq!(devices[0]["name"], "Телефон");
        assert_eq!(devices[0]["access"], "remote");
        assert_eq!(devices[0]["connected"], true, "{listed}");
    });
}

/// ADE-661: a phone that comes back does not wait for the welcome before it asks.
#[test]
fn requests_right_behind_the_hello_are_answered_after_the_welcome_or_not_at_all() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let hello = json!({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "ade-ui", "version": "0.1.0"}, "features": [], "auth": {"scheme": "remote-session"}});
        let reads = [
            json!({"t": "req", "id": 1, "op": "core.status", "args": {}}),
            json!({"t": "req", "id": 2, "op": "events.subscribe", "args": {"topics": ["core", "projects"], "snapshot": true}}),
            json!({"t": "req", "id": 3, "op": "project.list", "args": {}}),
        ];

        let mut stranger = phone.dial().await;
        stranger.write(&hello).await;
        for read in &reads {
            stranger.write(read).await;
        }
        let bye = stranger.read().await;
        stranger.refused(&bye, "unauthenticated", 1008).await;

        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        let paired = pairing
            .call("remote.pair", json!({"secret": secret, "name": "Телефон"}))
            .await;
        assert_eq!(paired["ok"], true, "{paired}");

        let mut session = phone.dial().await;
        session.write(&hello).await;
        for read in &reads {
            session.write(read).await;
        }
        let welcome = session.read().await;
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        for id in 1..=3 {
            let answer = session.read().await;
            assert_eq!(answer["id"], id, "{answer}");
            assert_eq!(answer["ok"], true, "{answer}");
        }
    });
}

/// `lan.json` stays exactly as a core before §4.8 reads and writes it, so going back to such a
/// core and forward again keeps every pairing; phones paired through the relay are in
/// `remote.json`.
#[test]
fn a_phone_paired_through_the_relay_leaves_lan_json_as_before() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let configured = owner
            .call("lan.configure", json!({"enabled": false, "port": 47310}))
            .await;
        assert_eq!(configured["ok"], true, "{configured}");
        let before_relay = json!({"version": 1, "enabled": false, "port": 47310, "devices": []});
        let read = |file: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(core.state.join(file)).unwrap()).unwrap()
        };

        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        let paired = pairing
            .call("remote.pair", json!({"secret": secret, "name": "Телефон"}))
            .await;
        let device = paired["result"]["device_id"]
            .as_str()
            .expect("paired")
            .to_owned();
        let mut session = phone.dial().await;
        session.hello("remote-session").await;

        assert_eq!(read(crate::lan::records::FILE), before_relay);
        let remote = read(crate::lan::records::REMOTE_FILE);
        assert_eq!(remote["version"], 1, "{remote}");
        assert_eq!(remote["devices"][0]["id"], device, "{remote}");
        assert_eq!(
            remote["devices"][0]["endpoint_id"],
            phone.endpoint.id().to_string()
        );

        let revoked = owner
            .call("device.revoke", json!({"device_id": device}))
            .await;
        assert_eq!(revoked["ok"], true, "{revoked}");
        assert_eq!(read(crate::lan::records::FILE), before_relay);
        assert_eq!(
            read(crate::lan::records::REMOTE_FILE),
            json!({"version": 1, "devices": []})
        );
    });
}

#[test]
fn revoking_a_remote_device_cuts_it_off() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let code = offer["result"]["code"].as_str().unwrap().to_owned();
        let (endpoint, _) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        let paired = pairing
            .call("remote.pair", json!({"code": code, "name": "Телефон"}))
            .await;
        let device = paired["result"]["device_id"]
            .as_str()
            .expect("paired")
            .to_owned();

        let mut session = phone.dial().await;
        session.hello("remote-session").await;
        assert_eq!(session.call("project.list", json!({})).await["ok"], true);
        let revoked = owner
            .call("device.revoke", json!({"device_id": device}))
            .await;
        assert_eq!(revoked["ok"], true, "{revoked}");
        let bye = session.read().await;
        session.refused(&bye, "capability_revoked", 1008).await;

        let mut again = phone.dial().await;
        let bye = again.hello("remote-session").await;
        again.refused(&bye, "unauthenticated", 1008).await;
        let listed = owner.call("device.list", json!({})).await;
        assert_eq!(listed["result"]["devices"], json!([]), "{listed}");
    });
}

#[test]
fn a_phones_new_connection_ends_its_older_one_after_a_while_or_with_itself() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        let paired = pairing
            .call("remote.pair", json!({"secret": secret, "name": "Телефон"}))
            .await;
        assert_eq!(paired["ok"], true, "{paired}");

        let mut first = phone.dial().await;
        first.hello("remote-session").await;
        let mut second = phone.dial().await;
        let since = Instant::now();
        assert_eq!(second.hello("remote-session").await["t"], "welcome");
        let bye = first.read().await;
        assert!(since.elapsed() >= REPLACED_BOUND, "{:?}", since.elapsed());
        first.refused(&bye, "slow_consumer", 4004).await;
        assert_eq!(second.call("project.list", json!({})).await["ok"], true);

        let mut third = phone.dial().await;
        let since = Instant::now();
        assert_eq!(third.hello("remote-session").await["t"], "welcome");
        third.connection.close(VarInt::from_u32(0), b"");
        let bye = second.read().await;
        assert!(since.elapsed() < REPLACED_BOUND, "{:?}", since.elapsed());
        second.refused(&bye, "slow_consumer", 4004).await;
    });
}

#[test]
fn a_replaced_connection_ends_while_the_core_waits_to_write_to_the_new_one() {
    /// What the phone takes before it reads. A frame beyond it waits in the core's write.
    const WINDOW: u32 = 1_024;
    const ANSWERS: u32 = 40;

    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let narrow = QuicTransportConfig::builder()
            .stream_receive_window(VarInt::from_u32(WINDOW))
            .build();
        let phone = Phone {
            endpoint: Endpoint::builder(presets::Minimal)
                .relay_mode(RelayMode::custom([url.clone()]))
                .transport_config(narrow)
                .bind()
                .await
                .unwrap(),
            core: EndpointAddr::new(EndpointId::from_str(&endpoint).unwrap())
                .with_relay_url(url.clone()),
        };
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        let paired = pairing
            .call("remote.pair", json!({"secret": secret, "name": "Телефон"}))
            .await;
        assert_eq!(paired["ok"], true, "{paired}");

        let mut first = phone.dial().await;
        first.hello("remote-session").await;
        let mut second = phone.dial().await;
        assert_eq!(second.hello("remote-session").await["t"], "welcome");
        for id in 1..=ANSWERS {
            second
                .write(&json!({"t": "req", "id": id, "op": "core.status", "args": {}}))
                .await;
        }
        // Nothing reads the answers until the first connection has got its end.
        let bye = first.read().await;
        first.refused(&bye, "slow_consumer", 4004).await;
        let mut waited = 0;
        for _ in 0..ANSWERS {
            waited += second.read().await.to_string().len();
        }
        assert!(waited > 2 * WINDOW as usize, "only {waited} bytes waited");
    });
}

#[test]
fn the_typed_code_over_the_relay_keeps_its_attempt_limit() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let right = offer["result"]["code"].as_str().unwrap().to_owned();
        let wrong = if right == "000000" {
            "000001"
        } else {
            "000000"
        };
        let (endpoint, _) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;
        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        for left in (0..CODE_ATTEMPTS).rev() {
            let refused = pairing
                .call("remote.pair", json!({"code": wrong, "name": "Телефон"}))
                .await;
            assert_eq!(
                refused["error"]["code"], "pairing_code_invalid",
                "{refused}"
            );
            assert_eq!(
                refused["error"]["details"]["attempts_left"], left,
                "{refused}"
            );
        }
        let late = pairing
            .call("remote.pair", json!({"code": right, "name": "Телефон"}))
            .await;
        assert_eq!(late["error"]["details"]["reason"], "none", "{late}");
        let status = owner.call("remote.status", json!({})).await;
        assert_eq!(status["result"]["pairing"]["code"], Value::Null, "{status}");
        assert_eq!(status["result"]["pairing"]["attempts_left"], 0, "{status}");
        let listed = owner.call("device.list", json!({})).await;
        assert_eq!(listed["result"]["devices"], json!([]), "{listed}");
    });
}

#[test]
fn the_frame_limits_hold_on_the_iroh_stream() {
    runtime().block_on(async {
        let (_relay, url) = relay().await;
        let core = Core::start(&url);
        let mut owner = core.owner().await;
        let offer = owner.call("remote.pairing_offer", json!({})).await;
        let (endpoint, secret) = link_parts(offer["result"]["link"].as_str().unwrap());
        let phone = Phone::new(&url, &endpoint).await;

        // One byte over a 64 KiB hello: refused from its length prefix.
        let mut oversized = phone.dial().await;
        oversized.raw(65_538, 0, b"{").await;
        let bye = oversized.read().await;
        assert_eq!(bye["details"]["limit"], 65_536, "{bye}");
        oversized.refused(&bye, "frame_too_large", 1009).await;

        let mut pairing = phone.dial().await;
        pairing.hello("remote-pairing").await;
        pairing
            .call("remote.pair", json!({"secret": secret, "name": "Телефон"}))
            .await;
        let mut session = phone.dial().await;
        let welcome = session.hello("remote-session").await;
        let limit = welcome["limits"]["max_frame_bytes"].as_u64().unwrap();
        session
            .raw(u32::try_from(limit + 2).unwrap(), 0, b"{")
            .await;
        let bye = session.read().await;
        session.refused(&bye, "frame_too_large", 1009).await;

        let mut binary = phone.dial().await;
        binary.hello("remote-session").await;
        binary.raw(2, 1, b"\x01").await;
        let bye = binary.read().await;
        assert_eq!(bye["details"]["reason"], "client_binary", "{bye}");
        binary.refused(&bye, "bad_frame", 4003).await;
    });
}
