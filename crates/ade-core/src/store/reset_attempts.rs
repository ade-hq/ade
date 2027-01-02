use rusqlite::{Row, params};
use uuid::Uuid;

use super::{
    Store, StoreError, database,
    entities::{enum_text, from_text, optional_text, read_one},
};
use crate::accounts::codex::reset::{Grant, Outcome};

pub(crate) struct Attempt {
    pub(crate) operation_id: Uuid,
    pub(crate) account_id: String,
    pub(crate) usage_account_id: String,
    pub(crate) grant: Grant,
    pub(crate) key: Uuid,
    pub(crate) outcome: Option<Outcome>,
}

const COLUMNS: &str =
    "operation_id, account_id, usage_account_id, credit_id, expires_at, idempotency_key, outcome";

impl Store {
    pub(crate) fn has_codex_reset_attempts() -> bool {
        database::SCHEMA_VERSION >= 46
    }

    pub(crate) fn codex_reset_attempt(&self, id: Uuid) -> Result<Option<Attempt>, StoreError> {
        read_one(
            &self.connection,
            &format!("SELECT {COLUMNS} FROM codex_reset_attempts WHERE operation_id = ?1"),
            [id.to_string()],
            attempt,
        )
    }

    pub(crate) fn pending_codex_reset(
        &self,
        usage_account_id: &str,
    ) -> Result<Option<Attempt>, StoreError> {
        read_one(
            &self.connection,
            &format!(
                "SELECT {COLUMNS} FROM codex_reset_attempts
                 WHERE usage_account_id = ?1 AND outcome IS NULL"
            ),
            [usage_account_id],
            attempt,
        )
    }

    pub(crate) fn admit_codex_reset(&self, attempt: &Attempt) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "INSERT INTO codex_reset_attempts (
                operation_id, account_id, usage_account_id, credit_id, expires_at, idempotency_key
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT DO NOTHING",
            params![
                attempt.operation_id.to_string(),
                attempt.account_id,
                attempt.usage_account_id,
                attempt.grant.id,
                attempt.grant.expires_at,
                attempt.key.to_string(),
            ],
        )? == 1)
    }

    pub(crate) fn settle_codex_reset(&self, id: Uuid, outcome: Outcome) -> Result<(), StoreError> {
        if outcome != Outcome::Unconfirmed {
            self.connection.execute(
                "UPDATE codex_reset_attempts SET outcome = ?2
                 WHERE operation_id = ?1 AND outcome IS NULL",
                params![id.to_string(), enum_text(outcome)?],
            )?;
        }
        Ok(())
    }
}

fn attempt(row: &Row<'_>) -> Result<Attempt, StoreError> {
    Ok(Attempt {
        operation_id: from_text(row, "operation_id")?,
        account_id: row.get("account_id")?,
        usage_account_id: row.get("usage_account_id")?,
        grant: Grant {
            id: row.get("credit_id")?,
            expires_at: row.get("expires_at")?,
        },
        key: from_text(row, "idempotency_key")?,
        outcome: optional_text(row, "outcome")?,
    })
}
