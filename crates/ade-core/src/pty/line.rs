//! Whether an unsent line stands in an agent's input (control.md 7.1), told from the bytes a
//! person typed and from the client's reports. Where these leave a doubt, a line stands.

use crate::{agents::client_began, wire::agents::ReportArgs};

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
    /// Inside a bracketed paste, with this many bytes of its end seen. A long paste comes in
    /// several writes.
    paste: Option<usize>,
    /// The last byte was a backslash, which makes Enter a line break.
    backslash: bool,
}

enum Key {
    Text,
    Digit,
    Enter,
    Escape,
    /// Changes nothing in the line, or only takes from it.
    Silent,
}

impl Line {
    pub fn stands(&self) -> bool {
        self.text || self.sent
    }

    pub fn typed(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let (key, length) = self.key(data);
            self.backslash = data[0] == b'\\';
            data = &data[length..];
            let answers = self.requests > 0 && !self.text;
            match key {
                Key::Digit | Key::Enter | Key::Escape if answers => self.requests -= 1,
                Key::Text | Key::Digit => self.text = true,
                Key::Enter => self.sent |= std::mem::take(&mut self.text),
                Key::Escape | Key::Silent => {}
            }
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
            (b"", b'M') => (Key::Silent, (length + 3).min(rest.len() + 2)),
            (_, b'u') => (Key::Text, length),
            (code, b'~') if code.starts_with(b"27;") => (Key::Text, length),
            _ => (Key::Silent, length),
        }
    }

    /// A report of the generation's own session. A cut one keeps only its name.
    pub fn report(&mut self, report: &ReportArgs) {
        match report.event.as_deref() {
            Some("PermissionRequest") => self.requests += 1,
            // The person's own prompt, reported at its Enter, a queued one too. The client's
            // notice took nothing from the line.
            Some("UserPromptSubmit" | "PreInvocation") if !client_began(report) => {
                self.sent = false;
            }
            // `/clear` and `/compact` went out and reported no prompt.
            Some("SessionStart") => self.sent = false,
            // No request outlives its turn.
            Some("Stop" | "StopFailure" | "Interrupt") => self.requests = 0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::wire::agents::AdapterReportSource;

    const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

    fn report(line: &mut Line, event: &str, prompt: &str) {
        line.report(&ReportArgs {
            terminal_id: "fixture".into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload: crate::ipc::object(json!({"prompt": prompt})),
            truncated: false,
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
}
