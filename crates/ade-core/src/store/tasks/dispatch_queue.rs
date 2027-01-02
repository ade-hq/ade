use rusqlite::OptionalExtension;

use super::*;

impl Store {
    /// The pending stop of a hand-in that the core kept itself, at the moment it carries it out.
    /// No report proves its end, so it has no observation.
    pub(crate) fn put_return_stop(
        &self,
        terminal: &str,
        generation: u64,
        owner_input: u64,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation)
             VALUES (?1, ?2, ?3, 0)",
            rusqlite::params![terminal, integer(generation)?, integer(owner_input)?],
        )?;
        Ok(())
    }

    pub(crate) fn return_stop(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<(u64, u64)>, StoreError> {
        let marker: Option<(i64, i64)> = self
            .connection
            .query_row(
                "SELECT owner_input, observation FROM task_return_stops
             WHERE terminal_id = ?1 AND generation = ?2",
                rusqlite::params![terminal, integer(generation)?],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        marker
            .map(|(owner_input, observation)| Ok((unsigned(owner_input)?, unsigned(observation)?)))
            .transpose()
    }
}

use crate::wire::{common::Principal, tasks::*};
use rusqlite::{Connection, Row, params};

#[derive(Debug)]
pub(crate) struct QueuedDispatch {
    pub view: TaskQueuedDispatch,
    pub principal: Principal,
    pub target_generation: u64,
    pub args: TaskDispatchArgs,
    pub approval_revision: String,
    /// The writer position authorized for a dispatch stop. Old return-stop entries omit it.
    pub idle_input: Option<u64>,
}

fn view(row: &Row<'_>) -> Result<TaskQueuedDispatch, StoreError> {
    Ok(TaskQueuedDispatch {
        op_id: row.get("op_id")?,
        task_id: row.get("task_id")?,
        dispatcher: from_json(row, "dispatcher")?,
        target_role_id: row.get("target_role_id")?,
        purpose: from_text(row, "purpose")?,
        attempt: unsigned(row.get("attempt")?)?,
        created_at: timestamp(row.get("created_at")?),
        superseded_at: row
            .get::<_, Option<Millis>>("superseded_at")?
            .map(timestamp),
        state: from_text(row, "state")?,
        reason: row
            .get::<_, Option<String>>("reason")?
            .map(|_| from_text(row, "reason"))
            .transpose()?,
        assignment_id: row.get("assignment_id")?,
        error: optional_json(row, "error")?,
    })
}

fn queued(row: &Row<'_>) -> Result<QueuedDispatch, StoreError> {
    Ok(QueuedDispatch {
        view: view(row)?,
        principal: from_json(row, "principal")?,
        target_generation: unsigned(row.get("target_generation")?)?,
        args: from_json(row, "args")?,
        approval_revision: row.get("approval_revision")?,
        idle_input: row
            .get::<_, Option<i64>>("idle_input")?
            .map(unsigned)
            .transpose()?,
    })
}

impl Store {
    pub(crate) fn has_queued_dispatch(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM task_dispatch_queue
             WHERE target_role_id = ?1 AND state = 'queued')",
            [role],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn idle_dispatch_queued(
        &self,
        role: &str,
        generation: u64,
        except_task: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM task_dispatch_queue
             WHERE target_role_id = ?1 AND target_generation = ?2 AND state = 'queued'
                 AND idle_input IS NOT NULL AND task_id <> ?3)",
            params![role, integer(generation)?, except_task],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn task_dispatches(
        &self,
        task: &str,
    ) -> Result<Vec<TaskQueuedDispatch>, StoreError> {
        let mut query = self.connection.prepare(
            "SELECT * FROM task_dispatch_queue WHERE task_id = ?1 ORDER BY created_at, op_id",
        )?;
        let mut rows = query.query([task])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(view(row)?);
        }
        Ok(result)
    }

    pub(crate) fn queued_dispatch(&self, id: &str) -> Result<Option<QueuedDispatch>, StoreError> {
        let mut query = self
            .connection
            .prepare("SELECT * FROM task_dispatch_queue WHERE op_id = ?1 AND state = 'queued'")?;
        query.query([id])?.next()?.map(queued).transpose()
    }

    pub(crate) fn dispatch_at_first_turn(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<Option<QueuedDispatch>, StoreError> {
        let mut query = self.connection.prepare(
            "SELECT * FROM task_dispatch_queue
             WHERE target_role_id = ?1 AND target_generation = ?2 AND state = 'queued'
                 AND idle_input = 0 AND reason = 'author_running'",
        )?;
        query
            .query(params![role, integer(generation)?])?
            .next()?
            .map(queued)
            .transpose()
    }

    /// The first letter for this generation that waits for room where adehq cannot ask for it and
    /// no reset is known, so only a person ends the wait: its id and its time.
    pub(crate) fn letter_left_to_a_person(
        &self,
        role: &str,
        generation: u64,
    ) -> Result<Option<(String, Millis)>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT op_id, created_at FROM task_dispatch_queue
                 WHERE target_role_id = ?1 AND target_generation = ?2 AND state = 'queued'
                     AND reason IS NULL AND json_extract(error, '$.details.unaskable') = 1
                     AND json_extract(error, '$.details.resets_at') IS NULL
                 ORDER BY created_at, op_id LIMIT 1",
                params![role, integer(generation)?],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn queued_dispatch_ids(&self) -> Result<Vec<String>, StoreError> {
        let mut query = self.connection.prepare(
            "SELECT op_id FROM task_dispatch_queue WHERE state = 'queued' ORDER BY created_at, op_id",
        )?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn task_for_dispatch(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT task_id FROM task_dispatch_queue WHERE op_id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }
}

pub(super) fn insert(connection: &Connection, dispatch: &QueuedDispatch) -> Result<(), StoreError> {
    let view = &dispatch.view;
    connection.execute(
        "INSERT INTO task_dispatch_queue
         (op_id, task_id, dispatcher, principal, target_role_id, target_generation,
          purpose, attempt, args, created_at, state, reason, approval_revision, idle_input)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'queued', ?11, ?12, ?13)",
        params![
            view.op_id,
            view.task_id,
            to_json(&view.dispatcher)?,
            to_json(&dispatch.principal)?,
            view.target_role_id,
            integer(dispatch.target_generation)?,
            enum_text(view.purpose)?,
            integer(view.attempt)?,
            to_json(&dispatch.args)?,
            millis(&view.created_at)?,
            view.reason.map(enum_text).transpose()?,
            dispatch.approval_revision,
            dispatch.idle_input.map(integer).transpose()?
        ],
    )?;
    Ok(())
}

pub(super) fn update(connection: &Connection, view: &TaskQueuedDispatch) -> Result<(), StoreError> {
    if connection.execute(
        "UPDATE task_dispatch_queue SET state = ?2, reason = ?3, assignment_id = ?4,
         error = ?5, superseded_at = ?6 WHERE op_id = ?1 AND state = 'queued'",
        params![
            view.op_id,
            enum_text(view.state)?,
            view.reason.map(enum_text).transpose()?,
            view.assignment_id,
            view.error.as_ref().map(to_json).transpose()?,
            view.superseded_at.as_deref().map(millis).transpose()?
        ],
    )? != 1
    {
        return Err(StoreError::InvalidData("dispatch is no longer queued"));
    }
    Ok(())
}

pub(super) fn reassign(
    connection: &Connection,
    dispatch: &QueuedDispatch,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE task_dispatch_queue SET dispatcher = ?2, principal = ?3, approval_revision = ?4,
         target_generation = ?5, idle_input = ?6 WHERE op_id = ?1 AND state = 'queued'",
        params![
            dispatch.view.op_id,
            to_json(&dispatch.view.dispatcher)?,
            to_json(&dispatch.principal)?,
            dispatch.approval_revision,
            integer(dispatch.target_generation)?,
            dispatch.idle_input.map(integer).transpose()?
        ],
    )?;
    Ok(())
}

pub(in crate::store) fn hold_for_role(
    connection: &Connection,
    role: &str,
    at: Millis,
) -> Result<(), StoreError> {
    let matching = read_many(
        connection,
        "SELECT q.*, t.project_id, t.key FROM task_dispatch_queue q JOIN tasks t ON t.id = q.task_id
         WHERE q.state = 'queued' AND q.target_role_id = ?1 AND q.reason IS NOT 'stopped_by_person'",
        [role],
        |row| Ok((view(row)?, row.get::<_, String>("project_id")?, row.get::<_, String>("key")?)),
    )?;
    for (mut dispatch, project, key) in matching {
        dispatch.reason = Some(TaskDispatchQueueReason::StoppedByPerson);
        dispatch.error = None;
        update(connection, &dispatch)?;
        connection.execute(
            "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
            params![dispatch.task_id, at],
        )?;
        let sequence = append_event(
            connection,
            &dispatch.task_id,
            &project,
            &TaskJournalEntry {
                kind: TaskEventKind::DispatchQueued,
                by: TaskActor::Core,
                at,
                data: TaskEventData {
                    queued_dispatch: Some(dispatch.clone()),
                    ..Default::default()
                },
            },
        )?;
        if let Some(notice) = crate::tasks::dispatch_queue::person_stop_notice(&dispatch, &key, 0) {
            super::journal::put_notice(
                connection,
                &project,
                &dispatch.task_id,
                at,
                Some(sequence),
                &notice,
            )?;
        }
    }
    Ok(())
}

pub(super) fn withdraw_removed(
    connection: &Connection,
    project: Option<&str>,
    role: Option<&str>,
    at: Millis,
) -> Result<(), StoreError> {
    let matching = read_many(connection,
        "SELECT q.*, t.project_id, t.key FROM task_dispatch_queue q JOIN tasks t ON t.id = q.task_id
         WHERE q.state = 'queued' AND (t.project_id = ?1 OR q.target_role_id = ?2
            OR json_extract(q.dispatcher, '$.role_id') = ?2)",
        params![project, role], |row| Ok((view(row)?, row.get::<_, String>("project_id")?, row.get::<_, String>("key")?)),
    )?;
    for (mut dispatch, project, key) in matching {
        dispatch.state = TaskDispatchQueueState::Withdrawn;
        dispatch.reason = None;
        dispatch.error = None;
        update(connection, &dispatch)?;
        connection.execute(
            "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
            params![dispatch.task_id, at],
        )?;
        let event = TaskJournalEntry {
            kind: TaskEventKind::DispatchSettled,
            by: TaskActor::Core,
            at,
            data: TaskEventData {
                queued_dispatch: Some(dispatch.clone()),
                ..Default::default()
            },
        };
        let sequence = append_event(connection, &dispatch.task_id, &project, &event)?;
        if let Some(notice) = crate::tasks::dispatch_queue::settlement_notice(&dispatch, &key, 0) {
            super::journal::put_notice(
                connection,
                &project,
                &dispatch.task_id,
                at,
                Some(sequence),
                &notice,
            )?;
        }
    }
    Ok(())
}
