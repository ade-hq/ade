use super::*;
use crate::{
    ipc::Caller,
    tasks::chain,
    wire::{
        agents::AdapterState,
        tasks::{TaskAssignArgs, TaskDispatchPurpose},
    },
};

pub(super) struct Promotion<'a> {
    caller: &'a Caller,
    task: Option<&'a TaskAssignArgs>,
}

impl Manager {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn promote_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &Caller,
        args: &StartArgs,
        approval_id: Option<&str>,
    ) -> Result<JsonObject> {
        if receipt.request.principal.project_id.as_deref() != Some(args.project_id.as_str()) {
            return Err(crate::tasks::denied(caller, "agent.start", "outside_scope"));
        }
        // This form retains the target's checkout, client, account, profile and mode.
        if args.client.is_some()
            || args.client_chosen
            || args.local.is_some()
            || args.account_id.is_some()
            || args.expect_account_id.is_some()
            || args.by_plan
            || args.model.is_some()
            || args.effort.is_some()
            || args.sandbox.is_some()
            || args.profile.is_some()
            || args.managed.is_some()
            || args.prompt.is_some()
            || args.size.is_some()
            || args.resume_from_session.is_some()
            || args.resume_past.is_some()
        {
            return Err(invalid("/args"));
        }
        if args.task.as_ref().is_some_and(|task| {
            task.purpose != TaskDispatchPurpose::Lead || task.same_maker.is_some()
        }) {
            return Err(invalid("/args/task"));
        }
        let relaunch = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let role = store
                .roles(Some(&args.project_id), false)
                .map_err(store_failure)?
                .into_iter()
                .find(|role| role.key == args.role.key)
                .ok_or_else(|| not_found("role", &args.role.key))?;
            let binding = verified_binding(&role)?;
            let row = role_terminal(&store, &role)?;
            check_target(&store, &role, &row, self.session(&row)?.as_ref())?;
            let account = resume_source(&store, &row, binding)?;
            RelaunchArgs {
                read_mail: None,
                role_id: role.id,
                expect_generation: row.generation,
                session: AdapterSessionMode::Resume,
                expect_account_id: account.clone(),
                confirm_full_limit: None,
                confirm_unknown_limit: None,
                account_id: account,
                wait_ms: Some(1),
                local: None,
                sandbox: None,
                profile: None,
                managed: None,
                client: None,
                by_plan: false,
                model: None,
                effort: None,
                prompt: None,
                grace_ms: None,
                handover: None,
                recovery_revision: None,
                go_on: None,
            }
        };
        let (mut first, mut seen) = (First::default(), None);
        let result = self.relaunch_role_with(
            service,
            store,
            receipt,
            &relaunch,
            approval_id,
            Some(Promotion {
                caller,
                task: args.task.as_ref(),
            }),
            &mut first,
            &mut seen,
            &mut super::StartAttempt::default(),
        );
        let admitted = !matches!(
            receipt.check(&*store.lock().expect("store poisoned")),
            Ok(None)
        );
        result.map_err(|cause| {
            if admitted {
                cause
            } else {
                self.refused_after_question(store, &mut first, seen, cause)
            }
        })
    }
}

pub(super) fn check_target(
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    session: &Session,
) -> Result<()> {
    if role
        .control
        .as_ref()
        .is_none_or(|control| control.set != ControlSet::Worker)
        || store
            .roles(Some(&role.project_id), false)
            .map_err(store_failure)?
            .iter()
            .any(|role| {
                role.control
                    .as_ref()
                    .is_some_and(|control| control.set == ControlSet::Lead)
            })
    {
        return Err(control_invalid("/args/control/set", "set_fixed"));
    }
    if let Some(process) = session.running() {
        let adapter = store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
            .ok_or_else(|| crate::pty::rest::refused(false))?;
        let writer = &process.writer;
        let last_write = writer.last_write();
        if process.generation != row.generation
            || process.managed_busy()
            || adapter.binding.state != AdapterState::WaitingInput
            || !writer.resting_since(last_write)
            || !crate::pty::rest::stands(&adapter, writer, last_write)
        {
            return Err(crate::pty::rest::not_idle(&adapter, writer));
        }
    } else if matches!(row.state, State::Starting | State::Running) {
        return Err(crate::pty::rest::refused(false));
    }
    Ok(())
}

impl Promotion<'_> {
    pub(super) fn prepare_task(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AdapterRole,
        row: &TerminalRecord,
    ) -> Result<(Option<TaskStart>, Option<String>)> {
        let Some(args) = self.task else {
            return Ok((None, None));
        };
        let checks = strictness::checks_of_task(service, store, &args.task_id);
        let store = store.lock().expect("store poisoned");
        let mut task = chain::find(&store, self.caller, "agent.start", &args.task_id)?;
        if task.summary.project_id != role.project_id {
            return Err(crate::tasks::denied(
                self.caller,
                "agent.start",
                "outside_scope",
            ));
        }
        let key = task.summary.key.clone();
        let planned = task_dispatch_for_start(
            &store,
            self.caller,
            args,
            &mut task,
            role,
            row,
            None,
            None,
            None,
            checks,
        )?;
        Ok((
            Some(TaskStart {
                caller: self.caller.clone(),
                args: args.clone(),
                subject: None,
                prompt: planned.prompt,
                review_pool: None,
                review_manifest: None,
                checks,
                queued: None,
                carried: false,
            }),
            Some(key),
        ))
    }
}

pub(super) fn recheck_task(store: &Store, launch: &RoleLaunch, start: &TaskStart) -> Result<()> {
    let mut task = chain::find(store, &start.caller, "agent.start", &start.args.task_id)?;
    let planned = task_dispatch_for_start(
        store,
        &start.caller,
        &start.args,
        &mut task,
        &launch.role,
        &launch.row,
        None,
        None,
        None,
        start.checks,
    )?;
    if planned.prompt != start.prompt {
        return Err(chain::conflict("changed"));
    }
    Ok(())
}

pub(super) fn approval_text(task: Option<&str>) -> String {
    let text = "Promote this role to lead.";
    task.map_or_else(|| text.into(), |task| format!("{text}\nTask: {task}"))
}
