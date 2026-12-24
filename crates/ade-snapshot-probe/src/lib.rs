//! ADE-462, a probe that does not merge: size and time of a snapshot before and after.
#![allow(dead_code)]

mod after;
mod before;

mod wire {
    pub mod common {
        #[derive(Clone, Copy)]
        pub struct Size {
            pub cols: u16,
            pub rows: u16,
        }
    }
    pub mod control {
        pub enum ControlScreen {}
    }
}

mod read {
    pub fn plain_lines(
        _: &mut vt100::Screen,
        _: usize,
    ) -> (crate::wire::control::ControlScreen, Vec<String>, bool) {
        unimplemented!()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fmt::Write as _,
        num::NonZeroU16,
        time::{Duration, Instant},
    };

    use crate::{after, before, wire::common::Size};

    const LINES: usize = 10_000;
    const LIMIT: usize = 2 * 1024 * 1024;
    const ROUNDS: usize = 5;

    fn word(line: usize, index: usize) -> String {
        format!("w{:06}", (line * 7_919 + index * 104_729) % 1_000_000)
    }

    /// Words of seven letters and a space, to the width.
    fn plain(line: usize, cols: usize) -> String {
        (0..cols / 8).map(|index| word(line, index) + " ").collect()
    }

    /// A build log: a dim time, a coloured level, a path and a message.
    fn log(line: usize, _: usize) -> String {
        format!(
            "\x1b[2m18:40:{:02}\x1b[0m \x1b[32mINFO\x1b[0m \x1b[36msrc/{}.ts\x1b[0m \x1b[1mbuilt\x1b[0m in {} ms, {} modules, nothing else to say about it here",
            line % 60,
            word(line, 1),
            line % 97,
            line % 31
        )
    }

    /// Highlighted source: every word in a colour of its own of 24 bits.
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
            .collect()
    }

    /// A diff: a line on a background that runs to the edge.
    fn diff(line: usize, _: usize) -> String {
        format!(
            "\x1b[48;2;0;60;20m+ {} {} {} {}\x1b[K\x1b[0m",
            word(line, 1),
            word(line, 2),
            word(line, 3),
            word(line, 4)
        )
    }

    fn millis(mut times: Vec<Duration>) -> String {
        times.sort();
        format!(
            "{:.1} ({:.1} to {:.1})",
            times[times.len() / 2].as_secs_f64() * 1e3,
            times[0].as_secs_f64() * 1e3,
            times[times.len() - 1].as_secs_f64() * 1e3
        )
    }

    fn resident() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status
            .lines()
            .find(|line| line.starts_with("VmRSS"))
            .unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<usize>()
            .unwrap()
            / 1024
    }

    macro_rules! measure {
        ($report:ident, $version:ident, $size:expr, $output:expr) => {{
            let size = $size;
            let output: &str = $output;
            let (mut first, mut again) = (Vec::new(), Vec::new());
            let (mut replay, mut memory) = (Vec::new(), String::new());
            for round in 0..ROUNDS {
                let mut screen = $version::Screen::new(size, LINES);
                screen.render(0, output.len() as u64, output.as_bytes(), size);
                let filled = resident();
                let start = Instant::now();
                replay = screen.snapshot(LINES, LIMIT);
                first.push(start.elapsed());
                if round == 0 {
                    memory = format!("{filled} to {} MiB", resident());
                }
                let start = Instant::now();
                std::hint::black_box(screen.snapshot(LINES, LIMIT));
                again.push(start.elapsed());
            }
            let mut view = vt100::Parser::new(
                NonZeroU16::new(size.rows).unwrap(),
                NonZeroU16::new(size.cols).unwrap(),
                4 * LINES,
            );
            view.process(&replay);
            writeln!(
                $report,
                "  {:6} {:>8} bytes, {:>5} rows of history, first {} ms, again {} ms, resident {memory}",
                stringify!($version),
                replay.len(),
                view.screen().scrollback_len(),
                millis(first),
                millis(again),
            )
            .unwrap();
        }};
    }

    #[test]
    fn measure_the_snapshot_before_and_after() {
        let mut report = String::new();
        type Line = fn(usize, usize) -> String;
        for (name, cols, line) in [
            ("plain, 200 columns", 200, plain as Line),
            ("build log, 200 columns", 200, log),
            ("diff on a background, 200 columns", 200, diff),
            ("every word coloured, 200 columns", 200, dense),
            ("every word coloured, 120 columns", 120, dense),
        ] {
            let output: String = (0..LINES + 49)
                .map(|number| line(number, cols) + "\r\n")
                .collect();
            let size = Size {
                cols: cols as u16,
                rows: 50,
            };
            writeln!(report, "{name}: {} bytes printed", output.len()).unwrap();
            measure!(report, after, size, &output);
            measure!(report, before, size, &output);
        }
        // Red on purpose: a green test keeps its output to itself.
        panic!("ADE-462 measurement\n{report}");
    }
}
