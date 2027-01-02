//! Whether an unsent line stands in an agent's input (control.md 7.1), told from the bytes a
//! person typed and from the client's reports. Where these leave a doubt, a line stands.

use std::borrow::Cow;

use crate::{
    agents::{antigravity, client_began, managed::QUESTION_TOOL},
    wire::agents::{AdapterReportSource, ReportArgs},
};

const PASTE_END: &[u8] = b"\x1b[201~";

#[derive(Default)]
pub(super) struct Line {
    /// Text came after the last Enter.
    text: bool,
    /// Text went with an Enter that no prompt report has confirmed yet: a list of suggestions
    /// takes an Enter too.
    sent: bool,
    /// Permission requests on the screen. They take a digit, Enter or Escape as the answer, but
    /// only over an empty line: Claude Code 2.1.357 keeps every key for a line that was begun.
    requests: u32,
    /// The agent's own question is on the screen. It can have several parts and a field for text,
    /// so over an empty line every key is for it.
    question: bool,
    /// Antigravity's status line shows a permission dialog. It says when the dialog is gone, so until
    /// then every key over an empty line is for it: a digit answers without an Enter.
    dialog: bool,
    /// Antigravity's own question is on the screen, until its report says that it ended. Escape skips
    /// it, which is reported too, or leaves the field for own words and goes back to the choices.
    asks: bool,
    /// Inside a bracketed paste, with this many bytes of its end seen. A long paste comes in
    /// several writes.
    paste: Option<usize>,
    /// The last byte was a backslash, which makes Enter a line break.
    backslash: bool,
    /// A turn runs, by the client's reports.
    turn: bool,
    /// The person's last message was reported during a turn. The client reports it at its Enter
    /// and never says when it takes it, so it may still be queued.
    queued: bool,
}

enum Key {
    Text,
    Digit,
    Enter,
    Escape,
    /// Changes nothing in the line, or only takes from it.
    Silent,
    Report,
    Click,
    /// A press that can paste clipboard text inside the client.
    PasteClick,
}

pub(super) struct Input<'a> {
    pub bytes: Cow<'a, [u8]>,
    /// Offset in `bytes` just after the last paste-capable press was removed.
    pub after_paste_click: Option<usize>,
    pub typed: bool,
    pub activity: bool,
    pub escape: bool,
}

impl Line {
    pub fn stands(&self) -> bool {
        self.text || self.sent
    }

    /// Whether text came after the last Enter, whatever became of what went before it.
    pub fn begun(&self) -> bool {
        self.text
    }

    pub fn queued(&self) -> bool {
        self.queued
    }

    #[cfg(test)]
    fn typed(&mut self, data: &[u8]) -> bool {
        self.input(data, |_, _| {}).typed
    }

    /// Shares the line's key and paste parsing with the writer's input accounting.
    pub fn input<'a>(
        &mut self,
        data: &'a [u8],
        mut owner_key: impl FnMut(&[u8], bool),
    ) -> Input<'a> {
        let mut typed = false;
        let mut clicked = false;
        let mut after_paste_click = None;
        let mut escape = false;
        let mut offset = 0;
        let mut kept_from = 0;
        let mut owner = None::<Vec<u8>>;
        while offset < data.len() {
            let (key, length) = self.key(&data[offset..]);
            if matches!(key, Key::Report | Key::Click | Key::PasteClick) {
                clicked |= matches!(key, Key::Click);
                let owner = owner.get_or_insert_default();
                owner.extend_from_slice(&data[kept_from..offset]);
                if matches!(key, Key::PasteClick) {
                    after_paste_click = Some(owner.len());
                    owner_key(&[], false);
                }
                offset += length;
                kept_from = offset;
                continue;
            }
            owner_key(&data[offset..offset + length], matches!(key, Key::Enter));
            escape |= matches!(key, Key::Escape) && length == data.len();
            typed |= !(matches!(key, Key::Silent) && data[offset] == 0x1b);
            self.backslash = data[offset] == b'\\';
            offset += length;
            let answers = self.requests > 0 && !self.text;
            match key {
                // Escape closes the question. Claude Code before 2.1.335 reports nothing then,
                // and the next key begins a line.
                _ if self.question && !self.text => self.question = !matches!(key, Key::Escape),
                _ if (self.dialog || self.asks) && !self.text => {}
                Key::Digit | Key::Enter | Key::Escape if answers => self.requests -= 1,
                Key::Text | Key::Digit => self.text = true,
                Key::Enter => self.sent |= std::mem::take(&mut self.text),
                Key::Escape | Key::Silent => {}
                Key::Report | Key::Click | Key::PasteClick => unreachable!(),
            }
        }
        let bytes = match owner {
            Some(mut owner) => {
                owner.extend_from_slice(&data[kept_from..]);
                Cow::Owned(owner)
            }
            None => Cow::Borrowed(data),
        };
        Input {
            activity: clicked || after_paste_click.is_some() || !bytes.is_empty(),
            bytes,
            after_paste_click,
            typed,
            escape,
        }
    }

    /// The next key and its length in bytes.
    fn key(&mut self, data: &[u8]) -> (Key, usize) {
        if let Some(seen) = self.paste {
            let seen = if data[0] == PASTE_END[seen] {
                seen + 1
            } else {
                usize::from(data[0] == PASTE_END[0])
            };
            self.paste = (seen < PASTE_END.len()).then_some(seen);
            return (Key::Text, 1);
        }
        match data {
            [b'\r', ..] if !self.backslash => (Key::Enter, 1),
            [b'0'..=b'9', ..] => (Key::Digit, 1),
            [0x1b] | [0x1b, 0x1b, ..] => (Key::Escape, 1),
            [0x1b, b'[', rest @ ..] => self.sequence(rest),
            [0x1b, b'O', _, ..] => (Key::Silent, 3),
            // Escape and Enter together make a line break.
            [0x1b, _, ..] => (Key::Text, 2),
            // Ctrl with A to F, H, K, L, N to P, T, U, W and Z, and Backspace: they move, delete
            // or switch a view. Ctrl+J, Ctrl+V, Ctrl+Y and Tab can add to the line.
            [1..=6 | 8 | 11 | 12 | 14..=16 | 20 | 21 | 23 | 26 | 127, ..] => (Key::Silent, 1),
            _ => (Key::Text, 1),
        }
    }

    /// `rest` follows `ESC [`: an arrow, a mouse or focus report, a paste, or a coded key.
    fn sequence(&mut self, rest: &[u8]) -> (Key, usize) {
        let Some(end) = rest.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
            return (Key::Text, rest.len() + 2);
        };
        let length = end + 3;
        match (&rest[..end], rest[end]) {
            (b"200", b'~') => {
                self.paste = Some(0);
                (Key::Silent, length)
            }
            // The old mouse report carries its place in three bytes after the letter.
            (b"", b'M') => match &rest[1..] {
                [first, x, y, ..] if [first, x, y].into_iter().all(|byte| *byte >= 32) => {
                    (mouse(*first - 32, false), length + 3)
                }
                _ => (Key::Silent, length),
            },
            (_, b'u') => (Key::Text, length),
            (code, b'~') if code.starts_with(b"27;") => (Key::Text, length),
            (params, final_byte) => (
                terminal_report(params, final_byte).unwrap_or(Key::Silent),
                length,
            ),
        }
    }

    /// A report of the generation's own session. A cut one keeps only its name.
    pub fn report(&mut self, report: &ReportArgs) {
        let own_dialogs = report.source == AdapterReportSource::AntigravityHook;
        let asks = own_dialogs && antigravity::asks_person(&report.payload);
        let tool = report.payload.get("tool_name");
        let question = tool.is_some_and(|tool| tool == QUESTION_TOOL);
        match report.event.as_deref() {
            Some("statusline") if own_dialogs => {
                self.dialog = antigravity::dialog_open(&report.payload);
                // No question outlives a turn that was cut, and only this line shows the cut.
                let state = report.payload.get("agent_state");
                self.asks &= state.is_none_or(|state| state != "idle");
            }
            // Antigravity asks for no permission to ask.
            Some("PreToolUse") if asks => self.asks = true,
            Some("PostToolUse") if asks || own_dialogs && report.truncated => self.asks = false,
            Some("PermissionRequest") if question => self.question = true,
            Some("PermissionRequest") => self.requests += 1,
            // A cut report does not say whose tool ended.
            Some("PostToolUse" | "PostToolUseFailure") if question || report.truncated => {
                self.question = false;
            }
            // The person's own prompt, reported at its Enter, a queued one too. The client's
            // notice took nothing from the line.
            Some("UserPromptSubmit" | "PreInvocation") => {
                let turn = std::mem::replace(&mut self.turn, true);
                self.asks = false;
                if !client_began(report) {
                    // With no line sent, the keys went to a question that is gone.
                    self.question &= std::mem::take(&mut self.sent);
                    self.queued = turn;
                }
            }
            // `/clear` and `/compact` went out and reported no prompt.
            Some("SessionStart") => self.sent = false,
            // No request outlives its turn.
            Some("Stop" | "StopFailure" | "Interrupt") => {
                self.requests = 0;
                self.question = false;
                self.dialog = false;
                self.asks = false;
                self.turn = false;
            }
            _ => {}
        }
    }
}

fn terminal_report(params: &[u8], final_byte: u8) -> Option<Key> {
    match (params, final_byte) {
        (b"", b'I' | b'O') | (b"0", b'n') => Some(Key::Report),
        ([b'<', fields @ ..], b'M' | b'm')
            if fields.split(|byte| *byte == b';').count() == 3 && report_numbers(fields) =>
        {
            let button = fields.split(|byte| *byte == b';').next()?;
            Some(mouse(
                std::str::from_utf8(button).ok()?.parse().ok()?,
                final_byte == b'm',
            ))
        }
        ([b'?' | b'>', fields @ ..], b'c') if report_numbers(fields) => Some(Key::Report),
        (_, b'R') => {
            let private = params.strip_prefix(b"?");
            let fields = private.unwrap_or(params);
            if !report_numbers(fields) || fields.split(|byte| *byte == b';').count() != 2 {
                return None;
            }
            // xterm encodes modified F3 as CSI 1;modifier R. Keep the ambiguous bytes as input.
            (private.is_some()
                || fields.strip_prefix(b"1;").is_none_or(|column| {
                    !std::str::from_utf8(column)
                        .ok()
                        .and_then(|column| column.parse::<u8>().ok())
                        .is_some_and(|column| (2..=16).contains(&column))
                }))
            .then_some(Key::Report)
        }
        _ => None,
    }
}

fn mouse(button: u8, released: bool) -> Key {
    // The mouse protocol's motion and wheel bits. Press and release can answer a prompt.
    if button & (32 | 64) != 0 {
        Key::Report
    } else if !released && matches!(button & !(4 | 8 | 16), 1 | 2) {
        // Strip Shift, Alt and Ctrl. A legacy release uses button code 3.
        Key::PasteClick
    } else {
        Key::Click
    }
}

fn report_numbers(fields: &[u8]) -> bool {
    fields
        .split(|byte| *byte == b';')
        .all(|field| !field.is_empty() && field.iter().all(u8::is_ascii_digit))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::wire::agents::AdapterReportSource;

    const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

    fn report(line: &mut Line, event: &str, prompt: &str) {
        reported(line, event, json!({"prompt": prompt}), false);
    }

    fn question(line: &mut Line, event: &str) {
        reported(line, event, json!({"tool_name": QUESTION_TOOL}), false);
    }

    fn reported(line: &mut Line, event: &str, payload: serde_json::Value, truncated: bool) {
        line.report(&ReportArgs {
            terminal_id: "fixture".into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload: crate::ipc::object(payload),
            truncated,
            payload_bytes: 0,
            host: None,
        });
    }

    fn typed(writes: &[&[u8]]) -> Line {
        let mut line = Line::default();
        for data in writes {
            line.typed(data);
        }
        line
    }

    #[test]
    fn text_stands_until_the_prompt_it_became_is_reported() {
        let mut line = typed(&[b"Fix ", b"the build"]);
        assert!(line.stands());
        line.typed(b"\r");
        assert!(line.stands(), "a suggestion can have taken the Enter");
        report(&mut line, "UserPromptSubmit", NOTICE);
        assert!(line.stands());
        report(&mut line, "UserPromptSubmit", "Fix the build");
        assert!(!line.stands());
    }

    #[test]
    fn a_line_begun_during_a_turn_outlives_its_stop() {
        let mut line = typed(&[b"One\r"]);
        report(&mut line, "UserPromptSubmit", "One");
        line.typed(b"Two");
        report(&mut line, "Stop", "");
        assert!(line.stands());
        line.typed(b"\r");
        report(&mut line, "UserPromptSubmit", "Two");
        assert!(!line.stands());
    }

    #[test]
    fn a_queued_message_leaves_the_line_begun_after_it() {
        let mut line = typed(&[b"Queued\r", b"Next"]);
        report(&mut line, "UserPromptSubmit", "Queued");
        assert!(line.stands());
    }

    #[test]
    fn a_message_sent_during_a_turn_may_be_queued_until_the_person_begins_one() {
        let mut line = Line::default();
        report(&mut line, "UserPromptSubmit", "Fix the build");
        assert!(!line.queued());
        report(&mut line, "UserPromptSubmit", NOTICE);
        assert!(!line.queued(), "the client's own notice is no message");
        report(&mut line, "UserPromptSubmit", "And the tests");
        for event in ["Notification", "StopFailure", "Stop"] {
            report(&mut line, event, "");
            assert!(line.queued(), "{event}");
        }
        report(&mut line, "UserPromptSubmit", "Go on");
        assert!(!line.queued());
    }

    #[test]
    fn what_a_terminal_sends_by_itself_is_no_typing() {
        let mut line = Line::default();
        let alone: [&[u8]; 5] = [
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[<35;10;10M",
            b"\x1b[M !!",
            b"\x1b[A",
        ];
        for data in alone {
            assert!(!line.typed(data), "{data:?}");
        }
        let keys: [&[u8]; 6] = [b"h", b"\r", b"\x7f", b"\x03", b"\x1b", b"\x1b[Ih"];
        for data in keys {
            assert!(line.typed(data), "{data:?}");
        }
    }

    #[test]
    fn a_tab_that_never_had_a_turn_holds_a_line_and_one_without_input_holds_none() {
        assert!(typed(&[b"Fix the"]).stands());
        let mut untouched = Line::default();
        assert!(!untouched.stands());
        for event in [
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Stop",
        ] {
            report(&mut untouched, event, "The launch brief");
            assert!(!untouched.stands(), "{event}");
        }
    }

    #[test]
    fn a_command_that_reports_no_prompt_stands_until_the_next_one() {
        let mut line = typed(&[b"/usage", b"\r"]);
        report(&mut line, "Notification", "");
        report(&mut line, "Stop", "");
        assert!(line.stands());
        line.typed(b"Go on\r");
        report(&mut line, "UserPromptSubmit", "Go on");
        assert!(!line.stands());
    }

    #[test]
    fn keys_without_text_begin_no_line() {
        let keys: [&[u8]; 14] = [
            b"\x1b[<35;20;10M",
            b"\x1b[<0;20;10m",
            b"\x1b[M\x20\x41\x42",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[A",
            b"\x1b[1;5D",
            b"\x1b[Z",
            b"\x1bOB",
            b"\x1b",
            b"\x1b\x1b",
            b"\x03",
            b"\x7f",
            b"\r",
        ];
        for data in keys {
            assert!(!typed(&[data]).stands(), "{data:?}");
        }
    }

    #[test]
    fn a_line_break_inside_the_text_does_not_send_it() {
        let lines: [&[&[u8]]; 6] = [
            &[b"a", b"\x1b\r"],
            &[b"a\\", b"\r"],
            &[b"a", b"\n"],
            &[b"\x1b[200~a\rb\x1b[201~"],
            // One paste in three writes, its end cut in two.
            &[b"\x1b[200~a\r", b"b\r\x1b[2", b"01~"],
            &[b"a", b"\x1b[13;2u"],
        ];
        for data in lines {
            let mut line = typed(data);
            report(&mut line, "UserPromptSubmit", "A message queued before");
            assert!(line.stands(), "{data:?}");
            line.typed(b"\r");
            report(&mut line, "UserPromptSubmit", "a");
            assert!(!line.stands(), "{data:?}");
        }
    }

    #[test]
    fn an_answer_to_a_request_is_no_line() {
        let answers: [&[&[u8]]; 3] = [&[b"1"], &[b"\x1b[B", b"\r"], &[b"\x1b"]];
        for answer in answers {
            let mut line = Line::default();
            report(&mut line, "PermissionRequest", "");
            for data in answer {
                line.typed(data);
            }
            assert!(!line.stands(), "{answer:?}");
            // The request is gone, so the next key is text.
            line.typed(b"1");
            assert!(line.stands(), "{answer:?}");
        }
    }

    fn antigravity(line: &mut Line, event: &str, payload: serde_json::Value) {
        line.report(&ReportArgs {
            terminal_id: "fixture".into(),
            generation: 1,
            source: AdapterReportSource::AntigravityHook,
            event: Some(event.into()),
            payload: crate::ipc::object(payload),
            truncated: false,
            payload_bytes: 0,
            host: None,
        });
    }

    /// Antigravity's own status line, with its permission dialog open or not.
    fn status(line: &mut Line, open: bool) {
        let state = if open { "tool_use" } else { "working" };
        let shown = json!({"agent_state": state, "tool_confirmation_pending": open});
        antigravity(line, "statusline", shown);
    }

    fn tool(line: &mut Line, event: &str, name: &str) {
        antigravity(line, event, json!({"toolCall": {"name": name}}));
    }

    #[test]
    fn a_key_at_antigravitys_dialog_is_its_answer() {
        for answer in [&b"1"[..], b"\x1b[B\r", b"\x1b"] {
            let mut line = Line::default();
            status(&mut line, true);
            line.typed(answer);
            assert!(!line.stands(), "{answer:?}");
            status(&mut line, false);
            assert!(!line.stands(), "{answer:?}");
        }
    }

    #[test]
    fn text_without_an_open_dialog_of_antigravity_is_a_line() {
        let mut line = Line::default();
        status(&mut line, false);
        line.typed(b"1");
        assert!(line.stands(), "no dialog");

        let mut line = Line::default();
        status(&mut line, true);
        status(&mut line, false);
        line.typed(b"1");
        assert!(line.stands(), "the dialog is gone");

        let mut line = typed(&[b"And the "]);
        status(&mut line, true);
        line.typed(b"1");
        status(&mut line, false);
        assert!(line.stands(), "the line was begun before the dialog");
    }

    #[test]
    fn an_answer_to_antigravitys_question_leaves_no_line() {
        let answers: [&[&[u8]]; 4] = [
            &[b"2"],
            &[b"\x1b[B\r"],
            &[b"3", b"In my own words\r"],
            // Escape leaves the field for own words and goes back to the choices.
            &[b"3", b"\x1b", b"2"],
        ];
        for answer in answers {
            let mut line = Line::default();
            tool(&mut line, "PreToolUse", "ask_question");
            // The status line shows no dialog under a question.
            status(&mut line, false);
            // The end of another tool is not the question's.
            tool(&mut line, "PostToolUse", "read_file");
            for keys in answer {
                line.typed(keys);
            }
            assert!(!line.stands(), "{answer:?}");
            tool(&mut line, "PostToolUse", "ask_question");
            assert!(!line.stands(), "{answer:?}");
        }
    }

    #[test]
    fn text_around_antigravitys_question_is_a_line() {
        let mut line = typed(&[b"And the "]);
        tool(&mut line, "PreToolUse", "ask_question");
        line.typed(b"2");
        tool(&mut line, "PostToolUse", "ask_question");
        assert!(line.stands(), "the line was begun before the question");

        for (event, name) in [("PostToolUse", "ask_question"), ("Stop", "")] {
            let mut line = Line::default();
            tool(&mut line, "PreToolUse", "ask_question");
            // A skipped question reports its end like an answered one.
            line.typed(b"\x1b");
            tool(&mut line, event, name);
            line.typed(b"And the ");
            assert!(line.stands(), "{event} {name}");
        }

        let mut line = Line::default();
        tool(&mut line, "PreToolUse", "ask_question");
        antigravity(&mut line, "statusline", json!({"agent_state": "idle"}));
        line.typed(b"And the ");
        assert!(line.stands(), "the turn was cut");

        let mut line = Line::default();
        tool(&mut line, "PreToolUse", "read_file");
        line.typed(b"2");
        assert!(line.stands(), "another tool asks nothing");
    }

    #[test]
    fn a_begun_line_takes_the_keys_from_a_request_until_it_is_sent() {
        let mut line = typed(&[b"second "]);
        report(&mut line, "PermissionRequest", "");
        line.typed(b"1");
        line.typed(b"third");
        assert!(line.stands());
        line.typed(b"\r");
        report(&mut line, "UserPromptSubmit", "second 1third");
        assert!(!line.stands());
        line.typed(b"1");
        assert!(!line.stands());
    }

    #[test]
    fn a_line_begun_after_the_answer_stands_while_the_command_runs() {
        let mut line = Line::default();
        report(&mut line, "PermissionRequest", "");
        line.typed(b"1");
        line.typed(b"Next");
        assert!(line.stands());
        report(&mut line, "PostToolUse", "");
        report(&mut line, "Stop", "");
        assert!(line.stands());
    }

    #[test]
    fn every_key_over_the_agents_question_is_for_it() {
        let answers: [&[&[u8]]; 4] = [
            &[b"1", b"2"],
            &[b"\x1b[B", b"\r", b"2", b"\r"],
            &[
                b"3",
                b"Neither, take ",
                b"\x1b[200~the 1st\r\x1b[201~",
                b"\r",
            ],
            &[b" ", b"\t", b"1"],
        ];
        for answer in answers {
            for end in ["PostToolUse", "PostToolUseFailure", "Stop", "StopFailure"] {
                let mut line = Line::default();
                question(&mut line, "PermissionRequest");
                for data in answer {
                    line.typed(data);
                }
                assert!(!line.stands(), "{answer:?}");
                question(&mut line, end);
                assert!(!line.stands(), "{answer:?}");
                line.typed(b"1");
                assert!(line.stands(), "{answer:?} {end}");
            }
        }
    }

    #[test]
    fn a_line_begun_before_a_question_stays_one() {
        let mut line = typed(&[b"And the "]);
        question(&mut line, "PermissionRequest");
        line.typed(b"1");
        question(&mut line, "PostToolUse");
        report(&mut line, "Stop", "");
        assert!(line.stands());

        // Sent from under the question, it leaves the keys to it.
        let mut line = typed(&[b"And the "]);
        question(&mut line, "PermissionRequest");
        line.typed(b"tests\r");
        report(&mut line, "UserPromptSubmit", "And the tests");
        line.typed(b"1");
        line.typed(b"2");
        assert!(!line.stands());
    }

    #[test]
    fn a_question_that_closed_without_its_report_takes_no_line() {
        // Escape, in a client that reports no interrupt.
        let mut line = Line::default();
        question(&mut line, "PermissionRequest");
        line.typed(b"\x1b");
        assert!(!line.stands());
        line.typed(b"And the ");
        assert!(line.stands());

        // A report too long to name its tool.
        let mut line = Line::default();
        question(&mut line, "PermissionRequest");
        reported(&mut line, "PostToolUse", json!({}), true);
        line.typed(b"And the ");
        assert!(line.stands());

        // The end of another tool leaves the question open.
        let mut line = Line::default();
        question(&mut line, "PermissionRequest");
        reported(
            &mut line,
            "PostToolUse",
            json!({"tool_name": "Read"}),
            false,
        );
        line.typed(b"2");
        assert!(!line.stands());
    }
}
