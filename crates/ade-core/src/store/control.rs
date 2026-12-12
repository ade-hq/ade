use rusqlite::{OptionalExtension, params};

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_text, read_many, to_optional_json},
};
use crate::{
    supervisor::timestamp,
    wire::{
        accounts::AccountKind,
        control::{ControlConsent, ControlKeep, ControlOverage, ControlSet},
    },
};

pub(crate) struct SessionIdentity {
    pub(crate) name: String,
    pub(crate) project_id: String,
    pub(crate) seat: ControlSet,
    pub(crate) expires_at: Millis,
}

impl Store {
    pub(crate) fn control_session_by_proof(
        &self,
        digest: &[u8; 32],
    ) -> Result<Option<SessionIdentity>, StoreError> {
        Ok(self
            .connection
            .query_row(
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
            .optional()?)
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
        role: &str,
        set: ControlSet,
        keep: Option<&ControlKeep>,
        at: Millis,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE roles SET seat = ?2, keep = ?3, updated_at = ?4 WHERE id = ?1",
            params![role, enum_text(set)?, to_optional_json(keep)?, at],
        )?;
        Ok(())
    }

    pub(crate) fn control_consents(
        &self,
        project: &str,
    ) -> Result<Vec<ControlConsent>, StoreError> {
        read_many(
            &self.connection,
            "SELECT c.account_id, c.overage, c.consented_at,
                    (a.kind = ?2 AND a.overage = c.overage AND a.removed_at IS NULL) AS in_force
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
        )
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
