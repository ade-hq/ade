//! A copy of the core's plain read without its request, for a probe that does not merge.

use super::links::bare;
use crate::wire::control::ControlScreen;

const TEXT_LIMIT: usize = 256 * 1024;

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
