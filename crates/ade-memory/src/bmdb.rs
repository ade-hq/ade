//! One read of his Basic Memory database: the folder of a project row that has no entry in his
//! `config.json` (a `project add` that stopped between the two writes). Basic Memory adopts such a
//! row with its existing path, so the consent dialog has to show that path (homes.md 4.2).
//!
//! The file is opened read-only and immutable: no lock, no `-wal` or `-shm` file is created, and
//! nothing is written. A file that cannot be read is [`Row::Unknown`], never [`Row::Missing`]: the
//! plan must not show the requested folder when a row it could not see may decide the folder.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

/// What his database says about one project name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// No database file yet, an empty one, or a readable one with no row of that name.
    Missing,
    Found(PathBuf),
    /// The file is there and could not be opened or queried.
    Unknown,
}

/// The URI SQLite opens for `path`: every byte of its UTF-8 form outside the unreserved set is
/// percent-encoded, so a name such as `Mémoire` reaches SQLite as the same bytes it has on disk.
pub fn uri_for(path: &str) -> String {
    // A Windows path: forward slashes and a leading slash before the drive letter.
    let mut normal = path.replace('\\', "/");
    if normal.as_bytes().get(1) == Some(&b':') {
        normal.insert(0, '/');
    }
    let mut uri = String::from("file:");
    for byte in normal.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1");
    uri
}

pub fn existing_row(config_dir: &Path, name: &str) -> Row {
    let file = config_dir.join("memory.db");
    match std::fs::metadata(&file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Row::Missing,
        Err(_) => return Row::Unknown,
        Ok(meta) if !meta.is_file() => return Row::Unknown,
        // A file with nothing in it is a database not made yet.
        Ok(meta) if meta.len() == 0 => return Row::Missing,
        Ok(_) => {}
    }
    let Some(text) = file.to_str() else {
        return Row::Unknown;
    };
    let Ok(connection) = Connection::open_with_flags(
        uri_for(text),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    ) else {
        return Row::Unknown;
    };
    match connection
        .query_row("SELECT path FROM project WHERE name = ?1", [name], |row| {
            row.get::<_, String>(0)
        })
        .optional()
    {
        Ok(Some(path)) => Row::Found(PathBuf::from(path)),
        Ok(None) => Row::Missing,
        Err(_) => Row::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_encoded_as_utf8_bytes() {
        assert_eq!(
            uri_for("/srv/data/Mémoire/memory.db"),
            "file:/srv/data/M%C3%A9moire/memory.db?immutable=1"
        );
        assert_eq!(
            uri_for("/a b/c#d?e%f.db"),
            "file:/a%20b/c%23d%3Fe%25f.db?immutable=1"
        );
        assert_eq!(
            uri_for("D:\\data\\memory.db"),
            "file:/D%3A/data/memory.db?immutable=1"
        );
    }
}
