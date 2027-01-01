//! The owner's mailbox press uses the ordinary relaunch, fenced before the source stops.

use super::*;
use crate::accounts::moves::{OwnRecoveryRoute, RouteFailure};
use crate::pty::input::WakeInput;

pub(super) fn check_request(receipt: &Receipt, args: &RelaunchArgs) -> Result<()> {
    let principal = &receipt.request.principal;
    if !is_person(principal) {
        return Err(crate::ipc::control::grants::denied(
            principal.set,
            "agent.relaunch",
            "owner_only",
        ));
    }
    if args.session != AdapterSessionMode::Resume
        || args.expect_account_id.is_none()
        || args.read_mail.as_deref().is_none_or(str::is_empty)
        || args.account_id.is_some()
        || args.client.is_some()
        || args.by_plan
        || args.local.is_some()
        || args.managed.is_some()
        || args.sandbox.is_some()
        || args.profile.is_some()
        || args.model.is_some()
        || args.effort.is_some()
        || args.prompt.is_some()
        || args.wait_ms.is_some()
        || args.grace_ms.is_some()
        || args.handover.is_some()
        || args.recovery_revision.is_some()
        || args.go_on.is_some()
    {
        return Err(invalid("/args/read_mail"));
    }
    Ok(())
}

pub(in crate::pty) fn terminal_client(client: AccountClient) -> bool {
    matches!(
        client,
        AccountClient::ClaudeCode | AccountClient::QwenCode | AccountClient::Antigravity
    )
}

pub(in crate::pty) fn eligible_role(role: &AdapterRole) -> bool {
    crate::agents::open_wait::keeps(role, false) && terminal_client(role.client)
}

pub(super) fn codex_role(role: &AdapterRole) -> bool {
    role.client == AccountClient::Codex
        && role
            .control
            .as_ref()
            .is_some_and(|control| matches!(control.set, ControlSet::Pm | ControlSet::Lead))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MailInput {
    Terminal((u64, Option<i64>)),
    Codex(WakeInput, Option<i64>),
}

pub(super) enum MailSource {
    Terminal,
    Codex,
    SilentCodex(i64),
}

/// The same live client must still own the session and must have no work or input to lose.
/// An inbox delivery or a newly opened wait settles the press on the original generation.
pub(super) fn source(
    manager: &Manager,
    service: &Service,
    store: &Store,
    receipt: &Receipt,
    args: &RelaunchArgs,
    role: &AdapterRole,
    row: &TerminalRecord,
) -> Result<Option<(u64, Option<i64>)>> {
    if !service.lan.fence.allows(&receipt.request.principal) {
        return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
    }
    let account = args.expect_account_id.as_deref();
    let Some(MailInput::Terminal(input)) = source_for(
        manager,
        service,
        store,
        role,
        row,
        (args.expect_generation, args.read_mail.as_deref(), account),
        MailSource::Terminal,
    )?
    else {
        return Ok(None);
    };
    let account = account.ok_or_else(internal)?;
    if let Some(plan) = super::super::managed_plan::read(store, &role.project_id)?
        && store
            .outside_plan(&plan.plan, &role.id, account)
            .map_err(store_failure)?
    {
        return Err(error(
            ErrorCode::AccountUnusable,
            "The selected account cannot start",
            false,
            json!({"account_id": account, "reason": "outside_plan"}),
        ));
    }
    Ok(Some(input))
}

pub(super) fn source_for(
    manager: &Manager,
    service: &Service,
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    (generation, session_id, account_id): (u64, Option<&str>, Option<&str>),
    source: MailSource,
) -> Result<Option<MailInput>> {
    expect_generation(row.generation, Some(generation))?;
    let codex = !matches!(source, MailSource::Terminal);
    let silent_at = match source {
        MailSource::SilentCodex(at) => Some(at),
        _ => None,
    };
    let live_binding = silent_at
        .is_none()
        .then(|| verified_binding(role))
        .transpose()?;
    let matches_binding = |binding: &AdapterSession| {
        binding.id.as_deref() == session_id && binding.client == role.client
    };
    if live_binding.is_some_and(|binding| !matches_binding(binding)) {
        return Err(not_resumable("session_mismatch"));
    }
    let account = store
        .claude_account(&row.id, row.generation)
        .map_err(store_failure)?;
    route::shown(
        account_id,
        account.as_ref().map(|held| held.account_id.as_str()),
    )?;
    let adapter = store
        .claude_generation(&row.id, row.generation)
        .map_err(store_failure)?
        .ok_or_else(|| not_resumable("unverified"))?;
    let eligible = if codex {
        codex_role(role)
    } else {
        eligible_role(role)
    };
    if !eligible || crate::pty::open_wait::managed(&adapter) {
        return Err(not_resumable("mail_client"));
    }
    let session = manager.session(row)?;
    let process = session
        .running()
        .filter(|process| process.generation == row.generation)
        .ok_or_else(|| crate::pty::rest::refused(false))?;
    if row.state != State::Running
        || manager.about_to_end(service, &session, &process)
        || process.keeps_stop()
        || store
            .person_stop(&role.id)
            .map_err(store_failure)?
            .is_some()
        || store
            .return_stop(&row.id, row.generation)
            .map_err(store_failure)?
            .is_some()
    {
        return Err(crate::pty::rest::refused(false));
    }
    super::super::handovers::refuse(store, &role.id)?;
    let binding = if let Some(at) = silent_at {
        crate::pty::unread::pristine_codex_mail(&process, &adapter, at)
            .filter(|binding| matches_binding(binding))
            .ok_or_else(|| crate::pty::rest::refused(false))?
    } else {
        live_binding.ok_or_else(internal)?
    };
    check_lease(store, role, row, binding, true)?;
    if crate::agents::waits::unread_letters(store, &role.id)
        .map_err(store_failure)?
        .is_empty()
        || service
            .mail
            .waits
            .takes_mail_now(&role.id, &row.id, row.generation)
    {
        return Ok(None);
    }
    if !codex && process.writer.line_stands() {
        return Err(crate::pty::rest::refused(true));
    }
    let last_write = process.writer.last_write();
    if process.writer.message_queued() || !process.writer.resting_since(last_write) {
        return Err(error(
            ErrorCode::NotIdle,
            "The terminal still has input waiting",
            true,
            json!({"reason": "queued_input"}),
        ));
    }
    if (silent_at.is_none()
        && (adapter.binding.state != AdapterState::WaitingInput
            || adapter.binding.session.id != binding.id
            || adapter.binding.session.verification != AdapterVerification::Verified))
        || (!codex && (!process.at_rest(&adapter, last_write) || !process.deaf(&adapter)))
        || process.managed_busy()
        || process.has_owed_observations()
        || process.work_since(service, &adapter, &row.id).is_some()
        || service.mail.waits.open_for_role(&role.id)
        || adapter.turn.has_wake_up()
        || store
            .role_waits_for_answer(&role.id)
            .map_err(store_failure)?
    {
        return Err(crate::pty::rest::refused(false));
    }
    if codex {
        let input = process
            .codex_mail_input(&adapter)
            .ok_or_else(|| crate::pty::rest::refused(true))?;
        if !adapter.profile.current()
            || (adapter.turn.end.is_none() && input.person != 0)
            || !crate::pty::return_stop::codex_between_turns(&adapter)
            || adapter.carried().is_some()
            // The process comparison starts at the first turn report. The silent source
            // already proves there has been no first turn, including a carried turn.
            || (silent_at.is_none()
                && !matches!(
                    process.left_by_turns(&[]),
                    crate::agents::turn_end::Left::Nothing
                ))
            || process.ownership_waits()
            || process.gate_pending.load(Ordering::Acquire)
        {
            return Err(crate::pty::rest::refused(false));
        }
        return Ok(Some(MailInput::Codex(
            input,
            adapter.turn.end.as_ref().map(|end| end.at),
        )));
    }
    Ok(Some(MailInput::Terminal((
        process.writer.owner_input().position,
        last_write,
    ))))
}

pub(super) fn settled(
    manager: &Manager,
    service: &Service,
    store: &mut Store,
    receipt: &Receipt,
    mut role: AdapterRole,
    row: TerminalRecord,
    admitted: bool,
) -> Result<JsonObject> {
    let receipt = role_receipt(receipt, &row, &role, None);
    let terminal = manager.load_view(service, store, row)?;
    manager.live_role_view(store, &mut role);
    let result = object(LaunchResult {
        role,
        terminal,
        handover: None,
        r#move: None,
        assignment_id: None,
        unread_dispatch_after_reset: None,
    });
    let progress = progress("relaunching");
    let completion = Completion::Succeeded(result.clone());
    if admitted {
        settle(store, &receipt, &progress, &completion, &[])?;
    } else if let Some(replay) = receipt.admit_completed(store, &progress, &[], &completion)? {
        return Ok(replay);
    }
    publish_receipt(service, store, &receipt)?;
    Ok(result)
}

pub(super) fn payer_account(store: &SharedStore, id: &str) -> Result<AccountRecord> {
    store
        .lock()
        .expect("store poisoned")
        .account(id)
        .map_err(store_failure)?
        .ok_or_else(|| not_found("account", id))
}

fn refuse_metered(account: &AccountRecord) -> Result<()> {
    // The pin supplies Antigravity's evidence. A known key or possible overage still refuses.
    if (account.account.client != AccountClient::Antigravity
        || account.account.has_no_plan()
        || account.account.overage == crate::wire::accounts::AccountOverage::Possible)
        && let Some(refusal) = crate::accounts::moves::metered_refusal(account)
    {
        return Err(refusal);
    }
    Ok(())
}

/// Use the ordinary press's budget and reading when Claude's evidence needs renewal.
pub(super) fn read_before_gates(
    service: &Service,
    store: &SharedStore,
    id: &str,
    pressed: &mut managed_plan::PressedCharges,
) -> Result<()> {
    let mut account = payer_account(store, id)?;
    // A linked key gives its own reason, ahead of the words for a paid account.
    service.require_start_key(&account)?;
    if account.account.client == AccountClient::ClaudeCode
        && !account.account.has_no_plan()
        && account.account.overage != crate::wire::accounts::AccountOverage::Possible
        && crate::accounts::moves::metered_refusal(&account).is_some()
        && !pressed.read(id)
        && let Some(wait) = pressed.check(None).wait
    {
        let _ = wait.ask_after(service, id.to_owned(), None);
        pressed.note_gate_read(id);
        account = payer_account(store, id)?;
    }
    refuse_metered(&account)
}

/// The proof is taken without the store or lifecycle lock. It applies only to the account and
/// executable the replacement was planned with. Room is judged again before touching the writer.
pub(super) struct PayerProof {
    account: AccountRecord,
    mark: Option<crate::accounts::sign_in_mark::Mark>,
    codex_session: Option<String>,
}

impl PayerProof {
    pub(super) fn read(
        service: &Service,
        shared: &SharedStore,
        id: &str,
        launch: &mut RoleLaunch,
    ) -> Result<Self> {
        route::shown(
            Some(id),
            launch.account.as_ref().map(|held| held.account_id.as_str()),
        )?;
        let account = payer_account(shared, id)?;
        refuse_metered(&account)?;
        let client = account.account.client;
        let binding = &launch.plan.generation.binding;
        let codex_session = if client == AccountClient::Codex
            && binding.session_mode == AdapterSessionMode::Resume
        {
            Some(
                binding
                    .session
                    .id
                    .clone()
                    .ok_or_else(|| not_resumable("pending"))?,
            )
        } else {
            None
        };
        let cwd = launch.plan.spec.cwd.clone();
        let mark = (client == AccountClient::ClaudeCode).then(|| service.sign_in_mark(&account));
        if client == AccountClient::Antigravity {
            billing_route::pin_antigravity_subscription(service, &account, &mut launch.plan, None)
                .map_err(|cause| cause.error(id))?;
        } else {
            let billing = match codex_session.as_deref() {
                Some(session) => service.codex_resume_billing(&account, session, true)?,
                None => billing_route::CodexBilling::New,
            };
            let sign_in = if let Some(proof) = &launch.confirmed_payer {
                proof.recheck(
                    service,
                    &shared.lock().expect("store poisoned"),
                    id,
                    launch.gates,
                )?;
                proof.claude_sign_in.as_ref()
            } else {
                None
            };
            service
                .own_recovery_route(
                    &account,
                    &cwd,
                    &launch.plan.spec.env,
                    billing,
                    OwnRecoveryRoute::AfterOtherReset,
                    sign_in,
                )
                .map_err(|cause| match cause {
                    RouteFailure::Wait(_) => managed_plan::payer_unanswered(id),
                    _ => managed_plan::billing_unverified(id),
                })?;
            if !super::super::moves::pin_plan_billing_route(
                service,
                &account,
                &mut launch.plan,
                billing,
                true,
            ) {
                return Err(managed_plan::billing_unverified(id));
            }
        }
        Ok(Self {
            account,
            mark,
            codex_session,
        })
    }

    pub(super) fn check(
        &self,
        service: &Service,
        store: &Store,
        project: &str,
        plan: &LaunchPlan,
        gates: Gates,
        owner_named: bool,
    ) -> Result<Option<i64>> {
        self.check_with_room(service, store, project, plan, (gates, owner_named), false)
    }

    pub(super) fn check_unattended(
        &self,
        service: &Service,
        store: &Store,
        project: &str,
        plan: &LaunchPlan,
    ) -> Result<Option<i64>> {
        self.check_with_room(
            service,
            store,
            project,
            plan,
            (Gates::StrictHandover, false),
            true,
        )
    }

    fn check_with_room(
        &self,
        service: &Service,
        store: &Store,
        project: &str,
        plan: &LaunchPlan,
        (gates, owner_named): (Gates, bool),
        require_room: bool,
    ) -> Result<Option<i64>> {
        let id = &self.account.account.id;
        let mut current = store
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", id))?;
        refuse_metered(&current)?;
        if service.accounts.proofs.names_a_key(&current)
            || !self.account.file_id.same_object(&current.file_id)
            || self.account.canonical != current.canonical
            || self.account.account.kind != current.account.kind
            || self.account.account.client != current.account.client
            || self
                .mark
                .as_ref()
                .is_some_and(|mark| !mark.allows_start(&service.sign_in_mark(&current)))
        {
            return Err(managed_plan::billing_unverified(id));
        }
        if current.account.client == AccountClient::Antigravity {
            let pin = plan
                .antigravity_pin
                .as_ref()
                .ok_or_else(|| managed_plan::billing_unverified(id))?;
            pin.recheck(service, &current, &plan.spec.program)
                .map_err(|cause| cause.error(id))?;
            // The pin proves credits off for this launch. The stored account is unchanged.
            current.account.overage = crate::wire::accounts::AccountOverage::None;
        } else {
            let billing = match self.codex_session.as_deref() {
                Some(session) => service.codex_resume_billing(&current, session, true)?,
                None => billing_route::CodexBilling::New,
            };
            service
                .recovery_route_stands(&current, &plan.spec.cwd, &plan.spec.env, billing)
                .map_err(|_| managed_plan::billing_unverified(id))?;
        }
        let checked = gate::check_person_start_with_account(
            service,
            store,
            &current,
            Some(project),
            gates,
            (true, owner_named),
        )?;
        if require_room
            && service.start_verdict(&current) != crate::wire::accounts::LimitVerdict::Room
        {
            return Err(error(
                ErrorCode::AccountUnusable,
                "The account has no confirmed room",
                false,
                json!({"reason": "mail_room_unconfirmed"}),
            ));
        }
        Ok(checked)
    }
}
