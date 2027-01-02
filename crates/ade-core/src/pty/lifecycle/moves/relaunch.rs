//! Case B admits the relaunch receipt, waits if requested, and hands the
//! session to the shared move runner (handover.md 1.3).

use std::sync::MutexGuard;

use super::*;
use crate::{
    accounts::{claude_usage::PROOF_MS, departure::By},
    control::approvals::Request as ApprovalRequest,
    pty::lifecycle::roles::roles_approval::LaunchApproval,
    wire::{
        accounts::{LimitGateKind, ResolveArgs},
        agents::{AdapterRole, RelaunchArgs, RoleProfileInput},
    },
};

pub(in crate::pty::lifecycle) struct RelaunchSource {
    pub role: AdapterRole,
    pub row: TerminalRecord,
    pub binding: AdapterSession,
    pub account: String,
    pub person_stop_release: Option<String>,
}

/// The account a relaunch goes to, and what it leaves of the role's saved account.
pub(in crate::pty::lifecycle) struct RelaunchTarget<'a> {
    pub account: &'a str,
    /// The plan chose it. Without one the request or the person's choice names it.
    pub pick: Option<Arc<managed_plan::Pick>>,
    pub choice: managed_plan::route::Choice,
    pub saves: bool,
}

pub(super) struct Launch {
    pub receipt: Receipt,
    pub approval: Option<LaunchApproval>,
    pub person_stop_release: Option<String>,
    pub prompt: Option<String>,
    pub grace_ms: Option<u32>,
    model: Option<Option<String>>,
    effort: Option<Option<String>>,
    pub profile: Option<RoleProfileInput>,
    source_model: Option<String>,
    source_effort: Option<String>,
    pub lost: Vec<MoveLoss>,
    /// What the finished move writes about the role's saved account (accounts.md 3.4).
    pub saved: (managed_plan::route::Choice, bool),
    pick: Option<Arc<managed_plan::Pick>>,
    pub(super) requested_plan_resume: bool,
}

impl Launch {
    pub fn preferences(&self, role: &mut AdapterRole, rollback: bool) {
        if rollback {
            role.model.clone_from(&self.source_model);
            role.effort.clone_from(&self.source_effort);
        } else {
            if let Some(model) = &self.model {
                role.model.clone_from(model);
            }
            if let Some(effort) = &self.effort {
                role.effort.clone_from(effort);
            }
            role.patch_profile(self.profile);
        }
    }

    pub fn update(&self, store: &mut Store, record: &MoveRecord, changes: &[Change<'_>]) -> Step {
        let completion = record
            .failure
            .clone()
            .filter(|_| record.state == MoveState::Failed)
            .map(|mut failure| {
                failure
                    .details
                    .insert("move_id".into(), json!(record.move_id));
                if let Some(outcome) = record.outcome {
                    failure.details.insert("outcome".into(), json!(outcome));
                    failure.details.insert("lost".into(), json!(record.lost));
                }
                Completion::Failed(failure)
            });
        store
            .update_operation(
                self.receipt.request.op_id,
                &move_progress(record),
                completion.as_ref(),
                now(),
                changes,
            )
            .map_err(|cause| Exit::Failed(store_failure(cause)))
    }
}

pub(super) fn move_progress(record: &MoveRecord) -> OperationProgress {
    let state = serde_json::to_value(record.state).expect("move state");
    let mut progress = progress(state.as_str().expect("move state text"));
    progress.plan = Some(object(json!({"move_id": record.move_id})));
    progress
}

/// Release the writer if admission refuses the target, or if the move ends
/// without stopping the source. The hold belongs to the outgoing generation.
pub(super) struct InputHold(Arc<Running>);

impl InputHold {
    pub(super) fn new(process: Arc<Running>) -> Self {
        Self(process)
    }
}

impl Drop for InputHold {
    fn drop(&mut self) {
        self.0.writer.release_handover_hold();
    }
}

impl Manager {
    pub(in crate::pty::lifecycle) fn relaunch_move(
        &self,
        (service, store): (&Arc<Service>, &SharedStore),
        (receipt, args, approval_id): (&Receipt, &RelaunchArgs, Option<&str>),
        source: RelaunchSource,
        to: RelaunchTarget<'_>,
        order: MutexGuard<'_, ()>,
    ) -> Result<JsonObject> {
        let src = &source;
        let target = to.account;
        let picked = to.pick.as_ref().map(|pick| {
            let mut role = source.role.clone();
            pick.apply(&mut role);
            (role.model, role.effort)
        });
        let id = src
            .binding
            .id
            .as_deref()
            .ok_or_else(|| not_resumable("pending"))?;
        let session = self.session(&src.row)?;
        let phase = progress("waiting_idle");
        let mut launch = {
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            let mut db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*db)? {
                return Ok(result);
            }
            let current = terminal(&db, &src.row.id)?;
            expect_generation(current.generation, Some(src.row.generation))?;
            let generation = db
                .conversation_generation(
                    &src.row.id,
                    src.row.generation,
                    src.binding.client,
                    Some(id),
                )
                .map_err(store_failure)?;
            let adapter = db
                .claude_generation(&src.row.id, generation)
                .map_err(store_failure)?
                .ok_or_else(|| not_resumable("missing"))?;
            let target_row = db
                .account(target)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", target))?;
            if target_row.account.client != src.binding.client {
                return Err(invalid_argument("/args/account_id", "client_mismatch"));
            }
            match src.binding.client {
                AccountClient::Codex | AccountClient::OpenCode2 => {
                    return Err(unsupported("client_not_yet"));
                }
                AccountClient::Antigravity => return Err(unsupported("single_account")),
                _ => {}
            }
            if crate::accounts::plain_home(&target_row.account)
                || db
                    .account(&src.account)
                    .map_err(store_failure)?
                    .is_some_and(|row| crate::accounts::plain_home(&row.account))
            {
                return Err(unsupported("plain_home"));
            }
            refuse_running_move(&db, &src.role.id)?;
            refuse_moving(&session)?;
            match src.binding.client {
                AccountClient::QwenCode => {
                    shared_session(service, id)?;
                }
                _ => {
                    let home = service.account_home(&target_row).ok_or_else(internal)?;
                    carry::route(&adapter.home, &home, id).map_err(carry_failure)?;
                }
            }
            let location = role_location(service, &db, &src.role.project_id, &role_cwd(&src.row))?;
            let receipt = role_receipt(receipt, &src.row, &src.role, location.task);
            let prompt = match &args.prompt {
                Some(prompt) => Some(prompt.clone()),
                None => super::super::roles::read_dispatch_mail(&db, &src.role.id)?,
            };
            let mut launch = Launch {
                requested_plan_resume: to.pick.is_some()
                    && managed_plan::is_person(&receipt.request.principal),
                receipt,
                approval: None,
                person_stop_release: src.person_stop_release.clone(),
                prompt: prompt.clone(),
                grace_ms: args.grace_ms,
                model: picked
                    .as_ref()
                    .map(|(model, _)| model.clone())
                    .or_else(|| args.model.clone()),
                effort: picked
                    .as_ref()
                    .map(|(_, effort)| effort.clone())
                    .or_else(|| args.effort.clone()),
                profile: args.profile,
                source_model: adapter.binding.model.clone(),
                source_effort: adapter.binding.effort.clone(),
                lost: Vec::new(),
                saved: (to.choice, to.saves),
                pick: to.pick.clone(),
            };
            let mut role = src.role.clone();
            launch.preferences(&mut role, false);
            if launch.pick.is_none() && !managed_plan::is_person(&launch.receipt.request.principal)
            {
                managed_plan::Launching::read(
                    &db,
                    &role,
                    &src.row.id,
                    Some(target),
                    AdapterSessionMode::Resume,
                )?
                .check(service, &db)?;
            }
            let mut approval = LaunchApproval {
                request: ApprovalRequest::for_receipt(&launch.receipt.request, approval_id),
                principal: launch.receipt.request.principal.clone(),
                op: launch.receipt.request.op.clone(),
                sandbox_override: args.sandbox,
                selection: Some(ResolveArgs {
                    client: src.binding.client,
                    account_id: Some(target.into()),
                    role_id: Some(role.id.clone()),
                    project_id: Some(role.project_id.clone()),
                }),
                session: src.binding.id.clone(),
                // `ask_target` puts the question of a move.
                payer: managed_plan::route::PayerAsked::ELSEWHERE,
                unnamed: false,
                new_role: false,
                managed: crate::pty::managed::writes_in_dialogue(&adapter),
                prompt,
                same_maker: None,
                checked: None,
            };
            // An outside CLI approval cannot authorize a move onto a metered account.
            if approval.request.outside()
                && let Some(refusal) = crate::accounts::moves::metered_refusal(&target_row)
            {
                return Err(refusal);
            }
            let terms = approval.terms(service, &db, &role, &src.row)?;
            let _ = super::super::roles::person_stop::check_release(
                &db,
                &role,
                launch.person_stop_release.as_deref(),
            )?;
            let checked =
                service
                    .approvals
                    .check(service, &db, &approval.request, terms.clone())?;
            super::super::roles::sandbox_preflight(
                service,
                terms.subject.terms.sandbox.unwrap_or_default(),
                &db,
                src.row.worktree_id.as_deref(),
            )?;
            super::super::roles::sandbox_account_preflight(
                service,
                terms.subject.terms.sandbox.unwrap_or_default(),
                &db,
                src.binding.client,
                Some(target),
            )?;
            let decision =
                (to.pick.as_ref()).and_then(|pick| pick.admitted(None, src.row.generation + 1));
            let changes = managed_plan::history::changes(decision.as_ref());
            if let Some(result) = launch.receipt.admit(&mut db, &phase, &changes)? {
                return Ok(result);
            }
            service.approvals.consume(service, &checked);
            approval.checked = Some(checked);
            launch.approval = Some(approval);
            publish_receipt(service, &db, &launch.receipt)?;
            launch
        };
        drop(order);

        let receipt = Receipt {
            request: launch.receipt.request.clone(),
        };
        let request = Pending {
            service,
            store,
            source: src,
            target,
            session: &session,
        };
        let (record, limit_until, hold) =
            match request.admit(&mut launch, args.wait_ms.unwrap_or(0)) {
                Ok(admitted) => admitted,
                Err(mut failure) => {
                    failure.admitted = true;
                    let mut db = store.lock().expect("store poisoned");
                    settle(
                        &mut db,
                        &receipt,
                        &phase,
                        &Completion::Failed(wire_failure(failure.clone())),
                        &[],
                    )?;
                    publish_receipt(service, &db, &receipt)?;
                    return Err(failure);
                }
            };
        Run {
            service: service.clone(),
            store: store.clone(),
            session: session.clone(),
            // Choice is captured before routing can fill account_id on the person's behalf.
            copy_approved_by_press: to.choice == managed_plan::route::Choice::Person
                && args.account_id.as_ref() == Some(&record.to_account_id),
            returning_home: false,
            record,
            project: source.role.project_id,
            binding: source.binding,
            limit_until,
            spawned: None,
            stopped_source: false,
            _replacing: None,
            relaunch: Some(launch),
            automatic: None,
            plan_pick: to.pick,
            billing_shown: false,
            codex_rights: CodexRights::default(),
        }
        .drive_on_request(hold);
        receipt
            .check(&*store.lock().expect("store poisoned"))?
            .ok_or_else(internal)
    }
}

struct Pending<'a> {
    service: &'a Arc<Service>,
    store: &'a SharedStore,
    source: &'a RelaunchSource,
    target: &'a str,
    session: &'a Session,
}

/// What the wait does next, once it has let go of the locks.
enum Next {
    /// The agent is ready to be stopped, and the target has not been asked, or too long ago.
    Ask {
        stopped: bool,
    },
    Sleep(Duration),
}

impl Pending<'_> {
    fn admit(
        &self,
        launch: &mut Launch,
        wait_ms: u32,
    ) -> Result<(MoveRecord, Option<i64>, Option<InputHold>)> {
        let _pending = self.session.pending_stop();
        let deadline = Instant::now() + Duration::from_millis(wait_ms.into());
        let src = self.source;
        let operations = self
            .service
            .pty
            .project_role_operations(&src.role.project_id);
        // When the target last passed, and whether the agent had been stopped before the question.
        let mut asked: Option<(i64, bool)> = None;
        loop {
            self.service.pty.check_stopping()?;
            if self.service.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            let next = {
                let _order = operations.lock().expect("role operations poisoned");
                let _fence = self
                    .session
                    .lifecycle
                    .lock()
                    .expect("PTY lifecycle poisoned");
                let process = self.session.running();
                let fresh = asked.is_some_and(|(at, _)| (0..=PROOF_MS).contains(&(now() - at)));
                let (adapter, stopped) = {
                    let db = self.store.lock().expect("store poisoned");
                    let row = terminal(&db, &src.row.id)?;
                    ensure_open(&row)?;
                    let role = live_role(&db, &src.role.id)?;
                    super::super::handovers::refuse(&db, &role.id)?;
                    refuse_moving(self.session)?;
                    expect_generation(row.generation, Some(src.row.generation))?;
                    let binding = verified_binding(&role)?;
                    if binding.id != src.binding.id || binding.client != src.binding.client {
                        return Err(not_resumable("unverified"));
                    }
                    check_lease(&db, &role, &row, binding, true)?;
                    let mark = db
                        .recovery_mark(&row.id, row.generation)
                        .map_err(store_failure)?;
                    let stopped = mark.stop.is_some();
                    let release = super::super::roles::person_stop::check_release(
                        &db,
                        &role,
                        launch.person_stop_release.as_deref(),
                    );
                    let person_stopped = release
                        .as_ref()
                        .is_err_and(|cause| cause.code == ErrorCode::Conflict);
                    // A stop wins over a relaunch that was asking (accounts.md 5.4).
                    if stopped && asked.is_some_and(|(_, before)| !before)
                        || person_stopped && asked.is_some()
                    {
                        return Err(error(
                            ErrorCode::Interrupted,
                            "The relaunch was interrupted",
                            true,
                            json!({"phase": "waiting_idle"}),
                        ));
                    }
                    let _ = release?;
                    let adapter = db
                        .claude_generation(&row.id, row.generation)
                        .map_err(store_failure)?
                        .ok_or_else(internal)?;
                    (adapter, stopped)
                };
                // The agent keeps its input while the target is asked.
                let ready = process.as_ref().is_none_or(|process| {
                    let last_write = process.writer.last_write();
                    if wait_ms != 0 {
                        return crate::pty::rest::stands(&adapter, &process.writer, last_write)
                            && process.writer.check_handover_idle(last_write, fresh);
                    }
                    if fresh {
                        process.writer.hold_for_handover();
                    }
                    true
                });
                if ready && fresh {
                    return self.admit_ready(launch, &adapter, process.map(InputHold));
                }
                match process.filter(|_| !ready) {
                    None => Next::Ask { stopped },
                    Some(process) => {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            return Err(crate::pty::rest::not_idle(&adapter, &process.writer));
                        }
                        Next::Sleep(remaining)
                    }
                }
            };
            match next {
                Next::Sleep(remaining) => std::thread::sleep(remaining.min(MONITOR_INTERVAL)),
                Next::Ask { stopped } => {
                    self.ask_target(launch)?;
                    let before = asked.map_or(stopped, |(_, before)| before);
                    asked = Some((now(), before));
                }
            }
        }
    }

    fn target_request(&self, launch: &Launch) -> Result<TargetRequest<'_>> {
        let src = self.source;
        let mut role = live_role(&self.store.lock().expect("store poisoned"), &src.role.id)?;
        launch.preferences(&mut role, false);
        Ok(TargetRequest {
            role_key: &src.role.id,
            source: &src.account,
            target: self.target,
            client: src.binding.client,
            cwd: src.row.cwd_canonical.as_path(),
            project: Some(&src.role.project_id),
            confirm_spend: false,
            billing: None,
            permission: role.permission(),
            by_hand: launch.pick.is_none()
                && managed_plan::is_person(&launch.receipt.request.principal),
            by_agent: managed_plan::route::asked_by_an_agent(&launch.receipt.request.principal),
        })
    }

    /// The whole rule of accounts.md 5.3. Its client can take a quarter of a minute to answer, so
    /// this is called with no lock held.
    fn ask_target(&self, launch: &Launch) -> Result<()> {
        let request = self.target_request(launch)?;
        let admitted = if launch.requested_plan_resume {
            self.service.check_plan_resume_target(&request, false)
        } else if launch.pick.is_some() {
            self.service.admit_managed_move_target(&request)
        } else {
            self.service.admit_move_target(&request)
        };
        admitted
            .map(|_| ())
            .map_err(|cause| managed_plan::route::unanswered(cause, self.target))
    }

    fn stopped_vendor_evidence(
        &self,
        db: &Store,
        adapter: &Generation,
        at: i64,
    ) -> Result<Option<(AccountMoveEvidence, Option<i64>)>> {
        let src = self.source;
        let Some(prompt) = adapter.vendor_prompt_at_stop.as_ref() else {
            return Ok(None);
        };
        if adapter.binding.client != AccountClient::ClaudeCode
            || !adapter.profile.current()
            || adapter.binding.client != src.binding.client
            || adapter.binding.session.verification != AdapterVerification::Verified
            || adapter.binding.session.id.as_deref() != Some(prompt.session_id.as_str())
            || src.binding.id.as_deref() != Some(prompt.session_id.as_str())
            || adapter.binding.state != AdapterState::Ended
            || adapter.ended_in != Some(AdapterState::AtLimit)
            || !adapter
                .binding
                .gate_stop
                .as_ref()
                .is_some_and(|stop| stop.gate == LimitGateKind::VendorLimit)
            || !parse_limit_timestamp(&prompt.resets_at).is_some_and(|reset| reset > at)
        {
            return Ok(None);
        }
        let Some(ended_at) = db
            .generation(&src.row.id, src.row.generation)
            .map_err(store_failure)?
            .filter(|record| {
                record.end_reason == Some(EndReason::Closed) && record.survivors == Survivors::None
            })
            .and_then(|record| record.ended_at)
        else {
            return Ok(None);
        };
        if !db
            .claude_account(&src.row.id, src.row.generation)
            .map_err(store_failure)?
            .is_some_and(|binding| binding.account_id == src.account)
            || self
                .service
                .reset_early(
                    db,
                    &src.role.id,
                    &src.account,
                    By::Hand {
                        since: Some(ended_at),
                    },
                )
                .map_err(store_failure)?
        {
            return Ok(None);
        }
        // The live prompt supplied this reset. A reading taken during the later move
        // could describe another window and must not extend the departure.
        Ok(Some(limit_prompt_evidence(
            Some(prompt.resets_at.clone()),
            None,
        )))
    }

    /// Called with the project and lifecycle locks, a target that passed `ask_target` and, for a
    /// running generation, the writer hold already in place.
    fn admit_ready(
        &self,
        launch: &mut Launch,
        adapter: &Generation,
        hold: Option<InputHold>,
    ) -> Result<(MoveRecord, Option<i64>, Option<InputHold>)> {
        let src = self.source;
        let request = self.target_request(launch)?;
        if launch.requested_plan_resume {
            self.service.check_plan_resume_target(&request, true)?;
        } else {
            self.service.recheck_move_target(&request)?;
        }
        if let Some(pick) = &launch.pick {
            pick.recheck(
                self.service,
                &self.store.lock().expect("store poisoned"),
                None,
            )?;
        }
        let mut db = self.store.lock().expect("store poisoned");
        let mut role = live_role(&db, &src.role.id)?;
        if let Some(approval) = &launch.approval {
            launch.preferences(&mut role, false);
            approval.recheck(self.service, &db, &role, &src.row)?;
        }
        let _ = super::super::roles::person_stop::check_release(
            &db,
            &role,
            launch.person_stop_release.as_deref(),
        )?;
        let at = now();
        let reading = db
            .account(&src.account)
            .map_err(store_failure)?
            .and_then(|row| row.account.limits);
        let last_write = hold.as_ref().and_then(|hold| hold.0.writer.last_write());
        let evidence = idle_at_limit(
            adapter,
            hold.is_some()
                && adapter.binding.session.id == src.binding.id
                && adapter.binding.session.verification == AdapterVerification::Verified,
            last_write,
            at,
        );
        // With `--print` the client has no wait of its own.
        let waits = matches!(evidence, Err("continuation_pending" | "limit_just_reached"))
            || evidence.is_ok() && may_wait(adapter, last_write);
        if waits && !crate::pty::managed::writes_in_dialogue(adapter) {
            launch.lost.push(MoveLoss::PendingContinuation);
        }
        if hold
            .as_ref()
            .is_some_and(|hold| hold.0.writer.line_stands() || hold.0.writer.unsettled())
        {
            launch.lost.push(MoveLoss::PromptInput);
        }
        let evidence = evidence
            .ok()
            .filter(|_| {
                hold.as_ref()
                    .is_some_and(|hold| hold.0.writer.check_handover_idle(last_write, false))
            })
            .map(|reset| limit_prompt_evidence(reset, reading));
        let evidence =
            if hold.is_none() && launch.saved == (managed_plan::route::Choice::Person, true) {
                self.stopped_vendor_evidence(&db, adapter, at)?
            } else {
                evidence
            };
        let (evidence, until) =
            evidence.map_or((None, None), |(evidence, until)| (Some(evidence), until));
        let record = MoveRecord {
            move_id: Uuid::now_v7().to_string(),
            op_id: Some(launch.receipt.request.op_id),
            terminal_id: src.row.id.clone(),
            role_key: src.role.id.clone(),
            has_role: true,
            generation: src.row.generation,
            client: src.binding.client,
            from_account_id: src.account.clone(),
            to_account_id: self.target.into(),
            trigger: MoveTrigger::Relaunch,
            evidence,
            vendor_session_id: src.binding.id.clone().ok_or_else(internal)?,
            state: MoveState::Stopping,
            outcome: None,
            lost: Vec::new(),
            carried: None,
            failure: None,
            created_at: at,
            updated_at: at,
            finished_at: None,
        };
        db.update_operation(
            launch.receipt.request.op_id,
            &move_progress(&record),
            None,
            at,
            &[Change::PutMove(&record)],
        )
        .map_err(store_failure)?;
        self.session.begin_move(&record.move_id);
        publish_move(self.service, &record, &src.row.project_id);
        let _ = publish_receipt(self.service, &db, &launch.receipt);
        Ok((record, until, hold))
    }
}

fn refuse_running_move(store: &Store, role_id: &str) -> Result<()> {
    if let Some(record) = store.running_move(role_id).map_err(store_failure)? {
        return Err(error(
            ErrorCode::MoveInProgress,
            "This role is already moving to another account",
            true,
            json!({"move_id": record.move_id}),
        ));
    }
    Ok(())
}
