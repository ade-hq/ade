//! The notices of tasks.md 3.6. Agents read them, so they are in English.

use std::borrow::Cow;

use super::stop_text::clock;
use crate::{store::Millis, wire::tasks::TaskNoticeEvent};

/// The longest text of a message.
const TEXT_BYTES: usize = 16 * 1024;

/// To the PM: nobody has answered.
pub(super) struct Unanswered<'a> {
    pub(super) key: &'a str,
    pub(super) asker: &'a str,
    pub(super) asked: &'a str,
    pub(super) question: &'a str,
    pub(super) id: &'a str,
    pub(super) sent: Millis,
    pub(super) at: Millis,
}

impl Unanswered<'_> {
    pub(super) fn text(&self) -> String {
        let Self {
            key,
            asker,
            asked,
            id,
            ..
        } = self;
        let head = format!(
            "{key}: {asker} asked {asked} a question at {} and has no answer.\n\n",
            clock(self.sent, self.at)
        );
        let tail = format!(
            "\n\nAnswer it if you can: ade mail send --to {asker} --task {key} --reply {id} \
             --text-file <file>\nThe first answer counts, and {asked} hears of it. If you need \
             time, send the same with --no-answer: the 15 minutes start again. After them the \
             person is asked."
        );
        let room = TEXT_BYTES - head.len() - tail.len();
        format!("{head}{}{tail}", cut(self.question, room, "question", id))
    }
}

/// To the PM: a role or a session does not read what happened to its tasks.
pub(super) struct Unread<'a> {
    pub(super) reader: &'a str,
    /// The reader is a role, whose dialogue can be looked at.
    pub(super) role: bool,
    pub(super) count: usize,
    pub(super) key: &'a str,
    pub(super) oldest: TaskNoticeEvent,
    pub(super) sent: Millis,
    pub(super) at: Millis,
}

impl Unread<'_> {
    pub(super) fn text(&self) -> String {
        let Self {
            reader, count, key, ..
        } = self;
        let oldest = match self.oldest {
            TaskNoticeEvent::HandIn => "hand-in",
            TaskNoticeEvent::Verdict => "verdict",
            _ => "stopped work",
        };
        let dialogue = if self.role {
            format!(", ade dialogue {reader}")
        } else {
            String::new()
        };
        format!(
            "{reader} does not read messages about its tasks. Unread: {count}. The oldest is the \
             {oldest} of {key} at {}.\nA message to it only joins the unread ones.\nLook: ade task \
             show {key}{dialogue}\nIf it will not go on, give its tasks to another role: ade task \
             reassign --from {reader} --to <role>\nIf nothing is read in 15 minutes, the person is \
             told.",
            clock(self.sent, self.at)
        )
    }
}

/// Room for the words that stand in place of what was cut.
const CUT_BYTES: usize = 128;

/// `text` in at most `room` bytes, which hold the words about the cut.
fn cut<'a>(text: &'a str, room: usize, what: &str, question: &str) -> Cow<'a, str> {
    if text.len() <= room {
        return text.into();
    }
    let end = text.floor_char_boundary(room.saturating_sub(CUT_BYTES));
    format!(
        "{}\n[The {what} is cut here. The question is message {question}.]",
        &text[..end]
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01a254bc-f780-7301-8301-5eed00000301";
    const SENT: Millis = 1_790_000_000_000;

    #[test]
    fn the_longest_question_fits_into_one_message() {
        let long = "ы".repeat(TEXT_BYTES / 2);
        let unanswered = Unanswered {
            key: "ALPHA-1",
            asker: "builder",
            asked: "developer",
            question: &long,
            id: ID,
            sent: SENT,
            at: SENT,
        }
        .text();
        assert!(unanswered.len() <= TEXT_BYTES, "{}", unanswered.len());
        assert!(unanswered.contains(&format!("--reply {ID} --text-file")));
        assert!(unanswered.contains("The question is cut here."));
    }
}
