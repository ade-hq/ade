//! The rows `search.query` reads (docs/contracts/search.md); `crate::search` ranks them.

use rusqlite::{Row, params};

use super::Store;
use crate::wire::search::SearchKind;

/// What a body is matched on: its first 4 KiB. SQLite cuts in characters, the
/// visitor in bytes.
const BODY_BYTES: usize = 4096;

pub(crate) struct SearchRow {
    pub(crate) project_id: String,
    pub(crate) id: String,
    /// The project's folder key, the role's key, the task's key.
    pub(crate) key: Option<String>,
    pub(crate) title: String,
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
    /// Visits every row of `kind` in live projects, or in `project_id` alone.
    /// Mail comes only from team projects, as `mail.list` refuses the others.
    pub(crate) fn search_rows(
        &self,
        kind: SearchKind,
        project_id: Option<&str>,
        visit: &mut dyn FnMut(SearchRow),
    ) -> rusqlite::Result<()> {
        let (sql, read): (&str, fn(&Row) -> rusqlite::Result<SearchRow>) = match kind {
            SearchKind::Project => (
                "SELECT id, key, name, path, state, updated_at FROM projects
                 WHERE removed_at IS NULL AND (?1 IS NULL OR id = ?1)",
                project_row,
            ),
            SearchKind::Role => (
                "SELECT r.id, r.project_id, r.key, r.title, r.state, r.updated_at FROM roles r
                 JOIN projects p ON p.id = r.project_id AND p.removed_at IS NULL
                 WHERE r.removed_at IS NULL AND (?1 IS NULL OR r.project_id = ?1)",
                role_row,
            ),
            SearchKind::Task => (
                "SELECT t.id, t.project_id, t.key, t.title, substr(t.body, 1, 4096) AS body, t.state,
                        json_extract(t.board, '$.archived_at') IS NOT NULL AS archived, t.updated_at
                 FROM tasks t
                 JOIN projects p ON p.id = t.project_id AND p.removed_at IS NULL
                 WHERE ?1 IS NULL OR t.project_id = ?1",
                task_row,
            ),
            SearchKind::Mail => (
                "SELECT m.id, m.project_id, m.task_id, m.kind, substr(m.text, 1, 4096) AS text,
                        m.sent_at, r.title AS sender, coalesce(m.from_role_id, m.to_role_id) AS role_id,
                        t.key AS task_key
                 FROM messages m
                 JOIN projects p ON p.id = m.project_id AND p.removed_at IS NULL
                      AND p.agent_mode = 'team'
                 LEFT JOIN roles r ON r.id = m.from_role_id
                 LEFT JOIN tasks t ON t.id = m.task_id
                 WHERE ?1 IS NULL OR m.project_id = ?1",
                mail_row,
            ),
        };
        let mut statement = self.connection.prepare(sql)?;
        let mut rows = statement.query(params![project_id])?;
        while let Some(row) = rows.next()? {
            visit(read(row)?);
        }
        Ok(())
    }
}

fn project_row(row: &Row) -> rusqlite::Result<SearchRow> {
    let id: String = row.get("id")?;
    Ok(SearchRow {
        project_id: id.clone(),
        id,
        key: Some(row.get("key")?),
        title: row.get("name")?,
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
