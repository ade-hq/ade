//! `remote.key` in the state directory (core IPC §4.8): the core's iroh secret key, which gives it
//! its endpoint id. It never leaves the state directory: not in a frame, a log or a trace.

use std::{
    io::{self, Read},
    path::Path,
};

use ade_platform::Paths;
use iroh::SecretKey;

use crate::lan::records::write_private;

pub(crate) const FILE: &str = "remote.key";

/// The key cannot be read or written; the endpoint does not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unavailable;

/// The stored key, or a new one written first when there is none. The file is owner-only: a new
/// one before its first byte, an existing one narrowed before it is read, its contents unchanged.
/// A file that exists and does not hold a key is left as it is: overwriting it would change the
/// endpoint id and cut off every paired phone.
pub(crate) fn load_or_create(paths: &dyn Paths, path: &Path) -> Result<SecretKey, Unavailable> {
    match std::fs::File::open(path) {
        Ok(mut file) => {
            paths.ensure_private_file(&file).map_err(|_| Unavailable)?;
            let mut text = String::new();
            file.read_to_string(&mut text).map_err(|_| Unavailable)?;
            parse(text.trim_end()).ok_or(Unavailable)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| Unavailable)?;
            let mut text = hex(&bytes);
            text.push('\n');
            write_private(paths, path, text.as_bytes()).map_err(|_| Unavailable)?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(_) => Err(Unavailable),
    }
}

fn parse(text: &str) -> Option<SecretKey> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(SecretKey::from_bytes(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
