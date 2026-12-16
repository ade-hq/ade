use rusqlite::{Connection, params};

use super::entities::{read_one, to_json};
use super::{Store, StoreError};
use crate::project_run::{Binding, Run};

impl Store {
    pub(crate) fn run_binding(&self, project: &str) -> Result<Option<Binding>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM project_run_bindings WHERE project_id = ?1",
            [project],
            |row| Ok(serde_json::from_str(&row.get::<_, String>(0)?)?),
        )
    }

    pub(crate) fn latest_run(&self, project: &str) -> Result<Option<Run>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM project_runs WHERE project_id = ?1 ORDER BY rowid DESC LIMIT 1",
            [project],
            decode,
        )
    }

    pub(crate) fn terminal_run(&self, terminal: &str) -> Result<Option<Run>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM project_runs WHERE terminal_id = ?1",
            [terminal],
            decode,
        )
    }

    pub(crate) fn pending_run_mail(&self, project: &str) -> Result<Vec<Run>, StoreError> {
        let mut stmt = self.connection.prepare(
            "SELECT data FROM project_runs
             WHERE project_id = ?1 AND json_extract(data, '$.pending') IS NOT NULL
             ORDER BY rowid",
        )?;
        let mut rows = stmt.query([project])?;
        let mut runs = Vec::new();
        while let Some(row) = rows.next()? {
            runs.push(decode(row)?);
        }
        Ok(runs)
    }

    pub(crate) fn is_run_mail(&self, message: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM project_run_mail WHERE message_id = ?1)",
            [message],
            |row| row.get(0),
        )?)
    }
}

fn decode(row: &rusqlite::Row<'_>) -> Result<Run, StoreError> {
    Ok(serde_json::from_str(&row.get::<_, String>(0)?)?)
}

pub(super) fn binding(
    conn: &Connection,
    project: &str,
    value: Option<&Binding>,
) -> Result<(), StoreError> {
    if let Some(value) = value {
        conn.execute(
            "INSERT INTO project_run_bindings(project_id, data) VALUES (?1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET data = excluded.data",
            params![project, to_json(value)?],
        )?;
    } else {
        conn.execute(
            "DELETE FROM project_run_bindings WHERE project_id = ?1",
            [project],
        )?;
    }
    Ok(())
}

pub(super) fn run(conn: &Connection, run: &Run) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO project_runs(id, project_id, terminal_id, data) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET data = excluded.data",
        params![run.id, run.project_id, run.terminal_id, to_json(run)?],
    )?;
    if let Some(message) = &run.mail_id {
        conn.execute(
            "INSERT INTO project_run_mail(run_id, message_id) VALUES (?1, ?2)
             ON CONFLICT(run_id) DO UPDATE SET message_id = excluded.message_id",
            params![run.id, message],
        )?;
    }
    Ok(())
}
