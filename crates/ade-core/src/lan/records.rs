//! `lan.json` in the state directory (core IPC §4.7): the owner's switch and port and the paired
//! devices. A device keeps only the SHA-256 of its token, so a copied state directory or backup
//! does not let anyone in. Devices paired through the relay (§4.8) are in `remote.json`, known by
//! their endpoint id: a public key, which lets nobody in either. `lan.json` stays exactly as a
//! core before §4.8 reads and writes it, so going back to such a core keeps every pairing.

use std::{
    io::{self, Write},
    path::Path,
};

use ade_platform::{Paths, PlatformError};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::DEFAULT_PORT;
use crate::store::Millis;

pub(crate) const FILE: &str = "lan.json";
pub(crate) const REMOTE_FILE: &str = "remote.json";
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LanFile {
    pub(crate) version: u32,
    pub(crate) enabled: bool,
    pub(crate) port: u16,
    pub(crate) devices: Vec<DeviceRecord>,
}

impl Default for LanFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            enabled: false,
            port: DEFAULT_PORT,
            devices: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceRecord {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) token_sha256: String,
    pub(crate) paired_at: Millis,
    pub(crate) last_seen_at: Option<Millis>,
}

/// `remote.json`: the devices paired through the relay (core IPC §4.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoteFile {
    pub(crate) version: u32,
    pub(crate) devices: Vec<RemoteRecord>,
}

impl Default for RemoteFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            devices: Vec::new(),
        }
    }
}

/// A device paired through the relay (core IPC §4.8): its endpoint id in place of a token hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoteRecord {
    pub(crate) id: String,
    pub(crate) name: String,
    /// Lowercase hex of the endpoint's public key.
    pub(crate) endpoint_id: String,
    pub(crate) paired_at: Millis,
    pub(crate) last_seen_at: Option<Millis>,
}

impl LanFile {
    /// The device whose token this is, found by the token's hash. The hashes are compared in
    /// constant time, so how long a refusal takes says nothing about a stored hash.
    pub(crate) fn device_for_token(&self, token: &str) -> Option<&DeviceRecord> {
        let supplied = hash_token(token);
        self.devices
            .iter()
            .find(|device| bool::from(device.token_sha256.as_bytes().ct_eq(supplied.as_bytes())))
    }

    pub(crate) fn device_mut(&mut self, id: &str) -> Option<&mut DeviceRecord> {
        self.devices.iter_mut().find(|device| device.id == id)
    }
}

impl RemoteFile {
    /// The remote device this endpoint id belongs to.
    pub(crate) fn for_endpoint(&self, endpoint_id: &str) -> Option<&RemoteRecord> {
        self.devices
            .iter()
            .find(|device| device.endpoint_id == endpoint_id)
    }

    pub(crate) fn device_mut(&mut self, id: &str) -> Option<&mut RemoteRecord> {
        self.devices.iter_mut().find(|device| device.id == id)
    }
}

/// Lowercase hex of the token's SHA-256.
pub(crate) fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A new device token: base64 of 32 bytes from the OS.
pub(crate) fn new_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(STANDARD.encode(bytes))
}

/// What `lan.json` holds; a missing file is the default (off, no devices). An unreadable file is
/// reported, and the caller starts from the default without overwriting it until the owner
/// changes a setting.
pub(crate) fn load(path: &Path) -> Result<LanFile, Unreadable> {
    let file: LanFile = read(path)?.unwrap_or_default();
    if file.version != VERSION {
        return Err(Unreadable);
    }
    Ok(file)
}

/// What `remote.json` holds; a missing file is no remote devices. An unreadable file is reported,
/// and the caller starts with none without overwriting it until the owner pairs a phone.
pub(crate) fn load_remote(path: &Path) -> Result<RemoteFile, Unreadable> {
    let file: RemoteFile = read(path)?.unwrap_or_default();
    if file.version != VERSION {
        return Err(Unreadable);
    }
    Ok(file)
}

pub(crate) fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, Unreadable> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Unreadable),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| Unreadable)
}

/// The file exists and cannot be read, or is not version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unreadable;

/// Writes `lan.json` whole: a temporary file beside it, flushed, then renamed over it.
pub(crate) fn save(paths: &dyn Paths, path: &Path, file: &LanFile) -> Result<(), SaveFailed> {
    save_json(paths, path, file)
}

/// Writes `remote.json` whole, as `save` writes `lan.json`.
pub(crate) fn save_remote(
    paths: &dyn Paths,
    path: &Path,
    file: &RemoteFile,
) -> Result<(), SaveFailed> {
    save_json(paths, path, file)
}

pub(crate) fn save_json(
    paths: &dyn Paths,
    path: &Path,
    file: &impl Serialize,
) -> Result<(), SaveFailed> {
    let mut body = serde_json::to_vec_pretty(file).map_err(|_| SaveFailed)?;
    body.push(b'\n');
    write_private(paths, path, &body)
}

/// Writes `body` to a temporary file beside `path` in a private directory, flushes it, then
/// renames it over `path` and flushes the directory. The temporary file is owner-only before its
/// first byte, so the file at `path` never had looser permissions (platform.md 4.6): a copy that
/// keeps permissions, made outside the private directory, stays the owner's.
pub(crate) fn write_private(paths: &dyn Paths, path: &Path, body: &[u8]) -> Result<(), SaveFailed> {
    let directory = path.parent().ok_or(SaveFailed)?;
    paths
        .ensure_private_dir(directory)
        .map_err(|_| SaveFailed)?;
    let mut name = path.file_name().ok_or(SaveFailed)?.to_owned();
    name.push(".tmp");
    let temporary = path.with_file_name(name);
    let mut handle = std::fs::File::create(&temporary).map_err(|_| SaveFailed)?;
    paths.ensure_private_file(&handle).map_err(|_| SaveFailed)?;
    handle.write_all(body).map_err(|_| SaveFailed)?;
    paths.sync_file(&handle).map_err(|_| SaveFailed)?;
    drop(handle);
    std::fs::rename(&temporary, path).map_err(|_| SaveFailed)?;
    match paths.sync_dir(directory) {
        Ok(()) | Err(PlatformError::Unsupported { .. }) => Ok(()),
        Err(_) => Err(SaveFailed),
    }
}

/// The file could not be written; the caller keeps its previous state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SaveFailed;
