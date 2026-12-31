//! The creations of new local projects, their journal and the role columns that belong to them
//! (core IPC §15.4, projects.md 7 and 9).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_json, from_text, optional_json, read_many, read_one, to_json},
};
use crate::wire::{
    agents::{AdapterAgentMode, AdapterRole},
    projects::{
        CreateArgs, CreatePlan, CreateStanding, CreationFailure, CreationKind, CreationState,
    },
};

/// One substep of the journal (projects.md 7.1). `Entered` is recorded before the substep's first
/// effect, `Done` in the transaction of its last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Substep {
    Entered,
    Done,
}

/// The journal of a creation. Substep names are `root`, `dir`, `init`, `commit`, `clone`, `register`,
/// `role:<key>` and `start:<key>`. `children` holds the child operation id recorded before a child
/// call (`register`, `start:<key>`, and `undo:<item>` for the removals a cancel makes). `roles` holds
/// the ids of the roles this creation wrote, by key, and `undone` the undo items already done
/// (`role:<key>` and `project`), so a cancel never redoes one (projects.md 7.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    #[serde(default)]
    pub substeps: BTreeMap<String, Substep>,
    /// The first commit, once recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Substep name to the child's `op_id` (projects.md 7.1).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub children: BTreeMap<String, String>,
    /// The roles this creation wrote: key to role id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
    /// The undo items of a cancel that are done.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub undone: BTreeSet<String>,
    /// The start substeps whose generation ended in a core crash or a reboot: `started_lost`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub lost: BTreeSet<String>,
    /// The project starts with the step `usual`: its creation was asked for over a connection that
    /// knows the steps (strictness.md 3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usual: bool,
}

impl Journal {
    pub fn entered(&self, substep: &str) -> bool {
        self.substeps.contains_key(substep)
    }

    pub fn done(&self, substep: &str) -> bool {
        self.substeps.get(substep) == Some(&Substep::Done)
    }
}

/// A row of `project_creations` (projects.md 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreationRecord {
    pub id: String,
    pub op_id: String,
    pub key: String,
    pub name: String,
    pub kind: CreationKind,
    pub path: String,
    pub canonical_path: String,
    pub agent_mode: AdapterAgentMode,
    pub plan: CreatePlan,
    pub plan_hash: String,
    pub args: Option<CreateArgs>,
    pub steps: Journal,
    pub project_id: Option<String>,
    pub state: CreationState,
    pub failure: Option<CreationFailure>,
    pub left_paths: Vec<String>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub dismissed_at: Option<Millis>,
}

impl CreationRecord {
    /// A creation that holds its key and its target (the unique index of core-ipc 15.4).
    pub fn holds_target(&self) -> bool {
        self.dismissed_at.is_none()
            && matches!(
                self.state,
                CreationState::Running | CreationState::Cancelling | CreationState::Failed
            )
    }
}

impl Store {
    /// Whether a generation exists that the operation `op_id` admitted: the evidence that a start
    /// happened (projects.md 7.2). A refused start leaves none.
    /// The generation an admitted start recorded for its child operation, if any.
    pub fn generation_for_op(
        &self,
        op_id: &str,
    ) -> Result<Option<crate::store::GenerationRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM generations WHERE op_id = ?1",
            [op_id],
            super::entities::generation,
        )
    }

    pub fn has_generation_for_op(&self, op_id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM generations WHERE op_id = ?1)",
            [op_id],
            |row| row.get::<_, i64>(0),
        )? != 0)
    }

    /// Read a creation by id, dismissed ones included.
    pub fn creation(&self, id: &str) -> Result<Option<CreationRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM project_creations WHERE id = ?1",
            [id],
            creation,
        )
    }

    /// The creations `project.list` shows: not `done` and not dismissed, oldest first.
    pub fn open_creations(&self) -> Result<Vec<CreationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM project_creations WHERE state <> 'done' AND dismissed_at IS NULL
             ORDER BY created_at, id",
            [],
            creation,
        )
    }

    /// Creations that hold a key or a target now.
    pub fn creations_holding_target(&self) -> Result<Vec<CreationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM project_creations
             WHERE state IN ('running','cancelling','failed') AND dismissed_at IS NULL
             ORDER BY created_at, id",
            [],
            creation,
        )
    }

    /// The unfinished creation of a registered project, if any.
    pub fn creation_of_project(
        &self,
        project_id: &str,
    ) -> Result<Option<CreationRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM project_creations WHERE project_id = ?1 AND state <> 'done'
             AND dismissed_at IS NULL ORDER BY created_at DESC LIMIT 1",
            [project_id],
            creation,
        )
    }

    /// A project's mode, read from the column (core-ipc 15.4). `None` for an unknown project.
    pub fn agent_mode(&self, project_id: &str) -> Result<Option<AdapterAgentMode>, StoreError> {
        read_one(
            &self.connection,
            "SELECT agent_mode FROM projects WHERE id = ?1",
            [project_id],
            |row| from_text(row, "agent_mode"),
        )
    }

    /// The stored first prompt of a role that has not started (projects.md 5). Never sent to a client.
    pub fn first_prompt(&self, role_id: &str) -> Result<Option<String>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT first_prompt FROM roles WHERE id = ?1 AND removed_at IS NULL",
            [role_id],
            |row| Ok(row.get::<_, Option<String>>("first_prompt")?),
        )?
        .flatten())
    }

    /// A staged task borrows first_prompt for its brief until the hold ends.
    /// That brief never supplies standing instructions.
    pub(crate) fn team_prompt(&self, role_id: &str) -> Result<Option<String>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT r.first_prompt FROM roles r JOIN projects p ON p.id = r.project_id
             WHERE r.id = ?1 AND r.removed_at IS NULL AND p.agent_mode = 'team'
               AND NOT EXISTS (SELECT 1 FROM codex_task_starts s
                 WHERE s.role_id = r.id AND s.prompt_source = 'first_prompt')",
            [role_id],
            |row| Ok(row.get::<_, Option<String>>(0)?),
        )?
        .flatten())
    }

    /// The introduction a launch of this role gets: only while the project has one agent
    /// (projects.md 1.2). Never sent to a client of ADE.
    pub fn introduction(&self, role_id: &str) -> Result<Option<String>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT r.introduction FROM roles r JOIN projects p ON p.id = r.project_id
             WHERE r.id = ?1 AND r.removed_at IS NULL AND p.agent_mode = 'single'",
            [role_id],
            |row| Ok(row.get::<_, Option<String>>("introduction")?),
        )?
        .flatten())
    }

    /// Whether this role has an introduction as the only agent of a project that has a team now.
    pub fn was_the_only_agent(&self, role_id: &str) -> Result<bool, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT 1 FROM roles r JOIN projects p ON p.id = r.project_id
             WHERE r.id = ?1 AND r.removed_at IS NULL AND r.introduction IS NOT NULL
             AND p.agent_mode <> 'single'",
            [role_id],
            |_| Ok(()),
        )?
        .is_some())
    }
}

pub(super) fn put(connection: &Connection, record: &CreationRecord) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO project_creations (id, op_id, key, name, kind, path, canonical_path, agent_mode,
          plan, plan_hash, args, steps, project_id, state, failure, left_paths, created_at, updated_at,
          dismissed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(id) DO UPDATE SET op_id = excluded.op_id, name = excluded.name,
          path = excluded.path, canonical_path = excluded.canonical_path, plan = excluded.plan,
          plan_hash = excluded.plan_hash, args = excluded.args, steps = excluded.steps,
          project_id = excluded.project_id, state = excluded.state, failure = excluded.failure,
          left_paths = excluded.left_paths, updated_at = excluded.updated_at,
          dismissed_at = excluded.dismissed_at",
        params![
            record.id,
            record.op_id,
            record.key,
            record.name,
            enum_text(record.kind)?,
            record.path,
            record.canonical_path,
            enum_text(record.agent_mode)?,
            to_json(&record.plan)?,
            record.plan_hash,
            record.args.as_ref().map(to_json).transpose()?,
            to_json(&record.steps)?,
            record.project_id,
            enum_text(record.state)?,
            record.failure.as_ref().map(to_json).transpose()?,
            to_json(&record.left_paths)?,
            record.created_at,
            record.updated_at,
            record.dismissed_at,
        ],
    )?;
    Ok(())
}

fn creation(row: &Row<'_>) -> Result<CreationRecord, StoreError> {
    Ok(CreationRecord {
        id: row.get("id")?,
        op_id: row.get("op_id")?,
        key: row.get("key")?,
        name: row.get("name")?,
        kind: from_text(row, "kind")?,
        path: row.get("path")?,
        canonical_path: row.get("canonical_path")?,
        agent_mode: from_text(row, "agent_mode")?,
        plan: from_json(row, "plan")?,
        plan_hash: row.get("plan_hash")?,
        args: optional_json(row, "args")?,
        steps: from_json(row, "steps")?,
        project_id: row.get("project_id")?,
        state: from_text(row, "state")?,
        failure: optional_json(row, "failure")?,
        left_paths: from_json(row, "left_paths")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        dismissed_at: row.get("dismissed_at")?,
    })
}

/// `Change::PutWaitingRole`: a role written by a creation before its first start (projects.md 5).
pub(super) fn put_waiting_role(
    connection: &Connection,
    role: &AdapterRole,
    standing: Option<&CreateStanding>,
    first_prompt: Option<&str>,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO roles (id, project_id, key, title, client, model, effort, worktree_id, state,
          created_at, updated_at, first_prompt, standing, seat, local)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 'never_started', ?8, ?8, ?9, ?10, ?11, ?12)",
        params![
            role.id,
            role.project_id,
            role.key,
            role.title,
            enum_text(role.client)?,
            role.model,
            role.effort,
            at,
            first_prompt,
            standing.map(to_json).transpose()?,
            enum_text(crate::wire::control::ControlSet::for_owner_key(&role.key))?,
            role.local.as_ref().map(to_json).transpose()?,
        ],
    )?;
    if let Some(profile) = role.profile {
        super::entities::put_profile(connection, &role.id, profile)?;
    }
    Ok(())
}

/// `Change::PutRoleIntroduction`.
pub(super) fn put_introduction(
    connection: &Connection,
    role: &str,
    text: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE roles SET introduction = ?2 WHERE id = ?1 AND removed_at IS NULL",
        params![role, text],
    )?;
    Ok(())
}

/// `Change::RemoveWaitingRole`: one transaction of projects.md 7.5.
pub(super) fn remove_waiting_role(
    connection: &Connection,
    role: &str,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE roles SET removed_at = ?2, updated_at = ?2, first_prompt = NULL,
           introduction = NULL WHERE id = ?1",
        params![role, at],
    )?;
    connection.execute("DELETE FROM role_accounts WHERE role_id = ?1", [role])?;
    Ok(())
}
