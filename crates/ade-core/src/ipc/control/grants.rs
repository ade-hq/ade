//! Operation sets and the target checks of control.md §§4.2–4.4 and tasks.md §7.3.

use serde_json::{Value, json};

use super::callers::Binding;
use crate::{
    ipc::{Caller, Features, error, internal},
    store::{Store, WorktreeRecord, tasks::TaskRecord},
    wire::{
        JsonObject,
        agents::{AdapterRole, StartArgs},
        common::{AuthScheme, Error, ErrorCode, Grant, Principal, PrincipalKind, Scope},
        control::{ContextResult, ControlOperation, ControlProject, ControlSet, ControlStartedBy},
        requests::Request,
        strictness::SET_OP,
        tasks::{
            TaskAssignment, TaskAssignmentState, TaskDispatchQueueState, TaskHolder, TaskPurpose,
            TaskRef, TaskState,
        },
        worktrees::Location,
    },
};

struct Row {
    ops: &'static [&'static str],
    cells: &'static [u8; 7],
}

const TABLE: &[Row] = &[
    Row {
        ops: &["settings.list", "settings.get"],
        cells: b"aaaaaaa",
    },
    Row {
        ops: &["settings.set", "settings.reset"],
        cells: b"aaaaaa-",
    },
    Row {
        ops: &["control.context"],
        cells: b"SSSSSSa",
    },
    Row {
        ops: &["control.approval.wait", "operation.get"],
        cells: b"RRRRRRR",
    },
    Row {
        ops: &["project.list"],
        cells: b"------a",
    },
    Row {
        ops: &[
            "project.ci",
            "role.list",
            "terminal.list",
            "worktree.list",
            "worktree.cleanup.plan",
            "worktree.cleanup.log",
            "usage.limits",
            "usage.spend",
            "usage.models",
        ],
        cells: b"PPPPPPa",
    },
    Row {
        ops: &[
            "pick.hold.list",
            "pick.hold.set",
            "pick.hold.lift",
            "pick.exception.record",
        ],
        cells: b"P------",
    },
    Row {
        ops: &["pick.history"],
        cells: b"PPPPPP-",
    },
    Row {
        ops: &["role.recovery.history"],
        cells: b"--P---a",
    },
    Row {
        ops: &["project.run.show", "project.run.set", "project.run.clear"],
        cells: b"PPPPPP-",
    },
    Row {
        ops: &[
            "terminal.read",
            "dialogue.read",
            "worktree.changes",
            "worktree.commits",
        ],
        cells: b"PPPSSSa",
    },
    Row {
        ops: &["terminal.wait"],
        cells: b"PPPLL-a",
    },
    Row {
        ops: &["agent.start", "agent.stop", "role.remove"],
        cells: b"PT----?",
    },
    Row {
        ops: &["role.set_sandbox"],
        cells: b"PT-----",
    },
    Row {
        ops: &["agent.relaunch", "role.keep", "role.reap"],
        cells: b"PTP---?",
    },
    Row {
        ops: &["worktree.create", "worktree.remove"],
        cells: b"PP----?",
    },
    Row {
        ops: &["control.session.open"],
        cells: b"------?",
    },
    Row {
        ops: &[
            "task.list",
            "task.get",
            "task.diff",
            "task.events",
            "task.report",
            "task.policy.get",
            "strictness.get",
            "sprint.list",
            "sprint.get",
            "mail.list",
            "merge.check",
        ],
        cells: b"PPPPPPa",
    },
    Row {
        ops: &[
            "task.create",
            "task.comment",
            "task.archive",
            "sprint.create",
            "sprint.update",
            "sprint.start",
            "sprint.preview",
            "sprint.complete",
        ],
        cells: b"PP-----",
    },
    Row {
        ops: &[
            "task.update",
            "task.dispatch",
            "agent.start with task",
            "task.recall",
            "task.close",
            "task.reopen",
            "review.resolve",
            "review.verify_fix",
            "review.allow_same_maker",
            "merge.approve",
            "merge.record",
        ],
        cells: b"HH-----",
    },
    Row {
        ops: &["task.reassign"],
        cells: b"PS-----",
    },
    Row {
        ops: &["task.return"],
        cells: b"BB-OO--",
    },
    Row {
        ops: &["mail.send"],
        cells: b"MMMMM--",
    },
    Row {
        ops: &["mail.inbox", "mail.ack"],
        cells: b"SSSSSS-",
    },
    Row {
        ops: &["event.wait"],
        cells: b"PPPPPP-",
    },
    Row {
        ops: &["review.submit"],
        cells: b"OO-OO--",
    },
    Row {
        ops: &["strictness.set"],
        cells: b"P------",
    },
    Row {
        ops: &["task.policy.set", "task.not_done.seen"],
        cells: b"-------",
    },
];

fn cell(set: Option<ControlSet>, op: &str) -> Option<u8> {
    let column = match set {
        Some(ControlSet::Pm) => 0,
        Some(ControlSet::Lead) => 1,
        Some(ControlSet::Duty) => 2,
        Some(ControlSet::Worker) => 3,
        Some(ControlSet::Reviewer) => 4,
        Some(ControlSet::Agent) => 5,
        None => 6,
    };
    TABLE
        .iter()
        .find(|row| row.ops.contains(&op))
        .map(|row| row.cells[column])
}

fn scoped_op<'a>(op: &'a str, request: &Request) -> &'a str {
    match request {
        Request::AgentStart(start) if start.args.task.is_some() => "agent.start with task",
        _ => op,
    }
}

pub(crate) fn coarse(
    caller: &Caller,
    principal: &Principal,
    op: &str,
    request: &Request,
    control: bool,
) -> Result<(), Error<ErrorCode>> {
    if matches!(request, Request::TerminalSend(_)) {
        return Err(super::super::dispatch::unsupported(op));
    }
    if matches!(request, Request::SpeechSpeak(call)
        if matches!(call.args, crate::wire::speech::Speak::Preview { .. }))
        && (!matches!(caller, Caller::Owner) || principal.kind != PrincipalKind::Owner)
    {
        return Err(denied(caller.seat(), op, "owner_only"));
    }
    if matches!(request, Request::AgentRelaunch(relaunch) if relaunch.args.read_mail.is_some())
        && (!matches!(caller, Caller::Owner)
            || !matches!(
                principal.kind,
                crate::wire::common::PrincipalKind::Owner
                    | crate::wire::common::PrincipalKind::Phone
            ))
    {
        return Err(denied(caller.seat(), op, "owner_only"));
    }
    if matches!(caller, Caller::Owner) {
        use crate::wire::tasks::TaskWaitFor;
        if matches!(request, Request::MailInbox(_))
            || matches!(request, Request::EventWait(wait) if wait.args.r#for.iter().any(|target|
                matches!(target, TaskWaitFor::Mail | TaskWaitFor::Task { .. })))
        {
            return Err(denied(None, op, "owner_only"));
        }
        if super::super::granted(principal, op)
            || (control
                && principal.kind == crate::wire::common::PrincipalKind::Phone
                && crate::wire::control::PHONE_OPS.contains(&op))
        {
            return Ok(());
        }
        use crate::settings::{DOCUMENT_LANGUAGE, PROJECT_DOCUMENT_LANGUAGE};
        let phone_writes = [
            crate::supervisor::settings::NEW_ROLES_PERMISSION,
            DOCUMENT_LANGUAGE,
            PROJECT_DOCUMENT_LANGUAGE,
        ];
        // A paired phone has exact setting IDs in place of a generic `settings.*` grant.
        let open_to_phone = match request {
            Request::SettingsSet(set) => phone_writes.contains(&set.args.id.as_str()),
            Request::SettingsReset(reset) => phone_writes.contains(&reset.args.id.as_str()),
            Request::SettingsGet(get) => [
                crate::settings::CLEANUP_MODE,
                crate::settings::CLEANUP_DAYS,
                crate::settings::CLEANUP_PROJECT_MODE,
                DOCUMENT_LANGUAGE,
                PROJECT_DOCUMENT_LANGUAGE,
            ]
            .contains(&get.args.id.as_str()),
            _ => false,
        };
        if principal.kind == crate::wire::common::PrincipalKind::Phone && open_to_phone {
            return Ok(());
        }
        return Err(denied(caller.seat(), op, "owner_only"));
    }
    // A PM and a lead may ask for Write in Dialogue where they may start a role. Changing the
    // mode afterwards and writing in the dialogue stay with the person.
    let asks_dialogue = match request {
        Request::AgentStart(start) => {
            start.args.managed.is_some()
                && !matches!(caller.seat(), Some(ControlSet::Pm | ControlSet::Lead))
        }
        Request::AgentRelaunch(relaunch) => relaunch.args.managed.is_some(),
        _ => false,
    };
    if asks_dialogue {
        return Err(denied(caller.seat(), op, "owner_only"));
    }
    // The owner alone decides what a role asks of its client, on a start and on the saved role
    // (control.md 4.1). `role.set_profile` is in no set, so it is refused below. The likely event:
    // a PM that read a repository's text raises its own workers.
    let brings_profile = match request {
        Request::AgentStart(start) => start.args.profile.is_some(),
        Request::AgentRelaunch(relaunch) => relaunch.args.profile.is_some(),
        _ => false,
    };
    if brings_profile {
        return Err(denied(caller.seat(), op, "owner_only"));
    }
    let setting_id = match request {
        Request::SettingsSet(set) => Some(set.args.id.as_str()),
        Request::SettingsReset(reset) => Some(reset.args.id.as_str()),
        _ => None,
    };
    if let Some(setting) = setting_id
        .and_then(crate::settings::definition)
        .filter(|setting| setting.guard == "owner_only")
    {
        let mut refusal = denied(caller.seat(), op, "owner_only");
        refusal.details.insert("id".into(), json!(setting.id));
        refusal.message = if let Some(location) = &setting.managed_in {
            refusal.details.insert("managed_in".into(), json!(location));
            format!("Only the owner can change this. Manage it in {location}")
        } else {
            "Only the owner can change this.".into()
        };
        return Err(refusal);
    }
    let sandbox_target = match request {
        Request::RoleSetSandbox(call) => Some(call.args.role_id.as_str()),
        Request::AgentRelaunch(call) if call.args.sandbox.is_some() => {
            Some(call.args.role_id.as_str())
        }
        _ => None,
    };
    if sandbox_target.is_some() && principal.role_id.as_deref() == sandbox_target {
        return Err(denied(caller.seat(), op, "self"));
    }
    if matches!(request, Request::RoleSetSandbox(_)) && !control {
        return Err(denied(caller.seat(), op, "capability_required"));
    }
    match cell(caller.seat(), scoped_op(op, request)) {
        None => Err(denied(caller.seat(), op, "owner_only")),
        Some(b'-')
            if caller.seat().is_none()
                || matches!(
                    op,
                    "task.policy.set" | "task.not_done.seen" | "strictness.set"
                ) =>
        {
            Err(denied(caller.seat(), op, "owner_only"))
        }
        Some(b'-') => Err(denied(caller.seat(), op, "not_in_set")),
        Some(_) => Ok(()),
    }
}

pub(crate) fn denied(set: Option<ControlSet>, op: &str, reason: &str) -> Error<ErrorCode> {
    let mut details = json!({"op": op, "reason": reason});
    if let Some(set) = set {
        details["set"] = json!(set);
    }
    error(
        ErrorCode::PermissionDenied,
        "The caller cannot use this operation",
        false,
        details,
    )
}

pub(crate) fn started_by(principal: &Principal) -> ControlStartedBy {
    use crate::wire::common::PrincipalKind;
    match principal.kind {
        PrincipalKind::Role => ControlStartedBy::Role {
            role_id: principal.role_id.clone().expect("authenticated role id"),
        },
        PrincipalKind::Cli => ControlStartedBy::Cli,
        _ => ControlStartedBy::Owner,
    }
}

fn active_role(store: &Store, id: &str) -> Result<Option<AdapterRole>, Error<ErrorCode>> {
    Ok(store
        .role(id)
        .map_err(crate::store::dispatch_journal::at!())?
        .filter(|role| role.removed_at.is_none()))
}

fn role_in_scope(
    store: &Store,
    principal: &Principal,
    role: &AdapterRole,
    scope: u8,
) -> Result<bool, Error<ErrorCode>> {
    if principal.project_id.as_ref() != Some(&role.project_id) {
        return Ok(false);
    }
    let own = principal.role_id.as_deref();
    match scope {
        b'P' => Ok(true),
        b'S' => Ok(own == Some(&role.id)),
        b'T' => {
            let Some(control) = &role.control else {
                return Ok(false);
            };
            if !matches!(control.set, ControlSet::Worker | ControlSet::Reviewer) {
                return Ok(false);
            }
            match &control.started_by {
                ControlStartedBy::Owner => Ok(false),
                ControlStartedBy::Cli => Ok(true),
                ControlStartedBy::Role { role_id } => {
                    Ok(own == Some(role_id) || active_role(store, role_id)?.is_none())
                }
            }
        }
        b'L' => {
            let Some(caller) = active_role(store, own.unwrap_or_default())? else {
                return Ok(false);
            };
            if let Some(ControlStartedBy::Role { role_id }) =
                caller.control.as_ref().map(|control| &control.started_by)
                && active_role(store, role_id)?.is_some()
            {
                return Ok(role.id == *role_id);
            }
            Ok(role
                .control
                .as_ref()
                .is_some_and(|control| matches!(control.set, ControlSet::Lead | ControlSet::Pm)))
        }
        _ => Ok(false),
    }
}

pub(crate) fn asks_lead_promotion(principal: &Principal, args: &StartArgs) -> bool {
    principal.kind == crate::wire::common::PrincipalKind::Role
        && principal.set == Some(ControlSet::Pm)
        && args.cwd.is_none()
        && args
            .control
            .as_ref()
            .is_some_and(|control| control.set == ControlSet::Lead)
}

pub(crate) fn start_scope(
    store: &Store,
    principal: &Principal,
    args: &StartArgs,
    existing: Option<&AdapterRole>,
) -> Result<(), Error<ErrorCode>> {
    let op = "agent.start";
    let out = || denied(principal.set, op, "outside_scope");
    if principal.project_id.as_ref() != Some(&args.project_id) {
        return Err(out());
    }
    let scope = cell(principal.set, op).ok_or_else(out)?;
    let set = existing
        .and_then(|role| role.control.as_ref().map(|saved| saved.set))
        .or_else(|| args.control.as_ref().map(|control| control.set))
        .unwrap_or(ControlSet::Worker);
    if !matches!(scope, b'P' | b'T') {
        return Err(denied(principal.set, op, "not_in_set"));
    }
    if args.sandbox.is_some()
        && existing.is_some_and(|role| principal.role_id.as_deref() == Some(role.id.as_str()))
    {
        return Err(denied(principal.set, op, "self"));
    }
    // A role that ran before has a mode, and only the person changes it.
    if args.managed.is_some() && existing.is_some_and(|role| role.terminal_id.is_some()) {
        return Err(denied(principal.set, op, "owner_only"));
    }
    if scope == b'T'
        && (!matches!(set, ControlSet::Worker | ControlSet::Reviewer)
            || existing
                .map(|role| role_in_scope(store, principal, role, scope))
                .transpose()?
                == Some(false))
    {
        return Err(out());
    }
    if args.cwd.is_none()
        && matches!(set, ControlSet::Worker | ControlSet::Reviewer)
        && !asks_lead_promotion(principal, args)
    {
        return Err(error(
            ErrorCode::InvalidArgument,
            "A worker or reviewer needs a working directory",
            false,
            json!({"pointer": "/args/cwd"}),
        ));
    }
    if let Some(crate::wire::agents::AdapterCwd::Worktree { worktree_id }) = &args.cwd
        && !store
            .worktree(worktree_id)
            .map_err(|_| internal())?
            .is_some_and(|worktree| {
                worktree.project_id == args.project_id
                    && worktree.state == crate::wire::worktrees::State::Ready
            })
    {
        return Err(out());
    }
    Ok(())
}

/// Whether the caller's own role works in this folder: the main one for a role that has no other
/// (control.md 4.2).
fn works_in(
    store: &Store,
    principal: &Principal,
    tree: &WorktreeRecord,
) -> Result<bool, Error<ErrorCode>> {
    let Some(id) = &principal.role_id else {
        return Ok(false);
    };
    Ok(
        active_role(store, id)?.is_some_and(|role| match role.worktree_id {
            Some(own) => own == tree.id,
            None => tree.location == Location::Main,
        }),
    )
}

fn role_target(
    store: &Store,
    principal: &Principal,
    op: &str,
    scope: u8,
    id: &str,
) -> Result<bool, Error<ErrorCode>> {
    if matches!(
        op,
        "agent.stop" | "agent.relaunch" | "role.remove" | "role.reap"
    ) && principal.role_id.as_deref() == Some(id)
    {
        return Err(denied(principal.set, op, "self"));
    }
    let role = store
        .role_record(id, op == "role.reap")
        .map_err(|_| internal())?;
    match role {
        Some(role) => role_in_scope(store, principal, &role, scope),
        None => Ok(false),
    }
}

pub(crate) fn check_role_mutation(
    store: &Store,
    principal: &Principal,
    op: &str,
    role: &str,
) -> Result<(), Error<ErrorCode>> {
    if !matches!(
        principal.kind,
        crate::wire::common::PrincipalKind::Role | crate::wire::common::PrincipalKind::Cli
    ) || (principal.kind == crate::wire::common::PrincipalKind::Cli
        && principal.session.is_none()
        && cell(None, op) == Some(b'?'))
    {
        return Ok(());
    }
    let principal = current_set(store, principal)?;
    if let Some(scope @ (b'P' | b'T')) = cell(principal.set, op) {
        if role_target(store, &principal, op, scope, role)? {
            return Ok(());
        }
        return Err(denied(principal.set, op, "outside_scope"));
    }
    Err(denied(principal.set, op, "not_in_set"))
}

pub(crate) fn sandbox_preference(
    store: &Store,
    principal: &Principal,
    op: &str,
    role: &AdapterRole,
    explicit: Option<crate::wire::agents::SandboxMode>,
) -> Result<crate::wire::agents::SandboxPreference, Error<ErrorCode>> {
    use crate::wire::agents::{SandboxAuthority, SandboxMode, SandboxPreference};

    let saved = role.sandbox_preference();
    let Some(mode) = explicit else {
        return Ok(saved);
    };
    let principal = current_set(store, principal)?;
    let refusal = |reason| denied(principal.set, op, reason);
    let authority = match principal.kind {
        PrincipalKind::Owner | PrincipalKind::Phone => SandboxAuthority::Owner,
        PrincipalKind::Cli if principal.session.is_none() && op != "role.set_sandbox" => {
            // The outside CLI launch always requires owner approval before admission.
            SandboxAuthority::Owner
        }
        PrincipalKind::Role | PrincipalKind::Cli => {
            if principal.role_id.as_deref() == Some(role.id.as_str()) {
                return Err(refusal("self"));
            }
            let Some(scope @ (b'P' | b'T')) = cell(principal.set, "role.set_sandbox") else {
                return Err(refusal("not_in_set"));
            };
            if !role.control.as_ref().is_some_and(|control| {
                matches!(control.set, ControlSet::Worker | ControlSet::Reviewer)
            }) || !role_in_scope(store, &principal, role, scope)?
            {
                return Err(refusal("outside_scope"));
            }
            if let Some(role_id) = principal.role_id.clone() {
                SandboxAuthority::Role { role_id }
            } else {
                SandboxAuthority::Session {
                    project_id: role.project_id.clone(),
                    name: principal
                        .session
                        .clone()
                        .ok_or_else(|| refusal("owner_only"))?,
                }
            }
        }
        _ => return Err(refusal("owner_only")),
    };
    if authority != SandboxAuthority::Owner && saved.mode == SandboxMode::Worktree {
        if mode == SandboxMode::Worktree {
            return Ok(saved);
        }
        if saved.by.as_ref() != Some(&authority) {
            return Err(refusal(if saved.by == Some(SandboxAuthority::Owner) {
                "sandbox_set_by_owner"
            } else {
                "sandbox_set_by_other"
            }));
        }
    }
    Ok(SandboxPreference {
        mode,
        by: (mode == SandboxMode::Worktree).then_some(authority),
    })
}

pub(crate) fn current_set(
    store: &Store,
    principal: &Principal,
) -> Result<Principal, Error<ErrorCode>> {
    let mut principal = principal.clone();
    if let Some(id) = &principal.role_id {
        principal.set = active_role(store, id)?
            .and_then(|role| role.control)
            .map(|control| control.set);
        if principal.set.is_none() {
            return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
        }
    }
    Ok(principal)
}

fn terminal_target(
    store: &Store,
    principal: &Principal,
    op: &str,
    scope: u8,
    id: &str,
) -> Result<bool, Error<ErrorCode>> {
    let Some(tab) = store.terminal(id).map_err(|_| internal())? else {
        return Ok(false);
    };
    if let Some(role_id) = store.role_id(id).map_err(|_| internal())? {
        return role_target(store, principal, op, scope, &role_id);
    }
    Ok(scope == b'P' && tab.closed_at.is_none() && principal.project_id == tab.project_id)
}

pub(in crate::ipc) fn scope(
    store: &Store,
    caller: &Caller,
    principal: &Principal,
    op: &str,
    request: &Request,
    args: &JsonObject,
) -> Result<(), Error<ErrorCode>> {
    if matches!(caller, Caller::Owner) {
        return Ok(());
    }
    let out = || denied(caller.seat(), op, "outside_scope");
    let scope = cell(caller.seat(), scoped_op(op, request)).ok_or_else(out)?;
    if matches!(scope, b'R' | b'a' | b'?') || op == "control.context" {
        return Ok(());
    }
    let project = principal.project_id.as_deref().ok_or_else(out)?;
    let is_project = |value: Option<&str>| value == Some(project);
    let field = |key| args.get(key).and_then(Value::as_str);
    let project_is_live = store
        .project(project)
        .map_err(|_| internal())?
        .is_some_and(|project| project.removed_at.is_none());
    if !project_is_live {
        return Err(out());
    }
    let allowed = match request {
        Request::AgentStart(start) => {
            let existing = store
                .roles(Some(project), false)
                .map_err(|_| internal())?
                .into_iter()
                .find(|role| role.key == start.args.role.key);
            start_scope(store, principal, &start.args, existing.as_ref())?;
            if let Some(task) = &start.args.task {
                task_assignment_scope(store, caller, op, &task.task_id, project, b'H', false)?
            } else {
                true
            }
        }
        Request::AgentRelaunch(relaunch) => {
            if relaunch.args.handover.is_some() {
                return Err(denied(caller.seat(), op, "owner_only"));
            }
            role_target(store, principal, op, scope, &relaunch.args.role_id)?
        }
        Request::AgentStop(_)
        | Request::RoleRemove(_)
        | Request::RoleKeep(_)
        | Request::RoleSetSandbox(_)
        | Request::RoleRecoveryHistory(_) => role_target(
            store,
            principal,
            op,
            scope,
            field("role_id").ok_or_else(out)?,
        )?,
        Request::RoleReap(reap) => {
            if let Some(ids) = &reap.args.role_ids {
                for id in ids {
                    if !role_target(store, principal, op, scope, id)? {
                        return Err(out());
                    }
                }
            }
            is_project(Some(&reap.args.project_id))
        }
        Request::DialogueRead(_) | Request::TerminalRead(_) => terminal_target(
            store,
            principal,
            op,
            scope,
            field("terminal_id").ok_or_else(out)?,
        )?,
        Request::TerminalWait(wait) => {
            for watch in &wait.args.watch {
                if !terminal_target(store, principal, op, scope, &watch.terminal_id)? {
                    return Err(out());
                }
            }
            true
        }
        Request::WorktreeRemove(remove) => store
            .worktree(&remove.args.worktree_id)
            .map_err(|_| internal())?
            .is_some_and(|tree| tree.project_id == project),
        Request::WorktreeChanges(_) | Request::WorktreeCommits(_) => match store
            .worktree(field("worktree_id").ok_or_else(out)?)
            .map_err(|_| internal())?
            .filter(|tree| tree.project_id == project)
        {
            Some(tree) => scope == b'P' || works_in(store, principal, &tree)?,
            None => false,
        },
        Request::UsageSpend(_) | Request::UsageModels(_) => is_project(
            args.get("filter")
                .and_then(|filter| filter.get("project_id"))
                .and_then(Value::as_str),
        ),
        Request::TaskGet(call) => task_in_project(store, &call.args.task, project)?,
        Request::TaskDiff(call) => {
            call.args.project_id == project
                && task_id_in_project(store, &call.args.task_id, project)?
        }
        Request::TaskReport(call) => store
            .task_report(&call.args.report_id)
            .map_err(|_| internal())?
            .is_some_and(|(id, _)| id == project),
        Request::TaskEvents(call) => task_in_project(
            store,
            &TaskRef::Id {
                task_id: call.args.task_id.clone(),
            },
            project,
        )?,
        Request::TaskComment(call) => task_id_in_project(store, &call.args.task_id, project)?,
        Request::TaskUpdate(call)
            if call.args.head.is_none() && crate::tasks::is_solo(store, project)? =>
        {
            task_id_in_project(store, &call.args.task_id, project)?
        }
        Request::TaskArchive(call) => task_id_in_project(store, &call.args.task_id, project)?,
        Request::TaskReassign(reassign) => {
            let own = scope != b'S'
                || crate::tasks::caller_holder(caller).as_ref() == Some(&reassign.args.from);
            let mut targets = true;
            for id in reassign.args.task_ids.iter().flatten() {
                targets &= task_in_project(
                    store,
                    &TaskRef::Id {
                        task_id: id.clone(),
                    },
                    project,
                )?;
            }
            is_project(Some(&reassign.args.project_id)) && own && targets
        }
        Request::MergeCheck(merge) => {
            for id in &merge.args.task_ids {
                if !task_in_project(
                    store,
                    &TaskRef::Id {
                        task_id: id.clone(),
                    },
                    project,
                )? {
                    return Err(out());
                }
            }
            is_project(Some(&merge.args.project_id))
        }
        Request::MergeApprove(merge) => {
            for member in &merge.args.members {
                if !task_assignment_scope(
                    store,
                    caller,
                    op,
                    &member.task_id,
                    project,
                    scope,
                    false,
                )? {
                    return Err(out());
                }
            }
            is_project(Some(&merge.args.project_id))
        }
        Request::MergeRecord(merge) => {
            if let Some(receipt) = &merge.args.receipt_id {
                let task_ids = store
                    .merge_receipt_task_ids(project, receipt)
                    .map_err(|_| internal())?;
                if task_ids.is_empty() {
                    return Err(out());
                }
                for id in task_ids {
                    if !task_assignment_scope(store, caller, op, &id, project, scope, false)? {
                        return Err(out());
                    }
                }
            }
            for member in merge.args.members.iter().flatten() {
                if !task_assignment_scope(
                    store,
                    caller,
                    op,
                    &member.task_id,
                    project,
                    scope,
                    false,
                )? {
                    return Err(out());
                }
            }
            is_project(Some(&merge.args.project_id))
        }
        Request::TaskRecall(recall) => {
            let id = if let Some(dispatch) = &recall.args.queued_dispatch_id {
                store.task_for_dispatch(dispatch)
            } else {
                store.task_id_for_assignment(recall.args.assignment_id.as_deref().ok_or_else(out)?)
            }
            .map_err(|_| internal())?
            .ok_or_else(out)?;
            task_assignment_scope(store, caller, op, &id, project, scope, false)?
        }
        Request::EventWait(wait) => {
            use crate::wire::tasks::TaskWaitFor;
            for target in &wait.args.r#for {
                let allowed = match target {
                    TaskWaitFor::Ci { project_id, .. } => is_project(Some(project_id)),
                    TaskWaitFor::Task { task_id } => task_in_project(
                        store,
                        &TaskRef::Id {
                            task_id: task_id.clone(),
                        },
                        project,
                    )?,
                    TaskWaitFor::Delivered { message_id } => {
                        store
                            .task_mail_project(message_id)
                            .map_err(|_| internal())?
                            .as_deref()
                            == Some(project)
                    }
                    TaskWaitFor::Mail => true,
                };
                if !allowed {
                    return Err(out());
                }
            }
            true
        }
        Request::MailSend(send) => {
            if !is_project(Some(&send.args.project_id)) {
                return Err(out());
            }
            if let Some(task_id) = &send.args.task_id
                && !task_in_project(
                    store,
                    &TaskRef::Id {
                        task_id: task_id.clone(),
                    },
                    project,
                )?
            {
                return Err(out());
            }
            mail_scope(store, caller, principal, &send.args)?
        }
        Request::MailInbox(inbox) => match &inbox.args.task_id {
            Some(task_id) => task_in_project(
                store,
                &TaskRef::Id {
                    task_id: task_id.clone(),
                },
                project,
            )?,
            None => true,
        },
        Request::MailAck(ack) => {
            let holder = crate::tasks::caller_holder(caller).ok_or_else(out)?;
            for id in &ack.args.message_ids {
                if !store
                    .task_mail_is_for(id.as_str(), project, &holder)
                    .map_err(|_| internal())?
                {
                    return Err(out());
                }
            }
            true
        }
        _ if matches!(scope, b'H' | b'O' | b'B') => task_assignment_scope(
            store,
            caller,
            op,
            field("task_id").ok_or_else(out)?,
            project,
            scope,
            op == "task.reopen",
        )?,
        Request::ProjectCi(_)
        | Request::PickHoldList(_)
        | Request::PickHoldSet(_)
        | Request::PickHoldLift(_)
        | Request::PickExceptionRecord(_)
        | Request::PickHistory(_)
        | Request::ProjectRunShow(_)
        | Request::ProjectRunSet(_)
        | Request::ProjectRunClear(_)
        | Request::RoleList(_)
        | Request::TerminalList(_)
        | Request::WorktreeList(_)
        | Request::WorktreeCleanupPlan(_)
        | Request::WorktreeCleanupLog(_)
        | Request::WorktreeCreate(_)
        | Request::UsageLimits(_)
        | Request::TaskList(_)
        | Request::TaskCreate(_)
        | Request::SprintList(_)
        | Request::SprintGet(_)
        | Request::SprintCreate(_)
        | Request::SprintUpdate(_)
        | Request::SprintStart(_)
        | Request::SprintPreview(_)
        | Request::SprintComplete(_)
        | Request::TaskPolicyGet(_)
        | Request::StrictnessGet(_)
        | Request::StrictnessSet(_)
        | Request::MailList(_) => is_project(field("project_id")),
        _ if crate::wire::tasks::OPS.contains(&op) => return Err(crate::tasks::unsupported()),
        _ => false,
    };
    if allowed {
        return Ok(());
    }
    if let Request::TaskReturn(call) = request
        && let Caller::Role { role_id, .. } = caller
        && let Some(task) = store
            .task(&TaskRef::Id {
                task_id: call.args.task_id.clone(),
            })
            .map_err(|_| internal())?
            .filter(|task| task.summary.project_id == project)
        && let Some(entry) = store
            .task_dispatches(&task.summary.id)
            .map_err(|_| internal())?
            .into_iter()
            .find(|entry| {
                entry.state == TaskDispatchQueueState::Queued && entry.target_role_id == *role_id
            })
    {
        let key = task.summary.key;
        return Err(error(
            ErrorCode::Conflict,
            &format!("{key} is queued for this role. Return it after the assignment starts."),
            true,
            json!({"task_key": key, "reason": entry.reason}),
        ));
    }
    Err(out())
}

fn task_in_project(
    store: &Store,
    reference: &TaskRef,
    project: &str,
) -> Result<bool, Error<ErrorCode>> {
    Ok(store
        .task(reference)
        .map_err(|_| internal())?
        .is_some_and(|task| task.summary.project_id == project))
}

fn task_id_in_project(
    store: &Store,
    task_id: &str,
    project: &str,
) -> Result<bool, Error<ErrorCode>> {
    task_in_project(
        store,
        &TaskRef::Id {
            task_id: task_id.into(),
        },
        project,
    )
}

fn task_assignment_scope(
    store: &Store,
    caller: &Caller,
    op: &str,
    id: &str,
    project: &str,
    scope: u8,
    reopening: bool,
) -> Result<bool, Error<ErrorCode>> {
    let Some(holder) = crate::tasks::caller_holder(caller) else {
        return Ok(false);
    };
    let Some(task) = store
        .task(&TaskRef::Id { task_id: id.into() })
        .map_err(|_| internal())?
        .filter(|task| task.summary.project_id == project)
    else {
        return Ok(false);
    };
    // A task with no planner is open to a PM: an open one to act on, a closed one to reopen.
    if scope == b'H'
        && (reopening || task.summary.state == TaskState::Open)
        && crate::tasks::chain::may_succeed(store, caller, id)?
    {
        return Ok(true);
    }
    let assignments = store.task_assignments(id).map_err(|_| internal())?;
    let current = |a: &crate::wire::tasks::TaskAssignment| a.state == TaskAssignmentState::Open;
    let held = if reopening && task.summary.state == TaskState::Closed {
        let mut leaf = assignments.last();
        let mut found = false;
        while let Some(assignment) = leaf {
            if assignment.holder == holder
                && matches!(assignment.purpose, TaskPurpose::Plan | TaskPurpose::Lead)
            {
                found = true;
                break;
            }
            leaf = assignment
                .parent_id
                .as_ref()
                .and_then(|parent| assignments.iter().find(|entry| entry.id == *parent));
        }
        found
    } else {
        assignments
            .iter()
            .filter(|entry| current(entry) && entry.holder == holder)
            .any(|entry| match entry.purpose {
                TaskPurpose::Plan | TaskPurpose::Lead => matches!(scope, b'H' | b'B'),
                TaskPurpose::Work | TaskPurpose::Review => {
                    matches!(scope, b'O' | b'B') && matches!(caller, Caller::Role { .. })
                }
            })
    };
    if !held && scope == b'H' {
        return Err(outside_chain(store, caller, op, &task, &assignments)?);
    }
    Ok(held)
}

/// The refusal of a planner whom the chain shuts out of a task of its own project, with the
/// command that helps (control.md 6.3). A task nobody could help with keeps the plain refusal.
fn outside_chain(
    store: &Store,
    caller: &Caller,
    op: &str,
    task: &TaskRecord,
    assignments: &[TaskAssignment],
) -> Result<Error<ErrorCode>, Error<ErrorCode>> {
    let mut refusal = denied(caller.seat(), op, "outside_scope");
    let key = &task.summary.key;
    let open = |purpose| {
        assignments
            .iter()
            .find(|a| a.state == TaskAssignmentState::Open && a.purpose == purpose)
    };
    if let Some(planner) = open(TaskPurpose::Plan).or_else(|| open(TaskPurpose::Lead)) {
        let holder = holder_name(store, &planner.holder)?;
        refusal.message =
            if caller.seat() == Some(ControlSet::Pm) && planner.purpose == TaskPurpose::Plan {
                let caller = crate::tasks::caller_holder(caller).ok_or_else(internal)?;
                let you = holder_name(store, &caller)?;
                format!(
                    "{key} is held by {holder}, so nothing changed. To move it to yourself: \
                     ade task reassign {key} --from {holder} --to {you}"
                )
            } else {
                format!(
                    "{key} is held by {holder}, so nothing changed. Ask them: \
                     ade mail send --to {holder} --task {key} --text-file <file>"
                )
            };
        refusal
            .details
            .insert("holder".into(), json!(planner.holder));
    } else if caller.seat() != Some(ControlSet::Pm)
        && store
            .task_has_no_planner(&task.summary.id)
            .map_err(|_| internal())?
    {
        let pm = store
            .task_planning_holder(&task.summary.project_id, crate::supervisor::now())
            .map_err(|_| internal())?
            .filter(|(_, purpose)| *purpose == TaskPurpose::Plan);
        refusal.message = if let Some((pm, _)) = pm {
            let pm = holder_name(store, &pm)?;
            format!(
                "{key} has no PM or lead on it, and only a PM can take it over. Ask: \
                 ade mail send --to {pm} --task {key} --text-file <file>"
            )
        } else {
            format!("{key} has no PM or lead on it. Only the owner can act on it.")
        };
    } else {
        return Ok(refusal);
    }
    refusal.details.insert("task_key".into(), json!(key));
    Ok(refusal)
}

/// A holder as a command line names it.
fn holder_name(store: &Store, holder: &TaskHolder) -> Result<String, Error<ErrorCode>> {
    Ok(match holder {
        TaskHolder::Role { role_id } => active_role(store, role_id)?.ok_or_else(internal)?.key,
        TaskHolder::Cli { session } => format!("session:{session}"),
    })
}

fn mail_scope(
    store: &Store,
    caller: &Caller,
    principal: &Principal,
    args: &crate::wire::tasks::MailSendArgs,
) -> Result<bool, Error<ErrorCode>> {
    use crate::{
        tasks::mail,
        wire::tasks::{TaskHolder, TaskMailTo},
    };
    let direct_reply = mail::is_direct_reply(caller, args);
    let standing = matches!(
        caller.seat(),
        Some(ControlSet::Pm | ControlSet::Lead | ControlSet::Duty)
    );
    let role = match &args.to {
        TaskMailTo::Role { role_id } => active_role(store, role_id)?,
        TaskMailTo::RoleKey { key } => store
            .roles(Some(&args.project_id), false)
            .map_err(|_| internal())?
            .into_iter()
            .find(|role| role.key == *key),
        TaskMailTo::Cli { session } => {
            if principal.session.as_ref() == Some(session) {
                return Err(denied(caller.seat(), "mail.send", "self"));
            }
            let allowed = standing
                || (direct_reply
                    && mail::reply_sender(store, caller, args)?
                        == Some(TaskHolder::Cli {
                            session: session.clone(),
                        }));
            return Ok(allowed
                && store
                    .has_control_mailbox(&args.project_id, session, crate::supervisor::now())
                    .map_err(|_| internal())?);
        }
        TaskMailTo::Owner => return Ok(caller.seat() == Some(ControlSet::Pm)),
        TaskMailTo::Dispatcher => return Ok(true), // The mailbox handler resolves the caller's assignment.
    };
    let Some(role) = role.filter(|role| role.project_id == args.project_id) else {
        return Ok(false);
    };
    if principal.role_id.as_ref() == Some(&role.id) {
        return Err(denied(caller.seat(), "mail.send", "self"));
    }
    if standing || role_in_scope(store, principal, &role, b'L')? {
        return Ok(true);
    }
    // The chain of any task the caller holds (tasks.md 3.1), named or not.
    let held = match principal.role_id.as_deref() {
        Some(own) => store.task_open_for_role(own).map_err(|_| internal())?,
        None => Vec::new(),
    };
    for task_id in args.task_id.iter().chain(&held) {
        if !task_assignment_scope(
            store,
            caller,
            "mail.send",
            task_id,
            &args.project_id,
            b'O',
            false,
        )? {
            continue;
        }
        if store
            .task_assignments(task_id)
            .map_err(|_| internal())?
            .iter()
            .any(|assignment| {
                assignment.state == TaskAssignmentState::Open
                    && matches!(&assignment.holder, TaskHolder::Role { role_id } if *role_id == role.id)
            })
        {
            return Ok(true);
        }
    }
    Ok(direct_reply
        && mail::reply_sender(store, caller, args)? == Some(TaskHolder::Role { role_id: role.id }))
}

fn feature_enabled(features: Features, op: &str) -> bool {
    (!crate::wire::agents::OPS.contains(&op) || features.agents)
        && (!(op.starts_with("control.")
            || matches!(
                op,
                "role.keep" | "role.reap" | "role.set_sandbox" | "terminal.read" | "terminal.wait"
            ))
            || features.control)
        && (!crate::wire::usage::OPS.contains(&op) || features.usage)
        && (!crate::wire::tasks::OPS.contains(&op) || features.tasks)
        && (op != crate::wire::tasks::DIFF_OP || features.task_diff)
        && (op != crate::wire::tasks::NOT_DONE_OP || features.not_done)
        && (!crate::wire::strictness::OPS.contains(&op) || features.strictness)
        && (op != "agent.start with task" || features.tasks)
        && (!crate::wire::project_run::OPS.contains(&op) || features.project_run)
        && (!crate::wire::worktrees::CLEANUP_OPS.contains(&op) || features.worktree_cleanup)
        && (op != crate::wire::worktrees::CHANGES_OP || features.worktree_changes)
        && (op != crate::wire::worktrees::COMMITS_OP || features.worktree_commits)
}

pub(in crate::ipc) fn welcome(
    service: &crate::supervisor::Service,
    principal: &Principal,
    binding: &Binding,
    features: Features,
) -> Vec<Grant> {
    if principal.via == AuthScheme::Peer {
        let Some((terminal_id, generation)) = &binding.generation else {
            return Vec::new();
        };
        let scope = Scope::Generation {
            terminal_id: terminal_id.clone(),
            generation: *generation,
        };
        return [
            (features.agents, "adapter.report"),
            (features.control, crate::wire::control::COMPACTION_OP),
            (features.agents, crate::wire::agents::PROMPT_CONTEXT_OP),
            (features.agents, crate::wire::agents::STOP_CONTEXT_OP),
        ]
        .into_iter()
        .filter(|(enabled, _)| *enabled)
        .map(|(_, op)| Grant {
            ops: vec![op.into()],
            scope: scope.clone(),
        })
        .collect();
    }
    let owner_pages = features.owner_pages
        && principal.kind == PrincipalKind::Role
        && principal.via == AuthScheme::RoleCapability;
    let solo_planner = features.tasks
        && principal.kind == PrincipalKind::Cli
        && principal.session.is_some()
        && matches!(principal.set, Some(ControlSet::Pm | ControlSet::Lead))
        && principal.project_id.as_ref().is_some_and(|project| {
            service.store_handle().is_some_and(|store| {
                let store = store.lock().expect("store poisoned");
                crate::tasks::is_solo(&store, project).unwrap_or(false)
                    && store.project(project).is_ok_and(|record| {
                        record.is_some_and(|record| record.removed_at.is_none())
                    })
            })
        });
    let mut grants: Vec<Grant> = Vec::new();
    if owner_pages
        && let Some(project) = &principal.project_id
        && let Some(set) = principal.set
    {
        let scope = Scope::Project {
            project_id: project.clone(),
        };
        for op in ["proposal.list", "proposal.get", "decision.list"] {
            add_grant(&mut grants, op, &scope);
        }
        // The two sets the dispatch of these pages lets write (owner-pages.md, "Grants").
        if matches!(set, ControlSet::Pm | ControlSet::Lead) {
            for op in crate::wire::owner_pages::WRITES {
                add_grant(&mut grants, op, &scope);
            }
        }
    }
    for op in TABLE.iter().flat_map(|row| row.ops.iter().copied()) {
        if op == "agent.start with task" || !feature_enabled(features, op) {
            continue;
        }
        let Some(scope) = cell(principal.set, op).and_then(|cell| match cell {
            b'a' | b'?' => Some(Scope::All),
            b'R' => Some(Scope::Requester),
            b'S' => Some(
                principal
                    .role_id
                    .as_ref()
                    .map_or(Scope::Requester, |id| Scope::Role {
                        role_id: id.clone(),
                    }),
            ),
            b'P' | b'M' => principal.project_id.as_ref().map(|id| Scope::Project {
                project_id: id.clone(),
            }),
            b'H' if op == "task.update" && solo_planner => {
                principal.project_id.as_ref().map(|id| Scope::Project {
                    project_id: id.clone(),
                })
            }
            b'T' => principal.project_id.as_ref().map(|id| Scope::Team {
                project_id: id.clone(),
                role_id: principal.role_id.clone(),
            }),
            b'L' => principal.role_id.as_ref().map(|id| Scope::Leads {
                role_id: id.clone(),
            }),
            _ => None, // Task-specific grants depend on a live assignment.
        }) else {
            continue;
        };
        add_grant(&mut grants, op, &scope);
    }
    if features.tasks
        && let Some(project) = &principal.project_id
        && let Some(holder) = principal
            .role_id
            .as_ref()
            .map(|role_id| crate::wire::tasks::TaskHolder::Role {
                role_id: role_id.clone(),
            })
            .or_else(|| {
                principal
                    .session
                    .as_ref()
                    .map(|session| crate::wire::tasks::TaskHolder::Cli {
                        session: session.clone(),
                    })
            })
        && let Some(store) = service.store_handle()
        && let Ok(assignments) = store
            .lock()
            .expect("store poisoned")
            .task_grant_targets(project, &holder)
    {
        for (task, purpose) in assignments {
            let planning = matches!(purpose, TaskPurpose::Lead | TaskPurpose::Plan);
            let scope = Scope::Task {
                project_id: project.clone(),
                task,
            };
            for op in TABLE
                .iter()
                .flat_map(|row| row.ops.iter().copied())
                .filter(|op| match cell(principal.set, op) {
                    Some(b'H') => planning,
                    Some(b'O') => !planning && principal.role_id.is_some(),
                    Some(b'B') => planning || principal.role_id.is_some(),
                    _ => false,
                })
            {
                let op = if op == "agent.start with task" {
                    "agent.start"
                } else {
                    op
                };
                add_grant(&mut grants, op, &scope);
            }
        }
    }
    grants
}

fn add_grant(grants: &mut Vec<Grant>, op: &str, scope: &Scope) {
    if let Some(grant) = grants.iter_mut().find(|grant| grant.scope == *scope) {
        if !grant.ops.iter().any(|item| item == op) {
            grant.ops.push(op.into());
        }
    } else {
        grants.push(Grant {
            ops: vec![op.into()],
            scope: scope.clone(),
        });
    }
}

pub(in crate::ipc) fn context(
    store: &Store,
    principal: &Principal,
    features: Features,
) -> Result<ContextResult, Error<ErrorCode>> {
    let project = if let Some(id) = &principal.project_id {
        let row = store
            .project(id)
            .map_err(|_| internal())?
            .filter(|row| row.removed_at.is_none())
            .ok_or_else(|| denied(principal.set, "control.context", "outside_scope"))?;
        Some(ControlProject {
            agent_mode: store
                .agent_mode(id)
                .map_err(|_| internal())?
                .ok_or_else(internal)?,
            id: row.id,
            key: row.key,
            name: row.name,
            path: row.path,
            default_branch: row.default_branch,
        })
    } else {
        None
    };
    let role = principal
        .role_id
        .as_ref()
        .map(|id| active_role(store, id))
        .transpose()?
        .flatten();
    let operations = TABLE
        .iter()
        .flat_map(|row| row.ops.iter().copied())
        // `agent.start with task` is `agent.start` with a scope of its own, and no operation.
        .filter(|op| *op != "agent.start with task" && feature_enabled(features, op))
        .filter_map(|op| {
            let owner = principal.kind == PrincipalKind::Owner;
            let access = match cell(principal.set, op)? {
                // The owner has no mailbox, and a session holds no work and no review
                // (tasks.md 7.3).
                _ if owner && op == "mail.inbox" => return None,
                _ if owner => b'a',
                b'O' if principal.role_id.is_none() => return None,
                access => access,
            };
            (access != b'-').then(|| ControlOperation {
                op: op.into(),
                ask: (access == b'?' || (op == SET_OP && access != b'a')).then_some(true),
            })
        })
        .collect();
    Ok(ContextResult {
        principal: principal.clone(),
        project,
        role,
        operations,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    #[test]
    fn managed_dialogue_requires_the_desktop_owner_or_a_paired_phone() {
        let terminal = "01a254bc-f780-7006-8006-5eed00000006";
        let role = "01a254bc-f780-7009-8009-5eed00000009";
        let project = "01a254bc-f780-7001-8001-5eed00000001";
        let owner = crate::ipc::owner_principal(AuthScheme::Peer);
        let phone = Principal {
            kind: PrincipalKind::Phone,
            via: AuthScheme::PhoneSession,
            device_id: Some(terminal.into()),
            ..owner.clone()
        };
        let pairing = Principal {
            kind: PrincipalKind::Pairing,
            via: AuthScheme::PhonePairing,
            ..owner.clone()
        };
        for (op, args) in [
            (
                "dialogue.turn",
                json!({"terminal_id": terminal, "expect_generation": 1, "action": {"kind": "status"}}),
            ),
            (
                "agent.start",
                json!({"project_id": project, "client": "claude_code", "role": {"key": "worker", "title": "Worker"}, "cwd": {"kind": "project"}, "managed": true}),
            ),
            (
                "agent.relaunch",
                json!({"role_id": role, "expect_generation": 1, "session": "resume", "managed": false}),
            ),
        ] {
            let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
            if op != "dialogue.turn" {
                frame["op_id"] = json!("01a254c1-8b60-7100-8100-5eed00000100");
            }
            let request = serde_json::from_value(frame).unwrap();
            for principal in [&owner, &phone] {
                assert!(coarse(&Caller::Owner, principal, op, &request, true).is_ok());
            }
            assert!(coarse(&Caller::Owner, &pairing, op, &request, true).is_err());
            for seat in [
                ControlSet::Pm,
                ControlSet::Lead,
                ControlSet::Duty,
                ControlSet::Worker,
                ControlSet::Reviewer,
                ControlSet::Agent,
            ] {
                let role_caller = Caller::Role {
                    role_id: role.into(),
                    terminal_id: terminal.into(),
                    generation: 1,
                    seat,
                };
                let role_principal = Principal {
                    kind: PrincipalKind::Role,
                    via: AuthScheme::RoleCapability,
                    set: Some(seat),
                    ..owner.clone()
                };
                let cli = Caller::Cli {
                    project_id: None,
                    seat: Some(seat),
                    session: None,
                };
                let cli_principal = Principal {
                    kind: PrincipalKind::Cli,
                    ..role_principal.clone()
                };
                for (caller, principal) in [(&role_caller, &role_principal), (&cli, &cli_principal)]
                {
                    if op == "agent.start" && matches!(seat, ControlSet::Pm | ControlSet::Lead) {
                        assert!(coarse(caller, principal, op, &request, true).is_ok());
                        continue;
                    }
                    let refusal = coarse(caller, principal, op, &request, true).unwrap_err();
                    assert_eq!(refusal.code, ErrorCode::PermissionDenied);
                    assert_eq!(refusal.details["reason"], "owner_only");
                }
            }
        }
    }

    #[test]
    fn a_command_without_a_session_cannot_start_a_role_in_dialogue() {
        let caller = Caller::Cli {
            project_id: None,
            seat: None,
            session: None,
        };
        let principal = Principal {
            kind: PrincipalKind::Cli,
            via: AuthScheme::CliApproval,
            ..crate::ipc::owner_principal(AuthScheme::Peer)
        };
        let request = serde_json::from_value(json!({
            "t": "req", "id": 1, "op": "agent.start",
            "op_id": "01a254c1-8b60-7100-8100-5eed00000100",
            "args": {
                "project_id": "01a254bc-f780-7001-8001-5eed00000001", "client": "claude_code",
                "role": {"key": "worker", "title": "Worker"}, "cwd": {"kind": "project"},
                "managed": true,
            },
        }))
        .unwrap();
        let refusal = coarse(&caller, &principal, "agent.start", &request, true).unwrap_err();
        assert_eq!(refusal.details["reason"], "owner_only");
    }

    #[test]
    fn project_mode_setting_is_owner_only() {
        let seat = ControlSet::Worker;
        let caller = Caller::Role {
            role_id: "worker".into(),
            terminal_id: "terminal".into(),
            generation: 1,
            seat,
        };
        let principal = Principal {
            kind: crate::wire::common::PrincipalKind::Role,
            via: AuthScheme::RoleCapability,
            set: Some(seat),
            ..crate::ipc::owner_principal(AuthScheme::Peer)
        };

        for (op, args) in [
            (
                "settings.set",
                json!({"id": "agent_mode", "value": "single"}),
            ),
            ("settings.reset", json!({"id": "agent_mode"})),
        ] {
            let request = serde_json::from_value(json!({
                "t": "req",
                "id": 1,
                "op": op,
                "args": args,
            }))
            .unwrap();
            let error =
                coarse(&caller, &principal, op, &request, true).expect_err("worker changed mode");
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.details.get("reason"), Some(&json!("owner_only")));
        }
    }

    #[test]
    fn settings_writes_to_managed_policy_are_owner_only_for_every_seat() {
        use crate::wire::common::PrincipalKind;

        for (op, args) in [
            ("settings.set", json!({"id": "task_policy", "value": null})),
            ("settings.reset", json!({"id": "task_policy"})),
        ] {
            let request = serde_json::from_value(json!({
                "t": "req",
                "id": 1,
                "op": op,
                "args": args,
            }))
            .unwrap();
            let owner = crate::ipc::owner_principal(AuthScheme::Peer);
            assert!(coarse(&Caller::Owner, &owner, op, &request, true).is_ok());

            for seat in [
                Some(ControlSet::Pm),
                Some(ControlSet::Lead),
                Some(ControlSet::Duty),
                Some(ControlSet::Worker),
                Some(ControlSet::Reviewer),
                Some(ControlSet::Agent),
                None,
            ] {
                let caller = Caller::Cli {
                    project_id: None,
                    seat,
                    session: None,
                };
                let principal = Principal {
                    kind: PrincipalKind::Cli,
                    set: seat,
                    ..owner.clone()
                };
                let error = coarse(&caller, &principal, op, &request, true)
                    .expect_err("task_policy writes must require the owner");
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.details.get("reason"), Some(&json!("owner_only")));
            }
        }
    }

    #[test]
    fn the_terminal_history_setting_is_owner_only_for_every_delegated_seat() {
        use crate::wire::common::PrincipalKind;

        // ADE-193 (core-ipc 24.1): the local owner changes it; a role tab or an
        // external CLI session of any seat is refused.
        for (op, args) in [
            (
                "settings.set",
                json!({"id": "terminal_history_lines", "value": 2500}),
            ),
            ("settings.reset", json!({"id": "terminal_history_lines"})),
        ] {
            let request = serde_json::from_value(json!({
                "t": "req",
                "id": 1,
                "op": op,
                "args": args,
            }))
            .unwrap();
            let owner = crate::ipc::owner_principal(AuthScheme::Peer);
            assert!(coarse(&Caller::Owner, &owner, op, &request, true).is_ok());

            for seat in [
                ControlSet::Pm,
                ControlSet::Lead,
                ControlSet::Duty,
                ControlSet::Worker,
                ControlSet::Reviewer,
                ControlSet::Agent,
            ] {
                let role = Caller::Role {
                    role_id: "worker".into(),
                    terminal_id: "terminal".into(),
                    generation: 1,
                    seat,
                };
                let principal = Principal {
                    kind: PrincipalKind::Role,
                    via: AuthScheme::RoleCapability,
                    set: Some(seat),
                    ..owner.clone()
                };
                let error = coarse(&role, &principal, op, &request, true)
                    .expect_err("a role tab changed the terminal history");
                assert_eq!(error.details.get("reason"), Some(&json!("owner_only")));

                let cli = Caller::Cli {
                    project_id: None,
                    seat: Some(seat),
                    session: None,
                };
                let principal = Principal {
                    kind: PrincipalKind::Cli,
                    set: Some(seat),
                    ..owner.clone()
                };
                let error = coarse(&cli, &principal, op, &request, true)
                    .expect_err("a CLI session changed the terminal history");
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.details.get("reason"), Some(&json!("owner_only")));
            }
        }
    }

    pub(in crate::ipc::control) fn contract_rows() -> BTreeMap<String, Vec<u8>> {
        let control = include_str!("../../../../../docs/contracts/control.md");
        let tasks = include_str!("../../../../../docs/contracts/tasks.md");
        let rows = |source: &'static str, begin, end| {
            source
                .split_once(begin)
                .unwrap()
                .1
                .split_once(end)
                .unwrap()
                .0
                .lines()
                .filter(|line| line.starts_with("| `"))
        };
        rows(control, "### 4.3 The sets", "### 4.4 Owner only")
            .chain(rows(tasks, "### 7.3 Who may call what", "### 7.4 Events"))
            .flat_map(|row| {
                let parts: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
                let expected = parts[1..]
                    .iter()
                    .map(|value| match *value {
                        "P" => b'P',
                        "T" => b'T',
                        "S" => b'S',
                        "L" => b'L',
                        "own" => b'R',
                        "H" => b'H',
                        "O" => b'O',
                        "H, O" => b'B',
                        "3.1" => b'M',
                        "all" | "yes" => b'a',
                        "ask" => b'?',
                        "no" => b'-',
                        value => panic!("Unknown scope {value}"),
                    })
                    .collect::<Vec<_>>();
                parts[0]
                    .replace("`agent.start` with `task`", "`agent.start with task`")
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .map(|op| (op.to_owned(), expected.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn operation_matrix_matches_both_contracts_and_the_phone_list() {
        let expected = contract_rows();
        let actual: BTreeSet<_> = TABLE
            .iter()
            .flat_map(|row| row.ops.iter().copied())
            .collect();
        assert_eq!(actual, expected.keys().map(String::as_str).collect());
        let sets = [
            Some(ControlSet::Pm),
            Some(ControlSet::Lead),
            Some(ControlSet::Duty),
            Some(ControlSet::Worker),
            Some(ControlSet::Reviewer),
            Some(ControlSet::Agent),
            None,
        ];
        for (op, matrix) in expected {
            for (column, seat) in sets.into_iter().enumerate() {
                assert_eq!(cell(seat, &op), Some(matrix[column]), "{op} {seat:?}");
            }
        }

        let owner = crate::ipc::owner_principal(AuthScheme::Peer);
        let phone = Principal {
            kind: crate::wire::common::PrincipalKind::Phone,
            via: AuthScheme::PhoneSession,
            ..owner.clone()
        };
        let phone_extension: BTreeSet<_> = [
            "control.approval.list",
            "control.approval.decide",
            "control.session.list",
            "control.session.end",
            "control.overage.list",
            "control.overage.set",
            "role.set_control",
            "project.set_agent_mode",
            "role.keep",
            "role.reap",
            "terminal.read",
            "terminal.wait",
        ]
        .into_iter()
        .collect();
        assert_eq!(
            crate::wire::control::PHONE_OPS
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            phone_extension
        );
        let phone_speech = ["speech.state", "speech.speak", "speech.next", "speech.stop"];
        for op in ["speech.download", "speech.cancel_download", "speech.delete"] {
            assert!(!crate::ipc::granted(&phone, op), "{op}");
        }
        for line in include_str!("../../wire/requests.rs").lines() {
            let Some((_, operation)) = line.split_once(" => \"") else {
                continue;
            };
            let (op, _) = operation.split_once('"').unwrap();
            assert!(crate::ipc::granted(&owner, op), "{op}");
            let phone_allowed = !matches!(
                op,
                "lan.status"
                    | "lan.configure"
                    | "lan.pairing_code"
                    | "core.reload_environment"
                    | "mail.inbox"
            ) && (crate::ipc::PHONE_OPS.contains(&op)
                || crate::wire::agents::OPS.contains(&op)
                || matches!(op, "agent.refused_start.get" | "agent.refused_start.dismiss")
                || crate::wire::accounts::OPS.contains(&op)
                || op == crate::wire::accounts::PACE_SET // Negotiated phone grant, core IPC §14.4.
                || op == "account.model_options_refresh" // Negotiated phone grant, core IPC §14.3.
                || op == "attachment.put" // Paired phone grant, control.md § attachments.
                || phone_speech.contains(&op)
                || crate::wire::projects::CREATE_OPS.contains(&op)
                || crate::wire::usage::OPS.contains(&op)
                || crate::wire::tasks::OPS.contains(&op));
            assert_eq!(crate::ipc::granted(&phone, op), phone_allowed, "{op}");
            if !actual.contains(op) {
                for seat in sets {
                    assert_eq!(cell(seat, op), None, "{op} {seat:?}");
                }
            }
        }
    }
}
