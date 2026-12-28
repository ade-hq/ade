use std::{path::Path, sync::Weak, time::Duration};

use super::*;
use crate::{
    homes::codex_hooks::task_start as proof,
    ipc::Caller,
    store::{
        OperationRequest, OperationTarget,
        codex_task_starts::{HeldStart, PromptSource, State as HeldState},
    },
    wire::agents::{CodexTaskStartAction, CodexTaskStartActionArgs, CodexTaskStartView},
};

const WAITING: &str = "codex_hooks_pending";
const PROOF_DEADLINE: Duration = Duration::from_secs(5);

pub(crate) async fn watch(service: Weak<Service>) {
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(service) = service.upgrade() else {
            break;
        };
        if tokio::task::spawn_blocking(move || service.pty.advance_codex_task_starts(&service))
            .await
            .is_err()
        {
            break;
        }
    }
}

#[derive(Default)]
pub(in crate::pty) struct Runtime {
    prompt: Option<String>,
    approval_id: Option<String>,
    last_approval: Option<Vec<String>>,
}

#[derive(Clone)]
pub(super) struct Retry {
    role: String,
    account: Option<String>,
    home: String,
    cwd: Cwd,
    program: String,
    scoped: bool,
    approval: Option<Vec<String>>,
    staged_role: bool,
    without_trust: bool,
}

impl Retry {
    pub(super) fn staged(&self) -> bool {
        self.staged_role
    }
}

pub(super) struct HookWait {
    account: Option<String>,
    home: String,
    program: String,
    scoped: bool,
    revision: String,
}

pub(super) fn check(
    service: &Service,
    launch: &RoleLaunch,
    retry: Option<&Retry>,
) -> Result<Option<HookWait>> {
    let generation = &launch.plan.generation;
    let home = &generation.home;
    let account = launch.account.as_ref().map(|account| &account.account_id);
    let gated = launch.task_start.is_some()
        && launch.role.client == AccountClient::Codex
        && generation.binding.session_mode == AdapterSessionMode::New;
    if let Some(retry) = retry {
        if !gated
            || retry.role != launch.role.id
            || retry.account.as_ref() != account
            || Path::new(&retry.home) != home.as_path()
            || retry.cwd != role_cwd(&launch.row)
        {
            return Err(changed());
        }
        if retry.without_trust {
            return Ok(None);
        }
    }
    if !gated {
        return Ok(None);
    }

    let program = &launch.plan.spec.program;
    let scoped = generation.codex_scoped_hooks;
    let same_proof = retry.is_some_and(|retry| {
        retry.approval.is_some()
            && program.as_path() == Path::new(&retry.program)
            && scoped == retry.scoped
            && proof::observed(&service.platform, home, scoped) == retry.approval
    });
    if same_proof
        || proof::current(&service.platform, program, home, scoped, PROOF_DEADLINE).is_some()
    {
        return Ok(None);
    }
    if retry.is_some() {
        return Err(pending(None));
    }

    Ok(Some(HookWait {
        account: account.cloned(),
        home: home.to_str().ok_or_else(internal)?.into(),
        program: program.to_str().ok_or_else(internal)?.into(),
        scoped,
        revision: proof::revision(&service.platform).ok_or_else(internal)?,
    }))
}

pub(super) fn check_held(
    store: &Store,
    receipt: &Receipt,
    args: &StartArgs,
    retry: Option<&Retry>,
) -> Result<()> {
    let held = store
        .codex_task_start_for_role(&args.project_id, &args.role.key)
        .map_err(store_failure)?;
    let Some(held) = held else {
        return if retry.is_some() {
            Err(changed())
        } else {
            Ok(())
        };
    };
    let same_id = held.op_id == receipt.request.op_id.to_string();
    let same_request = same_id
        && held.args_hash == receipt.request.args_hash
        && held.principal == receipt.request.principal;
    if same_id && !same_request {
        return Err(error(
            ErrorCode::OpIdConflict,
            "Operation id was used for another request",
            false,
            json!({"op":"agent.start"}),
        ));
    }
    if let Some(retry) = retry {
        if same_request
            && held.role_id == retry.role
            && held.state != HeldState::Reorder
            && (held.state == HeldState::Proceed) == retry.without_trust
        {
            return Ok(());
        }
        return Err(changed());
    }
    Err(pending(same_request.then_some(&held)))
}

fn pending(start: Option<&HeldStart>) -> Failure {
    if let Some(start) = start.filter(|start| start.state == HeldState::Reorder) {
        return error(
            ErrorCode::NotReady,
            "Order this Codex start again",
            false,
            json!({"reason":"codex_hook_start_reorder","op_id":start.op_id,"role_id":start.role_id}),
        );
    }
    error(
        ErrorCode::NotReady,
        "The task is waiting for Codex hook approval",
        true,
        start.map_or_else(
            || json!({"reason":WAITING}),
            |start| json!({"reason":WAITING, "op_id":start.op_id, "role_id":start.role_id}),
        ),
    )
}

pub(super) fn changed() -> Failure {
    error(
        ErrorCode::Conflict,
        "The held Codex start has changed",
        false,
        json!({"reason":"codex_hook_start_changed"}),
    )
}

impl Manager {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hold_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &StartArgs,
        approval_id: Option<&str>,
        launch: &RoleLaunch,
        registered_role: bool,
        wait: HookWait,
    ) -> Result<JsonObject> {
        let mut db = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*db)? {
            return Ok(result);
        }
        check_held(&db, receipt, args, None)?;
        launch.approve_replacement(service, &db, launch.approval.as_ref().ok_or_else(internal)?)?;
        check_pause(service, &db, &receipt.request.principal, &args.project_id)?;
        let task = launch.task_start.as_ref().ok_or_else(internal)?;
        let mut saved = args.clone();
        let prompt = saved.prompt.take();
        let prompt_source = match (&prompt, registered_role) {
            (None, _) => PromptSource::None,
            (Some(_), false) => PromptSource::FirstPrompt,
            (Some(_), true) => PromptSource::Memory,
        };
        let scoped = role_receipt(
            receipt,
            &launch.row,
            &launch.role,
            Some(task.args.task_id.clone()),
        );
        let mut scope = scoped.request.scope;
        // The terminal and generation belong to the eventual admission.
        scope.terminal_id = None;
        scope.generation = None;
        let held = HeldStart {
            op_id: receipt.request.op_id.to_string(),
            role_id: launch.role.id.clone(),
            task_id: task.args.task_id.clone(),
            account_id: wait.account,
            home: wait.home,
            cwd: role_cwd(&launch.row),
            program: wait.program,
            scoped: wait.scoped,
            hook_revision: wait.revision,
            args: saved,
            args_hash: receipt.request.args_hash,
            principal: receipt.request.principal.clone(),
            scope,
            staged_role: !registered_role,
            prompt_source,
            state: HeldState::Waiting,
            setup_terminal_id: None,
            notified: false,
            created_at: now(),
        };
        // An operation id can belong to only one order, even before receipt admission.
        if db
            .codex_task_start(&held.op_id)
            .map_err(store_failure)?
            .is_some()
        {
            return Err(error(
                ErrorCode::OpIdConflict,
                "Operation id was used for another request",
                false,
                json!({"op":"agent.start"}),
            ));
        }
        let mut changes = Vec::new();
        if held.staged_role {
            changes.push(Change::PutRole(&launch.role, held.created_at));
        }
        changes.push(Change::PutCodexTaskStart {
            start: &held,
            first_prompt: if prompt_source == PromptSource::FirstPrompt {
                prompt.as_deref()
            } else {
                None
            },
        });
        db.apply(&changes).map_err(store_failure)?;
        self.codex_task_orders
            .lock()
            .expect("Codex starts poisoned")
            .insert(
                held.op_id.clone(),
                Runtime {
                    prompt: prompt.filter(|_| prompt_source == PromptSource::Memory),
                    approval_id: approval_id.map(str::to_owned),
                    last_approval: None,
                },
            );
        if held.staged_role {
            let role = live_role(&db, &held.role_id)?;
            service.hub.publish(
                SubscriptionData::RoleAdded { role },
                Some(held.args.project_id.clone()),
            );
        }
        self.wait_changed.notify_waiters();
        Err(pending(Some(&held)))
    }

    fn advance_codex_task_starts(&self, service: &Arc<Service>) {
        if self.check_stopping().is_err()
            || service.window_close_pending()
            || service.status_data().core.state != CoreState::Ready
        {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        let starts = {
            let db = store.lock().expect("store poisoned");
            let Ok(starts) = db.codex_task_starts() else {
                return;
            };
            let ids: std::collections::HashSet<_> =
                starts.iter().map(|start| start.op_id.as_str()).collect();
            self.codex_task_orders
                .lock()
                .expect("Codex starts poisoned")
                .retain(|id, _| ids.contains(id.as_str()));
            starts
        };
        for start in starts {
            let _ = self.advance_codex_task_start(service, &store, start);
        }
    }

    fn advance_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        mut start: HeldStart,
    ) -> Result<()> {
        if start.state == HeldState::Reorder {
            return Ok(());
        }
        let op = &start.op_id;
        let runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        let mut args = start.args.clone();
        let approval_id = runtime.get(op).and_then(|order| order.approval_id.clone());
        if start.prompt_source == PromptSource::Memory {
            args.prompt = runtime.get(op).and_then(|order| order.prompt.clone());
        }
        drop(runtime);
        if start.prompt_source == PromptSource::FirstPrompt {
            args.prompt = store
                .lock()
                .expect("store poisoned")
                .first_prompt(&start.role_id)
                .map_err(store_failure)?;
        }
        if start.prompt_source != PromptSource::None && args.prompt.is_none() {
            return self.mark_codex_reorder(service, store, &start);
        }

        let revision = proof::revision(&service.platform).ok_or_else(internal)?;
        if revision != start.hook_revision {
            let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
            let _own_turn = own_turn.lock().expect("role turn poisoned");
            let mut db = store.lock().expect("store poisoned");
            let Some(current) = db.codex_task_start(op).map_err(store_failure)? else {
                return Ok(());
            };
            if current.state == HeldState::Reorder {
                return Ok(());
            }
            start.state = HeldState::Waiting;
            start.hook_revision = revision;
            start.notified = false;
            db.apply(&[Change::PutCodexTaskStart {
                start: &start,
                first_prompt: None,
            }])
            .map_err(store_failure)?;
            self.codex_task_orders
                .lock()
                .expect("Codex starts poisoned")
                .entry(start.op_id.clone())
                .or_default()
                .last_approval = None;
        }
        if !start.notified {
            self.notify_codex_task_start(service, store, &start)?;
        }
        let without_trust = start.state == HeldState::Proceed;
        let approval = if without_trust {
            None
        } else {
            let Some(hashes) =
                proof::observed(&service.platform, Path::new(&start.home), start.scoped)
            else {
                if let Some(runtime) = self
                    .codex_task_orders
                    .lock()
                    .expect("Codex starts poisoned")
                    .get_mut(&start.op_id)
                {
                    runtime.last_approval = None;
                }
                return Ok(());
            };
            let mut runtime = self
                .codex_task_orders
                .lock()
                .expect("Codex starts poisoned");
            let last = &mut runtime
                .entry(start.op_id.clone())
                .or_default()
                .last_approval;
            if last.as_ref() == Some(&hashes) {
                return Ok(());
            }
            *last = Some(hashes);
            drop(runtime);
            let Some(approval) = proof::current(
                &service.platform,
                Path::new(&start.program),
                Path::new(&start.home),
                start.scoped,
                PROOF_DEADLINE,
            ) else {
                return Ok(());
            };
            Some(approval)
        };
        let receipt = held_receipt(service, &start)?;
        let caller = held_caller(service, &store.lock().expect("store poisoned"), &start);
        let result = caller.and_then(|caller| {
            self.start_role_request(
                service,
                store,
                &receipt,
                &caller,
                &args,
                approval_id.as_deref(),
                Some(Retry {
                    role: start.role_id.clone(),
                    account: start.account_id.clone(),
                    home: start.home.clone(),
                    cwd: start.cwd.clone(),
                    program: start.program.clone(),
                    scoped: start.scoped,
                    approval,
                    staged_role: start.staged_role,
                    without_trust,
                }),
            )
        });
        match result {
            Ok(_) => Ok(()),
            Err(cause)
                if cause.code == ErrorCode::NotReady
                    && cause.details.get("reason").and_then(Value::as_str) == Some(WAITING) =>
            {
                Ok(())
            }
            Err(cause) => {
                let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
                let _own_turn = own_turn.lock().expect("role turn poisoned");
                let mut db = store.lock().expect("store poisoned");
                let Some(current) = db.codex_task_start(&start.op_id).map_err(store_failure)?
                else {
                    return Ok(());
                };
                if current.state != start.state {
                    return Ok(());
                }
                self.finish_codex_task_start(service, &mut db, &receipt, &current, cause)
            }
        }
    }

    fn notify_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        start: &HeldStart,
    ) -> Result<()> {
        let label = {
            let db = store.lock().expect("store poisoned");
            let label = start
                .account_id
                .as_deref()
                .map(|id| db.account(id).map_err(store_failure))
                .transpose()?
                .flatten()
                .map(|row| row.account.label);
            if !db.mark_codex_task_notice(start).map_err(store_failure)? {
                return Ok(());
            }
            label
        };
        service
            .notifications
            .codex_task_held(service, &start.op_id, label.as_deref());
        Ok(())
    }

    fn mark_codex_reorder(
        &self,
        service: &Service,
        store: &SharedStore,
        start: &HeldStart,
    ) -> Result<()> {
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let Some(mut current) = db.codex_task_start(&start.op_id).map_err(store_failure)? else {
            return Ok(());
        };
        if current.state == HeldState::Reorder {
            return Ok(());
        }
        current.state = HeldState::Reorder;
        let mail = letter(
            &current,
            "Order this Codex start again. The prompt was held in memory and adehq restarted.",
        );
        let mut changes = vec![Change::PutCodexTaskStart {
            start: &current,
            first_prompt: None,
        }];
        changes.extend(mail.as_ref().map(Change::PutMail));
        db.apply(&changes).map_err(store_failure)?;
        if mail.is_some() {
            crate::tasks::mail::flush(service, &db);
        }
        self.wait_changed.notify_waiters();
        Ok(())
    }

    fn finish_codex_task_start(
        &self,
        service: &Service,
        db: &mut Store,
        receipt: &Receipt,
        start: &HeldStart,
        mut cause: Failure,
    ) -> Result<()> {
        let mut changes = vec![Change::RemoveCodexTaskStart(&start.op_id)];
        let staged = start.staged_role
            && db
                .role(&start.role_id)
                .map_err(store_failure)?
                .is_some_and(|role| role.terminal_id.is_none() && role.removed_at.is_none());
        if staged {
            changes.push(Change::RemoveWaitingRole {
                role: &start.role_id,
                by: None,
                at: now(),
            });
        }
        let mail = letter(start, &cause.message);
        changes.extend(mail.as_ref().map(Change::PutMail));
        cause.admitted = true;
        let completion = receipt.admit_completed(
            db,
            &progress("finished"),
            &changes,
            &Completion::Failed(wire_failure(cause)),
        );
        match completion {
            Ok(_) => publish_receipt(service, db, receipt)?,
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::OpIdExpired | ErrorCode::CapabilityRevoked
                ) =>
            {
                db.apply(&changes).map_err(store_failure)?;
            }
            Err(error) => return Err(error),
        }
        if mail.is_some() {
            crate::tasks::mail::flush(service, db);
        }
        if staged {
            service.hub.publish(
                SubscriptionData::RoleRemoved {
                    role_id: start.role_id.clone(),
                    project_id: start.args.project_id.clone(),
                },
                Some(start.args.project_id.clone()),
            );
        }
        self.wait_changed.notify_waiters();
        Ok(())
    }

    pub(crate) fn codex_task_start_action(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        args: &CodexTaskStartActionArgs,
    ) -> Result<()> {
        let start = store
            .lock()
            .expect("store poisoned")
            .codex_task_start(&args.start_id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("Codex start", &args.start_id))?;
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let mut start = db
            .codex_task_start(&args.start_id)
            .map_err(store_failure)?
            .ok_or_else(changed)?;
        match args.action {
            CodexTaskStartAction::Cancel => {
                let receipt = held_receipt(service, &start)?;
                let cancelled = error(
                    ErrorCode::Conflict,
                    "Start cancelled. The task was not sent to the agent.",
                    false,
                    json!({"reason":"codex_hook_start_cancelled"}),
                );
                return self.finish_codex_task_start(service, &mut db, &receipt, &start, cancelled);
            }
            CodexTaskStartAction::Decline if start.state == HeldState::Waiting => {
                start.state = HeldState::Declined;
            }
            CodexTaskStartAction::Proceed if start.state == HeldState::Declined => {
                start.state = HeldState::Proceed;
            }
            CodexTaskStartAction::Decline if start.state == HeldState::Declined => return Ok(()),
            CodexTaskStartAction::Proceed if start.state == HeldState::Proceed => return Ok(()),
            _ => return Err(changed()),
        }
        db.apply(&[Change::PutCodexTaskStart {
            start: &start,
            first_prompt: None,
        }])
        .map_err(store_failure)?;
        self.wait_changed.notify_waiters();
        Ok(())
    }
}

pub(crate) fn list(store: &Store) -> Result<Vec<CodexTaskStartView>> {
    Ok(store
        .codex_task_starts()
        .map_err(store_failure)?
        .into_iter()
        .map(|start| CodexTaskStartView {
            start_id: start.op_id,
            role_id: start.role_id,
            task_id: start.task_id,
            project_id: start.args.project_id,
            account_id: start.account_id,
            setup_terminal_id: start.setup_terminal_id,
            state: match start.state {
                HeldState::Waiting => crate::wire::agents::CodexTaskStartState::Waiting,
                HeldState::Declined => crate::wire::agents::CodexTaskStartState::Declined,
                HeldState::Proceed => crate::wire::agents::CodexTaskStartState::Starting,
                HeldState::Reorder => crate::wire::agents::CodexTaskStartState::Reorder,
            },
        })
        .collect())
}

fn held_receipt(service: &Service, start: &HeldStart) -> Result<Receipt> {
    Ok(Receipt {
        request: OperationRequest {
            op_id: Uuid::parse_str(&start.op_id).map_err(|_| internal())?,
            op: "agent.start".into(),
            args_hash: start.args_hash,
            target: Some(OperationTarget {
                kind: "role".into(),
                id: start.role_id.clone(),
            }),
            scope: start.scope.clone(),
            principal: start.principal.clone(),
            core_instance: service.status_data().core.instance_id,
        },
    })
}

pub(super) fn held_caller(service: &Service, db: &Store, start: &HeldStart) -> Result<Caller> {
    let revoked = || crate::ipc::Fault::CapabilityRevoked.into_error();
    let principal = &start.principal;
    let project = &start.args.project_id;
    match principal.kind {
        PrincipalKind::Owner => Ok(Caller::Owner),
        PrincipalKind::Phone => {
            if service
                .lan
                .devices()
                .devices
                .iter()
                .any(|device| Some(&device.id) == principal.device_id.as_ref())
            {
                Ok(Caller::Owner)
            } else {
                Err(revoked())
            }
        }
        PrincipalKind::Role if principal.project_id.as_deref() == Some(project) => {
            let role = principal.role_id.as_deref().ok_or_else(revoked)?;
            let (terminal_id, generation) = db
                .live_generation(role)
                .map_err(store_failure)?
                .filter(|(_, generation)| Some(*generation) == principal.generation)
                .ok_or_else(revoked)?;
            let current = crate::ipc::control::grants::current_set(db, principal)?;
            Ok(Caller::Role {
                role_id: role.into(),
                terminal_id,
                generation,
                seat: current.set.ok_or_else(revoked)?,
            })
        }
        PrincipalKind::Cli if principal.project_id.as_deref() == Some(project) => {
            let session = principal.session.as_deref().ok_or_else(revoked)?;
            let seat = db
                .task_session_seat(project, session, now())
                .map_err(store_failure)?
                .ok_or_else(revoked)?;
            Ok(Caller::Cli {
                project_id: Some(project.clone()),
                seat: Some(seat),
                session: Some(session.into()),
            })
        }
        _ => Err(revoked()),
    }
}

fn letter(start: &HeldStart, text: &str) -> Option<NewMail> {
    let to = if let Some(role_id) = &start.principal.role_id {
        TaskMailbox::Role {
            role_id: role_id.clone(),
        }
    } else {
        TaskMailbox::Cli {
            session: start.principal.session.clone()?,
        }
    };
    Some(NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: start.args.project_id.clone(),
        task_id: Some(start.task_id.clone()),
        from: TaskActor::Core,
        owner_source: None,
        to,
        kind: TaskMailKind::Notice,
        text: text.into(),
        reply_to: None,
        sent_at: now(),
    })
}
