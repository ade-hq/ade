//! Who started the turn that has just ended (docs/contracts/waiting.md, section 4). A client says
//! at most what the turn's message was. ADE types no message into a terminal, so a message that
//! the person's own typing explains is theirs, and the rest came from the launch, from other
//! agents through the client's own tools, or from its timers.

use sha2::{Digest, Sha256};

/// A client on a busy machine reports the message this much later than Enter.
const ENTER_BOUND: i64 = 5_000;

/// What the core saw the person type or send.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Typed {
    /// The last line sent whole, with nothing edited in it.
    pub submitted: Option<[u8; 32]>,
    /// The last Enter.
    pub entered: Option<i64>,
    /// In a managed dialogue the core sends every message, so it knows.
    pub dialogue: Option<bool>,
}

#[derive(Default)]
pub(super) struct Turns {
    /// The message of the turn that runs, and whether the person sent it.
    running: Option<(Option<[u8; 32]>, Option<bool>)>,
    /// A turn began before, so the launch prompt is behind.
    begun: bool,
    /// The Enter that already explained a turn.
    used: Option<i64>,
    /// The Enter whose line already was a turn's message: a loop can send the same text again.
    /// Apart from `used`, since another turn can take the Enter by its time before the line's own.
    matched: Option<i64>,
}

impl Turns {
    pub(super) fn begun(&self) -> bool {
        self.begun
    }

    /// The client reports the message of a turn, some of them again before each model request.
    pub(super) fn began(&mut self, message: Option<&str>, briefed: bool, typed: Typed, at: i64) {
        let message = message.map(digest);
        if message.is_some()
            && self
                .running
                .as_ref()
                .is_some_and(|(running, _)| *running == message)
        {
            return;
        }
        let own = message.is_some() && message == typed.submitted;
        let by = self.person(own, briefed, typed, Some(at));
        self.running = Some((message, by));
    }

    /// The client began a turn itself with this notice. It is nobody's, and the last Enter stays
    /// for the turn that it did begin. False when the person typed this very text.
    pub(super) fn woke(&mut self, notice: &str, typed: Typed) -> bool {
        let notice = digest(notice);
        if typed.submitted == Some(notice) {
            return false;
        }
        self.begun = true;
        self.running = Some((Some(notice), Some(false)));
        true
    }

    /// A turn that began with no message was started by nobody's.
    pub(super) fn ended(&mut self) -> Option<bool> {
        self.running.take().map_or(Some(false), |(_, by)| by)
    }

    /// The client reports a turn only at its end, `started` when its own record says so.
    pub(super) fn completed<'a>(
        &mut self,
        messages: impl IntoIterator<Item = &'a str>,
        briefed: bool,
        typed: Typed,
        started: Option<i64>,
    ) -> Option<bool> {
        let own = messages
            .into_iter()
            .any(|message| Some(digest(message)) == typed.submitted);
        self.person(own, briefed, typed, started)
    }

    /// `None` where it cannot be known: the person pressed Enter, but it may have been for
    /// something else.
    fn person(
        &mut self,
        own: bool,
        briefed: bool,
        typed: Typed,
        started: Option<i64>,
    ) -> Option<bool> {
        let first = !std::mem::replace(&mut self.begun, true);
        let entered = typed.entered.filter(|at| Some(*at) != self.used);
        if own && typed.entered != self.matched {
            self.used = typed.entered;
            self.matched = typed.entered;
            return Some(true);
        }
        // Enter just before may have answered the client's question about the folder.
        if first && briefed {
            return Some(false);
        }
        let Some(entered) = entered else {
            return Some(false);
        };
        self.used = Some(entered);
        started
            .is_some_and(|at| (0..=ENTER_BOUND).contains(&at.saturating_sub(entered)))
            .then_some(true)
    }
}

fn digest(message: &str) -> [u8; 32] {
    Sha256::digest(message).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 1_797_000_000_000;

    fn typed(line: Option<&str>, entered: i64) -> Typed {
        Typed {
            submitted: line.map(digest),
            entered: Some(entered),
            dialogue: None,
        }
    }

    fn turn(turns: &mut Turns, message: &str, typed: Typed, at: i64) -> Option<bool> {
        turns.began(Some(message), true, typed, at);
        turns.ended()
    }

    #[test]
    fn only_what_the_person_typed_is_theirs() {
        let mut turns = Turns::default();
        // The launch prompt, also right after Enter on the question about the folder.
        let trust = typed(None, AT - 100);
        assert_eq!(turn(&mut turns, "You are the PM", trust, AT), Some(false));
        let line = typed(Some("How is it going?"), AT + 10_000);
        // The line waited for the end of the turn before.
        assert_eq!(
            turn(&mut turns, "How is it going?", line, AT + 90_000),
            Some(true)
        );
        // Mail and timers wake the agent with nothing typed since.
        assert_eq!(
            turn(&mut turns, "A background command ended", line, AT + 95_000),
            Some(false)
        );
        // An edited line has no digest, only its Enter.
        let edited = typed(None, AT + 200_000);
        assert_eq!(
            turn(&mut turns, "Fix the tests", edited, AT + 200_300),
            Some(true)
        );
        assert_eq!(
            turn(&mut turns, "A timer fired", edited, AT + 201_000),
            Some(false),
            "one Enter explains one turn"
        );
        // Enter long before may have closed a menu.
        let menu = typed(None, AT + 300_000);
        assert_eq!(turn(&mut turns, "Go on", menu, AT + 400_000), None);
    }

    #[test]
    fn a_typed_line_explains_one_turn_of_the_same_text() {
        let mut turns = Turns::default();
        let line = typed(Some("Check the board"), AT);
        let check = |turns: &mut Turns, typed, at| turn(turns, "Check the board", typed, at);
        assert_eq!(check(&mut turns, line, AT + 100), Some(true));
        // A loop wakes the agent with the text the person gave it.
        assert_eq!(check(&mut turns, line, AT + 2_000), Some(false));
        assert_eq!(check(&mut turns, line, AT + 600_000), Some(false));
        let again = typed(Some("Check the board"), AT + 700_000);
        assert_eq!(check(&mut turns, again, AT + 700_100), Some(true));
        assert_eq!(
            turns.completed(["Check the board"], true, again, None),
            Some(false)
        );
    }

    #[test]
    fn a_timer_that_took_the_enter_leaves_the_line_to_its_own_turn() {
        let mut turns = Turns::default();
        turn(&mut turns, "You are the PM", Typed::default(), AT - 60_000);
        let line = typed(Some("How is it going?"), AT);
        turn(&mut turns, "A timer fired", line, AT + 1_000);
        let own = turn(&mut turns, "How is it going?", line, AT + 90_000);
        assert_eq!(own, Some(true));
        let later = turn(&mut turns, "How is it going?", line, AT + 95_000);
        assert_eq!(later, Some(false));
    }

    #[test]
    fn a_turn_the_client_began_is_nobodys_and_leaves_the_enter_to_its_own() {
        let notice = "<task-notification>\n<status>completed</status>\n</task-notification>";
        let mut turns = Turns::default();
        // An edited line has no digest, so only its Enter explains its turn.
        let edited = typed(None, AT);
        assert!(turns.woke(notice, edited));
        assert!(turns.begun());
        assert_eq!(turns.ended(), Some(false));
        let own = turn(&mut turns, "Fix the tests", edited, AT + 2_000);
        assert_eq!(own, Some(true));
        // The same text typed by the person is a line like any other.
        assert!(!turns.woke(notice, typed(Some(notice), AT + 10_000)));
    }

    #[test]
    fn a_message_reported_again_keeps_its_turn_and_an_end_alone_has_no_author() {
        let mut turns = Turns::default();
        let line = typed(None, AT);
        turns.began(Some("Go"), false, line, AT + 50);
        turns.began(Some("Go"), false, line, AT + 60_000);
        assert_eq!(turns.ended(), Some(true));
        assert_eq!(turns.ended(), Some(false));
    }

    #[test]
    fn a_turn_known_only_from_its_end_is_told_by_its_message_or_its_start() {
        let mut turns = Turns::default();
        let none = Typed::default();
        assert_eq!(
            turns.completed(["You are the PM"], true, none, Some(AT)),
            Some(false)
        );
        let line = typed(Some("ok"), AT + 1_000);
        assert_eq!(
            turns.completed(["first", "ok"], true, line, None),
            Some(true)
        );
        let edited = typed(None, AT + 50_000);
        assert_eq!(
            turns.completed(["fixed"], true, edited, Some(AT + 50_200)),
            Some(true)
        );
        let unread = typed(None, AT + 90_000);
        assert_eq!(turns.completed(["else"], true, unread, None), None);
        assert_eq!(turns.completed(["mail"], true, unread, None), Some(false));
    }
}
