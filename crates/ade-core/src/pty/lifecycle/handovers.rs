//! Durable handovers share role admission, tab stop and process spawn with relaunch.

use std::io::Write;

use crate::{
    handover::{self, NOTE_LIMIT, PackPaths, Snapshot},
    store::{HandoverRecord, HandoverRequestRecord, PreparedLaunch},
    wire::agents::{
        AdapterHandoverAction as Action, AdapterHandoverFailure, AdapterHandoverKind,
        AdapterHandoverNote as Note, AdapterHandoverNoteMode, AdapterHandoverNoteReason as Reason,
        AdapterHandoverNoteState as NoteState, AdapterHandoverPhase as Phase,
        AdapterHandoverRequest, AdapterHandoverTarget, AdapterRole, AdapterSessionMode,
        HandoverConfirmArgs, HandoverConfirmResult, RelaunchArgs,
    },
};

use super::{roles::*, *};
use crate::pty::{handover_note::NoteTurn, input::handover_conflict};

const GENERATION_NOTE: &str = "handover-note.md";
const STATE_NOTE: &str = "note.md";
const OWNER_NOTE: &str = "owner_note.md";
const INTERRUPTED_TURN: &str = "interrupted-turn";
type NoteOutcome = std::result::Result<String, Reason>;

pub(super) struct SpawnCommit {
    pub row: HandoverRecord,
    pub role: AdapterRole,
    pub prepared: PreparedLaunch,
    pub account: Option<AccountBinding>,
}

fn phase_name(phase: Phase) -> String {
    serde_json::to_value(phase)
        .expect("phase serializes")
        .as_str()
        .expect("phase is a string")
        .to_owned()
}

pub(super) fn handover_progress(row: &HandoverRecord) -> OperationProgress {
    let mut progress = progress(&phase_name(row.phase));
    progress.plan = Some(object(json!({
        "handover_id": row.id,
        "from_generation": row.from_generation,
        "to_generation": row.to_generation,
        "deadline_at": row.deadline_at.map(crate::supervisor::timestamp),
    })));
    progress
}

fn phase(row: &mut HandoverRecord, phase: Phase, limit: Option<Duration>) {
    row.phase = phase;
    row.phase_started_at = now();
    row.deadline_at = limit.map(|limit| row.phase_started_at + limit.as_millis() as i64);
}

pub(super) fn end(row: &mut HandoverRecord, state: Phase) {
    phase(row, state, None);
    row.ended_at = Some(row.phase_started_at);
    if state != Phase::Done {
        row.pack_kept = false;
        row.pack_sha256 = None;
        row.pack_bytes = None;
    }
}

pub(super) fn fail(row: &mut HandoverRecord, cause: &Failure) {
    row.failure = Some(AdapterHandoverFailure {
        code: wire_failure(cause.clone()).code,
        phase: row.phase,
        what: cause
            .details
            .get("what")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    });
    end(row, Phase::Failed);
}

fn interrupted(phase: &str) -> Failure {
    error(
        ErrorCode::Interrupted,
        "The handover was interrupted",
        false,
        json!({"phase": phase}),
    )
}

pub(crate) fn recovered_failure(row: &HandoverRecord, phase: &str) -> (HandoverRecord, Completion) {
    let mut row = row.clone();
    let mut failure = interrupted(phase);
    failure.admitted = true;
    fail(&mut row, &failure);
    (row, Completion::Failed(wire_failure(failure)))
}

fn changed(digest: &str) -> Failure {
    error(
        ErrorCode::Conflict,
        "The handover pack changed",
        false,
        json!({"reason": "pack_changed", "pack_sha256": digest}),
    )
}

fn stale() -> Failure {
    error(
        ErrorCode::Conflict,
        "The role or its checkout changed during the handover",
        false,
        json!({"state": "changed"}),
    )
}

fn timeout(what: &str, limit: Duration) -> Failure {
    error(
        ErrorCode::Timeout,
        "The handover step timed out",
        true,
        json!({"what": what, "after_ms": limit.as_millis()}),
    )
}

fn note(state: NoteState, reason: Option<Reason>, bytes: Option<u64>) -> Note {
    Note {
        state,
        reason,
        bytes,
    }
}

fn paths(service: &Service, row: &HandoverRecord) -> PackPaths {
    PackPaths {
        pack: PathBuf::from(&row.pack_dir),
        state: service
            .platform
            .paths
            .dirs()
            .state
            .join("handovers")
            .join(&row.id),
    }
}

pub(crate) fn cleanup(service: &Service, row: &HandoverRecord) {
    let paths = paths(service, row);
    let state_failed = paths.remove_state().is_err();
    let pack_failed = row.phase != Phase::Done && handover::remove_pack(&paths.pack).is_err();
    if state_failed || pack_failed {
        service.trace("handover.cleanup_failed");
    }
}

fn prune(service: &Service, store: &mut Store, role: &str) {
    let result = (|| {
        let rows = store.handovers_of(role).map_err(store_failure)?;
        for expired in handover::prune_packs(&rows).map_err(|_| internal())? {
            let mut expired = expired.clone();
            expired.pack_kept = false;
            store
                .apply(&[Change::PutHandover(&expired)])
                .map_err(store_failure)?;
        }
        Ok::<_, Failure>(())
    })();
    if result.is_err() {
        service.trace("handover.prune_failed");
    }
}

pub(super) fn refuse(store: &Store, role: &str) -> Result<()> {
    if store
        .unfinished_handover(role)
        .map_err(store_failure)?
        .is_some()
    {
        return Err(handover_conflict());
    }
    Ok(())
}

pub(super) fn interrupt(service: &Service, store: &mut Store, role: &AdapterRole) -> Result<()> {
    let Some(row) = store.unfinished_handover(&role.id).map_err(store_failure)? else {
        return Ok(());
    };
    let progress = handover_progress(&row);
    let name = phase_name(row.phase);
    let (ended, completion) = recovered_failure(&row, &name);
    if row.phase == Phase::Confirming {
        store
            .apply(&[Change::PutHandover(&ended)])
            .map_err(store_failure)?;
    } else {
        let op = row.confirm_op_id.as_ref().unwrap_or(&row.op_id);
        let id = Uuid::parse_str(op).map_err(|_| internal())?;
        let receipt = store
            .operation_row(id)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        let receipt = Receipt {
            request: receipt.request,
        };
        settle(
            store,
            &receipt,
            &progress,
            &completion,
            &[Change::PutHandover(&ended)],
        )?;
        publish_receipt(service, store, &receipt)?;
    }
    cleanup(service, &ended);
    publish_role(service, store, Some(&role.project_id), &row.role_id);
    Ok(())
}

fn active(store: &Store, row: &HandoverRecord) -> Result<HandoverRecord> {
    let current = store
        .handover(&row.id)
        .map_err(store_failure)?
        .ok_or_else(internal)?;
    if !current.unfinished() {
        return Err(interrupted(&phase_name(row.phase)));
    }
    Ok(current)
}

fn write_private(service: &Service, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    service
        .platform
        .paths
        .create_private_file(path)
        .map_err(std::io::Error::other)?
        .write_all(bytes)
}

pub(super) fn capture(
    service: &Service,
    store: &Store,
    terminal: &TerminalRecord,
    adapter: &crate::claude::Generation,
) -> Result<Option<HandoverRecord>> {
    let Some(role) = store.role_id(&terminal.id).map_err(store_failure)? else {
        return Ok(None);
    };
    let Some(mut row) = store.unfinished_handover(&role).map_err(store_failure)? else {
        return Ok(None);
    };
    if row.from_generation != terminal.generation {
        return Ok(None);
    }
    let paths = paths(service, &row);
    if matches!(
        adapter.binding.state,
        crate::wire::agents::AdapterState::Running
            | crate::wire::agents::AdapterState::WaitingApproval
    ) {
        let _ = write_private(service, &paths.state.join(INTERRUPTED_TURN), b"");
    }
    if row.note.state == NoteState::Received && row.phase == Phase::Stopping {
        let captured = handover::read_text(
            &generation_directory(service, terminal),
            GENERATION_NOTE,
            NOTE_LIMIT,
        )
        .and_then(|text| write_private(service, &paths.state.join(STATE_NOTE), text.as_bytes()));
        let _ = std::fs::remove_file(generation_directory(service, terminal).join(GENERATION_NOTE));
        if captured.is_err() {
            row.note = note(NoteState::Failed, Some(Reason::NotKept), None);
            return Ok(Some(row));
        }
    }
    Ok(None)
}

struct Flow<'a> {
    service: &'a Arc<Service>,
    store: &'a SharedStore,
    session: Arc<Session>,
    operations: Arc<Mutex<()>>,
    receipt: Receipt,
    row: HandoverRecord,
}

impl Manager {
    pub(super) fn relaunch_handover(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &RelaunchArgs,
        request: &AdapterHandoverRequest,
    ) -> Result<JsonObject> {
        let project = role_project(store, &args.role_id)?;
        let operations = self.project_role_operations(&project);
        let wait = Duration::from_millis(args.wait_ms.unwrap_or(0).into());
        let mut flow = {
            let _order = operations.lock().expect("role operations poisoned");
            let _turn = repository_turn(service, store, &project)?;
            let target = AdapterHandoverTarget {
                client: args.client,
                model: args.model.clone().flatten(),
                effort: args.effort.clone().flatten(),
                account_id: args.account_id.clone(),
                session: AdapterSessionMode::New,
            };
            let (role, terminal, snapshot, location) = {
                let db = store.lock().expect("store poisoned");
                if let Some(result) = receipt.check(&*db)? {
                    return Ok(result);
                }
                let role = live_role(&db, &args.role_id)?;
                refuse(&db, &role.id)?;
                let terminal = role_terminal(&db, &role)?;
                expect_generation(terminal.generation, Some(args.expect_generation))?;
                let location = role_location(service, &db, &project, &role_cwd(&terminal))?;
                let mut snapshot = Snapshot::read(&db, &role.id, &target, None)?;
                if matches!(args.model, Some(None)) {
                    snapshot.to.model = None;
                }
                if matches!(args.effort, Some(None)) {
                    snapshot.to.effort = None;
                }
                (role, terminal, snapshot, location)
            };
            let session = self.session(&terminal)?;
            super::moves::refuse_moving(&session)?;
            let id = Uuid::now_v7();
            let pack_paths = PackPaths::prepare(
                &service.git,
                location.cwd.as_path(),
                &service.platform.paths.dirs().state,
                id,
                Instant::now() + service.handover_build,
            )?;
            let kind = if snapshot.from.client == snapshot.to.client {
                AdapterHandoverKind::FreshSession
            } else {
                AdapterHandoverKind::OtherClient
            };
            let confirm = service
                .handover_confirm_default
                .confirm(snapshot.from.client, snapshot.to.client);
            let mut request_record =
                HandoverRequestRecord::new(snapshot.from, snapshot.to, request, confirm);
            request_record.explicit_account = args.account_id.is_some();
            let receipt = role_receipt(receipt, &terminal, &role, location.task);
            let mut row = HandoverRecord {
                id: id.to_string(),
                role_id: role.id,
                terminal_id: terminal.id,
                op_id: receipt.request.op_id.to_string(),
                confirm_op_id: None,
                kind,
                from_generation: terminal.generation,
                to_generation: None,
                phase: Phase::WaitingIdle,
                phase_started_at: now(),
                deadline_at: None,
                request: request_record,
                note: note(NoteState::Pending, None, None),
                parts: Vec::new(),
                pack_dir: pack_paths.pack.to_str().ok_or_else(internal)?.into(),
                pack_sha256: None,
                pack_bytes: None,
                pack_kept: false,
                failure: None,
                created_at: now(),
                ended_at: None,
            };
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            phase(
                &mut row,
                Phase::WaitingIdle,
                (!wait.is_zero() && session.running().is_some()).then_some(wait),
            );
            let mut db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.admit(
                &mut db,
                &handover_progress(&row),
                &[Change::PutHandover(&row)],
            )? {
                return Ok(result);
            }
            let flow = Flow {
                service,
                store,
                session: session.clone(),
                operations: operations.clone(),
                receipt,
                row,
            };
            flow.publish(&db)?;
            if pack_paths
                .admit(
                    service.platform.paths.as_ref(),
                    request.owner_note.as_deref(),
                )
                .is_err()
            {
                return flow.finish_failure(&mut db, internal());
            }
            flow
        };
        crate::projects::create::fault::point("handover_waiting_idle");
        let result = (|| {
            flow.wait_idle(wait)?;
            flow.request_note()?;
            flow.stop(args.grace_ms)?;
            flow.enter_build()?;
            flow.build(false, false)
        })();
        flow.finish(result)
    }

    pub(crate) fn confirm_handover(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &HandoverConfirmArgs,
    ) -> Result<JsonObject> {
        let project = role_project(store, &args.role_id)?;
        let operations = self.project_role_operations(&project);
        let mut flow = {
            let _order = operations.lock().expect("role operations poisoned");
            let mut db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*db)? {
                return Ok(result);
            }
            let mut role = live_role(&db, &args.role_id)?;
            let mut row = db
                .handover(&args.handover_id)
                .map_err(store_failure)?
                .filter(|row| row.role_id == role.id)
                .ok_or_else(|| not_found("handover", &args.handover_id))?;
            if row.phase != Phase::Confirming {
                return Err(error(
                    ErrorCode::Conflict,
                    "The handover is not confirming",
                    false,
                    json!({"reason": "not_confirming"}),
                ));
            }
            let terminal = role_terminal(&db, &role)?;
            let task = terminal
                .worktree_id
                .as_ref()
                .map(|id| db.worktree(id))
                .transpose()
                .map_err(store_failure)?
                .flatten()
                .and_then(|row| row.task);
            let receipt = role_receipt(receipt, &terminal, &role, task);
            row.confirm_op_id = Some(receipt.request.op_id.to_string());
            if args.action == Action::Cancel {
                end(&mut row, Phase::Cancelled);
                let handover = row.stored_view();
                role.handover = Some(handover.clone());
                let result = object(HandoverConfirmResult { role, handover });
                if let Some(replay) = receipt.admit_completed(
                    &mut db,
                    &handover_progress(&row),
                    &[Change::PutHandover(&row)],
                    &Completion::Succeeded(result.clone()),
                )? {
                    return Ok(replay);
                }
                cleanup(service, &row);
                publish_role(service, &db, Some(&project), &row.role_id);
                publish_receipt(service, &db, &receipt)?;
                return Ok(result);
            }
            if args.action == Action::Start {
                let expected = row.pack_sha256.as_deref().ok_or_else(internal)?;
                if args.pack_sha256.as_deref() != Some(expected) {
                    return Err(changed(expected));
                }
                phase(&mut row, Phase::Starting, None);
            } else {
                phase(&mut row, Phase::Building, Some(service.handover_build));
            }
            let session = self.session(&terminal)?;
            if let Some(result) = receipt.admit(
                &mut db,
                &handover_progress(&row),
                &[Change::PutHandover(&row)],
            )? {
                return Ok(result);
            }
            let flow = Flow {
                service,
                store,
                session,
                operations: operations.clone(),
                receipt,
                row,
            };
            flow.publish(&db)?;
            flow
        };
        let result = if args.action == Action::Start {
            flow.start(true)
        } else {
            flow.build(true, false)
        };
        flow.finish(result)
    }
}

impl Flow<'_> {
    fn publish(&self, store: &Store) -> Result<()> {
        let project = self.receipt.request.scope.project_id.as_deref();
        publish_role(self.service, store, project, &self.row.role_id);
        publish_receipt(self.service, store, &self.receipt)
    }

    // Only the caller with the project role lock changes phase or settles a receipt.
    fn update(&self, store: &mut Store) -> Result<()> {
        store
            .update_operation(
                self.receipt.request.op_id,
                &handover_progress(&self.row),
                None,
                now(),
                &[Change::PutHandover(&self.row)],
            )
            .map_err(store_failure)?;
        self.publish(store)
    }

    fn finish(&mut self, result: Result<JsonObject>) -> Result<JsonObject> {
        let _order = self.operations.lock().expect("role operations poisoned");
        let mut db = self.store.lock().expect("store poisoned");
        if result.is_err()
            && let Some(current) = db.handover(&self.row.id).map_err(store_failure)?
        {
            self.row = current;
        }
        if !self.row.unfinished() {
            cleanup(self.service, &self.row);
            if self.row.phase == Phase::Done {
                prune(self.service, &mut db, &self.row.role_id);
            }
        }
        match result {
            Err(cause) if self.row.unfinished() => {
                // A changed pack after confirmation has already returned to confirming
                // and failed this receipt in the same transaction.
                match self.receipt.check(&*db) {
                    Err(replay) if replay.code != ErrorCode::OpInProgress => Err(replay),
                    _ => self.finish_failure(&mut db, cause),
                }
            }
            Err(_) => self.receipt.check(&*db)?.ok_or_else(internal),
            success => success,
        }
    }

    fn finish_failure(&self, store: &mut Store, mut cause: Failure) -> Result<JsonObject> {
        cause.admitted = true;
        let mut ended = self.row.clone();
        fail(&mut ended, &cause);
        settle(
            store,
            &self.receipt,
            &handover_progress(&self.row),
            &Completion::Failed(wire_failure(cause.clone())),
            &[Change::PutHandover(&ended)],
        )?;
        cleanup(self.service, &ended);
        self.publish(store)?;
        Err(cause)
    }

    fn wait_idle(&self, wait: Duration) -> Result<()> {
        let deadline = Instant::now() + wait;
        loop {
            self.service.pty.check_stopping()?;
            {
                let _fence = self
                    .session
                    .lifecycle
                    .lock()
                    .expect("PTY lifecycle poisoned");
                let db = self.store.lock().expect("store poisoned");
                active(&db, &self.row)?;
                let Some(process) = self
                    .session
                    .running()
                    .filter(|process| process.generation == self.row.from_generation)
                else {
                    return Ok(());
                };
                if wait.is_zero() {
                    return Ok(());
                }
                let last_write = process.writer.last_write();
                if db
                    .claude_generation(&self.row.terminal_id, self.row.from_generation)
                    .map_err(store_failure)?
                    .is_some_and(|adapter| adapter.confirmed_idle(last_write))
                    && process.writer.check_handover_idle(last_write, false)
                {
                    return Ok(());
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(error(
                    ErrorCode::NotIdle,
                    "The agent did not confirm idle",
                    true,
                    json!({}),
                ));
            }
            std::thread::sleep(remaining.min(MONITOR_INTERVAL));
        }
    }

    fn request_note(&mut self) -> Result<()> {
        let timeout = Duration::from_millis(self.row.request.note_timeout_ms.into());
        let (process, reason) = {
            let _order = self.operations.lock().expect("role operations poisoned");
            let _fence = self
                .session
                .lifecycle
                .lock()
                .expect("PTY lifecycle poisoned");
            let mut db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            let process = self
                .session
                .running()
                .filter(|process| process.generation == self.row.from_generation);
            let adapter = db
                .claude_generation(&self.row.terminal_id, self.row.from_generation)
                .map_err(store_failure)?;
            let last_write = process
                .as_ref()
                .and_then(|process| process.writer.last_write());
            let preview =
                handover::note_preview(adapter.as_ref(), process.is_some(), last_write, false);
            let mut reason = if self.row.request.note == AdapterHandoverNoteMode::Skip {
                Some(Reason::NotRequested)
            } else {
                preview.reason.or(preview.reason_now)
            };
            if reason.is_none()
                && let Some(process) = &process
                && let Some(session) = adapter.and_then(|adapter| adapter.binding.session.id)
            {
                if process.writer.check_handover_idle(last_write, true) {
                    *process
                        .handover_note
                        .lock()
                        .expect("handover note poisoned") =
                        Some(NoteTurn::new(session, &self.row.id));
                } else {
                    reason = Some(if process.writer.last_write() != last_write {
                        Reason::DraftPossible
                    } else {
                        Reason::NotIdle
                    });
                }
            }
            if let Some(reason) = reason {
                self.row.note = note(NoteState::Skipped, Some(reason), None);
            }
            phase(
                &mut self.row,
                Phase::RequestingNote,
                reason.is_none().then_some(timeout),
            );
            self.update(&mut db)?;
            (process, reason)
        };
        if reason.is_some() {
            return Ok(());
        }
        let process = process.ok_or_else(internal)?;
        crate::projects::create::fault::point("handover_requesting_note");
        let text = self.note_turn(&process, timeout);
        let _order = self.operations.lock().expect("role operations poisoned");
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        let mut db = self.store.lock().expect("store poisoned");
        active(&db, &self.row)?;
        let mut turn = process
            .handover_note
            .lock()
            .expect("handover note poisoned");
        turn.take();
        self.row.note = match text {
            Ok(text)
                if self
                    .session
                    .running()
                    .is_some_and(|running| running.generation == process.generation) =>
            {
                let filtered = handover::filter(&text);
                let (text, _) = handover::cut_bytes(&filtered, filtered.len() as u64, NOTE_LIMIT);
                let terminal = terminal(&db, &self.row.terminal_id)?;
                let note_path = generation_directory(self.service, &terminal).join(GENERATION_NOTE);
                if write_private(self.service, &note_path, text.as_bytes()).is_ok() {
                    note(NoteState::Received, None, Some(text.len() as u64))
                } else {
                    note(NoteState::Failed, Some(Reason::NotKept), None)
                }
            }
            Ok(_) => note(NoteState::Failed, Some(Reason::Exited), None),
            Err(reason) => note(NoteState::Failed, Some(reason), None),
        };
        // A process exit between recording the note and the stop captures it
        // on the same path as a requested stop.
        phase(&mut self.row, Phase::Stopping, None);
        process.writer.hold_for_handover();
        self.update(&mut db)
    }

    fn note_turn(
        &self,
        process: &Running,
        timeout: Duration,
    ) -> std::result::Result<String, Reason> {
        let deadline = Instant::now() + timeout;
        let to = &self.row.request.to;
        let client = serde_json::to_value(to.client).expect("client serializes");
        let model = handover::filter(to.model.as_deref().unwrap_or("default"))
            .replace(char::is_control, " ");
        let (model, _) = handover::cut_bytes(&model, model.len() as u64, 256);
        let request = format!(
            "[adehq handover {}] adehq will now stop this session and hand the role to another agent ({}, {}). Do not run tools or edit files. Reply with a handover note in Markdown for that agent, under 3,000 words. Begin your reply with the line [adehq note {}], then these sections: Goal; Done; Current state of the work and the worktree; Next steps; Decisions and open questions for the owner; Pitfalls and dead ends; Key files and commands. Reply with the note only.",
            self.row.id,
            client.as_str().expect("client is a string"),
            model.replace('\n', " "),
            self.row.id
        );
        self.type_note_input(process, request.into_bytes(), deadline)?;
        let carriage = Instant::now() + Duration::from_millis(300);
        while Instant::now() < carriage {
            if let Some(outcome) = self.note_status(process, true)?.1 {
                return outcome;
            }
            std::thread::sleep(
                MONITOR_INTERVAL.min(carriage.saturating_duration_since(Instant::now())),
            );
        }
        self.type_note_input(process, vec![b'\r'], deadline)?;
        let submit = Instant::now() + self.service.note_submit;
        loop {
            let (submitted, outcome) = self.note_status(process, true)?;
            if let Some(outcome) = outcome {
                return outcome;
            }
            let now = Instant::now();
            if !submitted && now >= submit {
                return Err(Reason::NotSubmitted);
            }
            if now >= deadline {
                return Err(Reason::Timeout);
            }
            let remaining = if submitted {
                deadline
            } else {
                deadline.min(submit)
            };
            std::thread::sleep(MONITOR_INTERVAL.min(remaining.saturating_duration_since(now)));
        }
    }

    fn type_note_input(
        &self,
        process: &Running,
        bytes: Vec<u8>,
        deadline: Instant,
    ) -> std::result::Result<(), Reason> {
        let mut completion = {
            let _fence = self
                .session
                .lifecycle
                .lock()
                .expect("PTY lifecycle poisoned");
            if let Some(Err(reason)) = self.note_status(process, false)?.1 {
                return Err(reason);
            }
            process
                .writer
                .handover_input(bytes)
                .map_err(|_| Reason::NotSubmitted)?
        };
        loop {
            match completion.try_recv() {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(_)) | Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    if let Some(Err(reason)) = self.note_status(process, false)?.1 {
                        return Err(reason);
                    }
                    return Err(Reason::NotSubmitted);
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
            if let Some(Err(reason)) = self.note_status(process, false)?.1 {
                return Err(reason);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Reason::Timeout);
            }
            std::thread::sleep(MONITOR_INTERVAL.min(remaining));
        }
    }

    fn note_status(
        &self,
        process: &Running,
        take_success: bool,
    ) -> std::result::Result<(bool, Option<NoteOutcome>), Reason> {
        let db = self.store.lock().expect("store poisoned");
        if self.service.pty.check_stopping().is_err()
            || active(&db, &self.row).is_err()
            || process.tree.try_wait().is_ok_and(|status| status.is_some())
            || !self
                .session
                .running()
                .is_some_and(|running| running.generation == process.generation)
        {
            return Err(Reason::Exited);
        }
        let mut turn = process
            .handover_note
            .lock()
            .expect("handover note poisoned");
        let turn = turn.as_mut().ok_or(Reason::Exited)?;
        let outcome = if take_success || matches!(turn.outcome, Some(Err(_))) {
            turn.outcome.take()
        } else {
            None
        };
        Ok((turn.submitted, outcome))
    }

    fn stop(&mut self, grace_ms: Option<u32>) -> Result<()> {
        {
            let _order = self.operations.lock().expect("role operations poisoned");
            let _fence = self
                .session
                .lifecycle
                .lock()
                .expect("PTY lifecycle poisoned");
            let mut db = self.store.lock().expect("store poisoned");
            self.row = active(&db, &self.row)?;
            if self.row.phase != Phase::Stopping {
                if let Some(process) = self.session.running() {
                    process.writer.hold_for_handover();
                }
                phase(&mut self.row, Phase::Stopping, None);
                self.update(&mut db)?;
            }
        }
        crate::projects::create::fault::point("handover_stopping");
        // The project is free during the PTY close. A concurrent explicit
        // stop holds the project lock and runs after this tab's close.
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        let process = self.session.running();
        {
            let db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
        }
        self.service.pty.stop_role_process(
            self.service,
            self.store,
            &self.session,
            grace_ms,
            None,
        )?;
        if process.is_some_and(|process| {
            matches!(
                process.control.state(),
                ade_platform::TerminalState::Wedged { .. }
            )
        }) {
            return Err(timeout(
                "stop",
                grace_ms.map_or(self.service.pty.grace, |ms| {
                    Duration::from_millis(ms.into())
                }),
            ));
        }
        Ok(())
    }

    fn enter_build(&mut self) -> Result<()> {
        let _order = self.operations.lock().expect("role operations poisoned");
        let mut db = self.store.lock().expect("store poisoned");
        self.row = active(&db, &self.row)?;
        let mut terminal = terminal(&db, &self.row.terminal_id)?;
        if terminal.state == State::Lost && terminal.generation == self.row.from_generation {
            terminal.state = State::Exited;
            terminal.updated_at = now();
            db.apply(&[Change::PutTerminal(&terminal)])
                .map_err(store_failure)?;
        }
        phase(
            &mut self.row,
            Phase::Building,
            Some(self.service.handover_build),
        );
        self.update(&mut db)
    }

    fn build(&mut self, rebuild: bool, changed_at_spawn: bool) -> Result<JsonObject> {
        let limit = self.service.handover_build;
        let elapsed = Duration::from_millis(
            u64::try_from(now().saturating_sub(self.row.phase_started_at)).unwrap_or_default(),
        );
        let deadline = Instant::now() + limit.saturating_sub(elapsed);
        crate::projects::create::fault::point("handover_building");
        if Instant::now() >= deadline {
            return Err(timeout("build", limit));
        }
        let paths = paths(self.service, &self.row);
        let id = Uuid::parse_str(&self.row.id).map_err(|_| internal())?;
        let snapshot = {
            let db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            let to = &self.row.request.to;
            Snapshot::read(
                &db,
                &self.row.role_id,
                &AdapterHandoverTarget {
                    client: Some(to.client),
                    account_id: to.account_id.clone(),
                    model: to.model.clone(),
                    effort: to.effort.clone(),
                    session: AdapterSessionMode::New,
                },
                Some(&self.row),
            )?
        };
        let owner = if self.row.request.owner_note_set {
            Some(handover::read_text(&paths.state, OWNER_NOTE, 16 * 1024).map_err(|_| internal())?)
        } else {
            None
        };
        let note_body = if self.row.note.state == NoteState::Received {
            match handover::read_text(&paths.state, STATE_NOTE, NOTE_LIMIT) {
                Ok(text) => Some(text),
                Err(_) => {
                    self.row.note = note(NoteState::Failed, Some(Reason::NotKept), None);
                    None
                }
            }
        } else {
            None
        };
        let interrupted = handover::read_text(&paths.state, INTERRUPTED_TURN, 0).is_ok();
        let pack = snapshot.pack(
            self.service,
            id,
            owner.as_deref(),
            note_body.as_deref(),
            interrupted,
            deadline,
        );
        if Instant::now() >= deadline {
            return Err(timeout("build", limit));
        }
        {
            let db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
        }
        if rebuild {
            let root = paths.pack.ancestors().nth(3).ok_or_else(internal)?;
            PackPaths::prepare(
                &self.service.git,
                root,
                &self.service.platform.paths.dirs().state,
                id,
                deadline,
            )
            .map_err(|_| internal())?;
            paths.reset().map_err(|_| internal())?;
        }
        pack.write(&paths).map_err(|_| internal())?;
        {
            let _order = self.operations.lock().expect("role operations poisoned");
            let mut db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            if Instant::now() >= deadline {
                return Err(timeout("build", limit));
            }
            let digest = pack.sha256();
            self.row.pack_bytes = Some(pack.bytes());
            self.row.pack_sha256 = Some(digest.clone());
            self.row.parts = pack.parts;
            self.row.pack_kept = true;
            if self.row.request.confirm {
                phase(&mut self.row, Phase::Confirming, None);
                let completion = if changed_at_spawn {
                    let mut cause = changed(&digest);
                    cause.admitted = true;
                    Completion::Failed(wire_failure(cause))
                } else {
                    Completion::Succeeded(self.result(&db)?)
                };
                settle(
                    &mut db,
                    &self.receipt,
                    &handover_progress(&self.row),
                    &completion,
                    &[Change::PutHandover(&self.row)],
                )?;
                prune(self.service, &mut db, &self.row.role_id);
                self.publish(&db)?;
                return match completion {
                    Completion::Succeeded(result) => Ok(result),
                    Completion::Failed(_) => Err(changed(&digest)),
                };
            }
            phase(&mut self.row, Phase::Starting, None);
            self.update(&mut db)?;
        }
        self.start(false)
    }

    fn result(&self, store: &Store) -> Result<JsonObject> {
        let mut role = live_role(store, &self.row.role_id)?;
        let handover = self.row.stored_view();
        role.handover = Some(handover.clone());
        if self.row.confirm_op_id.is_some() {
            return Ok(object(HandoverConfirmResult { role, handover }));
        }
        let terminal = self.service.pty.load_view(
            self.service,
            store,
            terminal(store, &self.row.terminal_id)?,
        )?;
        Ok(object(LaunchResult {
            role,
            terminal,
            handover: Some(handover),
            r#move: None,
            assignment_id: None,
        }))
    }

    fn start(&mut self, confirmed: bool) -> Result<JsonObject> {
        crate::projects::create::fault::point("handover_before_spawn_fence");
        let project = self
            .receipt
            .request
            .scope
            .project_id
            .as_deref()
            .ok_or_else(internal)?
            .to_owned();
        let operations = self.operations.clone();
        let _order = operations.lock().expect("role operations poisoned");
        let turn = repository_turn(self.service, self.store, &project).map_err(|_| stale())?;
        let session = self.session.clone();
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (mut role, terminal, location, project_record) = {
            let db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            let role = live_role(&db, &self.row.role_id).map_err(|_| stale())?;
            let terminal = role_terminal(&db, &role).map_err(|_| stale())?;
            if terminal.id != self.row.terminal_id
                || terminal.generation != self.row.from_generation
                || terminal.state != State::Exited
                || session.running().is_some()
            {
                return Err(stale());
            }
            let location = role_location(self.service, &db, &project, &role_cwd(&terminal))
                .map_err(|_| stale())?;
            let pack_paths = paths(self.service, &self.row);
            if location.cwd != terminal.cwd_canonical
                || pack_paths.pack.ancestors().nth(3) != Some(location.cwd.as_path())
            {
                return Err(stale());
            }
            let project = role_project_record(&db, &project).map_err(|_| stale())?;
            (role, terminal, location, project)
        };
        let to = &self.row.request.to;
        role.client = to.client;
        role.model.clone_from(&to.model);
        role.effort.clone_from(&to.effort);
        let prompt = handover::first_prompt(
            &role.title,
            &self.row.request.from,
            Uuid::parse_str(&self.row.id).map_err(|_| internal())?,
            self.row.note.state == NoteState::Received,
        );
        let account_id = if self.row.request.explicit_account {
            to.account_id.as_deref()
        } else {
            None
        };
        // Plan before checking the digest so account refresh cannot widen the
        // time between validating the pack and admitting the new generation.
        let planned = plan_role(
            self.service,
            role,
            terminal,
            location,
            &project_record,
            LaunchOptions {
                account_id,
                registered_role: true,
                prompt: Some(&prompt),
                resume: None,
                gated: true,
            },
        );
        if let Ok(launch) = &planned {
            let db = self.store.lock().expect("store poisoned");
            let location = role_location(self.service, &db, &project, &role_cwd(&launch.row))
                .map_err(|_| stale())?;
            if location.cwd != launch.row.cwd_canonical {
                return Err(stale());
            }
        }
        let snapshot = handover::read_pack(&self.row, false);
        if snapshot.changed || !snapshot.pack_kept {
            if !confirmed {
                return Err(stale());
            }
            phase(
                &mut self.row,
                Phase::Building,
                Some(self.service.handover_build),
            );
            {
                let mut db = self.store.lock().expect("store poisoned");
                self.update(&mut db)?;
            }
            drop(_fence);
            drop(turn);
            drop(_order);
            return self.build(true, true);
        }
        let mut launch = planned?;
        if launch.account.as_ref().map(|account| &account.account_id) != to.account_id.as_ref() {
            return Err(stale());
        }
        launch.saves_account = self.row.request.explicit_account;
        launch.handover = Some(self.row.clone());
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Handover;
        let result = self.service.pty.launch_role(
            self.service,
            self.store,
            Some(&self.receipt),
            &session,
            (launch, turn),
            true,
        );
        reload(self.store, &mut self.row)?;
        if self.row.phase == Phase::Done {
            crate::projects::create::fault::point("handover_after_spawn_record");
        }
        result
    }
}

fn reload(store: &SharedStore, row: &mut HandoverRecord) -> Result<()> {
    let db = store.lock().expect("store poisoned");
    *row = db
        .handover(&row.id)
        .map_err(store_failure)?
        .ok_or_else(internal)?;
    Ok(())
}
