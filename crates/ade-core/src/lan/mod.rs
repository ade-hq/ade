//! ADE in a browser on the home network (core IPC §4.7, S7 first cut): the owner's switch and
//! port, the listener on the machine's home-network addresses, one-time pairing codes, paired
//! devices and their revocation. Plain HTTP: the owner accepted it for the home network
//! (decision 45); TLS and accounts are not in this cut.

mod assets;
mod fence;
mod pairing;
mod records;
mod server;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use ade_platform::{InterfaceAddress, PlatformError};
use serde_json::json;
use uuid::Uuid;

use crate::{
    events::ConnectionId,
    ipc::{Fault, error, internal, not_found},
    supervisor::{Service, now, timestamp},
    wire::{
        common::{Error, ErrorCode},
        lan::{
            ConfigureArgs, Device, DeviceListResult, ListenerFailure, ListenerState, PairArgs,
            PairResult, Pairing, RevokeResult, StatusResult,
        },
    },
};

pub(crate) use fence::{Fence, Pass, Revoked};
use pairing::{Pairings, Refusal};

/// The listener's port until the owner picks another.
pub(crate) const DEFAULT_PORT: u16 = 8740;
/// How often a listener that is on retries a failed start or follows a changed address.
pub(crate) const REFRESH_PERIOD: Duration = Duration::from_secs(30);
/// At most this many addresses are bound and shown.
const MAX_ADDRESSES: usize = 16;

pub(crate) struct Lan {
    /// The store and the terminal paths take it for a paired device's effects.
    pub(crate) fence: Arc<Fence>,
    file: PathBuf,
    /// Tests bind these in place of the machine's home-network addresses.
    addresses_override: Option<Vec<Ipv4Addr>>,
    inner: Mutex<Inner>,
}

struct Inner {
    stored: records::LanFile,
    /// The file could not be read at start: the defaults are in force, and the file is left as
    /// it is until the owner changes something.
    unreadable: bool,
    pairing: Pairings,
    listener: Listener,
    /// Every live connection of the LAN listener: the device it belongs to, or none while it
    /// is pairing.
    connections: HashMap<ConnectionId, Option<String>>,
}

enum Listener {
    Off,
    /// One accepting task per bound address, sorted by address.
    Listening {
        port: u16,
        sockets: Vec<(Ipv4Addr, tokio::task::JoinHandle<()>)>,
    },
    Failed(ListenerFailure),
}

impl Lan {
    /// Reads `lan.json` in `state_dir`. Starts nothing: `boot` does, inside the runtime.
    pub(crate) fn open(state_dir: &Path) -> Self {
        let file = state_dir.join(records::FILE);
        let (stored, unreadable) = match records::load(&file) {
            Ok(stored) => (stored, false),
            Err(_) => (records::LanFile::default(), true),
        };
        Self {
            fence: Arc::default(),
            file,
            addresses_override: None,
            inner: Mutex::new(Inner {
                stored,
                unreadable,
                pairing: Pairings::default(),
                listener: Listener::Off,
                connections: HashMap::new(),
            }),
        }
    }

    /// Binds these addresses in place of the machine's home-network addresses (tests).
    pub(crate) fn override_addresses(&mut self, addresses: Vec<Ipv4Addr>) {
        self.addresses_override = Some(addresses);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("LAN state poisoned")
    }

    /// Starts the listener when the owner left it on. Call inside the runtime.
    pub(crate) fn boot(&self, service: &Arc<Service>) {
        let mut inner = self.lock();
        if inner.unreadable {
            service.trace("lan.file_unreadable");
        }
        self.apply(service, &mut inner);
    }

    /// Retries a failed start and follows changed addresses while the switch is on.
    pub(crate) fn refresh(&self, service: &Arc<Service>) {
        let mut inner = self.lock();
        if inner.stored.enabled {
            self.apply(service, &mut inner);
        }
    }

    /// Stops accepting; the hub closes the open connections during the ordered stop.
    pub(crate) fn shutdown(&self) {
        let mut inner = self.lock();
        stop(&mut inner.listener);
        inner.pairing.clear();
    }

    pub(crate) fn status(&self) -> StatusResult {
        let mut inner = self.lock();
        status(&mut inner)
    }

    pub(crate) fn configure(
        &self,
        service: &Arc<Service>,
        args: ConfigureArgs,
    ) -> Result<StatusResult, Error<ErrorCode>> {
        let mut inner = self.lock();
        let mut stored = inner.stored.clone();
        stored.enabled = args.enabled;
        stored.port = args.port;
        self.save(service, &stored)?;
        inner.stored = stored;
        inner.unreadable = false;
        self.apply(service, &mut inner);
        Ok(status(&mut inner))
    }

    /// A new code for the window to show; it replaces any code in force.
    pub(crate) fn pairing_code(&self) -> Result<Pairing, Error<ErrorCode>> {
        let mut inner = self.lock();
        match inner.listener {
            Listener::Listening { .. } => {}
            Listener::Off => return Err(not_listening("off")),
            Listener::Failed(_) => return Err(not_listening("failed")),
        }
        let random = pairing::random_code_number().map_err(|_| internal())?;
        Ok(pairing_view(&inner.pairing.issue(now(), random)))
    }

    pub(crate) fn devices(&self) -> DeviceListResult {
        let inner = self.lock();
        DeviceListResult {
            devices: inner
                .stored
                .devices
                .iter()
                .map(|device| Device {
                    id: device.id.clone(),
                    name: device.name.clone(),
                    paired_at: timestamp(device.paired_at),
                    last_seen_at: device.last_seen_at.map(timestamp),
                    connected: inner
                        .connections
                        .values()
                        .any(|owner| owner.as_deref() == Some(device.id.as_str())),
                })
                .collect(),
        }
    }

    /// Forgets the device and closes its connections at once (bye `capability_revoked`).
    pub(crate) fn revoke(
        &self,
        service: &Service,
        device_id: &str,
    ) -> Result<RevokeResult, Error<ErrorCode>> {
        let closing: Vec<ConnectionId> = {
            let mut inner = self.lock();
            let mut stored = inner.stored.clone();
            let before = stored.devices.len();
            stored.devices.retain(|device| device.id != device_id);
            if stored.devices.len() == before {
                return Err(not_found("device", device_id));
            }
            self.save(service, &stored)?;
            inner.stored = stored;
            // Waits for an admission or input of the device that is passing now; none passes
            // after this line.
            self.fence.revoke(device_id);
            inner
                .connections
                .iter()
                .filter(|(_, owner)| owner.as_deref() == Some(device_id))
                .map(|(id, _)| *id)
                .collect()
        };
        // The device is gone under the lock, so a connection that registers after this point
        // is refused (`connected`); every one registered before is closed here. What its
        // requests still do on blocking threads meets the fence.
        for id in closing {
            service.hub.close(id, Fault::CapabilityRevoked);
        }
        Ok(RevokeResult {
            device_id: device_id.to_owned(),
        })
    }

    /// Redeems the code in force and stores a new device with the hash of its new token.
    pub(crate) fn pair(
        &self,
        service: &Service,
        args: &PairArgs,
    ) -> Result<PairResult, Error<ErrorCode>> {
        let name = args.name.trim();
        let mut inner = self.lock();
        inner.pairing.redeem(&args.code, now()).map_err(refusal)?;
        let token = records::new_token().map_err(|_| internal())?;
        let device_id = Uuid::now_v7().to_string();
        let mut stored = inner.stored.clone();
        stored.devices.push(records::DeviceRecord {
            id: device_id.clone(),
            name: name.chars().take(64).collect(),
            token_sha256: records::hash_token(&token),
            paired_at: now(),
            last_seen_at: None,
        });
        self.save(service, &stored)?;
        inner.stored = stored;
        Ok(PairResult { device_id, token })
    }

    /// The paired device a token belongs to.
    pub(crate) fn authenticate(&self, token: &str) -> Option<String> {
        self.lock()
            .stored
            .device_for_token(token)
            .map(|device| device.id.clone())
    }

    /// Registers a connection that passed `hello`. When the switch was turned off, or its device
    /// revoked, in between, the caller closes it with the fault returned.
    pub(crate) fn connected(
        &self,
        service: &Service,
        id: ConnectionId,
        device: Option<&str>,
    ) -> Result<(), Fault> {
        let mut inner = self.lock();
        if !inner.stored.enabled {
            return Err(Fault::ShuttingDown);
        }
        if let Some(device) = device {
            let Some(record) = inner.stored.device_mut(device) else {
                return Err(Fault::CapabilityRevoked);
            };
            record.last_seen_at = Some(now());
            self.save_seen(service, &inner);
        }
        inner.connections.insert(id, device.map(str::to_owned));
        Ok(())
    }

    pub(crate) fn disconnected(&self, service: &Service, id: ConnectionId) {
        let mut inner = self.lock();
        if let Some(Some(device)) = inner.connections.remove(&id)
            && let Some(record) = inner.stored.device_mut(&device)
        {
            record.last_seen_at = Some(now());
            self.save_seen(service, &inner);
        }
    }

    /// Binds, rebinds or stops the listener to match the stored settings.
    fn apply(&self, service: &Arc<Service>, inner: &mut Inner) {
        if !inner.stored.enabled {
            stop(&mut inner.listener);
            inner.pairing.clear();
            // Each closed connection leaves the map, with its device's last-seen time, when its
            // task ends (`disconnected`).
            for id in inner.connections.keys() {
                service.hub.close(*id, Fault::ShuttingDown);
            }
            return;
        }
        let port = inner.stored.port;
        let addresses = match self.addresses(service) {
            Ok(addresses) => addresses,
            Err(failure) => {
                stop(&mut inner.listener);
                inner.listener = Listener::Failed(failure);
                return;
            }
        };
        // An address that stays keeps its socket: closing it and binding the same address and
        // port again at once could find the old socket still open.
        let mut sockets = Vec::new();
        match std::mem::replace(&mut inner.listener, Listener::Off) {
            Listener::Listening {
                port: bound,
                sockets: current,
            } if bound == port => {
                for (address, task) in current {
                    if addresses.contains(&address) {
                        sockets.push((address, task));
                    } else {
                        task.abort();
                    }
                }
            }
            mut other => stop(&mut other),
        }
        let mut failure = None;
        for address in addresses {
            if sockets.iter().any(|(bound, _)| *bound == address) {
                continue;
            }
            match bind(address, port) {
                Ok(socket) => sockets.push((
                    address,
                    tokio::spawn(server::serve(Arc::downgrade(service), socket)),
                )),
                Err(error) => {
                    service.trace("lan.bind_failed");
                    failure.get_or_insert(error);
                }
            }
        }
        sockets.sort_by_key(|(address, _)| *address);
        // An address that failed is tried again at the next refresh, since the bound list then
        // differs from the machine's.
        inner.listener = if sockets.is_empty() {
            Listener::Failed(failure.unwrap_or(ListenerFailure::OsError))
        } else {
            Listener::Listening { port, sockets }
        };
    }

    fn addresses(&self, service: &Service) -> Result<Vec<Ipv4Addr>, ListenerFailure> {
        if let Some(addresses) = &self.addresses_override {
            return Ok(addresses.clone());
        }
        let candidates =
            service
                .platform
                .network
                .lan_candidates()
                .map_err(|error| match error {
                    PlatformError::Unsupported { .. } => ListenerFailure::Unsupported,
                    _ => ListenerFailure::OsError,
                })?;
        let addresses = home_addresses(&candidates);
        if addresses.is_empty() {
            return Err(ListenerFailure::NoPrivateAddress);
        }
        Ok(addresses)
    }

    fn save(&self, service: &Service, stored: &records::LanFile) -> Result<(), Error<ErrorCode>> {
        records::save(service.platform.paths.as_ref(), &self.file, stored).map_err(|_| {
            service.trace("lan.save_failed");
            internal()
        })
    }

    /// Last-seen times are a convenience: a failed write is traced and changes nothing else.
    fn save_seen(&self, service: &Service, inner: &Inner) {
        if inner.unreadable {
            return;
        }
        if records::save(service.platform.paths.as_ref(), &self.file, &inner.stored).is_err() {
            service.trace("lan.save_failed");
        }
    }
}

/// The candidates the listener may bind: private IPv4 addresses only (RFC 1918), so ADE never
/// listens on an address the internet can reach. A machine whose only addresses are public gets
/// none, and the listener does not start.
pub(crate) fn home_addresses(candidates: &[InterfaceAddress]) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = candidates
        .iter()
        .map(|candidate| candidate.address)
        .filter(Ipv4Addr::is_private)
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses.truncate(MAX_ADDRESSES);
    addresses
}

fn bind(address: Ipv4Addr, port: u16) -> Result<tokio::net::TcpListener, ListenerFailure> {
    let failure = |error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            ListenerFailure::PortInUse
        } else {
            ListenerFailure::OsError
        }
    };
    let socket = std::net::TcpListener::bind(SocketAddrV4::new(address, port)).map_err(failure)?;
    socket.set_nonblocking(true).map_err(failure)?;
    tokio::net::TcpListener::from_std(socket).map_err(failure)
}

fn stop(listener: &mut Listener) {
    if let Listener::Listening { sockets, .. } = listener {
        for (_, task) in sockets.drain(..) {
            task.abort();
        }
    }
    *listener = Listener::Off;
}

fn status(inner: &mut Inner) -> StatusResult {
    let pairing = inner.pairing.current(now()).map(pairing_view);
    let (state, urls, failure) = match &inner.listener {
        Listener::Off => (ListenerState::Off, Vec::new(), None),
        Listener::Listening { port, sockets } => (
            ListenerState::Listening,
            sockets
                .iter()
                .map(|(address, _)| format!("http://{address}:{port}/"))
                .collect(),
            None,
        ),
        Listener::Failed(failure) => (ListenerState::Failed, Vec::new(), Some(*failure)),
    };
    StatusResult {
        enabled: inner.stored.enabled,
        port: inner.stored.port,
        state,
        urls,
        failure,
        pairing,
    }
}

fn pairing_view(code: &pairing::PairingCode) -> Pairing {
    Pairing {
        code: code.code.clone(),
        expires_at: timestamp(code.expires_at),
        attempts_left: code.attempts_left,
    }
}

fn not_listening(state: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The LAN listener is not running",
        false,
        json!({"state": state}),
    )
}

fn refusal(refusal: Refusal) -> Error<ErrorCode> {
    let (message, details) = match refusal {
        Refusal::None => ("No pairing code is in force", json!({"reason": "none"})),
        Refusal::Expired => ("The pairing code has expired", json!({"reason": "expired"})),
        Refusal::Wrong { attempts_left } => (
            "The pairing code does not match",
            json!({"reason": "wrong", "attempts_left": attempts_left}),
        ),
    };
    error(ErrorCode::PairingCodeInvalid, message, false, details)
}
