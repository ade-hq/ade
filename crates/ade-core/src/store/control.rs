use rusqlite::{Connection, params};

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_text, read_many, read_one, to_optional_json},
};
use crate::{
    supervisor::timestamp,
    wire::{
        accounts::{AccountKind, Payer},
        control::{
            ControlConsent, ControlOverage, ControlRole, ControlSession, ControlSet,
            SessionOpenArgs,
        },
    },
};

pub(crate) struct SessionIdentity {
    pub(crate) name: String,
    pub(crate) project_id: String,
    pub(crate) seat: ControlSet,
    pub(crate) expires_at: Millis,
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct ProjectCompactionSettings {
    pub rule_paths: Vec<String>,
    pub decisions_path: Option<String>,
    pub records_directory: Option<String>,
}

pub(super) fn put_compaction_settings(
    connection: &Connection,
    project: &str,
    settings: &ProjectCompactionSettings,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO project_compaction_settings VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(project_id) DO UPDATE SET rule_paths = excluded.rule_paths,
         decisions_path = excluded.decisions_path, records_directory = excluded.records_directory",
        params![
            project,
            serde_json::to_string(&settings.rule_paths)?,
            settings.decisions_path,
            settings.records_directory
        ],
    )?;
    connection.execute(
        "DELETE FROM project_memory_sources
         WHERE project_id = ?1 AND role_id IS NULL AND path IS NOT ?2
         AND path NOT IN (SELECT value FROM json_each(?3))",
        params![
            project,
            settings.decisions_path,
            serde_json::to_string(&settings.rule_paths)?
        ],
    )?;
    Ok(())
}

pub(super) fn retain_role_memory_sources(
    connection: &Connection,
    project: &str,
    role: &str,
    control: &ControlRole,
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM project_memory_sources
         WHERE project_id = ?1 AND role_id = ?2 AND path IS NOT ?3 AND path IS NOT ?4",
        params![
            project,
            role,
            control.restart_path,
            control.corrections_path
        ],
    )?;
    Ok(())
}

fn put_memory_sources<'a>(
    connection: &Connection,
    project: &str,
    role: Option<&str>,
    confirmed: impl IntoIterator<Item = &'a String>,
    created: bool,
) -> Result<(), StoreError> {
    for path in confirmed {
        connection.execute(
            "INSERT OR IGNORE INTO project_memory_sources (project_id, role_id, path, created)
             VALUES (?1, ?2, ?3, ?4)",
            params![project, role, path, created],
        )?;
    }
    Ok(())
}

pub(super) fn connect_created_memory(
    connection: &Connection,
    project: &super::ProjectRecord,
    roles: &std::collections::BTreeMap<String, String>,
    files: &[crate::wire::projects::PlanMemoryFile],
) -> Result<(), StoreError> {
    use crate::wire::projects::MemoryKind;

    let present: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects
         WHERE id = ?1 AND removed_at IS NULL AND canonical_path = ?2 AND file_id = ?3)",
        params![
            project.id,
            project.canonical_path.as_str(),
            project.file_id.as_str()
        ],
        |row| row.get(0),
    )?;
    if !present {
        return Err(StoreError::CreationProjectChanged {
            project_id: project.id.clone(),
        });
    }
    let invalid_plan = || StoreError::InvalidData("The approved memory plan is incomplete");
    let rules = files
        .iter()
        .find(|file| file.kind == MemoryKind::Rules)
        .ok_or_else(invalid_plan)?;
    let mut settings = compaction_settings(connection, &project.id)?;
    if !settings.rule_paths.contains(&rules.path) {
        settings.rule_paths.push(rules.path.clone());
        put_compaction_settings(connection, &project.id, &settings)?;
        put_memory_sources(connection, &project.id, None, [&rules.path], true)?;
    }
    for file in files
        .iter()
        .filter(|file| file.kind == MemoryKind::Corrections)
    {
        let key = file.role_key.as_ref().ok_or_else(invalid_plan)?;
        let Some(role_id) = roles.get(key) else {
            continue;
        };
        let restart = files
            .iter()
            .find(|item| item.kind == MemoryKind::Restart && item.role_key.as_ref() == Some(key))
            .ok_or_else(invalid_plan)?;
        let changed = connection.execute(
            "UPDATE roles SET idle_compaction = 1, corrections_path = ?3, restart_path = ?4
             WHERE id = ?1 AND project_id = ?2 AND removed_at IS NULL AND client = 'claude_code'
             AND corrections_path IS NULL AND restart_path IS NULL",
            params![role_id, project.id, file.path, restart.path],
        )?;
        if changed == 1 {
            put_memory_sources(
                connection,
                &project.id,
                Some(role_id),
                [&file.path, &restart.path],
                true,
            )?;
        }
    }
    Ok(())
}

fn compaction_settings(
    connection: &Connection,
    project: &str,
) -> Result<ProjectCompactionSettings, StoreError> {
    Ok(read_one(
        connection,
        "SELECT rule_paths, decisions_path, records_directory
         FROM project_compaction_settings WHERE project_id = ?1",
        [project],
        |row| {
            Ok(ProjectCompactionSettings {
                rule_paths: super::entities::from_json(row, "rule_paths")?,
                decisions_path: row.get("decisions_path")?,
                records_directory: row.get("records_directory")?,
            })
        },
    )?
    .unwrap_or_default())
}

impl Store {
    pub(crate) fn created_role_memory(
        &self,
        project: &str,
        role: &str,
    ) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT path FROM project_memory_sources WHERE project_id = ?1 AND role_id = ?2
             AND created = 1 ORDER BY path",
            [project, role],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn control_session_by_proof(
        &self,
        digest: &[u8; 32],
    ) -> Result<Option<SessionIdentity>, StoreError> {
        read_one(
            &self.connection,
            "SELECT name, project_id, seat, expires_at
             FROM control_sessions WHERE proof_sha256 = ?1",
            [digest.as_slice()],
            |row| {
                Ok(SessionIdentity {
                    name: row.get("name")?,
                    project_id: row.get("project_id")?,
                    seat: from_text(row, "seat")?,
                    expires_at: row.get("expires_at")?,
                })
            },
        )
    }

    pub(crate) fn control_session(&self, name: &str) -> Result<Option<ControlSession>, StoreError> {
        read_one(
            &self.connection,
            "SELECT name, project_id, seat, created_at, expires_at FROM control_sessions WHERE name = ?1",
            [name],
            session_view,
        )
    }

    pub(crate) fn control_sessions(&self, at: Millis) -> Result<Vec<ControlSession>, StoreError> {
        read_many(
            &self.connection,
            "SELECT name, project_id, seat, created_at, expires_at FROM control_sessions
             WHERE expires_at > ?1 ORDER BY name",
            [at],
            session_view,
        )
    }

    pub(crate) fn put_control_session(
        &self,
        args: &SessionOpenArgs,
        digest: &[u8; 32],
        at: Millis,
        expires: Millis,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(name) DO UPDATE SET
             project_id = excluded.project_id, seat = excluded.seat, proof_sha256 = excluded.proof_sha256,
             created_at = excluded.created_at, expires_at = excluded.expires_at",
            params![args.name, args.project_id, enum_text(args.set)?, digest.as_slice(), at, expires],
        )?;
        Ok(())
    }

    pub(crate) fn end_control_session(&self, name: &str) -> Result<(), StoreError> {
        self.connection
            .execute("DELETE FROM control_sessions WHERE name = ?1", [name])?;
        Ok(())
    }

    pub(crate) fn open_session_tasks(&self, project: &str, name: &str) -> Result<u64, StoreError> {
        let count: i64 = self.connection.query_row(
            "SELECT count(DISTINCT t.id) FROM tasks t JOIN task_assignments a ON t.id = a.task_id
             WHERE t.project_id = ?1 AND t.state = 'open' AND a.session = ?2 AND a.ended_at IS NULL",
            params![project, name],
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|_| StoreError::InvalidData("negative open task count"))
    }

    pub(crate) fn has_control_mailbox(
        &self,
        project: &str,
        name: &str,
        now: Millis,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM control_sessions WHERE name = ?1 AND project_id = ?2 AND expires_at > ?3)",
            params![name, project, now],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn set_role_control(
        &self,
        project: &str,
        role: &str,
        control: &ControlRole,
        at: Millis,
        confirmed: &[String],
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "UPDATE roles SET seat = ?2, keep = ?3, updated_at = ?4,
             idle_compaction = ?5, restart_path = ?6, corrections_path = ?7 WHERE id = ?1",
            params![
                role,
                enum_text(control.set)?,
                to_optional_json(control.keep.as_ref())?,
                at,
                control.idle_compaction,
                control.restart_path,
                control.corrections_path
            ],
        )?;
        retain_role_memory_sources(&transaction, project, role, control)?;
        put_memory_sources(&transaction, project, Some(role), confirmed, false)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn memory_sources(
        &self,
        project: &str,
        role: Option<&str>,
    ) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT path FROM project_memory_sources WHERE project_id = ?1 AND role_id IS ?2 ORDER BY path",
            params![project, role],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn compaction_settings(
        &self,
        project: &str,
    ) -> Result<ProjectCompactionSettings, StoreError> {
        compaction_settings(&self.connection, project)
    }

    pub(crate) fn set_compaction_settings(
        &self,
        project: &str,
        settings: &ProjectCompactionSettings,
    ) -> Result<(), StoreError> {
        self.confirm_project_memory(project, settings, &[])
    }

    pub(crate) fn confirm_project_memory(
        &self,
        project: &str,
        settings: &ProjectCompactionSettings,
        confirmed: &[String],
    ) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        put_compaction_settings(&transaction, project, settings)?;
        put_memory_sources(&transaction, project, None, confirmed, false)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn control_consents(
        &self,
        project: &str,
    ) -> Result<Vec<ControlConsent>, StoreError> {
        let mut consents = read_many(
            &self.connection,
            "SELECT c.account_id, c.overage, c.consented_at,
                    (a.kind = ?2 AND a.removed_at IS NULL) AS in_force
             FROM control_overage c JOIN accounts a ON a.id = c.account_id
             WHERE c.project_id = ?1 ORDER BY c.account_id",
            params![project, enum_text(AccountKind::Subscription)?],
            |row| {
                Ok(ControlConsent {
                    account_id: row.get("account_id")?,
                    overage: from_text(row, "overage")?,
                    consented_at: timestamp(row.get("consented_at")?),
                    in_force: row.get("in_force")?,
                })
            },
        )?;
        // The overage of a plan says nothing of an account that its client pays for by a key.
        for consent in consents.iter_mut().filter(|consent| consent.in_force) {
            consent.in_force = (self.account(&consent.account_id)?).is_some_and(|row| {
                row.account.payer() != Payer::Key
                    && ControlOverage::try_from(row.account.overage).ok() == Some(consent.overage)
            });
        }
        Ok(consents)
    }

    pub(crate) fn set_control_consent(
        &self,
        project: &str,
        account: &str,
        overage: Option<ControlOverage>,
        at: Millis,
    ) -> Result<(), StoreError> {
        if let Some(overage) = overage {
            self.connection.execute(
                "INSERT INTO control_overage (project_id, account_id, overage, consented_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(project_id, account_id)
                 DO UPDATE SET overage = excluded.overage, consented_at = excluded.consented_at
                 WHERE control_overage.overage <> excluded.overage",
                params![project, account, enum_text(overage)?, at],
            )?;
        } else {
            self.connection.execute(
                "DELETE FROM control_overage WHERE project_id = ?1 AND account_id = ?2",
                params![project, account],
            )?;
        }
        super::note_store_commit();
        Ok(())
    }
}

pub(super) fn prune_expired_sessions(
    connection: &rusqlite::Connection,
    at: Millis,
) -> Result<(), StoreError> {
    const EXPIRED_RETENTION_MS: Millis = 30 * 24 * 60 * 60 * 1_000;
    connection.execute(
        "DELETE FROM control_sessions WHERE expires_at < ?1",
        [at.saturating_sub(EXPIRED_RETENTION_MS)],
    )?;
    Ok(())
}

fn session_view(row: &rusqlite::Row<'_>) -> Result<ControlSession, StoreError> {
    Ok(ControlSession {
        name: row.get("name")?,
        project_id: row.get("project_id")?,
        set: from_text(row, "seat")?,
        created_at: timestamp(row.get("created_at")?),
        expires_at: timestamp(row.get("expires_at")?),
    })
}
