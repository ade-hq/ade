//! ADE in a browser on the home network (core IPC §4.7, S7 first cut): the owner's switch and
//! port, the listener on the machine's home-network addresses, one-time pairing codes, paired
//! devices and their revocation. Plain HTTP: the owner accepted it for the home network
//! (decision 45); TLS and accounts are not in this cut. The device list, the revoke and the fence
//! also hold the devices paired through the relay (§4.8, `crate::remote`), which are stored in
//! `remote.json` so that `lan.json` stays as a core before §4.8 reads it.

mod assets;
mod fence;
pub(crate) mod pairing;
pub(crate) mod records;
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
            ConfigureArgs, Device, DeviceAccess, DeviceListResult, ListenerFailure, ListenerState,
            PairArgs, PairResult, Pairing, RevokeResult, StatusResult,
        },
        remote,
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
    remote_file: PathBuf,
    /// Tests bind these in place of the machine's home-network addresses.
    addresses_override: Option<Vec<Ipv4Addr>>,
    inner: Mutex<Inner>,
}

struct Inner {
    stored: records::LanFile,
    /// `lan.json` could not be read at start: the defaults are in force, and the file is left as
    /// it is until the owner changes something.
    unreadable: bool,
    /// The devices paired through the relay, from `remote.json`.
    remote: records::RemoteFile,
    /// `remote.json` could not be read at start: no remote device is known, and the file is left
    /// as it is until the owner pairs a phone through the relay.
    remote_unreadable: bool,
    pairing: Pairings,
    listener: Listener,
    /// Every live connection of the LAN listener and the remote endpoint: how it came and the
    /// device it belongs to, or none while it is pairing.
    connections: HashMap<ConnectionId, Peer>,
}

/// How a device's connection reached the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Via {
    /// The LAN listener (§4.7).
    Lan,
    /// The remote endpoint (§4.8), from this endpoint id.
    Remote(String),
}

struct Peer {
    via: Via,
    device: Option<String>,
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
    /// Reads `lan.json` and `remote.json` in `state_dir`. Starts nothing: `boot` does, inside the
    /// runtime.
    pub(crate) fn open(state_dir: &Path) -> Self {
        let file = state_dir.join(records::FILE);
        let (stored, unreadable) = match records::load(&file) {
            Ok(stored) => (stored, false),
            Err(_) => (records::LanFile::default(), true),
        };
        let remote_file = state_dir.join(records::REMOTE_FILE);
        let (remote, remote_unreadable) = match records::load_remote(&remote_file) {
            Ok(remote) => (remote, false),
            Err(_) => (records::RemoteFile::default(), true),
        };
        Self {
            fence: Arc::default(),
            file,
            remote_file,
            addresses_override: None,
            inner: Mutex::new(Inner {
                stored,
                unreadable,
                remote,
                remote_unreadable,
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
        if inner.remote_unreadable {
            service.trace("lan.remote_file_unreadable");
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
        let lan = inner.stored.devices.iter().map(|device| {
            (
                DeviceAccess::Lan,
                &device.id,
                &device.name,
                device.paired_at,
                device.last_seen_at,
            )
        });
        let remote = inner.remote.devices.iter().map(|device| {
            (
                DeviceAccess::Remote,
                &device.id,
                &device.name,
                device.paired_at,
                device.last_seen_at,
            )
        });
        DeviceListResult {
            devices: lan
                .chain(remote)
                .map(|(access, id, name, paired_at, last_seen_at)| Device {
                    id: id.clone(),
                    name: name.clone(),
                    access,
                    paired_at: timestamp(paired_at),
                    last_seen_at: last_seen_at.map(timestamp),
                    connected: inner
                        .connections
                        .values()
                        .any(|peer| peer.device.as_deref() == Some(id.as_str())),
                })
                .collect(),
        }
    }

    /// Whether any device is paired through the relay; the remote endpoint starts with the core
    /// then (§4.8).
    pub(crate) fn has_remote_devices(&self) -> bool {
        !self.lock().remote.devices.is_empty()
    }

    /// The paired device this endpoint id belongs to.
    pub(crate) fn remote_device(&self, endpoint_id: &str) -> Option<String> {
        self.lock()
            .remote
            .for_endpoint(endpoint_id)
            .map(|device| device.id.clone())
    }

    /// Redeems the pairing offer in force for the endpoint behind `connection` and stores it as a
    /// remote device (§4.8). An endpoint paired before keeps its device id and takes the new name.
    pub(crate) fn pair_remote(
        &self,
        service: &Service,
        connection: ConnectionId,
        args: &remote::PairArgs,
    ) -> Result<remote::PairResult, Error<ErrorCode>> {
        let name: String = args.name.trim().chars().take(64).collect();
        let mut inner = self.lock();
        let Some(Peer {
            via: Via::Remote(endpoint_id),
            ..
        }) = inner.connections.get(&connection)
        else {
            // Only a remote-pairing principal is granted remote.pair, and its connection is
            // registered before welcome.
            return Err(internal());
        };
        let endpoint_id = endpoint_id.clone();
        service
            .remote
            .redeem(args)
            .map_err(crate::remote::refusal)?;
        let mut remote = inner.remote.clone();
        let device_id = match remote
            .devices
            .iter_mut()
            .find(|device| device.endpoint_id == endpoint_id)
        {
            Some(device) => {
                device.name = name;
                device.paired_at = now();
                device.id.clone()
            }
            None => {
                let id = Uuid::now_v7().to_string();
                remote.devices.push(records::RemoteRecord {
                    id: id.clone(),
                    name,
                    endpoint_id,
                    paired_at: now(),
                    last_seen_at: None,
                });
                id
            }
        };
        self.save_remote(service, &remote)?;
        inner.remote = remote;
        inner.remote_unreadable = false;
        Ok(remote::PairResult { device_id })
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
            let mut remote = inner.remote.clone();
            stored.devices.retain(|device| device.id != device_id);
            remote.devices.retain(|device| device.id != device_id);
            // The device is in one of the two files; only that one is written.
            if stored.devices.len() < inner.stored.devices.len() {
                self.save(service, &stored)?;
                inner.stored = stored;
            } else if remote.devices.len() < inner.remote.devices.len() {
                self.save_remote(service, &remote)?;
                inner.remote = remote;
            } else {
                return Err(not_found("device", device_id));
            }
            // Waits for an admission or input of the device that is passing now; none passes
            // after this line.
            self.fence.revoke(device_id);
            inner
                .connections
                .iter()
                .filter(|(_, peer)| peer.device.as_deref() == Some(device_id))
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

    /// Registers a connection that passed `hello`. When the LAN switch was turned off (for a LAN
    /// connection), or its device revoked, in between, the caller closes it with the fault
    /// returned. Otherwise returns the open connections it replaces: the older ones of a phone
    /// that came through the relay, which delivers only to the newest socket of a key (core IPC
    /// §4.8). A LAN device may have several.
    pub(crate) fn connected(
        &self,
        service: &Service,
        id: ConnectionId,
        via: Via,
        device: Option<&str>,
    ) -> Result<Vec<ConnectionId>, Fault> {
        let mut inner = self.lock();
        if via == Via::Lan && !inner.stored.enabled {
            return Err(Fault::ShuttingDown);
        }
        if let Some(device) = device {
            let Some(seen) = last_seen(&mut inner, &via, device) else {
                return Err(Fault::CapabilityRevoked);
            };
            *seen = Some(now());
            self.save_seen(service, &inner, &via);
        }
        let replaced: Vec<ConnectionId> = match (&via, device) {
            (Via::Remote(_), Some(device)) => inner
                .connections
                .iter()
                .filter(|(_, peer)| peer.via == via && peer.device.as_deref() == Some(device))
                .map(|(id, _)| *id)
                .collect(),
            _ => Vec::new(),
        };
        // Under the lock: of two connections at once the later one replaces the other.
        let _ = crate::events::Hub::replace;
        inner.connections.insert(
            id,
            Peer {
                via,
                device: device.map(str::to_owned),
            },
        );
        Ok(replaced)
    }

    pub(crate) fn disconnected(&self, service: &Service, id: ConnectionId) {
        let mut inner = self.lock();
        if let Some(Peer {
            via,
            device: Some(device),
        }) = inner.connections.remove(&id)
            && let Some(seen) = last_seen(&mut inner, &via, &device)
        {
            *seen = Some(now());
            self.save_seen(service, &inner, &via);
        }
    }

    /// Binds, rebinds or stops the listener to match the stored settings.
    fn apply(&self, service: &Arc<Service>, inner: &mut Inner) {
        if !inner.stored.enabled {
            stop(&mut inner.listener);
            inner.pairing.clear();
            // Each closed connection leaves the map, with its device's last-seen time, when its
            // task ends (`disconnected`). The switch is the LAN listener's only.
            for (id, peer) in &inner.connections {
                if peer.via == Via::Lan {
                    service.hub.close(*id, Fault::ShuttingDown);
                }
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

    fn save_remote(
        &self,
        service: &Service,
        remote: &records::RemoteFile,
    ) -> Result<(), Error<ErrorCode>> {
        records::save_remote(service.platform.paths.as_ref(), &self.remote_file, remote).map_err(
            |_| {
                service.trace("lan.save_failed");
                internal()
            },
        )
    }

    /// Last-seen times are a convenience: a failed write is traced and changes nothing else. Only
    /// the file of the device's kind is written.
    fn save_seen(&self, service: &Service, inner: &Inner, via: &Via) {
        let paths = service.platform.paths.as_ref();
        let saved = match via {
            Via::Lan if !inner.unreadable => records::save(paths, &self.file, &inner.stored),
            Via::Remote(_) if !inner.remote_unreadable => {
                records::save_remote(paths, &self.remote_file, &inner.remote)
            }
            _ => return,
        };
        if saved.is_err() {
            service.trace("lan.save_failed");
        }
    }
}

/// The last-seen time of the device a connection came from, when it is still paired the same way.
fn last_seen<'a>(
    inner: &'a mut Inner,
    via: &Via,
    device: &str,
) -> Option<&'a mut Option<crate::store::Millis>> {
    match via {
        Via::Lan => inner
            .stored
            .device_mut(device)
            .map(|record| &mut record.last_seen_at),
        Via::Remote(endpoint_id) => inner
            .remote
            .device_mut(device)
            .filter(|record| record.endpoint_id == *endpoint_id)
            .map(|record| &mut record.last_seen_at),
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
