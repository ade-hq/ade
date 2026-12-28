//! The text of a `worker_stopped` notice (tasks.md 2.4): the task and what happened, since when
//! and until when, where to look. An agent reads it, so it is in English, and the client's own
//! code is named, never its message.

use std::fmt::Write;

use chrono::{DateTime, Local, TimeZone};

use crate::{
    store::{Millis, MoveBilling, MoveSkipBilling, tasks::millis},
    wire::{
        accounts::{
            AccountMoveSkip, ClientVersion, LimitGateKind, MoveAsked, MoveSkipExplanation as Shown,
            MoveSkipReason,
        },
        tasks::{
            TaskSubject, TaskSubjectRef, TaskWorkerEnded, TaskWorkerEndedEvidence,
            TaskWorkerEndedReason,
        },
    },
};

pub(super) const NO_ROOM: &str = "Its limit is used up and no other account has room.";

/// Why the decision left the agent down. The only lookup is for the account's display name.
pub(super) fn move_refusal(
    skipped: &[AccountMoveSkip],
    billing: &MoveBilling,
    mut label: impl FnMut(&str) -> Option<String>,
) -> String {
    let full = |skip: &AccountMoveSkip| match skip.explanation {
        Some(Shown::ReadingFull) => true,
        Some(_) => false,
        None => {
            skip.reason == MoveSkipReason::ReadingFull
                || skip.reason == MoveSkipReason::LeftOnLimit
                    && skip.asked == Some(MoveAsked::NoRoom)
        }
    };
    if skipped.iter().all(full) {
        return NO_ROOM.into();
    }
    if let [skip] = skipped {
        let billing = skip_billing(skip, billing);
        if let Some(MoveSkipBilling::Key(client)) = billing {
            let program = crate::notifications::client_name(client);
            return format!(
                "The agent did not move to another account: {program} runs on an API key there, \
                 and the key would pay. Only the person can start it there."
            );
        }
        if skip.explanation.is_none()
            && let Some(sign_in) = &skip.unanswered
        {
            return unanswered(crate::notifications::client_name(sign_in.client));
        }
        return skip_text(skip, billing);
    }

    let mut text = String::from("No other account can take it by itself.");
    for skip in skipped {
        let label = label(&skip.account_id).unwrap_or_else(|| "Another account".into());
        let _ = write!(
            text,
            "\n{label}: {}",
            skip_text(skip, skip_billing(skip, billing))
        );
    }
    text
}

fn skip_billing(skip: &AccountMoveSkip, billing: &MoveBilling) -> Option<MoveSkipBilling> {
    if let Some(shown) = skip.explanation {
        return match shown {
            Shown::PaidKey { client } => Some(MoveSkipBilling::Key(client)),
            Shown::PossibleOverage => Some(MoveSkipBilling::PossibleOverage),
            Shown::UncheckedOverage => Some(MoveSkipBilling::UncheckedOverage),
            _ => None,
        };
    }
    match (skip.reason, billing.get(&skip.account_id).copied()) {
        (MoveSkipReason::Metered, Some(MoveSkipBilling::Antigravity(_))) => None,
        (MoveSkipReason::Metered, billing) => billing,
        (MoveSkipReason::BillingRouteUnknown, key @ Some(MoveSkipBilling::Key(_))) => key,
        _ => None,
    }
}

fn skip_text(skip: &AccountMoveSkip, billing: Option<MoveSkipBilling>) -> String {
    if let Some(billing) = billing {
        return match billing {
            MoveSkipBilling::Key(client) => format!(
                "{} runs on an API key there, and the key would pay.",
                crate::notifications::client_name(client)
            ),
            MoveSkipBilling::PossibleOverage => {
                "Extra charges beyond the subscription are possible here.".into()
            }
            MoveSkipBilling::UncheckedOverage => {
                "Nobody has checked whether this account can charge extra after the limit.".into()
            }
            MoveSkipBilling::Antigravity(_) => {
                unreachable!("the explanation already names the refusal")
            }
        };
    }
    if let Some(shown) = skip.explanation {
        return match shown {
            Shown::Home => "This account's folder is not available.",
            Shown::SignedOut => "This account is signed out.",
            Shown::AccountHeld => "This account is on hold.",
            Shown::AntigravityAdc => "Google Cloud sign-in is enabled. Work may be billed there instead of to the subscription.",
            Shown::Metered => "Work on this account can cost money.",
            Shown::AntigravitySettings => "Could not read the Antigravity settings.",
            Shown::AntigravityVersion => "Update Antigravity to version 1.5.32 or later to verify subscription billing.",
            Shown::BillingRouteUnknown => "Subscription billing could not be verified.",
            Shown::CodexTrustPending => "Codex has not approved adehq's hooks in this account.",
            Shown::LeftOnLimit => "The role left this account at its limit.",
            Shown::ReadingFull => "There is no room on this account under the plan's limits.",
            Shown::ReadingUnknown => "Could not tell how much limit this account has left.",
            Shown::Slowed => "This account is close to its limit, and the rest is kept.",
            Shown::ModelOverloaded => "The provider's model for this account is overloaded right now.",
            Shown::ModelPaused => "The requested model is paused.",
            Shown::ModelUnavailable => "The requested model is not available on this account.",
            Shown::PaidKey { .. } | Shown::PossibleOverage | Shown::UncheckedOverage =>
                unreachable!("billing copy was selected above"),
        }.into();
    }
    if let Some(sign_in) = &skip.unanswered {
        let program = crate::notifications::client_name(sign_in.client);
        return format!("{program} did not say who is signed in there.");
    }

    match skip.reason {
        MoveSkipReason::Home => "This account's folder is not available.",
        MoveSkipReason::SignedOut => "This account is signed out.",
        MoveSkipReason::LeftOnLimit => match skip.asked {
            Some(MoveAsked::NoRoom) => {
                "The role left this account at its limit. adehq checked and found no room yet."
            }
            Some(MoveAsked::NoAnswer) => {
                "The role left this account at its limit. adehq asked the account but got no full answer."
            }
            None => "The role left this account at its limit.",
        },
        MoveSkipReason::ReadingFull => "There is no room on this account under the plan's limits.",
        MoveSkipReason::ReadingUnknown => match skip.client_version {
            Some(ClientVersion::TooOld) => {
                "The installed version of Claude Code does not tell how much of its limit is left."
            }
            Some(ClientVersion::Blocked) => {
                "With the installed version of Claude Code, adehq cannot tell how much of its limit is left."
            }
            None => "Could not tell how much limit this account has left.",
        },
        MoveSkipReason::Metered => "Work on this account can cost money.",
        MoveSkipReason::BillingRouteUnknown => "Subscription billing could not be verified.",
        MoveSkipReason::CodexTrustPending => "Codex has not approved adehq's hooks in this account.",
        MoveSkipReason::AccountHeld => "This account is on hold.",
        MoveSkipReason::Slowed => "This account is close to its limit, and the rest is kept.",
        MoveSkipReason::ModelOverloaded => "The provider's model for this account is overloaded right now.",
        MoveSkipReason::ResetSoon => "Less than 30 minutes to the reset.",
        MoveSkipReason::SuccessorDidNotStart => "The new program did not begin work.",
        MoveSkipReason::Unavailable => "This account is unavailable for the move.",
    }
    .into()
}

fn unanswered(program: &str) -> String {
    format!(
        "The agent did not move to another account: {program} did not say who is signed in \
         there. Start the agent yourself."
    )
}

pub(crate) struct StopText<'a> {
    pub(crate) key: &'a str,
    /// The key of the role, as `ade dialogue` takes it.
    pub(crate) role: &'a str,
    pub(crate) ended: &'a TaskWorkerEnded,
    pub(crate) since: Millis,
    /// `no_account`: a model without capacity keeps the accounts away, and no hold does.
    pub(crate) overloaded: bool,
    /// The decision recorded for an agent that does not go on.
    pub(crate) move_refusal: Option<&'a str>,
    /// The round and the subject, when the stopped work is a review.
    pub(crate) review: Option<(u64, Option<&'a TaskSubject>)>,
    pub(crate) failed_start: Option<&'a str>,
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
        let mut text = format!("{key}: the {work} by {role} stopped.");
        if self.failed_start.is_none() || self.ended.reason != TaskWorkerEndedReason::NoAccount {
            text.push(' ');
            text.push_str(&self.what());
        }
        if let Some(failed_start) = self.failed_start {
            text.push(' ');
            text.push_str(failed_start);
        }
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
            .filter(|until| *until > recorded && self.ended.unanswered.is_none())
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
        let silent = (self.ended.unanswered).map_or("", crate::notifications::client_name);
        if self.ended.reason == Reason::NoAccount
            && self.ended.unanswered.is_none()
            && !goes_on
            && let Some(refusal) = self.move_refusal
        {
            return refusal.into();
        }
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
                format!("Its limit was due to reset, but it did not go on{gone}.")
            }
            // Whoever may go on with it, nobody can promise that it will.
            Reason::AtLimit => "Its usage limit is used up.".into(),
            Reason::LimitReset => format!("Its limit has reset, but it did not go on{gone}."),
            Reason::NoAccount if !silent.is_empty() => self.silence(silent),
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
            Reason::NoAccount => {
                "Its usage limit is used up. The reason why no other account took it is not known."
                    .into()
            }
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

    /// The client of another account did not say who is signed in there: it is asked again, or the
    /// person has to start the agent.
    fn silence(&self, program: &str) -> String {
        let until = self.ended.until.as_deref();
        let until = until.and_then(|until| millis(until).ok());
        match until.filter(|_| self.ended.goes_on == Some(true)) {
            Some(until) => format!(
                "{program} did not say who is signed in. adehq will ask again at {}.",
                clock(until, millis(&self.ended.at).unwrap_or(until)),
            ),
            None => unanswered(program),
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

#[cfg(test)]
pub(crate) fn test_move_refusal(skipped: &[AccountMoveSkip], billing: &MoveBilling) -> String {
    move_refusal(skipped, billing, |_| None)
}
