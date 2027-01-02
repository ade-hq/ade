//! Return stops use generation-scoped turn evidence and the PTY writer fence.
use super::{
    Manager, Result, Running, Session,
    input::{OwnerInput, WakeContext, WakeInput},
    lifecycle::SharedStore,
    same_codex_binding, store_failure,
};
use crate::{
    agents::turn_end::TurnOutcome,
    clients::still_runs,
    ipc::Caller,
    notifications::Typed,
    store::{
        Change, EndReason, Store,
        tasks::{
            Notice, PlainNotice, TaskMutation, TaskRecord, TaskWrite,
            dispatch_queue::QueuedDispatch, millis,
        },
    },
    supervisor::{Service, now},
    wire::{
        accounts::AccountClient,
        agents::{
            AdapterReportSource, AdapterSession, AdapterState, AdapterVerification, ReportArgs,
        },
        control::ControlSet,
        tasks::{TaskDispatchQueueReason, TaskNotice, TaskNoticeEvent, TaskRef},
    },
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{Arc, MutexGuard, mpsc},
};

const RETURN_STOP_NOTICE_MS: i64 = 120_000;

#[derive(Default)]
pub(super) struct Evidence {
    armed: bool,
    observation: u64,
    complete: Option<u64>,
    idle: Option<u64>,
    interrupted: Option<u64>,
    warned: BTreeSet<String>,
    settled_input: u64,
    submissions: u64,
    prompt: Option<(u64, Option<String>)>,
    active: bool,
    codex_end: Option<String>,
    codex_session: Option<AdapterSession>,
    codex_mail_settled: Option<u64>,
    codex_mail_submissions: u64,
    codex_mail_closed: bool,
    kept: Option<Kept>,
    #[cfg(test)]
    before_fence: Option<Box<dyn FnOnce() + Send>>,
}

/// The stop after a hand-in of a client that reports no end of its turns (tasks.md 2.2). The core
/// keeps it in memory and stores it only as it carries it out, so that no stop and no dispatch
/// ever waits for a proof that may not come.
struct Kept {
    /// When the hand-in was accepted.
    at: i64,
    /// What whoever gave the task out is told, once, if the agent runs on past the bound.
    untold: Option<PlainNotice>,
    /// The person did something for the agent since, or had an unsent line in its tab.
    given_up: bool,
    /// The server has been asked whether the agent only waits after the end at this time.
    check: Option<(i64, mpsc::Receiver<std::io::Result<bool>>)>,
    /// When it may be asked again.
    check_after: i64,
}

/// What one look finds of a kept stop.
struct Look {
    now: i64,
    /// When the person last did something for this agent, or it began to wait for them, and
    /// whether the person has been away long enough.
    person: i64,
    quiet: bool,
    unsent: bool,
    /// The end of the turn after which the agent stands.
    over: Option<i64>,
    /// How long an agent may run on after its hand-in before whoever gave the task out hears it.
    bound: i64,
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Waits,
    Tells,
    GivesUp,
    Stops,
}

/// `at`: when the hand-in was accepted. The hand-in is a command of its turn, so an end from
/// before it is another turn's.
fn next(at: i64, look: &Look) -> Next {
    if look.person > at || look.unsent {
        Next::GivesUp
    } else if look.over.is_some_and(|over| over >= at) {
        if look.quiet { Next::Stops } else { Next::Waits }
    } else if look.now.saturating_sub(at) >= look.bound {
        Next::Tells
    } else {
        Next::Waits
    }
}

impl Running {
    fn stop_evidence(&self) -> MutexGuard<'_, Evidence> {
        self.return_stop.lock().expect("PTY return stop poisoned")
    }

    pub(super) fn codex_mail_input(
        &self,
        adapter: &crate::claude::Generation,
    ) -> Option<WakeInput> {
        let evidence = self.stop_evidence();
        let (_, wake) = self.writer.mail_input();
        if wake.person == 0 {
            return Some(wake);
        }
        (!evidence.codex_mail_closed
            && !wake.possible_recall
            && wake
                .submitted
                .is_some_and(|sent| sent.person == wake.person)
            && evidence.codex_mail_settled == evidence.complete
            && evidence.codex_mail_settled.is_some()
            && evidence.codex_binding_current(&adapter.binding.session)
            && evidence.codex_mail_submissions == wake.submissions
            && evidence.codex_end.as_deref().is_some_and(|turn| {
                crate::agents::codex_binding::completed_turn_started(adapter, turn).is_some()
            }))
        .then_some(wake)
    }

    pub(super) fn codex_wake_context(&self, adapter: &crate::claude::Generation) -> WakeContext {
        if adapter.binding.session.verification != AdapterVerification::Verified
            || !adapter.profile.current()
        {
            return WakeContext::Uncertain;
        }
        match adapter.binding.state {
            AdapterState::WaitingApproval => {
                crate::wire::accounts::parse_limit_timestamp(&adapter.binding.state_since)
                    .map_or(WakeContext::Uncertain, |since| WakeContext::Question {
                        since,
                    })
            }
            AdapterState::WaitingInput if codex_between_turns(adapter) => WakeContext::Rest {
                settled: self.stop_evidence().codex_mail_submissions,
            },
            _ => WakeContext::Uncertain,
        }
    }

    /// Only a later strictly settled submission can account for a paste inside the client.
    pub(super) fn unresolved_paste_press(&self, adapter: &crate::claude::Generation) -> bool {
        let evidence = self.stop_evidence();
        self.writer.last_paste_press().is_some_and(|press| {
            press >= evidence.settled_input
                || (adapter.binding.client == AccountClient::Codex
                    && !evidence.codex_binding_current(&adapter.binding.session))
        })
    }

    /// Whether the core keeps a stop of this generation that it still means to carry out.
    pub(super) fn keeps_stop(&self) -> bool {
        let evidence = self.stop_evidence();
        evidence.armed && evidence.kept.as_ref().is_some_and(|kept| !kept.given_up)
    }

    /// Whether the agent has handed in and the core, keeping its stop, has not stopped it.
    pub(super) fn runs_after_hand_in(&self) -> bool {
        let evidence = self.stop_evidence();
        evidence.armed && evidence.kept.is_some()
    }

    pub(super) fn return_stop_report(
        &self,
        report: &ReportArgs,
        adapter: &crate::claude::Generation,
    ) {
        let mut evidence = self.return_stop.lock().expect("PTY return stop poisoned");
        let (input, wake) = self.writer.mail_input();
        // Keep even an unconfirmed idle report for the queued warning. The stop itself
        // still needs confirmed_idle against the latest write.
        evidence.observe(
            report,
            input,
            wake,
            self.writer.resting_since(self.writer.last_write()),
            adapter.binding.state,
            |turn| crate::agents::codex_binding::completed_turn_started(adapter, turn),
        );
        if report.source == AdapterReportSource::ClaudeHook
            && report.event.as_deref() == Some("Interrupt")
            && adapter
                .turn
                .end
                .as_ref()
                .is_some_and(|end| end.outcome == TurnOutcome::Interrupted)
        {
            evidence.interrupted = Some(evidence.observation);
            evidence.complete = None;
            evidence.idle = None;
        }
        if report.source == AdapterReportSource::CodexNotify
            && evidence.complete == Some(evidence.observation)
        {
            evidence.codex_session = Some(adapter.binding.session.clone());
        }
    }

    pub(super) fn invalidate_codex_return_stop(&self) {
        self.return_stop
            .lock()
            .expect("PTY return stop poisoned")
            .invalidate_codex();
    }
}

pub(super) fn codex_between_turns(adapter: &crate::claude::Generation) -> bool {
    use crate::agents::codex_binding;
    match &adapter.turn.end {
        Some(end) => {
            end.outcome == TurnOutcome::Done && codex_binding::last_turn_done(adapter) == Some(true)
        }
        None => {
            !adapter.prompt_passed()
                && adapter.ended_well_at().is_none()
                && !codex_binding::running_now(adapter)
        }
    }
}

impl Evidence {
    fn invalidate_codex(&mut self) {
        *self = Self {
            armed: self.armed,
            observation: self.observation,
            codex_mail_closed: self.codex_mail_closed,
            warned: std::mem::take(&mut self.warned),
            ..Self::default()
        };
    }

    fn codex_binding_current(&self, session: &AdapterSession) -> bool {
        session.verification == AdapterVerification::Verified
            && self
                .codex_session
                .as_ref()
                .is_some_and(|bound| same_codex_binding(bound, session))
    }

    fn observe(
        &mut self,
        report: &ReportArgs,
        input: OwnerInput,
        wake: WakeInput,
        writer_idle: bool,
        state: AdapterState,
        completed_turn_started: impl FnOnce(&str) -> Option<i64>,
    ) {
        let matches_prompt = |text: &str| {
            input
                .submitted
                .is_some_and(|(digest, _)| <[u8; 32]>::from(Sha256::digest(text)) == digest)
        };
        let prompt_id = report
            .payload
            .get("prompt_id")
            .and_then(serde_json::Value::as_str);
        self.observation += 1;
        match (report.source, report.event.as_deref()) {
            (
                AdapterReportSource::ClaudeHook
                | AdapterReportSource::QwenHook
                | AdapterReportSource::AntigravityHook,
                Some("UserPromptSubmit" | "PreInvocation"),
            ) => {
                self.complete = None;
                self.idle = None;
                self.interrupted = None;
                let text = crate::agents::prompt_text(report);
                self.prompt = (!self.active
                    && text.is_some_and(matches_prompt)
                    && input.submissions == self.submissions + 1)
                    .then(|| (input.person_position, prompt_id.map(str::to_owned)));
                self.active = true;
            }
            (
                AdapterReportSource::ClaudeHook
                | AdapterReportSource::QwenHook
                | AdapterReportSource::AntigravityHook,
                Some("Stop"),
            ) if state == AdapterState::WaitingInput => {
                self.active = false;
                if let Some((position, start_id)) = self.prompt.take()
                    && start_id.as_deref() == prompt_id
                    && input.person_position == position
                    && writer_idle
                {
                    self.settled_input = position;
                    self.submissions = input.submissions;
                }
                self.complete = Some(self.observation);
                self.idle = None;
                self.interrupted = None;
            }
            (AdapterReportSource::ClaudeHook, Some("Notification"))
                if report
                    .payload
                    .get("notification_type")
                    .and_then(serde_json::Value::as_str)
                    == Some("idle_prompt") =>
            {
                self.idle = Some(self.observation);
            }
            (AdapterReportSource::CodexNotify, _) => {
                let Some(turn) = report
                    .payload
                    .get("turn-id")
                    .and_then(serde_json::Value::as_str)
                else {
                    return;
                };
                if self.codex_end.as_deref() == Some(turn) {
                    return;
                }
                self.codex_end = Some(turn.to_owned());
                self.complete = Some(self.observation);
                let messages = report
                    .payload
                    .get("input-messages")
                    .and_then(serde_json::Value::as_array);
                let matches = |digest| {
                    messages.is_some_and(|messages| {
                        messages
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .any(|text| <[u8; 32]>::from(Sha256::digest(text)) == digest)
                    })
                };
                let strict_submission = input.submitted.filter(|(digest, _)| {
                    input.submissions == self.submissions + 1 && matches(*digest)
                });
                let mail_submission = wake.submitted.filter(|sent| {
                    !self.codex_mail_closed
                        && !wake.possible_recall
                        && wake.submissions == self.codex_mail_submissions + 1
                        && matches(sent.digest)
                });
                let started = (writer_idle
                    && (strict_submission.is_some() || mail_submission.is_some()))
                .then(|| completed_turn_started(turn))
                .flatten();
                if strict_submission.is_some_and(|(_, sent)| started.is_some_and(|at| at > sent)) {
                    self.submissions = input.submissions;
                    self.settled_input = input.person_position;
                }
                if mail_submission.is_some_and(|sent| started.is_some_and(|at| at > sent.at)) {
                    self.codex_mail_submissions = wake.submissions;
                    self.codex_mail_settled = self.complete;
                } else if wake.unmatched_turn_can_close {
                    // The unmatched turn can come from an Enter excluded from the count.
                    self.codex_mail_closed = true;
                }
            }
            (
                _,
                Some("PermissionRequest" | "PostToolUse" | "PostToolUseFailure" | "StopFailure"),
            ) => {
                self.complete = None;
                self.idle = None;
                self.active = report.event.as_deref() != Some("StopFailure");
            }
            _ => {}
        }
    }

    fn clear_input(&self, input: OwnerInput, at_return: u64, observation: u64) -> Option<u64> {
        self.complete.filter(|ended| *ended > observation)?;
        (input.person_position >= at_return && input.person_position == self.settled_input)
            .then_some(input.position)
    }
}

impl Manager {
    /// Tells the dispatcher and the owner when an admitted writer action holds a returned worker.
    /// The dispatch remains queued and the regular idle check can still stop the worker later.
    pub(super) fn warn_return_stop(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
    ) -> Result<()> {
        self.warn_return_stop_with(service, shared, entry, |session| {
            session.lifecycle.try_lock().ok()
        })
    }

    fn warn_return_stop_with(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
        take_lifecycle: impl for<'a> FnOnce(&'a Session) -> Option<MutexGuard<'a, ()>>,
    ) -> Result<()> {
        let at = now();
        if entry.idle_input.is_some()
            || entry.view.reason != Some(TaskDispatchQueueReason::AuthorRunning)
            || !millis(&entry.view.created_at)
                .is_ok_and(|created| at.saturating_sub(created) > RETURN_STOP_NOTICE_MS)
        {
            return Ok(());
        }
        let role = shared
            .lock()
            .expect("store poisoned")
            .role(&entry.view.target_role_id)
            .map_err(store_failure)?;
        let Some(role) = role else { return Ok(()) };
        let Some(session) = role.terminal_id.as_deref().and_then(|id| self.get(id)) else {
            return Ok(());
        };
        let Some(_fence) = take_lifecycle(&session) else {
            return Ok(());
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == entry.target_generation)
        else {
            return Ok(());
        };
        let mut store = shared.lock().expect("store poisoned");
        let Some((at_return, observation)) = store
            .return_stop(&session.id, process.generation)
            .map_err(store_failure)?
        else {
            return Ok(());
        };
        let Some(adapter) = store
            .claude_generation(&session.id, process.generation)
            .map_err(store_failure)?
        else {
            return Ok(());
        };
        let mut evidence = process.stop_evidence();
        let id = &entry.view.op_id;
        if !evidence.armed
            || evidence.warned.contains(id)
            || adapter.binding.state != AdapterState::WaitingInput
        {
            return Ok(());
        }
        let input = process.writer.owner_input();
        let ended = evidence.complete.filter(|ended| *ended > observation);
        let draft = ended.is_some()
            && evidence
                .clear_input(input, at_return, observation)
                .is_none();
        let stale_idle = adapter.binding.client == AccountClient::ClaudeCode
            && ended.is_some_and(|ended| evidence.idle.is_some_and(|idle| idle > ended))
            && !adapter.confirmed_idle(process.writer.last_write());
        let interrupted = evidence
            .interrupted
            .is_some_and(|interrupted| interrupted > observation);
        if !(draft || stale_idle || interrupted) {
            return Ok(());
        }
        // A person stop can hold this dispatch while it is still queued.
        let Some(entry) = store
            .queued_dispatch(id)
            .map_err(store_failure)?
            .filter(|current| {
                current.target_generation == process.generation
                    && current.idle_input.is_none()
                    && current.view.reason == Some(TaskDispatchQueueReason::AuthorRunning)
            })
        else {
            return Ok(());
        };
        let Some(task) = store
            .task(&TaskRef::Id {
                task_id: entry.view.task_id.clone(),
            })
            .map_err(store_failure)?
        else {
            return Ok(());
        };
        let notice = PlainNotice {
            project_id: role.project_id.clone(),
            task_id: Some(task.summary.id),
            at,
            notice: Notice {
                to: crate::tasks::dispatch_queue::dispatcher_holder(&entry.view.dispatcher),
                text: crate::notifications::stopped::return_stop_words(
                    &task.summary.key,
                    &role.key,
                    crate::notifications::Language::English,
                ),
                data: TaskNotice {
                    queued_dispatch_id: Some(id.clone()),
                    error: None,
                    subject: None,
                    message_id: None,
                    event: TaskNoticeEvent::WorkerWarning,
                    n: None,
                    assignment_id: None,
                    receipt_id: None,
                    result: Some("return_stop_wait".into()),
                    run: None,
                },
                event_index: 0,
            },
        };
        store
            .apply(&[Change::PutPlainNotice(&notice)])
            .map_err(store_failure)?;
        evidence.warned.insert(id.clone());
        drop(evidence);
        crate::tasks::mail::flush(service, &store);
        drop(store);
        service.notifications.return_stop_wait(
            service,
            &task.summary.key,
            &role.key,
            (&session.id, &role.project_id),
        );
        Ok(())
    }

    /// Checks a captured queue entry without letting a busy lifecycle lock skip the warning check.
    #[cfg(test)]
    pub(crate) fn test_warn_return_stop(&self, service: &Arc<Service>, entry: &QueuedDispatch) {
        let shared = service.store_handle().unwrap();
        self.warn_return_stop_with(service, &shared, entry, |session| {
            Some(session.lifecycle.lock().unwrap())
        })
        .unwrap();
    }

    #[cfg(test)]
    pub(crate) fn test_repeat_return_stop_warning(&self, service: &Arc<Service>, id: &str) {
        let shared = service.store_handle().unwrap();
        let entry = shared.lock().unwrap().queued_dispatch(id).unwrap().unwrap();
        self.warn_return_stop(service, &shared, &entry).unwrap();
    }

    #[cfg(test)]
    pub(crate) fn test_type(&self, terminal: &str, data: &[u8]) {
        let process = self.get(terminal).unwrap().running().unwrap();
        let input = process.writer.reserve_input(data.len()).unwrap();
        drop(input.submit(data.to_vec()).unwrap());
        process.agent.as_ref().unwrap().input();
    }

    /// As if this much more time had passed since the hand-in.
    #[cfg(test)]
    pub(crate) fn test_hand_in_later(&self, terminal: &str, by: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.stop_evidence().kept.as_mut().unwrap().at -= by;
    }

    /// Runs `held` once the core has judged that the kept stop is due, before it fences the
    /// terminal.
    #[cfg(test)]
    pub(crate) fn test_hold_kept_stop(&self, terminal: &str, held: impl FnOnce() + Send + 'static) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.return_stop.lock().unwrap().before_fence = Some(Box::new(held));
    }

    #[cfg(test)]
    pub(crate) fn test_retry_return_stop(&self, service: &Service, id: &str) -> bool {
        let session = self.get(id).unwrap();
        let _fence = session.lifecycle.lock().unwrap();
        let process = session.running().unwrap();
        self.try_return_stop(
            service,
            &service.store_handle().unwrap(),
            &session,
            &process,
        )
    }

    /// Holds the real writer fence while the fixture places an input after a confirmed idle.
    #[cfg(test)]
    pub(crate) async fn test_hold_return_input(
        &self,
        id: &str,
        held: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    ) {
        let process = self.get(id).unwrap().running().unwrap();
        let _input = process.writer.reserve_input(1).unwrap();
        held.send(()).unwrap();
        release.await.unwrap();
    }

    /// What the person has typed or sent to this generation, to tell who started a turn. ADE
    /// writes no message into a terminal, so what comes from there is theirs.
    pub(crate) fn typed(&self, terminal: &str, generation: u64) -> Option<Typed> {
        let process = self
            .get(terminal)?
            .running()
            .filter(|process| process.generation == generation)?;
        let dialogue = process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
            .map(crate::agents::managed::Runtime::person_started);
        Some(Typed {
            submitted: process.writer.owner_input().submitted.map(|(text, _)| text),
            entered: process.writer.entered(),
            dialogue,
        })
    }

    pub(crate) fn record_return_stop(
        &self,
        store: &Store,
        caller: &Caller,
        task: &TaskRecord,
        mutation: &mut TaskMutation,
    ) -> Result<bool> {
        let Caller::Role {
            role_id,
            terminal_id,
            generation,
            seat: ControlSet::Worker | ControlSet::Reviewer,
        } = caller
        else {
            return Ok(false);
        };
        let Some(role) = store.role(role_id).map_err(store_failure)? else {
            return Ok(false);
        };
        if role.standing.is_some()
            || store
                .return_stop(terminal_id, *generation)
                .map_err(store_failure)?
                .is_some()
        {
            return Ok(false);
        }
        let Some(process) = self
            .get(terminal_id)
            .and_then(|session| session.running())
            .filter(|process| process.generation == *generation)
        else {
            return Ok(false);
        };
        if !role.client.reports_turn_end() {
            let untold = mutation
                .notices
                .iter()
                .find(|notice| {
                    matches!(
                        notice.data.event,
                        TaskNoticeEvent::HandIn | TaskNoticeEvent::Verdict
                    )
                })
                .map(|notice| PlainNotice {
                    project_id: task.summary.project_id.clone(),
                    task_id: Some(task.summary.id.clone()),
                    at: 0,
                    notice: Notice {
                        to: notice.to.clone(),
                        text: still_runs(&role.key),
                        data: notice.data.clone(),
                        event_index: 0,
                    },
                });
            let mut evidence = process
                .return_stop
                .lock()
                .expect("PTY return stop poisoned");
            // Armed once the hand-in is committed and answered.
            evidence.armed = false;
            evidence.kept = Some(Kept {
                at: now(),
                untold,
                given_up: false,
                check: None,
                check_after: 0,
            });
            return Ok(true);
        }
        let observation = process
            .return_stop
            .lock()
            .expect("PTY return stop poisoned")
            .observation;
        mutation.writes.push(TaskWrite::ReturnStop(
            terminal_id.clone(),
            *generation,
            process.writer.owner_input().person_position,
            observation,
        ));
        Ok(true)
    }

    pub(crate) fn arm_return_stop(&self, service: &Service, caller: &Caller) {
        let Caller::Role {
            terminal_id,
            generation,
            ..
        } = caller
        else {
            return;
        };
        let Some(store) = service.store_handle() else {
            return;
        };
        let store = store.lock().expect("store poisoned");
        let Some(process) = self
            .get(terminal_id)
            .and_then(|session| session.running())
            .filter(|process| process.generation == *generation)
        else {
            return;
        };
        if let Ok(Some(row)) = store.terminal(terminal_id) {
            process
                .return_stop
                .lock()
                .expect("PTY return stop poisoned")
                .armed = true;
            let _ = self.publish_updated(service, &store, row);
        }
    }

    /// The caller holds the generation lifecycle lock. Reports take that lock too.
    pub(super) fn try_return_stop(
        &self,
        service: &Service,
        shared: &SharedStore,
        session: &Session,
        process: &std::sync::Arc<Running>,
    ) -> bool {
        if process.managed_busy() || session.moving().is_some() {
            return false;
        }
        let clear = (|| {
            let mut store = shared.lock().expect("store poisoned");
            if process.runs_after_hand_in() {
                return self.clear_kept(service, &mut store, session, process);
            }
            let evidence = process
                .return_stop
                .lock()
                .expect("PTY return stop poisoned");
            if !evidence.armed {
                return None;
            }
            let (at_return, observation) =
                store.return_stop(&session.id, process.generation).ok()??;
            let ended = evidence.complete.filter(|ended| *ended > observation)?;
            let position =
                evidence.clear_input(process.writer.owner_input(), at_return, observation)?;
            let adapter = store
                .claude_generation(&session.id, process.generation)
                .ok()??;
            if matches!(
                adapter.binding.state,
                AdapterState::WaitingApproval | AdapterState::AtLimit | AdapterState::Running
            ) {
                return None;
            }
            if adapter.binding.client == AccountClient::ClaudeCode
                && (!evidence.idle.is_some_and(|idle| idle > ended)
                    || !adapter.confirmed_idle(process.writer.last_write()))
            {
                return None;
            }
            if adapter.binding.client == AccountClient::Codex
                && (!evidence.codex_binding_current(&adapter.binding.session)
                    || crate::agents::codex_binding::running_now(&adapter))
            {
                return None;
            }
            Some(process.writer.stop_after_return(position))
        })();
        if clear != Some(true) {
            return false;
        }
        if self
            .finalize(
                service,
                shared,
                session,
                process.clone(),
                (EndReason::Closed, None, self.grace),
                None,
            )
            .is_err()
        {
            service.trace("return_stop.finalize_failed");
            return false;
        }
        true
    }

    /// The stop that the core keeps. It is judged and fenced under the store, which a dispatch
    /// holds from its look at the role to its write, so a dispatch comes whole before it or finds
    /// a stored stop. The writer's fence does the same for a key.
    fn clear_kept(
        &self,
        service: &Service,
        store: &mut Store,
        session: &Session,
        process: &Running,
    ) -> Option<bool> {
        // Read before the person is judged, so that the fence refuses whatever came since.
        let position = process.writer.owner_input().position;
        let (at, given_up) = process
            .stop_evidence()
            .kept
            .as_ref()
            .map(|kept| (kept.at, kept.given_up))?;
        let adapter = store
            .claude_generation(&session.id, process.generation)
            .ok()??;
        let role = &adapter.binding.role_id;
        // It has its next task, so nothing is left of this one.
        if store.task_busy_role(role).ok()?.is_some() {
            process.stop_evidence().kept = None;
            return None;
        }
        if given_up || store.unfinished_handover(role).ok()?.is_some() {
            return None;
        }
        let time = now();
        // A request or question that arose after the hand-in is the person's to answer. One from
        // before it let the hand-in's command run, or stands beside it: its answer is no news, and
        // the state still shows it for a moment after that answer.
        let asked = (adapter.binding.state == AdapterState::WaitingApproval)
            .then(|| millis(&adapter.binding.state_since).ok())
            .flatten()
            .unwrap_or_default();
        // Uncertain means the agent stays.
        let over = super::mail_wake::stood_since(process, &adapter)
            .filter(|_| !super::mail_wake::answer_lost(process, at));
        let bound = service.worker_ended_quiet_ms;
        let found = next(
            at,
            &Look {
                now: time,
                person: super::mail_wake::person_did(process).max(asked),
                quiet: super::mail_wake::person_is_quiet(process, time),
                unsent: process.writer.line_begun() || process.unresolved_paste_press(&adapter),
                over,
                bound,
            },
        );
        match found {
            Next::Waits => return None,
            Next::GivesUp => {
                process.stop_evidence().kept.as_mut()?.given_up = true;
                return None;
            }
            Next::Tells => {
                tell_still_runs(service, store, process, time);
                return None;
            }
            Next::Stops => {}
        }
        // The server says it too, asked right before, as the wake asks it: a turn can have begun
        // that the monitor has not heard of yet.
        if !server_agrees(process, &adapter, over, time) {
            if time.saturating_sub(at) >= bound {
                tell_still_runs(service, store, process, time);
            }
            return None;
        }
        #[cfg(test)]
        {
            let held = process.stop_evidence().before_fence.take();
            if let Some(held) = held {
                held();
            }
        }
        if !process.writer.stop_after_return(position) {
            return Some(false);
        }
        // From here on it is a pending stop like any other: a dispatch queues for the end of the
        // generation, and a resume follows.
        if store
            .put_return_stop(&session.id, process.generation, position)
            .is_err()
        {
            service.trace("return_stop.write_failed");
        }
        Some(true)
    }
}

/// Tells whoever gave the task out, once, that the agent runs on.
fn tell_still_runs(service: &Service, store: &mut Store, process: &Running, at: i64) {
    let untold = process
        .stop_evidence()
        .kept
        .as_mut()
        .and_then(|kept| kept.untold.take());
    let Some(mut notice) = untold else {
        return;
    };
    notice.at = at;
    if store.apply(&[Change::PutPlainNotice(&notice)]).is_err() {
        service.trace("return_stop.notice_failed");
    }
    crate::tasks::mail::flush(service, store);
}

/// Whether the server, asked about the end at `over`, says that the agent only waits. It is asked
/// in the background and a later look takes its answer.
fn server_agrees(
    process: &Running,
    adapter: &crate::claude::Generation,
    over: Option<i64>,
    at: i64,
) -> bool {
    let mut evidence = process.stop_evidence();
    let Some(kept) = evidence.kept.as_mut() else {
        return false;
    };
    match kept.check.take() {
        Some((end, answer)) => match answer.try_recv() {
            Ok(Ok(true)) if Some(end) == over => return true,
            Err(mpsc::TryRecvError::Empty) => kept.check = Some((end, answer)),
            _ => kept.check_after = at.saturating_add(super::mail_wake::LOOK_AGAIN_MS),
        },
        None if at >= kept.check_after => {
            kept.check = over.zip(super::mail_wake::ask_stands(process, adapter));
        }
        None => {}
    }
    false
}

#[cfg(test)]
pub(super) fn test_codex_clear_input(input: OwnerInput, message: &str) -> Option<u64> {
    let mut evidence = Evidence::default();
    let (_, submitted) = input
        .submitted
        .expect("a separate Enter recorded the typed line");
    tests::observe(
        &mut evidence,
        AdapterReportSource::CodexNotify,
        "agent-turn-complete",
        serde_json::json!({"turn-id":"after-press","input-messages":[message]}),
        input,
        Some(submitted + 1),
    );
    evidence.clear_input(input, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    pub(super) fn observe(
        evidence: &mut Evidence,
        source: AdapterReportSource,
        event: &str,
        payload: Value,
        input: OwnerInput,
        turn_started: Option<i64>,
    ) {
        let report = ReportArgs {
            terminal_id: uuid::Uuid::now_v7().to_string(),
            generation: 1,
            source,
            event: Some(event.into()),
            payload: crate::ipc::object(payload),
            truncated: false,
            payload_bytes: 0,
            host: None,
        };
        evidence.observe(
            &report,
            input,
            WakeInput::default(),
            true,
            AdapterState::WaitingInput,
            |_| turn_started,
        );
    }

    #[test]
    fn prompt_hooks_keep_a_queued_prompt_and_a_newer_draft() {
        for (source, prompt_event) in [
            (AdapterReportSource::ClaudeHook, "UserPromptSubmit"),
            (AdapterReportSource::QwenHook, "UserPromptSubmit"),
            (AdapterReportSource::AntigravityHook, "PreInvocation"),
        ] {
            let mut evidence = Evidence::default();
            let before = OwnerInput::default();
            let queued = OwnerInput {
                position: 1,
                person_position: 1,
                submissions: 1,
                submitted: Some((Sha256::digest(b"follow up").into(), 2)),
            };
            let draft = OwnerInput {
                position: 2,
                person_position: 2,
                submitted: None,
                ..queued
            };
            observe(
                &mut evidence,
                source,
                prompt_event,
                json!({"prompt": "original"}),
                before,
                None,
            );
            let returned_at = evidence.observation;
            observe(&mut evidence, source, "Stop", json!({}), queued, None);
            assert_eq!(evidence.clear_input(queued, 0, returned_at), None);
            observe(
                &mut evidence,
                source,
                prompt_event,
                json!({"prompt": "follow up", "prompt_id": "second"}),
                queued,
                None,
            );
            observe(
                &mut evidence,
                source,
                "Stop",
                json!({"prompt_id": "second"}),
                queued,
                None,
            );
            assert_eq!(evidence.clear_input(queued, 0, returned_at), Some(1));
            assert_eq!(evidence.clear_input(draft, 0, returned_at), None);
            if source == AdapterReportSource::ClaudeHook {
                assert_eq!(evidence.idle, None);
                observe(
                    &mut evidence,
                    source,
                    "Notification",
                    json!({"notification_type": "idle_prompt"}),
                    draft,
                    None,
                );
                assert!(evidence.idle > evidence.complete);
                assert_eq!(evidence.clear_input(draft, 0, returned_at), None);
            }
        }
    }

    /// The property that `record_return_stop` asks says what `observe` can hear.
    #[test]
    fn a_report_completes_a_turn_of_exactly_the_clients_that_report_its_end() {
        for client in AccountClient::REGISTERED {
            let completes = client.definition().report_sources.iter().any(|source| {
                ["Stop", "agent-turn-complete"].iter().any(|event| {
                    let mut evidence = Evidence::default();
                    observe(
                        &mut evidence,
                        *source,
                        event,
                        json!({"turn-id": "one"}),
                        OwnerInput::default(),
                        None,
                    );
                    evidence.complete.is_some()
                })
            });
            assert_eq!(completes, client.reports_turn_end(), "{client:?}");
        }
    }

    /// tasks.md 2.2, the stop that the core keeps: the hand-in was accepted at 10, and whoever
    /// gave the task out hears of an agent that runs on 100 later.
    #[test]
    fn a_kept_stop_waits_for_the_end_of_the_turn_that_handed_in() {
        let look = |now, person, over| Look {
            now,
            person,
            quiet: true,
            unsent: false,
            over,
            bound: 100,
        };
        assert_eq!(next(10, &look(20, 0, None)), Next::Waits);
        // The end of an older turn, or an end whose time cannot be.
        assert_eq!(next(10, &look(20, 0, Some(9))), Next::Waits);
        assert_eq!(next(10, &look(20, 0, Some(10))), Next::Stops);
        let busy = Look {
            quiet: false,
            ..look(20, 0, Some(12))
        };
        assert_eq!(next(10, &busy), Next::Waits);
        assert_eq!(next(10, &look(20, 11, Some(12))), Next::GivesUp);
        let draft = Look {
            unsent: true,
            ..look(20, 0, Some(12))
        };
        assert_eq!(next(10, &draft), Next::GivesUp);
        assert_eq!(next(10, &look(109, 0, None)), Next::Waits);
        assert_eq!(next(10, &look(110, 0, None)), Next::Tells);
        assert_eq!(next(10, &look(110, 0, Some(9))), Next::Tells);
    }

    #[test]
    fn codex_requires_the_matching_submitted_turn_and_keeps_a_newer_draft() {
        let mut evidence = Evidence::default();
        let queued = OwnerInput {
            position: 1,
            person_position: 1,
            submissions: 1,
            submitted: Some((Sha256::digest(b"repeated text").into(), 2)),
        };
        let draft = OwnerInput {
            position: 2,
            person_position: 2,
            submitted: None,
            ..queued
        };
        let source = AdapterReportSource::CodexNotify;
        observe(
            &mut evidence,
            source,
            "agent-turn-complete",
            json!({"turn-id":"first","input-messages":["repeated text"]}),
            queued,
            Some(1),
        );
        assert_eq!(evidence.clear_input(queued, 0, 0), None);
        observe(
            &mut evidence,
            source,
            "agent-turn-complete",
            json!({"turn-id":"second","input-messages":["repeated text"]}),
            queued,
            Some(3),
        );
        assert_eq!(evidence.clear_input(queued, 0, 0), Some(1));
        assert_eq!(evidence.clear_input(draft, 0, 0), None);
    }
}
