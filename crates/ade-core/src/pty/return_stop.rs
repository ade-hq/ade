//! Return stops use generation-scoped turn evidence and the PTY writer fence.
use super::{
    Manager, Result, Running, Session, input::OwnerInput, lifecycle::SharedStore,
    same_codex_binding, store_failure,
};
use crate::{
    clients::keeps_running,
    ipc::Caller,
    notifications::Typed,
    store::{
        EndReason, Store,
        tasks::{TaskMutation, TaskWrite},
    },
    supervisor::Service,
    wire::{
        accounts::AccountClient,
        agents::{
            AdapterReportSource, AdapterSession, AdapterState, AdapterVerification, ReportArgs,
        },
        control::ControlSet,
        tasks::TaskNoticeEvent,
    },
};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct Evidence {
    armed: bool,
    observation: u64,
    complete: Option<u64>,
    idle: Option<u64>,
    settled_input: u64,
    submissions: u64,
    prompt: Option<(u64, Option<String>)>,
    active: bool,
    codex_end: Option<String>,
    codex_session: Option<AdapterSession>,
}

impl Running {
    pub(super) fn return_stop_report(
        &self,
        report: &ReportArgs,
        adapter: &crate::claude::Generation,
    ) {
        let mut evidence = self.return_stop.lock().expect("PTY return stop poisoned");
        let input = self.writer.owner_input();
        evidence.observe(
            report,
            input,
            self.writer.resting_since(self.writer.last_write()),
            adapter.binding.state,
            |turn| crate::agents::codex_binding::completed_turn_started(adapter, turn),
        );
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

impl Evidence {
    fn invalidate_codex(&mut self) {
        *self = Self {
            armed: self.armed,
            observation: self.observation,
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
        writer_idle: bool,
        state: AdapterState,
        completed_turn_started: impl FnOnce(&str) -> Option<i64>,
    ) {
        if !report.source.client().reports_turn_end() {
            return;
        }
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
                let text = crate::agents::prompt_text(report);
                self.prompt = (!self.active
                    && text.is_some_and(matches_prompt)
                    && input.submissions == self.submissions + 1)
                    .then(|| (input.position, prompt_id.map(str::to_owned)));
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
                    && input.position == position
                    && writer_idle
                {
                    self.settled_input = position;
                    self.submissions = input.submissions;
                }
                self.complete = Some(self.observation);
                self.idle = None;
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
                if input.submissions == self.submissions + 1
                    && report
                        .payload
                        .get("input-messages")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|messages| {
                            messages
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .any(matches_prompt)
                        })
                    && input.submitted.is_some_and(|(_, submitted)| {
                        completed_turn_started(turn).is_some_and(|started| started > submitted)
                    })
                    && writer_idle
                {
                    self.submissions = input.submissions;
                    self.settled_input = input.position;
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
        (input.position >= at_return && input.position == self.settled_input)
            .then_some(input.position)
    }
}

impl Manager {
    #[cfg(test)]
    pub(crate) fn test_type(&self, terminal: &str, data: &[u8]) {
        let process = self.get(terminal).unwrap().running().unwrap();
        let input = process.writer.reserve_input(data.len()).unwrap();
        drop(input.submit(data.to_vec()).unwrap());
        process.agent.as_ref().unwrap().input();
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
        // Nothing would carry the stop out, and `agent.stop` would answer `pending` for ever. The
        // agent stays, and whoever gave it the task is told.
        if !role.client.reports_turn_end() {
            for notice in &mut mutation.notices {
                if matches!(
                    notice.data.event,
                    TaskNoticeEvent::HandIn | TaskNoticeEvent::Verdict
                ) {
                    notice.text.push('\n');
                    notice.text.push_str(&keeps_running(&role.key, role.client));
                }
            }
            return Ok(false);
        }
        let Some(process) = self
            .get(terminal_id)
            .and_then(|session| session.running())
            .filter(|process| process.generation == *generation)
        else {
            return Ok(false);
        };
        let observation = process
            .return_stop
            .lock()
            .expect("PTY return stop poisoned")
            .observation;
        mutation.writes.push(TaskWrite::ReturnStop(
            terminal_id.clone(),
            *generation,
            process.writer.owner_input().position,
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
            let store = shared.lock().expect("store poisoned");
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn observe(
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
        evidence.observe(&report, input, true, AdapterState::WaitingInput, |_| {
            turn_started
        });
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
                submissions: 1,
                submitted: Some((Sha256::digest(b"follow up").into(), 2)),
            };
            let draft = OwnerInput {
                position: 2,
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

    #[test]
    fn codex_requires_the_matching_submitted_turn_and_keeps_a_newer_draft() {
        let mut evidence = Evidence::default();
        let queued = OwnerInput {
            position: 1,
            submissions: 1,
            submitted: Some((Sha256::digest(b"repeated text").into(), 2)),
        };
        let draft = OwnerInput {
            position: 2,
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
