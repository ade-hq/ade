use std::{
    fs::{self, File},
    io::{BufWriter, Write as _},
    path::Path,
};

use serde_json::json;

use super::{MAX_HISTORY, Screen, Size, links};

#[test]
fn export_frames() {
    let arg = |name| std::env::var(name).unwrap();
    let size = Size {
        cols: arg("ADE_FRAME_COLS").parse().unwrap(),
        rows: arg("ADE_FRAME_ROWS").parse().unwrap(),
    };
    let bytes = fs::read(arg("ADE_FRAME_BYTES")).unwrap();
    let ends: Vec<usize> =
        serde_json::from_slice(&fs::read(arg("ADE_FRAME_ENDS")).unwrap()).unwrap();
    let mut screen = Screen::new(size, MAX_HISTORY);
    let out = arg("ADE_FRAME_RESULT");
    let mut grids = BufWriter::new(File::create(Path::new(&out).join("grids.jsonl")).unwrap());
    let mut next = 0;
    for end in ends {
        assert!(end > next && end <= bytes.len(), "frame boundary");
        screen.render(0, end as u64, &bytes[next..end], size);
        next = end;
        let native = screen.parser.screen();
        let mut nonblank = Vec::new();
        for row in 0..size.rows {
            for col in 0..size.cols {
                let cell = native.cell(row, col).unwrap();
                let glyph = links::bare(cell.contents().to_owned());
                let width = if cell.is_wide_continuation() {
                    0
                } else if cell.is_wide() {
                    2
                } else {
                    1
                };
                if width != 1 || (!glyph.is_empty() && glyph != " ") {
                    let index = usize::from(row) * usize::from(size.cols) + usize::from(col);
                    nonblank.push((index, glyph, width));
                }
            }
        }
        let frame = json!([
            end,
            native.cursor_position(),
            native.alternate_screen(),
            nonblank
        ]);
        serde_json::to_writer(&mut grids, &frame).unwrap();
        grids.write_all(b"\n").unwrap();
    }
    fs::write(
        Path::new(&out).join("snapshot.bin"),
        screen.snapshot(MAX_HISTORY, 2 * 1024 * 1024),
    )
    .unwrap();
}
