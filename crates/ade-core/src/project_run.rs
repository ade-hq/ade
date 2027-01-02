//! The project button stores a proposal. Only an owner start can execute it.
use std::sync::{Arc, Mutex};

use ade_platform::{ExitStatus, ShellKind};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ipc::{Receipt, error, internal, not_found, object},
    store::{
        Change, Completion, EndReason, GenerationRecord, OperationProgress, Store, TerminalRecord,
        tasks::NewMail,
    },
    supervisor::{Service, now, project_view},
    wire::{
        JsonObject,
        agents::{AdapterAgentMode, AdapterRole},
        common::{Error, ErrorCode, Principal},
        events::SubscriptionData,
        project_run::{Agent, Checkout, SetArgs, StartArgs, StopArgs, Terms},
        tasks::{TaskActor, TaskMailDeliveryState, TaskMailKind, TaskMailbox},
        terminals::{CloseArgs, Cwd, ShellArgs, State as TerminalState},
        worktrees,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    revision: String,
    label: String,
    command: String,
    worktree_id: Option<String>,
    last_cwd: String,
    bound_by: Option<Agent>,
    bound_at: i64,
    consent: Option<Terms>,
}

impl Binding {
    /// The task folder Run starts in. `None`: the project's own folder.
    pub(crate) fn worktree(&self) -> Option<&str> {
        self.worktree_id.as_deref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Active,
    Succeeded,
    Failed,
    Stopped,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) terminal_id: Option<String>,
    pub(crate) mail_id: Option<String>,
    binding: Binding,
    cwd: String,
    state: State,
    finished_at: Option<i64>,
    exit_code: Option<u32>,
    signal: Option<String>,
    start_error: Option<String>,
    recipient: Option<Agent>,
    pending: Option<String>,
}

pub(crate) struct Launch {
    binding: Binding,
    terms: Terms,
    project: String,
    id: String,
    pub(crate) cwd: Cwd,
    pub(crate) shell: Option<ShellArgs>,
}

impl Launch {
    pub(crate) fn label(&self) -> &str {
        &self.binding.label
    }

    pub(crate) fn admission(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
    ) -> Result<(Binding, Run)> {
        self.recheck(service, store)?;
        if row.project_id.as_deref() != Some(&self.project)
            || row.cwd != self.terms.cwd
            || Some(row.shell.program.as_str()) != self.terms.shell.as_deref()
        {
            return Err(changed());
        }
        Ok((self.binding.clone(), self.run(Some(row.id.clone()))))
    }

    fn recheck(&self, service: &Service, store: &Store) -> Result<()> {
        let latest = store.run_binding(&self.project).map_err(|_| internal())?;
        let binding = latest
            .filter(|binding| binding.revision == self.binding.revision)
            .ok_or_else(changed)?;
        if terms(service, store, &self.project, &binding)? != self.terms {
            return Err(changed());
        }
        require_idle(store, &self.project)
    }

    fn run(&self, terminal_id: Option<String>) -> Run {
        Run {
            id: self.id.clone(),
            project_id: self.project.clone(),
            terminal_id,
            binding: self.binding.clone(),
            cwd: self.terms.cwd.clone(),
            state: State::Active,
            finished_at: None,
            exit_code: None,
            signal: None,
            start_error: None,
            mail_id: None,
            recipient: None,
            pending: None,
        }
    }
}

fn project(store: &Store, id: &str) -> Result<crate::store::ProjectRecord> {
    store
        .project(id)
        .map_err(|_| internal())?
        .filter(|project| project.removed_at.is_none())
        .ok_or_else(|| not_found("project", id))
}

fn changed() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The command or checkout changed",
        false,
        json!({"reason":"run_changed"}),
    )
}

fn active(store: &Store, run: &Run) -> Result<bool> {
    if run.state != State::Active {
        return Ok(false);
    }
    let Some(id) = &run.terminal_id else {
        return Ok(false);
    };
    Ok(store
        .terminal(id)
        .map_err(|_| internal())?
        .is_some_and(|row| {
            matches!(row.state, TerminalState::Starting | TerminalState::Running)
                && row.generation == 1
        }))
}

fn require_idle(store: &Store, id: &str) -> Result<()> {
    if let Some(run) = store.latest_run(id).map_err(|_| internal())?
        && active(store, &run)?
    {
        return Err(error(
            ErrorCode::Conflict,
            "The project command is running",
            false,
            json!({"reason":"run_active","terminal_id":run.terminal_id}),
        ));
    }
    Ok(())
}

fn agent(role: &AdapterRole) -> Agent {
    Agent {
        role_id: role.id.clone(),
        title: role.shown_title().into(),
        client: role.client,
    }
}

fn author(store: &Store, principal: &Principal, project: &str) -> Result<Option<AdapterRole>> {
    let Some(id) = &principal.role_id else {
        return Ok(None);
    };
    store
        .role(id)
        .map_err(|_| internal())?
        .filter(|role| role.project_id == project && role.removed_at.is_none())
        .map(Some)
        .ok_or_else(|| not_found("role", id))
}

fn checkout_path(store: &Store, project_id: &str, binding: &Binding) -> Result<String> {
    if let Some(id) = &binding.worktree_id {
        return Ok(store
            .worktree(id)
            .map_err(|_| internal())?
            .filter(|tree| tree.project_id == project_id)
            .and_then(|tree| tree.canonical_path.map(|path| path.as_str().to_owned()))
            .unwrap_or_else(|| binding.last_cwd.clone()));
    }
    Ok(project(store, project_id)?
        .canonical_path
        .as_str()
        .to_owned())
}

fn terms(service: &Service, store: &Store, project: &str, binding: &Binding) -> Result<Terms> {
    Ok(Terms {
        cwd: checkout_path(store, project, binding)?,
        shell: service
            .platform
            .shells
            .default_shell()
            .ok()
            .map(|shell| shell.program.to_string_lossy().into_owned()),
    })
}

fn receipt_scope(receipt: &Receipt, project: &str) -> Receipt {
    let mut request = receipt.request.clone();
    request.scope.project_id = Some(project.into());
    Receipt { request }
}

fn complete(
    store: &mut Store,
    receipt: &Receipt,
    changes: &[Change<'_>],
    completion: &Completion,
) -> Result<JsonObject> {
    Ok(receipt
        .admit_completed(
            store,
            &OperationProgress {
                phase: None,
                plan: None,
                trees: Vec::new(),
                unit_kind: None,
                survivors: crate::wire::terminals::Survivors::None,
            },
            changes,
            completion,
        )?
        .unwrap_or_default())
}

pub(crate) fn show(service: &Service, store: &Store, id: &str) -> Result<JsonObject> {
    project(store, id)?;
    let binding = store.run_binding(id).map_err(|_| internal())?
        .map(|binding| -> Result<_> {
            let terms = terms(service, store, id, &binding)?;
            Ok(json!({
                "revision":binding.revision,"label":binding.label,"command":binding.command,
                "worktree_id":binding.worktree_id,"bound_by":binding.bound_by,"bound_at":binding.bound_at,
                "confirmed": binding.consent.as_ref() == Some(&terms),"terms": terms
            }))
        }).transpose()?;
    let run = store
        .latest_run(id)
        .map_err(|_| internal())?
        .map(|run| -> Result<_> {
            let mail = run
                .mail_id
                .as_deref()
                .map(|id| store.mail(id))
                .transpose()
                .map_err(|_| internal())?
                .flatten();
            let delivery = match mail.map(|mail| mail.delivery.state) {
                Some(TaskMailDeliveryState::Delivered | TaskMailDeliveryState::Acked) => {
                    "delivered"
                }
                Some(TaskMailDeliveryState::Failed) => "failed",
                Some(TaskMailDeliveryState::Queued) => {
                    let live = run
                        .recipient
                        .as_ref()
                        .map(|agent| running_role(store, &agent.role_id))
                        .transpose()?
                        .unwrap_or(false);
                    if live { "queued" } else { "offline" }
                }
                None if run.pending.is_some() => "offline",
                None => "none",
            };
            let state = if run.state == State::Active && !active(store, &run)? {
                State::Interrupted
            } else {
                run.state
            };
            let mut result = json!({
                "id":run.id,"terminal_id":run.terminal_id,"state":state,"exit_code":run.exit_code,
                "signal":run.signal,"finished_at":run.finished_at,"start_error":run.start_error,
                "delivery":delivery,"recipient":run.recipient
            });
            if state == State::Succeeded
                && let (Some(terminal), Some(end)) = (&run.terminal_id, run.finished_at)
                && let Some(generation) = store.generation(terminal, 1).map_err(|_| internal())?
            {
                result["duration_ms"] = json!(end.saturating_sub(generation.started_at).max(0));
            }
            Ok(result)
        })
        .transpose()?;
    Ok(object(json!({"binding":binding,"run":run})))
}

pub(crate) fn set(
    service: &Service,
    store: &mut Store,
    principal: &Principal,
    receipt: &Receipt,
    args: &SetArgs,
) -> Result<JsonObject> {
    let project = project(store, &args.project_id)?;
    let role = author(store, principal, &project.id)?;
    let label = args.label.trim();
    if label.is_empty()
        || label.chars().any(char::is_control)
        || args.command.trim().is_empty()
        || args.command.len() > 4096
        || args.command.contains('\0')
    {
        return Err(error(
            ErrorCode::InvalidArgument,
            "A label and command are required",
            false,
            json!({}),
        ));
    }
    let worktree_id = match &args.checkout {
        Checkout::Main => None,
        Checkout::CallerWorktree => Some(
            role.as_ref()
                .and_then(|role| role.worktree_id.as_ref())
                .ok_or_else(|| not_found("worktree", "caller"))?
                .clone(),
        ),
        Checkout::Worktree { worktree_id } => Some(worktree_id.clone()),
    };
    let last_cwd = if let Some(id) = &worktree_id {
        let tree = store
            .worktree(id)
            .map_err(|_| internal())?
            .filter(|tree| tree.project_id == project.id && tree.state == worktrees::State::Ready)
            .ok_or_else(|| not_found("worktree", id))?;
        tree.canonical_path
            .as_ref()
            .map_or(tree.path.clone(), |path| path.as_str().to_owned())
    } else {
        project.canonical_path.as_str().to_owned()
    };
    let bound_by = role.as_ref().map(agent);
    let receipt = receipt_scope(receipt, &project.id);
    let done = Completion::Succeeded(JsonObject::new());
    if let Some(saved) = store.run_binding(&project.id).map_err(|_| internal())?
        && saved.label == label
        && saved.command == args.command
        && saved.worktree_id == worktree_id
        && saved.bound_by.as_ref().map(|role| &role.role_id)
            == bound_by.as_ref().map(|role| &role.role_id)
    {
        return complete(store, &receipt, &[], &done);
    }
    let binding = Binding {
        revision: Uuid::now_v7().to_string(),
        label: label.into(),
        command: args.command.clone(),
        worktree_id,
        last_cwd,
        bound_by,
        bound_at: now(),
        consent: None,
    };
    let mut changes = vec![Change::PutRunBinding(&project.id, Some(&binding))];
    let mail = role.as_ref().map(|role| {
        note(
            &project.id,
            TaskMailbox::Owner,
            format!(
                "{} bound «{}» to Run: {}",
                role.shown_title(),
                binding.label,
                binding.command
            ),
        )
    });
    if let Some(mail) = &mail {
        changes.push(Change::PutMail(mail));
    }
    let result = complete(store, &receipt, &changes, &done)?;
    crate::tasks::mail::flush(service, store);
    publish(service, store, &project.id)?;
    Ok(result)
}

pub(crate) fn clear(
    service: &Service,
    store: &mut Store,
    receipt: &Receipt,
    id: &str,
) -> Result<JsonObject> {
    project(store, id)?;
    let result = complete(
        store,
        &receipt_scope(receipt, id),
        &[Change::PutRunBinding(id, None)],
        &Completion::Succeeded(JsonObject::new()),
    )?;
    publish(service, store, id)?;
    Ok(result)
}

pub(crate) fn publish(service: &Service, store: &Store, id: &str) -> Result<()> {
    let view = project_view(service, store, project(store, id)?).map_err(|_| internal())?;
    service
        .hub
        .publish(SubscriptionData::ProjectUpdated { project: view }, None);
    Ok(())
}

pub(crate) fn start(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    receipt: &Receipt,
    args: &StartArgs,
) -> Result<JsonObject> {
    let launch = {
        let store = store.lock().expect("store poisoned");
        if let Some(reply) = receipt.check(&*store)? {
            return Ok(reply);
        }
        project(&store, &args.project_id)?;
        require_idle(&store, &args.project_id)?;
        let mut binding = store
            .run_binding(&args.project_id)
            .map_err(|_| internal())?
            .filter(|binding| binding.revision == args.revision)
            .ok_or_else(changed)?;
        let terms = terms(service, &store, &args.project_id, &binding)?;
        if args.confirm.as_ref().is_some_and(|value| value != &terms) {
            return Err(changed());
        }
        if binding.consent.as_ref() != Some(&terms) && args.confirm.as_ref() != Some(&terms) {
            return Err(error(
                ErrorCode::Conflict,
                "Confirm the project command first",
                false,
                json!({"reason":"run_confirmation"}),
            ));
        }
        let shell = service
            .platform
            .shells
            .default_shell()
            .ok()
            .and_then(|shell| {
                let program = shell.program.to_string_lossy().into_owned();
                (Some(&program) == terms.shell.as_ref()).then(|| ShellArgs {
                    program: Some(program),
                    args: Some(command_args(&shell.kind, &binding.command)),
                })
            });
        binding.consent = Some(terms.clone());
        let cwd = binding.worktree_id.as_ref().map_or_else(
            || Cwd::Project {
                project_id: args.project_id.clone(),
            },
            |id| Cwd::Worktree {
                worktree_id: id.clone(),
            },
        );
        Launch {
            binding,
            terms,
            project: args.project_id.clone(),
            id: Uuid::now_v7().to_string(),
            cwd,
            shell,
        }
    };
    let result = service.pty.start_bound(service, store, receipt, &launch);
    match result {
        Err(failure)
            if !failure.admitted
                && matches!(
                    failure.code,
                    ErrorCode::CwdInvalid
                        | ErrorCode::NotFound
                        | ErrorCode::Unavailable
                        | ErrorCode::ShellNotFound
                        | ErrorCode::PathUnsupported
                        | ErrorCode::PathTooLong
                )
                || !failure.admitted && failure.details.get("worktree_id").is_some() =>
        {
            let mut store = store.lock().expect("store poisoned");
            if let Some(reply) = receipt.check(&*store)? {
                return Ok(reply);
            }
            launch.recheck(service, &store)?;
            let mut run = launch.run(None);
            run.start_error = serde_json::to_value(failure.code)
                .ok()
                .and_then(|code| code.as_str().map(str::to_owned));
            let failure_mail = fail_run(&store, &mut run, now(), String::new())?;
            let mut changes = vec![Change::PutRunBinding(
                &launch.project,
                Some(&launch.binding),
            )];
            if let Some(mail) = &failure_mail {
                changes.push(Change::PutMail(mail));
            }
            changes.push(Change::PutProjectRun(&run));
            let mut failure = failure;
            failure.admitted = true;
            let result = complete(
                &mut store,
                &receipt_scope(receipt, &launch.project),
                &changes,
                &Completion::Failed(crate::pty::wire_failure(failure.clone())),
            )?;
            crate::tasks::mail::flush(service, &store);
            publish(service, &store, &launch.project)?;
            if result.is_empty() {
                Err(failure)
            } else {
                Ok(result)
            }
        }
        other => other,
    }
}

// Pass the command as one shell argument.
fn command_args(kind: &ShellKind, command: &str) -> Vec<String> {
    let args: &[&str] = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            &["-NoLogo", "-NonInteractive", "-Command"]
        }
        ShellKind::Cmd => &["/D", "/C"],
        _ => &["-c"],
    };
    args.iter()
        .map(|arg| (*arg).into())
        .chain([command.into()])
        .collect()
}

pub(crate) fn stop(
    service: &Service,
    store: &Mutex<Store>,
    receipt: &Receipt,
    args: &StopArgs,
) -> Result<JsonObject> {
    let terminal_id = {
        let store = store.lock().expect("store poisoned");
        if let Some(reply) = receipt.check(&*store)? {
            return Ok(reply);
        }
        store
            .latest_run(&args.project_id)
            .map_err(|_| internal())?
            .filter(|run| run.id == args.run_id)
            .and_then(|run| run.terminal_id)
            .ok_or_else(|| not_found("run", &args.run_id))?
    };
    service.pty.close(
        service,
        store,
        receipt,
        &CloseArgs {
            terminal_id,
            expect_generation: Some(1),
            grace_ms: None,
        },
        true,
    )
}

fn note(project: &str, to: TaskMailbox, text: String) -> NewMail {
    NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: project.into(),
        task_id: None,
        from: TaskActor::Core,
        owner_source: None,
        to,
        kind: TaskMailKind::Note,
        text,
        reply_to: None,
        sent_at: now(),
    }
}

fn running_role(store: &Store, role: &str) -> Result<bool> {
    let Some((terminal_id, _)) = store.live_generation(role).map_err(|_| internal())? else {
        return Ok(false);
    };
    Ok(store
        .terminal(&terminal_id)
        .map_err(|_| internal())?
        .is_some_and(|terminal| terminal.state == TerminalState::Running))
}

fn recipient(store: &Store, run: &Run) -> Result<(Option<Agent>, bool)> {
    let roles = store
        .roles(Some(&run.project_id), false)
        .map_err(|_| internal())?;
    let solo = store.agent_mode(&run.project_id).map_err(|_| internal())?
        == Some(AdapterAgentMode::Single);
    let bound = run
        .binding
        .bound_by
        .as_ref()
        .and_then(|by| roles.iter().find(|role| role.id == by.role_id));
    let fallback = roles
        .iter()
        .find(|role| role.key == if solo { "agent" } else { "pm" });
    for role in [bound, fallback].into_iter().flatten() {
        if running_role(store, &role.id)? {
            return Ok((Some(agent(role)), true));
        }
    }
    Ok((bound.or(fallback).map(agent), false))
}

fn route(store: &Store, run: &mut Run) -> Result<Option<NewMail>> {
    let (target, live) = recipient(store, run)?;
    run.recipient = target;
    if live && let (Some(target), Some(text)) = (&run.recipient, run.pending.take()) {
        let mail = note(
            &run.project_id,
            TaskMailbox::Role {
                role_id: target.role_id.clone(),
            },
            text,
        );
        run.mail_id = Some(mail.id.clone());
        return Ok(Some(mail));
    }
    Ok(None)
}

pub(crate) fn pickup(service: &Service, store: &mut Store, project: &str) -> Result<()> {
    for mut run in store.pending_run_mail(project).map_err(|_| internal())? {
        if let Some(mail) = route(store, &mut run)? {
            store
                .apply(&[Change::PutMail(&mail), Change::PutProjectRun(&run)])
                .map_err(|_| internal())?;
        }
    }
    crate::tasks::mail::flush(service, store);
    Ok(())
}

fn fail_run(store: &Store, run: &mut Run, at: i64, tail: String) -> Result<Option<NewMail>> {
    run.state = State::Failed;
    run.finished_at = Some(at);
    let exit_code = run
        .exit_code
        .map_or_else(|| "unavailable".into(), |code| code.to_string());
    let signal = run.signal.as_deref().unwrap_or("none");
    let start_error = run.start_error.as_deref().unwrap_or("none");
    run.pending = Some(format!(
        "Project Run failed ({})\nCommand: {}\nWorking directory: {}\nExit code: {exit_code}\nSignal: {signal}\nStart error: {start_error}\nOutput tail:\n{tail}",
        run.id, run.binding.command, run.cwd
    ));
    route(store, run)
}

pub(crate) fn finish(
    store: &Store,
    generation: &GenerationRecord,
    start_error: Option<String>,
    tail: impl FnOnce() -> String,
) -> Result<Option<(Run, Option<NewMail>)>> {
    if generation.n != 1 {
        return Ok(None);
    }
    let Some(mut run) = store
        .terminal_run(&generation.terminal_id)
        .map_err(|_| internal())?
        .filter(|run| run.state == State::Active)
    else {
        return Ok(None);
    };
    let at = generation.ended_at.unwrap_or_else(now);
    run.finished_at = Some(at);
    match &generation.exit_status {
        Some(ExitStatus::UnixCode { code }) => run.exit_code = Some(u32::from(*code)),
        Some(ExitStatus::WindowsCode { code }) => run.exit_code = Some(*code),
        Some(ExitStatus::UnixSignal { signal, name, .. }) => {
            run.signal = Some(name.clone().unwrap_or_else(|| signal.to_string()))
        }
        _ => {}
    }
    run.state = match generation.end_reason {
        Some(EndReason::Closed) => State::Stopped,
        Some(EndReason::Exited) if run.exit_code == Some(0) => State::Succeeded,
        Some(EndReason::Exited | EndReason::SpawnFailed) => State::Failed,
        _ => State::Interrupted,
    };
    run.start_error = start_error;
    let mail = if run.state == State::Failed {
        fail_run(store, &mut run, at, tail())?
    } else {
        None
    };
    Ok(Some((run, mail)))
}

pub(crate) fn changes<'a>(
    finish: &'a Option<(Run, Option<NewMail>)>,
    changes: &mut Vec<Change<'a>>,
) {
    if let Some((run, mail)) = finish {
        if let Some(mail) = mail {
            changes.push(Change::PutMail(mail));
        }
        changes.push(Change::PutProjectRun(run));
    }
}

// Strip terminal sequences, including OSC clipboard and hyperlink payloads,
// before saving an excerpt as ordinary diagnostic text.
pub(crate) fn plain_tail(bytes: &[u8], truncated: bool) -> String {
    #[derive(PartialEq, Eq)]
    enum Escape {
        Text,
        Start,
        Csi,
        String,
        StringEnd,
    }
    let mut result = Vec::with_capacity(bytes.len());
    let mut state = Escape::Text;
    for &byte in bytes {
        state = match state {
            Escape::Text => match byte {
                0x1b => Escape::Start,
                b'\r' => Escape::Text,
                b'\n' | b'\t' | 0x20..=0x7e | 0x80..=0xff => {
                    result.push(byte);
                    Escape::Text
                }
                _ => Escape::Text,
            },
            Escape::Start => match byte {
                b'[' => Escape::Csi,
                b']' | b'P' | b'X' | b'^' | b'_' => Escape::String,
                0x20..=0x2f => Escape::Start,
                _ => Escape::Text,
            },
            Escape::Csi if (0x40..=0x7e).contains(&byte) => Escape::Text,
            Escape::Csi => Escape::Csi,
            Escape::String if byte == 0x07 => Escape::Text,
            Escape::String if byte == 0x1b => Escape::StringEnd,
            Escape::String => Escape::String,
            Escape::StringEnd if byte == b'\\' => Escape::Text,
            Escape::StringEnd => Escape::String,
        };
    }
    let text = String::from_utf8_lossy(&result);
    let mut start = text.len().saturating_sub(4080);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if truncated || start != 0 {
        format!("[truncated]\n{}", &text[start..])
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::plain_tail;

    #[test]
    fn run_mail_tail_is_plain_and_bounded() {
        let data = [
            "é".repeat(3000),
            "\x1b[31mfailed\x1b[0m\r\n\x1b]52;c;clipboard payload\x07".to_owned(),
        ]
        .concat();
        let tail = plain_tail(data.as_bytes(), true);
        assert!(tail.len() <= 4096);
        assert!(tail.starts_with("[truncated]\n"));
        assert!(tail.ends_with("failed\n"));
        assert!(!tail.contains("clipboard payload"));
    }
}
