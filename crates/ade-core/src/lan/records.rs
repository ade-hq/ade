//! `lan.json` in the state directory (core IPC §4.7): the owner's switch and port and the paired
//! devices. A device keeps only the SHA-256 of its token, so a copied state directory or backup
//! does not let anyone in.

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

/// What the file holds; a missing file is the default (off, no devices). An unreadable file is
/// reported, and the caller starts from the default without overwriting it until the owner
/// changes a setting.
pub(crate) fn load(path: &Path) -> Result<LanFile, Unreadable> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(LanFile::default()),
        Err(_) => return Err(Unreadable),
    };
    let file: LanFile = serde_json::from_slice(&bytes).map_err(|_| Unreadable)?;
    if file.version != VERSION {
        return Err(Unreadable);
    }
    Ok(file)
}

/// `lan.json` exists and cannot be read, or is not version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unreadable;

/// Writes a temporary file beside `path`, flushes it, then renames it over `path`.
pub(crate) fn save(paths: &dyn Paths, path: &Path, file: &LanFile) -> Result<(), SaveFailed> {
    let directory = path.parent().ok_or(SaveFailed)?;
    paths
        .ensure_private_dir(directory)
        .map_err(|_| SaveFailed)?;
    let temporary = path.with_extension("json.tmp");
    let mut body = serde_json::to_vec_pretty(file).map_err(|_| SaveFailed)?;
    body.push(b'\n');
    let mut handle = std::fs::File::create(&temporary).map_err(|_| SaveFailed)?;
    handle.write_all(&body).map_err(|_| SaveFailed)?;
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
