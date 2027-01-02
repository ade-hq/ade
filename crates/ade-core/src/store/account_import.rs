use rusqlite::{Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::wire::{
    accounts::{
        AccountBinding, ImportReceipt, ImportedLanguage, ImportedPermission, ImportedRules,
        ImportedRulesState,
    },
    agents::{AccountClient, AdapterRole},
    control::ControlRole,
    projects::CreateStanding,
};

use super::{
    AccountRecord, Change, Store, StoreError, accounts,
    control::{ProjectCompactionSettings, put_compaction_settings},
    entities,
    entities::{enum_text, from_text, read_one, to_json},
};

#[derive(PartialEq, Eq)]
pub(crate) struct PendingRole {
    pub client: AccountClient,
    pub account_id: String,
    pub session_id: String,
    pub language: Option<String>,
    pub read_paths: Vec<String>,
}

pub(crate) struct PinWrite {
    pub project_id: String,
    pub revision: i64,
    pub plan: super::account_plan::AccountPlan,
    pub save_switch: bool,
}

pub(crate) struct RoleWrite {
    pub row: AdapterRole,
    pub new: bool,
    pub binding: AccountBinding,
    /// The owner left the account to the project's plan instead of naming this one.
    pub by_plan: bool,
    pub pending: PendingRole,
}

/// Whether a role stands and the files it rereads, also of an otherwise unchanged role.
pub(crate) struct SeatWrite {
    pub role_id: String,
    pub project_id: String,
    pub control: ControlRole,
    pub standing: Option<CreateStanding>,
}

/// Everything a confirmation writes to the store.
pub(crate) struct Writes<'a> {
    pub accounts: &'a [(AccountRecord, bool)],
    pub pins: &'a [PinWrite],
    pub roles: &'a [RoleWrite],
    pub languages: &'a [ImportedLanguage],
    pub seats: &'a [SeatWrite],
    /// The files all roles of a project reread, by its ID.
    pub project_rereads: &'a [(String, ProjectCompactionSettings)],
    /// How many selection rules go to the policy file.
    pub rules: usize,
    pub at: i64,
}

impl Writes<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.accounts.is_empty()
            && self.pins.is_empty()
            && self.roles.is_empty()
            && self.seats.is_empty()
            && self.project_rereads.is_empty()
            && self.rules == 0
    }
}

impl Store {
    pub(crate) fn import_removed_home(
        &self,
        canonical: &str,
        file_id: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE (removed_at IS NOT NULL OR profile_retired = 1)
             AND (home_canonical = ?1 OR home_file_id = ?2))",
            [canonical, file_id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn import_receipt(&self, id: &str) -> Result<Option<ImportReceipt>, StoreError> {
        read_one(
            &self.connection,
            "SELECT result FROM account_import_receipts WHERE preview_id = ?1",
            [id],
            |row| entities::from_json(row, "result"),
        )
    }

    /// Settle what became of the rules, which are written after the commit.
    pub(crate) fn update_import_receipt(
        &self,
        id: &str,
        receipt: &ImportReceipt,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE account_import_receipts SET result = ?2 WHERE preview_id = ?1",
            params![id, to_json(receipt)?],
        )?;
        Ok(())
    }

    pub(crate) fn import_transaction(&self) -> Result<Transaction<'_>, StoreError> {
        Ok(Transaction::new_unchecked(
            &self.connection,
            TransactionBehavior::Immediate,
        )?)
    }

    pub(crate) fn import_pending_role(&self, id: &str) -> Result<Option<PendingRole>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM account_import_roles WHERE role_id = ?1",
            [id],
            |row| {
                Ok(PendingRole {
                    client: from_text(row, "client")?,
                    account_id: row.get("account_id")?,
                    session_id: row.get("session_id")?,
                    language: row.get("language")?,
                    read_paths: entities::from_json(row, "read_paths")?,
                })
            },
        )
    }

    pub(crate) fn import_session_holder(
        &self,
        session: &str,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT role_id FROM account_import_roles WHERE session_id = ?1",
            [session],
            |row| Ok(row.get(0)?),
        )
    }

    /// Snapshot persistent import inputs. Usage samples and import receipts are
    /// independent and can change while the owner is reviewing the plan.
    pub(crate) fn import_destination(&self) -> Result<[u8; 32], StoreError> {
        use rusqlite::types::ValueRef;
        let mut digest = Sha256::new();
        for sql in [
            "SELECT id, client, label, kind, overage, home_path, home_canonical, home_file_id,
                    is_default, limit_ceiling_percent, removed_at IS NOT NULL, profile_retired FROM accounts ORDER BY id",
            "SELECT id, name, path, canonical_path, file_id, state FROM projects
             WHERE removed_at IS NULL ORDER BY id",
            "SELECT * FROM project_account_settings ORDER BY project_id",
            "SELECT * FROM project_accounts ORDER BY project_id, position, account_id",
            "SELECT * FROM project_account_overflow ORDER BY project_id, position, account_id",
            "SELECT id, project_id, key, client, model, effort, seat, session, state,
                    idle_compaction, restart_path, corrections_path, standing FROM roles
             WHERE removed_at IS NULL ORDER BY id",
            "SELECT * FROM project_compaction_settings ORDER BY project_id",
            "SELECT * FROM role_accounts ORDER BY role_id, client",
            "SELECT * FROM account_import_roles ORDER BY role_id",
            "SELECT role_id FROM terminals WHERE role_id IS NOT NULL ORDER BY role_id",
        ] {
            digest.update(sql.as_bytes());
            let mut statement = self.connection.prepare(sql)?;
            let count = statement.column_count();
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                digest.update([255]);
                for index in 0..count {
                    match row.get_ref(index)? {
                        ValueRef::Null => digest.update([0]),
                        ValueRef::Integer(value) => {
                            digest.update([1]);
                            digest.update(value.to_le_bytes());
                        }
                        ValueRef::Real(value) => {
                            digest.update([2]);
                            digest.update(value.to_le_bytes());
                        }
                        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                            digest.update([3]);
                            digest.update(bytes.len().to_le_bytes());
                            digest.update(bytes);
                        }
                    }
                }
            }
        }
        Ok(digest.finalize().into())
    }
}

pub(crate) fn apply(
    connection: &Transaction<'_>,
    id: &str,
    writes: &Writes<'_>,
) -> Result<ImportReceipt, StoreError> {
    let Writes {
        pins,
        roles,
        languages,
        seats,
        project_rereads,
        rules,
        at,
        ..
    } = *writes;
    let mut result = ImportReceipt {
        accounts: writes.accounts.len(),
        pins: pins.len()
            + project_rereads
                .iter()
                .filter(|(id, _)| pins.iter().all(|pin| pin.project_id != *id))
                .count(),
        roles: roles.len()
            + seats
                .iter()
                .filter(|write| roles.iter().all(|role| role.row.id != write.role_id))
                .count(),
        languages: languages.to_vec(),
        permissions: Vec::with_capacity(roles.len()),
        rules: (rules > 0).then_some(ImportedRules {
            count: rules,
            state: ImportedRulesState::NotSaved,
        }),
    };
    for (row, _) in writes.accounts {
        accounts::put(connection, row)?;
    }
    for pin in pins {
        super::account_plan::replace_in_transaction(
            connection,
            &pin.project_id,
            pin.revision,
            pin.plan.clone(),
        )?;
        if pin.save_switch {
            super::limit_policy::save_imported_action(connection, &pin.project_id)?;
        }
    }
    for role in roles {
        let row = &role.row;
        if role.new {
            super::creations::put_waiting_role(connection, row, None, None, at)?;
        } else {
            connection.execute(
                "UPDATE roles SET model = ?2, effort = ?3, updated_at = ?4 WHERE id = ?1",
                params![row.id, row.model, row.effort, at],
            )?;
        }
        // An account the owner names is their choice, as at a start (accounts.md 3.4).
        let (name, binding) = (row.id.as_str(), &role.binding);
        let choice = if role.by_plan {
            vec![
                Change::ClearRoleAccounts(name),
                Change::PutRoleAccount {
                    role: name,
                    binding,
                },
            ]
        } else {
            vec![Change::ChooseRoleAccount {
                role: name,
                binding,
            }]
        };
        entities::apply_changes(connection, &choice)?;
        let pending = &role.pending;
        connection.execute(
            "INSERT INTO account_import_roles (role_id, client, account_id, session_id, language, read_paths)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(role_id) DO UPDATE SET account_id = excluded.account_id,
             language = excluded.language, read_paths = excluded.read_paths",
            params![row.id, enum_text(pending.client)?, pending.account_id,
                pending.session_id, pending.language, to_json(&pending.read_paths)?],
        )?;
    }
    for SeatWrite {
        role_id,
        project_id,
        control,
        standing,
    } in seats
    {
        connection.execute(
            "UPDATE roles SET idle_compaction = ?2, restart_path = ?3, corrections_path = ?4,
             standing = ?5, updated_at = ?6 WHERE id = ?1",
            params![
                role_id,
                control.idle_compaction,
                control.restart_path,
                control.corrections_path,
                standing.as_ref().map(to_json).transpose()?,
                at
            ],
        )?;
        super::control::retain_role_memory_sources(connection, project_id, role_id, control)?;
    }
    for (project, settings) in project_rereads {
        put_compaction_settings(connection, project, settings)?;
    }
    for language in languages {
        // The language alone: the permission the owner chose for the role stays.
        connection.execute(
            "INSERT INTO role_profiles (role_id, answer_language) VALUES (?1, ?2)
             ON CONFLICT(role_id) DO UPDATE SET answer_language = excluded.answer_language",
            params![language.role_id, enum_text(language.answer_language)?],
        )?;
    }
    for role in roles {
        let profile = entities::role_profile(connection, &role.row.id)?;
        result.permissions.push(ImportedPermission {
            role_id: role.row.id.clone(),
            title: role.row.shown_title().into(),
            permission: profile.unwrap_or_default().permission,
        });
    }
    // A language that a role lacked is its profile alone: no receipt goes with it.
    if writes.is_empty() {
        return Ok(result);
    }
    connection.execute(
        "INSERT INTO account_import_receipts (preview_id, result) VALUES (?1, ?2)",
        params![id, to_json(&result)?],
    )?;
    Ok(result)
}
