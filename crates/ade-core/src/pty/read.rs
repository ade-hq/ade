use std::sync::Mutex;

use crate::{
    store::Store,
    supervisor::Service,
    wire::{
        control::{ControlScreen, ReadArgs, ReadResult},
        terminals::State,
    },
};

use super::{Manager, Result, ensure_open, links::bare, terminal};

const TEXT_LIMIT: usize = 256 * 1024;

impl Manager {
    pub(crate) fn read(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        args: &ReadArgs,
        agents: bool,
        accounts: bool,
        window_close: bool,
    ) -> Result<ReadResult> {
        let store = store.lock().expect("store poisoned");
        let row = terminal(&store, &args.terminal_id)?;
        ensure_open(&row)?;
        let mut terminal = self.load_view(service, &store, row)?;
        terminal.filter_features(agents, accounts, window_close);
        let (seq, screen, lines, truncated) = if let Some(session) = self
            .get(&args.terminal_id)
            .filter(|_| terminal.state != State::Lost)
        {
            let mut streams = session.lock_streams();
            self.render(service, &session, &mut streams);
            let (screen, lines, truncated) =
                streams.screen.plain_lines(args.lines.unwrap_or(100).into());
            let seq = streams.screen.cut();
            terminal.seq_head = session.ring.head();
            (seq, screen, lines, truncated)
        } else {
            (0, ControlScreen::Normal, Vec::new(), false)
        };
        Ok(ReadResult {
            terminal,
            seq,
            screen,
            lines,
            truncated,
        })
    }
}

pub(super) fn plain_lines(
    screen: &mut vt100::Screen,
    limit: usize,
) -> (ControlScreen, Vec<String>, bool) {
    newest_lines(screen, limit, usize::MAX)
}

/// The same, from no more than the newest `history` rows of the history.
pub(super) fn newest_lines(
    screen: &mut vt100::Screen,
    limit: usize,
    history: usize,
) -> (ControlScreen, Vec<String>, bool) {
    let alternate = screen.alternate_screen();
    let kind = if alternate {
        ControlScreen::Alternate
    } else {
        ControlScreen::Normal
    };
    let (height, width) = screen.size();
    let history = if alternate {
        0
    } else {
        screen.scrollback_len().min(history)
    };
    let height = usize::from(height.get());
    let mut tail = Tail {
        lines: Vec::new(),
        bytes: 0,
        limit,
        truncated: false,
    };
    tail.push_rows(screen.rows(0, width.get()).map(bare));
    let mut newer = 0;
    while newer < history && tail.lines.len() < limit && !tail.truncated {
        let count = (history - newer).min(height);
        screen.set_scrollback(newer + count);
        tail.push_rows(screen.rows(0, width.get()).take(count).map(bare));
        newer += count;
    }
    screen.set_scrollback(0);
    tail.lines.reverse();
    (kind, tail.lines, tail.truncated)
}

struct Tail {
    // Accumulate newest first so the oldest text is the first to go at the cap.
    lines: Vec<String>,
    bytes: usize,
    limit: usize,
    truncated: bool,
}

impl Tail {
    fn push_rows(&mut self, rows: impl Iterator<Item = String>) {
        let rows: Vec<_> = rows.collect();
        for line in rows.into_iter().rev() {
            if self.lines.len() == self.limit {
                break;
            }
            if self.lines.is_empty() && line.trim_end().is_empty() {
                continue;
            }
            let bytes = line.len() + usize::from(!self.lines.is_empty());
            if self.bytes + bytes > TEXT_LIMIT {
                self.truncated = true;
                break;
            }
            self.bytes += bytes;
            self.lines.push(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;

    fn parser(height: u16, width: u16) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(height).unwrap(),
            NonZeroU16::new(width).unwrap(),
            10_000,
        )
    }

    #[test]
    fn last_rows_span_history_and_normal_screen() {
        let mut parser = parser(3, 20);
        parser.process(b"old\r\nfirst\r\n\r\n\x1b[31mnewest\x1b[0m\r\n");
        assert_eq!(
            plain_lines(parser.screen_mut(), 3),
            (
                ControlScreen::Normal,
                vec!["first".into(), "".into(), "newest".into()],
                false
            )
        );
        assert_eq!(parser.screen().scrollback(), 0);
    }

    #[test]
    fn alternate_screen_does_not_return_normal_history() {
        let mut parser = parser(2, 20);
        parser.process(b"normal history\r\nscroll\r\n\x1b[?1049h\x1b[Halternate\r\n");
        assert_eq!(
            plain_lines(parser.screen_mut(), 100),
            (ControlScreen::Alternate, vec!["alternate".into()], false)
        );
    }

    /// The terminal view's tests hold the tab to the same line.
    #[test]
    fn a_wide_sign_takes_two_cells() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/terminal/wide-sign.json"))
                .unwrap();
        let mut parser = parser(3, 20);
        parser.process(fixture["output"].as_str().unwrap().as_bytes());
        assert_eq!(
            plain_lines(parser.screen_mut(), 100).1,
            [fixture["line"].as_str().unwrap()]
        );
    }

    #[test]
    fn wide_screen_keeps_newest_complete_rows_below_the_byte_cap() {
        let mut parser = parser(12, 500);
        let line = "é".repeat(499);
        let history = format!("{line}\r\n").repeat(400);
        parser.process(format!("{history}last").as_bytes());
        let (_, lines, truncated) = plain_lines(parser.screen_mut(), 2000);
        let bytes = lines.join("\n").len();
        assert!(truncated);
        assert!((TEXT_LIMIT - line.len() - 1..=TEXT_LIMIT).contains(&bytes));
        assert_eq!(lines.last().map(String::as_str), Some("last"));
        assert_eq!(lines.first().map(String::as_str), Some(line.as_str()));
    }
}
