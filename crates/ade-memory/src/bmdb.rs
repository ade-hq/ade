//! One read of his Basic Memory database: the folder of a project row that has no entry in his
//! `config.json` (a `project add` that stopped between the two writes). Basic Memory adopts such a
//! row with its existing path, so the consent dialog has to show that path (homes.md 4.2).
//!
//! The file is opened read-only and immutable: no lock, no `-wal` or `-shm` file is created, and
//! nothing is written. Anything unreadable counts as no row.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

pub fn existing_row_path(config_dir: &Path, name: &str) -> Option<PathBuf> {
    let file = config_dir.join("memory.db");
    if !file.is_file() {
        return None;
    }
    let text = file.to_str()?;
    let mut uri = String::from("file:");
    for byte in text.bytes() {
        match byte {
            b'%' | b'?' | b'#' | b' ' => uri.push_str(&format!("%{byte:02X}")),
            _ => uri.push(byte as char),
        }
    }
    uri.push_str("?immutable=1");
    let connection = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()?;
    connection
        .query_row("SELECT path FROM project WHERE name = ?1", [name], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .ok()
        .flatten()
        .map(PathBuf::from)
}
