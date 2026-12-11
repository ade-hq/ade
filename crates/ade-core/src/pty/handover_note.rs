//! Evidence from the outgoing generation's hooks for one handover note.

use crate::wire::agents::{AdapterHandoverNoteReason as Reason, AdapterReportSource, ReportArgs};

pub(super) struct NoteTurn {
    session: String,
    request_marker: String,
    reply_marker: String,
    pub submitted: bool,
    candidate: Option<Candidate>,
    pub outcome: Option<Result<String, Reason>>,
}

enum Candidate {
    Text(String),
    Truncated,
}

impl NoteTurn {
    pub fn new(session: String, id: &str) -> Self {
        Self {
            session,
            request_marker: format!("[adehq handover {id}]"),
            reply_marker: format!("[adehq note {id}]"),
            submitted: false,
            candidate: None,
            outcome: None,
        }
    }

    pub fn observe(&mut self, report: &ReportArgs, confirmed_idle: bool) {
        if self.outcome.is_some() || report.source != AdapterReportSource::ClaudeHook {
            return;
        }
        let field = |key| report.payload.get(key).and_then(serde_json::Value::as_str);
        if report.truncated {
            // A truncated forwarder report has an event name and no payload.
            self.candidate = None;
            if self.submitted && report.event.as_deref() == Some("Stop") {
                self.candidate = Some(Candidate::Truncated);
            }
            return;
        }
        if field("session_id") != Some(self.session.as_str()) {
            self.candidate = None;
            return;
        }
        let event = report.event.as_deref();
        let kind = field("notification_type");
        if event == Some("PermissionRequest")
            || (event == Some("Notification")
                && matches!(kind, Some("elicitation_dialog" | "elicitation_url_dialog")))
        {
            self.outcome = Some(Err(Reason::ToolRequested));
        } else if event == Some("StopFailure") {
            self.outcome = Some(Err(Reason::Error));
        } else if !self.submitted {
            self.submitted = event == Some("UserPromptSubmit")
                && field("prompt").is_some_and(|text| text.contains(&self.request_marker));
        } else {
            let previous = self.candidate.take();
            match (event, kind) {
                (Some("Stop"), _) => {
                    self.candidate = Some(Candidate::Text(
                        field("last_assistant_message").unwrap_or_default().into(),
                    ));
                }
                (Some("Notification"), Some("idle_prompt")) if confirmed_idle => {
                    self.outcome = previous.map(|candidate| match candidate {
                        Candidate::Text(text) => self.reply(&text),
                        Candidate::Truncated => Err(Reason::TooLong),
                    });
                }
                _ => {}
            }
        }
    }

    fn reply(&self, text: &str) -> Result<String, Reason> {
        let mut lines = text.lines().skip_while(|line| line.trim().is_empty());
        if lines.next() != Some(self.reply_marker.as_str()) {
            return Err(Reason::NoMarker);
        }
        let note = lines.collect::<Vec<_>>().join("\n");
        if note.trim().is_empty() {
            return Err(Reason::Empty);
        }
        Ok(note)
    }
}
