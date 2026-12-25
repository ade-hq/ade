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
pub const GAP: &str = " \u{e0fff}";

const CLOSE: &str = "\x1b]8;;\x1b\\";

#[derive(Default)]
pub struct Links {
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
            return (drawn.len() <= room).then_some(Cow::Borrowed(drawn));
        }
        let mut output = String::with_capacity(drawn.len().min(room));
        let whole = self.write_to(&mut output, drawn, room);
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
                output.extend(rest[..length].chars().filter(|sign| !is_mark(*sign)));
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

pub fn is_mark(sign: char) -> bool {
    (HIGH..END).contains(&u32::from(sign))
}

/// Whether a character goes into the cell of the one before it.
pub fn joins(sign: char) -> bool {
    sign.width() == Some(0)
}

/// Whether a character takes two cells. Its width is looked up only where one
/// can: not in Latin or Cyrillic text, and not in what draws boxes and arrows.
pub fn is_wide(sign: char) -> bool {
    match sign {
        ..'\u{1100}' | '\u{2000}'..'\u{231a}' | '\u{2400}'..'\u{25fd}' => false,
        _ => sign.width() > Some(1),
    }
}

pub fn is_gap(cell: &vt100::Cell) -> bool {
    cell.contents() == GAP
}

/// Text without the marks of links and the gaps before wide characters.
pub fn bare(text: String) -> String {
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
    text.replace(is_mark, "")
}

/// Sequences of vt100 that draw cells, with its gaps as empty cells. A wide
/// character after one wraps by itself. Another one needs the blank to wrap.
pub fn draw_gaps(drawn: String) -> String {
    if !drawn.contains(GAP) {
        return drawn;
    }
    fill_gaps(&drawn, |rest| {
        let next = after_styles(rest).chars().next();
        if next.is_some_and(|sign| !sign.is_control() && !is_wide(sign)) {
            super::screen::CONTINUED_WIDE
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
