//! Headless terminal state, updated only from live PTY output.

use std::{collections::VecDeque, fmt::Write as _, num::NonZeroU16};

use crate::wire::common::Size;

/// Lines of terminal history of a terminal without a project, and the default
/// of a project's setting (core-ipc 5.1, 24.1).
pub(crate) const DEFAULT_HISTORY: usize = 1_000;

/// The most lines of terminal history a project can set: every terminal's
/// history stays in the core's memory (core-ipc 24.1, ADE-193).
pub(crate) const MAX_HISTORY: usize = 10_000;

#[derive(Default)]
struct Callbacks {
    replies: VecDeque<Vec<u8>>,
    title: Option<String>,
    /// Mode 2026, synchronized output. The views draw by it; the emulator
    /// only keeps it for the answer to the question below.
    synchronized: bool,
    codex_hook_review: Option<bool>,
}

impl vt100::Callbacks for Callbacks {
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

pub(super) struct Screen {
    parser: vt100::Parser<Callbacks>,
    /// Lines of terminal history: what the emulator keeps, the most a
    /// snapshot carries and what a view keeps (core-ipc 5.1, ADE-39).
    history: usize,
    scan: u64,
    cut: u64,
    boundary: Boundary,
    pending: Vec<u8>,
}

impl Screen {
    pub fn new(size: Size, history: usize) -> Self {
        let (rows, cols) = dimensions(size);
        Self {
            parser: vt100::Parser::new_with_callbacks(rows, cols, history, Callbacks::default()),
            history,
            scan: 0,
            cut: 0,
            boundary: Boundary::Ground,
            pending: Vec::new(),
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
        let (rows, cols) = dimensions(size);
        self.parser.set_size(rows, cols);
    }

    pub fn render(&mut self, base: u64, head: u64, bytes: &[u8], size: Size) -> bool {
        let overrun = self.cut < base;
        if overrun {
            self.new_generation(base, size);
        }
        let mut end = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            self.boundary = self.boundary.advance(byte);
            if self.boundary == Boundary::Ground {
                end = index + 1;
            }
        }
        if end != 0 {
            self.parser.process(&self.pending);
            self.parser.process(&bytes[..end]);
            self.pending.clear();
            self.cut = self.scan + end as u64;
        }
        self.pending.extend_from_slice(&bytes[end..]);
        self.scan = head;
        // With an overwritten partial sequence, resume from the first retained
        // byte. A snapshot is taken only when the new parser is back in ground.
        overrun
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
        super::read::plain_lines(self.parser.screen_mut(), lines)
    }

    pub fn snapshot(&mut self, lines: usize, limit: usize) -> Vec<u8> {
        if self.cut == 0 {
            return Vec::new();
        }
        let active = self.parser.screen();
        let active_state = active.state_formatted();
        let mut normal = active.alternate_screen().then(|| {
            let (rows, cols) = active.size();
            let mut copy = vt100::Parser::new(rows, cols, 0);
            *copy.screen_mut() = active.clone();
            copy.process(b"\x1b[?47l");
            copy
        });
        let mut viewport = if let Some(normal) = &normal {
            format!(
                "{}\x1b[?1049h{active_state}",
                normal.screen().contents_formatted()
            )
        } else {
            active_state
        };
        let plain_viewport = viewport.len() > limit;
        if plain_viewport {
            viewport = active.contents();
        }
        if viewport.len() > limit {
            // Extremely dense styled screens can exceed the wire limit even
            // without history. Keep the newest complete UTF-8 text that fits.
            let start = viewport.ceil_char_boundary(viewport.len() - limit);
            return viewport.as_bytes()[start..].to_vec();
        }

        let history = match &mut normal {
            Some(normal) => normal.screen_mut(),
            None => self.parser.screen_mut(),
        };
        let (rows, cols) = history.size();
        // Start at home on the reset client. The trailing line feeds push
        // the last history row out of view before restoring the viewport.
        let home: &[u8] = if plain_viewport { b"\x1b[H" } else { b"" };
        let flush = usize::from(rows.get() - 1);
        let mut budget = (limit - viewport.len()).saturating_sub(flush + home.len());
        let mut output = VecDeque::new();
        let mut remaining = lines.min(history.scrollback_len());
        let mut newest_offset = 0;
        while remaining > 0 && budget >= 2 {
            let count = remaining.min(usize::from(rows.get()));
            history.set_scrollback(newest_offset + count);
            let mut chunk: Vec<_> = history.rows(0, cols.get()).take(count).collect();
            while let Some(line) = chunk.pop() {
                let length = line.len() + 2;
                if length > budget {
                    budget = 0;
                    break;
                }
                budget -= length;
                output.push_front(line);
            }
            remaining -= count;
            newest_offset += count;
        }
        history.set_scrollback(0);
        let mut bytes = Vec::new();
        if !output.is_empty() {
            for line in output {
                bytes.extend_from_slice(line.as_bytes());
                bytes.extend_from_slice(b"\r\n");
            }
            bytes.resize(bytes.len() + flush, b'\n');
            bytes.extend_from_slice(home);
        }
        bytes.extend_from_slice(viewport.as_bytes());
        bytes
    }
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
enum Boundary {
    Ground,
    Utf8(u8),
    Escape,
    Intermediate,
    Csi,
    String { osc: bool, escaped: bool },
}

impl Boundary {
    fn advance(self, byte: u8) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size { cols: 80, rows: 24 };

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
    fn a_return_restores_the_colours_of_the_history_and_none_past_their_cells() {
        // The last colour of the history is still open when the screen starts.
        let output = format!("{STYLED}\x1b[45mopen\r\nfour\r\nrows\r\nof\x1b[m\r\nscreen");
        let mut screen = printed(NARROW, &output);
        let returned = view(&screen.snapshot(MAX_HISTORY, LIMIT), NARROW);
        assert!(returned.scrollback_len() > 7, "the styled rows are history");
        assert_eq!(rows(returned), rows(screen.parser.screen().clone()));
    }

    #[test]
    fn probe_the_frames_before_draw_what_the_base_sends() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/terminal/returned-history.before.json"
        ))
        .unwrap();
        let size = serde_json::from_value(fixture["size"].clone()).unwrap();
        let mut screen = printed(size, fixture["output"].as_str().unwrap());
        assert_eq!(
            String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap(),
            fixture["snapshot"].as_str().unwrap()
        );
    }

    /// ui/e2e/terminal-return.spec.ts loads the same snapshot into the page.
    #[test]
    fn a_return_sends_what_the_page_case_loads() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/terminal/returned-history.json"
        ))
        .unwrap();
        let size = serde_json::from_value(fixture["size"].clone()).unwrap();
        let mut screen = printed(size, fixture["output"].as_str().unwrap());
        assert_eq!(
            String::from_utf8(screen.snapshot(MAX_HISTORY, LIMIT)).unwrap(),
            fixture["snapshot"].as_str().unwrap()
        );
    }

    #[test]
    fn a_return_to_the_alternate_screen_keeps_the_history_under_it() {
        let output = format!("{STYLED}one\r\ntwo\r\nthree\r\n\x1b[?1049h\x1b[H\x1b[35mfull");
        let mut screen = printed(NARROW, &output);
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
        // Of the lines on the screen vt100 itself drops the wraps at a resize.
        let wide = Size {
            cols: 100,
            rows: NARROW.rows,
        };
        screen.resize(wide);
        screen.plain_lines(1_000);
        assert_eq!(
            lines(view(&screen.snapshot(MAX_HISTORY, LIMIT), wide))[..2],
            expected[..2]
        );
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
        let mut screen = printed(NARROW, &output);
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
}
