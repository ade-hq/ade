use std::{fs, hint::black_box, path::Path, time::Instant};

use serde_json::json;

use super::{MAX_HISTORY, Screen, Size, links};

fn render(output: &[u8], size: Size) -> Screen {
    let mut screen = Screen::new(size, MAX_HISTORY);
    let mut end = 0;
    for chunk in output.chunks(8 * 1024) {
        end += chunk.len() as u64;
        screen.render(0, end, chunk, size);
    }
    screen
}

#[test]
fn export_screens() {
    let input = std::env::var("ADE_1002_INPUT").unwrap();
    let result = std::env::var("ADE_1002_RESULT").unwrap();
    let path = Path::new(&result);
    fs::create_dir_all(path).unwrap();
    let cases = fs::read_to_string(Path::new(&input).join("cases.tsv")).unwrap();
    for line in cases.lines() {
        let mut fields = line.split('\t');
        let id = fields.next().unwrap();
        let filename = fields.next().unwrap();
        let cols: u16 = fields.next().unwrap().parse().unwrap();
        let rows: u16 = fields.next().unwrap().parse().unwrap();
        let output = fs::read(Path::new(&input).join(filename)).unwrap();
        let screen = render(&output, Size { cols, rows });
        let native = screen.parser.screen();
        let cells: Vec<_> = (0..rows)
            .map(|row| {
                (0..cols)
                    .map(|col| {
                        let cell = native.cell(row, col).unwrap();
                        let text = links::bare(cell.contents().to_owned());
                        let width = if cell.is_wide_continuation() {
                            0
                        } else if cell.is_wide() {
                            2
                        } else {
                            1
                        };
                        (if text == " " { String::new() } else { text }, width)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        fs::write(
            path.join(format!("{id}.json")),
            serde_json::to_vec(&json!({
                "cells": cells,
                "cursor": native.cursor_position(),
                "alternate": native.alternate_screen()
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            path.join(format!("{id}.bin")),
            screen.snapshot(MAX_HISTORY, 2 * 1024 * 1024),
        )
        .unwrap();
        println!("screen exported {id} at {cols}x{rows}");
    }
}

#[test]
fn measure_rendering() {
    let input = std::env::var("ADE_1002_INPUT").unwrap();
    let path = Path::new(&input);
    let size = Size {
        cols: 294,
        rows: 54,
    };
    let plain = b"completed assembling a build for the release branch\r\n".repeat(4096);
    let tabbed_line = format!("{}\r\n", "x\t".repeat(36));
    let tabs = tabbed_line.repeat(54).into_bytes();
    let capture = fs::read(path.join("antigravity.bin")).unwrap();
    let linked = fs::read(path.join("ultraviolet.bin")).unwrap();
    for (id, data) in [
        ("plain", plain),
        ("tabs", tabs),
        ("capture", capture),
        ("ultraviolet", linked),
    ] {
        let runs = (3 * 1024 * 1024 / data.len()).max(10);
        black_box(render(&data, size));
        let start = Instant::now();
        for _ in 0..runs {
            black_box(render(black_box(&data), size));
        }
        let nanos = start.elapsed().as_nanos();
        println!("ADE1002_SPEED {id} {} {nanos}", runs * data.len());
    }
}
