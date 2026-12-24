//! ADE-465, a probe that does not merge: the core's screen beside xterm's own
//! steps, and the cost of a change of size before and after.
#![allow(dead_code)]

mod after;
mod before;

mod wire {
    pub mod common {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Size {
            pub cols: u16,
            pub rows: u16,
        }
    }
    pub mod control {
        pub enum ControlScreen {
            Normal,
            Alternate,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        fmt::Write as _,
        num::NonZeroU16,
        time::{Duration, Instant},
    };

    use serde_json::{Value, json};

    use crate::{after, before, wire::common::Size};

    const LIMIT: usize = 2 * 1024 * 1024;
    const HISTORY: usize = 10_000;
    const ROUNDS: usize = 9;

    fn view(replay: &[u8], size: Size) -> vt100::Screen {
        let mut view = vt100::Parser::new(
            NonZeroU16::new(size.rows).unwrap(),
            NonZeroU16::new(size.cols).unwrap(),
            2 * HISTORY,
        );
        view.process(replay);
        view.screen().clone()
    }

    fn lines(mut screen: vt100::Screen) -> Vec<String> {
        let (height, width) = screen.size();
        let mut lines = vec![String::new()];
        for offset in (0..=screen.scrollback_len()).rev() {
            screen.set_scrollback(offset);
            let shown = if offset == 0 { height.get() } else { 1 };
            for row in 0..shown {
                let mut wide = false;
                for column in 0..width.get() {
                    let cell = screen.cell(row, column).unwrap();
                    if std::mem::replace(&mut wide, cell.is_wide()) {
                        wide = false;
                        continue;
                    }
                    let text = if cell.has_contents() {
                        cell.contents()
                    } else {
                        " "
                    };
                    lines.last_mut().unwrap().push_str(text);
                }
                if !screen.row_wrapped(row) {
                    lines.push(String::new());
                }
            }
        }
        let mut lines: Vec<_> = lines
            .iter()
            .map(|line| line.trim_end().to_owned())
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    fn size_of(value: &Value) -> Size {
        let number = |index: usize| u16::try_from(value[index].as_u64().unwrap()).unwrap();
        Size {
            cols: number(0),
            rows: number(1),
        }
    }

    /// Takes a screen through one scenario and gives the first step at which
    /// it differs from xterm, as its number, what differs and what it shows.
    macro_rules! first_difference {
        ($version:ident, $scenario:expr) => {{
            let scenario: &Value = $scenario;
            let mut size = size_of(&scenario["size"]);
            let mut screen = $version::screen::Screen::new(size, HISTORY);
            let mut found = None;
            for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
                if let Some(output) = step["output"].as_str() {
                    let head = screen.scan() + output.len() as u64;
                    screen.render(0, head, output.as_bytes(), size);
                } else {
                    size = size_of(&step["size"]);
                    screen.resize(size);
                }
                let returned = view(&screen.snapshot(HISTORY, LIMIT), size);
                let shows = json!({
                    "screen": returned.rows(0, size.cols).map(|row| row.trim_end().to_owned()).collect::<Vec<_>>(),
                    "cursor": returned.cursor_position(),
                    "lines": lines(returned),
                });
                let differs: Vec<_> = ["cursor", "screen", "lines"]
                    .into_iter()
                    .filter(|part| shows[part] != step["shows"][part])
                    .collect();
                if !differs.is_empty() {
                    found = Some((index, differs.join("+"), shows));
                    break;
                }
            }
            found
        }};
    }

    fn compare_with_xterm(report: &mut String) {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.tmp/xterm-steps.json");
        let scenarios: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut suites: BTreeMap<&str, (usize, usize, BTreeMap<String, usize>, Vec<String>)> =
            BTreeMap::new();
        for scenario in &scenarios {
            let suite = suites
                .entry(scenario["suite"].as_str().unwrap())
                .or_default();
            suite.0 += 1;
            suite.1 += usize::from(first_difference!(before, scenario).is_some());
            let Some((index, differs, shows)) = first_difference!(after, scenario) else {
                continue;
            };
            let resized = scenario["steps"].as_array().unwrap()[index]["size"].is_array();
            let kind = format!(
                "{differs} at {}",
                if resized { "a resize" } else { "output" }
            );
            *suite.2.entry(kind).or_default() += 1;
            if suite.3.len() < 8 {
                let mut example = format!(
                    "    size {}, differs at step {index} in {differs}\n",
                    scenario["size"]
                );
                for step in &scenario["steps"].as_array().unwrap()[..=index] {
                    writeln!(example, "      {}{}", step["output"], step["size"]).unwrap();
                }
                writeln!(example, "      xterm {}", scenario["steps"][index]["shows"]).unwrap();
                writeln!(example, "      core  {shows}").unwrap();
                suite.3.push(example);
            }
        }
        for (name, (all, before, kinds, examples)) in suites {
            let after: usize = kinds.values().sum();
            writeln!(report, "suite {name}: {all} scenarios, before {before} differ, after {after} differ {kinds:?}").unwrap();
            for example in examples {
                report.push_str(&example);
            }
        }
    }

    fn word(line: usize, index: usize) -> String {
        format!("w{:06}", (line * 7_919 + index * 104_729) % 1_000_000)
    }

    fn plain(line: usize, cols: usize) -> String {
        (0..cols / 8)
            .map(|index| word(line, index) + " ")
            .collect::<String>()
            + "\r\n"
    }

    fn log(line: usize, _: usize) -> String {
        format!(
            "\x1b[2m18:40:{:02}\x1b[0m \x1b[32mINFO\x1b[0m \x1b[36msrc/{}.ts\x1b[0m \x1b[1mbuilt\x1b[0m in {} ms, {} modules, nothing else to say about it here\r\n",
            line % 60,
            word(line, 1),
            line % 97,
            line % 31
        )
    }

    fn dense(line: usize, cols: usize) -> String {
        (0..cols / 8)
            .map(|index| {
                let shade = (line + index * 37) % 156 + 100;
                format!(
                    "\x1b[38;2;{shade};{};220m{}\x1b[0m ",
                    355 - shade,
                    word(line, index)
                )
            })
            .collect::<String>()
            + "\r\n"
    }

    /// One line that never ends, as a minified file is.
    fn endless(line: usize, cols: usize) -> String {
        (0..cols / 8).map(|index| word(line, index) + ";").collect()
    }

    fn full_screen(line: usize, cols: usize) -> String {
        if line == 0 {
            "\x1b[?1049h".into()
        } else {
            dense(line, cols)
        }
    }

    fn millis(mut times: Vec<Duration>) -> String {
        times.sort();
        format!(
            "{:.3} ({:.3} to {:.3})",
            times[times.len() / 2].as_secs_f64() * 1e3,
            times[0].as_secs_f64() * 1e3,
            times[times.len() - 1].as_secs_f64() * 1e3
        )
    }

    macro_rules! timed {
        ($times:expr, $run:expr) => {{
            let start = Instant::now();
            let made = std::hint::black_box($run);
            $times.push(start.elapsed());
            made
        }};
    }

    macro_rules! measure {
        ($report:ident, $version:ident, $desk:expr, $output:expr) => {{
            let desk: Size = $desk;
            let output: &str = $output;
            let phone = Size { cols: 46, rows: 38 };
            let lower = Size { rows: desk.rows - 10, ..desk };
            let mut times: [Vec<Duration>; 8] = Default::default();
            for _ in 0..ROUNDS {
                let mut screen = $version::screen::Screen::new(desk, HISTORY);
                let head = output.len() as u64;
                timed!(times[0], screen.render(0, head, output.as_bytes(), desk));
                timed!(times[5], screen.plain_lines(100));
                timed!(times[1], screen.resize(phone));
                timed!(times[2], screen.resize(desk));
                timed!(times[6], screen.plain_lines(100));
                timed!(times[3], screen.resize(lower));
                timed!(times[4], screen.resize(desk));
                let more: String = (0..200).map(|line| log(line, 0)).collect();
                screen.render(0, head + more.len() as u64, more.as_bytes(), desk);
                timed!(times[7], screen.plain_lines(100));
            }
            let mut times = times.into_iter().map(millis);
            let mut next = || times.next().unwrap();
            writeln!(
                $report,
                "  {:6} all output {} | to a phone {} | back {} | lower {} | higher {} | plain read of 100 {}, after the phone {}, 200 lines later {} ms",
                stringify!($version), next(), next(), next(), next(), next(), next(), next(), next(),
            )
            .unwrap();
        }};
    }

    /// The core's own pieces of output, and small ones, as a slow program's.
    const PIECES: [usize; 2] = [64 * 1024, 200];

    /// Ordinary output with no change of size, in MB a second.
    macro_rules! throughput {
        ($report:ident, $version:ident, $output:expr) => {{
            let output: &[u8] = $output;
            let size = Size {
                cols: 200,
                rows: 50,
            };
            for piece in PIECES {
                let mut times = Vec::new();
                for _ in 0..ROUNDS {
                    let mut screen = $version::screen::Screen::new(size, 1_000);
                    let start = Instant::now();
                    let mut head = 0;
                    for bytes in output.chunks(piece) {
                        let base = 0;
                        head += bytes.len() as u64;
                        screen.render(base, head, bytes, size);
                    }
                    times.push(output.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
                }
                times.sort_by(f64::total_cmp);
                writeln!(
                    $report,
                    "  {:6} in pieces of {piece}: {:.1} ({:.1} to {:.1}) MB/s",
                    stringify!($version),
                    times[ROUNDS / 2],
                    times[0],
                    times[ROUNDS - 1],
                )
                .unwrap();
            }
        }};
    }

    /// Frames of a program that draws ten rows in place.
    fn frames(line: usize, _: usize) -> String {
        let rows: String = (0..10)
            .map(|row| {
                format!(
                    "\x1b[2K\x1b[36m{}\x1b[0m {} of {line}\r\n",
                    word(line, row),
                    row
                )
            })
            .collect();
        format!("\x1b[10A{rows}")
    }

    #[test]
    fn compare_and_measure() {
        let mut report = String::new();
        compare_with_xterm(&mut report);
        let machine = std::fs::read_to_string("/proc/cpuinfo").unwrap();
        let machine = machine
            .lines()
            .find(|line| line.starts_with("model name"))
            .unwrap_or("unknown machine");
        writeln!(report, "{machine}").unwrap();
        type Line = fn(usize, usize) -> String;
        for (name, cols, rows, count, line) in [
            ("plain", 200, 50, HISTORY, plain as Line),
            ("build log", 200, 50, HISTORY, log),
            ("every word coloured", 200, 50, HISTORY, dense),
            ("every word coloured, a big window", 400, 100, 3_000, dense),
            ("one endless line", 200, 50, HISTORY, endless),
            ("a full-screen program", 200, 50, 60, full_screen),
        ] {
            let output: String = (0..count).map(|number| line(number, cols)).collect();
            let size = Size {
                cols: cols as u16,
                rows,
            };
            writeln!(
                report,
                "{name}, {cols} by {rows}, {count} lines, {} bytes",
                output.len()
            )
            .unwrap();
            measure!(report, before, size, &output);
            measure!(report, after, size, &output);
        }
        for (name, line) in [
            ("a build log", log as Line),
            ("full lines without colour", plain),
            ("every word coloured", dense),
            ("one endless line", endless),
            ("frames drawn in place", frames),
        ] {
            let mut output = String::new();
            for number in 0.. {
                output.push_str(&line(number, 200));
                if output.len() > 4_000_000 {
                    break;
                }
            }
            writeln!(report, "ordinary output, {name}, {} bytes", output.len()).unwrap();
            throughput!(report, before, output.as_bytes());
            throughput!(report, after, output.as_bytes());
        }
        // Red on purpose: a green test keeps its output to itself.
        panic!("ADE-465 measurement\n{report}");
    }
}
