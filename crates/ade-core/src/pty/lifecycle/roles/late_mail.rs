//! Resume an untouched Claude Code generation once when its own wait cannot take queued mail.

use super::*;
use crate::{
    agents::waits::unread_letters,
    wire::{accounts::LimitVerdict, terminals::MailResumeRefusal},
};

#[derive(Default)]
pub(in crate::pty) struct Attempt {
    newest: Option<(u64, String)>,
    in_flight: bool,
}

struct Claim(Arc<Session>);

impl Drop for Claim {
    fn drop(&mut self) {
        self.0
            .late_mail
            .lock()
            .expect("late mailbox attempt poisoned")
            .in_flight = false;
    }
}

pub(super) struct Source {
    role: String,
    generation: u64,
    binding: AdapterSession,
    account: String,
    stops: u64,
    input: (u64, Option<i64>),
}

impl Source {
    fn policy(&self, service: &Service, store: &Store, role: &AdapterRole) -> Result<()> {
        refuse_paused(service, store, &role.project_id)?;
        super::super::handovers::refuse(store, &role.id)?;
        if store
            .account(&self.account)
            .map_err(store_failure)?
            .is_none()
        {
            return Err(crate::pty::rest::refused(false));
        }
        if let Some(plan) = managed_plan::read(store, &role.project_id)?
            && store
                .outside_plan(&plan.plan, &role.id, &self.account)
                .map_err(store_failure)?
        {
            return Err(crate::pty::rest::refused(false));
        }
        if store
            .person_stop(&role.id)
            .map_err(store_failure)?
            .is_some()
            || store
                .open_episode(&role.id)
                .map_err(store_failure)?
                .is_some()
            || store.has_unread_dispatch(&role.id).map_err(store_failure)?
            || store.has_queued_dispatch(&role.id).map_err(store_failure)?
        {
            return Err(crate::pty::rest::refused(false));
        }
        Ok(())
    }

    fn check_running(
        &self,
        manager: &Manager,
        service: &Service,
        store: &Store,
        (session, role, row): (&Session, &AdapterRole, &TerminalRecord),
    ) -> Result<Arc<Running>> {
        self.policy(service, store, role)?;
        let seen = read_mail::source_for(
            manager,
            service,
            store,
            role,
            row,
            (
                self.generation,
                self.binding.id.as_deref(),
                Some(&self.account),
            ),
        )?;
        let process = session
            .running()
            .filter(|process| process.generation == self.generation && row.id == session.id)
            .ok_or_else(|| crate::pty::rest::refused(false))?;
        let adapter = store
            .claude_generation(&row.id, self.generation)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if seen != Some(self.input)
            || session.stops() != self.stops
            || !untouched(&process, &adapter)
        {
            return Err(crate::pty::rest::refused(false));
        }
        Ok(process)
    }

    pub(super) fn check_admission(
        &self,
        service: &Service,
        store: &Store,
        session: &Session,
        planned_role: &AdapterRole,
    ) -> Result<()> {
        service.pty.check_stopping()?;
        self.check_stopped(store, session)?;
        let role = live_role(store, &self.role)?;
        let row = role_terminal(store, &role)?;
        let account = store
            .claude_account(&row.id, row.generation)
            .map_err(store_failure)?;
        if role.project_id != planned_role.project_id
            || role.client != AccountClient::ClaudeCode
            || !read_mail::eligible_role(&role)
            || row.id != session.id
            || row.generation != self.generation
            || session.stops() != self.stops
            || account.is_none_or(|binding| {
                binding.client != AccountClient::ClaudeCode || binding.account_id != self.account
            })
            || unread_letters(store, &role.id)
                .map_err(store_failure)?
                .is_empty()
        {
            return Err(crate::pty::rest::refused(false));
        }
        session.refuse_moving()?;
        self.policy(service, store, &role)?;
        if store
            .return_stop(&row.id, row.generation)
            .map_err(store_failure)?
            .is_some()
        {
            return Err(crate::pty::rest::refused(false));
        }
        Ok(())
    }

    fn check_stopped(&self, store: &Store, session: &Session) -> Result<()> {
        let gone = store
            .generation(&session.id, self.generation)
            .map_err(store_failure)?
            .is_some_and(|ended| {
                ended.state == GenerationState::Ended && ended.survivors == Survivors::None
            });
        let marked = store
            .claude_generation(&session.id, self.generation)
            .map_err(store_failure)?
            .is_some_and(|adapter| adapter.mail_resume_refusal.is_some());
        if !gone || !marked {
            return Err(not_resumable("source_not_settled"));
        }
        Ok(())
    }

    fn resume(
        self,
        service: &Arc<Service>,
        shared: &SharedStore,
        session: &Arc<Session>,
    ) -> Result<()> {
        let (role, row, project, location) = {
            let store = shared.lock().expect("store poisoned");
            let role = live_role(&store, &self.role)?;
            let row = role_terminal(&store, &role)?;
            self.check_running(&service.pty, service, &store, (session, &role, &row))?;
            let project = role_project_record(&store, &role.project_id)?;
            let location = role_location(service, &store, &role.project_id, &role_cwd(&row))?;
            (role, row, project, location)
        };
        let project_id = role.project_id.clone();
        let mut launch = plan_launch(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                managed: Some(false),
                account_id: Some(&self.account),
                registered_role: true,
                prompt: None,
                mail: LaunchMail::FirstPrompt,
                resume: Some(&self.binding),
                gated: true,
                gates_judged: true,
                limit_check: None,
                gates: Gates::StrictHandover,
                codex_rights: None,
            },
            None,
            None,
            None,
            None,
            None,
        )?;
        if launch.plan.generation.launch_mail.is_empty() {
            return Err(crate::pty::rest::refused(false));
        }
        let proof = read_mail::PayerProof::read(service, shared, &self.account, &mut launch)?;
        // A fresh current reading is enough. If room is unknown, the ordinary bounded limit
        // read can renew it after the subscription route has been proved.
        if service.start_verdict(&read_mail::payer_account(shared, &self.account)?)
            == LimitVerdict::Unknown
        {
            let _ = service.read_limits_for_start(&self.account);
        }
        #[cfg(test)]
        crate::pty::tests_hook::passes("late mailbox proof ready", &session.id);
        let manager = &service.pty;
        let operations = manager.project_role_operations(&project_id);
        let _replacing = {
            let _order = operations.lock().expect("role operations poisoned");
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            let process = {
                let store = shared.lock().expect("store poisoned");
                let role = live_role(&store, &self.role)?;
                let row = role_terminal(&store, &role)?;
                check_waiting_resume(service, &store, Some((&launch, &self.binding)))?;
                Self::check_location(service, &store, &row, &launch)?;
                Launching::read(
                    &store,
                    &role,
                    &row.id,
                    Some(&self.account),
                    AdapterSessionMode::Resume,
                )?
                .check(service, &store)?;
                launch.preflight_replacement(service, &store, launch.sandbox)?;
                proof.check_unattended(service, &store, &project_id, &launch.plan)?;
                let process =
                    self.check_running(manager, service, &store, (session, &role, &row))?;
                if !process.writer.stop_for_mail(self.input.0, self.input.1) {
                    return Err(crate::pty::rest::refused(false));
                }
                process
            };
            // Keep the tab eligible for window restore while its successor is pending.
            let replacing = session.replace_running(shared);
            manager.finalize_with(
                service,
                shared,
                session,
                process,
                (EndReason::Closed, None, manager.grace),
                EndWriter::Mail,
            )?;
            self.check_stopped(&shared.lock().expect("store poisoned"), session)?;
            replacing
        };
        #[cfg(test)]
        crate::pty::tests_hook::passes("late mailbox source stopped", &session.id);

        let _order = operations.lock().expect("role operations poisoned");
        let turn = repository_turn(service, shared, &project_id)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        {
            let store = shared.lock().expect("store poisoned");
            let role = live_role(&store, &self.role)?;
            let row = role_terminal(&store, &role)?;
            Self::check_location(service, &store, &row, &launch)?;
        }
        launch.saves_account = false;
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        launch.non_metered = true;
        launch.mail_payer = Some(proof);
        launch.mail_resume = Some(self);
        manager.launch_role(service, shared, None, session, (launch, turn), true)?;
        Ok(())
    }

    fn check_location(
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        launch: &RoleLaunch,
    ) -> Result<()> {
        let location = role_location(service, store, &launch.role.project_id, &role_cwd(row))?;
        if location.cwd != launch.row.cwd_canonical || location.worktree != launch.row.worktree_id {
            return Err(managed_plan::changed());
        }
        Ok(())
    }
}

fn untouched(process: &Running, adapter: &crate::claude::Generation) -> bool {
    adapter.binding.client == AccountClient::ClaudeCode
        && !crate::pty::open_wait::managed(adapter)
        && adapter.profile.current()
        && !adapter.prompt_passed()
        && !adapter.began_turn()
        && adapter.turn.end.is_none()
        && process.writer.owner_input().position == 0
}

fn refusal_reason(cause: &Failure) -> MailResumeRefusal {
    if cause.code == ErrorCode::MeteredTarget || managed_plan::is_payer_unanswered(cause) {
        return MailResumeRefusal::Payer;
    }
    match cause.details.get("reason").and_then(Value::as_str) {
        Some("billing_unverified") => MailResumeRefusal::Payer,
        Some(
            "vendor_limit_reached"
            | "vendor_limit_unknown"
            | "project_threshold_reached"
            | "mail_room_unconfirmed"
            | "ceiling_reached"
            | "ceiling_unknown"
            | "share_reached"
            | "share_unknown"
            | "overflow_maximum_exceeded"
            | "overflow_maximum_unknown",
        ) => MailResumeRefusal::Room,
        _ => MailResumeRefusal::Start,
    }
}

impl Manager {
    /// The monitor holds the lifecycle and store. The attempt takes its own locks off this pass.
    pub(in crate::pty) fn look_for_late_mail(
        &self,
        service: &Service,
        store: &Store,
        session: &Arc<Session>,
        process: &Running,
        adapter: &crate::claude::Generation,
    ) {
        if !untouched(process, adapter) {
            return;
        }
        let role_id = &adapter.binding.role_id;
        let (Some(core), Some(runtime), Some(shared)) = (
            service.self_weak.get().and_then(std::sync::Weak::upgrade),
            service.runtime_handle.get(),
            service.store_handle(),
        ) else {
            return;
        };
        let Ok(Some(role)) = store.role(role_id) else {
            return;
        };
        let Ok(row) = role_terminal(store, &role) else {
            return;
        };
        let Ok(binding) = verified_binding(&role) else {
            return;
        };
        let Ok(Some(account)) = store.claude_account(&row.id, adapter.generation) else {
            return;
        };
        let Ok(queued) = unread_letters(store, role_id) else {
            return;
        };
        let Some(letter) = queued.last() else { return };
        let source = Source {
            role: role.id.clone(),
            generation: adapter.generation,
            binding: binding.clone(),
            account: account.account_id,
            stops: session.stops(),
            input: (0, process.writer.last_write()),
        };
        {
            let attempt = session
                .late_mail
                .lock()
                .expect("late mailbox attempt poisoned");
            if attempt.in_flight
                || attempt.newest.as_ref().is_some_and(|(generation, tried)| {
                    *generation == source.generation && tried >= &letter.id
                })
            {
                return;
            }
        }
        if source
            .check_running(self, service, store, (session, &role, &row))
            .is_err()
        {
            return;
        }
        *session
            .late_mail
            .lock()
            .expect("late mailbox attempt poisoned") = Attempt {
            newest: Some((source.generation, letter.id.clone())),
            in_flight: true,
        };
        let claim = Claim(session.clone());
        let generation = source.generation;
        let session = session.clone();
        drop(runtime.spawn_blocking(move || {
            #[cfg(test)]
            crate::pty::tests_hook::passes("late mailbox attempt claimed", &session.id);
            let result = source.resume(&core, &shared, &session);
            {
                let db = shared.lock().expect("store poisoned");
                let stopped = result.is_err()
                    && db
                        .claude_generation(&session.id, generation)
                        .is_ok_and(|adapter| {
                            adapter.is_some_and(|state| state.mail_resume_refusal.is_some())
                        });
                if let Some(refusal) = result.as_ref().err().map(refusal_reason)
                    && stopped
                    && refusal != MailResumeRefusal::Start
                    && db
                        .set_mail_resume_refusal(&session.id, generation, refusal)
                        .is_err()
                {
                    core.trace("late_mail.refusal_write_failed");
                }
                drop(claim);
                if stopped
                    && let Ok(row) = terminal(&db, &session.id)
                    && matches!(row.state, State::Exited | State::Lost)
                    && core.pty.publish_updated(&core, &db, row).is_err()
                {
                    core.trace("late_mail.update_failed");
                }
            }
            #[cfg(test)]
            crate::pty::tests_hook::passes("late mailbox attempt finished", &session.id);
        }));
    }

    pub(in crate::pty) fn stopped_for_mail(
        &self,
        store: &Store,
        terminal: &crate::wire::terminals::Terminal,
        generations: &[GenerationRecord],
        adapter: &crate::claude::Generation,
    ) -> std::result::Result<Option<(i64, MailResumeRefusal)>, crate::store::StoreError> {
        for ended in generations
            .iter()
            .rev()
            .filter(|row| row.terminal_id == terminal.id && row.n <= terminal.generation)
        {
            let Some(at) = ended.ended_at else { break };
            let refusal = if ended.n == terminal.generation {
                adapter.mail_resume_refusal
            } else {
                store
                    .claude_generation(&terminal.id, ended.n)?
                    .and_then(|state| state.mail_resume_refusal)
            };
            if let Some(refusal) = refusal {
                let in_flight = self.get(&terminal.id).is_some_and(|session| {
                    let attempt = session
                        .late_mail
                        .lock()
                        .expect("late mailbox attempt poisoned");
                    attempt.in_flight
                        && attempt
                            .newest
                            .as_ref()
                            .is_some_and(|(generation, _)| *generation == ended.n)
                });
                return Ok((!in_flight).then_some((at, refusal)));
            }
            // A failed spawn can advance the tab's number without bringing the role back.
            if ended.process.is_some() {
                break;
            }
        }
        Ok(None)
    }
}
