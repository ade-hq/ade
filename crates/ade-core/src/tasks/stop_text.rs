//! The text of a `worker_stopped` notice (tasks.md 2.4): the task and what happened, since when
//! and until when, where to look. An agent reads it, so it is in English, and the client's own
//! code is named, never its message.

use chrono::{DateTime, Local, TimeZone};

use crate::{
    store::{Millis, tasks::millis},
    wire::{
        accounts::LimitGateKind,
        tasks::{
            TaskSubject, TaskSubjectRef, TaskWorkerEnded, TaskWorkerEndedEvidence,
            TaskWorkerEndedReason,
        },
        terminals::RestartObstacle,
    },
};

pub(crate) struct StopText<'a> {
    pub(crate) key: &'a str,
    /// The key of the role, as `ade dialogue` takes it.
    pub(crate) role: &'a str,
    pub(crate) ended: &'a TaskWorkerEnded,
    pub(crate) since: Millis,
    /// `no_account`: a model without capacity keeps the accounts away, and no hold does.
    pub(crate) overloaded: bool,
    /// `at_limit` once its wait is over: what kept back the one try after an announced time.
    pub(crate) not_tried: Option<RestartObstacle>,
    /// The round and the subject, when the stopped work is a review.
    pub(crate) review: Option<(u64, Option<&'a TaskSubject>)>,
}

impl StopText<'_> {
    pub(crate) fn text(&self) -> String {
        let Self { key, role, .. } = self;
        let recorded = millis(&self.ended.at).unwrap_or(self.since);
        let work = if self.review.is_some() {
            "review"
        } else {
            "work"
        };
        let mut text = format!("{key}: the {work} by {role} stopped. {}", self.what());
        match &self.review {
            Some((round, Some(subject))) => text.push_str(&format!(
                " Review round {round} of {} is not finished.",
                match subject {
                    TaskSubject::Commit { head, .. } => head.as_str(),
                    TaskSubject::Report { .. } => "the report",
                }
            )),
            Some((round, None)) => {
                text.push_str(&format!(" Review round {round} is not finished."));
            }
            None => {}
        }
        text.push_str(&format!("\nSince {}.", clock(self.since, recorded)));
        if let Some(until) = self
            .ended
            .until
            .as_deref()
            .and_then(|until| millis(until).ok())
            .filter(|until| *until > recorded)
        {
            text.push_str(&format!(" Until {}.", clock(until, recorded)));
        }
        if self.ended.reason == TaskWorkerEndedReason::Refused {
            text.push_str(
                " adehq will not send it again. A message to the same session may be refused again.",
            );
        }
        text.push_str(&format!("\nLook: ade task show {key}, ade dialogue {role}"));
        text
    }

    fn what(&self) -> String {
        use TaskWorkerEndedReason as Reason;
        let code = self
            .ended
            .error
            .as_ref()
            .map_or_else(String::new, |code| format!(" ({code})"));
        let goes_on = self.ended.goes_on == Some(true);
        let gone = if self.ended.evidence == TaskWorkerEndedEvidence::ProcessExit {
            ": its process is not running"
        } else {
            ""
        };
        match self.ended.reason {
            Reason::TurnEnded => "It ended its turn and did not hand in the task.".into(),
            Reason::Exited if goes_on => "Its process ended. adehq will start it again.".into(),
            Reason::Exited => "Its process ended and the task is not handed in.".into(),
            Reason::NeedsAnswer => {
                "It waits for an answer in its own tab. Only the person can give it there.".into()
            }
            Reason::NeedsApproval => {
                "It waits for a permission in its own tab. Only the person can give it there."
                    .into()
            }
            Reason::AtLimit if self.ended.wait_over == Some(true) => {
                let why = self.not_tried.map_or_else(String::new, |obstacle| {
                    format!(" adehq did not try: {}.", obstacle_words(obstacle))
                });
                format!("Its limit was due to reset, but it did not go on{gone}.{why}")
            }
            // Whoever may go on with it, nobody can promise that it will.
            Reason::AtLimit => "Its usage limit is used up.".into(),
            Reason::LimitReset => format!("Its limit has reset, but it did not go on{gone}."),
            Reason::NoAccount if self.overloaded && goes_on => {
                "The provider's model is overloaded. adehq will try again by itself.".into()
            }
            Reason::NoAccount if self.overloaded => {
                "The provider's model is overloaded and no other account can take it.".into()
            }
            Reason::NoAccount if goes_on => {
                "No account is free. adehq will try again by itself.".into()
            }
            Reason::NoAccount if self.ended.until.is_some() => "No account is free.".into(),
            Reason::NoAccount => "Its limit is used up and no other account has room.".into(),
            Reason::ResumedIdle => "Its session was resumed, but it did not go on.".into(),
            Reason::StartUnconfirmed => "Its start is not confirmed. It may still be running: \
                                         look before you start another."
                .into(),
            Reason::SignedOut => {
                format!("Its account needs a new sign-in{code}. Only the person can do it.")
            }
            Reason::TurnFailed => format!("Its answer broke off with an error{code}."),
            Reason::Refused => {
                format!("The model's provider refused the request because of its content{code}.")
            }
            Reason::GateStop => {
                let bound = match self.ended.gate {
                    Some(LimitGateKind::ProjectShare | LimitGateKind::FiveHourShare) => {
                        "the project used up its limit on the account"
                    }
                    Some(LimitGateKind::OverflowMaximum) => {
                        "its overflow account is over the maximum set in the project's plan"
                    }
                    _ => "its account reached the ceiling that the person set",
                };
                let next = if goes_on {
                    " It goes on by itself after the reset."
                } else {
                    ""
                };
                format!("adehq stopped it: {bound}.{next}")
            }
            Reason::AccountRemoved => {
                "adehq stopped it: its account was taken out of the project's plan. \
                 It does not go on by itself."
                    .into()
            }
            Reason::StoppedByPerson if self.ended.at_limit == Some(true) => {
                "The person stopped it. Its usage limit was used up.".into()
            }
            Reason::StoppedByPerson => "The person stopped it.".into(),
        }
    }
}

/// `result` of the notice.
pub(crate) fn reason_name(reason: TaskWorkerEndedReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|name| name.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// How a caller names the subject of a stopped review.
pub(crate) fn subject_ref(subject: &TaskSubject) -> TaskSubjectRef {
    match subject {
        TaskSubject::Commit { head, .. } => TaskSubjectRef::Commit { head: head.clone() },
        TaskSubject::Report { report_id, .. } => TaskSubjectRef::Report {
            report_id: report_id.clone(),
        },
    }
}

/// The time of this machine, with the day when it is another one than the notice's.
pub(crate) fn clock(at: Millis, today: Millis) -> String {
    let local = |at| -> Option<DateTime<Local>> { Local.timestamp_millis_opt(at).single() };
    match (local(at), local(today)) {
        (Some(at), Some(today)) if at.date_naive() == today.date_naive() => {
            at.format("%H:%M").to_string()
        }
        (Some(at), _) => at.format("%Y-%m-%d %H:%M").to_string(),
        (None, _) => crate::supervisor::timestamp(at),
    }
}

/// Why adehq did not restart an agent by itself, in the words of the window: the same as
/// `restartObstacle` in ui/src/i18n/en.ts, which the test below holds them to.
fn obstacle_words(obstacle: RestartObstacle) -> &'static str {
    use RestartObstacle as Why;
    match obstacle {
        Why::Off => "restart after a limit reset is off in the role's settings",
        Why::OtherAuthority => "adehq is not the one who brings this role back",
        Why::Unsupported => "the agent program cannot be restarted with a message",
        Why::Unverified => "the session is not confirmed",
        Why::Metered => "the account can spend past its plan",
        Why::AccountHeld => "the account is on hold",
        Why::Home => "the account's folder is not usable",
        Why::AlreadyRestarted => "it was already restarted after this reset",
        Why::Typed => "someone typed in the terminal after the agent stopped",
        Why::Unsent => "the terminal may hold unsent text or a queued message",
        Why::Background => "the agent's background command is still running",
        Why::BackgroundUnknown => "it is not known whether background commands are left",
        Why::LimitAgain => "the account's limit is used up again",
        Why::NoReading => "there is no fresh limit reading",
        Why::Gate => "the account's ceiling or the project's limit is reached",
        Why::Paused => "the project is paused",
        Why::Refused => "a start is not allowed right now",
    }
}

#[cfg(test)]
mod tests {
    use super::{RestartObstacle as Why, obstacle_words};

    #[test]
    fn the_reasons_read_as_in_the_window() {
        let window = include_str!("../../../../ui/src/i18n/en.ts");
        let start = window
            .find("restartObstacle: {")
            .expect("the window's reasons");
        let length = window[start..].find("satisfies").expect("their end");
        let reasons = &window[start..start + length];
        for obstacle in [
            Why::Off,
            Why::OtherAuthority,
            Why::Unsupported,
            Why::Unverified,
            Why::Metered,
            Why::AccountHeld,
            Why::Home,
            Why::AlreadyRestarted,
            Why::Typed,
            Why::Unsent,
            Why::Background,
            Why::BackgroundUnknown,
            Why::LimitAgain,
            Why::NoReading,
            Why::Gate,
            Why::Paused,
            Why::Refused,
        ] {
            let words = obstacle_words(obstacle);
            assert!(reasons.contains(&format!("\"{words}\"")), "{words}");
        }
    }
}
