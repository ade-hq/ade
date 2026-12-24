//! ADE-462, a probe that does not merge: size and time of a snapshot before and after.
#![allow(dead_code)]

mod after;
mod before;
mod read;

mod wire {
    pub mod common {
        #[derive(Clone, Copy)]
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
        alloc::{GlobalAlloc, Layout, System},
        fmt::Write as _,
        num::NonZeroU16,
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
        time::{Duration, Instant},
    };

    use crate::{after, before, wire::common::Size};

    /// Bytes the program holds, and the most it held since `PEAK` was set.
    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);

    struct Counting;

    impl Counting {
        fn add(bytes: usize) {
            let live = LIVE.fetch_add(bytes, Relaxed) + bytes;
            PEAK.fetch_max(live, Relaxed);
        }
    }

    // SAFETY: every call goes to the system allocator unchanged.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            Self::add(layout.size());
            // SAFETY: the caller's promises are the system allocator's.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            LIVE.fetch_sub(layout.size(), Relaxed);
            // SAFETY: as above.
            unsafe { System.dealloc(pointer, layout) }
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            LIVE.fetch_sub(layout.size(), Relaxed);
            Self::add(size);
            // SAFETY: as above.
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    fn mib(bytes: usize) -> String {
        format!("{:.1}", bytes as f64 / 1024.0 / 1024.0)
    }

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

    macro_rules! measure {
        ($report:ident, $version:ident, $size:expr, $lines:expr, $output:expr) => {{
            let size = $size;
            let lines: usize = $lines;
            let output: &str = $output;
            let (mut first, mut again) = (Vec::new(), Vec::new());
            let (mut replay, mut memory) = (Vec::new(), String::new());
            for round in 0..ROUNDS {
                let empty = LIVE.load(Relaxed);
                let mut screen = $version::Screen::new(size, lines);
                screen.render(0, output.len() as u64, output.as_bytes(), size);
                let filled = LIVE.load(Relaxed);
                PEAK.store(filled, Relaxed);
                let start = Instant::now();
                let sent = screen.snapshot(lines, LIMIT);
                first.push(start.elapsed());
                if round == 0 {
                    memory = format!(
                        "holds {} MiB, at most {} more while it runs, {} more for good",
                        mib(filled - empty),
                        mib(PEAK.load(Relaxed) - filled),
                        mib(LIVE.load(Relaxed).saturating_sub(filled + sent.capacity())),
                    );
                }
                replay = sent;
                let start = Instant::now();
                std::hint::black_box(screen.snapshot(lines, LIMIT));
                again.push(start.elapsed());
            }
            let mut view = vt100::Parser::new(
                NonZeroU16::new(size.rows).unwrap(),
                NonZeroU16::new(size.cols).unwrap(),
                4 * lines,
            );
            view.process(&replay);
            writeln!(
                $report,
                "  {:6} {:>8} bytes, {:>5} rows of history, first {} ms, again {} ms, {memory}",
                stringify!($version),
                replay.len(),
                view.screen().scrollback_len(),
                millis(first),
                millis(again),
            )
            .unwrap();
        }};
    }

    /// `terminal.read` of the newest `count` lines.
    macro_rules! measure_read {
        ($report:ident, $version:ident, $size:expr, $lines:expr, $output:expr, $count:expr) => {{
            let size = $size;
            let output: &str = $output;
            let (mut first, mut again) = (Vec::new(), Vec::new());
            let (mut memory, mut got) = (String::new(), 0);
            for round in 0..ROUNDS {
                let mut screen = $version::Screen::new(size, $lines);
                screen.render(0, output.len() as u64, output.as_bytes(), size);
                let filled = LIVE.load(Relaxed);
                PEAK.store(filled, Relaxed);
                let start = Instant::now();
                let (_, text, _) = screen.plain_lines($count);
                first.push(start.elapsed());
                got = text.len();
                drop(text);
                if round == 0 {
                    memory = format!(
                        "at most {} MiB more while it runs, {} more for good",
                        mib(PEAK.load(Relaxed) - filled),
                        mib(LIVE.load(Relaxed).saturating_sub(filled)),
                    );
                }
                let start = Instant::now();
                std::hint::black_box(screen.plain_lines($count));
                again.push(start.elapsed());
            }
            writeln!(
                $report,
                "  {:6} plain read of {}, got {got}: first {} ms, again {} ms, {memory}",
                stringify!($version),
                $count,
                millis(first),
                millis(again),
            )
            .unwrap();
        }};
    }

    /// The copy of a screen with its history, by itself.
    fn copy(size: Size, lines: usize, output: &str) -> String {
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(size.rows).unwrap(),
            NonZeroU16::new(size.cols).unwrap(),
            lines,
        );
        parser.process(output.as_bytes());
        let mut times = Vec::new();
        let mut bytes = 0;
        for _ in 0..ROUNDS {
            let held = LIVE.load(Relaxed);
            let start = Instant::now();
            let copy = std::hint::black_box(parser.screen().clone());
            times.push(start.elapsed());
            bytes = LIVE.load(Relaxed) - held;
            drop(copy);
        }
        format!("the copy alone {} ms, {} MiB", millis(times), mib(bytes))
    }

    #[test]
    fn measure_the_snapshot_before_and_after() {
        let machine = std::fs::read_to_string("/proc/cpuinfo").unwrap();
        let machine = machine
            .lines()
            .find(|line| line.starts_with("model name"))
            .unwrap_or("unknown machine");
        let mut report = format!("{machine}\n");
        type Line = fn(usize, usize) -> String;
        for (name, cols, lines, line) in [
            ("plain, 200 columns", 200, LINES, plain as Line),
            ("plain, 200 columns", 200, 1_000, plain),
            ("build log, 200 columns", 200, LINES, log),
            ("diff on a background, 200 columns", 200, LINES, diff),
            ("every word coloured, 200 columns", 200, LINES, dense),
            ("every word coloured, 200 columns", 200, 1_000, dense),
            ("every word coloured, 120 columns", 120, LINES, dense),
        ] {
            let output: String = (0..lines + 49)
                .map(|number| line(number, cols) + "\r\n")
                .collect();
            let size = Size {
                cols: cols as u16,
                rows: 50,
            };
            writeln!(
                report,
                "{name}, {lines} lines: {} bytes printed, {}",
                output.len(),
                copy(size, lines, &output)
            )
            .unwrap();
            measure!(report, after, size, lines, &output);
            measure!(report, before, size, lines, &output);
            for count in [100, 2_000] {
                measure_read!(report, after, size, lines, &output, count);
                measure_read!(report, before, size, lines, &output, count);
            }
        }
        // Red on purpose: a green test keeps its output to itself.
        panic!("ADE-462 measurement\n{report}");
    }
}
