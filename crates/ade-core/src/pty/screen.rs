//! Headless terminal state, updated only from live PTY output.

use std::{
    borrow::Cow,
    collections::{HashSet, VecDeque},
    fmt::{self, Write as _},
    num::NonZeroU16,
};

use unicode_width::UnicodeWidthChar as _;

use super::{
    links::{self, Links},
    tabs::{TabStops, default_tab_chunk},
};
use crate::wire::common::Size;

/// Lines of terminal history of a terminal without a project, and the default
/// of a project's setting (core-ipc 5.1, 24.1).
pub(crate) const DEFAULT_HISTORY: usize = 1_000;

/// The most lines of terminal history a project can set: every terminal's
/// history stays in the core's memory (core-ipc 24.1, ADE-193).
pub(crate) const MAX_HISTORY: usize = 10_000;

const MAX_UNKNOWN_COMMANDS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum UnknownCommand {
    Escape(Option<u8>, Option<u8>, u8),
    Csi(Option<u8>, Option<u8>, char),
    Mode {
        private: bool,
        number: u16,
        action: char,
    },
    Osc(u16),
    Control(u8),
}

impl fmt::Display for UnknownCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (family, first, second, final_byte) = match *self {
            Self::Escape(first, second, byte) => ("ESC", first, second, char::from(byte)),
            Self::Csi(first, second, final_byte) => ("CSI", first, second, final_byte),
            Self::Mode {
                private,
                number,
                action,
            } => {
                let prefix = if private { "?" } else { "" };
                return write!(f, "CSI {prefix}{number}{action}");
            }
            Self::Osc(id) => return write!(f, "OSC {id}"),
            Self::Control(byte) => return write!(f, "C1 {byte:02X}"),
        };
        write!(f, "{family} ")?;
        for byte in [first, second].into_iter().flatten() {
            f.write_char(char::from(byte))?;
        }
        f.write_char(final_byte)
    }
}

struct Callbacks {
    replies: VecDeque<Vec<u8>>,
    title: Option<String>,
    /// Mode 2026, synchronized output. The views draw by it; the emulator
    /// only keeps it for the answer to the question below.
    synchronized: bool,
    autowrap: bool,
    codex_hook_review: Option<bool>,
    /// Rows the history has dropped at its start.
    dropped: usize,
    /// Normal and alternate buffers have separate tab stops in xterm.
    tabs: [TabStops; 2],
    tab_target: Option<u16>,
    unknown: HashSet<UnknownCommand>,
    unknown_limit_reported: bool,
}

impl Callbacks {
    fn new(cols: u16) -> Self {
        Self {
            replies: VecDeque::new(),
            title: None,
            synchronized: false,
            autowrap: true,
            codex_hook_review: None,
            dropped: 0,
            tabs: [TabStops::new(cols), TabStops::new(cols)],
            tab_target: None,
            unknown: HashSet::new(),
            unknown_limit_reported: false,
        }
    }

    fn warn_once(&mut self, command: UnknownCommand) {
        if self.unknown.len() == MAX_UNKNOWN_COMMANDS {
            if !self.unknown_limit_reported && !self.unknown.contains(&command) {
                self.unknown_limit_reported = true;
                tracing::warn!("too many unhandled terminal commands");
            }
            return;
        }
        if self.unknown.insert(command) {
            tracing::warn!(%command, "unhandled terminal command");
        }
    }
}

impl vt100::Callbacks for Callbacks {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        self.dropped += usize::from(!alternate_screen);
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).chars().take(200).collect());
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            // Links are tracked as the screen stream is read.
            [b"8", ..] => {}
            // Codex marks its startup dialogs for the terminal with OSC 7501.
            [b"7501", record] => {
                let fields = || record.split(|byte| *byte == b':');
                if fields().any(|field| field == b"id=startup/hooks") {
                    if fields().any(|field| field == b"state=blocked") {
                        self.codex_hook_review = Some(true);
                    } else if fields().any(|field| field == b"state=clear") {
                        self.codex_hook_review = Some(false);
                    }
                }
            }
            [selector, ..] if selector.iter().all(u8::is_ascii_digit) => {
                if let Ok(id) = std::str::from_utf8(selector).unwrap_or_default().parse() {
                    self.warn_once(UnknownCommand::Osc(id));
                }
            }
            _ => {}
        }
    }

    fn unhandled_escape(
        &mut self,
        screen: &mut vt100::Screen,
        first: Option<u8>,
        second: Option<u8>,
        byte: u8,
    ) {
        if (first, second, byte) == (None, None, b'H') {
            self.tabs[usize::from(screen.alternate_screen())].set(screen.cursor_position().1);
        } else {
            self.warn_once(UnknownCommand::Escape(first, second, byte));
        }
    }

    fn unhandled_control(&mut self, screen: &mut vt100::Screen, byte: u8) {
        match byte {
            0x88 => {
                self.tabs[usize::from(screen.alternate_screen())].set(screen.cursor_position().1)
            }
            0x80..=0x9f => self.warn_once(UnknownCommand::Control(byte)),
            _ => {}
        }
    }

    fn unhandled_char(&mut self, screen: &mut vt100::Screen, ch: char) {
        if ('\u{80}'..='\u{9f}').contains(&ch) {
            self.unhandled_control(screen, ch as u8);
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
        if (prefix, intermediate) == (None, None) && matches!(command, 'I' | 'Z' | 'g') {
            let value = params
                .first()
                .and_then(|part| part.first())
                .copied()
                .unwrap_or(0);
            let col = screen.cursor_position().1;
            let tabs = &mut self.tabs[usize::from(screen.alternate_screen())];
            match (command, value) {
                ('I' | 'Z', _) => {
                    self.tab_target =
                        tabs.destination(col, screen.size().1.get(), value, command == 'I');
                }
                ('g', 0) => tabs.clear(col),
                ('g', 3) => tabs.clear_all(),
                _ => {}
            }
            return;
        }
        let response = match (prefix, intermediate, params, command) {
            (Some(b'!'), None, _, 'p') => {
                self.autowrap = true;
                self.warn_once(UnknownCommand::Csi(prefix, intermediate, command));
                return;
            }
            (None, None, [[5]], 'n') => b"\x1b[0n".to_vec(),
            (None, None, [[6]], 'n') => {
                let (row, col) = screen.cursor_position();
                format!("\x1b[{};{}R", row + 1, col + 1).into_bytes()
            }
            (None, None, [[]] | [[0]] | [], 'c') => b"\x1b[?1;2c".to_vec(),
            (Some(b'>'), None, [[]] | [[0]] | [], 'c') => b"\x1b[>0;0;0c".to_vec(),
            // DECRQM: 1 is set and 2 is reset, and both say the mode is known.
            (Some(b'?'), Some(b'$'), [[mode @ (7 | 2026)]], 'p') => {
                let enabled = if *mode == 7 {
                    self.autowrap
                } else {
                    self.synchronized
                };
                let state = if enabled { 1 } else { 2 };
                format!("\x1b[?{mode};{state}$y").into_bytes()
            }
            (None | Some(b'?'), None, modes, 'h' | 'l') => {
                let private = prefix.is_some();
                for mode in modes {
                    let [number] = **mode else { continue };
                    match (private, number) {
                        (true, 7) => self.autowrap = command == 'h',
                        (true, 2026) => self.synchronized = command == 'h',
                        (
                            true,
                            1 | 6 | 9 | 25 | 47 | 1000 | 1002 | 1003 | 1005 | 1006 | 1049 | 2004,
                        ) => {}
                        _ => self.warn_once(UnknownCommand::Mode {
                            private,
                            number,
                            action: command,
                        }),
                    }
                }
                return;
            }
            _ => {
                self.warn_once(UnknownCommand::Csi(prefix, intermediate, command));
                return;
            }
        };
        self.replies.push_back(response);
    }
}

pub(super) struct Screen {
    parser: vt100::Parser<Callbacks>,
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
            parser: vt100::Parser::new_with_callbacks(
                rows,
                cols,
                history,
                Callbacks::new(cols.get()),
            ),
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
        let unknown = std::mem::take(&mut self.parser.callbacks_mut().unknown);
        let unknown_limit_reported = self.parser.callbacks().unknown_limit_reported;
        *self = Self::new(size, self.history);
        self.parser.callbacks_mut().unknown = unknown;
        self.parser.callbacks_mut().unknown_limit_reported = unknown_limit_reported;
        self.scan = seq;
        self.cut = seq;
    }

    pub fn resize(&mut self, size: Size) {
        let (rows, cols) = self.parser.screen().size();
        super::reflow::resize(&mut self.parser, size);
        if (rows.get(), cols.get()) != (size.rows, size.cols) {
            for tabs in &mut self.parser.callbacks_mut().tabs {
                tabs.resize(size.cols);
            }
        }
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
        let mut autowrap = self.parser.callbacks().autowrap;
        let mut input = bytes.iter().enumerate();
        while let Some((index, &byte)) = input.next() {
            // Most of the output is text without a link, which changes nothing
            // here.
            if self.boundary == Boundary::Ground
                && matches!(byte, b' '..=b'~')
                && self.links.mark().is_empty()
                && autowrap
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
                Some(links::VS16) => {
                    self.pending.extend_from_slice(&bytes[done..=index]);
                    self.pending
                        .truncate(self.pending.len() - links::VS16.len_utf8());
                    let mut encoded = [0; 4];
                    self.pending
                        .extend_from_slice(links::VS16_MARK.encode_utf8(&mut encoded).as_bytes());
                    done = index + 1;
                }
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
            if !autowrap
                && let Some(sign) = sign
                && sign.width() > Some(0)
            {
                self.pending.extend_from_slice(&bytes[done..=index]);
                done = index + 1;
                if !self.place_without_wrap(sign) {
                    unmarked = false;
                }
            } else if let Some(sign) = sign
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
                    self.feed(&bytes[done..end]);
                    done = end;
                    let cols = self.parser.screen().size().1.get();
                    let callbacks = self.parser.callbacks_mut();
                    callbacks.tabs = [TabStops::new(cols), TabStops::new(cols)];
                    callbacks.autowrap = true;
                    autowrap = true;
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
                (Boundary::Ground, b'\t') => {
                    self.feed(&bytes[done..index]);
                    done = end;
                    let screen = self.parser.screen();
                    let tabs =
                        &self.parser.callbacks().tabs[usize::from(screen.alternate_screen())];
                    let col = screen.cursor_position().1;
                    let cols = screen.size().1.get();
                    if !tabs.is_custom() && col < cols {
                        if autowrap && self.links.mark().is_empty() {
                            let count = default_tab_chunk(&bytes[index..], col, cols);
                            debug_assert!(count > 0);
                            end = index + count;
                            done = end;
                            if count > 1 {
                                let _ = input.nth(count - 2);
                            }
                        }
                        self.parser.process(&bytes[index..end]);
                    } else if let Some(target) = tabs.destination(col, cols, 1, true) {
                        self.move_to_column(target);
                    }
                }
                (Boundary::Csi, b'I' | b'Z') => {
                    self.feed(&bytes[done..end]);
                    done = end;
                    // vt100's callback can inspect the cursor. It takes a
                    // separate command to move it once the parser is idle.
                    if let Some(target) = self.parser.callbacks_mut().tab_target.take() {
                        self.move_to_column(target);
                    }
                }
                (Boundary::Ground, 0x08) | (Boundary::Csi, b'D') => {
                    self.feed(&bytes[done..index]);
                    done = end;
                    let screen = self.parser.screen();
                    let cols = screen.size().1.get();
                    let pending_wrap = screen.cursor_position().1 >= cols;
                    self.parser.process(&bytes[index..end]);
                    let column = self.parser.screen().cursor_position().1;
                    if pending_wrap && column < cols && column > 0 {
                        // xterm starts the backward motion on the last
                        // column, so pending wrap costs one extra step.
                        self.move_to_column(column - 1);
                    }
                }
                (Boundary::Escape | Boundary::String { escaped: true, .. }, b'H')
                | (Boundary::Csi, b'g')
                | (Boundary::Ground, 0x88) => {
                    if self.boundary == Boundary::Ground {
                        self.feed(&bytes[done..end]);
                        done = end;
                    }
                }
                (Boundary::Utf8(1), 0x88) if sign == Some('\u{88}') => {
                    self.feed(&bytes[done..end]);
                    done = end;
                }
                (Boundary::Csi, b'h' | b'l' | b'p') => {
                    self.feed(&bytes[done..end]);
                    done = end;
                    autowrap = self.parser.callbacks().autowrap;
                    if byte == b'l'
                        && self.parser.callbacks().tabs[1].is_custom()
                        && !self.parser.screen().alternate_screen()
                    {
                        let cols = self.parser.screen().size().1.get();
                        self.parser.callbacks_mut().tabs[1] = TabStops::new(cols);
                    }
                }
                (Boundary::Csi, b'J' | b'K') => {
                    self.feed(&bytes[done..end]);
                    done = end;
                    let screen = self.parser.screen();
                    let (row, column) = screen.cursor_position();
                    let cols = screen.size().1.get();
                    let erase_line = self.parameter == 2 && byte == b'K';
                    let erased = screen
                        .cell(row, cols - 1)
                        .filter(|cell| {
                            erase_line
                                && column >= cols
                                && !cell.has_contents()
                                && !cell.is_wide_continuation()
                        })
                        .map(Style::of);
                    let moved =
                        (self.parameter == 0 && column == 0 || erase_line) && self.end_line(1);
                    if let Some(erased) = erased {
                        let style = Style::erased(erased.background);
                        if moved || erased != style {
                            // EL2 leaves pending wrap and keeps only the background.
                            // Re-enter pending wrap only if end_line moved the cursor.
                            if moved {
                                self.move_to_column(cols - 1);
                                self.parser.process(b" ");
                            }
                            let mut command = String::new();
                            style.erase_row(
                                &mut command,
                                &self.parser.screen().attributes_formatted(),
                            );
                            self.parser.process(command.as_bytes());
                        }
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

    /// vt100 has no DECAWM. At the right margin xterm overwrites the last
    /// cell with a narrow glyph and discards a wide glyph that cannot fit.
    fn place_without_wrap(&mut self, sign: char) -> bool {
        let start = self.pending.len() - sign.len_utf8();
        self.parser.process(&self.pending[..start]);
        let screen = self.parser.screen();
        let cols = screen.size().1.get();
        let column = screen.cursor_position().1;
        let width = 1 + u16::from(links::is_wide(sign));
        let fits = column.saturating_add(width) <= cols;
        if !fits {
            self.move_to_column(cols - 1);
        }
        let placed = fits || width == 1;
        if placed {
            self.parser.process(&self.pending[start..]);
        }
        self.pending.clear();
        placed
    }

    /// Holds text back for the emulator and marks the end of it as a link.
    fn mark(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        self.pending.extend_from_slice(self.links.mark().as_bytes());
    }

    fn feed(&mut self, bytes: &[u8]) {
        if !self.pending.is_empty() {
            self.parser.process(&self.pending);
            self.pending.clear();
        }
        self.parser.process(bytes);
    }

    fn move_to_column(&mut self, col: u16) {
        use std::io::Write as _;

        let mut command = [0_u8; 8];
        let mut rest = &mut command[..];
        write!(rest, "\x1b[{}G", col + 1).expect("the longest cursor command fits");
        let length = 8 - rest.len();
        self.parser.process(&command[..length]);
    }

    /// Ends a line in the row `above` the cursor, or in its own, so that the
    /// row below starts another.
    ///
    /// vt100 keeps the mark of a wrap with the upper row and leaves it there
    /// when a program that draws in place moves up and writes other lines.
    /// xterm takes it off at a line feed into the lower row and when that row
    /// is erased from its start.
    fn end_line(&mut self, above: u16) -> bool {
        let screen = self.parser.screen();
        let (at, column) = screen.cursor_position();
        let (_, cols) = screen.size();
        let Some(row) = at.checked_sub(above).filter(|&row| {
            // A full-screen program's lines never wrap again.
            screen.row_wrapped(row) && !screen.alternate_screen()
        }) else {
            return false;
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
        true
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

    pub(super) fn claude_ownership_dialog(&self) -> Option<super::claude_ownership::Dialog> {
        let screen = self.parser.screen();
        // Claude can draw the question at row one with blank rows below it.
        let (_, cols) = screen.size();
        let visible = screen.rows(0, cols.get()).collect::<Vec<_>>();
        super::claude_ownership::read(&visible)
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
        let tabs = &self.parser.callbacks().tabs;
        let mut drawn = if active.alternate_screen() {
            let mut drawn = String::new();
            tabs[0].write(&mut drawn, cols.get());
            drawn.push_str(&normal.screen().contents_formatted());
            drawn.push_str("\x1b[?1049h");
            tabs[1].write(&mut drawn, cols.get());
            drawn.push_str(&active_state);
            drawn
        } else if tabs[0].is_custom() {
            let mut drawn = String::new();
            tabs[0].write(&mut drawn, cols.get());
            drawn.push_str(&active_state);
            drawn
        } else {
            active_state
        };
        let (row, column) = active.cursor_position();
        if column >= cols.get()
            && let Some(last) = active.cell(row, cols.get() - 1)
            && !last.has_contents()
            && !last.is_wide_continuation()
            && (0..cols.get()).all(|col| active.cell(row, col) == Some(last))
        {
            // Re-enter pending wrap on a blank row, then erase the space.
            // The library can lose this position by backspacing during replay.
            write!(drawn, "\x1b[{};{}H ", row + 1, cols.get())
                .expect("writing to a String cannot fail");
            Style::erased(last.bgcolor()).erase_row(&mut drawn, &active.attributes_formatted());
        }
        if !self.parser.callbacks().autowrap {
            drawn.push_str("\x1b[?7l");
        }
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
pub(super) const CONTINUED: &str = " \x08\x1b[X";
/// The same from the last column, which stays empty: only a wide character
/// wraps there.
const CONTINUED_WIDE: &str = "\u{4e00}\x08\x08\x1b[2X";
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
                if wraps && wide_below {
                    row.push_blank(&mut style, blank);
                    blank = (Style::default(), 0);
                    row.gap = true;
                    continue;
                }
                text = if wraps { " " } else { "" };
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
        self.text.len() + end.len()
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
pub(super) struct Style {
    foreground: vt100::Color,
    background: vt100::Color,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl Style {
    fn erased(background: vt100::Color) -> Self {
        Self {
            background,
            ..Self::default()
        }
    }

    fn erase_row(self, text: &mut String, restore: &str) {
        text.push_str("\x1b[m");
        self.follow(&mut Self::default(), text);
        text.push_str("\x1b[2K");
        text.push_str("\x1b[m");
        text.push_str(restore);
    }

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
pub(super) enum Boundary {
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
pub(super) fn plain(drawn: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size { cols: 80, rows: 24 };

    #[test]
    fn claude_ownership_reads_both_questions_above_blank_rows() {
        use crate::pty::claude_ownership::Dialog;

        let size = Size {
            cols: 100,
            rows: 30,
        };
        let mut screen = Screen::new(size, 0);
        let choose = "\x1b[2J\x1b[HThis session belongs to another account\r\n\
            Started as before@example.invalid\r\nLogged in as after@example.invalid\r\n\
            Exit Claude Code\r\nChange login\r\n❯ Copy to after@example.invalid and continue\r\n\
            enter to confirm · esc to exit\r\n";
        let confirm = "\x1b[2J\x1b[HCopy this session to after@example.invalid?\r\n\
            Continuing this conversation in a new account shares its history,\r\n\
            including the files that Claude read, with that account.\r\n\
            ❯ Continue\r\nGo Back\r\nenter to confirm · esc to cancel\r\n";
        screen.render(0, choose.len() as u64, choose.as_bytes(), size);
        assert!(matches!(
            screen.claude_ownership_dialog(),
            Some(Dialog::Choose { login, focused: 2 }) if login == "after@example.invalid"
        ));
        let head = screen.scan() + confirm.len() as u64;
        screen.render(0, head, confirm.as_bytes(), size);
        assert!(matches!(
            screen.claude_ownership_dialog(),
            Some(Dialog::Confirm { login, focused: 0 }) if login == "after@example.invalid"
        ));
    }

    /// What the program reads back after each write of its output.
    fn replies(screen: &mut Screen, output: &[u8]) -> Vec<u8> {
        let base = screen.scan();
        let head = base + output.len() as u64;
        screen.render(0, head, output, SIZE);
        screen.take_replies().into_iter().flatten().collect()
    }

    #[test]
    fn answers_the_question_for_synchronized_output_from_its_state() {
        let mut screen = Screen::new(SIZE, 0);
        // A program asks at its start, then draws each frame between the two.
        assert_eq!(replies(&mut screen, b"\x1b[?2026$p"), b"\x1b[?2026;2$y");
        assert_eq!(replies(&mut screen, b"\x1b[?2026hframe"), b"");
        assert_eq!(replies(&mut screen, b"\x1b[?2026$p"), b"\x1b[?2026;1$y");
        assert_eq!(replies(&mut screen, b"\x1b[?2026l"), b"");
        assert_eq!(replies(&mut screen, b"\x1b[?2026$p"), b"\x1b[?2026;2$y");
        // Set together with other modes, and asked in the same output.
        assert_eq!(
            replies(&mut screen, b"\x1b[?25;2026;1004h\x1b[?2026$p"),
            b"\x1b[?2026;1$y"
        );
        screen.new_generation(screen.scan(), SIZE);
        assert_eq!(replies(&mut screen, b"\x1b[?2026$p"), b"\x1b[?2026;2$y");
    }

    #[test]
    fn answers_a_question_split_between_writes_once() {
        let mut screen = Screen::new(SIZE, 0);
        assert_eq!(replies(&mut screen, b"\x1b[?20"), b"");
        assert_eq!(replies(&mut screen, b"26$p"), b"\x1b[?2026;2$y");
        assert_eq!(replies(&mut screen, b"text"), b"");
    }

    #[test]
    fn leaves_the_questions_for_other_modes_unanswered() {
        let mut screen = Screen::new(SIZE, 0);
        assert_eq!(replies(&mut screen, b"\x1b[?2027$p\x1b[4$p\x1b[?1$p"), b"");
    }

    const LIMIT: usize = 2 * 1024 * 1024;

    fn printed(size: Size, output: &str) -> Screen {
        let mut screen = Screen::new(size, MAX_HISTORY);
        screen.render(0, output.len() as u64, output.as_bytes(), size);
        screen
    }

    /// The terminal of a view that has loaded the snapshot.
    fn view(replay: &[u8], size: Size) -> vt100::Screen {
        let (rows, cols) = dimensions(size);
        let mut view = vt100::Parser::new(rows, cols, 2 * MAX_HISTORY);
        view.process(replay);
        view.screen().clone()
    }

    /// Text, colours, then bold, dim, italic, underline and inverse.
    type Look = (String, vt100::Color, vt100::Color, [bool; 5]);
    const EMPTY: (vt100::Color, vt100::Color, [bool; 5]) =
        (vt100::Color::Default, vt100::Color::Default, [false; 5]);

    /// Every row from the oldest of the history to the last of the screen, as
    /// its cells up to the last one that shows, and whether the line goes on.
    fn rows(mut screen: vt100::Screen) -> Vec<(Vec<Look>, bool)> {
        let (height, width) = screen.size();
        let mut rows = Vec::new();
        for offset in (0..=screen.scrollback_len()).rev() {
            screen.set_scrollback(offset);
            let shown = if offset == 0 { height.get() } else { 1 };
            for row in 0..shown {
                let wrapped = screen.row_wrapped(row);
                let mut cells = Vec::new();
                for column in 0..width.get() {
                    let cell = screen.cell(row, column).unwrap();
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let text = if cell.has_contents() {
                        cell.contents()
                    } else {
                        " "
                    };
                    cells.push((
                        text.to_owned(),
                        cell.fgcolor(),
                        cell.bgcolor(),
                        [
                            cell.bold(),
                            cell.dim(),
                            cell.italic(),
                            cell.underline(),
                            cell.inverse(),
                        ],
                    ));
                }
                while !wrapped
                    && cells
                        .last()
                        .is_some_and(|(text, foreground, background, rest)| {
                            text == " " && (*foreground, *background, *rest) == EMPTY
                        })
                {
                    cells.pop();
                }
                rows.push((cells, wrapped));
            }
        }
        rows
    }

    /// The text of every line, a wrapped one whole.
    fn lines(screen: vt100::Screen) -> Vec<String> {
        let mut lines = vec![String::new()];
        for (cells, wrapped) in rows(screen) {
            lines
                .last_mut()
                .unwrap()
                .extend(cells.into_iter().map(|cell| cell.0));
            if !wrapped {
                lines.push(String::new());
            }
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    /// The same without the blanks at the end, which can have a colour.
    fn texts(screen: &vt100::Screen) -> Vec<String> {
        let lines = lines(screen.clone()).into_iter();
        lines.map(|line| line.trim_end().to_owned()).collect()
    }

    /// Rows that hold every style, a tab and a cursor move over untouched
    /// cells, a background up to the edge, wide characters and a wrapped line.
    const STYLED: &str = concat!(
        "\x1b[32mdone\x1b[0m\t\x1b[42mdir\x1b[0m\tplain\r\n",
        "\x1b[1;38;5;208mbold\x1b[0;2mdim\x1b[22;3;4mboth\x1b[23;24;7mback\x1b[m\r\n",
        "\x1b[48;2;10;20;30mbar\x1b[K\x1b[m\r\n",
        "\x1b[44mleft\x1b[0m\x1b[6Cright\r\n",
        "\x1b[91m\u{4f60}\u{597d}\x1b[39m e\u{301}\r\n",
        "\x1b[41mred that goes on over the edge of the row\x1b[m\r\n",
        "\r\n",
    );
    const NARROW: Size = Size { cols: 24, rows: 4 };

    #[test]
    fn backward_tab_rewrites_the_same_cell_after_snapshot_replay() {
        let screen = printed(NARROW, "0123456789abcdefghi\x1b[2ZX");
        let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), NARROW);

        // xterm moves from column 19 to 16, then to 8, before writing X.
        assert_eq!(texts(&returned)[0], "01234567X9abcdefghi");
        assert_eq!(returned.cursor_position(), (0, 9));
    }

    #[test]
    fn tab_stops_match_xterm_fixture() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            size: Size,
            steps: Vec<Step>,
        }

        #[derive(serde::Deserialize)]
        struct Step {
            output: Option<String>,
            size: Option<Size>,
            snapshot: Option<String>,
            shows: Expected,
        }

        #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
        struct Expected {
            screen: Vec<String>,
            cursor: (u16, u16),
            alternate: bool,
        }

        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../tests/fixtures/terminal/tabs.json")).unwrap();
        for case in cases {
            let mut size = case.size;
            let mut screen = Screen::new(size, MAX_HISTORY);
            for (index, step) in case.steps.into_iter().enumerate() {
                let context = format!("{} step {index}", case.name);
                if let Some(next_size) = step.size {
                    size = next_size;
                    screen.resize(size);
                }
                if let Some(output) = step.output {
                    replies(&mut screen, output.as_bytes());
                }
                if let Some(snapshot) = step.snapshot {
                    let actual = screen.snapshot(MAX_HISTORY, LIMIT);
                    assert_eq!(actual, snapshot.as_bytes(), "{context} snapshot");
                    screen = Screen::new(size, MAX_HISTORY);
                    replies(&mut screen, &actual);
                }
                let native = screen.parser.screen();
                assert_eq!(
                    Expected {
                        screen: native.rows(0, size.cols).collect(),
                        cursor: native.cursor_position(),
                        alternate: native.alternate_screen(),
                    },
                    step.shows,
                    "{context}"
                );
            }
        }
    }

    #[test]
    fn custom_tabs_work_for_split_sequences_and_ordinary_tab_characters() {
        let mut screen = Screen::new(NARROW, 0);
        let output = b"\x1b[3g\x1b[5G\x1bH\x1b[13G\x1bH\r\tA\r\x1b[2IB\x1b[ZC";
        for byte in output {
            replies(&mut screen, &[*byte]);
        }
        assert_eq!(texts(screen.parser.screen())[0], "    A       C");
        assert_eq!(screen.parser.screen().cursor_position(), (0, 13));

        // Clearing with no parameter removes only the current stop.
        replies(&mut screen, b"\x1b[5G\x1b[g\r\tX");
        assert_eq!(texts(screen.parser.screen())[0], "    A       X");
    }

    #[test]
    fn tab_stops_survive_resize_and_full_reset_restores_defaults() {
        let mut screen = printed(NARROW, "\x1b[6G\x1bH\x1b[9G\x1b[g\x1b[21G\x1bH");
        screen.resize(Size { cols: 12, rows: 4 });
        assert!(screen.parser.callbacks().tabs[0].is_custom());
        replies(&mut screen, b"\r\t");
        assert_eq!(screen.parser.screen().cursor_position(), (0, 5));
        screen.resize(NARROW);
        replies(&mut screen, b"\x1b[2I");
        assert_eq!(screen.parser.screen().cursor_position(), (0, 20));

        screen.resize(Size { cols: 36, rows: 4 });
        replies(&mut screen, b"\x1b[I");
        assert_eq!(screen.parser.screen().cursor_position(), (0, 28));

        replies(&mut screen, b"\x1bc\x1b[I");
        assert_eq!(screen.parser.screen().cursor_position(), (0, 8));
    }

    #[test]
    fn snapshot_restores_the_separate_tab_stops_on_both_buffers() {
        let screen = printed(
            NARROW,
            "\x1b[3g\x1b[5G\x1bH\r\x1b[?1049h\x1b[3g\x1b[13G\x1bH\r",
        );
        let snapshot = screen.snapshot(MAX_HISTORY, LIMIT);
        let mut returned = Screen::new(NARROW, 0);
        replies(&mut returned, &snapshot);
        replies(&mut returned, b"\tA");
        assert_eq!(texts(returned.parser.screen())[0], "            A");

        replies(&mut returned, b"\x1b[?1049l\r\tN");
        assert_eq!(texts(returned.parser.screen())[0], "    N");

        // Leaving the alternate buffer discards its custom stops in xterm.
        replies(&mut returned, b"\x1b[?1049h\r\tR");
        assert_eq!(texts(returned.parser.screen())[0], "        R");
    }

    #[test]
    fn unknown_terminal_commands_are_deduplicated_without_parameters() {
        let mut screen = printed(
            NARROW,
            "\x1b[7z\x1b[19z\x1b]777;first\x07\x1b]777;second\x07",
        );
        assert_eq!(screen.parser.callbacks().unknown.len(), 2);
        screen.new_generation(screen.scan(), NARROW);
        replies(&mut screen, b"\x1b[z\x1b]777;third\x07");
        let unknown = &screen.parser.callbacks().unknown;
        assert_eq!(unknown.len(), 2);
        assert!(unknown.contains(&UnknownCommand::Csi(None, None, 'z')));
        assert!(unknown.contains(&UnknownCommand::Osc(777)));
    }

    #[test]
    fn unknown_terminal_modes_are_logged_once_with_their_numbers() {
        let mut screen = printed(NARROW, "\x1b[?25;1004;2031h\x1b[?1004h\x1b[4h\x1b[?1004l");
        screen.new_generation(screen.scan(), NARROW);
        replies(&mut screen, b"\x1b[?2031h\x1b[4h\x1b[?1004l");

        let mut commands: Vec<_> = screen
            .parser
            .callbacks()
            .unknown
            .iter()
            .map(ToString::to_string)
            .collect();
        commands.sort_unstable();
        assert_eq!(
            commands,
            ["CSI 4h", "CSI ?1004h", "CSI ?1004l", "CSI ?2031h"]
        );
    }

    #[test]
    fn unknown_terminal_commands_stop_logging_at_the_limit() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let writer = file.reopen().unwrap();
        let subscriber =
            crate::log::subscriber(tracing::level_filters::LevelFilter::WARN, move || {
                writer.try_clone().unwrap()
            });
        tracing::subscriber::with_default(subscriber, || {
            let mut screen = Screen::new(NARROW, 0);
            for number in 3000..3064 {
                replies(&mut screen, format!("\x1b[?{number}h").as_bytes());
            }
            replies(&mut screen, b"\x1b[?3000h");
            assert!(!screen.parser.callbacks().unknown_limit_reported);
            for number in 3064..3100 {
                replies(&mut screen, format!("\x1b[?{number}h").as_bytes());
            }
            screen.new_generation(screen.scan(), NARROW);
            replies(&mut screen, b"\x1b[?3100h");
            assert_eq!(screen.parser.callbacks().unknown.len(), 64);
        });

        let log = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(log.lines().count(), 65);
        assert_eq!(
            log.matches("too many unhandled terminal commands").count(),
            1
        );
        assert!(log.contains("CSI ?3063h"));
        assert!(!log.contains("CSI ?3064h"));
    }

    fn check_cursor_edge_case(name: &str) {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Row {
            Ascii(String),
            Glyphs(Vec<String>),
        }

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Step {
            output: String,
            cursor: (u16, u16),
            rows: Vec<Row>,
            #[serde(default)]
            erased_rows: Vec<u16>,
            #[serde(default)]
            alternate: bool,
            #[serde(default = "enabled")]
            autowrap: bool,
            plain: Option<Vec<String>>,
            inverse: Option<(u16, u16)>,
            next: Option<Box<Step>>,
        }

        fn enabled() -> bool {
            true
        }

        fn check(screen: &mut Screen, step: &Step, context: &str) {
            let native = screen.parser.screen();
            let (rows, cols) = native.size();
            for row in 0..rows.get() {
                for col in 0..cols.get() {
                    let cell = native.cell(row, col).unwrap();
                    let text = links::bare(cell.contents().to_owned());
                    let col_index = usize::from(col);
                    let expected = match step.rows.get(usize::from(row)) {
                        Some(Row::Ascii(line)) => line.get(col_index..=col_index).unwrap_or(""),
                        Some(Row::Glyphs(line)) => line.get(col_index).map_or("", String::as_str),
                        None => "",
                    };
                    assert_eq!(text, expected, "{context} cell ({row}, {col})");
                    if step.erased_rows.contains(&row) {
                        assert_eq!(cell.contents(), "", "{context} erased cell ({row}, {col})");
                        assert!(!cell.inverse(), "{context} inverse erase ({row}, {col})");
                    }
                }
            }
            assert_eq!(native.cursor_position(), step.cursor, "{context}");
            assert_eq!(native.alternate_screen(), step.alternate, "{context}");
            assert_eq!(
                screen.parser.callbacks().autowrap,
                step.autowrap,
                "{context}"
            );
            if let Some((row, col)) = step.inverse {
                assert!(native.cell(row, col).unwrap().inverse(), "{context}");
            }
            if let Some(expected) = &step.plain {
                assert_eq!(
                    &screen.plain_lines(MAX_HISTORY).1,
                    expected,
                    "{context} plain text"
                );
            }
        }

        let fixture = include_str!("../../tests/fixtures/terminal/cursor-edges.json");
        let cases: std::collections::BTreeMap<String, Vec<Step>> =
            serde_json::from_str(fixture).unwrap();
        let size = Size { cols: 8, rows: 4 };
        let mut screen = Screen::new(size, MAX_HISTORY);
        for (index, step) in cases[name].iter().enumerate() {
            // Include sequences split inside a CSI or a UTF-8 character.
            for bytes in step.output.as_bytes().chunks(2) {
                replies(&mut screen, bytes);
            }
            check(&mut screen, step, &format!("{name} live step {index}"));
            let snapshot = String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap();
            assert!(!snapshot.contains(links::VS16_MARK));
            for row in &step.rows {
                if let Row::Glyphs(glyphs) = row {
                    for glyph in glyphs.iter().filter(|glyph| glyph.contains(links::VS16)) {
                        assert!(snapshot.contains(glyph), "{name} snapshot step {index}");
                        assert!(
                            screen
                                .plain_lines(MAX_HISTORY)
                                .1
                                .iter()
                                .any(|line| line.contains(glyph)),
                            "{name} plain text step {index}"
                        );
                    }
                }
            }
            if name == "linked_variation_selector_keeps_the_base_width" {
                assert!(snapshot.contains("\x1b]8;;https://example.com/report\x1b\\"));
            }
            let mut returned = printed(size, &snapshot);
            check(&mut returned, step, &format!("{name} replay step {index}"));
            if let Some(next) = &step.next {
                replies(&mut returned, next.output.as_bytes());
                check(
                    &mut returned,
                    next,
                    &format!("{name} after replay step {index}"),
                );
            }
        }
    }

    #[test]
    fn answers_the_question_for_autowrap_across_changes_and_reset() {
        let mut screen = Screen::new(SIZE, 0);
        let enabled = b"\x1b[?7;1$y";
        let disabled = b"\x1b[?7;2$y";
        assert_eq!(replies(&mut screen, b"\x1b[?7$p"), enabled);
        assert_eq!(replies(&mut screen, b"\x1b[?7l\x1b[?7$p"), disabled);
        assert_eq!(replies(&mut screen, b"\x1b[?7h\x1b[?7$p"), enabled);
        assert_eq!(replies(&mut screen, b"\x1b[?7l\x1b[!p\x1b[?7$p"), enabled);
        assert_eq!(replies(&mut screen, b"\x1b[?7l\x1bc\x1b[?7$p"), enabled);
        replies(&mut screen, b"\x1b[?7l");
        screen.new_generation(screen.scan(), SIZE);
        assert_eq!(replies(&mut screen, b"\x1b[?7$p"), enabled);
    }

    #[test]
    fn dense_backward_tabs_from_the_right_edge() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Fixture {
            size: Size,
            output_lines: Vec<String>,
            expected_lines: Vec<String>,
        }

        let Fixture {
            size,
            output_lines,
            expected_lines,
        } = serde_json::from_str(include_str!(
            "../../tests/fixtures/terminal/cursor-dense-tabs.json"
        ))
        .unwrap();
        let mut screen = Screen::new(size, MAX_HISTORY);
        for output in output_lines {
            replies(&mut screen, output.as_bytes());
        }
        assert_eq!(screen.parser.screen().cursor_position(), (53, 0));
        assert_eq!(screen.plain_lines(MAX_HISTORY).1, expected_lines);
        let snapshot = String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap();
        let mut returned = printed(size, &snapshot);
        assert_eq!(returned.parser.screen().cursor_position(), (53, 0));
        assert_eq!(returned.plain_lines(MAX_HISTORY).1, expected_lines);
    }

    #[test]
    fn cursor_back_at_pending_wrap() {
        check_cursor_edge_case("cursor_back_at_pending_wrap");
    }

    #[test]
    fn backspace_at_pending_wrap() {
        check_cursor_edge_case("backspace_at_pending_wrap");
    }

    #[test]
    fn erase_preserves_pending_wrap() {
        check_cursor_edge_case("erase_preserves_pending_wrap");
    }

    #[test]
    fn erase_at_pending_wrap_on_first_row() {
        check_cursor_edge_case("erase_at_pending_wrap_on_first_row");
    }

    #[test]
    fn erase_at_pending_wrap_in_alternate_screen() {
        check_cursor_edge_case("erase_at_pending_wrap_in_alternate_screen");
    }

    #[test]
    fn erase_at_pending_wrap_with_inverse() {
        check_cursor_edge_case("erase_at_pending_wrap_with_inverse");
    }

    #[test]
    fn disabled_autowrap_discards_a_wide_glyph_at_the_edge() {
        check_cursor_edge_case("disabled_autowrap_discards_a_wide_glyph_at_the_edge");
    }

    #[test]
    fn soft_reset_reenables_autowrap() {
        check_cursor_edge_case("soft_reset_reenables_autowrap");

        let file = tempfile::NamedTempFile::new().unwrap();
        let writer = file.reopen().unwrap();
        let subscriber =
            crate::log::subscriber(tracing::level_filters::LevelFilter::WARN, move || {
                writer.try_clone().unwrap()
            });
        tracing::subscriber::with_default(subscriber, || {
            let mut screen = Screen::new(NARROW, 0);
            for _ in 0..2 {
                replies(&mut screen, b"\x1b[?7l");
                assert!(!screen.parser.callbacks().autowrap);
                replies(&mut screen, b"\x1b[!p");
                assert!(screen.parser.callbacks().autowrap);
            }
        });
        let log = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(
            log.matches("unhandled terminal command").count(),
            1,
            "{log}"
        );
        assert!(log.contains("CSI !p"), "{log}");
    }

    #[test]
    fn variation_selector_keeps_the_base_width() {
        check_cursor_edge_case("variation_selector_keeps_the_base_width");
    }

    #[test]
    fn linked_variation_selector_keeps_the_base_width() {
        check_cursor_edge_case("linked_variation_selector_keeps_the_base_width");
    }

    #[test]
    fn disabled_autowrap_overwrites_the_edge() {
        check_cursor_edge_case("disabled_autowrap_overwrites_the_edge");
    }

    #[test]
    fn a_return_restores_the_colours_of_the_history_and_none_past_their_cells() {
        // The last colour of the history is still open when the screen starts.
        let output = format!("{STYLED}\x1b[45mopen\r\nfour\r\nrows\r\nof\x1b[m\r\nscreen");
        let screen = printed(NARROW, &output);
        let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), NARROW);
        assert!(returned.scrollback_len() > 7, "the styled rows are history");
        assert_eq!(rows(returned), rows(screen.parser.screen().clone()));
    }

    /// ui/e2e/terminal-return.spec.ts loads the same snapshot into the page.
    #[test]
    fn a_return_sends_what_the_page_case_loads() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/terminal/returned-history.json"
        ))
        .unwrap();
        let size = serde_json::from_value(fixture["size"].clone()).unwrap();
        let screen = printed(size, fixture["output"].as_str().unwrap());
        assert_eq!(
            String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap(),
            fixture["snapshot"].as_str().unwrap()
        );
    }

    #[test]
    fn a_return_to_the_alternate_screen_keeps_the_history_under_it() {
        let output = format!("{STYLED}one\r\ntwo\r\nthree\r\n\x1b[?1049h\x1b[H\x1b[35mfull");
        let screen = printed(NARROW, &output);
        let mut display = vt100::Parser::new(
            NonZeroU16::new(NARROW.rows).unwrap(),
            NonZeroU16::new(NARROW.cols).unwrap(),
            MAX_HISTORY,
        );
        display.process(&screen.snapshot(MAX_HISTORY, LIMIT));
        assert!(display.screen().alternate_screen());
        assert_eq!(
            rows(display.screen().clone()),
            rows(screen.parser.screen().clone())
        );
        // The program ends, and the normal screen is as it was with its history.
        display.process(b"\x1b[?1049l");
        let before = output.split("\x1b[?1049h").next().unwrap();
        assert_eq!(
            rows(display.screen().clone()),
            rows(printed(NARROW, before).parser.screen().clone())
        );
    }

    const ADDRESS: &str =
        "https://example.com/builds/2041/artifacts/report.html?view=full#warnings";

    #[test]
    fn a_wrapped_line_of_the_history_comes_back_as_one_line() {
        // The first address is history. The second starts there and ends on
        // the screen.
        let output = format!("see {ADDRESS} first\r\nnext\r\n\x1b[36m{ADDRESS}\x1b[m\r\ndone\r\n$");
        let mut screen = printed(NARROW, &output);
        let expected = [
            format!("see {ADDRESS} first"),
            "next".into(),
            ADDRESS.into(),
            "done".into(),
            "$".into(),
        ];
        assert_eq!(
            lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), NARROW)),
            expected
        );

        // A wider terminal, whose history an agent has read before the return.
        let wide = Size {
            cols: 100,
            rows: NARROW.rows,
        };
        screen.resize(wide);
        screen.plain_lines(1_000);
        assert_eq!(
            lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), wide)),
            expected
        );
    }

    /// ui/src/terminal/resized.test.ts takes the page's terminal through the
    /// same steps.
    #[test]
    fn a_resize_moves_lines_and_the_cursor_as_the_page_does() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/terminal/resized.json"))
                .unwrap();
        for case in &cases {
            let mut size: Size = serde_json::from_value(case["size"].clone()).unwrap();
            let mut screen = Screen::new(size, MAX_HISTORY);
            for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
                if let Ok(new) = serde_json::from_value(step["size"].clone()) {
                    size = new;
                    screen.resize(size);
                }
                if let Some(output) = step["output"].as_str() {
                    let head = screen.scan() + output.len() as u64;
                    screen.render(0, head, output.as_bytes(), size);
                }
                let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), size);
                for (place, shown) in [
                    ("the core", screen.parser.screen().clone()),
                    ("a return", returned.clone()),
                ] {
                    let shows = serde_json::json!({
                        "lines": lines(returned.clone()),
                        "screen": shown
                            .rows(0, size.cols)
                            .map(|row| row.trim_end().to_owned())
                            .collect::<Vec<_>>(),
                        "cursor": shown.cursor_position(),
                    });
                    assert_eq!(
                        shows, step["shows"],
                        "{}, step {index}, {place}",
                        case["name"]
                    );
                }
            }
        }
    }

    /// The text of the lines and of the rows on the screen, as
    /// ui/src/terminal/wide-wrap.test.ts reads them from the page's terminal: a
    /// cell in which a wide character had no room is not text of its line.
    fn wide_lines(screen: &vt100::Screen) -> (Vec<String>, Vec<String>) {
        let rows: Vec<(String, bool)> = rows(screen.clone())
            .into_iter()
            .map(|(cells, wrapped)| (cells.into_iter().map(|cell| cell.0).collect(), wrapped))
            .collect();
        let text = |row: &str| row.replace(links::GAP, " ").trim_end().to_owned();
        let shown = &rows[screen.scrollback_len()..];
        let shown = shown.iter().map(|(row, _)| text(row)).collect();
        let mut lines = vec![String::new()];
        for (index, (row, wrapped)) in rows.iter().enumerate() {
            let next = rows.get(index + 1).and_then(|(row, _)| row.chars().next());
            let part = row
                .strip_suffix(links::GAP)
                .filter(|_| *wrapped && next.is_some_and(links::is_wide))
                .unwrap_or(row);
            lines.last_mut().unwrap().push_str(part);
            if !wrapped {
                lines.push(String::new());
            }
        }
        let mut lines: Vec<String> = lines.iter().map(|line| text(line)).collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        (lines, shown)
    }

    /// ui/src/terminal/wide-wrap.test.ts takes the page's terminal through the
    /// same steps.
    #[test]
    fn a_wide_character_without_room_wraps_as_in_the_page() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/terminal/wide-wrap.json"))
                .unwrap();
        for case in &cases {
            let mut size: Size = serde_json::from_value(case["size"].clone()).unwrap();
            let mut screen = Screen::new(size, MAX_HISTORY);
            for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
                if let Ok(new) = serde_json::from_value(step["size"].clone()) {
                    size = new;
                    screen.resize(size);
                }
                if let Some(output) = step["output"].as_str() {
                    let head = screen.scan() + output.len() as u64;
                    screen.render(0, head, output.as_bytes(), size);
                }
                // The page's terminal wraps like this one, not like vt100.
                let replay = String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap();
                assert!(!replay.contains(links::is_mark));
                if let Some(snapshot) = step["snapshot"].as_str() {
                    assert_eq!(replay, snapshot);
                }
                for (place, shown) in [
                    ("the core", screen.parser.screen()),
                    ("a return", printed(size, &replay).parser.screen()),
                ] {
                    let (lines, rows) = wide_lines(shown);
                    let shows = serde_json::json!({
                        "lines": lines,
                        "screen": rows,
                        "cursor": shown.cursor_position(),
                    });
                    assert_eq!(
                        shows, step["shows"],
                        "{}, step {index}, {place}",
                        case["name"]
                    );
                }
            }
        }
    }

    #[test]
    fn a_wide_character_without_room_keeps_its_looks_through_a_return() {
        // Two of its four rows are history, and every row but the last ends in
        // such a gap.
        let size = Size { cols: 7, rows: 2 };
        let line = format!("ab{}", "\u{4f60}".repeat(11));
        let screen = printed(size, &format!("\x1b[1;44m{line}\x1b[m"));
        let replay = String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap();
        let returned = printed(size, &replay);
        let [mut before, mut after] =
            [&screen, &returned].map(|screen| rows(screen.parser.screen().clone()));
        for shown in [&mut before, &mut after] {
            for row in [0, 2] {
                let last = shown[row].0.last().unwrap();
                let blue = vt100::Color::Idx(4);
                assert_eq!((last.0.as_str(), last.2), (links::GAP, blue), "row {row}");
            }
            // The one on the border comes back without its background.
            assert_eq!(shown[1].0.pop().unwrap().0, links::GAP);
        }
        assert_eq!(after, before);
        assert_eq!(before.iter().filter(|(_, wrapped)| *wrapped).count(), 3);
    }

    #[test]
    fn a_resize_inside_a_wide_character_leaves_no_gap_behind() {
        let size = Size { cols: 7, rows: 4 };
        let sign = "\u{4f60}".as_bytes();
        for (cols, shown) in [
            (6, ["abcde", "\u{4f60}"]),
            (7, ["abcdef", "\u{4f60}"]),
            (8, ["abcdef\u{4f60}", ""]),
        ] {
            for split in 1..sign.len() {
                let mut screen = printed(size, "abcdef");
                let print = |screen: &mut Screen, bytes: &[u8], size| {
                    let head = screen.scan() + bytes.len() as u64;
                    screen.render(0, head, bytes, size);
                };
                print(&mut screen, &sign[..split], size);
                let gaps = |screen: &Screen| {
                    let cells = rows(screen.parser.screen().clone());
                    let mut cells = cells.iter().flat_map(|(row, _)| row);
                    cells.any(|cell| cell.0 == links::GAP)
                };
                assert!(!gaps(&screen), "{split} bytes");
                let size = Size { cols, rows: 4 };
                screen.resize(size);
                assert!(!gaps(&screen), "{split} bytes at {cols} columns");
                print(&mut screen, &sign[split..], size);
                let (_, rows) = wide_lines(screen.parser.screen());
                assert_eq!(rows[..2], shown, "{split} bytes at {cols} columns");
                assert_eq!(gaps(&screen), cols < 8);
            }
        }
    }

    #[test]
    fn a_line_keeps_its_looks_through_a_narrower_screen() {
        let size = Size { cols: 40, rows: 4 };
        let mut screen = printed(
            size,
            "\x1b[32mdone\x1b[m in \x1b[1;34mthree\x1b[m steps,\x1b[3C\x1b[41mall of them\x1b[m \x1b[2;4mread\x1b[m\r\n$ ",
        );
        let before = rows(screen.parser.screen().clone());
        screen.resize(Size { cols: 10, rows: 4 });
        assert_ne!(rows(screen.parser.screen().clone()), before);
        screen.resize(size);
        assert_eq!(rows(screen.parser.screen().clone()), before);
    }

    #[test]
    fn a_row_erased_under_a_wrap_ends_the_line_above_it() {
        // The last character of the upper row is a wide one.
        let size = Size { cols: 8, rows: 4 };
        let line = "\u{4f60}\u{597d}\u{4f60}\u{597d}";
        let mut screen = printed(size, &format!("\x1b[31m{line}\u{4f60}\x1b[2K\x1b[Gnew"));
        assert_eq!(texts(screen.parser.screen()), [line, "new"]);
        screen.resize(Size { cols: 20, rows: 4 });
        let shown = screen.parser.screen();
        assert_eq!(texts(shown), [line, "new"]);
        assert_eq!(shown.cursor_position(), (1, 3));
        for (row, column) in [(0, 0), (0, 6), (1, 0), (1, 2)] {
            let cell = shown.cell(row, column).unwrap();
            assert_eq!(cell.fgcolor(), vt100::Color::Idx(1), "{row}, {column}");
        }
    }

    #[test]
    fn a_line_longer_than_a_resize_goes_through_loses_nothing() {
        let line: String = ('a'..='z').cycle().take(36_000).collect();
        let mut screen = printed(NARROW, &format!("{line}\r\nend"));
        for cols in [48, 20, 200] {
            let size = Size { cols, rows: 9 };
            screen.resize(size);
            let returned = lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), size));
            assert_eq!(returned.concat(), format!("{line}end"), "{cols} columns");
        }
    }

    #[test]
    fn a_line_the_cursor_is_on_stays_whole_in_the_history() {
        // An answer without a line end and the prompt right behind it. Neither
        // the page nor the core wraps this line again: what is on the screen
        // is cut in both, and what has left it is not, also when it comes back
        // down and when the prompt has gone on below it. Rows of two widths
        // can have blanks between them.
        let answer: String = ('a'..='z').cycle().take(400).collect();
        for sizes in [
            [(10, 4), (40, 4), (100, 4), (40, 8)],
            [(10, 8), (10, 4), (12, 20), (30, 4)],
            [(11, 4), (11, 9), (11, 4), (7, 20)],
        ] {
            let mut screen = printed(Size { cols: 40, rows: 4 }, &format!("{answer}$ "));
            for after in ["", "\r\n$ "] {
                let (rows, cols) = screen.parser.screen().size();
                let size = Size {
                    cols: cols.get(),
                    rows: rows.get(),
                };
                let head = screen.scan() + after.len() as u64;
                screen.render(0, head, after.as_bytes(), size);
                for (cols, rows) in sizes {
                    let size = Size { cols, rows };
                    screen.resize(size);
                    let returned = lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), size));
                    let text = returned.concat().replace(' ', "");
                    assert!(
                        text.starts_with(&answer[..280]),
                        "{cols} by {rows} in {sizes:?} after {after:?}: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_wide_character_that_comes_back_down_is_not_divided() {
        let mut screen = printed(Size { cols: 6, rows: 2 }, "a\u{754c}bcdEFGHIJKL$");
        for (cols, rows) in [(4, 3), (6, 2)] {
            let size = Size { cols, rows };
            screen.resize(size);
            let returned = lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), size));
            let text = returned.concat().replace(' ', "");
            assert!(text.starts_with("a\u{754c}bcd"), "{cols} by {rows}: {text}");
        }
    }

    #[test]
    fn a_change_of_size_cuts_no_line_above_the_cursor() {
        // To a phone, narrower and taller at once. Its keyboard opens and
        // closes, it is turned, and the terminal is wide again.
        let line = |row: usize| {
            let text = if row.is_multiple_of(3) {
                ADDRESS
            } else {
                "a line of the build log"
            };
            format!("{row} {text}")
        };
        let mut expected: Vec<String> = (0..20).map(line).collect();
        let mut screen = printed(
            Size { cols: 40, rows: 4 },
            &format!("{}\r\n$", expected.join("\r\n")),
        );
        expected.push("$".into());
        for (cols, rows) in [(12, 10), (12, 5), (12, 14), (30, 5), (12, 30), (40, 4)] {
            let size = Size { cols, rows };
            screen.resize(size);
            let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), size);
            assert_eq!(lines(returned), expected, "{cols} by {rows}");
        }
    }

    #[test]
    fn a_plain_read_leaves_older_lines_whole() {
        let mut screen = printed(NARROW, &format!("{ADDRESS}\r\n{STYLED}{STYLED}"));
        let size = Size { cols: 100, rows: 4 };
        screen.resize(size);
        let output: String = (0..40).map(|row| format!("row {row}\r\n")).collect();
        let head = screen.scan() + output.len() as u64;
        screen.render(0, head, output.as_bytes(), size);
        // Few lines are read in place and many from a copy, to the same end.
        for limit in [1, 5, 30, 1_000] {
            let mut copy = screen.parser.screen().clone();
            assert_eq!(
                screen.plain_lines(limit).1,
                super::super::read::plain_lines(&mut copy, limit).1,
                "{limit} lines"
            );
        }
        let returned = lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), size));
        assert_eq!(returned[0], ADDRESS);
    }

    #[test]
    fn a_history_line_wider_than_the_terminal_is_now_keeps_its_end() {
        let wide = Size { cols: 100, rows: 4 };
        let line = format!("\x1b[33mwarning\x1b[m: {ADDRESS}");
        let output = format!("{line}\r\n\x1b[44mbar\x1b[K\x1b[m\r\none\r\ntwo\r\nthree\r\nfour");
        let mut screen = printed(wide, &output);
        screen.resize(NARROW);
        let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), NARROW);
        assert_eq!(lines(returned.clone())[0], format!("warning: {ADDRESS}"));
        let rows = rows(returned);
        assert_eq!(rows[0].0[0].1, vt100::Color::Idx(3));
        // The bar still ends at the edge: one row, as wide as the terminal.
        let bar = rows.iter().position(|row| row.0[0].0 == "b").unwrap();
        assert_eq!(rows[bar].0.len(), usize::from(NARROW.cols));
        assert_eq!(rows[bar + 1].0[0].0, "o");
    }

    #[test]
    fn a_snapshot_at_its_limit_leaves_out_the_oldest_rows_and_keeps_the_colours() {
        let printed_rows = 200;
        let output: String = (0..printed_rows)
            .map(|row| format!("\x1b[38;2;1;2;3mrow\x1b[m {row:03}\r\n"))
            .collect();
        let screen = printed(NARROW, &output);
        let whole = screen.snapshot(MAX_HISTORY, LIMIT);
        let limit = whole.len() / 2;
        let replay = screen.snapshot(MAX_HISTORY, limit);
        assert!(replay.len() <= limit);
        assert!(
            replay.len() + 40 > limit,
            "one more row fits: {} of {limit}",
            replay.len()
        );
        let kept = rows(view(&replay, NARROW));
        let all = rows(screen.parser.screen().clone());
        assert!((80..120).contains(&kept.len()), "{} rows", kept.len());
        assert_eq!(kept, all[all.len() - kept.len()..]);
    }

    #[test]
    fn a_snapshot_over_its_limit_gives_the_older_rows_as_plain_text() {
        let printed_rows = 3_000;
        let output: String = (0..printed_rows)
            .map(|row| format!("\x1b[38;2;1;2;3mrow\x1b[m {row:04}\r\n"))
            .collect();
        // A line of four rows, and one that a background fills to the edge.
        let first = format!("\x1b[31m{ADDRESS}\x1b[m\r\n\x1b[41mbar\x1b[K\x1b[m\r\n");
        let screen = printed(NARROW, &format!("{first}{output}"));
        let whole = screen.snapshot(MAX_HISTORY, LIMIT).len();
        let all = texts(screen.parser.screen());
        for (limit, every_line, styled) in [
            // Room for the text of every row and the looks of some.
            (whole * 2 / 3, true, 1_300..2_000),
            // Room for the looks of the newest rows and some older text.
            (whole * 2 / 5, false, 1_000..1_010),
        ] {
            let replay = screen.snapshot(MAX_HISTORY, limit);
            assert!(replay.len() <= limit);
            assert!(
                replay.len() + 40 > limit,
                "there is room left: {} of {limit}",
                replay.len()
            );
            let returned = view(&replay, NARROW);
            let kept = texts(&returned);
            assert_eq!(kept.len() == all.len(), every_line, "{} lines", kept.len());
            assert_eq!(kept, all[all.len() - kept.len()..]);
            let looks: Vec<_> = rows(returned)
                .iter()
                .filter_map(|(cells, _)| cells.first())
                .map(|cell| (cell.1, cell.2) != (EMPTY.0, EMPTY.1))
                .collect();
            let count = looks.iter().filter(|look| **look).count();
            assert!(styled.contains(&count), "{count} rows with looks");
            assert!(looks[looks.len() - count..].iter().all(|look| *look));
        }
    }
}
