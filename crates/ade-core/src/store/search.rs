//! The rows `search.query` reads (docs/contracts/search.md); `crate::search` ranks them.

use std::ops::ControlFlow;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Row, params};

use super::{Store, StoreError};
use crate::wire::search::SearchKind;

/// What a body is matched on: its first 4 KiB. SQLite cuts in characters, the
/// visitor in bytes.
const BODY_BYTES: usize = 4096;

/// How long the reader waits for SQLite's WAL index, which a checkpoint holds briefly. It holds
/// no lock of the core's while it waits.
const READER_BUSY: Duration = Duration::from_secs(1);

pub(crate) struct SearchRow {
    pub(crate) project_id: String,
    pub(crate) id: String,
    /// The project's folder key, the role's key, the task's key.
    pub(crate) key: Option<String>,
    pub(crate) title: String,
    pub(crate) saved_title: Option<String>,
    pub(crate) body: String,
    pub(crate) detail: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) task_id: Option<String>,
    pub(crate) task_key: Option<String>,
    pub(crate) role_id: Option<String>,
    /// A closed or archived task, which comes after the open ones.
    pub(crate) closed: bool,
    pub(crate) at: i64,
}

impl Store {
    /// A read-only connection of the search's own to the store's file. The store is in WAL mode,
    /// so a search reads its snapshot while the core goes on writing, and never takes the
    /// store's lock.
    pub(crate) fn search_reader(&self) -> Result<SearchReader, StoreError> {
        let path = ade_platform::sqlite_nofollow_path(&self.path)?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(READER_BUSY)?;
        Ok(SearchReader { connection })
    }
}

pub(crate) struct SearchReader {
    connection: Connection,
}

/// The columns of each kind, read by `id` or for a whole kind.
const PROJECT: &str = "SELECT p.id, p.key, p.name, p.path, p.state, p.updated_at FROM projects p";
const ROLE: &str = "SELECT r.id, r.project_id, r.key,
        COALESCE(r.legacy_title, r.title) AS title, r.title AS saved_title, r.state, r.updated_at
     FROM roles r
     JOIN projects p ON p.id = r.project_id AND p.removed_at IS NULL";
const TASK: &str = "SELECT t.id, t.project_id, t.key, t.title, substr(t.body, 1, 4096) AS body,
        t.state, json_extract(t.board, '$.archived_at') IS NOT NULL AS archived, t.updated_at
     FROM tasks t JOIN projects p ON p.id = t.project_id AND p.removed_at IS NULL";
const MAIL: &str = "SELECT m.id, m.project_id, m.task_id, m.kind, substr(m.text, 1, 4096) AS text,
        m.sent_at, COALESCE(r.legacy_title, r.title) AS sender,
        coalesce(m.from_role_id, m.to_role_id) AS role_id,
        t.key AS task_key
     FROM messages m
     JOIN projects p ON p.id = m.project_id AND p.removed_at IS NULL AND p.agent_mode = 'team'
     LEFT JOIN roles r ON r.id = m.from_role_id
     LEFT JOIN tasks t ON t.id = m.task_id";

impl SearchReader {
    /// Runs `read` on one snapshot of the store, so every kind answers for the same moment.
    pub(crate) fn snapshot<T>(
        &self,
        read: impl FnOnce(&Self) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let transaction = self.connection.unchecked_transaction()?;
        let result = read(self);
        drop(transaction);
        result
    }

    /// The project exists and was not removed.
    pub(crate) fn project_live(&self, id: &str) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1 AND removed_at IS NULL)",
            [id],
            |row| row.get(0),
        )
    }

    /// Every project or role in live projects, or in `project_id` alone. Both are few.
    pub(crate) fn all(
        &self,
        kind: SearchKind,
        project_id: Option<&str>,
        visit: &mut dyn FnMut(SearchRow),
    ) -> rusqlite::Result<()> {
        let (sql, read): (String, Reader) = match kind {
            SearchKind::Project => (
                format!("{PROJECT} WHERE p.removed_at IS NULL AND (?1 IS NULL OR p.id = ?1)"),
                project_row,
            ),
            SearchKind::Role => (
                format!("{ROLE} WHERE r.removed_at IS NULL AND (?1 IS NULL OR r.project_id = ?1)"),
                role_row,
            ),
            SearchKind::Task | SearchKind::Mail => return Ok(()),
        };
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params![project_id])?;
        while let Some(row) = rows.next()? {
            visit(read(row)?);
        }
        Ok(())
    }

    /// The tasks whose key is one of `keys`, in live projects or in `project_id` alone.
    pub(crate) fn tasks_by_key(
        &self,
        keys: &[String],
        project_id: Option<&str>,
    ) -> rusqlite::Result<Vec<SearchRow>> {
        let mut statement = self.connection.prepare(&format!(
            "{TASK} WHERE t.key IN (SELECT value FROM json_each(?2))
                 AND (?1 IS NULL OR t.project_id = ?1)"
        ))?;
        let keys = serde_json::to_string(keys).unwrap_or_else(|_| "[]".into());
        let rows = statement.query_map(params![project_id, keys], task_row)?;
        rows.collect()
    }

    /// The newest `cap` tasks or messages, newest first, until `visit` breaks. True when rows
    /// were left unread: `visit` stopped, or more than `cap` were there. Mail comes only from
    /// team projects, as `mail.list` refuses the others.
    pub(crate) fn newest(
        &self,
        kind: SearchKind,
        project_id: Option<&str>,
        cap: usize,
        visit: &mut dyn FnMut(SearchRow) -> ControlFlow<()>,
    ) -> rusqlite::Result<bool> {
        // The order and the cap read only ids and times; the rows are read one by one after.
        let (order, one, read): (&str, String, Reader) = match kind {
            SearchKind::Task => (
                "SELECT t.id FROM tasks t
                 JOIN projects p ON p.id = t.project_id AND p.removed_at IS NULL
                 WHERE ?1 IS NULL OR t.project_id = ?1
                 ORDER BY t.updated_at DESC, t.id DESC LIMIT ?2",
                format!("{TASK} WHERE t.id = ?1"),
                task_row,
            ),
            SearchKind::Mail => (
                "SELECT m.id FROM messages m
                 JOIN projects p ON p.id = m.project_id AND p.removed_at IS NULL
                      AND p.agent_mode = 'team'
                 WHERE ?1 IS NULL OR m.project_id = ?1
                 ORDER BY m.sent_at DESC, m.id DESC LIMIT ?2",
                format!("{MAIL} WHERE m.id = ?1"),
                mail_row,
            ),
            SearchKind::Project | SearchKind::Role => return Ok(false),
        };
        let bound = i64::try_from(cap.saturating_add(1)).unwrap_or(i64::MAX);
        let ids = {
            let mut statement = self.connection.prepare(order)?;
            let ids = statement.query_map(params![project_id, bound], |row| row.get(0))?;
            ids.collect::<rusqlite::Result<Vec<String>>>()?
        };
        let mut statement = self.connection.prepare(&one)?;
        for id in ids.iter().take(cap) {
            let row = statement.query_row([id], read)?;
            if visit(row).is_break() {
                return Ok(true);
            }
        }
        Ok(ids.len() > cap)
    }
}

type Reader = fn(&Row) -> rusqlite::Result<SearchRow>;

fn project_row(row: &Row) -> rusqlite::Result<SearchRow> {
    let id: String = row.get("id")?;
    Ok(SearchRow {
        project_id: id.clone(),
        id,
        key: Some(row.get("key")?),
        title: row.get("name")?,
        saved_title: None,
        body: String::new(),
        detail: Some(row.get("path")?),
        state: Some(row.get("state")?),
        task_id: None,
        task_key: None,
        role_id: None,
        closed: false,
        at: row.get("updated_at")?,
    })
}

fn role_row(row: &Row) -> rusqlite::Result<SearchRow> {
    let key: String = row.get("key")?;
    Ok(SearchRow {
        project_id: row.get("project_id")?,
        id: row.get("id")?,
        detail: Some(key.clone()),
        key: Some(key),
        title: row.get("title")?,
        saved_title: row.get("saved_title")?,
        body: String::new(),
        state: Some(row.get("state")?),
        task_id: None,
        task_key: None,
        role_id: None,
        closed: false,
        at: row.get("updated_at")?,
    })
}

fn task_row(row: &Row) -> rusqlite::Result<SearchRow> {
    let key: String = row.get("key")?;
    let state: String = row.get("state")?;
    let archived: bool = row.get("archived")?;
    Ok(SearchRow {
        project_id: row.get("project_id")?,
        id: row.get("id")?,
        detail: Some(key.clone()),
        key: Some(key),
        title: row.get("title")?,
        saved_title: None,
        body: head(row.get("body")?),
        closed: archived || state != "open",
        state: Some(if archived { "archived".into() } else { state }),
        task_id: None,
        task_key: None,
        role_id: None,
        at: row.get("updated_at")?,
    })
}

fn mail_row(row: &Row) -> rusqlite::Result<SearchRow> {
    let text = head(row.get("text")?);
    Ok(SearchRow {
        project_id: row.get("project_id")?,
        id: row.get("id")?,
        key: None,
        title: first_line(&text),
        saved_title: None,
        body: text,
        detail: row.get("sender")?,
        state: Some(row.get("kind")?),
        task_id: row.get("task_id")?,
        task_key: row.get("task_key")?,
        role_id: row.get("role_id")?,
        closed: false,
        at: row.get("sent_at")?,
    })
}

fn head(mut text: String) -> String {
    if text.len() > BODY_BYTES {
        let mut end = BODY_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// A message's first line that has text, at most 160 characters.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    line.chars().take(160).collect()
}
