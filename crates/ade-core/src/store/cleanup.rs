//! What the judgement of a task folder reads from the registry (core-ipc.md 4.4.9).

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use super::entities::{read_many, read_one};
use super::operations::{RECEIPT_LIFETIME, operation};
use super::{Millis, OperationRecord, Store, StoreError};

/// A merge that happened, as its receipt names one task of the folder (tasks.md 5.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderMerge {
    pub task_id: String,
    /// The task's own head, not the target's.
    pub head: String,
    pub commit: Option<String>,
    pub squash: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FolderTasks {
    /// Every task that names the folder, oldest first.
    pub named: Vec<String>,
    /// The open ones among them, and those a role of the folder still works on.
    pub open: Vec<String>,
    pub last_closed: Option<String>,
    /// Newest first.
    pub merges: Vec<FolderMerge>,
}

impl Store {
    pub(crate) fn worktree_pin(&self, id: &str) -> Result<Option<Millis>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT pinned_at FROM worktrees WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<Millis>>(0),
            )
            .optional()?
            .flatten())
    }

    pub(crate) fn worktree_pins(
        &self,
        project: &str,
    ) -> Result<BTreeMap<String, Millis>, StoreError> {
        Ok(read_many(
            &self.connection,
            "SELECT id, pinned_at FROM worktrees WHERE project_id = ?1 AND pinned_at IS NOT NULL",
            [project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .into_iter()
        .collect())
    }

    /// The stored result of the project's last pass.
    pub(crate) fn cleanup_pass<T: serde::de::DeserializeOwned>(
        &self,
        project: &str,
    ) -> Result<Option<T>, StoreError> {
        self.connection
            .query_row(
                "SELECT cleanup_pass FROM projects WHERE id = ?1",
                [project],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Into::into)
    }

    /// The finished removals of a project's folders, newest first, after the one that `before`
    /// names. What the last check refused deleted nothing and is no removal.
    pub(crate) fn removals(
        &self,
        project: &str,
        before: Option<&str>,
        limit: u32,
        now: Millis,
    ) -> Result<Vec<OperationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM operations
             WHERE op = 'worktree.remove' AND finished_at > ?1
               AND json_extract(scope, '$.project_id') = ?2
               AND (state = 'succeeded' OR json_extract(error, '$.code')
                    NOT IN ('worktree_dirty', 'worktree_has_ignored', 'worktree_kept'))
               AND (?3 IS NULL OR (finished_at, op_id) <
                    (SELECT finished_at, op_id FROM operations WHERE op_id = ?3))
             ORDER BY finished_at DESC, op_id DESC LIMIT ?4",
            params![now.saturating_sub(RECEIPT_LIFETIME), project, before, limit],
            operation,
        )
    }

    pub(crate) fn folder_tasks(&self, worktree: &str) -> Result<FolderTasks, StoreError> {
        let ids = |sql: &str| {
            read_many(&self.connection, sql, [worktree], |row| {
                Ok(row.get::<_, String>(0)?)
            })
        };
        Ok(FolderTasks {
            named: ids("SELECT id FROM tasks WHERE worktree_id = ?1 ORDER BY id")?,
            open: ids(
                "SELECT id FROM tasks WHERE worktree_id = ?1 AND state = 'open'
                 UNION SELECT a.task_id FROM task_assignments a JOIN roles r ON r.id = a.role_id
                       WHERE r.worktree_id = ?1 AND a.ended_at IS NULL
                 ORDER BY 1",
            )?,
            last_closed: read_one(
                &self.connection,
                "SELECT id FROM tasks WHERE worktree_id = ?1 AND state = 'closed'
                 ORDER BY closed_at DESC, id DESC LIMIT 1",
                [worktree],
                |row| Ok(row.get(0)?),
            )?,
            // A reopened task starts over, so a merge of its earlier round says nothing any more.
            merges: read_many(
                &self.connection,
                "SELECT m.task_id, json_extract(m.data, '$.subject.head') AS head,
                        json_extract(r.data, '$.commit') AS merged,
                        json_extract(r.data, '$.method') IS 'squash' AS squash
                 FROM merge_members m
                 JOIN merge_receipts r ON r.id = m.receipt_id
                 JOIN tasks t ON t.id = m.task_id
                 WHERE t.worktree_id = ?1 AND r.state = 'merged' AND r.at >= t.opened_at
                   AND json_extract(m.data, '$.subject.kind') = 'commit'
                 ORDER BY r.at DESC, r.id DESC",
                [worktree],
                |row| {
                    Ok(FolderMerge {
                        task_id: row.get(0)?,
                        head: row.get(1)?,
                        commit: row.get(2)?,
                        squash: row.get(3)?,
                    })
                },
            )?,
        })
    }

    /// Whether a role of the folder comes back by itself: an open recovery episode, a running
    /// move or an unfinished handover, or a place in the restore list a closing window committed.
    pub(crate) fn folder_will_resume(
        &self,
        project: &str,
        worktree: &str,
    ) -> Result<bool, StoreError> {
        let roles: Vec<_> = self
            .roles(Some(project), false)?
            .into_iter()
            .filter(|role| role.worktree_id.as_deref() == Some(worktree))
            .collect();
        for role in &roles {
            if self.open_episode(&role.id)?.is_some()
                || self.running_move(&role.id)?.is_some()
                || self.unfinished_handover(&role.id)?.is_some()
            {
                return Ok(true);
            }
        }
        Ok(self.restore_list()?.is_some_and(|list| {
            list.committed
                && list.roles.iter().any(|entry| {
                    entry.worktree_id.as_deref() == Some(worktree)
                        || roles.iter().any(|role| role.id == entry.role_id)
                })
        }))
    }
}

pub(super) fn set_pin(
    connection: &Connection,
    id: &str,
    pinned_at: Option<Millis>,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE worktrees SET pinned_at = ?2 WHERE id = ?1",
        params![id, pinned_at],
    )?;
    Ok(())
}
