use std::{fs, hint::black_box, path::Path, time::Instant};

use serde_json::Value;

use super::{DEFAULT_HISTORY, MAX_HISTORY, Screen, Size};

fn read_fixture(name: &str) -> Value {
    let fixtures = std::env::var("ADE_1002_FIXTURES").unwrap();
    let data = fs::read(Path::new(&fixtures).join(name)).unwrap();
    serde_json::from_slice(&data).unwrap()
}

#[test]
fn export_review_snapshots() {
    let output = std::env::var("ADE_1002_SNAPSHOT_DIR").unwrap();
    let output = Path::new(&output);
    let cases = read_fixture("cursor-edges.json");
    let limit = 2 * 1024 * 1024;
    let mut count = 0;
    for (name, steps) in cases.as_object().unwrap() {
        let folder = output.join(name);
        fs::create_dir_all(&folder).unwrap();
        let size = Size { cols: 8, rows: 4 };
        let mut screen = Screen::new(size, MAX_HISTORY);
        for (index, step) in steps.as_array().unwrap().iter().enumerate() {
            let bytes = step["output"].as_str().unwrap().as_bytes();
            for chunk in bytes.chunks(2) {
                screen.render(0, screen.scan() + chunk.len() as u64, chunk, size);
            }
            fs::write(
                folder.join(format!("{index}.bin")),
                screen.snapshot(MAX_HISTORY, limit),
            )
            .unwrap();
            count += 1;
        }
    }
    let dense = read_fixture("cursor-dense-tabs.json");
    let size: Size = serde_json::from_value(dense["size"].clone()).unwrap();
    let mut screen = Screen::new(size, MAX_HISTORY);
    for line in dense["outputLines"].as_array().unwrap() {
        let bytes = line.as_str().unwrap().as_bytes();
        screen.render(0, screen.scan() + bytes.len() as u64, bytes, size);
    }
    let folder = output.join("dense_backward_tabs_from_the_right_edge");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("0.bin"), screen.snapshot(MAX_HISTORY, limit)).unwrap();
    println!("Exported {} exact core snapshots", count + 1);
}

#[test]
fn measure_review_reader() {
    let size = Size {
        cols: 294,
        rows: 54,
    };
    let plain = b"completed assembling a build for the release branch\r\n".repeat(4096);
    let tabs = format!("{}\r\n", "x\t".repeat(36)).repeat(54).into_bytes();
    let capture = fs::read(std::env::var("ADE_1002_RESUMED_STREAM").unwrap()).unwrap();
    for (name, bytes) in [("plain", plain), ("tabs", tabs), ("resumed", capture)] {
        let runs = (3 * 1024 * 1024 / bytes.len()).max(3);
        let parse = || {
            let mut screen = Screen::new(size, DEFAULT_HISTORY);
            for chunk in bytes.chunks(65_536) {
                screen.render(
                    0,
                    screen.scan() + chunk.len() as u64,
                    black_box(chunk),
                    size,
                );
            }
            black_box(screen);
        };
        parse();
        let start = Instant::now();
        for _ in 0..runs {
            parse();
        }
        println!(
            "ADE1002_R4_SPEED {name} {} {}",
            runs * bytes.len(),
            start.elapsed().as_nanos()
        );
    }
}
