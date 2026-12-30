//! The same file over a connection that only reads. In WAL mode such a connection waits for no commit
//! of the store's own one, so what only shows stored rows does not wait for a slow disk.
use std::{path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags, Transaction};

use super::{Store, StoreError};

/// How long a reader waits for SQLite's WAL index, which a checkpoint holds briefly. It holds no
/// lock of the core's while it waits.
const READER_BUSY: Duration = Duration::from_secs(1);

pub(super) fn connect(path: &Path) -> Result<Connection, StoreError> {
    let path = ade_platform::sqlite_nofollow_path(path)?;
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(READER_BUSY)?;
    Ok(connection)
}

impl Store {
    /// The store for reads alone: every method that writes fails on it.
    pub(crate) fn reader(&self) -> Result<Self, StoreError> {
        Ok(Self {
            connection: connect(&self.path)?,
            // Watches nothing. A read holds up no write, and on the store's own clock it would
            // stand as the statement that had the lock.
            slow: Default::default(),
            installation_id: self.installation_id,
            path: self.path.clone(),
            unconfirmed_backups: Vec::new(),
            fence: None,
            pending_cursors: Default::default(),
            profile_paths: self.profile_paths.clone(),
            usage_sink: None,
            // An answer about extra charges is as old here as in the store itself.
            account_reading_fresh_ms: self.account_reading_fresh_ms,
            codex_payer_revisions: self.codex_payer_revisions.clone(),
            #[cfg(test)]
            lock_wait: READER_BUSY,
            _instance: self._instance.clone(),
        })
    }

    /// Everything that is read until this is dropped is of one moment. While it stands SQLite cannot
    /// empty the WAL file.
    pub(crate) fn view(&self) -> rusqlite::Result<Transaction<'_>> {
        let view = self.connection.unchecked_transaction()?;
        // A transaction gets its moment with its first read, not where it begins.
        view.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};
    use rusqlite::ErrorCode;

    use super::*;

    fn adds(store: &Store, key: &str) -> rusqlite::Result<usize> {
        store.connection.execute(
            "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
               common_dir_file_id, state, added_at, updated_at)
             VALUES (?1, ?1, ?1, ?1, ?1, ?1, ?1, ?1, 'ok', 1, 1)",
            [key],
        )
    }

    fn projects(store: &Store) -> i64 {
        let count = "SELECT count(*) FROM projects";
        (store.connection)
            .query_row(count, [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_reader_sees_what_is_committed_and_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        store.account_reading_fresh_ms = 7;
        let reader = store.reader().unwrap();
        assert_eq!(reader.account_reading_fresh_ms, 7);
        adds(&store, "one").unwrap();
        assert_eq!(projects(&reader), 1);

        let view = reader.view().unwrap();
        adds(&store, "two").unwrap();
        assert_eq!(projects(&reader), 1, "the view is of one moment");
        drop(view);
        assert_eq!(projects(&reader), 2);

        let refused = adds(&reader, "three").expect_err("the reader has written");
        assert_eq!(refused.sqlite_error_code(), Some(ErrorCode::ReadOnly));
        assert_eq!(projects(&store), 2);
    }
}
