//! Project sprint records and their planning journal.

use rusqlite::{Connection, params};

use super::{
    Store, StoreError,
    entities::{from_json, from_text, read_many, read_one, to_json},
};
use crate::wire::sprints::{Sprint, SprintEvent, SprintListArgs, SprintListResult, SprintTask};

pub(crate) struct SprintMember {
    pub task: SprintTask,
    pub archived: bool,
}

impl Store {
    pub fn sprint(&self, project: &str, id: &str) -> Result<Option<Sprint>, StoreError> {
        read_one(
            &self.connection,
            "SELECT record FROM sprints WHERE project_id = ?1 AND id = ?2",
            params![project, id],
            |row| from_json(row, "record"),
        )
    }

    pub fn sprint_list(&self, args: &SprintListArgs) -> Result<SprintListResult, StoreError> {
        let limit = args.limit.unwrap_or(100).clamp(1, 100);
        // List the planning fields without loading every completed sprint's task snapshot.
        let mut sprints = read_many(
            &self.connection,
            "SELECT json_remove(record, '$.outcome') AS record FROM sprints
             WHERE project_id = ?1 AND (?2 IS NULL OR id < ?2) ORDER BY id DESC LIMIT ?3",
            params![args.project_id, args.before, (limit + 1) as i64],
            |row| from_json::<Sprint>(row, "record"),
        )?;
        let next_before = if sprints.len() as u64 > limit {
            sprints.pop();
            sprints.last().map(|sprint| sprint.id.clone())
        } else {
            None
        };
        Ok(SprintListResult {
            sprints,
            next_before,
        })
    }

    pub fn sprint_events(&self, id: &str) -> Result<Vec<SprintEvent>, StoreError> {
        read_many(
            &self.connection,
            "SELECT event FROM sprint_events WHERE sprint_id = ?1 ORDER BY n",
            [id],
            |row| from_json(row, "event"),
        )
    }

    pub(crate) fn active_sprint(&self, project: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sprints WHERE project_id = ?1
                AND json_extract(record, '$.state') = 'active')",
            [project],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn sprint_scope(
        &self,
        project: &str,
        id: &str,
    ) -> Result<Vec<SprintMember>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, key, title, json_extract(board, '$.status') AS status,
                    json_extract(board, '$.archived_at') IS NOT NULL AS archived
             FROM tasks WHERE project_id = ?1 AND json_extract(board, '$.sprint_id') = ?2
             ORDER BY id",
            params![project, id],
            |row| {
                Ok(SprintMember {
                    task: SprintTask {
                        task_id: row.get("id")?,
                        key: row.get("key")?,
                        title: row.get("title")?,
                        status: from_text(row, "status")?,
                    },
                    archived: row.get("archived")?,
                })
            },
        )
    }
}

pub(super) fn put(
    connection: &Connection,
    sprint: &Sprint,
    event: &SprintEvent,
) -> Result<(), StoreError> {
    let changed = connection.execute(
        "INSERT INTO sprints (id, project_id, record) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET record = excluded.record
         WHERE sprints.project_id = excluded.project_id",
        params![sprint.id, sprint.project_id, to_json(sprint)?],
    )?;
    if changed != 1 {
        return Err(StoreError::InvalidData("sprint belongs to another project"));
    }
    connection.execute(
        "INSERT INTO sprint_events (sprint_id, event) VALUES (?1, ?2)",
        params![sprint.id, to_json(event)?],
    )?;
    Ok(())
}
