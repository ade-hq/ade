//! What a change of size does to the lines of a terminal.
//!
//! vt100 cuts the rows on the screen at a narrower width and forgets which of
//! them a line goes on in. The page's xterm.js wraps the lines again, and a
//! program that draws in place counts on the rows of the terminal it runs in.
//! So this follows xterm 6 step by step (`Buffer.resize`, `BufferReflow.ts`),
//! with what looks odd in it: the line with the cursor is left to the program,
//! and rows under the cursor give way while there is no history.

use std::{collections::VecDeque, fmt::Write as _, num::NonZeroU16};

use super::{
    links::{GAP, is_gap, off},
    screen::{CONTINUED, Style},
};
use crate::wire::common::Size;

/// The most rows of the history one change of size goes through, and the most
/// cells, so that it stays quick after a file without line ends. The cells are
/// counted at the present width; rows from a wider time hold more. Past them a
/// line keeps the rows it is stored in.
const REACH: usize = 1_000;
const REACH_CELLS: usize = 64 * 1_024;

pub(super) fn resize<C: vt100::Callbacks>(parser: &mut vt100::Parser<C>, size: Size) {
    let (rows, cols) = parser.screen().size();
    let old = Size {
        cols: cols.get(),
        rows: rows.get(),
    };
    if old == size {
        return;
    }
    let width = usize::from(size.cols);
    let style = parser.screen().attributes_formatted();
    // The screen of a full-screen program, which covers the normal one.
    let over = parser.screen().alternate_screen().then(|| {
        let over = Shown::take(parser);
        parser.process(b"\x1b[?47l");
        over
    });
    let mut shown = Shown::take(parser);
    let saved_style = parser.screen().attributes_formatted();

    // Looking at a row of the history widens it to the screen and drops its
    // wrap mark, so the screen is one column wide while the rows are read.
    parser.set_size(rows, NonZeroU16::MIN);
    let screen = parser.screen_mut();
    let history = screen.scrollback_len();
    let reach = (REACH_CELLS / usize::from(old.cols))
        .max(2 * usize::from(old.rows.max(size.rows)))
        .min(REACH)
        .min(usize::from(u16::MAX - old.rows))
        .min(history);
    // The line on top of the screen can go on over the edge. Where it does not
    // wrap again, its rows stay in the history as they are, whole, unless some
    // of them come down.
    let (upper, lower) = shown.rows.split_at(usize::from(shown.cursor.0) + 1);
    let stays = size.cols == old.cols || upper.iter().skip(1).all(|row| row.joined);
    // Rows that can come down onto the screen: one for each that is added to it
    // while the cursor is in the last one, and one for each that a wider line
    // gives up.
    let mut wanted = 0;
    if lower.is_empty() {
        wanted += usize::from(size.rows.saturating_sub(old.rows));
    }
    if size.cols > old.cols {
        let joined = |rows: &[Row]| rows.iter().filter(|row| row.joined).count();
        let line = lower.iter().take_while(|row| row.joined).count();
        wanted += joined(&lower[line..]);
        if !stays {
            wanted += joined(upper);
        }
    }
    let above = if stays { wanted.min(reach) } else { reach };
    let mut rows = line_before(screen, 0, true, above);
    let mut taken = rows.len();
    let mut edge = taken;
    if let Some(first) = shown.rows.first_mut() {
        first.joined = edge > 0;
    }
    // The history can hold that line in rows of an earlier width. None of it is
    // cut off, and no more rows come down than would have with their ends cut.
    let cols = usize::from(old.cols);
    let mut more = 0;
    if stays {
        wanted -= edge;
        rows = fit(&rows, width);
        more = rows.len() - edge;
        edge = rows.len();
    } else if rows.iter().any(|row| row.cells.len() != cols) {
        let next = shown.rows.iter().skip(1);
        let on = 1 + next.take_while(|row| row.joined).count();
        rows.extend(shown.rows.drain(..on));
        rows = wrap(&cells(&rows), cols);
        rows.resize_with(rows.len().max(on), || Row {
            cells: Vec::new(),
            joined: true,
        });
        edge = rows.len() - on;
    }
    if !stays && size.cols > old.cols {
        wanted += edge;
    }
    rows.append(&mut shown.rows);

    let mut lines = Vec::new();
    while taken < reach && lines.len() < wanted {
        let line = line_before(screen, taken, false, reach);
        taken += line.len();
        drop(lines.splice(0..0, wrap(&cells(&line), width)));
    }

    let unread = history - taken;
    let base = unread + lines.len() + edge;
    let mut buffer = Buffer {
        fixed: unread + more,
        above: unread + lines.len(),
        rows,
        base,
        cursor: usize::from(shown.cursor.0),
        saved: base + usize::from(shown.saved.0),
    };
    buffer.set_height(old.rows, size.rows);
    if size.cols > old.cols {
        buffer.widen(width, usize::from(size.rows));
    } else if size.cols < old.cols {
        buffer.narrow(width, usize::from(size.rows));
    }

    // vt100 gives rows of the history back only to a taller screen, and to every
    // taller screen, cut to its width. So this one takes the rows that were
    // read, and for what it still grows by there are blank ones to take.
    let read = u16::try_from(taken).expect("within the reach");
    let taller = old.rows + read;
    parser.set_size(
        NonZeroU16::new(taller).expect("validated PTY rows"),
        NonZeroU16::MIN,
    );
    let blank = "\n".repeat(usize::from(size.rows.saturating_sub(taller)));
    parser.process(format!("\x1b[m\x1b[2J\x1b[{taller}H{blank}\x1b[H").as_bytes());
    parser.set_size(
        NonZeroU16::new(size.rows).expect("validated PTY rows"),
        NonZeroU16::new(size.cols).expect("validated PTY columns"),
    );
    let mut text = String::from("\x1b[H");
    lines.append(&mut buffer.rows);
    draw(&lines, width, &mut text);
    buffer.place(&shown, size, &saved_style, &mut text);

    if let Some(mut over) = over {
        // Nothing wraps again here: a full-screen program draws anew.
        if size.cols != old.cols {
            for row in &mut over.rows {
                row.joined = false;
            }
        }
        let mut buffer = Buffer {
            fixed: 0,
            above: 0,
            rows: std::mem::take(&mut over.rows),
            base: 0,
            cursor: usize::from(over.cursor.0),
            saved: usize::from(over.saved.0),
        };
        buffer.set_height(old.rows, size.rows);
        text.push_str("\x1b[?47h\x1b[m\x1b[H\x1b[2J");
        draw(&buffer.rows[buffer.base..], width, &mut text);
        buffer.place(&over, size, &saved_style, &mut text);
    }
    text.push_str(&style);
    parser.process(text.as_bytes());
}

#[derive(Clone, Default)]
struct Row {
    cells: Vec<vt100::Cell>,
    /// The line of the row above goes on here.
    joined: bool,
}

impl Row {
    fn starts_wide(&self) -> bool {
        self.cells.first().is_some_and(vt100::Cell::is_wide)
    }
}

/// What a screen shows and where its cursors are, as row and column.
struct Shown {
    rows: Vec<Row>,
    cursor: (u16, u16),
    saved: (u16, u16),
    /// The program counts rows from its scroll region.
    origin: bool,
}

impl Shown {
    /// Leaves the cursor and the style as the program has saved them, and the
    /// scroll region for the change of size to reset.
    fn take<C: vt100::Callbacks>(parser: &mut vt100::Parser<C>) -> Self {
        let screen = parser.screen();
        let (height, _) = screen.size();
        let mut joined = false;
        let rows = (0..height.get())
            .map(|row| Row {
                cells: stored(screen, row),
                joined: std::mem::replace(&mut joined, screen.row_wrapped(row)),
            })
            .collect();
        let cursor = screen.cursor_position();
        // vt100 does not tell the mode, only where home is in it, and it saves
        // the mode with the cursor.
        parser.process(b"\x1b[2;3r\x1b[H");
        let origin = parser.screen().cursor_position().0 == 1;
        parser.process(b"\x1b8");
        Self {
            rows,
            cursor,
            saved: parser.screen().cursor_position(),
            origin,
        }
    }
}

/// A row to the end it is stored with.
fn stored(screen: &vt100::Screen, row: u16) -> Vec<vt100::Cell> {
    (0..=u16::MAX)
        .map_while(|column| screen.cell(row, column).cloned())
        .collect()
}

/// The rows of a line that ends in the history `newer` rows before its end, none
/// of them more than `reach` rows before it. An `open` line is one that goes on
/// after them; without one there are no rows.
fn line_before(screen: &mut vt100::Screen, newer: usize, open: bool, reach: usize) -> Vec<Row> {
    let mut rows = VecDeque::new();
    for offset in newer + 1..=reach {
        screen.set_scrollback(offset);
        if !screen.row_wrapped(0) && (open || !rows.is_empty()) {
            break;
        }
        rows.push_front(Row {
            cells: stored(screen, 0),
            joined: true,
        });
    }
    if let Some(first) = rows.front_mut() {
        first.joined = false;
    }
    rows.into()
}

/// The cells of a line. vt100 marks a wrap only after text in the last column,
/// so every row but the last is full, or full but for a gap before a wide
/// character, which is not part of the line.
fn cells(line: &[Row]) -> Vec<vt100::Cell> {
    let mut cells = Vec::new();
    for (index, row) in line.iter().enumerate() {
        let gap = !off("cells")
            && row.cells.last().is_some_and(is_gap)
            && line.get(index + 1).is_some_and(Row::starts_wide);
        cells.extend_from_slice(&row.cells[..row.cells.len() - usize::from(gap)]);
    }
    cells
}

fn has_text(cell: &vt100::Cell) -> bool {
    cell.has_contents() && (off("text") || !is_gap(cell))
}

/// Cells up to the last one with text. A background alone does not count.
fn text_width(cells: &[vt100::Cell]) -> usize {
    cells
        .iter()
        .rposition(|cell| has_text(cell) || cell.is_wide_continuation())
        .map_or(0, |last| last + 1)
}

/// What a row of `cols` has room for, without half a wide character.
fn fitting(cells: &[vt100::Cell], cols: usize) -> &[vt100::Cell] {
    let end = cells.len().min(cols);
    let half = end > 0 && cells[end - 1].is_wide();
    &cells[..end - usize::from(half)]
}

/// A line in rows of `cols`.
fn wrap(cells: &[vt100::Cell], cols: usize) -> Vec<Row> {
    let mut rest = &cells[..text_width(cells)];
    let mut rows = Vec::new();
    if rest.len() <= cols {
        // A background that runs on to the edge ends there and does not wrap.
        rest = fitting(cells, cols);
    }
    loop {
        let end = fitting(rest, cols).len().max(1).min(rest.len());
        let (row, next) = rest.split_at(end);
        rows.push(Row {
            cells: row.to_vec(),
            joined: !rows.is_empty(),
        });
        rest = next;
        if rest.is_empty() {
            return rows;
        }
    }
}

/// Rows of a line with those wider than `cols` wrapped to it. Where that leaves
/// a short row it is the first, the farthest from the rest of the line.
fn fit(rows: &[Row], cols: usize) -> Vec<Row> {
    let wide = |row: &Row| row.cells.len() > cols;
    let mut fitted = Vec::with_capacity(rows.len());
    for run in rows.chunk_by(|row, next| wide(row) == wide(next)) {
        if !run.iter().any(wide) {
            fitted.extend_from_slice(run);
            continue;
        }
        let cells = cells(run);
        let short = cells.len() % cols;
        // Not between the two halves of a wide character.
        let half = cells[short].is_wide_continuation();
        let (short, full) = cells.split_at(short + usize::from(half));
        if !short.is_empty() {
            fitted.extend(wrap(short, cols));
        }
        fitted.extend(wrap(full, cols));
    }
    for row in fitted.iter_mut().skip(1) {
        row.joined = true;
    }
    fitted
}

/// Draws rows from the top of an empty screen, in and with the default style.
/// Those that do not fit scroll into the history.
fn draw(rows: &[Row], cols: usize, text: &mut String) {
    let mut style = Style::default();
    let mut wraps = false;
    for (index, row) in rows.iter().enumerate() {
        let cells = fitting(&row.cells, cols);
        let first = cells.first();
        if !wraps && index > 0 {
            text.push_str("\r\n");
        } else if wraps && !first.is_some_and(has_text) {
            first
                .map_or_else(Style::default, Style::of)
                .follow(&mut style, text);
            text.push_str(CONTINUED);
        }
        let mut column = 0;
        while let Some(cell) = cells.get(column) {
            let look = Style::of(cell);
            if has_text(cell) {
                look.follow(&mut style, text);
                text.push_str(cell.contents());
                column += 1 + usize::from(cell.is_wide());
                continue;
            }
            let blank = cells[column..]
                .iter()
                .take_while(|cell| !has_text(cell) && Style::of(cell) == look)
                .count();
            if look != Style::default() {
                look.follow(&mut style, text);
                push(text, format_args!("\x1b[{blank}X"));
            }
            column += blank;
            if column < cells.len() {
                push(text, format_args!("\x1b[{blank}C"));
            }
        }
        // A row whose next one starts with a wide character can end early.
        let next = rows.get(index + 1).filter(|next| next.joined);
        wraps = next.is_some()
            && !(off("reflow") && text_width(cells) != cols && next.is_some_and(Row::starts_wide));
        if wraps && text_width(cells) != cols {
            let last = cells.get(cols - 1);
            last.map_or_else(Style::default, Style::of)
                .follow(&mut style, text);
            let gap = next.is_some_and(Row::starts_wide) || last.is_some_and(is_gap);
            push(
                text,
                format_args!("\x1b[{cols}G{}", if gap { GAP } else { " " }),
            );
        }
    }
    Style::default().follow(&mut style, text);
}

fn push(text: &mut String, sequence: std::fmt::Arguments<'_>) {
    text.write_fmt(sequence)
        .expect("writing to a String cannot fail");
}

/// The rows of a terminal, counted from the start of its history.
struct Buffer {
    /// How many rows stay in the history whatever happens.
    fixed: usize,
    /// Rows before `rows`.
    above: usize,
    rows: Vec<Row>,
    /// The first row of the screen.
    base: usize,
    /// The row of the cursor on the screen.
    cursor: usize,
    /// The row of the saved cursor.
    saved: usize,
}

impl Buffer {
    fn count(&self) -> usize {
        self.above + self.rows.len()
    }

    /// Whether the cursor is in these of `rows`.
    fn has_cursor(&self, rows: &std::ops::Range<usize>) -> bool {
        (self.above + rows.start..self.above + rows.end).contains(&(self.base + self.cursor))
    }

    fn set_height(&mut self, old: u16, new: u16) {
        let height = usize::from(new);
        let mut pulled = 0;
        for _ in old..new {
            // Rows come back from the history only while the cursor is in the
            // last row.
            if self.base > self.fixed && self.count() <= self.base + self.cursor + pulled + 1 {
                self.base -= 1;
                pulled += 1;
            } else {
                self.rows.push(Row::default());
            }
        }
        for _ in new..old {
            if self.count() > self.base + self.cursor + 1 {
                self.rows.pop();
            } else {
                self.base += 1;
            }
        }
        self.cursor = self.cursor.min(height - 1) + pulled;
    }

    fn widen(&mut self, cols: usize, height: usize) {
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut removed = 0;
        let mut start = 0;
        while start < self.rows.len() {
            let end = (start + 1..self.rows.len())
                .find(|&row| !self.rows[row].joined)
                .unwrap_or(self.rows.len());
            let line = &self.rows[start..end];
            if line.len() == 1 || self.has_cursor(&(start..end)) {
                rows.extend_from_slice(line);
            } else {
                let wrapped = wrap(&cells(line), cols);
                removed += line.len().saturating_sub(wrapped.len());
                rows.extend(wrapped);
            }
            start = end;
        }
        self.rows = rows;
        for _ in 0..removed {
            if self.base > self.fixed {
                self.base -= 1;
                continue;
            }
            self.cursor = self.cursor.saturating_sub(1);
            if self.count() < self.base + height {
                self.rows.push(Row::default());
            }
        }
        self.saved = self.saved.saturating_sub(removed);
    }

    fn narrow(&mut self, cols: usize, height: usize) {
        // New rows wait beside the row they follow: xterm counts in the old
        // rows until it is through.
        let mut added = VecDeque::new();
        let mut end = self.rows.len();
        while end > 0 {
            let start = self.rows[..end]
                .iter()
                .rposition(|row| !row.joined)
                .unwrap_or(0);
            let line = start..end;
            if (line.len() > 1 || text_width(&self.rows[start].cells) > cols)
                && !self.has_cursor(&line)
            {
                let mut wrapped = wrap(&cells(&self.rows[line.clone()]), cols);
                let more = wrapped.len().saturating_sub(line.len());
                wrapped.resize_with(line.len() + more, || Row {
                    cells: Vec::new(),
                    joined: true,
                });
                added.push_front((end, wrapped.split_off(line.len())));
                drop(self.rows.splice(line, wrapped));
                for _ in 0..more {
                    if self.base == 0 && self.cursor + 1 < height {
                        self.cursor += 1;
                        self.rows.pop();
                    } else {
                        self.base += 1;
                    }
                }
                self.saved = (self.saved + more).min(self.base + height - 1);
            }
            end = start.min(self.rows.len());
        }
        for (index, row) in std::mem::take(&mut self.rows).into_iter().enumerate() {
            self.rows.push(row);
            while added.front().is_some_and(|(end, _)| *end == index + 1) {
                self.rows
                    .extend(added.pop_front().into_iter().flat_map(|(_, rows)| rows));
            }
        }
        self.rows
            .extend(added.into_iter().flat_map(|(_, rows)| rows));
    }

    /// Puts both cursors back into the columns they had.
    fn place(&self, shown: &Shown, size: Size, saved_style: &str, text: &mut String) {
        let last = usize::from(size.rows - 1);
        let saved = self.saved.saturating_sub(self.base).min(last) + 1;
        let column = |column: u16| column.min(size.cols - 1) + 1;
        push(
            text,
            format_args!(
                "\x1b[{saved};{}H{saved_style}\x1b7\x1b[?6{}\x1b[{};{}H",
                column(shown.saved.1),
                if shown.origin { 'h' } else { 'l' },
                self.cursor + 1,
                column(shown.cursor.1),
            ),
        );
    }
}
