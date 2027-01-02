//! Turn a plain tab's observed client session into a managed role generation.

use super::*;
use crate::{
    pty::hand_session::adoption::{ObservedAgent, PlainAgent, RecentTranscript},
    wire::{
        common::PrincipalKind,
        terminals::{AdoptionPreview, AdoptionQuery},
    },
};

pub(super) fn validate(args: &StartArgs, principal: &Principal) -> Result<()> {
    let Some(source) = &args.resume_from_session else {
        return Ok(());
    };
    owner_only(principal, "agent.start")?;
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

fn owner_only(principal: &Principal, op: &str) -> Result<()> {
    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Ok(());
    }
    Err(error(
        ErrorCode::PermissionDenied,
        "Only the owner may convert a plain terminal into a role",
        false,
        json!({"op": op, "reason": "owner_only"}),
    ))
}

pub(super) struct Source {
    pub row: TerminalRecord,
    pub cwd: Cwd,
    pub binding: Option<AdapterSession>,
    pub account_id: String,
    agent: ObservedAgent,
    transcript: Option<RecentTranscript>,
}

pub(super) struct Scan<'a> {
    terminal_id: &'a str,
    generation: u64,
    observed: Result<(ObservedAgent, std::io::Result<Vec<RecentTranscript>>)>,
}

impl<'a> Scan<'a> {
    pub(super) fn read(
        manager: &Manager,
        service: &Service,
        terminal_id: &'a str,
        generation: u64,
    ) -> Self {
        let observed = (|| {
            if ade_platform::host_os() == ade_platform::HostOs::Windows {
                return Err(not_resumable("adoption_windows"));
            }
            let session = manager
                .get(terminal_id)
                .ok_or_else(|| not_resumable("adoption_foreground_unavailable"))?;
            let process = session.running().ok_or_else(stale)?;
            expect_generation(process.generation, Some(generation))?;
            let agent = PlainAgent::read(&process)
                .or_else(|| {
                    crate::pty::hand_session::refresh_for_adoption(service, &session, &process);
                    PlainAgent::read(&process)
                })
                .ok_or_else(|| not_resumable("adoption_foreground_unavailable"))?;
            let transcripts = agent.transcripts();
            Ok((agent, transcripts))
        })();
        Self {
            terminal_id,
            generation,
            observed,
        }
    }
}

fn stale() -> Failure {
    not_resumable("adoption_source_changed")
}

fn foreground(session: &Session, generation: u64) -> Result<ObservedAgent> {
    let process = session.running().ok_or_else(stale)?;
    expect_generation(process.generation, Some(generation))?;
    PlainAgent::read(&process).ok_or_else(|| not_resumable("adoption_foreground_unavailable"))
}

fn checkout(service: &Service, store: &Store, project: &str, cwd: &Cwd) -> Result<Location> {
    let reason = || not_resumable("adoption_checkout_root");
    let location = role_location(service, store, project, cwd).map_err(|failure| {
        if matches!(
            failure.code,
            ErrorCode::InvalidArgument | ErrorCode::CwdInvalid
        ) {
            reason()
        } else {
            failure
        }
    })?;
    location
        .checkout_root
        .then_some(location)
        .ok_or_else(reason)
}

pub(super) fn check_plan(store: &Store, project: &str, account: &str) -> Result<()> {
    if let Some(plan) = super::super::managed_plan::read(store, project)?
        && crate::accounts::gate::managed::entry(&plan.plan, account).is_none()
    {
        return Err(not_resumable("adoption_account_outside_plan"));
    }
    Ok(())
}

fn require_expected(
    observed: (AccountClient, Option<&str>),
    expected: (AccountClient, Option<&str>),
) -> Result<()> {
    if observed == expected {
        Ok(())
    } else {
        Err(stale())
    }
}

impl Source {
    pub(super) fn read(
        manager: &Manager,
        service: &Service,
        store: &Store,
        project: &str,
        scan: Scan<'_>,
        terminal_argument: &str,
    ) -> Result<Self> {
        let row = terminal(store, scan.terminal_id)?;
        if row.project_id.as_deref() != Some(project) {
            return Err(invalid(terminal_argument));
        }
        expect_generation(row.generation, Some(scan.generation))?;
        Self::capture(manager, service, store, project, row, scan)
    }

    fn capture(
        manager: &Manager,
        service: &Service,
        store: &Store,
        project: &str,
        row: TerminalRecord,
        scan: Scan<'_>,
    ) -> Result<Self> {
        if row.state != State::Running || store.role_id(&row.id).map_err(store_failure)?.is_some() {
            return Err(stale());
        }
        let session = manager
            .get(&row.id)
            .ok_or_else(|| not_resumable("adoption_foreground_unavailable"))?;
        let (agent, transcripts) = scan.observed?;
        if foreground(&session, row.generation)? != agent {
            return Err(stale());
        }
        let account_id = agent
            .account(store)
            .map_err(store_failure)?
            .ok_or_else(|| not_resumable("adoption_account_unknown"))?;
        let cwd = Cwd::Path {
            path: agent
                .foreground
                .cwd
                .to_str()
                .ok_or_else(|| not_resumable("adoption_checkout_root"))?
                .to_owned(),
        };
        checkout(service, store, project, &cwd)?;
        check_plan(store, project, &account_id)?;
        let transcripts =
            transcripts.map_err(|_| not_resumable("adoption_transcript_unavailable"))?;
        let transcript = if transcripts.is_empty() {
            None
        } else {
            let owned = store
                .role_session_ids(agent.client)
                .map_err(store_failure)?;
            RecentTranscript::latest_unowned(transcripts, &owned)
        };
        let binding = transcript
            .as_ref()
            .map(|transcript| {
                if manager.other_plain_session(
                    &row.id,
                    service.platform.paths.home(),
                    &agent,
                    transcript,
                ) {
                    return Err(not_resumable("adoption_session_ambiguous"));
                }
                // The new generation still has to prove its own binding.
                Ok(AdapterSession {
                    client: agent.client,
                    id: Some(transcript.file.id.clone()),
                    bound_by: None,
                    verification: AdapterVerification::Verified,
                    resumable: true,
                    bound_at: None,
                })
            })
            .transpose()?;
        if foreground(&session, row.generation)? != agent
            || agent.account(store).map_err(store_failure)?.as_deref() != Some(account_id.as_str())
        {
            return Err(stale());
        }
        Ok(Self {
            row,
            cwd,
            binding,
            account_id,
            agent,
            transcript,
        })
    }

    pub(super) fn preferences(&self) -> (Option<String>, Option<String>) {
        self.transcript
            .as_ref()
            .map_or((None, None), |file| self.agent.preferences(file))
    }

    fn session_id(&self) -> Option<&str> {
        self.binding
            .as_ref()
            .and_then(|binding| binding.id.as_deref())
    }

    pub(super) fn expect(&self, client: AccountClient, id: Option<&str>) -> Result<()> {
        require_expected((self.agent.client, self.session_id()), (client, id))
    }

    fn recheck(
        &self,
        manager: &Manager,
        service: &Service,
        store: &Store,
        launch: &RoleLaunch,
        scan: Scan<'_>,
    ) -> Result<()> {
        let row = terminal(store, &self.row.id)?;
        expect_generation(row.generation, Some(self.row.generation))?;
        let project = &launch.role.project_id;
        let current = Self::capture(manager, service, store, project, row, scan)?;
        current.expect(self.agent.client, self.session_id())?;
        let location = checkout(service, store, project, &current.cwd)?;
        if current.agent != self.agent
            || current.account_id != self.account_id
            || location.cwd != launch.row.cwd_canonical
            || location.worktree != launch.row.worktree_id
        {
            return Err(stale());
        }
        if let Some(binding) = &self.binding {
            check_lease(store, &launch.role, &current.row, binding, false)?;
        }
        Ok(())
    }
}

pub(super) fn check_unowned(store: &Store, binding: &AdapterSession) -> Result<()> {
    let id = binding.id.as_deref().ok_or_else(internal)?;
    if store
        .role_session_ids(binding.client)
        .map_err(crate::store::dispatch_journal::at!())?
        .contains(id)
    {
        return Err(not_resumable("lease_held"));
    }
    Ok(())
}

impl Manager {
    pub(crate) fn adoption_preview(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        project: Option<&str>,
        query: &AdoptionQuery,
    ) -> Result<AdoptionPreview> {
        owner_only(principal, "terminal.list")?;
        let project = project.ok_or_else(|| invalid("/args/project_id"))?;
        let scan = Scan::read(self, service, &query.terminal_id, query.expect_generation);
        let store = store.lock().expect("store poisoned");
        if role_project_record(&store, project)?.origin == ProjectOrigin::Sandbox {
            return Err(invalid("/args/adoption"));
        }
        let source = Source::read(
            self,
            service,
            &store,
            project,
            scan,
            "/args/adoption/terminal_id",
        )?;
        let session_id = source.session_id().map(str::to_owned);
        Ok(AdoptionPreview {
            client: source.agent.client,
            account_id: source.account_id,
            session_id,
        })
    }

    pub(super) fn adopt_session(
        &self,
        (service, store): (&Arc<Service>, &SharedStore),
        receipt: &Receipt,
        session: &Arc<Session>,
        (mut launch, turn): (RoleLaunch, crate::git::RepositoryTurn<'_>),
        source: Source,
    ) -> Result<JsonObject> {
        launch.adopting = true;
        if let Some(id) = source.session_id() {
            if launch.role.client == AccountClient::Codex
                && !launch.plan.generation.codex_scoped_hooks
            {
                return Err(not_resumable("adoption_hooks_unavailable"));
            }
            launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
            launch.plan.recorded["session_id"] = json!(id);
        }
        let receipt = role_receipt(receipt, &launch.row, &launch.role, launch.task.clone());
        let progress = progress("stopping");
        let scan = Scan::read(self, service, &source.row.id, source.row.generation);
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
            let terms = approval.terms(service, &store, &launch.role, &launch.row)?;
            launch.preflight_replacement(
                service,
                &store,
                terms.subject.terms.sandbox.unwrap_or_default(),
            )?;
            let checked =
                service
                    .approvals
                    .check(service, &store, &approval.request, terms.clone())?;
            LaunchApproval::require_planned_account(&terms, launch.account.as_ref())?;
            source.recheck(self, service, &store, &launch, scan)?;
            if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(result);
            }
            service.approvals.consume(service, &checked);
            launch.approval.as_mut().ok_or_else(internal)?.checked = Some(checked);
            publish_receipt(service, &store, &receipt)?;
        }

        let result = (|| {
            {
                let store = store.lock().expect("store poisoned");
                if foreground(session, source.row.generation)? != source.agent
                    || source
                        .agent
                        .account(&store)
                        .map_err(store_failure)?
                        .as_deref()
                        != Some(source.account_id.as_str())
                {
                    return Err(stale());
                }
            }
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

#[cfg(test)]
mod tests;
