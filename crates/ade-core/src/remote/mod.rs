//! ADE through our relay (core IPC §4.8, ADE-43): the core's iroh endpoint. Every ADE dials out
//! to the relay; nobody opens a port. QUIC between the two endpoints is encrypted with their keys,
//! so the relay forwards bytes it cannot read. An endpoint id the core has not paired gets only
//! the pairing exchange; a paired one gets the phone's grants of §3.3.
//!
//! The endpoint starts with the core when a remote device is paired, otherwise on the owner's
//! first pairing offer, and runs until the core stops: a core never paired with a phone keeps no
//! connection to the relay.

mod carrier;
mod key;
mod offer;
#[cfg(test)]
mod tests;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, RelayMode, RelayUrl, SecretKey, Watcher as _,
    endpoint::{Incoming, VarInt, presets},
};
use serde_json::json;
use tokio::time::timeout;
use url::Url;

pub(crate) use offer::Refusal;

use crate::{
    ipc::{Authentication, Fault, connection, error, internal},
    store::Millis,
    supervisor::{Service, now},
    wire::{
        common::{Error, ErrorCode},
        remote::{EndpointFailure, EndpointState, Offer, PairArgs, StatusResult},
    },
};

/// The application protocol the phone dials (ADE-43 contract).
pub(crate) const ALPN: &[u8] = b"adehq/core/1";
pub(crate) const DEFAULT_RELAY_URL: &str = "https://relay.adehq.dev";
pub(crate) const DEFAULT_APP_URL: &str = "https://app.adehq.dev";
/// How long the ordered stop waits for the endpoint to tell its peers it closes.
pub(crate) const CLOSE_BOUND: Duration = Duration::from_secs(1);
/// The hosts a URL may name over plain http: the phone (ADE-43b) dials an http relay only on
/// these, and only from a page on these, which browsers treat as secure.
const LOOPBACK: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// The relay the endpoint dials and the page the QR link opens (`config.toml`).
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    relay: RelayUrl,
    /// `scheme://host[:port]`, as the link and `remote.status` carry it.
    relay_origin: String,
    app_origin: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self::parse(DEFAULT_RELAY_URL, DEFAULT_APP_URL).expect("default remote settings")
    }
}

impl Settings {
    /// Both must be origins the phone accepts (ADE-43b), so every link the core shows can pair:
    /// https, or http on a loopback host; an http relay only with an app on a loopback host; a
    /// relay host of letters, digits and hyphens. A host ending in a dot is refused: WebKit fails
    /// TLS for such a relay (ADE-43 decision 1), and the phone dials the relay the link names.
    pub(crate) fn parse(relay_url: &str, app_url: &str) -> Result<Self, String> {
        let relay_origin = origin("relay_url", relay_url)?;
        let app_origin = origin("app_url", app_url)?;
        if relay_origin.host != "[::1]"
            && !relay_origin.host.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
            })
        {
            return Err(format!(
                "relay_url must name a host of letters, digits and hyphens, such as {DEFAULT_RELAY_URL}"
            ));
        }
        if !relay_origin.secure && !LOOPBACK.contains(&app_origin.host.as_str()) {
            return Err(
                "relay_url over http needs app_url on localhost, 127.0.0.1 or [::1]: the phone \
                 dials a plain http relay only from a page there"
                    .into(),
            );
        }
        let relay = relay_origin
            .text
            .parse()
            .map_err(|_| format!("relay_url: {relay_url:?} is not a relay URL"))?;
        Ok(Self {
            relay,
            relay_origin: relay_origin.text,
            app_origin: app_origin.text,
        })
    }

    /// `<app_url>/#v=1&n=<endpoint id>&r=<relay URL, URL-encoded>&c=<secret>` (ADE-43 addendum 3).
    fn link(&self, endpoint_id: &str, secret: &str) -> String {
        format!(
            "{}/#v=1&n={endpoint_id}&r={}&c={secret}",
            self.app_origin,
            encode(&self.relay_origin)
        )
    }
}

/// An origin from `config.toml`: `scheme://host[:port]`, lowercase, the host punycoded.
struct Origin {
    text: String,
    host: String,
    secure: bool,
}

fn origin(key: &str, text: &str) -> Result<Origin, String> {
    let url = Url::parse(text).map_err(|error| format!("{key}: {error}"))?;
    let host = url.host_str().unwrap_or_default();
    let secure = match url.scheme() {
        "https" => true,
        "http" if LOOPBACK.contains(&host) => false,
        _ => {
            return Err(format!(
                "{key} must be an https URL; plain http is only for localhost, 127.0.0.1 or [::1]"
            ));
        }
    };
    if host.is_empty() || host.ends_with('.') {
        return Err(format!(
            "{key} must name a host without a trailing dot, such as {DEFAULT_RELAY_URL}"
        ));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!(
            "{key} must be an origin without a path, such as {DEFAULT_RELAY_URL}"
        ));
    }
    Ok(Origin {
        text: url.origin().ascii_serialization(),
        host: host.to_owned(),
        secure,
    })
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub(crate) struct Remote {
    settings: Settings,
    key_file: PathBuf,
    /// Added to the core's clock for the offer's times: zero, except where a test moves time on to
    /// see an offer expire through the relay.
    clock_skew: AtomicI64,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The core's runtime, which the endpoint's tasks run on; set at boot.
    runtime: Option<tokio::runtime::Handle>,
    key: Option<SecretKey>,
    /// Binds the endpoint, then accepts its connections; none while off or failed.
    task: Option<tokio::task::JoinHandle<()>>,
    endpoint: Option<Endpoint>,
    failure: Option<EndpointFailure>,
    offer: offer::Offers,
    stopped: bool,
}

/// `wait` tells one wait of the row from the next (docs/contracts/waiting.md).
fn waiting_query<'a>(row: &'a str, wait: Option<&'a str>) -> Vec<(&'static str, &'a str)> {
    let mut query = vec![("section", "overview"), ("waiting", row)];
    query.extend(wait.map(|id| ("wait", id)));
    query
}

fn terminal_query<'a>(terminal: &'a str, project_id: &'a str) -> [(&'static str, &'a str); 3] {
    [
        ("project", project_id),
        ("tab", "worktree"),
        ("terminal", terminal),
    ]
}

/// An address of ADE's window: without a browser's origin and phone key.
fn address(query: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(query)
        .finish();
    format!("?{query}")
}

/// The same row as `Remote::waiting_link` names, for ADE's window.
pub(crate) fn waiting_address(row: &str) -> String {
    address(&waiting_query(row, None))
}

pub(crate) fn wait_address(row: &str, wait: &str) -> String {
    address(&waiting_query(row, Some(wait)))
}

pub(crate) fn terminal_address(terminal: &str, project_id: &str) -> String {
    address(&terminal_query(terminal, project_id))
}

fn account_key_query(account: &str) -> [(&str, &str); 3] {
    [
        ("section", "settings"),
        ("settings", "accounts"),
        ("account_key", account),
    ]
}

pub(crate) fn account_key_address(account: &str) -> String {
    address(&account_key_query(account))
}

impl Remote {
    /// Reads nothing yet: the key is read when the endpoint first starts.
    pub(crate) fn open(state_dir: &Path) -> Self {
        Self {
            settings: Settings::default(),
            key_file: state_dir.join(key::FILE),
            clock_skew: AtomicI64::new(0),
            inner: Mutex::default(),
        }
    }

    /// The time the offer's expiry is measured against.
    fn now(&self) -> Millis {
        now() + self.clock_skew.load(Ordering::Relaxed)
    }

    /// Moves the offer's clock on by `by` milliseconds.
    #[cfg(test)]
    pub(crate) fn advance_clock(&self, by: Millis) {
        self.clock_skew.fetch_add(by, Ordering::Relaxed);
    }

    /// The settings from `config.toml`, before the core serves.
    pub(crate) fn configure(&mut self, settings: Settings) {
        self.settings = settings;
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("remote state poisoned")
    }

    /// Starts the endpoint when a device is paired through the relay. Call inside the runtime.
    pub(crate) fn boot(&self, service: &Arc<Service>) {
        self.lock().runtime = Some(tokio::runtime::Handle::current());
        if service.lan.has_remote_devices() {
            let _ = self.start(service);
        }
    }

    /// Stops accepting and ends the offer; the caller closes the endpoint it returns after the
    /// hub closed the connections.
    pub(crate) fn shutdown(&self) -> Option<Endpoint> {
        let mut inner = self.lock();
        inner.stopped = true;
        if let Some(task) = inner.task.take() {
            task.abort();
        }
        inner.offer.clear();
        inner.endpoint.take()
    }

    pub(crate) fn status(&self) -> StatusResult {
        let now = self.now();
        let mut inner = self.lock();
        let state = match (&inner.failure, &inner.endpoint, &inner.task) {
            (Some(_), _, _) => EndpointState::Failed,
            (None, Some(endpoint), _) => {
                let online = endpoint
                    .home_relay_status()
                    .get()
                    .iter()
                    .any(|relay| relay.is_connected());
                if online {
                    EndpointState::Online
                } else {
                    EndpointState::Connecting
                }
            }
            (None, None, Some(_)) => EndpointState::Connecting,
            (None, None, None) => EndpointState::Off,
        };
        StatusResult {
            state,
            endpoint_id: inner.key.as_ref().map(|key| key.public().to_string()),
            relay_url: self.settings.relay_origin.clone(),
            failure: inner.failure,
            pairing: inner.offer.view(now),
        }
    }

    /// A paired browser can open this terminal using its existing phone key.
    pub(crate) fn terminal_link(&self, terminal: &str, project_id: &str) -> Option<String> {
        self.link_to(&terminal_query(terminal, project_id))
    }

    /// The same for a row of the list of what waits for the owner over all projects.
    pub(crate) fn waiting_link(&self, row: &str) -> Option<String> {
        self.link_to(&waiting_query(row, None))
    }

    pub(crate) fn wait_link(&self, row: &str, wait: &str) -> Option<String> {
        self.link_to(&waiting_query(row, Some(wait)))
    }

    pub(crate) fn account_key_link(&self, account: &str) -> Option<String> {
        self.link_to(&account_key_query(account))
    }

    fn link_to(&self, query: &[(&str, &str)]) -> Option<String> {
        let inner = self.lock();
        let key = inner.key.as_ref()?;
        let mut url = Url::parse(&self.settings.app_origin).ok()?;
        url.query_pairs_mut().extend_pairs(query);
        url.set_fragment(Some(&format!(
            "v=1&n={}&r={}",
            key.public(),
            encode(&self.settings.relay_origin)
        )));
        Some(url.into())
    }

    /// A new offer for the window to show; it replaces any offer in force and starts the endpoint
    /// when it is off.
    pub(crate) fn pairing_offer(&self, service: &Arc<Service>) -> Result<Offer, Error<ErrorCode>> {
        let endpoint_id = self.start(service).map_err(|failure| {
            error(
                ErrorCode::Unavailable,
                "The remote endpoint cannot start",
                false,
                json!({"dependency": "remote_endpoint", "failure": failure}),
            )
        })?;
        let secret = offer::new_secret().map_err(|_| internal())?;
        let link = self.settings.link(&endpoint_id, &secret);
        let qr = offer::qr_rows(&link).map_err(|_| internal())?;
        let code = crate::lan::pairing::random_code_number().map_err(|_| internal())?;
        let now = self.now();
        Ok(self.lock().offer.issue(now, secret, link, qr, code))
    }

    /// Spends the offer in force on `remote.pair` (core IPC §4.8), at this moment.
    pub(crate) fn redeem(&self, args: &PairArgs) -> Result<(), Refusal> {
        let now = self.now();
        self.lock().offer.redeem(args, now)
    }

    /// Starts the endpoint unless it runs; returns this core's endpoint id.
    fn start(&self, service: &Arc<Service>) -> Result<String, EndpointFailure> {
        let mut inner = self.lock();
        if inner.stopped {
            return Err(EndpointFailure::OsError);
        }
        let key = match inner.key.clone() {
            Some(key) => key,
            None => {
                let paths = service.platform.paths.as_ref();
                let Ok(key) = key::load_or_create(paths, &self.key_file) else {
                    service.trace("remote.key_unavailable");
                    inner.failure = Some(EndpointFailure::KeyUnavailable);
                    return Err(EndpointFailure::KeyUnavailable);
                };
                inner.key = Some(key.clone());
                key
            }
        };
        let endpoint_id = key.public().to_string();
        if inner.task.is_some() {
            return Ok(endpoint_id);
        }
        let Some(runtime) = inner.runtime.clone() else {
            return Err(EndpointFailure::OsError);
        };
        inner.failure = None;
        inner.task = Some(runtime.spawn(run(
            Arc::downgrade(service),
            key,
            self.settings.relay.clone(),
        )));
        Ok(endpoint_id)
    }

    /// The bound endpoint, unless the core stopped meanwhile.
    fn bound(&self, endpoint: &Endpoint) -> bool {
        let mut inner = self.lock();
        if inner.stopped {
            return false;
        }
        inner.endpoint = Some(endpoint.clone());
        true
    }

    fn failed(&self, failure: EndpointFailure) {
        let mut inner = self.lock();
        inner.failure = Some(failure);
        inner.task = None;
    }
}

/// Binds the endpoint with our relay only: no n0 relay, no address lookup through n0's DNS, no
/// port mapping. Then accepts its connections until the core stops.
async fn run(service: Weak<Service>, key: SecretKey, relay: RelayUrl) {
    let bound = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(RelayMode::custom([relay]))
        .bind()
        .await;
    let Some(owner) = service.upgrade() else {
        return;
    };
    let endpoint = match bound {
        Ok(endpoint) => endpoint,
        Err(_) => {
            owner.trace("remote.bind_failed");
            owner.remote.failed(EndpointFailure::OsError);
            return;
        }
    };
    if !owner.remote.bound(&endpoint) {
        endpoint.close().await;
        return;
    }
    owner.trace("remote.bound");
    drop(owner);
    while let Some(incoming) = endpoint.accept().await {
        let Some(service) = service.upgrade() else {
            return;
        };
        tokio::spawn(accept(service, incoming));
    }
}

/// One connection: the QUIC handshake and the phone's stream within `hello_timeout_ms`, then the
/// core protocol with the endpoint id the handshake proved.
async fn accept(service: Arc<Service>, incoming: Incoming) {
    let accepted = Instant::now();
    let hello_time = Duration::from_millis(service.limits.hello_timeout_ms);
    let handshake = async { incoming.accept().ok()?.await.ok() };
    let Ok(Some(connection_)) = timeout(hello_time, handshake).await else {
        return;
    };
    let endpoint_id = connection_.remote_id().to_string();
    let streams = timeout(
        hello_time.saturating_sub(accepted.elapsed()),
        connection_.accept_bi(),
    )
    .await;
    let Ok(Ok((send, recv))) = streams else {
        connection_.close(
            VarInt::from(Fault::BadFrame("before_welcome").close_code()),
            b"",
        );
        return;
    };
    connection(
        service,
        carrier::Stream::new(connection_, send, recv),
        Authentication::Remote(endpoint_id),
        hello_time.saturating_sub(accepted.elapsed()),
    )
    .await;
}

pub(crate) fn refusal(refusal: Refusal) -> Error<ErrorCode> {
    let (message, details) = match refusal {
        Refusal::None => ("No pairing offer is in force", json!({"reason": "none"})),
        Refusal::Expired => (
            "The pairing offer has expired",
            json!({"reason": "expired"}),
        ),
        Refusal::Wrong {
            attempts_left: Some(attempts_left),
        } => (
            "The pairing code does not match",
            json!({"reason": "wrong", "attempts_left": attempts_left}),
        ),
        Refusal::Wrong {
            attempts_left: None,
        } => (
            "The pairing link does not match",
            json!({"reason": "wrong"}),
        ),
    };
    error(ErrorCode::PairingCodeInvalid, message, false, details)
}
