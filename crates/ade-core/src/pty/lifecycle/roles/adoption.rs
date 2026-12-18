//! Turn a plain tab's observed client session into a managed role generation.

use super::*;
use crate::wire::{agents::ResumeFromSession, common::PrincipalKind, terminals::HandSession};

pub(super) fn validate(args: &StartArgs, principal: &Principal) -> Result<()> {
    let Some(source) = &args.resume_from_session else {
        return Ok(());
    };
    if !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Err(error(
            ErrorCode::PermissionDenied,
            "Only the owner may convert a plain terminal into a role",
            false,
            json!({"op": "agent.start", "reason": "owner_only"}),
        ));
    }
    if !source.confirm_stop {
        return Err(error(
            ErrorCode::NotIdle,
            "Confirm stopping the plain terminal before resuming it as a role",
            false,
            json!({"reason": "adoption_confirm_stop"}),
        ));
    }
    if args.cwd.is_some()
        || args.account_id.is_some()
        || args.model.is_some()
        || args.effort.is_some()
        || args.prompt.is_some()
        || args.size.is_some()
        || args.control.is_some()
        || args.task.is_some()
        || args.managed.is_some()
    {
        return Err(invalid("/args/resume_from_session"));
    }
    Ok(())
}

pub(super) struct Source {
    pub row: TerminalRecord,
    pub cwd: Cwd,
    pub binding: AdapterSession,
    pub facts: HandSession,
    pub account_id: String,
}

fn stale() -> Failure {
    not_resumable("adoption_source_changed")
}

fn observe(store: &Store, session: &Session, row: &TerminalRecord) -> Result<(HandSession, Cwd)> {
    if row.state != State::Running || store.role_id(&row.id).map_err(store_failure)?.is_some() {
        return Err(stale());
    }
    let process = session
        .running()
        .filter(|process| process.generation == row.generation)
        .ok_or_else(stale)?;
    let (facts, cwd) = crate::pty::hand_session::resume_candidate(store, &process)
        .ok_or_else(stale)?
        .map_err(store_failure)?;
    let path = cwd.to_str().ok_or_else(stale)?.to_owned();
    Ok((facts, Cwd::Path { path }))
}

impl Source {
    pub(super) fn read(
        manager: &Manager,
        store: &Store,
        args: &StartArgs,
        request: &ResumeFromSession,
    ) -> Result<Self> {
        let row = terminal(store, &request.terminal_id)?;
        if row.project_id.as_deref() != Some(args.project_id.as_str()) {
            return Err(invalid("/args/resume_from_session/terminal_id"));
        }
        expect_generation(row.generation, Some(request.expect_generation))?;
        let session = manager.get(&row.id).ok_or_else(stale)?;
        let (facts, cwd) = observe(store, &session, &row)?;
        if facts.client != Some(args.client)
            || facts.session_id.as_deref() != Some(request.session_id.as_str())
        {
            return Err(stale());
        }
        let account_id = facts
            .account_id
            .clone()
            .ok_or_else(|| not_resumable("adoption_account_unknown"))?;
        // The resume plan takes an evidence-backed source ID. The new
        // generation starts pending and still has to confirm its own binding.
        let binding = AdapterSession {
            client: args.client,
            id: facts.session_id.clone(),
            bound_by: None,
            verification: AdapterVerification::Verified,
            resumable: true,
            bound_at: None,
        };
        Ok(Self {
            row,
            cwd,
            binding,
            facts,
            account_id,
        })
    }

    fn recheck(
        &self,
        manager: &Manager,
        service: &Service,
        store: &Store,
        session: &Session,
        launch: &RoleLaunch,
    ) -> Result<()> {
        let row = terminal(store, &self.row.id)?;
        expect_generation(row.generation, Some(self.row.generation))?;
        let (facts, cwd) = observe(store, session, &row)?;
        let location = role_location(service, store, &launch.role.project_id, &cwd)?;
        if facts != self.facts
            || location.cwd != launch.row.cwd_canonical
            || location.worktree != launch.row.worktree_id
        {
            return Err(stale());
        }
        if manager.other_plain_session(&row.id, &facts) {
            return Err(not_resumable("adoption_session_ambiguous"));
        }
        check_lease(store, &launch.role, &row, &self.binding, false)
    }
}

impl Manager {
    pub(super) fn adopt_session(
        &self,
        (service, store): (&Arc<Service>, &SharedStore),
        receipt: &Receipt,
        session: &Arc<Session>,
        (mut launch, turn): (RoleLaunch, crate::git::RepositoryTurn<'_>),
        source: Source,
    ) -> Result<JsonObject> {
        if launch.role.client == AccountClient::Codex && !launch.plan.generation.codex_scoped_hooks
        {
            return Err(not_resumable("adoption_hooks_unavailable"));
        }
        launch.adopting = true;
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        launch.plan.recorded["session_id"] = json!(source.binding.id);
        let receipt = role_receipt(receipt, &launch.row, &launch.role, launch.task.clone());
        let progress = progress("stopping");
        {
            let mut store = store.lock().expect("store poisoned");
            if service.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            // Finish the checks that can refuse a launch while the old session
            // can still continue, including the normal account approval.
            store
                .prepare_claude_launch(&launch.row.id, &launch.plan)
                .map_err(store_failure)?;
            let approval = launch.approval.as_ref().ok_or_else(internal)?;
            let terms = approval.terms(&store, &launch.role, &launch.row)?;
            let checked =
                service
                    .approvals
                    .check(service, &store, &approval.request, terms.clone())?;
            LaunchApproval::require_planned_account(&terms, launch.account.as_ref())?;
            source.recheck(self, service, &store, session, &launch)?;
            if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(result);
            }
            service.approvals.consume(service, &checked);
            launch.approval.as_mut().ok_or_else(internal)?.checked = Some(checked);
            publish_receipt(service, &store, &receipt)?;
        }

        let result = (|| {
            self.stop_role_process(service, store, session, None, None)?;
            let old = store
                .lock()
                .expect("store poisoned")
                .generation(&source.row.id, source.row.generation)
                .map_err(store_failure)?
                .ok_or_else(internal)?;
            if old.ended_at.is_none() || old.survivors != Survivors::None {
                return Err(not_resumable("adoption_survivors"));
            }
            self.launch_role(
                service,
                store,
                Some(&receipt),
                session,
                (launch, turn),
                true,
            )
        })();
        finish_role_failure(service, store, &receipt, &progress, result)
    }
}
