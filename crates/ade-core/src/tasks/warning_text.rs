//! The text of a `worker_warning` notice (tasks.md 2.4). An agent reads it, so it is in English.
//! It says what is known and that nothing was stopped, since the agent may be all right.

use super::{
    stop_text::clock,
    warnings::{Refusals, Repeats, SILENT},
};
use crate::store::Millis;

pub(super) enum What<'a> {
    Silent {
        since: Millis,
    },
    /// The client says that this command of its own runs.
    LongCommand {
        since: Millis,
    },
    Repeating(&'a Repeats),
    Refusals(&'a Refusals),
}

pub(super) fn text(key: &str, role: &str, what: &What, at: Millis) -> String {
    let (said, since) = match what {
        What::Silent { since } => (
            format!(
                "no sign of work from {role} for {}. It may still be working.",
                minutes(SILENT)
            ),
            *since,
        ),
        What::LongCommand { since } => (
            format!(
                "one command of {role} has been running for {}.",
                minutes(at.saturating_sub(*since))
            ),
            *since,
        ),
        What::Repeating(case) => (
            format!(
                "{role} keeps repeating the same action: {} calls of one tool with the same input \
                 in this turn.",
                case.count
            ),
            case.since,
        ),
        What::Refusals(case) => {
            let often = if case.in_a_row {
                "in a row"
            } else {
                "in this session"
            };
            (
                format!(
                    "{role} keeps asking for what it is not allowed to do: adehq refused {} {} \
                     times {often} ({}).",
                    case.op, case.count, case.reason
                ),
                case.since,
            )
        }
    };
    format!(
        "{key}: {said} adehq has stopped nothing.\nSince {}.\nLook: ade task show {key}, ade \
         dialogue {role}",
        clock(since, at)
    )
}

/// Whole minutes. One of them has its own word.
fn minutes(ms: Millis) -> String {
    let n = ms / 60_000;
    format!("{n} minute{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_of_one_has_its_own_word() {
        assert_eq!(minutes(60_000), "1 minute");
        assert_eq!(minutes(119_999), "1 minute");
        assert_eq!(minutes(120_000), "2 minutes");
        assert_eq!(minutes(SILENT), "30 minutes");
    }
}
