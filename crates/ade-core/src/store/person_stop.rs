use rusqlite::{Connection, params};

use super::{
    Millis, Store, StoreError,
    entities::{read_many, read_one},
    tasks::dispatch_queue,
};
use crate::wire::{
    agents::PersonStoppedWork,
    common::{Principal, PrincipalKind},
};

#[derive(Debug)]
pub struct PersonStop {
    pub(crate) operation_id: String,
    pub(crate) at: Millis,
    actor: &'static str,
    device_id: Option<String>,
}

impl PersonStop {
    pub(crate) fn new(principal: &Principal, operation_id: String, at: Millis) -> Option<Self> {
        let actor = match principal.kind {
            PrincipalKind::Owner => "owner",
            PrincipalKind::Phone => "phone",
            _ => return None,
        };
        Some(Self {
            operation_id,
            at,
            actor,
            device_id: principal.device_id.clone(),
        })
    }
}

impl Store {
    pub(crate) fn held_work(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<PersonStoppedWork>, StoreError> {
        read_many(
            &self.connection,
            "SELECT r.project_id, s.role_id, t.key FROM role_person_stops s JOIN roles r ON r.id = s.role_id
             JOIN task_dispatch_queue q ON q.op_id = (SELECT op_id FROM task_dispatch_queue
               WHERE target_role_id = s.role_id AND state = 'queued' ORDER BY created_at, op_id LIMIT 1)
             JOIN tasks t ON t.id = q.task_id WHERE (?1 IS NULL OR r.project_id = ?1)
             ORDER BY r.created_at, r.id",
            [project],
            |row| Ok(PersonStoppedWork { project_id: row.get(0)?, role_id: row.get(1)?, task: row.get(2)? }),
        )
    }

    /// Time when a mail-only row may appear after the person's own Stop.
    pub(crate) fn mail_work_after(&self, role: &str) -> Result<Option<Millis>, StoreError> {
        let Some((_, stopped)) = self.person_stop(role)? else {
            return Ok(None);
        };
        if crate::agents::waits::unread_letters(self, role)?.is_empty() {
            return Ok(None);
        }
        Ok(Some(stopped.saturating_add(60_000)))
    }

    pub(crate) fn person_stop(&self, role: &str) -> Result<Option<(String, Millis)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT operation_id, stopped_at FROM role_person_stops WHERE role_id = ?1",
            [role],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }
}

pub(super) fn set(
    connection: &Connection,
    role: &str,
    stop: &PersonStop,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor, device_id)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(role_id) DO UPDATE SET operation_id = excluded.operation_id,
           stopped_at = excluded.stopped_at, actor = excluded.actor, device_id = excluded.device_id",
        params![role, stop.operation_id, stop.at, stop.actor, stop.device_id],
    )?;
    dispatch_queue::hold_for_role(connection, role, stop.at)
}

pub(super) fn clear(
    connection: &Connection,
    role: &str,
    operation: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM role_person_stops WHERE role_id = ?1 AND operation_id = ?2",
        params![role, operation],
    )?;
    Ok(())
}

pub(super) fn verified_handover(
    connection: &Connection,
    terminal: &str,
    generation: i64,
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM role_person_stops
         WHERE (role_id, operation_id) IN (
           SELECT h.role_id, json_extract(h.request, '$.person_stop_release')
           FROM terminals t JOIN role_handovers h ON h.role_id = t.role_id AND h.terminal_id = t.id
           WHERE t.id = ?1 AND t.generation = ?2 AND t.state = 'running'
             AND h.to_generation = ?2 AND h.phase = 'done'
         )",
        params![terminal, generation],
    )?;
    Ok(())
}

pub(super) fn generation_ended(
    connection: &Connection,
    terminal: &str,
    at: Millis,
) -> Result<(), StoreError> {
    let role: Option<String> = read_one(
        connection,
        "SELECT s.role_id FROM role_person_stops s JOIN terminals t ON t.role_id = s.role_id
         WHERE t.id = ?1",
        [terminal],
        |row| Ok(row.get(0)?),
    )?;
    if let Some(role) = role {
        dispatch_queue::hold_for_role(connection, &role, at)?;
    }
    Ok(())
}
