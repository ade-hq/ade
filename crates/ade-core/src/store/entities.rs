//! Registry and terminal metadata (core IPC §4.3–§4.6, §6.3).

use rusqlite::{Connection, OptionalExtension, Params, Row, ToSql, params};
use serde::{Serialize, de::DeserializeOwned};

use super::{
    AfterExit, BootId, Change, FileId, GenerationRecord, Lock, ProjectRecord, Store, StoreError,
    TerminalRecord, Uuid, WorktreeRecord,
};
use crate::wire::{
    agents::{AccountClient, AdapterRole, RoleProfile},
    control::{ControlRole, ControlSet, ControlStartedBy},
};

impl Store {
    pub(crate) fn roles(
        &self,
        project: Option<&str>,
        include_removed: bool,
    ) -> Result<Vec<AdapterRole>, StoreError> {
        read_many(
            &self.connection,
            "SELECT r.*, t.id AS terminal_id FROM roles r
             LEFT JOIN terminals t ON t.role_id = r.id
             WHERE (?1 IS NULL OR r.project_id = ?1) AND (?2 OR r.removed_at IS NULL)
             ORDER BY r.created_at, r.id",
            params![project, include_removed],
            role,
        )?
        .into_iter()
        .map(|role| self.project_role(role))
        .collect()
    }

    pub(crate) fn role(&self, id: &str) -> Result<Option<AdapterRole>, StoreError> {
        self.role_record(id, false)
    }

    pub(crate) fn role_record(
        &self,
        id: &str,
        include_removed: bool,
    ) -> Result<Option<AdapterRole>, StoreError> {
        self.role_row(id, include_removed)?
            .map(|role| self.project_role(role))
            .transpose()
    }

    pub(crate) fn role_row(
        &self,
        id: &str,
        include_removed: bool,
    ) -> Result<Option<AdapterRole>, StoreError> {
        read_one(
            &self.connection,
            "SELECT r.*, t.id AS terminal_id FROM roles r
             LEFT JOIN terminals t ON t.role_id = r.id WHERE r.id = ?1 AND (?2 OR r.removed_at IS NULL)",
            params![id, include_removed],
            role,
        )
    }

    pub(crate) fn role_profile(&self, role: &str) -> Result<Option<RoleProfile>, StoreError> {
        role_profile(&self.connection, role)
    }

    fn project_role(&self, mut role: AdapterRole) -> Result<AdapterRole, StoreError> {
        role.profile = self.role_profile(&role.id)?;
        role.recovery = self.role_recovery_view(&role.id)?;
        role.handover = self
            .latest_handover(&role.id)?
            .map(|handover| handover.stored_view());
        if let Some(terminal) = &role.terminal_id {
            role.usage = self.generation_usage(terminal, None)?;
            if let Some(local) = &mut role.local {
                local.context = self.connection.query_row(
                    "SELECT json_extract(launch, '$.local_context') FROM generations
                     WHERE terminal_id = ?1 AND json_extract(launch, '$.local.id') = ?2 ORDER BY n DESC LIMIT 1",
                    params![terminal, local.id], |row| row.get::<_, Option<i64>>(0),
                ).optional()?.flatten().map(unsigned).transpose()?;
            }
        }
        if let Some(session) = &mut role.session
            && matches!(
                session.client,
                AccountClient::ClaudeCode | AccountClient::QwenCode | AccountClient::Antigravity
            )
            && session.resumable
            && let Some(id) = &session.id
            && let Some(lease) = self.claude_lease(id, &role.id, session.client)?
            && (!lease.active || role.terminal_id.as_ref() != Some(&lease.terminal))
        {
            session.resumable = false;
        }
        if role.removed_at.is_none() {
            let tab = role
                .terminal_id
                .as_deref()
                .map(|id| self.terminal(id))
                .transpose()?
                .flatten();
            if tab.is_none_or(|tab| tab.closed_at.is_some()) {
                role.refused_starts =
                    self.visible_refusals(&role.id, false, crate::supervisor::now())?;
            }
        }
        Ok(role)
    }

    pub(crate) fn legacy_tab_title(
        &self,
        terminal_id: &str,
        title: &str,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT r.legacy_title FROM roles r JOIN terminals t ON t.role_id = r.id
             WHERE t.id = ?1 AND r.title = ?2
               AND r.legacy_title IS NOT NULL",
            params![terminal_id, title],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn role_id(&self, terminal: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT role_id FROM terminals WHERE id = ?1",
                [terminal],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub(crate) fn role_generation_client(
        &self,
        terminal_id: &str,
        generation: u64,
    ) -> Result<Option<Option<crate::wire::agents::AccountClient>>, StoreError> {
        let launch = self
            .connection
            .query_row(
                "SELECT CASE WHEN r.removed_at IS NULL THEN g.launch END FROM terminals t
             JOIN roles r ON t.role_id = r.id
             JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.id = ?1 AND t.generation = ?2",
                params![terminal_id, sqlite_integer(generation)?],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        #[derive(serde::Deserialize)]
        struct LaunchClient {
            client: crate::wire::agents::AccountClient,
            adapter_version: i64,
        }
        launch
            .map(|launch| {
                launch
                    .map(|json| {
                        let launch: LaunchClient = serde_json::from_str(&json)?;
                        launch
                            .client
                            .stored_definition(launch.adapter_version)
                            .map(|definition| definition.id)
                            .ok_or(StoreError::InvalidData(
                                "unsupported generation adapter version",
                            ))
                    })
                    .transpose()
            })
            .transpose()
    }

    pub(crate) fn live_role_ids(&self, project: &str) -> Result<Vec<String>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM roles WHERE project_id = ?1 AND removed_at IS NULL ORDER BY id",
        )?;
        Ok(statement
            .query_map([project], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Read a project by id, including a removed project (§4.3).
    pub fn project(&self, id: &str) -> Result<Option<ProjectRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM projects WHERE id = ?1",
            [id],
            project,
        )
    }

    /// A project's terminal history, read from its column (core-ipc 24.1).
    /// `None` for an unknown project.
    pub fn terminal_history(&self, project_id: &str) -> Result<Option<u32>, StoreError> {
        read_one(
            &self.connection,
            "SELECT terminal_history_lines FROM projects WHERE id = ?1",
            [project_id],
            |row| Ok(row.get(0)?),
        )
    }

    /// The terminal history of every project by id, a removed one's included,
    /// since `project.register` can restore it (core-ipc 24.2).
    pub fn terminal_histories(&self) -> Result<Vec<(String, u32)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, terminal_history_lines FROM projects",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    /// List projects for display or registry identity checks (§4.3).
    pub fn projects(&self, include_removed: bool) -> Result<Vec<ProjectRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM projects WHERE ?1 OR removed_at IS NULL ORDER BY added_at, id",
            [include_removed],
            project,
        )
    }

    /// Read a worktree by id (§4.4).
    pub fn worktree(&self, id: &str) -> Result<Option<WorktreeRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM worktrees WHERE id = ?1",
            [id],
            worktree,
        )
    }

    /// List a project's recorded worktrees for display or reconciliation
    /// (§4.4.1, §4.4.6).
    pub fn worktrees(&self, project_id: &str) -> Result<Vec<WorktreeRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM worktrees WHERE project_id = ?1 ORDER BY location <> 'main', path, id",
            [project_id],
            worktree,
        )
    }

    /// Read a terminal by id, including a closed terminal (§4.5.9).
    pub fn terminal(&self, id: &str) -> Result<Option<TerminalRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM terminals WHERE id = ?1",
            [id],
            terminal,
        )
    }

    /// List terminals, optionally scoped to a project, in tab order (§4.5.2).
    pub fn terminals(
        &self,
        project_id: Option<&str>,
        include_closed: bool,
    ) -> Result<Vec<TerminalRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM terminals WHERE (?1 IS NULL OR project_id = ?1)
             AND (?2 OR state <> 'closed') ORDER BY position, id",
            params![project_id, include_closed],
            terminal,
        )
    }

    pub(crate) fn stopped_terminals(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<TerminalRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.* FROM terminals t JOIN generations g
             ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.closed_at IS NULL AND t.state IN ('exited', 'lost')
               AND (?1 IS NULL OR t.project_id = ?1)
               AND json_extract(g.launch, '$.adapter.binding.gate_stop.gate')
                   IN ('vendor_limit', 'project_threshold', 'start_bound')
             ORDER BY t.id",
            [project],
            terminal,
        )
    }

    /// Whether an agent on the account has stopped at the limit of its subscription from `from` on
    /// and before `to`, with its tab still open. One statement; without `from` any stop counts.
    pub(crate) fn stopped_at_limit_between(
        &self,
        account: &str,
        from: Option<i64>,
        to: i64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM terminals t JOIN generations g
             ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.closed_at IS NULL AND t.state IN ('exited', 'lost')
               AND (?2 IS NULL OR g.ended_at >= ?2) AND g.ended_at < ?3
               AND json_extract(g.launch, '$.account_id') = ?1
               AND json_extract(g.launch, '$.adapter.binding.gate_stop.gate') = 'vendor_limit')",
            params![account, from, to],
            |row| row.get(0),
        )?)
    }

    /// Read one generation (§4.5.10).
    pub fn generation(
        &self,
        terminal_id: &str,
        n: u64,
    ) -> Result<Option<GenerationRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT * FROM generations WHERE terminal_id = ?1 AND n = ?2",
            params![terminal_id, sqlite_integer(n)?],
            generation,
        )
    }

    /// List the generations of one terminal, or all for startup recovery
    /// (§1.7, §4.5.10, §4.6).
    pub fn generations(
        &self,
        terminal_id: Option<&str>,
    ) -> Result<Vec<GenerationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM generations WHERE ?1 IS NULL OR terminal_id = ?1 ORDER BY terminal_id, n",
            [terminal_id],
            generation,
        )
    }

    /// Generations that can still own live processes. Use the partial indexes
    /// for open generations and survivor evidence without reading past exits.
    pub fn generations_for_load(&self) -> Result<Vec<GenerationRecord>, StoreError> {
        read_many(
            &self.connection,
            "SELECT * FROM generations WHERE ended_at IS NULL AND tree IS NOT NULL
             UNION ALL
             SELECT * FROM generations
             WHERE survivors <> 'none' AND ended_at IS NOT NULL AND tree IS NOT NULL
             ORDER BY terminal_id, n DESC",
            [],
            generation,
        )
    }

    /// Store the process tree last recorded for an open generation. Returns
    /// whether it wrote: a tree equal to the stored one, or an ended or unknown
    /// generation, writes nothing.
    pub(crate) fn record_tree(
        &mut self,
        terminal_id: &str,
        n: u64,
        tree: ade_platform::RecordedTree,
    ) -> Result<bool, StoreError> {
        let Some(mut record) = self.generation(terminal_id, n)? else {
            return Ok(false);
        };
        if record.ended_at.is_some() || record.tree.as_ref() == Some(&tree) {
            return Ok(false);
        }
        record.tree = Some(tree);
        self.apply(&[Change::PutGeneration(&record)])?;
        Ok(true)
    }

    /// Commit entity changes without an operation receipt, for example
    /// reconciliation, terminal exit or title/size metadata (§4.4.6, §4.5).
    pub fn apply(&mut self, changes: &[Change<'_>]) -> Result<(), StoreError> {
        // Unchecked, as `complete_operation`: the steps are read through this store meanwhile.
        let transaction = self.connection.unchecked_transaction()?;
        self.apply_and_tell(changes)?;
        transaction.commit()?;
        super::note_store_commit();
        Ok(())
    }

    /// The changes, in the caller's transaction, and a notice to each role at work whose own step
    /// they move (strictness.md 5).
    pub(super) fn apply_and_tell(&self, changes: &[Change<'_>]) -> Result<(), StoreError> {
        let before = crate::strictness::before(self, changes)?;
        apply_changes(&self.connection, changes)?;
        match before {
            Some(before) => before.tell(self, crate::supervisor::now()),
            None => Ok(()),
        }
    }
}

fn write_generation(
    connection: &Connection,
    record: &GenerationRecord,
    after: AfterExit,
) -> Result<(), StoreError> {
    super::tasks::end_generation(connection, record, after)?;
    put_generation(connection, record)?;
    if let Some(at) = record.ended_at {
        super::person_stop::generation_ended(connection, &record.terminal_id, at)?;
    }
    super::pick::follow_generation(connection, record)
}

pub(super) fn apply_changes(
    connection: &Connection,
    changes: &[Change<'_>],
) -> Result<(), StoreError> {
    for change in changes {
        match change {
            Change::PutWindowClose { list } => {
                connection.execute(
                    "UPDATE window_close SET restore_list = ?1, restore_summary = NULL WHERE singleton = 1",
                    [list],
                )?;
            }
            Change::PutAccount(record) => super::accounts::put(connection, record)?,
            Change::PutAccountSpending {
                account_id,
                terms,
                key_slot,
                consent,
            } => super::spending::put_policy(connection, account_id, terms, *key_slot, *consent)?,
            Change::ClearAccountPreferences(id) => {
                super::accounts::clear_preferences(connection, id)?
            }
            Change::PutProject(record) => put_project(connection, record)?,
            Change::SnapshotAccountPlan(project) => {
                super::account_plan::snapshot_default(connection, project)?
            }
            Change::PutTaskPolicy(project, policy) => {
                super::tasks::put_policy(connection, project, policy)?
            }
            Change::SetStrictness {
                project,
                branch,
                strictness,
            } => super::strictness::put(connection, project, *branch, *strictness)?,
            Change::BranchGone { project, branch } => {
                super::strictness::put(connection, project, Some(*branch), None)?
            }
            Change::InsertTask(task, next, entry) => {
                super::tasks::insert(connection, task, *next, entry)?
            }
            Change::UpdateTask(task, entry) => super::tasks::update(connection, task, entry)?,
            Change::PutSprint(sprint, event) => super::sprints::put(connection, sprint, event)?,
            Change::MutateTask(task, mutation) => {
                super::tasks::apply_mutation(connection, task, mutation)?
            }
            Change::PutTaskMerge(receipt, at) => {
                super::tasks::merge::put(connection, receipt, *at)?
            }
            Change::ReassignTaskMail(args) => super::tasks::move_mail(connection, args)?,
            Change::PutMail(mail) => super::tasks::insert_mail(connection, mail)?,
            Change::ClearPendingDocumentMail { role, keep } => {
                super::tasks::clear_pending_document_mail(connection, role, *keep)?;
            }
            Change::PutPlainNotice(notice) => super::tasks::put_plain_notice(connection, notice)?,
            Change::OwnerRound(proposal) => super::owner_pages::insert_round(connection, proposal)?,
            Change::OwnerVerdict(id, round, verdict, mail) => {
                super::owner_pages::insert_verdict(connection, id, *round, verdict, *mail)?
            }
            Change::OwnerDecision(decision) => {
                super::owner_pages::insert_decision(connection, decision)?
            }
            Change::OwnerImport(project, source, at) => {
                super::owner_pages::mark_import(connection, project, source, at)?
            }
            Change::SetPickHold(hold, until) => super::pick::set_hold(connection, hold, *until)?,
            Change::LiftPickHold(hold, at) => super::pick::lift_hold(connection, hold, *at)?,
            Change::PutPickException(record) => super::pick::record_exception(connection, record)?,
            Change::AppendPickDecision(record) => super::pick::record_decision(connection, record)?,
            Change::AppendPickOutcome(event) => super::pick::record_outcome(connection, event)?,
            Change::PutRunBinding(project, binding) => {
                super::project_run::binding(connection, project, *binding)?
            }
            Change::PutProjectRun(run) => super::project_run::run(connection, run)?,
            Change::RemoveProjectRoles { project_id, at } => {
                super::tasks::remove_holders(connection, Some(project_id), None, None, false, *at)?;
                connection.execute(
                    "UPDATE roles SET removed_at = ?2, updated_at = ?2, first_prompt = NULL,
                       introduction = NULL
                     WHERE project_id = ?1 AND removed_at IS NULL",
                    params![project_id, at],
                )?;
                super::tasks::fail_removed_mail(connection, *at)?;
            }
            Change::ObserveTaskHead(task, tip, at) => {
                super::tasks::observe_head(connection, task, tip, *at)?
            }
            Change::PutWorktree(record) => {
                put_worktree(connection, record)?;
                super::tasks::observe_worktree(connection, record)?;
            }
            Change::RemoveWorktree(id) => {
                connection.execute("DELETE FROM worktrees WHERE id = ?1", [id])?;
            }
            Change::ClearGitSurvivors(op_id) => {
                connection.execute(
                    "UPDATE operations SET survivors = 'none'
                     WHERE op_id = ?1 AND state <> 'running'",
                    [op_id.to_string()],
                )?;
            }
            Change::PutTerminal(record) => put_terminal(connection, record)?,
            Change::SetTerminalAccounts(terminal, bindings) => {
                super::accounts::set_terminal_accounts(connection, terminal, bindings)?;
            }
            Change::PutGeneration(record) => {
                write_generation(connection, record, AfterExit::Stays)?;
            }
            Change::EndGeneration(record, after, proof) => {
                write_generation(connection, record, *after)?;
                if let Some(proof) = proof {
                    connection.execute(
                        "UPDATE generations SET session_end_proof = ?3
                         WHERE terminal_id = ?1 AND n = ?2 AND state = 'ended' AND ended_at IS NOT NULL",
                        params![record.terminal_id, sqlite_integer(record.n)?, to_json(proof)?],
                    )?;
                }
            }
            Change::RecordGateContinuation(terminal, generation) => {
                super::gate_continuations::record(connection, terminal, *generation)?;
            }
            Change::SettleLiveGateContinuation(terminal, generation) => {
                super::gate_continuations::settle(connection, terminal, *generation, "pending")?;
            }
            Change::SetPersonStop(role, stop) => super::person_stop::set(connection, role, stop)?,
            Change::ClearPersonStop(role, operation) => {
                super::person_stop::clear(connection, role, operation)?;
            }
            Change::StaysStopped { role, at } => {
                super::tasks::stays_stopped(connection, role, *at)?;
            }
            Change::WaitsNoMore(role) => super::tasks::waits_no_more(connection, role)?,
            Change::RepeatNotices { role, within } => {
                super::tasks::repeat_notices(connection, role, *within)?;
            }
            Change::PutRole(role, at) => {
                let control = role
                    .control
                    .clone()
                    .unwrap_or_else(|| ControlRole::owner(ControlSet::for_owner_key(&role.key)));
                connection.execute(
                    "INSERT INTO roles (id, project_id, key, title, client, model, effort, worktree_id,
                     state, created_at, updated_at, seat, started_by, keep, local)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'never_started', ?9, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT(id) DO UPDATE SET client = excluded.client, model = excluded.model,
                     effort = excluded.effort, worktree_id = excluded.worktree_id, local = excluded.local, updated_at = excluded.updated_at",
                    params![role.id, role.project_id, role.key, role.title, enum_text(role.client)?,
                        role.model, role.effort, role.worktree_id, at, enum_text(control.set)?,
                        to_json(&control.started_by)?, to_optional_json(control.keep.as_ref())?, to_optional_json(role.local.as_ref())?],
                )?;
            }
            Change::PromoteRole(id) => {
                connection.execute("UPDATE roles SET seat = 'lead' WHERE id = ?1", [id])?;
            }
            Change::LinkRole { terminal, role } => {
                connection.execute(
                    "UPDATE terminals SET role_id = ?2 WHERE id = ?1",
                    params![terminal, role],
                )?;
            }
            Change::PutRoleAccount { role, binding } => {
                connection.execute(
                    "INSERT INTO role_accounts (role_id, client, account_id) VALUES (?1, ?2, ?3)
                     ON CONFLICT(role_id, client) DO UPDATE SET account_id = excluded.account_id,
                       chosen_by = CASE WHEN role_accounts.account_id = excluded.account_id
                         THEN role_accounts.chosen_by END
                     WHERE role_accounts.chosen_by IS NULL OR NOT EXISTS (
                       SELECT 1 FROM roles r JOIN project_account_settings s
                         ON s.project_id = r.project_id
                       WHERE r.id = ?1 AND s.plan_mode = 'managed')",
                    params![role, enum_text(binding.client)?, binding.account_id],
                )?;
            }
            Change::ChooseRoleAccount { role, binding } => {
                connection.execute(
                    "UPDATE role_accounts SET chosen_by = NULL WHERE role_id = ?1",
                    [role],
                )?;
                connection.execute(
                    "INSERT INTO role_accounts (role_id, client, account_id, chosen_by)
                     VALUES (?1, ?2, ?3, 'person')
                     ON CONFLICT(role_id, client) DO UPDATE SET account_id = excluded.account_id,
                       chosen_by = excluded.chosen_by",
                    params![role, enum_text(binding.client)?, binding.account_id],
                )?;
            }
            Change::ClearRoleAccounts(role) => {
                connection.execute("DELETE FROM role_accounts WHERE role_id = ?1", [role])?;
            }
            Change::PersonEndsWork { role, at } => {
                super::tasks::remove_holders(connection, None, Some(role), None, true, *at)?;
            }
            Change::RemoveRole { role, by, at } => {
                super::tasks::remove_holders(connection, None, Some(role), *by, false, *at)?;
                connection.execute(
                    "UPDATE roles SET removed_at = ?2, updated_at = ?2, first_prompt = NULL,
                       introduction = NULL WHERE id = ?1",
                    params![role, at],
                )?;
                super::tasks::fail_removed_mail(connection, *at)?;
            }
            Change::PutCreation(record) => super::creations::put(connection, record)?,
            Change::PutWaitingRole {
                role,
                standing,
                first_prompt,
                at,
            } => {
                super::creations::put_waiting_role(connection, role, *standing, *first_prompt, *at)?
            }
            Change::PutCodexTaskStart {
                start,
                first_prompt,
            } => super::codex_task_starts::put(connection, start, *first_prompt)?,
            Change::RemoveCodexTaskStart(op_id) => {
                super::codex_task_starts::remove(connection, op_id)?
            }
            Change::SetCodexTaskSetup {
                home,
                revision,
                terminal,
            } => super::codex_task_starts::set_setup(connection, home, revision, terminal)?,
            Change::PutCreatedMemory {
                project,
                roles,
                files,
            } => {
                super::control::connect_created_memory(connection, project, roles, files)?;
            }
            Change::PutTeamRules { role, text } => {
                connection.execute(
                    "UPDATE roles SET first_prompt = ?2 WHERE id = ?1 AND removed_at IS NULL
                     AND first_prompt IS NULL AND project_id IN
                        (SELECT id FROM projects WHERE agent_mode = 'team')",
                    params![role, text],
                )?;
            }
            Change::PutRoleIntroduction { role, text } => {
                super::creations::put_introduction(connection, role, text)?
            }
            Change::RemoveWaitingRole { role, by, at } => {
                super::tasks::remove_holders(connection, None, Some(role), *by, false, *at)?;
                super::creations::remove_waiting_role(connection, role, *at)?;
                super::tasks::fail_removed_mail(connection, *at)?;
            }
            Change::SetAgentMode { project, mode } => {
                connection.execute(
                    "UPDATE projects SET agent_mode = ?2 WHERE id = ?1",
                    params![project, enum_text(mode)?],
                )?;
            }
            Change::SetTerminalHistory { project, lines } => {
                connection.execute(
                    "UPDATE projects SET terminal_history_lines = ?2 WHERE id = ?1",
                    params![project, lines],
                )?;
            }
            Change::SetWorktreePin {
                worktree,
                pinned_at,
            } => super::cleanup::set_pin(connection, worktree, *pinned_at)?,
            Change::SetCloseRecord { worktree, record } => {
                super::cleanup::set_close_record(connection, worktree, record)?;
            }
            Change::SetCleanupPass { project, pass } => {
                connection.execute(
                    "UPDATE projects SET cleanup_pass = ?2 WHERE id = ?1",
                    params![project, to_json(pass)?],
                )?;
            }
            Change::SetRoleSandbox(id, sandbox, at) => {
                connection.execute(
                    "UPDATE roles SET sandbox = ?2, sandbox_by = ?3, updated_at = ?4 WHERE id = ?1",
                    params![
                        id,
                        enum_text(sandbox.mode)?,
                        to_optional_json(sandbox.by.as_ref())?,
                        at
                    ],
                )?;
            }
            Change::SetRoleProfile(id, profile, at) => {
                put_profile(connection, id, *profile)?;
                connection.execute(
                    "UPDATE roles SET updated_at = ?2 WHERE id = ?1",
                    params![id, at],
                )?;
            }
            Change::SetChosenClient(terminal, client) => {
                connection.execute(
                    "UPDATE generations SET launch = json_set(launch, '$.chosen_client', ?2)
                     WHERE terminal_id = ?1
                       AND n = (SELECT max(n) FROM generations
                                WHERE terminal_id = ?1 AND launch IS NOT NULL)",
                    params![terminal, client.map(enum_text).transpose()?],
                )?;
            }
            Change::PutClaudeLaunch(launch) => launch.write(connection)?,
            Change::PutAdapterState(terminal, state) => {
                super::claude::put_adapter_state(connection, terminal, state)?;
            }
            Change::PutHandover(record) => {
                super::handovers::put_handover(connection, record)?;
                if record.op_id != record.id || record.to_generation.is_some() {
                    super::gate_continuations::settle(
                        connection,
                        &record.terminal_id,
                        record.from_generation,
                        "pending",
                    )?;
                }
                super::pick::follow_handover(connection, record)?;
            }
            Change::PutMove(record) => {
                super::moves::put_move(connection, record)?;
                if record.op_id.is_some() {
                    super::gate_continuations::settle(
                        connection,
                        &record.terminal_id,
                        record.generation,
                        "pending",
                    )?;
                }
                super::pick::follow_move(connection, record)?;
            }
            Change::PutDeparture(departure) => super::moves::put_departure(connection, departure)?,
            Change::PutRecovery(write) => super::recovery::put(connection, write)?,
            Change::RecoveryDrain {
                terminal,
                generation,
                at,
                at_limit,
            } => super::recovery::put_drain(connection, terminal, *generation, *at, *at_limit)?,
            Change::RecoveryLimit {
                terminal,
                generation,
                resets_at,
                at,
            } => {
                super::recovery::put_limit_mark(connection, terminal, *generation, *resets_at, *at)?
            }
        }
    }
    Ok(())
}

pub(super) fn role_profile(
    connection: &Connection,
    role: &str,
) -> Result<Option<RoleProfile>, StoreError> {
    let profile = read_one(
        connection,
        "SELECT answer_language, permission FROM role_profiles WHERE role_id = ?1",
        [role],
        |row| {
            Ok(RoleProfile {
                answer_language: optional_text(row, "answer_language")?,
                permission: from_string(row.get("permission")?)?,
            })
        },
    )?;
    Ok(profile.and_then(RoleProfile::kept))
}

/// A role that asks for nothing has no row, as before it was ever asked.
pub(super) fn put_profile(
    connection: &Connection,
    role: &str,
    profile: RoleProfile,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO role_profiles (role_id, answer_language, permission) VALUES (?1, ?2, ?3)
         ON CONFLICT(role_id) DO UPDATE SET
           answer_language = excluded.answer_language, permission = excluded.permission",
        params![
            role,
            optional_enum_text(profile.answer_language)?,
            enum_text(profile.permission)?
        ],
    )?;
    connection.execute(
        "DELETE FROM role_profiles
         WHERE role_id = ?1 AND answer_language IS NULL AND permission = 'default'",
        [role],
    )?;
    Ok(())
}

fn role(row: &Row<'_>) -> Result<AdapterRole, StoreError> {
    use crate::supervisor::timestamp;
    let key: String = row.get("key")?;
    let set = optional_text(row, "seat")?.unwrap_or_else(|| ControlSet::for_owner_key(&key));
    Ok(AdapterRole {
        refused_starts: Vec::new(),
        local: optional_json(row, "local")?,
        sandbox: Some(from_text(row, "sandbox")?),
        sandbox_by: optional_json(row, "sandbox_by")?,
        profile: None,
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        key,
        title: row.get("title")?,
        legacy_title: row.get("legacy_title")?,
        client: from_text(row, "client")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        worktree_id: row.get("worktree_id")?,
        terminal_id: row.get("terminal_id")?,
        session: optional_json(row, "session")?,
        history: from_json(row, "history")?,
        state: from_text(row, "state")?,
        usage: None,
        created_at: timestamp(row.get("created_at")?),
        updated_at: timestamp(row.get("updated_at")?),
        removed_at: row.get::<_, Option<i64>>("removed_at")?.map(timestamp),
        standing: optional_json(row, "standing")?,
        first_prompt_set: row.get::<_, Option<String>>("first_prompt")?.map(|_| true),
        handover: None,
        control: Some(ControlRole {
            set,
            started_by: from_json::<ControlStartedBy>(row, "started_by")?,
            keep: optional_json(row, "keep")?,
            launch: None,
            idle_compaction: row.get("idle_compaction")?,
            restart_path: row.get("restart_path")?,
            corrections_path: row.get("corrections_path")?,
            compaction: None,
            chosen_client: None,
            runs_after_hand_in: false,
        }),
        recovery: None,
        unread_mail: false,
        unread_mail_count: None,
    })
}

pub(super) fn read_one<T>(
    connection: &Connection,
    sql: &str,
    params: impl Params,
    decode: impl FnOnce(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Option<T>, StoreError> {
    let mut statement = connection.prepare(sql)?;
    statement.query(params)?.next()?.map(decode).transpose()
}

pub(super) fn read_many<T>(
    connection: &Connection,
    sql: &str,
    params: impl Params,
    decode: impl FnMut(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    connection
        .prepare(sql)?
        .query_and_then(params, decode)?
        .collect()
}

pub(super) fn from_json<T: DeserializeOwned>(row: &Row<'_>, column: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_str(
        row.get_ref(column)?
            .as_str()
            .map_err(|_| StoreError::InvalidData("expected a JSON text column"))?,
    )?)
}

pub(super) fn optional_json<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &str,
) -> Result<Option<T>, StoreError> {
    row.get::<_, Option<String>>(column)?
        .map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub(super) fn to_json<T: Serialize>(value: &T) -> Result<String, StoreError> {
    Ok(serde_json::to_string(value)?)
}

pub(super) fn to_optional_json<T: Serialize>(
    value: Option<&T>,
) -> Result<Option<String>, StoreError> {
    value.map(to_json).transpose()
}

pub(super) fn from_text<T: DeserializeOwned>(row: &Row<'_>, column: &str) -> Result<T, StoreError> {
    from_string(row.get(column)?)
}

pub(super) fn optional_text<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &str,
) -> Result<Option<T>, StoreError> {
    row.get::<_, Option<String>>(column)?
        .map(from_string)
        .transpose()
}

fn from_string<T: DeserializeOwned>(value: String) -> Result<T, StoreError> {
    Ok(T::deserialize(serde_json::Value::String(value))?)
}

pub(super) fn enum_text(value: impl Serialize) -> Result<String, StoreError> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(value) => Ok(value),
        _ => Err(StoreError::InvalidData(
            "expected an enum with a text representation",
        )),
    }
}

pub(super) fn optional_enum_text(
    value: Option<impl Serialize>,
) -> Result<Option<String>, StoreError> {
    value.map(enum_text).transpose()
}

fn optional_uuid(row: &Row<'_>, column: &str) -> Result<Option<Uuid>, StoreError> {
    row.get::<_, Option<String>>(column)?
        .map(|value| super::operations::parse_uuid(&value))
        .transpose()
}

pub(super) fn sqlite_integer(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::InvalidData("value exceeds SQLite integer range"))
}

pub(super) fn unsigned(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::InvalidData("negative value in an unsigned field"))
}

fn project(row: &Row<'_>) -> Result<ProjectRecord, StoreError> {
    Ok(ProjectRecord {
        id: row.get("id")?,
        key: row.get("key")?,
        name: row.get("name")?,
        path: row.get("path")?,
        canonical_path: from_text(row, "canonical_path")?,
        file_id: from_text(row, "file_id")?,
        common_dir: from_text(row, "common_dir")?,
        common_dir_file_id: from_text(row, "common_dir_file_id")?,
        default_branch: row.get("default_branch")?,
        state: from_text(row, "state")?,
        origin: from_json(row, "origin")?,
        added_at: row.get("added_at")?,
        updated_at: row.get("updated_at")?,
        removed_at: row.get("removed_at")?,
    })
}

fn worktree(row: &Row<'_>) -> Result<WorktreeRecord, StoreError> {
    Ok(WorktreeRecord {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        path: row.get("path")?,
        canonical_path: optional_text(row, "canonical_path")?,
        file_id: optional_text(row, "file_id")?,
        admin_dir: optional_text(row, "admin_dir")?,
        location: from_text(row, "location")?,
        origin: from_text(row, "origin")?,
        task: row.get("task")?,
        branch: row.get("branch")?,
        head: row.get("head")?,
        base_commit: row.get("base_commit")?,
        state: from_text(row, "state")?,
        prior_state: optional_text(row, "prior_state")?,
        locked: if row.get("locked")? {
            Some(Lock {
                reason: row.get("locked_reason")?,
            })
        } else {
            None
        },
        prunable_reason: row.get("prunable_reason")?,
        path_issue: optional_text(row, "path_issue")?,
        failure: optional_json(row, "failure")?,
        created_op: optional_uuid(row, "created_op")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        seen_at: row.get("seen_at")?,
    })
}

fn terminal(row: &Row<'_>) -> Result<TerminalRecord, StoreError> {
    Ok(TerminalRecord {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        worktree_id: row.get("worktree_id")?,
        cwd: row.get("cwd")?,
        cwd_canonical: from_text(row, "cwd_canonical")?,
        shell: super::Shell {
            program: row.get("shell_program")?,
            args: from_json(row, "shell_args")?,
        },
        env_names: from_json(row, "env_names")?,
        title_user: row.get("title_user")?,
        size: super::Size {
            cols: row.get("cols")?,
            rows: row.get("rows")?,
        },
        state: from_text(row, "state")?,
        generation: unsigned(row.get("generation")?)?,
        position: unsigned(row.get("position")?)?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        closed_at: row.get("closed_at")?,
    })
}

pub(super) fn generation(row: &Row<'_>) -> Result<GenerationRecord, StoreError> {
    Ok(GenerationRecord {
        terminal_id: row.get("terminal_id")?,
        n: unsigned(row.get("n")?)?,
        op_id: optional_uuid(row, "op_id")?,
        state: from_text(row, "state")?,
        boot: BootId::parse(
            row.get_ref("boot")?
                .as_str()
                .map_err(|_| StoreError::InvalidData("expected a boot identity"))?,
        ),
        process: optional_json(row, "process")?,
        tree: optional_json(row, "tree")?,
        unit_kind: from_text(row, "unit_kind")?,
        cwd_canonical: from_text(row, "cwd_canonical")?,
        core_instance: row.get("core_instance")?,
        started_at: row.get("started_at")?,
        ended_at: row.get("ended_at")?,
        end_reason: optional_text(row, "end_reason")?,
        exit_status: optional_json(row, "exit_status")?,
        forced: row.get("forced")?,
        final_seq: row
            .get::<_, Option<i64>>("final_seq")?
            .map(unsigned)
            .transpose()?,
        survivors: from_text(row, "survivors")?,
    })
}

// Keep insert-only identity separate from fields that can change. REPLACE
// would delete the old row and run the foreign key actions on its dependents.
macro_rules! upsert {
    ($connection:expr, $table:ident, [$($key:ident: $key_value:expr),+],
        [$($insert:ident: $insert_value:expr),*], {$($field:ident: $value:expr),+ $(,)?}) => {{
        static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| concat!(
            "INSERT INTO ", stringify!($table), "(",
            $(stringify!($key), ",",)+
            $(stringify!($insert), ",",)*
            $(stringify!($field), ",",)+
            ") VALUES (",
            $(":", stringify!($key), ",",)+
            $(":", stringify!($insert), ",",)*
            $(":", stringify!($field), ",",)+
            ") ON CONFLICT(",
            $(stringify!($key), ",",)+
            ") DO UPDATE SET ",
            $(stringify!($field), "=excluded.", stringify!($field), ",",)+
            ";"
        ).replace(",)", ")").replace(",;", ""));
        let parameters: &[(&str, &dyn ToSql)] = &[
            $((concat!(":", stringify!($key)), &$key_value),)+
            $((concat!(":", stringify!($insert)), &$insert_value),)*
            $((concat!(":", stringify!($field)), &$value),)+
        ];
        $connection.execute(SQL.as_str(), parameters)?;
        Ok(())
    }};
}

fn put_project(connection: &Connection, record: &ProjectRecord) -> Result<(), StoreError> {
    let agent_mode = if record.origin.sandbox().is_some() {
        "team"
    } else {
        "single"
    };
    upsert!(connection, projects, [id: record.id], [agent_mode: agent_mode], {
        key: record.key,
        name: record.name,
        path: record.path,
        canonical_path: record.canonical_path.as_str(),
        file_id: record.file_id.as_str(),
        common_dir: record.common_dir.as_str(),
        common_dir_file_id: record.common_dir_file_id.as_str(),
        default_branch: record.default_branch,
        state: enum_text(record.state)?,
        origin: to_json(&record.origin)?,
        added_at: record.added_at,
        updated_at: record.updated_at,
        removed_at: record.removed_at,
    })
}

fn put_worktree(connection: &Connection, record: &WorktreeRecord) -> Result<(), StoreError> {
    upsert!(connection, worktrees, [id: record.id], [created_op: record.created_op.map(|id| id.to_string())], {
        project_id: record.project_id,
        path: record.path,
        canonical_path: record.canonical_path.as_ref().map(super::CanonicalPath::as_str),
        file_id: record.file_id.as_ref().map(FileId::as_str),
        admin_dir: record.admin_dir.as_ref().map(super::CanonicalPath::as_str),
        location: enum_text(record.location)?,
        origin: enum_text(record.origin)?,
        task: record.task,
        branch: record.branch,
        head: record.head,
        base_commit: record.base_commit,
        state: enum_text(record.state)?,
        prior_state: optional_enum_text(record.prior_state)?,
        locked: record.locked.is_some(),
        locked_reason: record.locked.as_ref().and_then(|lock| lock.reason.as_deref()),
        prunable_reason: record.prunable_reason,
        path_issue: optional_enum_text(record.path_issue)?,
        failure: to_optional_json(record.failure.as_ref())?,
        created_at: record.created_at,
        updated_at: record.updated_at,
        seen_at: record.seen_at,
    })
}

fn put_terminal(connection: &Connection, record: &TerminalRecord) -> Result<(), StoreError> {
    use crate::wire::terminals::State;
    let state = enum_text(record.state)?;
    let ended = matches!(record.state, State::Exited | State::Lost)
        && read_one(
            connection,
            "SELECT state FROM terminals WHERE id = ?1",
            [&record.id],
            |row| Ok(row.get::<_, String>("state")?),
        )?
        .as_deref()
            != Some(state.as_str());
    let written: Result<(), StoreError> = upsert!(connection, terminals, [id: record.id], [], {
        project_id: record.project_id,
        worktree_id: record.worktree_id,
        cwd: record.cwd,
        cwd_canonical: record.cwd_canonical.as_str(),
        shell_program: record.shell.program,
        shell_args: to_json(&record.shell.args)?,
        env_names: to_json(&record.env_names)?,
        title_user: record.title_user,
        cols: record.size.cols,
        rows: record.size.rows,
        state: enum_text(record.state)?,
        generation: sqlite_integer(record.generation)?,
        position: sqlite_integer(record.position)?,
        created_at: record.created_at,
        updated_at: record.updated_at,
        closed_at: record.closed_at,
    });
    written?;
    // The end of a session, its next start and a close answer a blocked move. An ended tab
    // written again, as a rename does, keeps the block it waits with (waiting.md 1).
    if ended || matches!(record.state, State::Closed | State::Starting) {
        connection.execute(
            "UPDATE account_move_blocks SET cleared_at = ?2 WHERE terminal_id = ?1 AND cleared_at IS NULL
             AND (?3 OR NOT EXISTS (SELECT 1 FROM account_moves WHERE terminal_id = ?1 AND finished_at IS NULL))",
            params![record.id, record.updated_at, record.state == State::Closed],
        )?;
    }
    Ok(())
}

fn put_generation(connection: &Connection, record: &GenerationRecord) -> Result<(), StoreError> {
    upsert!(connection, generations, [terminal_id: record.terminal_id, n: sqlite_integer(record.n)?], [op_id: record.op_id.map(|id| id.to_string())], {
        state: enum_text(record.state)?,
        boot: record.boot.as_str(),
        process: to_optional_json(record.process.as_ref())?,
        tree: to_optional_json(record.tree.as_ref())?,
        unit_kind: enum_text(record.unit_kind)?,
        cwd_canonical: record.cwd_canonical.as_str(),
        core_instance: record.core_instance,
        started_at: record.started_at,
        ended_at: record.ended_at,
        end_reason: optional_enum_text(record.end_reason)?,
        exit_status: to_optional_json(record.exit_status.as_ref())?,
        forced: record.forced,
        final_seq: record.final_seq.map(sqlite_integer).transpose()?,
        survivors: enum_text(record.survivors)?,
    })
}
