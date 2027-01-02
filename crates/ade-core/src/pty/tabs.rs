use std::{collections::BTreeSet, fmt::Write as _};

const TAB_WIDTH: u16 = 8;

/// The span vt100 can consume with its own default tabs. Stop before a tab
/// in the pending wrap position, where xterm leaves the cursor in place.
pub(super) fn default_tab_chunk(bytes: &[u8], col: u16, cols: u16) -> usize {
    let mut col = usize::from(col);
    let cols = usize::from(cols);
    let width = usize::from(TAB_WIDTH);
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'\t' if col < cols => col = ((col / width + 1) * width).min(cols - 1),
            b' '..=b'~' => col = if col == cols { 1 } else { col + 1 },
            _ => return index,
        }
    }
    bytes.len()
}

/// One buffer's tab stops. The default stops need no allocation.
pub(super) struct TabStops {
    widest: u16,
    custom: Option<BTreeSet<u16>>,
}

impl TabStops {
    pub fn new(cols: u16) -> Self {
        Self {
            widest: cols,
            custom: None,
        }
    }

    pub fn is_custom(&self) -> bool {
        self.custom.is_some()
    }

    fn custom(&mut self) -> &mut BTreeSet<u16> {
        self.custom
            .get_or_insert_with(|| (0..self.widest).step_by(usize::from(TAB_WIDTH)).collect())
    }

    pub fn set(&mut self, col: u16) {
        self.custom().insert(col);
    }

    pub fn clear(&mut self, col: u16) {
        self.custom().remove(&col);
    }

    pub fn clear_all(&mut self) {
        self.custom = Some(BTreeSet::new());
    }

    pub fn resize(&mut self, cols: u16) {
        self.widest = self.widest.max(cols);
        if let Some(stops) = &mut self.custom {
            // xterm retains hidden stops and fills from the last one at or to
            // the left of the new edge.
            let start = stops.range(..=cols).next_back().copied().unwrap_or(0);
            stops.extend((start..cols).step_by(usize::from(TAB_WIDTH)));
        }
    }

    pub fn destination(&self, col: u16, cols: u16, count: u16, forward: bool) -> Option<u16> {
        if col >= cols {
            // xterm leaves the cursor in its pending wrap position.
            return None;
        }
        let count = usize::from(count.max(1));
        let target = match (&self.custom, forward) {
            (Some(stops), true) => stops
                .range(col + 1..cols)
                .nth(count - 1)
                .copied()
                .unwrap_or(cols - 1),
            (Some(stops), false) => stops
                .range(..col)
                .rev()
                .nth(count - 1)
                .copied()
                .unwrap_or(0),
            (None, true) => (usize::from(col / TAB_WIDTH) + count)
                .saturating_mul(usize::from(TAB_WIDTH))
                .min(usize::from(cols - 1)) as u16,
            (None, false) => usize::from(col.div_ceil(TAB_WIDTH))
                .saturating_sub(count)
                .saturating_mul(usize::from(TAB_WIDTH)) as u16,
        };
        Some(target)
    }

    /// Put the stops in a fresh buffer before its cells and cursor are drawn.
    pub fn write(&self, text: &mut String, cols: u16) {
        let Some(stops) = &self.custom else { return };
        text.push_str("\x1b[3g");
        for col in stops.range(..cols) {
            write!(text, "\x1b[{}G\x1bH", col + 1).expect("writing to a String cannot fail");
        }
        text.push_str("\x1b[1G");
    }
}
