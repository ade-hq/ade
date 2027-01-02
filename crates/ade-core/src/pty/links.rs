//! The addresses behind the labels a program links with OSC 8.
//!
//! vt100 has no place for a link, but it keeps the zero-width characters that
//! follow a character in its cell. So every cell of a label carries the number
//! of its link in two characters that Unicode has reserved and never assigned.
//! They stay with the text when it scrolls, wraps again, is erased or painted
//! over. They never leave the core: whatever reads text from the screen takes
//! it through `Links::write` or `bare`. A program's own ones are dropped before
//! the screen, so it cannot make a link with them.
//!
//! One of these characters alone, behind a blank, marks a cell of the last
//! column that a wide character had no room in (`GAP`).

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use unicode_width::UnicodeWidthChar as _;

use super::screen::Boundary;

/// The longest address that is kept. A longer one is no link at all rather
/// than a wrong one.
const LONGEST: usize = 8 * 1024;
/// What the addresses of one terminal may take. The oldest go first, and
/// their labels stay as plain text.
const ALL: usize = 2 * 1024 * 1024;
/// What keeping an address takes beside its text, roughly.
const ENTRY: usize = 64;

/// The first of the two characters is from `HIGH..LOW`, the other from
/// `LOW..END`.
const HIGH: u32 = 0xe_0200;
const LOW: u32 = 0xe_0800;
const END: u32 = 0xe_1000;
const LOWS: u32 = END - LOW;

/// What stands in the last column of a row where a wide character had no room
/// and went to the next one. xterm leaves that cell empty and joins the rows.
/// vt100 joins them only after text in that column, so the core puts this there
/// before the character. For every reader the cell is empty, as in xterm.
pub(super) const GAP: &str = " \u{e0fff}";

/// A zero-width, unassigned character in the variation selector range. It
/// preserves VS16 without triggering vt100's emoji-presentation widening.
pub(super) const VS16_MARK: char = '\u{e01ff}';
pub(super) const VS16: char = '\u{fe0f}';

const CLOSE: &str = "\x1b]8;;\x1b\\";

#[derive(Default)]
pub(super) struct Links {
    /// The OSC sequence that is being read, up to a length no link reaches.
    sequence: Vec<u8>,
    /// What marks a cell as part of the link that is open now.
    mark: String,
    /// Addresses by number, from `first` on.
    addresses: VecDeque<Arc<str>>,
    first: u32,
    numbers: HashMap<Arc<str>, u32>,
    bytes: usize,
}

impl Links {
    pub fn start_sequence(&mut self) {
        self.sequence.clear();
    }

    pub fn push(&mut self, byte: u8) {
        // Terminals leave control characters out of a sequence.
        if byte >= b' ' && self.sequence.len() <= 2 * LONGEST {
            self.sequence.push(byte);
        }
    }

    /// Opens or closes a link if the sequence that ended is one.
    pub fn end_sequence(&mut self) {
        let sequence = std::mem::take(&mut self.sequence);
        if let Some(link) = sequence.strip_prefix(b"8;") {
            if sequence.len() > 2 * LONGEST {
                self.close();
            } else if let Some(split) = link.iter().position(|byte| *byte == b';') {
                let (parameters, address) = (&link[..split], &link[split + 1..]);
                if !address.is_empty() {
                    self.mark = self.open(address).unwrap_or_default();
                } else if parameters.trim_ascii().is_empty() {
                    self.close();
                }
            }
        }
        self.sequence = sequence;
        self.sequence.clear();
    }

    pub fn close(&mut self) {
        self.mark.clear();
    }

    fn open(&mut self, address: &[u8]) -> Option<String> {
        let address = std::str::from_utf8(address).ok()?;
        // A mark in an address would leave the core with it.
        if address.len() > LONGEST
            || address.contains(|sign: char| is_mark(sign) || sign.is_control())
        {
            return None;
        }
        let number = match self.numbers.get(address) {
            Some(&number) => number,
            None => self.add(address.into())?,
        };
        [HIGH + number / LOWS, LOW + number % LOWS]
            .into_iter()
            .map(char::from_u32)
            .collect()
    }

    /// No number is used twice: an old label would get a new address.
    fn add(&mut self, address: Arc<str>) -> Option<u32> {
        let number = self.first + u32::try_from(self.addresses.len()).ok()?;
        if number / LOWS >= LOW - HIGH {
            return None;
        }
        self.bytes += address.len() + ENTRY;
        self.numbers.insert(Arc::clone(&address), number);
        self.addresses.push_back(address);
        while self.bytes > ALL {
            let oldest = self.addresses.pop_front()?;
            self.first += 1;
            self.bytes -= oldest.len() + ENTRY;
            self.numbers.remove(&oldest);
        }
        Some(number)
    }

    /// What marks the text that is printed now. Empty without an open link.
    pub fn mark(&self) -> &str {
        &self.mark
    }

    /// The number and the address in the marks of a cell, if it is still kept.
    fn of(&self, cell: &str) -> Option<(u32, &str)> {
        let mut marks = cell
            .chars()
            .map(u32::from)
            .skip_while(|sign| !(HIGH..LOW).contains(sign));
        let (high, low) = (marks.next()?, marks.next()?);
        let number = (high - HIGH) * LOWS + low.checked_sub(LOW).filter(|low| *low < LOWS)?;
        let index = usize::try_from(number.checked_sub(self.first)?).ok()?;
        Some((number, self.addresses.get(index)?))
    }

    /// Text and sequences that draw cells, with the links the marks stand for.
    /// None is open at the end. Nothing if that takes more than `room` bytes:
    /// cells that go back and forth between two long addresses would take
    /// hundreds of megabytes.
    pub fn write<'a>(&self, drawn: &'a str, room: usize) -> Option<Cow<'a, str>> {
        if self.addresses.is_empty() {
            if drawn.contains(VS16_MARK) {
                let drawn = drawn.replace(VS16_MARK, "\u{fe0f}");
                return (drawn.len() <= room).then_some(Cow::Owned(drawn));
            }
            return (drawn.len() <= room).then_some(Cow::Borrowed(drawn));
        }
        let mut output = String::with_capacity(drawn.len().min(room));
        let whole = self.write_to(&mut output, drawn, room);
        #[cfg(test)]
        tests::WRITTEN.set(tests::WRITTEN.get() + output.len());
        whole.then_some(Cow::Owned(output))
    }

    /// Whether all of it had room.
    fn write_to(&self, output: &mut String, drawn: &str, room: usize) -> bool {
        let mut boundary = Boundary::Ground;
        let mut shown = None;
        let mut rest = drawn;
        while let Some(sign) = rest.chars().next() {
            let mut length = sign.len_utf8();
            if boundary == Boundary::Ground && !sign.is_control() {
                length += rest[length..]
                    .chars()
                    .take_while(|sign| joins(*sign))
                    .map(char::len_utf8)
                    .sum::<usize>();
                let link = self.of(&rest[..length]);
                if link.map(|(number, _)| number) != shown {
                    // Without an address this closes the one before.
                    let address = link.map_or("", |(_, address)| address);
                    if output.len() + address.len() + CLOSE.len() > room {
                        return false;
                    }
                    open(address, output);
                    shown = link.map(|(number, _)| number);
                }
                output.extend(rest[..length].chars().filter_map(visible_sign));
            } else {
                boundary = rest.as_bytes()[..length]
                    .iter()
                    .fold(boundary, |boundary, byte| boundary.advance(*byte));
                output.push(sign);
            }
            if output.len() > room {
                return false;
            }
            rest = &rest[length..];
        }
        if shown.is_some() {
            output.push_str(CLOSE);
        }
        output.len() <= room
    }

    /// Opens the link again that the program has open.
    pub fn write_open(&self, output: &mut String) {
        if let Some((_, address)) = self.of(&self.mark) {
            open(address, output);
        }
    }
}

fn open(address: &str, output: &mut String) {
    for part in ["\x1b]8;;", address, "\x1b\\"] {
        output.push_str(part);
    }
}

pub(super) fn is_mark(sign: char) -> bool {
    sign == VS16_MARK || (HIGH..END).contains(&u32::from(sign))
}

fn visible_sign(sign: char) -> Option<char> {
    if sign == VS16_MARK {
        Some(VS16)
    } else {
        (!is_mark(sign)).then_some(sign)
    }
}

/// Whether a character goes into the cell of the one before it.
pub(super) fn joins(sign: char) -> bool {
    sign.width() == Some(0)
}

/// Whether a character takes two cells. Its width is looked up only where one
/// can: not in Latin or Cyrillic text, and not in what draws boxes and arrows.
pub(super) fn is_wide(sign: char) -> bool {
    match sign {
        ..'\u{1100}' | '\u{2000}'..'\u{231a}' | '\u{2400}'..'\u{25fd}' => false,
        _ => sign.width() > Some(1),
    }
}

pub(super) fn is_gap(cell: &vt100::Cell) -> bool {
    cell.contents() == GAP
}

/// Text without the marks of links and the gaps before wide characters.
pub(super) fn bare(text: String) -> String {
    if !text.contains(is_mark) {
        return text;
    }
    let text = fill_gaps(&text, |rest| {
        let next = rest.chars().next();
        // Between other characters it holds a column.
        if next.is_none_or(|sign| sign == '\n' || is_wide(sign)) {
            ""
        } else {
            " "
        }
    });
    text.chars().filter_map(visible_sign).collect()
}

/// Sequences of vt100 that draw cells, with its gaps as empty cells. A wide
/// character after one wraps by itself. Another one needs the blank to wrap.
pub(super) fn draw_gaps(drawn: String) -> String {
    if !drawn.contains(GAP) {
        return drawn;
    }
    fill_gaps(&drawn, |rest| {
        let next = after_styles(rest).chars().next();
        if next.is_some_and(|sign| !sign.is_control() && !is_wide(sign)) {
            " "
        } else {
            // In the last column the cursor stays where it is.
            "\x1b[X\x1b[C"
        }
    })
}

/// Text with every gap as `fill` has it for the text behind the gap.
fn fill_gaps(text: &str, fill: impl Fn(&str) -> &'static str) -> String {
    let mut filled = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(GAP) {
        filled.push_str(before);
        filled.push_str(fill(after));
        rest = after;
    }
    filled.push_str(rest);
    filled
}

fn after_styles(mut drawn: &str) -> &str {
    while let Some(rest) = drawn.strip_prefix("\x1b[").and_then(|sequence| {
        let codes = sequence.trim_start_matches(|sign: char| matches!(sign, '0'..=';'));
        codes.strip_prefix('m')
    }) {
        drawn = rest;
    }
    drawn
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{
        super::screen::{Screen, plain as text},
        *,
    };
    use crate::wire::common::Size;

    thread_local! {
        /// The bytes that `Links::write` has written, also in vain.
        pub(super) static WRITTEN: Cell<usize> = const { Cell::new(0) };
    }

    const SIZE: Size = Size { cols: 24, rows: 4 };
    const REPORT: &str = "https://example.com/builds/2041/report.html?view=full;page=2#top";
    const NOTES: &str = "https://example.com/builds/2041/notes.html";

    fn label(address: &str, text: &str) -> String {
        format!("\x1b]8;;{address}\x1b\\{text}{CLOSE}")
    }

    fn print(screen: &mut Screen, output: &str) {
        let head = screen.scan() + output.len() as u64;
        screen.render(0, head, output.as_bytes(), SIZE);
    }

    fn printed(output: &str) -> Screen {
        let mut screen = Screen::new(SIZE, 1_000);
        print(&mut screen, output);
        screen
    }

    fn snapshot(screen: &Screen) -> String {
        let snapshot = String::from_utf8(screen.snapshot(1_000, 2_097_152)).unwrap();
        assert!(!snapshot.contains(is_mark));
        snapshot
    }

    /// Every address of a snapshot with the text behind which it is.
    fn links(snapshot: &str) -> Vec<(&str, String)> {
        snapshot
            .split("\x1b]8;;")
            .skip(1)
            .map(|link| link.split_once("\x1b\\").unwrap())
            .filter(|(address, _)| !address.is_empty())
            .map(|(address, drawn)| (address, text(drawn)))
            .collect()
    }

    #[test]
    fn a_label_keeps_its_address_through_a_return() {
        // The first label is history, the second wraps over the border between
        // the history and the screen, and the others are on the screen.
        let output = [
            "see ",
            &label(REPORT, "the \x1b[32mfull\x1b[m report"),
            " now\r\n",
            &label(NOTES, "a label that goes on in the next row"),
            "\r\nplain ",
            &label(REPORT, "\u{4f60}\u{597d}"),
            &label(NOTES, "e\u{301}"),
            "\r\n\r\n$",
        ]
        .concat();
        let mut screen = printed(&output);
        let expected = [
            (REPORT, "the full report".to_owned()),
            (NOTES, "a label that goes on in ".to_owned()),
            (NOTES, "the next row".to_owned()),
            (REPORT, "\u{4f60}\u{597d}".to_owned()),
            (NOTES, "e\u{301}".to_owned()),
        ];
        assert_eq!(links(&snapshot(&screen)), expected);

        // A narrower terminal wraps the labels again, and a full-screen
        // program that has links of its own ends.
        screen.resize(Size { cols: 12, rows: 4 });
        screen.resize(SIZE);
        print(
            &mut screen,
            &format!("\x1b[?1049h{}", label(REPORT, "over")),
        );
        let over = snapshot(&screen);
        assert_eq!(links(&over).last(), Some(&(REPORT, "over".to_owned())));
        print(&mut screen, "\x1b[?1049l");
        assert_eq!(links(&snapshot(&screen)), expected);
    }

    #[test]
    fn a_label_that_is_painted_over_loses_its_address_there() {
        let mut screen = printed(&label(REPORT, "the full report"));
        print(
            &mut screen,
            &format!("\x1b[5Gnone\x1b[13G{}\x1b[2X", label(NOTES, "x")),
        );
        assert_eq!(
            links(&snapshot(&screen)),
            [
                (REPORT, "the ".to_owned()),
                (REPORT, " rep".to_owned()),
                (NOTES, "x".to_owned()),
            ]
        );
    }

    #[test]
    fn a_link_that_is_open_at_the_return_goes_on_after_it() {
        let screen = printed(&format!("\x1b]8;id=a;{REPORT}\x07the \x1b[m"));
        let open = format!("\x1b]8;;{REPORT}\x1b\\");
        assert!(snapshot(&screen).ends_with(&open));
        // Neither parameters without an address nor a sequence that was
        // broken off closes it. A reset does.
        for (output, stays) in [
            ("\x1b]8;id=a;\x07", true),
            ("\x1b]8;;\x18", true),
            ("\x1b]8;;\x07", false),
            ("\x1bc", false),
        ] {
            let mut screen = printed(&format!("\x1b]8;;{REPORT}\x07the "));
            print(&mut screen, output);
            assert_eq!(snapshot(&screen).ends_with(&open), stays, "{output:?}");
        }
    }

    #[test]
    fn an_address_comes_back_whole_or_not_at_all() {
        let address = |length: usize| format!("https://example.com/{}", "a;".repeat(length / 2));
        for (length, parameters, kept) in [
            (3_000, String::new(), true),
            (9_000, String::new(), false),
            // The end of a sequence this long is cut off.
            (6_000, "p".repeat(12_000), false),
            (100_000, String::new(), false),
        ] {
            let address = address(length);
            let output = format!("\x1b]8;;{NOTES}\x1b\\old\x1b]8;{parameters};{address}\x1b\\new");
            let mut expected = vec![(NOTES, "old".to_owned())];
            if kept {
                expected.push((address.as_str(), "new".to_owned()));
                expected.push((address.as_str(), String::new()));
            }
            let mut screen = printed(&output);
            assert_eq!(links(&snapshot(&screen)), expected, "{length}");
            assert_eq!(screen.plain_lines(10).1, ["oldnew"]);
        }
    }

    #[test]
    fn the_oldest_addresses_give_way_and_no_label_gets_another_one() {
        let address = |number: u32| format!("https://example.com/{number}/{}", "a".repeat(8_000));
        let output: String = (0..400)
            .map(|number| label(&address(number), &format!("report {number}")) + "\r\n")
            .collect();
        let screen = printed(&output);
        let snapshot = snapshot(&screen);
        let links = links(&snapshot);
        assert!((200..300).contains(&links.len()), "{}", links.len());
        for (shown, text) in links {
            let number = text.strip_prefix("report ").unwrap();
            assert_eq!(shown, address(number.parse().unwrap()));
        }
        assert!(text(&snapshot).starts_with("report 0report 1report 2"));
    }

    #[test]
    fn a_program_cannot_print_a_mark() {
        let mut own = Links::default();
        own.sequence.extend(format!("8;;{REPORT}").as_bytes());
        own.end_sequence();
        let mark = own.mark();
        assert_eq!(mark.chars().count(), 2);
        let output = format!("{}\r\na{mark}b", label(REPORT, &format!("one{mark}")));
        // The characters arrive whole and in pieces.
        for piece in [1, 3, 1_000] {
            let mut screen = Screen::new(SIZE, 1_000);
            for bytes in output.as_bytes().chunks(piece) {
                let head = screen.scan() + bytes.len() as u64;
                screen.render(0, head, bytes, SIZE);
            }
            assert_eq!(screen.plain_lines(10).1, ["one", "ab"]);
            assert_eq!(links(&snapshot(&screen)), [(REPORT, "one".to_owned())]);
        }
    }

    #[test]
    fn an_address_with_a_mark_in_it_is_no_link() {
        for mark in ['\u{e0200}', '\u{e0fff}'] {
            let output = label(NOTES, "old") + &label(&format!("{REPORT}{mark}"), "new");
            let mut screen = printed(&output);
            assert_eq!(links(&snapshot(&screen)), [(NOTES, "old".to_owned())]);
            assert_eq!(screen.plain_lines(10).1, ["oldnew"]);
        }
    }

    #[test]
    fn a_snapshot_stops_writing_addresses_at_its_limit() {
        const LIMIT: usize = 100_000;
        // Every cell has another address than the ones beside it. The rows on
        // the screen would take 600 KB with them, and one of the history 200.
        let [one, other] =
            ["a", "b"].map(|name| format!("https://example.com/{}", name.repeat(8_000)));
        let row =
            label(&one, &"a".repeat(24)) + "\r" + &label(&other, &"\x1b[Cb".repeat(12)) + "\r\n";
        let screen = printed(&row.repeat(8));
        WRITTEN.set(0);
        let plain = String::from_utf8(screen.snapshot(1_000, LIMIT)).unwrap();
        let written = WRITTEN.get();
        assert!(
            (LIMIT / 2..=2 * LIMIT).contains(&written),
            "{written} bytes written"
        );
        assert!(links(&plain).is_empty());
        assert_eq!(plain, ["ab"; 3].map(|row| row.repeat(12)).join("\r\n"));

        // What just fits comes back whole.
        let screen = printed(&label(REPORT, "the full report"));
        let whole = screen.snapshot(1_000, LIMIT);
        assert_eq!(screen.snapshot(1_000, whole.len()), whole);
        let less = String::from_utf8(screen.snapshot(1_000, whole.len() - 1)).unwrap();
        assert!(links(&less).is_empty());
    }

    #[test]
    fn an_older_row_without_room_for_its_address_comes_as_text() {
        const ROWS: usize = 2_000;
        let address = |row: usize| format!("https://example.com/{row}/{}", "a".repeat(100));
        let output: String = (0..ROWS)
            .map(|row| label(&address(row), &format!("report {row:04}")) + "\r\n")
            .collect();
        let mut screen = Screen::new(SIZE, ROWS);
        print(&mut screen, &output);
        // Every row with its address takes 300 KB, their text alone 26.
        let snapshot = String::from_utf8(screen.snapshot(ROWS, 200_000)).unwrap();
        assert!(!snapshot.contains(is_mark));
        let every_row: String = (0..ROWS).map(|row| format!("report {row:04}")).collect();
        assert_eq!(text(&snapshot), every_row);
        // The newest rows are the ones that keep it.
        let links = links(&snapshot);
        assert!((1_200..1_300).contains(&links.len()), "{}", links.len());
        for (row, (shown, text)) in (ROWS - links.len()..).zip(links) {
            assert_eq!((shown, text), (&*address(row), format!("report {row:04}")));
        }
    }

    #[test]
    fn a_wide_character_is_what_the_width_table_says() {
        for sign in '\0'..=char::MAX {
            assert_eq!(is_wide(sign), sign.width() > Some(1), "{sign:?}");
        }
    }

    #[test]
    fn a_gap_before_a_wide_character_reaches_no_reader() {
        // The second wide character of both lines has no room in the last
        // column. The first line is history but for its end, and the blank a
        // program printed before the gap is its own.
        let line = "a label with \u{4f60} words, \u{597d} in it";
        let output = format!("{line}\r\n{}\r\n$ ", label(NOTES, line));
        let rows = [
            "a label with \u{4f60} words, ",
            "\u{597d} in it",
            "a label with \u{4f60} words, ",
            "\u{597d} in it",
            "$ ",
        ];
        for piece in [1, 2, 3, 1_000] {
            let mut screen = Screen::new(SIZE, 1_000);
            for bytes in output.as_bytes().chunks(piece) {
                let head = screen.scan() + bytes.len() as u64;
                screen.render(0, head, bytes, SIZE);
            }
            assert_eq!(screen.plain_lines(10).1, rows, "pieces of {piece}");
            let snapshot = snapshot(&screen);
            assert_eq!(printed(&snapshot).plain_lines(10).1, rows);
            assert_eq!(links(&snapshot), [(NOTES, line.to_owned())]);
        }
    }

    #[test]
    fn a_plain_snapshot_has_no_gap() {
        let line = "a label with \u{4f60} words, \u{597d} in it";
        let screen = printed(&format!("\x1b[31m{line}\r\n\x1b[32mend"));
        let plain = format!("{line}\r\nend");
        let snapshot = String::from_utf8(screen.snapshot(1_000, plain.len())).unwrap();
        assert_eq!(snapshot, plain);
    }

    #[test]
    fn a_question_under_a_link_reads_as_one_without() {
        let question = "Run the hooks? e\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307} (y/n)";
        let hooks = "\x1b]7501;id=startup/hooks:state=blocked\x07";
        let mut plain = printed(question);
        let mut linked = printed(&label(NOTES, &format!("{question}{hooks}")));
        assert_eq!(linked.plain_lines(10), plain.plain_lines(10));
        assert_eq!(linked.plain_lines(10).1, [question]);
        assert_eq!(linked.codex_hook_review(), Some(true));
        assert_eq!(text(&snapshot(&linked)), text(&snapshot(&plain)));
    }
}
