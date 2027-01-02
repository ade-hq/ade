//! Launch evidence for one process generation.

use std::time::{Duration, Instant};

use crate::{
    store::{GenerationRecord, Store, StoreError},
    supervisor::timestamp,
    wire::{
        agents::{AccountClient, AdapterReportSource, ReportArgs},
        control::{ControlLaunch, ControlLaunchReason, ControlLaunchState},
    },
};

const REPORT_BOUND: Duration = Duration::from_secs(30);

pub(super) struct Launch {
    view: ControlLaunch,
    deadline: Option<Instant>,
    spawned_at: i64,
    // This is separate from the launch display, which can also use account usage.
    dispatch_pending: bool,
}

impl Launch {
    pub(super) fn new(
        generation: u64,
        client: AccountClient,
        has_prompt: bool,
        at: i64,
        clock: Instant,
    ) -> Self {
        let no_source = has_prompt && client == AccountClient::Codex;
        Self {
            view: ControlLaunch {
                generation,
                state: if no_source {
                    ControlLaunchState::Unverified
                } else {
                    ControlLaunchState::Spawned
                },
                reason: no_source.then_some(ControlLaunchReason::NoSource),
                evidence: None,
                spawned_at: timestamp(at),
                at: timestamp(at),
            },
            deadline: (has_prompt && !no_source).then_some(clock + REPORT_BOUND),
            spawned_at: at,
            dispatch_pending: false,
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn view(&self, clock: Instant) -> ControlLaunch {
        let mut view = self.view.clone();
        if self.deadline.is_some_and(|deadline| clock >= deadline) {
            view.state = ControlLaunchState::Unverified;
            view.reason = Some(ControlLaunchReason::NoReport);
            view.at = timestamp(self.spawned_at + REPORT_BOUND.as_millis() as i64);
        }
        view
    }

    pub(super) fn expire(&mut self, clock: Instant) -> bool {
        let view = self.view(clock);
        if view.state == self.view.state {
            return false;
        }
        self.view = view;
        self.deadline = None;
        true
    }

    pub(super) fn watch_dispatch(&mut self) {
        self.dispatch_pending = true;
    }

    pub(super) fn settle_dispatch(
        &mut self,
        store: &mut Store,
        terminal: &str,
        taken: bool,
        at: i64,
    ) -> Result<bool, StoreError> {
        if !self.dispatch_pending {
            return Ok(false);
        }
        let changed = store.settle_launch_notice(terminal, self.view.generation, taken, at)?;
        self.dispatch_pending = false;
        Ok(changed)
    }

    // The caller has admitted the report for the active generation and adapter session.
    pub(super) fn observe(&mut self, report: &ReportArgs, at: i64) -> bool {
        if !self.awaits(report.generation) {
            return false;
        }
        let Some(evidence) = Self::evidence(report) else {
            return false;
        };
        self.confirm(evidence, at);
        true
    }

    pub(super) fn dispatch_evidence(&self, report: &ReportArgs) -> Option<bool> {
        if !self.dispatch_pending || report.generation != self.view.generation {
            return None;
        }
        if matches!(report.event.as_deref(), Some("Interrupt" | "StopFailure"))
            || (report.source == AdapterReportSource::AntigravityHook
                && report.event.as_deref() == Some("Stop"))
            || (report.truncated && report.event.as_deref() == Some("Stop"))
        {
            return Some(false);
        }
        match Self::evidence(report)? {
            // A Codex completion can belong to a turn before this binding.
            // Only a later, verified rollout start proves this brief.
            "SessionStart" | "agent-turn-complete" => None,
            _ => Some(true),
        }
    }

    fn evidence(report: &ReportArgs) -> Option<&str> {
        if report.truncated {
            return None;
        }
        Some(match (report.source, report.event.as_deref()) {
            (
                AdapterReportSource::ClaudeHook | AdapterReportSource::QwenHook,
                Some(
                    event @ ("UserPromptSubmit" | "PermissionRequest" | "PostToolUse" | "Stop"
                    | "StopFailure"),
                ),
            ) => event,
            (
                AdapterReportSource::AntigravityHook,
                Some(event @ ("SessionStart" | "PreInvocation")),
            ) if report
                .payload
                .get("conversationId")
                .and_then(serde_json::Value::as_str)
                .zip(
                    report
                        .payload
                        .get("rootConversationId")
                        .and_then(serde_json::Value::as_str),
                )
                .is_some_and(|(conversation, root)| conversation == root) =>
            {
                event
            }
            (AdapterReportSource::CodexNotify, _)
                if report
                    .payload
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    == Some("agent-turn-complete") =>
            {
                "agent-turn-complete"
            }
            _ => return None,
        })
    }

    /// OpenCode sends no report: its server's answer that it took the first message of this
    /// launch is the evidence.
    pub(super) fn message_taken(&mut self, generation: u64, at: i64) -> bool {
        self.confirm_from(generation, "accepted", at)
    }

    pub(super) fn confirm_from(&mut self, generation: u64, evidence: &str, at: i64) -> bool {
        if !self.awaits(generation) {
            return false;
        }
        self.confirm(evidence, at);
        true
    }

    /// Whether evidence for `generation` still counts: nothing without a prompt.
    fn awaits(&self, generation: u64) -> bool {
        generation == self.view.generation
            && self.view.state != ControlLaunchState::BriefRunning
            && (self.deadline.is_some() || self.view.state != ControlLaunchState::Spawned)
    }

    fn confirm(&mut self, evidence: &str, at: i64) {
        self.view.state = ControlLaunchState::BriefRunning;
        self.view.reason = None;
        self.view.evidence = Some(evidence.into());
        self.view.at = timestamp(at);
        self.deadline = None;
    }
}

pub(super) fn exited(generation: &GenerationRecord) -> Option<ControlLaunch> {
    let at = generation.ended_at?;
    generation.process.as_ref()?;
    Some(ControlLaunch {
        generation: generation.n,
        state: ControlLaunchState::Exited,
        reason: None,
        evidence: None,
        spawned_at: timestamp(generation.started_at),
        at: timestamp(at),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const AT: i64 = 1_796_855_000_000;

    fn claude(event: &str, generation: u64) -> ReportArgs {
        let recording: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/claude/recorded.json"))
                .unwrap();
        ReportArgs {
            terminal_id: String::new(),
            generation,
            event: Some(event.into()),
            source: AdapterReportSource::ClaudeHook,
            host: None,
            payload_bytes: recording[event].to_string().len() as u64,
            payload: recording[event].as_object().unwrap().clone(),
            truncated: false,
        }
    }

    #[test]
    fn session_start_expires_at_thirty_seconds_and_prompt_recovers() {
        let start = Instant::now();
        let mut launch = Launch::new(1, AccountClient::ClaudeCode, true, AT, start);
        assert!(!launch.observe(&claude("SessionStart", 1), AT + 10));
        assert_eq!(
            launch
                .view(start + REPORT_BOUND - Duration::from_millis(1))
                .state,
            ControlLaunchState::Spawned
        );
        assert!(launch.expire(start + REPORT_BOUND));
        let view = launch.view(start + REPORT_BOUND);
        assert_eq!(view.state, ControlLaunchState::Unverified);
        assert_eq!(view.reason, Some(ControlLaunchReason::NoReport));
        assert_eq!(view.at, timestamp(AT + 30_000));
        assert!(!launch.expire(start + REPORT_BOUND));
        assert!(launch.observe(&claude("UserPromptSubmit", 1), AT + 31_000));
        let view = launch.view(start + Duration::from_secs(31));
        assert_eq!(view.state, ControlLaunchState::BriefRunning);
        assert_eq!(view.evidence.as_deref(), Some("UserPromptSubmit"));
    }

    #[test]
    fn an_answer_counts_after_the_bound_and_only_for_the_prompt_of_its_generation() {
        let clock = Instant::now();
        let mut launch = Launch::new(2, AccountClient::OpenCode2, true, AT, clock);
        assert!(!launch.message_taken(1, AT + 1));
        assert!(launch.expire(clock + REPORT_BOUND));
        assert!(launch.message_taken(2, AT + 31_000));
        let view = launch.view(clock + REPORT_BOUND * 2);
        assert_eq!(view.state, ControlLaunchState::BriefRunning);
        assert_eq!(view.reason, None);
        assert_eq!(view.evidence.as_deref(), Some("accepted"));
        assert_eq!(view.at, timestamp(AT + 31_000));
        assert!(!launch.message_taken(2, AT + 32_000));
        let mut no_prompt = Launch::new(2, AccountClient::OpenCode2, false, AT, clock);
        assert!(!no_prompt.message_taken(2, AT + 1));
        assert_eq!(
            no_prompt.view(clock + REPORT_BOUND).state,
            ControlLaunchState::Spawned
        );
    }

    #[test]
    fn generation_and_prompt_are_required() {
        let clock = Instant::now();
        let mut next = Launch::new(2, AccountClient::ClaudeCode, true, AT, clock);
        assert!(!next.observe(&claude("UserPromptSubmit", 1), AT + 1));
        assert_eq!(next.view(clock).state, ControlLaunchState::Spawned);
        let mut no_prompt = Launch::new(2, AccountClient::ClaudeCode, false, AT, clock);
        assert!(!no_prompt.observe(&claude("UserPromptSubmit", 2), AT + 1));
        assert_eq!(
            no_prompt.view(clock + REPORT_BOUND).state,
            ControlLaunchState::Spawned
        );
    }
}
