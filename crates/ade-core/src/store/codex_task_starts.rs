use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    Millis, OperationScope, Store, StoreError,
    entities::{enum_text, from_json, from_text, read_many, read_one, to_json},
};
use crate::wire::{agents::StartArgs, common::Principal};

#[derive(Debug)]
pub struct HeldStart {
    pub op_id: String,
    pub role_id: String,
    pub task_id: String,
    pub account_id: Option<String>,
    pub home: String,
    pub cwd: crate::wire::terminals::Cwd,
    pub program: String,
    pub scoped: bool,
    pub hook_revision: String,
    pub uses_plan: bool,
    pub person_stop_release: Option<String>,
    pub args: StartArgs,
    pub args_hash: [u8; 32],
    pub principal: Principal,
    pub scope: OperationScope,
    pub terms: Option<[u8; 32]>,
    pub blocker: Option<crate::wire::common::Error>,
    pub staged_role: bool,
    pub(crate) prompt_source: PromptSource,
    pub(crate) state: State,
    pub setup_terminal_id: Option<String>,
    pub notified: bool,
    pub proof_notified: bool,
    pub created_at: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptSource {
    None,
    FirstPrompt,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Checking,
    Waiting,
    Declined,
    Proceed,
    Reorder,
}

impl Store {
    pub(crate) fn codex_task_start(&self, op_id: &str) -> Result<Option<HeldStart>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM codex_task_starts WHERE op_id = ?1",
            [op_id],
            held_start,
        )
    }

    pub(crate) fn codex_task_start_for_role(
        &self,
        project_id: &str,
        key: &str,
    ) -> Result<Option<HeldStart>, StoreError> {
        read_one(
            &self.connection,
            "SELECT h.* FROM codex_task_starts h JOIN roles r ON r.id = h.role_id
             WHERE h.project_id = ?1 AND r.key = ?2 AND r.removed_at IS NULL",
            [project_id, key],
            held_start,
        )
    }

    pub(crate) fn codex_task_starts(&self) -> Result<Vec<HeldStart>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM codex_task_starts ORDER BY created_at, op_id",
            [],
            held_start,
        )
    }

    /// Rewrites the payment terms of one held start and nothing else. The upsert keeps the terms
    /// of the hold, so a case that makes its scene through the store sets them here.
    #[cfg(test)]
    pub(crate) fn test_set_codex_task_terms(&self, op_id: &str, terms: Option<[u8; 32]>) {
        let changed = self
            .connection
            .execute(
                "UPDATE codex_task_starts SET terms = ?2 WHERE op_id = ?1",
                params![op_id, terms.as_ref().map(|terms| terms.as_slice())],
            )
            .unwrap();
        assert_eq!(changed, 1, "one held start takes the terms");
    }

    pub(crate) fn mark_codex_task_notice(
        &self,
        start: &HeldStart,
        proof_unavailable: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.connection.execute(
            "UPDATE codex_task_starts
             SET notified = notified OR NOT ?4, proof_notified = proof_notified OR ?4
             WHERE home = ?1 AND hook_revision = ?2 AND notified = 0
             AND (NOT ?4 OR proof_notified = 0)
             AND state IN ('checking', 'waiting', 'declined', 'proceed')
             AND EXISTS (SELECT 1 FROM codex_task_starts WHERE op_id = ?3
                         AND home = ?1 AND hook_revision = ?2 AND state <> 'reorder')",
            params![
                start.home,
                start.hook_revision,
                start.op_id,
                proof_unavailable
            ],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn codex_task_setup(&self, start: &HeldStart) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT t.id FROM codex_task_starts h JOIN terminals t ON t.id = h.setup_terminal_id
             WHERE h.home = ?1 AND h.hook_revision = ?2 AND t.closed_at IS NULL
             AND t.state IN ('starting', 'running') LIMIT 1",
            params![start.home, start.hook_revision],
            |row| Ok(row.get(0)?),
        )
    }
}

pub(super) fn put(
    connection: &Connection,
    start: &HeldStart,
    first_prompt: Option<&str>,
) -> Result<(), StoreError> {
    if let Some(prompt) = first_prompt {
        connection.execute(
            "UPDATE roles SET first_prompt = ?2 WHERE id = ?1 AND state = 'never_started'",
            params![start.role_id, prompt],
        )?;
    }
    connection.execute(
        "INSERT INTO codex_task_starts (op_id, project_id, role_id, task_id, account_id, home, cwd,
          program, scoped, hook_revision, args, args_hash, principal, scope, staged_role,
          prompt_source, state, setup_terminal_id, notified, proof_notified, created_at, terms,
          blocker, uses_plan, person_stop_release)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
           (SELECT setup_terminal_id FROM codex_task_starts WHERE home = ?6 AND hook_revision = ?10
            AND setup_terminal_id IS NOT NULL LIMIT 1),
           EXISTS (SELECT 1 FROM codex_task_starts WHERE home = ?6 AND hook_revision = ?10
                   AND state <> 'reorder' AND notified = 1),
           EXISTS (SELECT 1 FROM codex_task_starts WHERE home = ?6 AND hook_revision = ?10
                   AND state <> 'reorder' AND proof_notified = 1), ?18, ?19, ?20, ?21, ?22)
         ON CONFLICT(op_id) DO UPDATE SET state = excluded.state,
           hook_revision = excluded.hook_revision, notified = excluded.notified,
           proof_notified = excluded.proof_notified,
           setup_terminal_id = excluded.setup_terminal_id, blocker = excluded.blocker",
        params![
            start.op_id,
            start.args.project_id,
            start.role_id,
            start.task_id,
            start.account_id,
            start.home,
            to_json(&start.cwd)?,
            start.program,
            start.scoped,
            start.hook_revision,
            to_json(&start.args)?,
            start.args_hash.as_slice(),
            to_json(&start.principal)?,
            to_json(&start.scope)?,
            start.staged_role,
            enum_text(start.prompt_source)?,
            enum_text(start.state)?,
            start.created_at,
            start.terms.as_ref().map(|terms| terms.as_slice()),
            start.blocker.as_ref().map(to_json).transpose()?,
            start.uses_plan,
            start.person_stop_release,
        ],
    )?;
    Ok(())
}

pub(super) fn set_setup(
    connection: &Connection,
    home: &str,
    revision: &str,
    terminal: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE codex_task_starts SET setup_terminal_id = ?3 WHERE home = ?1 AND hook_revision = ?2",
        params![home, revision, terminal],
    )?;
    Ok(())
}

pub(super) fn remove(connection: &Connection, op_id: &str) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE roles SET first_prompt = NULL WHERE id IN
         (SELECT role_id FROM codex_task_starts WHERE op_id = ?1 AND prompt_source = 'first_prompt')",
        [op_id],
    )?;
    connection.execute("DELETE FROM codex_task_starts WHERE op_id = ?1", [op_id])?;
    Ok(())
}

fn held_start(row: &Row<'_>) -> Result<HeldStart, StoreError> {
    let args_hash = row
        .get::<_, Vec<u8>>("args_hash")?
        .try_into()
        .map_err(|_| StoreError::InvalidData("the held start has an invalid request hash"))?;
    let terms = row
        .get::<_, Option<Vec<u8>>>("terms")?
        .map(|terms| terms.try_into())
        .transpose()
        .map_err(|_| StoreError::InvalidData("the held start has invalid payment terms"))?;
    let blocker = match row.get_ref("blocker")? {
        rusqlite::types::ValueRef::Null => None,
        _ => Some(from_json(row, "blocker")?),
    };
    Ok(HeldStart {
        op_id: row.get("op_id")?,
        role_id: row.get("role_id")?,
        task_id: row.get("task_id")?,
        account_id: row.get("account_id")?,
        home: row.get("home")?,
        cwd: from_json(row, "cwd")?,
        program: row.get("program")?,
        scoped: row.get("scoped")?,
        hook_revision: row.get("hook_revision")?,
        uses_plan: row.get("uses_plan")?,
        person_stop_release: row.get("person_stop_release")?,
        args: from_json(row, "args")?,
        args_hash,
        principal: from_json(row, "principal")?,
        scope: from_json(row, "scope")?,
        terms,
        blocker,
        staged_role: row.get("staged_role")?,
        prompt_source: from_text(row, "prompt_source")?,
        state: from_text(row, "state")?,
        setup_terminal_id: row.get("setup_terminal_id")?,
        notified: row.get("notified")?,
        proof_notified: row.get("proof_notified")?,
        created_at: row.get("created_at")?,
    })
}
