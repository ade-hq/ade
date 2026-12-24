//! ADE-465, a probe that does not merge: the core's screen beside xterm's own
//! steps, and the cost of a change of size before and after.
#![allow(dead_code)]

mod after;
mod before;
mod lines;
mod reviewed;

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

    use crate::{after, before, lines as commit1, reviewed, wire::common::Size};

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

    /// The text above the line with the cursor, and all of it, without blanks.
    /// Of that line only what is in the history counts as above.
    fn kept(mut screen: vt100::Screen) -> (String, String) {
        let (height, width) = screen.size();
        let history = screen.scrollback_len();
        let mut start = history + usize::from(screen.cursor_position().0);
        let mut rows: Vec<(String, bool)> = Vec::new();
        for offset in (0..=history).rev() {
            screen.set_scrollback(offset);
            let shown = if offset == 0 { height.get() } else { 1 };
            for row in 0..shown {
                let mut text = String::new();
                for column in 0..width.get() {
                    text.push_str(screen.cell(row, column).unwrap().contents().trim());
                }
                rows.push((text, screen.row_wrapped(row)));
            }
        }
        while start > history && rows[start - 1].1 {
            start -= 1;
        }
        let mut above = String::new();
        let mut all = String::new();
        for (index, (text, _)) in rows.iter().enumerate() {
            if index < start {
                above.push_str(text);
            }
            all.push_str(text);
        }
        (above, all)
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
        ($version:ident, $scenario:expr, $parts:expr) => {{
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
                let parts: &[&str] = $parts;
                let differs: Vec<_> = parts
                    .iter()
                    .copied()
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

    macro_rules! timed {
        ($times:expr, $run:expr) => {{
            let start = Instant::now();
            let made = std::hint::black_box($run);
            $times.push(start.elapsed());
            made
        }};
    }

    /// Whether a change of size loses text above the line with the cursor, by
    /// the core's own word before and after it.
    macro_rules! losses {
        ($report:ident, $version:ident, $scenarios:expr) => {{
            let scenarios: &[Value] = $scenarios;
            let (mut resizes, mut lost) = (0, 0);
            let mut example = String::new();
            for scenario in scenarios {
                // A full-screen program draws anew.
                if scenario["suite"] == "full" {
                    continue;
                }
                let mut size = size_of(&scenario["size"]);
                let mut screen = $version::screen::Screen::new(size, HISTORY);
                let steps = scenario["steps"].as_array().unwrap();
                for (index, step) in steps.iter().enumerate() {
                    if let Some(output) = step["output"].as_str() {
                        let head = screen.scan() + output.len() as u64;
                        screen.render(0, head, output.as_bytes(), size);
                        continue;
                    }
                    let (before, _) = kept(view(&screen.snapshot(HISTORY, LIMIT), size));
                    size = size_of(&step["size"]);
                    screen.resize(size);
                    let (_, after) = kept(view(&screen.snapshot(HISTORY, LIMIT), size));
                    resizes += 1;
                    if after.starts_with(&before) {
                        continue;
                    }
                    lost += 1;
                    let mut text = format!("    size {}\n", scenario["size"]);
                    for step in &steps[..=index] {
                        writeln!(text, "      {}{}", step["output"], step["size"]).unwrap();
                    }
                    writeln!(text, "      was {before}\n      is  {after}").unwrap();
                    if example.is_empty() || text.len() < example.len() {
                        example = text;
                    }
                }
            }
            writeln!(
                $report,
                "text lost above the cursor's line, {}: {lost} of {resizes} resizes\n{example}",
                stringify!($version),
            )
            .unwrap();
        }};
    }

    /// The linked text of a snapshot in reading order, with its address.
    fn links(snapshot: &[u8]) -> Value {
        let snapshot = std::str::from_utf8(snapshot).unwrap();
        let mut found: Vec<(&str, String)> = Vec::new();
        for link in snapshot.split("\x1b]8;;").skip(1) {
            let (address, drawn) = link.split_once("\x1b\\").unwrap();
            let text = after::screen::plain(drawn);
            if address.is_empty() || text.is_empty() {
                continue;
            }
            match found.last_mut() {
                Some(last) if last.0 == address => last.1.push_str(&text),
                _ => found.push((address, text)),
            }
        }
        json!(found)
    }

    /// Whether the links of a return are xterm's, up to the first step at
    /// which the text differs anyway.
    fn compare_links(report: &mut String) {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.tmp/xterm-steps.json");
        let scenarios: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let (mut all, mut compared, mut steps, mut labelled, mut differ) = (0, 0, 0, 0, 0);
        let mut examples = String::new();
        for scenario in &scenarios {
            if !["links", "painted"].contains(&scenario["suite"].as_str().unwrap()) {
                continue;
            }
            all += 1;
            let mut size = size_of(&scenario["size"]);
            let mut screen = after::screen::Screen::new(size, HISTORY);
            let until = first_difference!(after, scenario, &["cursor", "screen", "lines"])
                .map_or(usize::MAX, |found| found.0);
            compared += usize::from(until == usize::MAX);
            for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
                if index == until {
                    break;
                }
                if let Some(output) = step["output"].as_str() {
                    let head = screen.scan() + output.len() as u64;
                    screen.render(0, head, output.as_bytes(), size);
                } else {
                    size = size_of(&step["size"]);
                    screen.resize(size);
                }
                let snapshot = screen.snapshot(HISTORY, LIMIT);
                let shows = links(&snapshot);
                steps += 1;
                labelled += usize::from(shows != json!([]));
                if shows == step["shows"]["links"] {
                    continue;
                }
                differ += 1;
                if differ <= 8 {
                    writeln!(
                        examples,
                        "    size {}, links differ at step {index}",
                        scenario["size"]
                    )
                    .unwrap();
                    for step in &scenario["steps"].as_array().unwrap()[..=index] {
                        writeln!(examples, "      {}{}", step["output"], step["size"]).unwrap();
                    }
                    writeln!(examples, "      xterm {}", step["shows"]["links"]).unwrap();
                    writeln!(examples, "      core  {shows}").unwrap();
                }
                break;
            }
        }
        writeln!(report, "links: {all} scenarios, {compared} with the same text to the end, {steps} steps compared, {labelled} of them with links, {differ} scenarios differ\n{examples}").unwrap();
    }

    /// A snapshot of a history that does not fit whole with its looks.
    fn measure_snapshots(report: &mut String) {
        for (name, line) in [
            ("a build log", log as fn(usize, usize) -> String),
            ("every word coloured", dense),
            ("a link in every line", linked),
        ] {
            let output: String = (0..HISTORY).map(|number| line(number, 200)).collect();
            let size = Size {
                cols: 200,
                rows: 50,
            };
            macro_rules! snapshot {
                ($version:ident) => {{
                    let mut screen = $version::screen::Screen::new(size, HISTORY);
                    screen.render(0, output.len() as u64, output.as_bytes(), size);
                    let mut times = Vec::new();
                    for _ in 0..ROUNDS {
                        timed!(times, screen.snapshot(HISTORY, LIMIT));
                    }
                    let replay = screen.snapshot(HISTORY, LIMIT);
                    let shown = lines(view(&replay, size));
                    writeln!(
                        report,
                        "snapshot, {name}, {:6}: {} ms, {} bytes, {} lines",
                        stringify!($version),
                        millis(times),
                        replay.len(),
                        shown.len(),
                    )
                    .unwrap();
                }};
            }
            snapshot!(before);
            snapshot!(commit1);
            snapshot!(after);
        }
    }

    fn linked(line: usize, _: usize) -> String {
        format!(
            "\x1b[32mok\x1b[0m \x1b]8;;https://example.com/builds/{line}/report.html\x1b\\{} and what it says\x1b]8;;\x1b\\ in {} ms\r\n",
            word(line, 1),
            line % 97
        )
    }

    fn compare_with_xterm(report: &mut String, parts: &[&str]) {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.tmp/xterm-steps.json");
        let scenarios: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        // All, before, the first commit, then the kinds with their examples.
        type Suite = ([usize; 3], BTreeMap<String, Vec<String>>);
        let mut suites: BTreeMap<&str, Suite> = BTreeMap::new();
        for scenario in &scenarios {
            let (counts, kinds) = suites
                .entry(scenario["suite"].as_str().unwrap())
                .or_default();
            counts[0] += 1;
            counts[1] += usize::from(first_difference!(before, scenario, parts).is_some());
            counts[2] += usize::from(first_difference!(commit1, scenario, parts).is_some());
            let Some((index, differs, shows)) = first_difference!(after, scenario, parts) else {
                continue;
            };
            let steps = &scenario["steps"].as_array().unwrap()[..=index];
            let place = if steps[index]["size"].is_array() {
                "a resize".to_owned()
            } else {
                let output = steps[index]["output"].to_string();
                output.chars().take(14).collect()
            };
            let mut example = format!("    size {}, step {index}: {differs}\n", scenario["size"]);
            for step in steps {
                writeln!(example, "      {}{}", step["output"], step["size"]).unwrap();
            }
            writeln!(example, "      xterm {}", steps[index]["shows"]).unwrap();
            writeln!(example, "      core  {shows}").unwrap();
            let resized = steps[index]["size"].is_array();
            let place = if resized || place.starts_with("\"\\u001b") {
                place
            } else {
                "text".into()
            };
            kinds
                .entry(format!("{differs} at {place}"))
                .or_default()
                .push(example);
        }
        writeln!(report, "compared: {parts:?}").unwrap();
        for (name, ([all, before, first], kinds)) in suites {
            let after: usize = kinds.values().map(Vec::len).sum();
            writeln!(report, "suite {name}: {all} scenarios, before {before} differ, the first commit {first}, with the links {after}").unwrap();
            for (kind, mut examples) in kinds {
                writeln!(report, "  {} times {kind}", examples.len()).unwrap();
                examples.sort_by_key(String::len);
                for example in examples.iter().take(2) {
                    report.push_str(example);
                }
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
        compare_with_xterm(&mut report, &["cursor", "screen"]);
        compare_with_xterm(&mut report, &["lines"]);
        compare_links(&mut report);
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.tmp/xterm-steps.json");
        let scenarios: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        losses!(report, before, &scenarios);
        losses!(report, reviewed, &scenarios);
        losses!(report, commit1, &scenarios);
        losses!(report, after, &scenarios);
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
            measure!(report, commit1, size, &output);
            measure!(report, after, size, &output);
        }
        for (name, line) in [
            ("a build log", log as Line),
            ("full lines without colour", plain),
            ("every word coloured", dense),
            ("one endless line", endless),
            ("frames drawn in place", frames),
            ("a link in every line", linked),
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
            throughput!(report, commit1, output.as_bytes());
            throughput!(report, after, output.as_bytes());
        }
        measure_snapshots(&mut report);
        // Red on purpose: a green test keeps its output to itself.
        panic!("ADE-465 measurement\n{report}");
    }
}
