//! A receipt-backed prompt sent only to a Claude Code generation at rest.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant as WallInstant},
};

use ade_platform::Paths;
use serde_json::json;
use tokio::time::Instant;
use uuid::Uuid;

use crate::{
    claude::Generation,
    control::approvals,
    handover::{directory, ensure_directory, pack_not_ignored, prepare_ignored},
    ipc::{Receipt, control::grants, error, internal, object},
    store::{Completion, Store, TerminalRecord},
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        agents::{AccountClient, AdapterRole},
        common::{ErrorCode, Principal, PrincipalKind},
        control::{ControlNotIdleReason as Reason, ControlSubmission, SendArgs, SendResult},
        terminals::State,
    },
};

use super::{
    Failure, Result, enter, expect_generation, input,
    lifecycle::{progress, publish_receipt, scoped_receipt, settle},
    rest::Rest,
    store_failure, terminal,
    typed::Submission,
    wire_failure,
};

const PROOF_WAIT: Duration = Duration::from_secs(15);
const GIT_WAIT: Duration = Duration::from_secs(5);

pub(crate) enum Start {
    Replay(JsonObject),
    Pending(Box<Send>),
}

pub(crate) struct Send {
    receipt: Receipt,
    result: SendResult,
    submission: Arc<Submission>,
    deadline: Instant,
}

impl Send {
    pub(crate) fn prepare(
        service: &Arc<Service>,
        receipt: &Receipt,
        args: &SendArgs,
        approval_id: Option<&str>,
    ) -> Result<Start> {
        let shared = service.store_handle().ok_or_else(internal)?;
        let inline = inline(&args.text);
        let approval = approvals::Request::for_receipt(&receipt.request, approval_id);
        let (row, role, last_write, sender) = {
            let store = shared.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(Start::Replay(result));
            }
            let (row, role) = target(service, &store, &args.terminal_id, args.expect_generation)?;
            let (_, last_write) = at_rest(service, &store, &row, &role)?;
            if !inline && approval.outside() {
                check_approval(service, &store, &approval, &role, &args.text)?;
            }
            let sender = sender(&store, &receipt.request.principal)?;
            (row, role, last_write, sender)
        };

        let id = receipt.request.op_id;
        let marker = format!("[adehq message {id}");
        let (body, file) = if inline {
            (args.text.clone(), None)
        } else {
            let file = MessageFile::prepare(service, &row, &role.id, id)?;
            let lines = args.text.split_terminator('\n').count();
            let body = format!(
                "The message is in {} ({lines} lines). Read it and act on it as a message from {sender}.",
                file.relative,
            );
            (body, Some(file))
        };
        let line = format!("{marker}, from {sender}] {body}");

        let session = service.pty.get(&row.id).ok_or_else(|| input::ended(0))?;
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let mut store = shared.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(Start::Replay(result));
        }
        let (row, role) = target(service, &store, &row.id, Some(row.generation))?;
        let receipt = scoped_receipt(receipt, &row, None);
        let principal = &receipt.request.principal;
        grants::check_role_mutation(&store, principal, "terminal.send", &role.id)?;
        let checked = check_approval(service, &store, &approval, &role, &args.text)?;
        let _pass = enter(&service.lan.fence, principal)?;
        let admitting = progress("admitted");
        if let Some(result) = receipt.admit(&mut store, &admitting, &[])? {
            return Ok(Start::Replay(result));
        }
        service.approvals.consume(service, &checked);
        let queued = (|| {
            let (adapter, current_write) = at_rest(service, &store, &row, &role)?;
            if current_write != last_write {
                return Err(not_idle(Reason::Working));
            }
            if let Some(file) = &file {
                file.write(service.platform.paths.as_ref(), &args.text)?;
            }
            let sent_at = timestamp(now());
            let Some(submission) = service
                .pty
                .type_line_since(&row.id, &adapter, last_write, &line, marker)
            else {
                if let Some(file) = &file {
                    file.remove();
                }
                return Err(not_idle(Reason::Working));
            };
            Ok((sent_at, submission))
        })();
        match queued {
            Ok((sent_at, submission)) => {
                publish(service, &store, &receipt);
                Ok(Start::Pending(Box::new(Self {
                    receipt,
                    result: SendResult {
                        terminal_id: row.id,
                        generation: row.generation,
                        sent_at,
                        submission: ControlSubmission::Unconfirmed,
                        file: file.map(|file| file.relative),
                    },
                    submission,
                    deadline: Instant::now() + PROOF_WAIT,
                })))
            }
            Err(mut refusal) => {
                refusal.admitted = true;
                complete(
                    service,
                    &mut store,
                    &receipt,
                    &Completion::Failed(wire_failure(refusal.clone())),
                )?;
                Err(refusal)
            }
        }
    }

    pub(crate) async fn finish(self, service: &Service) -> Result<JsonObject> {
        let mut result = self.result;
        if self.submission.wait(self.deadline).await {
            result.submission = ControlSubmission::Confirmed;
        }
        let result = object(result);
        let shared = service.store_handle().ok_or_else(interrupted)?;
        let mut store = shared.lock().expect("store poisoned");
        complete(
            service,
            &mut store,
            &self.receipt,
            &Completion::Succeeded(result.clone()),
        )?;
        Ok(result)
    }
}

fn check_approval(
    service: &Arc<Service>,
    store: &Store,
    approval: &approvals::Request,
    role: &AdapterRole,
    text: &str,
) -> Result<approvals::Checked> {
    let mut terms = approval.role_terms(role);
    if approval.outside() {
        terms.subject.text = Some(text.chars().take(2000).collect());
        terms.subject.text_truncated = Some(text.chars().count() > 2000);
    }
    service.approvals.check(service, store, approval, terms)
}

fn target(
    service: &Service,
    store: &Store,
    terminal_id: &str,
    generation: Option<u64>,
) -> Result<(TerminalRecord, AdapterRole)> {
    let row = terminal(store, terminal_id)?;
    expect_generation(row.generation, generation)?;
    if row.state != State::Running {
        return Err(error(
            ErrorCode::TerminalNotRunning,
            "The terminal is no longer running",
            false,
            json!({"state":row.state}),
        ));
    }
    if service
        .pty
        .get(terminal_id)
        .and_then(|session| session.running())
        .is_none_or(|process| process.generation != row.generation)
    {
        return Err(input::ended(0));
    }
    let role = store.role_id(terminal_id).map_err(store_failure)?;
    let role = role
        .as_deref()
        .map(|id| store.role(id))
        .transpose()
        .map_err(store_failure)?
        .flatten();
    let role = role
        .filter(|role| role.removed_at.is_none())
        .ok_or_else(|| {
            error(
                ErrorCode::Conflict,
                "The terminal does not belong to a role",
                false,
                json!({"state":"not_a_role_tab"}),
            )
        })?;
    Ok((row, role))
}

fn at_rest(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    role: &AdapterRole,
) -> Result<(Generation, Option<i64>)> {
    if role.client != AccountClient::ClaudeCode {
        return Err(not_idle(Reason::NoSource));
    }
    let adapter = store
        .claude_generation(&row.id, row.generation)
        .map_err(store_failure)?
        .ok_or_else(|| not_idle(Reason::Working))?;
    match service.pty.role_rest(&row.id, &adapter) {
        Rest::Ready { last_write, .. } => Ok((adapter, last_write)),
        Rest::Working => Err(not_idle(Reason::Working)),
        Rest::DraftPossible => Err(not_idle(Reason::DraftPossible)),
        Rest::NeedsOwner => Err(not_idle(Reason::NeedsOwner)),
        Rest::NoSource => Err(not_idle(Reason::NoSource)),
    }
}

fn not_idle(reason: Reason) -> Failure {
    error(
        ErrorCode::NotIdle,
        "The role tab is not at rest",
        true,
        json!({"reason":reason}),
    )
}

fn complete(
    service: &Service,
    store: &mut Store,
    receipt: &Receipt,
    completion: &Completion,
) -> Result<()> {
    settle(store, receipt, &progress("done"), completion, &[]).map_err(|_| interrupted())?;
    publish(service, store, receipt);
    Ok(())
}

fn publish(service: &Service, store: &Store, receipt: &Receipt) {
    if publish_receipt(service, store, receipt).is_err() {
        service.trace("terminal_send_receipt_publish_failed");
    }
}

fn interrupted() -> Failure {
    let mut failure = error(
        ErrorCode::Interrupted,
        "The terminal send could not be settled",
        false,
        json!({"phase":"admitted"}),
    );
    failure.admitted = true;
    failure
}

fn sender(store: &Store, principal: &Principal) -> Result<String> {
    match principal.kind {
        PrincipalKind::Role => {
            let role = principal.role_id.as_deref().ok_or_else(internal)?;
            let role = store
                .role(role)
                .map_err(store_failure)?
                .filter(|role| role.removed_at.is_none())
                .ok_or_else(|| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            let title: String = role
                .title
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            Ok(format!("{title} ({})", role.key))
        }
        PrincipalKind::Cli => Ok(principal.session.as_ref().map_or_else(
            || "command line".into(),
            |name| format!("command line session {name}"),
        )),
        _ => Ok("the owner".into()),
    }
}

fn inline(text: &str) -> bool {
    !text.contains('\n')
        && text.chars().count() <= 600
        && !text
            .split_whitespace()
            .any(|word| word.starts_with(['@', '/', '!', '#', '$']))
}

struct MessageFile {
    relative: String,
    path: PathBuf,
    owner: PathBuf,
}

impl MessageFile {
    fn prepare(service: &Service, row: &TerminalRecord, role: &str, id: Uuid) -> Result<Self> {
        let root = row.cwd_canonical.as_path();
        let name = format!("{id}.md");
        let relative = format!(".adehq/messages/{name}");
        prepare_ignored(
            service.git_runner(),
            root,
            &relative,
            WallInstant::now() + GIT_WAIT,
        )?;
        let folder = root.join(".adehq/messages");
        ensure_directory(&folder).map_err(|_| pack_not_ignored())?;
        let owners = folder.join(format!(".{role}"));
        ensure_directory(&owners).map_err(|_| pack_not_ignored())?;
        Ok(Self {
            relative,
            path: folder.join(&name),
            owner: owners.join(name),
        })
    }

    fn write(&self, paths: &dyn Paths, text: &str) -> Result<()> {
        let mut file = File::create_new(&self.path).map_err(|_| file_failure())?;
        if File::create_new(&self.owner).is_err() {
            drop(file);
            let _ = fs::remove_file(&self.path);
            return Err(file_failure());
        }
        let result = paths
            .ensure_private_file(&file)
            .map_err(io::Error::other)
            .and_then(|()| file.write_all(text.as_bytes()));
        drop(file);
        if result.is_err() {
            self.remove();
            return Err(file_failure());
        }
        Ok(())
    }

    fn remove(&self) {
        remove_message(&self.path, &self.owner);
    }
}

fn file_failure() -> Failure {
    error(
        ErrorCode::Conflict,
        "Could not write the terminal message file",
        false,
        json!({"reason":"message_file_write_failed"}),
    )
}

fn remove_message(path: &Path, owner: &Path) {
    let removed = fs::remove_file(path);
    if removed.is_ok() || removed.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        let _ = fs::remove_file(owner);
    }
}

pub(crate) fn remove_role_messages(store: &Store, terminal: &TerminalRecord, role: &str) {
    // Starting a stopped role can give its tab a different worktree.
    let mut roots = HashSet::from([terminal.cwd_canonical.clone()]);
    if let Ok(generations) = store.generations(Some(&terminal.id)) {
        roots.extend(generations.into_iter().map(|row| row.cwd_canonical));
    }
    for root in roots {
        remove_messages_at(root.as_path(), role);
    }
}

fn remove_messages_at(root: &Path, role: &str) {
    let ade = root.join(".adehq");
    let messages = ade.join("messages");
    let owners = messages.join(format!(".{role}"));
    for path in [&ade, &messages, &owners] {
        if directory(path).is_err() {
            return;
        }
    }
    if let Ok(entries) = fs::read_dir(&owners) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .and_then(|name| name.strip_suffix(".md"))
                .is_some_and(|id| Uuid::parse_str(id).is_ok())
            {
                remove_message(&messages.join(name), &entry.path());
            }
        }
        let _ = fs::remove_dir(owners);
    }
}
