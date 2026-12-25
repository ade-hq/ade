//! Headless terminal state, updated only from live PTY output.

use std::{borrow::Cow, collections::VecDeque, fmt::Write as _, num::NonZeroU16};

use unicode_width::UnicodeWidthChar as _;

use super::links::{self, Links};
use crate::wire::common::Size;

/// Lines of terminal history of a terminal without a project, and the default
/// of a project's setting (core-ipc 5.1, 24.1).
pub const DEFAULT_HISTORY: usize = 1_000;

/// The most lines of terminal history a project can set: every terminal's
/// history stays in the core's memory (core-ipc 24.1, ADE-193).
pub const MAX_HISTORY: usize = 10_000;

#[derive(Default)]
pub struct Callbacks {
    replies: VecDeque<Vec<u8>>,
    title: Option<String>,
    /// Mode 2026, synchronized output. The views draw by it; the emulator
    /// only keeps it for the answer to the question below.
    synchronized: bool,
    codex_hook_review: Option<bool>,
    /// Rows the history has dropped at its start.
    dropped: usize,
}

impl vt100::Callbacks for Callbacks {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        self.dropped += usize::from(!alternate_screen);
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).chars().take(200).collect());
    }

    // Codex marks its startup dialogs for the terminal with OSC 7501, apart from what it draws.
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"7501", record] = params else { return };
        let fields = || record.split(|byte| *byte == b':');
        if !fields().any(|field| field == b"id=startup/hooks") {
            return;
        }
        if fields().any(|field| field == b"state=blocked") {
            self.codex_hook_review = Some(true);
        } else if fields().any(|field| field == b"state=clear") {
            self.codex_hook_review = Some(false);
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        intermediate: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        let response = match (prefix, intermediate, params, command) {
            (None, None, [[5]], 'n') => b"\x1b[0n".to_vec(),
            (None, None, [[6]], 'n') => {
                let (row, col) = screen.cursor_position();
                format!("\x1b[{};{}R", row + 1, col + 1).into_bytes()
            }
            (None, None, [[]] | [[0]] | [], 'c') => b"\x1b[?1;2c".to_vec(),
            (Some(b'>'), None, [[]] | [[0]] | [], 'c') => b"\x1b[>0;0;0c".to_vec(),
            // DECRQM: 1 is set and 2 is reset, and both say the mode is known.
            (Some(b'?'), Some(b'$'), [[2026]], 'p') => {
                let state = if self.synchronized { 1 } else { 2 };
                format!("\x1b[?2026;{state}$y").into_bytes()
            }
            (Some(b'?'), None, modes, 'h' | 'l') => {
                if modes.iter().any(|mode| *mode == [2026]) {
                    self.synchronized = command == 'h';
                }
                return;
            }
            _ => return,
        };
        self.replies.push_back(response);
    }
}

pub struct Screen {
    pub parser: vt100::Parser<Callbacks>,
    /// Lines of terminal history: what the emulator keeps, the most a
    /// snapshot carries and what a view keeps (core-ipc 5.1, ADE-39).
    history: usize,
    /// Rows that had left the screen when it last got wider. Rows after them
    /// are not stored narrower than the screen.
    narrower: usize,
    scan: u64,
    cut: u64,
    boundary: Boundary,
    pending: Vec<u8>,
    /// The number in the sequence that is being read.
    parameter: u8,
    /// The character that is being read, unless it is one byte.
    sign: Vec<u8>,
    links: Links,
}

impl Screen {
    pub fn new(size: Size, history: usize) -> Self {
        let (rows, cols) = dimensions(size);
        Self {
            parser: vt100::Parser::new_with_callbacks(rows, cols, history, Callbacks::default()),
            history,
            narrower: 0,
            scan: 0,
            cut: 0,
            boundary: Boundary::Ground,
            pending: Vec::new(),
            parameter: 0,
            sign: Vec::new(),
            links: Links::default(),
        }
    }

    pub fn history(&self) -> usize {
        self.history
    }

    pub fn scan(&self) -> u64 {
        self.scan
    }

    pub fn cut(&self) -> u64 {
        self.cut
    }

    pub fn new_generation(&mut self, seq: u64, size: Size) {
        *self = Self::new(size, self.history);
        self.scan = seq;
        self.cut = seq;
    }

    pub fn resize(&mut self, size: Size) {
        let (_, cols) = self.parser.screen().size();
        super::reflow::resize(&mut self.parser, size);
        if size.cols > cols.get() {
            self.narrower = self.left();
        }
    }

    pub fn render(&mut self, base: u64, head: u64, bytes: &[u8], size: Size) -> bool {
        let overrun = self.cut < base;
        if overrun {
            self.new_generation(base, size);
        }
        let mut end = 0;
        let mut done = 0;
        // The last character has no mark of its link yet. It gets one when the
        // characters that join it are through.
        let mut unmarked = false;
        // Where a row can be full at the earliest, if only text comes after
        // `seen`: no character takes more cells than bytes. Only a wide
        // character asks for it, so that other output pays nothing.
        let (mut near, mut seen) = (0, 0);
        for (index, &byte) in bytes.iter().enumerate() {
            // Most of the output is text without a link, which changes nothing
            // here.
            if self.boundary == Boundary::Ground
                && matches!(byte, b' '..=b'~')
                && self.links.mark().is_empty()
            {
                end = index + 1;
                continue;
            }
            let before = self.boundary;
            self.boundary = before.advance(byte);
            if self.boundary == Boundary::Ground {
                end = index + 1;
            }
            let sign = self.read_sign(before, byte);
            match sign {
                Some(sign) if links::is_mark(sign) => {
                    self.pending.extend_from_slice(&bytes[done..=index]);
                    self.pending.truncate(self.pending.len() - sign.len_utf8());
                    done = index + 1;
                }
                Some(sign) if !self.links.mark().is_empty() && sign.width() > Some(0) => {
                    if unmarked {
                        let start = index + 1 - sign.len_utf8();
                        self.mark(&bytes[done..start]);
                        done = start;
                    }
                    unmarked = true;
                }
                None if unmarked
                    && matches!(self.boundary, Boundary::Ground | Boundary::Escape) =>
                {
                    self.mark(&bytes[done..index]);
                    done = index;
                    unmarked = false;
                }
                _ => {}
            }
            if let Some(sign) = sign
                && links::is_wide(sign)
            {
                let length = sign.len_utf8();
                // Whatever moves the cursor has a control character in it.
                let has_room = near > 0
                    && index + 1 < near + length
                    && bytes[seen..index + 1 - length]
                        .iter()
                        .all(|byte| *byte >= b' ');
                if has_room {
                    near += length - 2;
                } else {
                    self.pending.extend_from_slice(&bytes[done..=index]);
                    done = index + 1;
                    near = index + self.make_room(length);
                }
                seen = index + 1;
            }
            match (before, byte) {
                (Boundary::Escape, b'[') => self.parameter = 0,
                (Boundary::Escape | Boundary::String { escaped: true, .. }, b']') => {
                    self.links.start_sequence();
                }
                // A reset closes an open link too.
                (Boundary::Escape | Boundary::String { escaped: true, .. }, b'c') => {
                    self.links.close();
                }
                (OSC, 0x07 | 0x1b) => self.links.end_sequence(),
                (OSC, _) => self.links.push(byte),
                (Boundary::Csi, b'0'..=b'9') => {
                    self.parameter = self
                        .parameter
                        .saturating_mul(10)
                        .saturating_add(byte - b'0');
                }
                (Boundary::Ground, b'\n' | 0x0b | 0x0c) => {
                    self.feed(&bytes[done..index]);
                    done = index;
                    self.end_line(0);
                }
                (Boundary::Csi, b'J' | b'K') => {
                    self.feed(&bytes[done..end]);
                    done = end;
                    let column = self.parser.screen().cursor_position().1;
                    if self.parameter == 0 && column == 0 || self.parameter == 2 && byte == b'K' {
                        self.end_line(1);
                    }
                }
                _ => {}
            }
        }
        if unmarked {
            self.mark(&bytes[done..end]);
            done = end;
        }
        if end != 0 {
            self.feed(&bytes[done..end]);
            self.cut = self.scan + end as u64;
        }
        self.pending.extend_from_slice(&bytes[end..]);
        self.scan = head;
        // With an overwritten partial sequence, resume from the first retained
        // byte. A snapshot is taken only when the new parser is back in ground.
        overrun
    }

    /// The character of the text that ends with this byte.
    fn read_sign(&mut self, before: Boundary, byte: u8) -> Option<char> {
        if byte >= 0xc0 {
            self.sign.clear();
        }
        match (before, self.boundary) {
            (Boundary::Ground | Boundary::Utf8(_), Boundary::Ground) if byte.is_ascii() => {
                Some(char::from(byte)).filter(|sign| !sign.is_control())
            }
            (Boundary::Utf8(_), Boundary::Ground) => {
                self.sign.push(byte);
                std::str::from_utf8(&self.sign).ok()?.chars().next()
            }
            (_, Boundary::Utf8(_)) => {
                self.sign.push(byte);
                None
            }
            _ => None,
        }
    }

    /// Puts a gap into the last column if the wide character of `length` bytes
    /// that is held back last has no room there: see `links::GAP`. xterm empties
    /// that column too. Gives the cells that are free behind the character.
    fn make_room(&mut self, length: usize) -> usize {
        let start = self.pending.len() - length;
        self.parser.process(&self.pending[..start]);
        self.pending.drain(..start);
        let screen = self.parser.screen();
        let cols = screen.size().1.get();
        let mut column = screen.cursor_position().1;
        if column > 0 && column + 1 == cols {
            self.parser.process(links::GAP.as_bytes());
        }
        if column + 2 > cols {
            column = 0;
        }
        usize::from(cols.saturating_sub(column + 2))
    }

    /// Holds text back for the emulator and marks the end of it as a link.
    fn mark(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        self.pending.extend_from_slice(self.links.mark().as_bytes());
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(&self.pending);
        self.pending.clear();
        self.parser.process(bytes);
    }

    /// Ends a line in the row `above` the cursor, or in its own, so that the
    /// row below starts another.
    ///
    /// vt100 keeps the mark of a wrap with the upper row and leaves it there
    /// when a program that draws in place moves up and writes other lines.
    /// xterm takes it off at a line feed into the lower row and when that row
    /// is erased from its start.
    fn end_line(&mut self, above: u16) {
        let screen = self.parser.screen();
        let (at, column) = screen.cursor_position();
        let (_, cols) = screen.size();
        let Some(row) = at.checked_sub(above).filter(|&row| {
            // A full-screen program's lines never wrap again.
            screen.row_wrapped(row) && !screen.alternate_screen()
        }) else {
            return;
        };
        let mut text = String::new();
        // Deleting characters behind the last column takes only the mark. The
        // cursor gets there by writing the last character once more.
        if above > 0 || column < cols.get() {
            let last = cols.get() - 1;
            let wide = screen
                .cell(row, last)
                .is_some_and(vt100::Cell::is_wide_continuation);
            let last = last - u16::from(wide);
            write!(text, "\x1b[{}d\x1b[{}G\x1b[m", row + 1, last + 1)
                .expect("writing to a String cannot fail");
            if let Some(cell) = screen.cell(row, last) {
                Style::of(cell).follow(&mut Style::default(), &mut text);
                text.push_str(cell.contents());
            }
            write!(
                text,
                "\x1b[P\x1b[{}d\x1b[{}G{}",
                at + 1,
                column + 1,
                screen.attributes_formatted()
            )
            .expect("writing to a String cannot fail");
        } else {
            text.push_str("\x1b[P");
        }
        self.parser.process(text.as_bytes());
    }

    pub fn take_replies(&mut self) -> VecDeque<Vec<u8>> {
        std::mem::take(&mut self.parser.callbacks_mut().replies)
    }

    pub fn title(&self) -> Option<&str> {
        self.parser.callbacks().title.as_deref()
    }

    /// Whether Codex's startup question about hooks is open, once Codex has said so.
    pub fn codex_hook_review(&self) -> Option<bool> {
        self.parser.callbacks().codex_hook_review
    }

    pub fn plain_lines(
        &mut self,
        lines: usize,
    ) -> (crate::wire::control::ControlScreen, Vec<String>, bool) {
        let wide = self.left().saturating_sub(self.narrower);
        let screen = self.parser.screen_mut();
        let whole = screen.alternate_screen() || wide >= screen.scrollback_len();
        let read = super::read::newest_lines(screen, lines, wide);
        if whole || read.1.len() == lines || read.2 {
            return read;
        }
        // Looking at rows from a narrower time drops their wrap marks, so
        // older rows are read from a copy: see `HistoryRow`.
        super::read::plain_lines(&mut screen.clone(), lines)
    }

    /// Rows that have left the screen, those the history dropped included.
    fn left(&self) -> usize {
        self.parser.callbacks().dropped + self.parser.screen().scrollback_len()
    }

    pub fn snapshot(&self, lines: usize, limit: usize) -> Vec<u8> {
        if self.cut == 0 {
            return Vec::new();
        }
        let active = self.parser.screen();
        let (rows, cols) = active.size();
        let active_state = active.state_formatted();
        // The normal screen, whose history a snapshot carries. It is a copy,
        // for the reason given at `HistoryRow`.
        let mut normal = vt100::Parser::new(rows, cols, 0);
        *normal.screen_mut() = active.clone();
        normal.process(b"\x1b[?47l");
        let drawn = if active.alternate_screen() {
            format!(
                "{}\x1b[?1049h{active_state}",
                normal.screen().contents_formatted()
            )
        } else {
            active_state
        };
        let drawn = links::draw_gaps(drawn);
        let linked = self.links.write(&drawn, limit).map(|drawn| {
            let mut linked = drawn.into_owned();
            self.links.write_open(&mut linked);
            linked
        });
        let linked = linked.filter(|linked| linked.len() <= limit);
        let plain_viewport = linked.is_none();
        // vt100 parts the rows by line feeds alone, after which a terminal goes on
        // in the same column.
        let mut viewport =
            linked.unwrap_or_else(|| links::bare(active.contents()).replace('\n', "\r\n"));
        if viewport.len() > limit {
            // Extremely dense styled screens can exceed the wire limit even
            // without history. Keep the newest complete UTF-8 text that fits.
            let start = viewport.ceil_char_boundary(viewport.len() - limit);
            return viewport.as_bytes()[start..].to_vec();
        }

        // Start at home on the reset client. The trailing line feeds push
        // the last history row out of view before restoring the viewport.
        let home = if plain_viewport { HOME } else { "" };
        let flush = usize::from(rows.get() - 1);
        let mut budget =
            (limit - viewport.len()).saturating_sub(flush + home.len() + CONTINUED_WIDE.len());
        // Whether the row below the one that is read starts with a wide
        // character.
        let starts_wide = |screen: &vt100::Screen, row| {
            let first = screen.cell(row, 0);
            first.is_some_and(vt100::Cell::is_wide)
        };
        let mut wide_below = starts_wide(normal.screen(), 0);
        let history = normal.screen_mut();
        history.set_size(rows, NonZeroU16::MIN);
        // From the newest row on, of which the first ones have their looks.
        let mut output: Vec<HistoryRow> = Vec::new();
        let mut styled = 0;
        let mut remaining = lines.min(history.scrollback_len());
        let mut newest_offset = 0;
        'history: while remaining > 0 {
            let count = remaining.min(usize::from(rows.get()));
            history.set_scrollback(newest_offset + count);
            for index in (0..rows.get()).take(count).rev() {
                let mut row = HistoryRow::read(history, index, cols.get(), wide_below);
                wide_below = starts_wide(history, index);
                // After the first row without looks no older one has them.
                let fits = styled == output.len()
                    && match self.links.write(&row.text, budget) {
                        Some(Cow::Owned(text)) => {
                            row.text = text;
                            true
                        }
                        Some(Cow::Borrowed(_)) => true,
                        None => false,
                    }
                    && row.length() <= budget;
                if fits {
                    styled += 1;
                } else {
                    // Older rows come as plain text, and the oldest looks give
                    // way to them down to the newest rows.
                    if output.len() < STYLED_ROWS {
                        break 'history;
                    }
                    row.strip();
                    while row.length() > budget && styled > STYLED_ROWS {
                        styled -= 1;
                        budget += output[styled].length();
                        output[styled].strip();
                        budget -= output[styled].length();
                    }
                    if row.length() > budget {
                        break 'history;
                    }
                }
                budget -= row.length();
                output.push(row);
            }
            remaining -= count;
            newest_offset += count;
        }
        if output.is_empty() {
            return viewport.into_bytes();
        }

        // The newest line can go on in the first row of the viewport. That row
        // then has to follow by a wrap, which holds only when the rows fill
        // the width the client has now.
        let continued = output.first().is_some_and(|row| row.wrapped)
            && output
                .iter()
                .take_while(|row| row.wrapped)
                .all(|row| row.cells == usize::from(cols.get()));
        let mut bytes = Vec::with_capacity(limit - budget);
        let mut background = false;
        for (newer, row) in output.iter().enumerate().rev() {
            bytes.extend_from_slice(row.text.as_bytes());
            background |= row.background;
            if row.wrapped && newer > 0 {
                if row.narrow {
                    bytes.extend_from_slice(CONTINUED_WIDE.as_bytes());
                }
                continue;
            }
            let end = if row.wrapped && continued {
                if row.gap { CONTINUED_WIDE } else { CONTINUED }
            } else if background && !row.filled {
                LINE_END
            } else {
                "\r\n"
            };
            bytes.extend_from_slice(end.as_bytes());
            background = false;
        }
        bytes.resize(bytes.len() + flush, b'\n');
        bytes.extend_from_slice(home.as_bytes());
        if continued {
            // Clearing the screen would also clear the mark of that wrap, and
            // the line feeds have left the screen empty.
            viewport = viewport.replacen(CLEAR, HOME, 1);
        }
        bytes.extend_from_slice(viewport.as_bytes());
        bytes
    }
}

const HOME: &str = "\x1b[H";
/// How vt100 starts the contents of a screen.
const CLEAR: &str = "\x1b[H\x1b[J";
/// Wraps to the next row and leaves it empty, with the cursor at its start.
pub const CONTINUED: &str = " \x08\x1b[X";
/// The same from the last column, which stays empty: only a wide character
/// wraps there.
pub const CONTINUED_WIDE: &str = "\u{4e00}\x08\x08\x1b[2X";
/// The newest rows of the history that keep their looks in a snapshot even when
/// older rows have no room for that.
const STYLED_ROWS: usize = 1_000;
/// Ends a line that has a background: a terminal that wraps in a background
/// fills the whole new row with it, so the rest of the last row is cleared.
const LINE_END: &str = "\x1b[K\r\n";

/// A row of history as the text that draws it. It starts and ends in the
/// default style, so no row depends on another and nothing reaches the
/// viewport.
///
/// vt100 0.18.1 reads history only through its scrolled view, and scrolling
/// there widens each stored row to the width of the screen and drops the wrap
/// mark of every row it widens. So the history is read from a copy, one column
/// wide. `Screen::cell` gives a stored row to its end at any width, while
/// `rows` stops at the width asked for and `rows_formatted` moves the cursor
/// over empty cells, which a narrower client cannot follow.
struct HistoryRow {
    text: String,
    /// The width of the row as it is stored.
    cells: usize,
    /// The line goes on in the next row.
    wrapped: bool,
    /// It does so with a wide character that had no room in the last column.
    /// The text ends before that column.
    gap: bool,
    /// The next row starts with a narrow character, which would not wrap.
    narrow: bool,
    background: bool,
    /// The row ends in a background that runs to the edge of the screen.
    filled: bool,
}

impl HistoryRow {
    fn read(screen: &vt100::Screen, index: u16, cols: u16, wide_below: bool) -> Self {
        let mut row = Self {
            text: String::new(),
            cells: 0,
            wrapped: screen.row_wrapped(index),
            gap: false,
            narrow: false,
            background: false,
            filled: false,
        };
        let mut style = Style::default();
        // Cells without text wait here until something follows them.
        let mut blank = (Style::default(), 0);
        let mut wide = false;
        let mut cells = (0..=u16::MAX)
            .map_while(|column| screen.cell(index, column))
            .peekable();
        while let Some(cell) = cells.next() {
            row.cells += 1;
            // The second half of a wide character has no text of its own.
            if std::mem::replace(&mut wide, cell.is_wide()) {
                wide = false;
                continue;
            }
            let look = Style::of(cell);
            row.background |= look.background != vt100::Color::Default;
            let mut text = cell.contents();
            if text == links::GAP {
                let wraps = row.wrapped && cells.peek().is_none();
                if wraps {
                    row.push_blank(&mut style, blank);
                    blank = (Style::default(), 0);
                    row.gap = true;
                    row.narrow = !wide_below;
                    continue;
                }
                text = "";
            }
            if text.is_empty() && look == blank.0 {
                blank.1 += 1;
                continue;
            }
            row.push_blank(&mut style, blank);
            if !text.is_empty() {
                look.follow(&mut style, &mut row.text);
                row.text.push_str(text);
                blank = (Style::default(), 0);
            } else {
                blank = (look, 1);
            }
        }
        if blank.1 > 0 && blank.0 != Style::default() {
            // Up to the edge of the screen it was erased, not written: it
            // fills a row of any width.
            row.filled = row.cells >= usize::from(cols);
            if row.filled {
                blank.0.follow(&mut style, &mut row.text);
                row.text.push_str("\x1b[K");
            } else {
                row.push_blank(&mut style, blank);
            }
        }
        Style::default().follow(&mut style, &mut row.text);
        row
    }

    /// What the row takes in a snapshot at most.
    fn length(&self) -> usize {
        let end = if self.background { LINE_END } else { "\r\n" };
        let hold = if self.narrow { CONTINUED_WIDE.len() } else { 0 };
        self.text.len() + end.len() + hold
    }

    /// Leaves only the text.
    fn strip(&mut self) {
        self.text = links::bare(plain(&self.text));
        if !self.wrapped {
            self.text.truncate(self.text.trim_end().len());
        }
        self.background = false;
        self.filled = false;
    }

    fn push_blank(&mut self, style: &mut Style, (look, cells): (Style, usize)) {
        if cells > 0 {
            look.follow(style, &mut self.text);
            self.text.extend(std::iter::repeat_n(' ', cells));
        }
    }
}

/// Everything vt100 keeps of how a cell looks.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    foreground: vt100::Color,
    background: vt100::Color,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl Style {
    pub fn of(cell: &vt100::Cell) -> Self {
        Self {
            foreground: cell.fgcolor(),
            background: cell.bgcolor(),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        }
    }

    /// Writes what changes from `last`, the style the text is in so far.
    pub fn follow(self, last: &mut Self, text: &mut String) {
        let from = std::mem::replace(last, self);
        if self == from {
            return;
        }
        if self == Self::default() {
            text.push_str("\x1b[m");
            return;
        }
        text.push_str("\x1b[");
        if self.foreground != from.foreground {
            push_color(text, self.foreground, 30);
        }
        if self.background != from.background {
            push_color(text, self.background, 40);
        }
        if (self.bold, self.dim) != (from.bold, from.dim) {
            // A terminal keeps bold and dim apart, and one code ends both.
            if from.bold || from.dim {
                text.push_str("22;");
            }
            if self.bold {
                text.push_str("1;");
            }
            if self.dim {
                text.push_str("2;");
            }
        }
        for (on, was, set, unset) in [
            (self.italic, from.italic, "3;", "23;"),
            (self.underline, from.underline, "4;", "24;"),
            (self.inverse, from.inverse, "7;", "27;"),
        ] {
            if on != was {
                text.push_str(if on { set } else { unset });
            }
        }
        text.pop();
        text.push('m');
    }
}

/// Writes the code of a colour; `base` is 30 for text and 40 for background.
fn push_color(text: &mut String, color: vt100::Color, base: u8) {
    match color {
        vt100::Color::Default => write!(text, "{};", base + 9),
        vt100::Color::Idx(index @ 0..=7) => write!(text, "{};", base + index),
        vt100::Color::Idx(index @ 8..=15) => write!(text, "{};", base + 52 + index),
        vt100::Color::Idx(index) => write!(text, "{};5;{index};", base + 8),
        vt100::Color::Rgb(red, green, blue) => {
            write!(text, "{};2;{red};{green};{blue};", base + 8)
        }
    }
    .expect("writing to a String cannot fail");
}

fn dimensions(size: Size) -> (NonZeroU16, NonZeroU16) {
    (
        NonZeroU16::new(size.rows).expect("validated PTY rows"),
        NonZeroU16::new(size.cols).expect("validated PTY columns"),
    )
}

// Track only whether a byte is a legal snapshot cut. vt100 still interprets
// every complete sequence, including queries, modes and character widths.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Ground,
    Utf8(u8),
    Escape,
    Intermediate,
    Csi,
    String { osc: bool, escaped: bool },
}

/// In a sequence such as a title or a link.
const OSC: Boundary = Boundary::String {
    osc: true,
    escaped: false,
};

impl Boundary {
    pub fn advance(self, byte: u8) -> Self {
        use Boundary::*;
        if let Utf8(left) = self {
            return if (0x80..=0xbf).contains(&byte) {
                if left == 1 { Ground } else { Utf8(left - 1) }
            } else {
                Ground.advance(byte)
            };
        }
        match (self, byte) {
            (_, 0x18 | 0x1a) => Ground,
            (String { escaped: true, .. }, b'\\') | (String { osc: true, .. }, 7) => Ground,
            (String { osc, .. }, 0x1b) => String { osc, escaped: true },
            (
                String {
                    escaped: false,
                    osc,
                },
                _,
            ) => String {
                osc,
                escaped: false,
            },
            (_, 0x1b) => Escape,
            (Ground, 0xc2..=0xdf) => Utf8(1),
            (Ground, 0xe0..=0xef) => Utf8(2),
            (Ground, 0xf0..=0xf4) => Utf8(3),
            (Escape, b'[') => Csi,
            (Escape, b']') => String {
                osc: true,
                escaped: false,
            },
            (Escape, b'P' | b'X' | b'^' | b'_') => String {
                osc: false,
                escaped: false,
            },
            (Escape | Intermediate, 0x20..=0x2f) => Intermediate,
            (Escape | Intermediate, 0x30..=0x7e) | (Csi, 0x40..=0x7e) => Ground,
            (String { escaped: true, .. }, _) => Escape.advance(byte),
            (state, _) => state,
        }
    }
}

/// What is drawn, without the sequences.
pub fn plain(drawn: &str) -> String {
    let mut boundary = Boundary::Ground;
    drawn
        .chars()
        .filter(|sign| {
            let before = boundary;
            let mut bytes = [0; 4];
            for byte in sign.encode_utf8(&mut bytes).bytes() {
                boundary = boundary.advance(byte);
            }
            before == Boundary::Ground && !sign.is_control()
        })
        .collect()
}
