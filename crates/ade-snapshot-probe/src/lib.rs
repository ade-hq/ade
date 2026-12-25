//! ADE-737, a probe that does not merge: the core's screen beside xterm's own
//! steps before and after the gap for wide characters, and what it costs.
#![allow(dead_code, private_interfaces)]

mod after;
mod before;
mod exact;
mod first;
mod twin;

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
    use std::{collections::BTreeMap, fmt::Write as _, hint::black_box, time::Instant};

    use serde_json::{Value, json};

    use crate::{
        after,
        after::links::{GAP, is_mark},
        before, exact, first, twin,
        wire::common::Size,
    };

    const LIMIT: usize = 2 * 1024 * 1024;
    const HISTORY: usize = 10_000;

    fn steps_file(name: &str) -> String {
        format!("{}/../../.tmp/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn scenarios() -> Vec<Value> {
        serde_json::from_slice(&std::fs::read(steps_file("xterm-steps.json")).unwrap()).unwrap()
    }

    fn size_of(value: &Value) -> Size {
        let number = |index: usize| u16::try_from(value[index].as_u64().unwrap()).unwrap();
        Size {
            cols: number(0),
            rows: number(1),
        }
    }

    /// The terminal of a view that loads a snapshot. The changed screen wraps
    /// wide characters as xterm does, which vt100 alone does not.
    fn view(replay: &[u8], size: Size) -> vt100::Screen {
        let mut view = after::screen::Screen::new(size, 2 * HISTORY);
        view.render(0, replay.len() as u64, replay, size);
        view.parser.screen().clone()
    }

    /// Every row from the oldest on: its text and whether the line goes on.
    fn rows(mut screen: vt100::Screen) -> Vec<(String, bool)> {
        let (height, width) = screen.size();
        let mut rows = Vec::new();
        for offset in (0..=screen.scrollback_len()).rev() {
            screen.set_scrollback(offset);
            let shown = if offset == 0 { height.get() } else { 1 };
            for row in 0..shown {
                let mut text = String::new();
                for column in 0..width.get() {
                    let cell = screen.cell(row, column).unwrap();
                    if cell.has_contents() {
                        text.push_str(cell.contents());
                    } else if !cell.is_wide_continuation() {
                        text.push(' ');
                    }
                }
                rows.push((text, screen.row_wrapped(row)));
            }
        }
        rows
    }

    fn shows(screen: vt100::Screen) -> Value {
        let cursor = screen.cursor_position();
        let history = screen.scrollback_len();
        let rows = rows(screen);
        let mut lines = vec![String::new()];
        for (index, (text, wrapped)) in rows.iter().enumerate() {
            let next = rows
                .get(index + 1)
                .and_then(|(text, _)| text.chars().next());
            let part = match text.strip_suffix(GAP) {
                Some(part) if *wrapped && next.is_some_and(after::links::is_wide) => part,
                _ => text,
            };
            lines.last_mut().unwrap().push_str(part);
            if !wrapped {
                lines.push(String::new());
            }
        }
        let clean = |text: &str| {
            text.replace(GAP, " ")
                .replace(is_mark, "")
                .trim_end()
                .to_owned()
        };
        let mut lines: Vec<_> = lines.iter().map(|line| clean(line)).collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let shown: Vec<_> = rows[history..]
            .iter()
            .map(|(text, _)| clean(text))
            .collect();
        json!({ "screen": shown, "cursor": cursor, "lines": lines })
    }

    /// The text above the line with the cursor, and all of it, without blanks.
    fn kept(screen: vt100::Screen) -> (String, String) {
        let history = screen.scrollback_len();
        let mut start = history + usize::from(screen.cursor_position().0);
        let rows = rows(screen);
        while start > history && rows[start - 1].1 {
            start -= 1;
        }
        let text = |rows: &[(String, bool)]| -> String {
            rows.iter()
                .map(|(text, _)| text.replace(is_mark, "").replace(' ', ""))
                .collect()
        };
        (text(&rows[..start]), text(&rows))
    }

    type Shown = (Vec<Value>, Vec<String>, usize, usize, String);

    /// What every step shows, its snapshot, and the changes of size that lose
    /// text above the cursor's line.
    macro_rules! play {
        ($version:ident, $scenario:expr) => {{
            let scenario: &Value = $scenario;
            let mut size = size_of(&scenario["size"]);
            let mut screen = $version::screen::Screen::new(size, HISTORY);
            let mut shown: Shown = Default::default();
            let mut earlier = String::new();
            for step in scenario["steps"].as_array().unwrap() {
                let resized = step["output"].is_null();
                if let Some(output) = step["output"].as_str() {
                    let head = screen.scan() + output.len() as u64;
                    screen.render(0, head, output.as_bytes(), size);
                } else {
                    size = size_of(&step["size"]);
                    screen.resize(size);
                }
                let replay = screen.snapshot(HISTORY, LIMIT);
                let returned = view(&replay, size);
                let (above, all) = kept(returned.clone());
                if resized && scenario["suite"] != "full" {
                    shown.2 += 1;
                    if !all.starts_with(&earlier) {
                        shown.3 += 1;
                        shown.4 = format!("{}\n was {earlier}\n is  {all}", scenario["steps"]);
                    }
                }
                earlier = above;
                shown.0.push(shows(returned));
                shown.1.push(String::from_utf8(replay).unwrap());
            }
            shown
        }};
    }

    fn first_difference(scenario: &Value, shown: &[Value], parts: &[&str]) -> Option<usize> {
        let steps = scenario["steps"].as_array().unwrap();
        (0..steps.len()).find(|&index| {
            parts
                .iter()
                .any(|part| shown[index][part] != steps[index]["shows"][part])
        })
    }

    #[test]
    fn compare() {
        let mut returned = Vec::new();
        const PARTS: [&[&str]; 2] = [&["cursor", "screen"], &["lines"]];
        // Of each suite: sequences, then per part how many differ before,
        // after and with the exact variant, then how many differ after and
        // did not before (after, exact), then steps whose snapshot changed.
        type Suite = (usize, [[usize; 3]; 2], [[usize; 2]; 2], usize);
        let mut suites: BTreeMap<String, Suite> = BTreeMap::new();
        let mut losses = [
            (0, 0, String::new()),
            (0, 0, String::new()),
            (0, 0, String::new()),
        ];
        let mut examples: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (number, scenario) in scenarios().iter().enumerate() {
            let suite = scenario["suite"].as_str().unwrap();
            let shown = [
                play!(before, scenario),
                play!(after, scenario),
                play!(exact, scenario),
            ];
            let counts = suites.entry(suite.to_owned()).or_default();
            counts.0 += 1;
            counts.3 += shown[0]
                .1
                .iter()
                .zip(&shown[1].1)
                .filter(|(old, new)| old != new)
                .count();
            for (place, parts) in PARTS.into_iter().enumerate() {
                let found = [0, 1, 2].map(|at| first_difference(scenario, &shown[at].0, parts));
                for at in 0..3 {
                    counts.1[place][at] += usize::from(found[at].is_some());
                }
                for at in 1..3 {
                    counts.2[place][at - 1] +=
                        usize::from(found[at].is_some() && found[0].is_none());
                }
                let Some(index) = found[1] else { continue };
                let steps = &scenario["steps"].as_array().unwrap()[..=index];
                let kind = if found[0].is_none() { "WORSE " } else { "" };
                // What about it differs, for a count of the kinds.
                let page = &steps[index]["shows"];
                let core = &shown[1].0[index];
                let cursor = if page["cursor"] == core["cursor"] {
                    "same cursor"
                } else {
                    "CURSOR"
                };
                let history = |shows: &Value| {
                    let text = |part: &str| -> String {
                        let rows = shows[part].as_array().unwrap().iter();
                        rows.map(|row| row.as_str().unwrap().replace(' ', ""))
                            .collect()
                    };
                    (text("lines"), text("screen"))
                };
                let more = history(core).0.len().cmp(&history(page).0.len());
                let step = if steps[index]["output"].is_null() {
                    "resize"
                } else {
                    "output"
                };
                let mut example = format!("   #{number} size {} step {index}\n", scenario["size"]);
                for step in steps {
                    let step = if step["output"].is_null() {
                        &step["size"]
                    } else {
                        &step["output"]
                    };
                    writeln!(example, "     {step}").unwrap();
                }
                writeln!(example, "     xterm {page}\n     core  {core}").unwrap();
                examples
                    .entry(format!(
                        "{kind}{suite} {parts:?} at {step}, {cursor}, the core has text: {more:?}"
                    ))
                    .or_default()
                    .push(example);
            }
            for (sum, shown) in losses.iter_mut().zip(&shown) {
                sum.0 += shown.2;
                sum.1 += shown.3;
                if !shown.4.is_empty() && (sum.2.is_empty() || shown.4.len() < sum.2.len()) {
                    sum.2 = shown.4.clone();
                }
            }
            if ["wide", "mixed", "narrow", "links", "painted", "sentence"].contains(&suite) {
                let [before, after, exact] = shown.map(|shown| shown.1);
                returned.push(json!({
                    "suite": suite, "size": scenario["size"], "steps": scenario["steps"],
                    "before": before, "after": after, "exact": exact,
                }));
            }
        }
        println!(
            "suite: sequences | cursor+screen before, after, exact | lines the same | newly different | changed snapshots"
        );
        for (suite, (all, differ, worse, changed)) in suites {
            println!(
                "SUITE {suite}: {all} | {:?} | {:?} | {worse:?} | {changed}",
                differ[0], differ[1]
            );
        }
        for (name, (resizes, lost, example)) in ["before", "after", "exact"].iter().zip(losses) {
            println!("text lost above the cursor's line, {name}: {lost} of {resizes}\n{example}");
        }
        for (kind, mut found) in examples {
            println!("KIND {kind}: {}", found.len());
            found.sort_by_key(String::len);
            let wanted = ["WORSE", "wide", "mixed"]
                .iter()
                .any(|name| kind.contains(name));
            for example in found.iter().take(if wanted { 3 } else { 0 }) {
                print!("{example}");
            }
        }
        std::fs::write(
            steps_file("returned-steps.json"),
            serde_json::to_vec(&returned).unwrap(),
        )
        .unwrap();
    }

    fn word(line: usize, index: usize) -> String {
        format!("w{:06}", (line * 7_919 + index * 104_729) % 1_000_000)
    }

    fn plain(line: usize) -> String {
        (0..25)
            .map(|index| word(line, index) + " ")
            .collect::<String>()
            + "\r\n"
    }

    fn log(line: usize) -> String {
        format!(
            "\x1b[2m18:40:{:02}\x1b[0m \x1b[32mINFO\x1b[0m \x1b[36msrc/{}.ts\x1b[0m \x1b[1mbuilt\x1b[0m in {} ms, {} modules, nothing else to say about it here\r\n",
            line % 60,
            word(line, 1),
            line % 97,
            line % 31
        )
    }

    fn dense(line: usize) -> String {
        (0..25)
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

    fn endless(line: usize) -> String {
        (0..25).map(|index| word(line, index) + ";").collect()
    }

    fn signs(line: usize, first: u32, among: usize, count: usize) -> String {
        (0..count)
            .map(|index| {
                let next = (line * 7_919 + index * 104_729) % among;
                char::from_u32(first + u32::try_from(next).unwrap()).unwrap()
            })
            .collect()
    }

    /// A paragraph of Chinese that wraps twice.
    fn chinese(line: usize) -> String {
        signs(line, 0x4e00, 20_000, 250) + "\r\n"
    }

    /// The same after one narrow character: every row ends in a gap.
    fn chinese_odd(line: usize) -> String {
        format!("{}{}", line % 10, chinese(line))
    }

    fn japanese(line: usize) -> String {
        format!(
            "{}{}API{}\u{3002}v{} {}\r\n",
            signs(line, 0x3042, 80, 20),
            signs(line, 0x4e00, 20_000, 14),
            signs(line, 0x30a2, 80, 30),
            line % 100,
            signs(line + 1, 0x3042, 80, 60),
        )
    }

    /// Short Chinese words, each in a colour of its own.
    fn chinese_colours(line: usize) -> String {
        (0..25)
            .map(|index| {
                format!(
                    "\x1b[3{}m{}\x1b[0m ",
                    index % 8,
                    signs(line + index, 0x4e00, 20_000, 3)
                )
            })
            .collect::<String>()
            + "\r\n"
    }

    fn russian(line: usize) -> String {
        signs(line, 0x430, 32, 180) + "\r\n"
    }

    fn boxes(line: usize) -> String {
        format!(
            "\u{2502} {} \u{2502}{}\u{2502}\r\n",
            word(line, 1),
            "\u{2500}".repeat(120)
        )
    }

    const ROUNDS: usize = 25;

    fn median(mut times: Vec<f64>) -> String {
        times.sort_by(f64::total_cmp);
        let at = |part: usize| times[times.len() * part / 100];
        format!("{:.2} ({:.2} to {:.2})", at(50), at(25), at(75))
    }

    /// Both versions by turns, so that a slower moment of the machine meets
    /// all. The old code compiled twice shows the noise, also of where code lies.
    #[test]
    fn speed() {
        let size = Size {
            cols: 200,
            rows: 50,
        };
        let phone = Size { cols: 46, rows: 38 };
        println!(
            "MB/s, median and the middle half of {ROUNDS}: before | before, compiled twice | first head | after"
        );
        type Make = fn(usize) -> String;
        for (name, line) in [
            ("latin, full lines", plain as Make),
            ("latin, build log", log),
            ("latin, every word coloured", dense),
            ("latin, one endless line", endless),
            ("russian", russian),
            ("box drawing", boxes),
            ("chinese", chinese),
            ("chinese, a gap in every row", chinese_odd),
            ("japanese with latin", japanese),
            ("chinese, every word coloured", chinese_colours),
        ] {
            let mut output = String::new();
            let mut number = 0;
            while output.len() < 1_000_000 {
                output += &line(number);
                number += 1;
            }
            let output = output.as_bytes();
            for piece in [64 * 1024, 200] {
                let mut times = [const { Vec::new() }; 4];
                macro_rules! run {
                    ($version:ident, $place:expr) => {{
                        let mut screen = $version::screen::Screen::new(size, 1_000);
                        let start = Instant::now();
                        let mut head = 0;
                        for bytes in output.chunks(piece) {
                            head += bytes.len() as u64;
                            screen.render(0, head, bytes, size);
                        }
                        black_box(&screen);
                        times[$place]
                            .push(output.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
                    }};
                }
                for round in 0..ROUNDS {
                    for turn in 0..4 {
                        match (round + turn) % 4 {
                            0 => run!(before, 0),
                            1 => run!(twin, 1),
                            2 => run!(first, 2),
                            _ => run!(after, 3),
                        }
                    }
                }
                let [one, again, first_head, new] = times.map(median);
                println!("{name}, pieces of {piece}: {one} | {again} | {first_head} | {new}");
            }
        }
        println!("ms, 10,000 rows of history: snapshot, to a phone, back, plain read of 100");
        for (name, line) in [
            ("build log", log as Make),
            ("coloured", dense),
            ("chinese", chinese),
            ("chinese, gaps", chinese_odd),
        ] {
            let output: String = (0..HISTORY).map(line).collect();
            macro_rules! run {
                ($version:ident) => {{
                    let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
                    let mut length = 0;
                    for _ in 0..9 {
                        let mut screen = $version::screen::Screen::new(size, HISTORY);
                        screen.render(0, output.len() as u64, output.as_bytes(), size);
                        let mut time = |place: usize, start: Instant| {
                            times[place].push(start.elapsed().as_secs_f64() * 1e3);
                        };
                        let start = Instant::now();
                        length = black_box(screen.snapshot(HISTORY, LIMIT)).len();
                        time(0, start);
                        let start = Instant::now();
                        screen.resize(phone);
                        time(1, start);
                        let start = Instant::now();
                        screen.resize(size);
                        time(2, start);
                        let start = Instant::now();
                        black_box(screen.plain_lines(100));
                        time(3, start);
                    }
                    println!(
                        "{name}, {}: {} | {length} bytes",
                        stringify!($version),
                        times.map(median).join(" | ")
                    );
                }};
            }
            run!(before);
            run!(after);
        }
    }
}
