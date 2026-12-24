//! ADE-465, a probe that does not merge: what a snapshot of 10,000 rows costs
//! with the links alone and with the rule for the limit.
#![allow(dead_code)]

mod with_limit;
mod with_links;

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
        fmt::Write as _,
        num::NonZeroU16,
        time::{Duration, Instant},
    };

    use crate::{wire::common::Size, with_limit, with_links};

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

    macro_rules! timed {
        ($times:expr, $run:expr) => {{
            let start = Instant::now();
            let made = std::hint::black_box($run);
            $times.push(start.elapsed());
            made
        }};
    }

    fn word(line: usize, index: usize) -> String {
        format!("w{:06}", (line * 7_919 + index * 104_729) % 1_000_000)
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

    fn millis(mut times: Vec<Duration>) -> String {
        times.sort();
        format!(
            "{:.3} ({:.3} to {:.3})",
            times[times.len() / 2].as_secs_f64() * 1e3,
            times[0].as_secs_f64() * 1e3,
            times[times.len() - 1].as_secs_f64() * 1e3
        )
    }

    fn short(line: usize, _: usize) -> String {
        dense(line, 80)
    }

    fn long_address(line: usize, _: usize) -> String {
        format!(
            "ok \x1b]8;;https://example.com/{line}/{}\x1b\\{} and what it says\x1b]8;;\x1b\\ in {} ms\r\n",
            "a".repeat(300),
            word(line, 1),
            line % 97
        )
    }

    #[test]
    fn measure_snapshots() {
        let size = Size {
            cols: 200,
            rows: 50,
        };
        let machine = std::fs::read_to_string("/proc/cpuinfo").unwrap();
        let machine = machine.lines().find(|line| line.starts_with("model name"));
        let mut report = format!("{}\n", machine.unwrap_or("unknown machine"));
        for (name, line) in [
            (
                "a build log, under the limit",
                log as fn(usize, usize) -> String,
            ),
            ("full rows, every word coloured", dense),
            ("rows of 80, every word coloured", short),
            ("an address of 330 bytes in every row", long_address),
        ] {
            let output: String = (0..HISTORY).map(|number| line(number, 200)).collect();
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
                        "snapshot, {name}, {}: {} ms, {} bytes, {} lines",
                        stringify!($version),
                        millis(times),
                        replay.len(),
                        shown.len(),
                    )
                    .unwrap();
                }};
            }
            snapshot!(with_links);
            snapshot!(with_limit);
            // The other way round, for what the first one leaves warm.
            snapshot!(with_limit);
            snapshot!(with_links);
        }
        // Red on purpose: a green test keeps its output to itself.
        panic!("ADE-465 measurement\n{report}");
    }
}
