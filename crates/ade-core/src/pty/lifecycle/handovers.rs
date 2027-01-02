//! Durable handovers share role admission, tab stop and process spawn with relaunch.

use std::{collections::BTreeSet, io::Write};

use crate::{
    accounts::{
        billing_route::AntigravityPin,
        gate::{self, Gates},
        moves::{BillingCheck, skipped},
    },
    handover::{self, NOTE_LIMIT, PackPaths, Snapshot},
    store::{
        HandoverAccount, HandoverRecord, HandoverRequestRecord, PreparedLaunch, ProjectRecord,
    },
    wire::accounts::{LimitVerdict, MoveSkipReason},
    wire::agents::{
        AccountClient, AdapterHandoverAction as Action, AdapterHandoverFailure,
        AdapterHandoverKind, AdapterHandoverNote as Note, AdapterHandoverNoteMode,
        AdapterHandoverNoteReason as Reason, AdapterHandoverNoteState as NoteState,
        AdapterHandoverPart, AdapterHandoverPhase as Phase, AdapterHandoverRequest,
        AdapterHandoverTarget, AdapterRole, AdapterSessionMode, AdapterVerification,
        HandoverConfirmArgs, HandoverConfirmResult, RelaunchArgs,
    },
    wire::common::is_code,
};

use super::{roles::*, *};
use crate::pty::input::handover_conflict;
use crate::pty::standing::by_core;
use crate::supervisor::recovery_reason::{FreshAfterBilling, RecoveryEndReason, RecoveryLaunch};

const GENERATION_NOTE: &str = "handover-note.md";
const STATE_NOTE: &str = "note.md";
const OWNER_NOTE: &str = "owner_note.md";
const INTERRUPTED_TURN: &str = "interrupted-turn";
/// The bound of a failure's message, as of a task's title in the pack's parts.
const FAILURE_MESSAGE_CHARS: usize = 200;

pub(super) struct SpawnCommit {
    pub row: HandoverRecord,
    pub role: AdapterRole,
    pub prepared: PreparedLaunch,
    pub account: Option<AccountBinding>,
    pub saves_account: bool,
    pub choice: managed_plan::route::Choice,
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
    row.failure = Some(stored_failure(row.phase, cause));
    end(row, Phase::Failed);
}

/// What the record keeps of an error. It is stored and sent to the phone, so
/// `details` never goes in whole: only a reason that is a code, and the
/// message, which the core writes itself (library errors are mapped to its own
/// texts where they arise, as `sandbox_io` does). The one message built from
/// data names a sandbox project's folder and lists it in `paths`; it is left out.
fn stored_failure(phase: Phase, cause: &Failure) -> AdapterHandoverFailure {
    let detail = |key: &str| cause.details.get(key).and_then(serde_json::Value::as_str);
    // A refusal of a person's own server names it in `what` and its cause in `reason`.
    let causes: &[&str] = if detail("what") == Some("local_role") {
        &["reason"]
    } else {
        &["platform_code", "what", "reason"]
    };
    AdapterHandoverFailure {
        code: wire_failure(cause.clone()).code,
        phase,
        what: detail("what").map(str::to_owned),
        reason: causes
            .iter()
            .filter_map(|key| detail(key))
            .find(|value| is_code(value))
            .map(str::to_owned),
        message: (!cause.message.is_empty() && !cause.details.contains_key("paths"))
            .then(|| cause.message.chars().take(FAILURE_MESSAGE_CHARS).collect()),
    }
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
        .map_err(crate::store::dispatch_journal::at!())?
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
        let changes = [Change::PutHandover(&ended)];
        if let Some(receipt) = store.operation_row(id).map_err(store_failure)? {
            let receipt = Receipt {
                request: receipt.request,
            };
            settle(store, &receipt, &progress, &completion, &changes)?;
            publish_receipt(service, store, &receipt)?;
        } else {
            store.apply(&changes).map_err(store_failure)?;
        }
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
    let Some(role) = store
        .role_id(&terminal.id)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
        return Ok(None);
    };
    let Some(mut row) = store
        .unfinished_handover(&role)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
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
    receipt: Option<Receipt>,
    recovery_receipt: Option<Receipt>,
    project: String,
    pick: Option<Arc<managed_plan::Pick>>,
    antigravity_pin: Option<AntigravityPin>,
    recovery: Option<roles::recovery::Admission>,
    source_stop: Option<crate::wire::accounts::AccountGateStop>,
    admitted_prompt: bool,
    _replacing: Option<crate::pty::Replacing>,
    row: HandoverRecord,
}

pub(super) struct ManagedHandover<'a> {
    pub role_id: &'a str,
    pub generation: u64,
    pub source: ManagedSource,
    pub pick: Arc<managed_plan::Pick>,
    pub recovery: Option<roles::recovery::Admission>,
    pub recovery_receipt: Option<&'a Receipt>,
    pub recovery_op_id: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub(super) enum ManagedSource {
    Prompt(super::moves::PromptKey),
    Idle(Option<i64>),
    Gate,
    GateRestart,
    Ended,
}

impl ManagedSource {
    /// Whether the agent still stands, and is stopped only for this. A gate has ended it already.
    fn stands(self) -> bool {
        matches!(self, Self::Prompt(_) | Self::Idle(_))
    }
}

/// Whether a refusal can pass by itself, so that the same is worth another try later. Nothing has
/// been recorded or stopped, and it is neither the conversation nor the project's Git.
pub(super) fn may_pass(cause: &Failure) -> bool {
    !cause.admitted
        && cause.code != ErrorCode::MoveNotSupported
        && cause.details.get("reason") != Some(&json!("pack_not_ignored"))
}

/// What the plan hands over. The caller holds the project's role operations and its repository.
fn outgoing(
    service: &Service,
    store: &Store,
    project: &str,
    args: &ManagedHandover<'_>,
) -> Result<(AdapterRole, TerminalRecord, Location, Snapshot)> {
    let role = live_role(store, args.role_id)?;
    refuse(store, &role.id)?;
    let terminal = role_terminal(store, &role)?;
    expect_generation(terminal.generation, Some(args.generation))?;
    let _ = super::roles::person_stop::check_release(store, &role, None)?;
    let location = role_location(service, store, project, &role_cwd(&terminal))?;
    let selected = &args.pick.selected;
    let effort: Option<String> = selected.launch_effort.map(|effort| effort.name().into());
    let target = AdapterHandoverTarget {
        local: None,
        client: Some(selected.tuple.client),
        account_id: Some(selected.account_id.clone()),
        model: Some(selected.tuple.model.clone()),
        effort: effort.clone(),
        session: AdapterSessionMode::New,
    };
    let mut snapshot = Snapshot::read(store, &role.id, &target, None)?;
    snapshot.to.effort = effort;
    Ok((role, terminal, location, snapshot))
}

/// The record of a handover that nobody asked for, as it begins.
fn unattended_record(
    args: &ManagedHandover<'_>,
    id: Uuid,
    terminal: &str,
    snapshot: Snapshot,
    pack_dir: String,
) -> HandoverRecord {
    let kind = if snapshot.from.client == snapshot.to.client {
        AdapterHandoverKind::FreshSession
    } else {
        AdapterHandoverKind::OtherClient
    };
    let request = HandoverRequestRecord {
        explicit_account: true,
        account_from: Some(HandoverAccount::Plan),
        ..HandoverRequestRecord::new(
            snapshot.from,
            snapshot.to,
            &AdapterHandoverRequest {
                note: Some(AdapterHandoverNoteMode::Skip),
                owner_note: None,
                note_timeout_ms: None,
                confirm: Some(false),
            },
            false,
        )
    };
    let at = now();
    HandoverRecord {
        id: id.to_string(),
        role_id: args.role_id.into(),
        terminal_id: terminal.into(),
        op_id: args
            .recovery_op_id
            .map_or_else(|| id.to_string(), str::to_owned),
        confirm_op_id: None,
        kind,
        from_generation: args.generation,
        to_generation: None,
        phase: Phase::Stopping,
        phase_started_at: at,
        deadline_at: None,
        request,
        note: note(NoteState::Skipped, Some(Reason::NotRequested), None),
        parts: Vec::new(),
        pack_dir,
        pack_sha256: None,
        pack_bytes: None,
        pack_kept: false,
        failure: None,
        created_at: at,
        ended_at: None,
    }
}

impl Manager {
    pub(super) fn managed_handover(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        args: ManagedHandover<'_>,
    ) -> Result<JsonObject> {
        let project = role_project(store, args.role_id)?;
        let operations = self.project_role_operations(&project);
        let id = Uuid::now_v7();
        let client = args.pick.selected.tuple.client;
        let mut checked = if args.source.stands()
            || matches!(
                args.source,
                ManagedSource::Gate | ManagedSource::GateRestart
            )
            || client == AccountClient::Antigravity
            || client == AccountClient::Codex && real_sandbox(service, SandboxMode::Worktree)
        {
            self.check_successor(service, store, &args, (&project, id))?
        } else {
            None
        };
        let antigravity_pin = checked
            .as_mut()
            .and_then(|launch| launch.plan.antigravity_pin.take());
        let mut flow = {
            let _order = operations.lock().expect("role operations poisoned");
            let _turn = repository_turn(service, store, &project)?;
            let (_, terminal, location, snapshot) = {
                let db = store.lock().expect("store poisoned");
                outgoing(service, &db, &project, &args)?
            };
            let deadline = Instant::now() + service.handover_build;
            if fresh_after_billing(args.recovery.as_ref()).is_none()
                && !has_conversation(&snapshot.pack(service, id, None, None, false, deadline))
            {
                return Err(missing_conversation());
            }
            let pack_paths = PackPaths::prepare(
                &service.git,
                location.cwd.as_path(),
                &service.platform.paths.dirs().state,
                id,
                deadline,
            )?;
            let pack_dir = pack_paths.pack.to_str().ok_or_else(internal)?.to_owned();
            let session = self.session(&terminal)?;
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            super::moves::refuse_moving(&session)?;
            let mut db = store.lock().expect("store poisoned");
            args.pick.recheck(service, &db, None)?;
            refuse(&db, args.role_id)?;
            let current = super::terminal(&db, &terminal.id)?;
            expect_generation(current.generation, Some(args.generation))?;
            let role = live_role(&db, args.role_id)?;
            let _ = super::roles::person_stop::check_release(&db, &role, None)?;
            let mark = db
                .recovery_mark(&terminal.id, args.generation)
                .map_err(store_failure)?;
            if mark.stop.is_some()
                || db
                    .return_stop(&terminal.id, args.generation)
                    .map_err(store_failure)?
                    .is_some()
            {
                return Err(stale());
            }
            // A way back to another client begins a new session, and the agent can have been given a
            // task while that client was asked (pick.md, "Failback"). Its return stays due.
            if matches!(args.source, ManagedSource::Idle(_))
                && snapshot.from.client != snapshot.to.client
                && db.task_in_hand(args.role_id).map_err(store_failure)?
            {
                return Err(stale());
            }
            let source = db
                .claude_generation(&terminal.id, args.generation)
                .map_err(store_failure)?
                .filter(|adapter| {
                    adapter.binding.session.id == snapshot.from.session_id
                        && adapter.binding.session.verification == AdapterVerification::Verified
                })
                .ok_or_else(stale)?;
            let source_stop = if matches!(args.source, ManagedSource::Prompt(_)) {
                let account_id = snapshot.from.account_id.as_deref().ok_or_else(stale)?;
                let reading = db
                    .account(account_id)
                    .map_err(store_failure)?
                    .and_then(|row| row.account.limits);
                let until = if source.binding.client == crate::wire::agents::AccountClient::Codex {
                    super::moves::codex_limit_reset(
                        reading.as_ref(),
                        now(),
                        service.accounts.limits.fresh_ms,
                    )
                    .map_err(|_| stale())?
                } else {
                    None
                };
                Some(super::moves::prompt_gate_stop(
                    &source,
                    reading.as_ref(),
                    until,
                ))
            } else {
                None
            };
            let process = session.running();
            match (args.source, &process) {
                (ManagedSource::Prompt(expected), Some(process))
                    if process.generation == args.generation
                        && super::moves::prompt_key(&source, process, now()) == Some(expected)
                        && process.writer.check_handover_idle(expected.input, true) => {}
                (ManagedSource::Idle(input), Some(process))
                    if process.generation == args.generation
                        && super::moves::managed_idle(self, &session, process, &source, input)
                        && process.writer.check_handover_idle(input, true) => {}
                (ManagedSource::Gate | ManagedSource::GateRestart, None) => {
                    if matches!(args.source, ManagedSource::GateRestart)
                        && !super::gate_restart::still_eligible(
                            service,
                            &db,
                            &terminal.id,
                            args.generation,
                        )?
                    {
                        return Err(stale());
                    }
                    check_respawn(&current, args.generation)?;
                    let account = snapshot.from.account_id.as_deref().ok_or_else(stale)?;
                    if !managed_plan::source_blocked(
                        service,
                        &db,
                        (&project, args.role_id),
                        account,
                        (&terminal.id, args.generation),
                    )? {
                        return Err(stale());
                    }
                }
                (ManagedSource::Ended, None) => check_respawn(&current, args.generation)?,
                _ => return Err(stale()),
            }
            let mut row = unattended_record(&args, id, &terminal.id, snapshot, pack_dir);
            let at_gate = matches!(
                args.source,
                ManagedSource::Gate | ManagedSource::GateRestart
            );
            // check_successor proved the Claude payer for each of these limit handovers.
            let admitted_prompt = client == AccountClient::ClaudeCode
                && args.recovery_receipt.is_none()
                && (source_stop.is_some() || at_gate && source.binding.gate_stop.is_some());
            if at_gate {
                row.request.gate_stop = source.binding.gate_stop.filter(|stop| {
                    stop.gate == crate::wire::accounts::LimitGateKind::ProjectThreshold
                });
            }
            let flow = Flow {
                service,
                store,
                session: session.clone(),
                operations: operations.clone(),
                receipt: None,
                recovery_receipt: args.recovery_receipt.map(|receipt| Receipt {
                    request: receipt.request.clone(),
                }),
                project,
                pick: Some(args.pick),
                antigravity_pin,
                recovery: args.recovery,
                source_stop,
                admitted_prompt,
                _replacing: None,
                row,
            };
            if args.source.stands()
                && let Err(cause) =
                    flow.preflight_stop(&db, &role, checked.as_ref(), true, || Ok(()))
            {
                if let Some(process) = &process {
                    process.writer.release_handover_hold();
                }
                return Err(cause);
            }
            let decision = (flow.pick.as_ref())
                .and_then(|pick| pick.admitted(Some(&flow.row.id), args.generation + 1));
            if let Err(cause) =
                flow.update_with(&mut db, managed_plan::history::changes(decision.as_ref()))
            {
                if let Some(process) = process {
                    process.writer.release_handover_hold();
                }
                return Err(cause);
            }
            if pack_paths
                .admit(service.platform.paths.as_ref(), None)
                .is_err()
            {
                if let Some(process) = process {
                    process.writer.release_handover_hold();
                }
                return flow.finish_failure(&mut db, internal());
            }
            flow
        };
        let result = (|| {
            flow.stop(None, checked.as_ref())?;
            #[cfg(test)]
            self.pass_gate(&flow.row.terminal_id);
            flow.enter_build()?;
            flow.build(false, false)
        })();
        flow.finish(result)
    }

    /// Whatever can refuse the new agent's start is asked while the old one still stands: the
    /// sign-in of the account, its room, who pays and the launch itself. A client can take a
    /// quarter of a minute to answer, so nothing is held meanwhile. `managed_handover` then looks
    /// at the agent, its input and the plan once more before it stops anything. For an agent that a
    /// gate has stopped, check the account. A sandboxed Codex successor also needs its launch plan
    /// for the storage check.
    fn check_successor(
        &self,
        service: &Service,
        store: &SharedStore,
        args: &ManagedHandover<'_>,
        (project, id): (&str, Uuid),
    ) -> Result<Option<RoleLaunch>> {
        let (role, terminal, location, record, row) = {
            let operations = self.project_role_operations(project);
            let _order = operations.lock().expect("role operations poisoned");
            let _turn = repository_turn(service, store, project)?;
            let db = store.lock().expect("store poisoned");
            let (role, terminal, location, snapshot) = outgoing(service, &db, project, args)?;
            let row = unattended_record(args, id, &terminal.id, snapshot, String::new());
            let record = role_project_record(&db, project)?;
            (role, terminal, location, record, row)
        };
        #[cfg(test)]
        if args.source.stands() {
            self.pass_gate(args.role_id);
        }
        let pick = &args.pick;
        let account = || {
            let db = store.lock().expect("store poisoned");
            let role = live_role(&db, args.role_id)?;
            let _ = super::roles::person_stop::check_release(&db, &role, None)?;
            pick.recheck(service, &db, None).map_err(|cause| {
                // The tab shows why the account was left out, and its reading tells that best.
                let row = db.account(&pick.selected.account_id).ok().flatten();
                let full =
                    row.is_some_and(|row| service.target_verdict(&row) == LimitVerdict::Full);
                if full && !managed_plan::held_since_choice(&cause) {
                    skipped(&pick.selected.account_id, MoveSkipReason::ReadingFull)
                } else {
                    cause
                }
            })
        };
        // The choice itself has just asked Codex, and it asks for the room of every client.
        let client = pick.selected.tuple.client;
        if client == crate::wire::agents::AccountClient::ClaudeCode {
            let env = super::moves::billing_environment(service, client)?;
            let billing = BillingCheck {
                env: &env,
                codex_openai_thread: false,
            };
            let cwd = location.cwd.as_path();
            if args.source.stands() {
                service.check_new_session(&account()?, cwd, billing)?;
            } else {
                service.check_payer(&account()?, cwd, billing)?;
                // The answer can have taken back the numbers by which the account was chosen, and
                // adehq takes nobody to another one without numbers.
                account()?;
            }
        }
        let codex_storage =
            client == AccountClient::Codex && real_sandbox(service, role.sandbox_preference().mode);
        if !args.source.stands() && client != AccountClient::Antigravity && !codex_storage {
            return Ok(None);
        }
        let judged = by_time(args.recovery.as_ref());
        let mut launch = plan_successor(
            service,
            role,
            terminal,
            location,
            &record,
            &row,
            (Gates::Strict, judged, None, None),
        )?;
        if args.source.stands() || client == AccountClient::Antigravity {
            pick.pin(service, &account()?, &mut launch.plan)?;
        }
        Ok(Some(launch))
    }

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
        let (mut flow, checked) = {
            let _order = operations.lock().expect("role operations poisoned");
            let _turn = repository_turn(service, store, &project)?;
            let press = {
                let db = store.lock().expect("store poisoned");
                if let Some(result) = receipt.check(&*db)? {
                    return Ok(result);
                }
                if managed_plan::route::concerns(&db, args)? {
                    refuse_agents(receipt)?;
                    let role = live_role(&db, &args.role_id)?;
                    refuse(&db, &role.id)?;
                    let terminal = role_terminal(&db, &role)?;
                    expect_generation(terminal.generation, Some(args.expect_generation))?;
                    // A person's press by the plan is a start they asked for (accounts.md 4.4).
                    // One that takes the role's earlier kept choice passes as for a move.
                    let asked = args.by_plan && !by_core(&receipt.request.principal);
                    let gates = if asked {
                        Gates::PressedWithoutFull
                    } else {
                        Gates::Strict
                    };
                    let press =
                        managed_plan::route::Press::relaunch(service, &db, receipt, args, gates)?;
                    let location = role_location(service, &db, &project, &role_cwd(&terminal))?;
                    let worktree = location.worktree.as_deref();
                    relaunch_sandbox(service, &db, receipt, &role, args, worktree)?;
                    press
                } else {
                    None
                }
            };
            let mut pressed = managed_plan::PressedCharges::default();
            let route = press
                .map(|press| press.route(service, store, &BTreeSet::new(), &mut pressed))
                .transpose()?;
            let picked = route.as_ref().and_then(|route| route.pick.clone());
            let target = AdapterHandoverTarget {
                local: args.local.clone(),
                client: route.as_ref().map(|route| route.client).or(args.client),
                model: args.model.clone().flatten(),
                effort: args.effort.clone().flatten(),
                account_id: route
                    .as_ref()
                    .map(|route| route.account_id.clone())
                    .or_else(|| args.account_id.clone()),
                session: AdapterSessionMode::New,
            };
            let (role, terminal, snapshot, location, sandbox, project_record, release) = {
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
                super::roles::refuse_profile_client(args.profile, snapshot.to.client)?;
                if matches!(args.model, Some(None)) {
                    snapshot.to.model = None;
                }
                if matches!(args.effort, Some(None)) {
                    snapshot.to.effort = None;
                }
                if let Some(pick) = &picked {
                    let selected = &pick.selected;
                    snapshot.to.model = Some(selected.tuple.model.clone());
                    snapshot.to.effort = selected.launch_effort.map(|effort| effort.name().into());
                }
                refuse_agents(receipt)?;
                managed_plan::route::shown(
                    args.expect_account_id.as_deref(),
                    snapshot.to.account_id.as_deref(),
                )?;
                let worktree = location.worktree.as_deref();
                let sandbox = relaunch_sandbox(service, &db, receipt, &role, args, worktree)?;
                super::roles::sandbox_account_preflight(
                    service,
                    sandbox.mode,
                    &db,
                    snapshot.to.client,
                    snapshot.to.account_id.as_deref(),
                )?;
                let mut successor = role.clone();
                successor.patch_profile(args.profile);
                super::roles::permission_preflight(
                    service,
                    &db,
                    &successor,
                    snapshot.to.client,
                    snapshot.to.account_id.as_deref(),
                    location.cwd.as_path(),
                )?;
                refuse_held(&db, snapshot.to.account_id.as_deref())?;
                let project = role_project_record(&db, &project)?;
                let release = db
                    .person_stop(&role.id)
                    .map_err(store_failure)?
                    .map(|(id, _)| id);
                (
                    role, terminal, snapshot, location, sandbox, project, release,
                )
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
            let local = snapshot.from.local.is_some() || snapshot.to.local.is_some();
            let mut request_record =
                HandoverRequestRecord::new(snapshot.from, snapshot.to, request, confirm);
            if local {
                request_record.confirm = true;
            }
            request_record.explicit_account = args.account_id.is_some() || route.is_some();
            request_record.account_from = route.as_ref().map(|route| {
                if args.by_plan {
                    HandoverAccount::BackToPlan
                } else if route.pick.is_some() {
                    HandoverAccount::Plan
                } else {
                    HandoverAccount::Choice
                }
            });
            let sandbox_mode = sandbox.mode;
            request_record.sandbox = args.sandbox.map(|_| sandbox);
            request_record.sandbox_saved = Some(role.sandbox_preference());
            request_record.profile = args.profile;
            request_record.person_stop_release = release;
            let receipt = role_receipt(receipt, &terminal, &role, location.task.clone());
            let mut row = HandoverRecord {
                id: id.to_string(),
                role_id: role.id.clone(),
                terminal_id: terminal.id.clone(),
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
            let generation = terminal.generation;
            #[cfg(test)]
            self.pass_gate(&row.terminal_id);
            let limit_check = match route.as_ref().filter(|route| route.charge_read) {
                Some(route) => pressed.gate_read(&route.account_id),
                None => pressed.check(None),
            };
            let mut checked = plan_successor(
                service,
                role,
                terminal,
                location,
                &project_record,
                &row,
                (pressed_handover_gates(&row), false, Some(limit_check), None),
            )?;
            if let Some(pick) = picked.as_ref().filter(|pick| {
                pick.selected.tuple.client == crate::wire::agents::AccountClient::Antigravity
            }) {
                let account =
                    pick.recheck(service, &store.lock().expect("store poisoned"), None)?;
                pick.pin(service, &account, &mut checked.plan)?;
            }
            let antigravity_pin = checked.plan.antigravity_pin.take();
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            phase(
                &mut row,
                Phase::WaitingIdle,
                (!wait.is_zero() && session.running().is_some()).then_some(wait),
            );
            let mut db = store.lock().expect("store poisoned");
            sandbox_storage_preflight(
                service,
                sandbox_mode,
                &db,
                &checked.plan,
                row.request.to.account_id.as_deref(),
            )?;
            check_restart_sandbox(service, &db, sandbox_mode, &checked.row, &checked.plan)?;
            let decision = (picked.as_ref()).and_then(|pick| pick.admitted(None, generation + 1));
            let mut changes = vec![Change::PutHandover(&row)];
            changes.extend(managed_plan::history::changes(decision.as_ref()));
            if let Some(result) = receipt.admit(&mut db, &handover_progress(&row), &changes)? {
                return Ok(result);
            }
            let flow = Flow {
                service,
                store,
                session: session.clone(),
                operations: operations.clone(),
                receipt: Some(receipt),
                recovery_receipt: None,
                project,
                pick: picked,
                antigravity_pin,
                recovery: None,
                source_stop: None,
                admitted_prompt: false,
                _replacing: None,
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
            (flow, checked)
        };
        crate::projects::create::fault::point("handover_waiting_idle");
        let result = (|| {
            flow.begin_stop(wait)?;
            flow.stop(args.grace_ms, Some(&checked))?;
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
                receipt: Some(receipt),
                recovery_receipt: None,
                project,
                pick: None,
                antigravity_pin: None,
                recovery: None,
                source_stop: None,
                admitted_prompt: false,
                _replacing: None,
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
        publish_role(self.service, store, Some(&self.project), &self.row.role_id);
        if let Some(receipt) = &self.receipt {
            publish_receipt(self.service, store, receipt)?;
        }
        Ok(())
    }

    // Only the caller with the project role lock changes phase or settles a receipt.
    fn update(&self, store: &mut Store) -> Result<()> {
        self.update_with(store, Vec::new())
    }

    fn update_with(&self, store: &mut Store, extra: Vec<Change<'_>>) -> Result<()> {
        let mut changes = vec![Change::PutHandover(&self.row)];
        changes.extend(extra);
        if let Some(receipt) = &self.receipt {
            store.update_operation(
                receipt.request.op_id,
                &handover_progress(&self.row),
                None,
                now(),
                &changes,
            )
        } else {
            store.apply(&changes)
        }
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
                let Some(receipt) = &self.receipt else {
                    return self.finish_failure(&mut db, cause);
                };
                match receipt.check(&*db) {
                    Err(replay) if replay.code != ErrorCode::OpInProgress => Err(replay),
                    _ => self.finish_failure(&mut db, cause),
                }
            }
            Err(cause) => match &self.receipt {
                Some(receipt) => receipt.check(&*db)?.ok_or_else(internal),
                None => Err(cause),
            },
            success => success,
        }
    }

    fn finish_failure(&self, store: &mut Store, mut cause: Failure) -> Result<JsonObject> {
        cause.admitted = true;
        let mut ended = self.row.clone();
        fail(&mut ended, &cause);
        let changes = [Change::PutHandover(&ended)];
        if let Some(receipt) = &self.receipt {
            settle(
                store,
                receipt,
                &handover_progress(&self.row),
                &Completion::Failed(wire_failure(cause.clone())),
                &changes,
            )?;
        } else {
            store.apply(&changes).map_err(store_failure)?;
        }
        cleanup(self.service, &ended);
        self.publish(store)?;
        Err(cause)
    }

    fn sandbox_mode(&self, role: &AdapterRole) -> Result<crate::wire::agents::SandboxMode> {
        let saved = role.sandbox_preference();
        if self
            .row
            .request
            .sandbox_saved
            .as_ref()
            .is_some_and(|expected| expected != &saved)
        {
            return Err(error(
                ErrorCode::Conflict,
                "The worktree sandbox preference changed",
                true,
                json!({"state": "terms_changed"}),
            ));
        }
        Ok(self.row.request.sandbox.as_ref().unwrap_or(&saved).mode)
    }

    fn check_sandbox(
        &self,
        store: &Store,
        role: &AdapterRole,
    ) -> Result<crate::wire::agents::SandboxMode> {
        let mode = self.sandbox_mode(role)?;
        let terminal = role_terminal(store, role)?;
        super::roles::sandbox_preflight(
            self.service,
            mode,
            store,
            terminal.worktree_id.as_deref(),
        )?;
        let to = &self.row.request.to;
        super::roles::sandbox_account_preflight(
            self.service,
            mode,
            store,
            to.client,
            to.account_id.as_deref(),
        )?;
        let mut successor = role.clone();
        successor.patch_profile(self.row.request.profile);
        super::roles::permission_preflight(
            self.service,
            store,
            &successor,
            to.client,
            to.account_id.as_deref(),
            terminal.cwd_canonical.as_path(),
        )?;
        Ok(mode)
    }

    fn preflight_stop(
        &self,
        store: &Store,
        role: &AdapterRole,
        checked: Option<&RoleLaunch>,
        outgoing_running: bool,
        recheck_account: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let mode = self.check_sandbox(store, role)?;
        let to = &self.row.request.to;
        if to.client == AccountClient::Codex && real_sandbox(self.service, mode) {
            sandbox_storage_preflight(
                self.service,
                mode,
                store,
                &checked.ok_or_else(stale)?.plan,
                to.account_id.as_deref(),
            )?;
        }
        recheck_account()?;
        if outgoing_running && real_sandbox(self.service, mode) {
            let checked = checked.ok_or_else(stale)?;
            check_restart_sandbox(self.service, store, mode, &checked.row, &checked.plan)?;
        }
        Ok(())
    }

    /// The plan replaces the agent with nobody there. A person's replacement has their receipt.
    fn unattended(&self) -> bool {
        self.pick.is_some() && self.receipt.is_none()
    }

    /// The pick of a replacement that waited for its person: the account and the model they
    /// confirmed, weighed again.
    fn pick_again(&mut self) -> Result<()> {
        let from = self.row.request.account_from;
        if self.pick.is_some()
            || !matches!(
                from,
                Some(HandoverAccount::Plan | HandoverAccount::BackToPlan)
            )
        {
            return Ok(());
        }
        let (role, cwd, decision) = {
            let db = self.store.lock().expect("store poisoned");
            let role = live_role(&db, &self.row.role_id)?;
            let cwd = role_terminal(&db, &role)?.cwd_canonical;
            let kept = |id: &str| {
                let op = Uuid::parse_str(id).map_err(|_| internal())?;
                db.pick_decision_for_op(op).map_err(store_failure)
            };
            // One that nobody asked for has its own id, as in the store's `follow_handover`.
            let decision = match kept(&self.row.id)? {
                None => kept(&self.row.op_id)?,
                own => own,
            };
            (role, cwd, decision)
        };
        self.pick = managed_plan::route::again(
            self.service,
            self.store,
            &role,
            &self.row.request.to,
            cwd.as_path(),
            // The confirmation looks as the press did.
            matches!(from, Some(HandoverAccount::BackToPlan)),
        )?
        .map(|pick| match decision {
            Some(decision) => pick.continues(decision.decision_id),
            None => pick,
        })
        .map(Arc::new);
        Ok(())
    }

    fn begin_stop(&mut self, wait: Duration) -> Result<()> {
        let deadline = Instant::now() + wait;
        loop {
            self.service.pty.check_stopping()?;
            {
                let _order = self.operations.lock().expect("role operations poisoned");
                let _fence = self
                    .session
                    .lifecycle
                    .lock()
                    .expect("PTY lifecycle poisoned");
                let mut db = self.store.lock().expect("store poisoned");
                self.row = active(&db, &self.row)?;
                // Recheck terms on each idle poll. The PTY and account
                // probes run under the fence in stop(), before closing.
                self.sandbox_mode(&live_role(&db, &self.row.role_id)?)?;
                let process = self
                    .session
                    .running()
                    .filter(|process| process.generation == self.row.from_generation);
                let held = match process.as_ref() {
                    Some(process) if wait.is_zero() => {
                        process.writer.hold_for_handover();
                        true
                    }
                    Some(process) => db
                        .claude_generation(&self.row.terminal_id, self.row.from_generation)
                        .map_err(store_failure)?
                        .is_some_and(|adapter| {
                            matches!(
                                self.service.pty.role_rest(&self.session.id, &adapter),
                                crate::pty::rest::Rest::Ready { last_write, .. }
                                    if process.writer.check_handover_idle(last_write, true)
                            )
                        }),
                    None => true,
                };
                if held {
                    let reason = match self.row.request.note {
                        AdapterHandoverNoteMode::Request => Reason::NoNoteTransport,
                        AdapterHandoverNoteMode::Skip => Reason::NotRequested,
                    };
                    self.row.note = note(NoteState::Skipped, Some(reason), None);
                    phase(&mut self.row, Phase::Stopping, None);
                    let result = self.update(&mut db);
                    if result.is_err()
                        && let Some(process) = process
                    {
                        process.writer.release_handover_hold();
                    }
                    return result;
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

    fn stop(&mut self, grace_ms: Option<u32>, checked: Option<&RoleLaunch>) -> Result<()> {
        crate::projects::create::fault::point("handover_stopping");
        // The project is free during the PTY close. A concurrent explicit
        // stop holds the project lock and runs after this tab's close.
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        let process = self.session.running();
        // The start would refuse this too, but then the agent has already ended.
        if let Err(cause) = crate::agents::own_program::forwarder(self.service) {
            if let Some(process) = &process {
                process.writer.release_handover_hold();
            }
            return Err(cause);
        }
        {
            let mut db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            let to = &self.row.request.to;
            if let Err(cause) = self.preflight_stop(
                &db,
                &live_role(&db, &self.row.role_id)?,
                checked,
                process.is_some(),
                || {
                    refuse_held(&db, to.account_id.as_deref())?;
                    // The outgoing agent goes on when the account no longer takes the new one.
                    if let Some(pick) = &self.pick
                        && !self.unattended()
                    {
                        pick.recheck_admitted(self.service, &db, None)?;
                    }
                    if self.receipt.is_some()
                        && let Some(id) = &self.row.request.to.account_id
                    {
                        let account = db
                            .account(id)
                            .map_err(store_failure)?
                            .ok_or_else(|| not_found("account", id))?;
                        gate::check_person_start(
                            self.service,
                            &db,
                            &account,
                            Some(&self.project),
                            pressed_handover_gates(&self.row),
                            false,
                        )?;
                    }
                    Ok(())
                },
            ) {
                if let Some(process) = &process {
                    process.writer.release_handover_hold();
                }
                return Err(cause);
            }
            if let (Some(stop), Some(pick)) = (&self.source_stop, &self.pick) {
                let mut adapter = db
                    .claude_generation(&self.row.terminal_id, self.row.from_generation)
                    .map_err(store_failure)?
                    .ok_or_else(stale)?;
                adapter.binding.gate_stop = Some(stop.clone());
                adapter.failback_plan = Some(pick.plan().revision());
                if let Err(cause) = db.save_claude(&self.row.terminal_id, &adapter) {
                    if let Some(process) = &process {
                        process.writer.release_handover_hold();
                    }
                    return Err(store_failure(cause));
                }
            }
        }
        self._replacing = self.session.replace_running(self.store);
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
        if self.unattended()
            && !db
                .generation(&terminal.id, self.row.from_generation)
                .map_err(store_failure)?
                .is_some_and(|row| row.ended_at.is_some() && row.survivors == Survivors::None)
        {
            return Err(stale());
        }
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
        #[cfg(test)]
        self.service
            .pty
            .pass_gate(&format!("{}/handover-pack", self.row.terminal_id));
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
                    local: None,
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
        let has_context = has_conversation(&pack);
        if self.unattended()
            && !has_context
            && fresh_after_billing(self.recovery.as_ref()).is_none()
        {
            return Err(missing_conversation());
        }
        if let Some(admission) = &mut self.recovery {
            admission.set_handover_context(has_context);
        }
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
                    self.receipt.as_ref().ok_or_else(internal)?,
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
            unread_dispatch_after_reset: None,
        }))
    }

    fn start(&mut self, confirmed: bool) -> Result<JsonObject> {
        crate::projects::create::fault::point("handover_before_spawn_fence");
        if self.row.request.to.client == crate::wire::agents::AccountClient::ClaudeCode {
            crate::pty::managed::prepare_inherited(
                self.service,
                self.store,
                &self.row.terminal_id,
                self.row.from_generation,
            )?;
        }
        self.pick_again()?;
        let project = self.project.clone();
        let operations = self.operations.clone();
        let _order = operations.lock().expect("role operations poisoned");
        let turn = repository_turn(self.service, self.store, &project).map_err(|_| stale())?;
        let session = self.session.clone();
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (role, terminal, location, project_record, sandbox) = {
            let db = self.store.lock().expect("store poisoned");
            active(&db, &self.row)?;
            let role = live_role(&db, &self.row.role_id).map_err(|_| stale())?;
            let terminal = role_terminal(&db, &role).map_err(|_| stale())?;
            let restarting_gate = self.unattended()
                && self.pick.is_some()
                && self
                    .service
                    .gate_restart_held(&terminal.id, self.row.from_generation);
            if restarting_gate
                && !super::gate_restart::still_eligible(
                    self.service,
                    &db,
                    &terminal.id,
                    self.row.from_generation,
                )?
            {
                return Err(stale());
            }
            if terminal.id != self.row.terminal_id
                || terminal.generation != self.row.from_generation
                || !(terminal.state == State::Exited
                    || restarting_gate && terminal.state == State::Lost)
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
            let sandbox = self.check_sandbox(&db, &role)?;
            let _ = super::roles::person_stop::check_release(
                &db,
                &role,
                self.row.request.person_stop_release.as_deref(),
            )?;
            (role, terminal, location, project, sandbox)
        };
        // Plan before checking the digest so account refresh cannot widen the
        // time between validating the pack and admitting the new generation.
        let planned = plan_successor(
            self.service,
            role,
            terminal,
            location,
            &project_record,
            &self.row,
            (
                if self.receipt.is_some() {
                    pressed_handover_gates(&self.row)
                } else {
                    Gates::Strict
                },
                by_time(self.recovery.as_ref()),
                self.pick
                    .as_ref()
                    .filter(|pick| pick.charge_read)
                    .map(|pick| gate::StartLimitCheck {
                        account: Some(pick.selected.account_id.as_str()),
                        ..gate::StartLimitCheck::default()
                    }),
                self.recovery
                    .as_ref()
                    .map(roles::recovery::Admission::launch),
            ),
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
        let to = &self.row.request.to;
        let from = self.row.request.account_from;
        // A replacement with nobody there keeps the role on the account it went to, which is
        // never a person's choice (`Change::PutRoleAccount`).
        launch.saves_account =
            self.row.request.explicit_account && (from.is_none() || self.unattended());
        launch.choice = match from {
            Some(HandoverAccount::BackToPlan) => managed_plan::route::Choice::Plan,
            // Only the person asks for a replacement.
            None if launch.saves_account => managed_plan::route::Choice::Person,
            _ => managed_plan::route::Choice::Keep,
        };
        // The form shows the client the agent runs on, so only another one is a choice.
        if !self.unattended() && to.client != self.row.request.from.client {
            let db = self.store.lock().expect("store poisoned");
            if managed_plan::read(&db, &launch.role.project_id)?.is_some() {
                launch.client_choice = managed_plan::route::Choice::Person;
            }
        }
        if let Some(pick) = &self.pick {
            let account = pick.recheck_admitted(
                self.service,
                &self.store.lock().expect("store poisoned"),
                None,
            )?;
            if let Some(proof) = self.antigravity_pin.take() {
                proof
                    .carry(self.service, &account, &mut launch.plan)
                    .map_err(|cause| cause.error(&account.account.id))?;
            } else {
                pick.pin(self.service, &account, &mut launch.plan)?;
            }
            launch.saves_account = false;
            launch.non_metered = true;
            launch.account_pick = Some(pick.clone());
        }
        launch.sandbox = sandbox;
        launch.person_stop_release = self.row.request.person_stop_release.clone();
        launch.handover = Some(self.row.clone());
        launch.admitted_prompt = self.admitted_prompt;
        launch.recovery = self.recovery.take();
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Handover;
        let result = self.service.pty.launch_role(
            self.service,
            self.store,
            self.receipt.as_ref().or(self.recovery_receipt.as_ref()),
            &session,
            (launch, turn),
            self.receipt.is_some(),
        );
        reload(self.store, &mut self.row)?;
        if self.row.phase == Phase::Done {
            crate::projects::create::fault::point("handover_after_spawn_record");
        }
        result
    }
}

/// A replacement with a handover is the person's own (handover.md 1.3).
fn refuse_agents(receipt: &Receipt) -> Result<()> {
    use crate::wire::common::PrincipalKind;
    let principal = &receipt.request.principal;
    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Ok(());
    }
    Err(crate::ipc::control::grants::denied(
        principal.set,
        "agent.relaunch",
        "owner_only",
    ))
}

/// The sandbox a replacement starts in, refused when it cannot be, whatever the account is.
fn relaunch_sandbox(
    service: &Service,
    store: &Store,
    receipt: &Receipt,
    role: &AdapterRole,
    args: &RelaunchArgs,
    worktree: Option<&str>,
) -> Result<crate::wire::agents::SandboxPreference> {
    let sandbox = crate::ipc::control::grants::sandbox_preference(
        store,
        &receipt.request.principal,
        "agent.relaunch",
        role,
        args.sandbox,
    )?;
    super::roles::sandbox_preflight(service, sandbox.mode, store, worktree)?;
    Ok(sandbox)
}

/// Whether a recovery goes on by the announced reset of its account (`LaunchOptions::gates_judged`).
fn by_time(recovery: Option<&roles::recovery::Admission>) -> bool {
    recovery.is_some_and(roles::recovery::Admission::by_time)
}

fn fresh_after_billing(recovery: Option<&roles::recovery::Admission>) -> Option<FreshAfterBilling> {
    recovery.and_then(roles::recovery::Admission::fresh_after_billing)
}

/// The launch of the agent that takes the role over. It is planned before the agent stops, so that
/// whatever refuses the start leaves it working, and again for the start itself.
fn plan_successor(
    service: &Service,
    mut role: AdapterRole,
    terminal: TerminalRecord,
    location: Location,
    project: &ProjectRecord,
    row: &HandoverRecord,
    (gates, gates_judged, limit_check, replacement): (
        Gates,
        bool,
        Option<gate::StartLimitCheck<'_>>,
        Option<RecoveryLaunch>,
    ),
) -> Result<RoleLaunch> {
    let request = &row.request;
    let to = &request.to;
    role.client = to.client;
    role.local.clone_from(&to.local);
    role.model.clone_from(&to.model);
    role.effort.clone_from(&to.effort);
    role.patch_profile(request.profile);
    let prompt = handover::successor_prompt(
        role.shown_title(),
        &request.from,
        Uuid::parse_str(&row.id).map_err(|_| internal())?,
        row.note.state == NoteState::Received,
        replacement,
    );
    let account_id = to
        .account_id
        .as_deref()
        .filter(|_| request.explicit_account);
    let launch = plan_role(
        service,
        role,
        terminal,
        location,
        project,
        LaunchOptions {
            managed: None,
            account_id,
            registered_role: true,
            prompt: Some(&prompt),
            mail: super::roles::LaunchMail::WithPrompt,
            resume: None,
            gated: true,
            gates_judged,
            start_bound: crate::accounts::gate::start_bound::StartBound::Open,
            limit_check,
            gates,
            codex_rights: None,
        },
    )?;
    // The role's saved account or the default one can change after the handover named it.
    if launch.account.as_ref().map(|account| &account.account_id) != to.account_id.as_ref() {
        return Err(stale());
    }
    // The role's own server may have named the model, and it ends with the agent.
    if launch.role.client == crate::wire::agents::AccountClient::OpenCode2 {
        crate::agents::opencode::server::finds_a_model(&launch.plan).map_err(opencode_refused)?;
    }
    Ok(launch)
}

/// A named handover or a press by the plan uses the person's gates, without an offer.
fn pressed_handover_gates(row: &HandoverRecord) -> Gates {
    let asked = match row.request.account_from {
        Some(from) => matches!(from, HandoverAccount::BackToPlan),
        None => row.request.explicit_account,
    };
    if asked {
        Gates::PressedWithoutFull
    } else {
        Gates::StrictHandover
    }
}

fn refuse_held(store: &Store, account: Option<&str>) -> Result<()> {
    account.map_or(Ok(()), |id| crate::accounts::gate::refuse_held(store, id))
}

fn has_conversation(pack: &handover::Pack) -> bool {
    pack.parts.iter().any(|part| {
        matches!(part, AdapterHandoverPart::Transcript(transcript)
            if transcript.detail.as_ref().is_some_and(|detail| detail.turns > 0))
    })
}

fn missing_conversation() -> Failure {
    error(
        ErrorCode::MoveNotSupported,
        "The outgoing conversation could not be read for handover",
        false,
        json!({"reason": RecoveryEndReason::HandoverTranscriptUnavailable.code()}),
    )
}

fn reload(store: &SharedStore, row: &mut HandoverRecord) -> Result<()> {
    let db = store.lock().expect("store poisoned");
    *row = db
        .handover(&row.id)
        .map_err(store_failure)?
        .ok_or_else(internal)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: &str = "api_key = 'fixture-private-value'";

    fn stored(cause: &Failure) -> AdapterHandoverFailure {
        let failure = stored_failure(Phase::Starting, cause);
        let text = serde_json::to_string(&failure).unwrap();
        assert!(!text.contains("fixture-private"), "{text}");
        failure
    }

    fn spawn_failed(message: &str, details: serde_json::Value) -> Failure {
        error(ErrorCode::SpawnFailed, message, false, details)
    }

    #[test]
    fn a_failed_move_to_a_persons_server_keeps_its_cause() {
        let failure = stored(&spawn_failed(
            "The model server did not answer",
            json!({"what": "local_role", "reason": "local_server"}),
        ));
        assert_eq!(failure.what.as_deref(), Some("local_role"));
        assert_eq!(failure.reason.as_deref(), Some("local_server"));
    }

    #[test]
    fn a_failure_keeps_the_reason_code_and_the_cores_own_message() {
        let failure = stored(&sandbox_error("Could not start Bubblewrap"));
        assert_eq!(failure.code, "spawn_failed");
        assert_eq!(failure.phase, Phase::Starting);
        assert_eq!(failure.what, None);
        assert_eq!(failure.reason.as_deref(), Some("sandbox_launch_failed"));
        assert_eq!(
            failure.message.as_deref(),
            Some("Could not start Bubblewrap")
        );

        // The platform's code first, then `what`, then `reason`; the rest stays out.
        for (details, reason) in [
            (
                json!({"platform_code": "io", "what": "spawn", "reason": "expired"}),
                Some("io"),
            ),
            (json!({"what": "spawn", "reason": "expired"}), Some("spawn")),
            (
                json!({"reason": "expired", "account_id": "a"}),
                Some("expired"),
            ),
            (
                json!({"path": "/fixture-private", "installed_version": "1"}),
                None,
            ),
        ] {
            let failure = stored(&spawn_failed("The terminal could not start", details));
            assert_eq!(failure.reason.as_deref(), reason);
            assert_eq!(
                failure.message.as_deref(),
                Some("The terminal could not start")
            );
        }
        let timed_out = stored(&timeout("stop", Duration::from_secs(1)));
        assert_eq!(timed_out.what.as_deref(), Some("stop"));
        assert_eq!(timed_out.reason.as_deref(), Some("stop"));
    }

    #[test]
    fn a_failure_keeps_no_settings_no_path_and_no_library_answer() {
        // The settings' own parse error quotes the line it could not read.
        let parse = format!("{PRIVATE} trailing")
            .parse::<toml::Table>()
            .unwrap_err();
        assert!(parse.to_string().contains("fixture-private"));
        let failure = stored(&sandbox_io(std::io::Error::other(parse)));
        assert_eq!(failure.reason.as_deref(), Some("sandbox_launch_failed"));
        assert_eq!(
            failure.message.as_deref(),
            Some("Check the sandbox paths, client settings and session bus")
        );

        // The platform's own words stay behind its code.
        let failure = stored(&spawn_failure(PlatformError::NotFound {
            what: "program",
            detail: PRIVATE.into(),
        }));
        assert_eq!(failure.reason.as_deref(), Some("not_found"));
        assert_eq!(
            failure.message.as_deref(),
            Some("The terminal could not start")
        );

        // A reason that is a sentence is not a code.
        let long = "a".repeat(65);
        for value in [PRIVATE, "", "Expired", "fixture-private", long.as_str()] {
            let failure = stored(&spawn_failed(
                "The terminal could not start",
                json!({"reason": value}),
            ));
            assert_eq!(failure.reason, None, "{value}");
        }

        // The message that names a sandbox project's folder.
        let failure = stored(&error(
            ErrorCode::RepositoryIdentityMismatch,
            "ADE could not verify this sandbox path: /fixture-private",
            false,
            json!({"reason": "sandbox_identity", "paths": ["/fixture-private"]}),
        ));
        assert_eq!(failure.reason.as_deref(), Some("sandbox_identity"));
        assert_eq!(failure.message, None);
    }

    #[test]
    fn a_failures_message_is_bounded_in_characters() {
        let failure = stored(&spawn_failed(&"д".repeat(500), json!({})));
        assert_eq!(failure.message, Some("д".repeat(200)));
    }

    #[test]
    fn a_failure_reads_without_the_new_fields_and_with_unknown_ones() {
        let old = r#"{"code":"spawn_failed","phase":"starting"}"#;
        let failure: AdapterHandoverFailure = serde_json::from_str(old).unwrap();
        assert_eq!((&failure.reason, &failure.message), (&None, &None));
        assert_eq!(serde_json::to_string(&failure).unwrap(), old);

        // A build reads a record with fields it does not know, as one from
        // before `reason` and `message` reads theirs.
        let newer = r#"{"code":"spawn_failed","phase":"starting","later":"field"}"#;
        assert_eq!(
            serde_json::from_str::<AdapterHandoverFailure>(newer).unwrap(),
            failure
        );
    }
}
