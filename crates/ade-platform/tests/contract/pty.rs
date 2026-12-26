//! PTY rows of 9.3 (contract 1.4, 1.6).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ade_platform::fake::fixture::{flood_byte, fnv1a64};
use ade_platform::{
    CLOSE_EXTRA, Delivery, ExitStatus, INPUT_CLOSE_BOUND, PipedStdio, PtySize, RESIZE_BOUND,
    TerminalState,
};

use super::harness::{Env, SLACK, WAIT, markers, size, wait_marker, wait_until};

const MIB: usize = 1024 * 1024;

fn arg(path: &std::path::Path) -> String {
    path.display().to_string()
}

pub fn pty_round_trip(env: &Env) {
    // Raw mode: the terminal neither buffers the line nor echoes, so "hello" in the output can only
    // be the fixture's own write, and its marker shows it read exactly those bytes.
    let marker = env.marker("m");
    let (child, sink) = env.spawn_pty(&[
        "--raw",
        "--echo",
        "--expect",
        "5",
        "--marker",
        &arg(&marker),
    ]);
    assert!(sink.wait_bytes(b"ready", WAIT), "the ready line arrives");
    let mut input = child.input;
    assert_eq!(input.write(b"hello", WAIT).expect("write"), 5);
    let read = wait_marker(&marker, WAIT, |l| l.starts_with("input ")).expect("the fixture reads");
    assert_eq!(read, format!("input 5 {:016x}", fnv1a64(b"hello")));
    assert!(
        sink.wait_bytes(b"hello", WAIT),
        "the fixture's echo arrives"
    );
    let lines = markers(&marker);
    assert!(lines.iter().any(|l| l.starts_with("entry ")), "{lines:?}");
    assert!(lines.iter().any(|l| l == "ready"), "{lines:?}");
    child.control.close(Duration::from_secs(1)).expect("close");
    assert_eq!(sink.overlaps.load(std::sync::atomic::Ordering::SeqCst), 0);
}

pub fn pty_spawn_bad_cwd(env: &Env) {
    let mut spec = env.spec(&["--echo"]);
    spec.cwd = env.dir.join("missing");
    let sink = Arc::new(super::harness::Collect::default());
    let err = env
        .platform
        .pty
        .spawn(&spec, size(80, 24), sink.clone())
        .err()
        .expect("a missing working directory is refused");
    assert_eq!(err.code(), "not_found", "{err}");
    assert!(sink.snapshot(|s| s.bytes.is_empty()));
}

pub fn pty_ten_terminals(env: &Env) {
    let started = Instant::now();
    let children: Vec<_> = (0..10)
        .map(|i| {
            let marker = env.marker(&format!("t{i}"));
            env.spawn_pty(&["--marker", &arg(&marker), "--exit", "0"])
        })
        .collect();
    for (_, sink) in &children {
        assert!(sink.wait_bytes(b"ready", WAIT));
    }
    for (child, sink) in &children {
        assert!(sink.wait_closed(WAIT).is_some(), "each reader ends");
        assert!(
            child.tree.wait(WAIT).expect("wait").is_some(),
            "each fixture exits"
        );
    }
    assert!(
        started.elapsed() < Duration::from_secs(45),
        "{:?}",
        started.elapsed()
    );
    assert!(!env.trace.lines().is_empty(), "the stage trace is kept");
}

pub fn pty_eof_after_exit(env: &Env) {
    let (child, sink) = env.spawn_pty(&["--exit", "0"]);
    assert_eq!(sink.wait_closed(WAIT).as_deref(), Some("eof"));
    assert!(child.tree.wait(WAIT).expect("wait").is_some());
}

pub fn pty_output_order(env: &Env) {
    let flood = MIB.to_string();
    let (child, sink) = env.spawn_pty(&["--flood", &flood, "--no-read"]);
    let expected: Vec<u8> = (0..MIB as u64).map(flood_byte).collect();
    // The PTY may translate the ready line's LF to CRLF. The flood starts after either form.
    let payload = |bytes: &[u8]| {
        let ready = bytes.windows(5).position(|w| w == b"ready")? + 5;
        let start = match bytes.get(ready..)? {
            [b'\r', b'\n', ..] => ready + 2,
            [b'\n', ..] => ready + 1,
            _ => return None,
        };
        let end = start + expected.len();
        (bytes.len() >= end).then_some(start..end)
    };
    assert!(
        sink.wait(WAIT, |s| payload(&s.bytes).is_some()),
        "1 MiB arrives after the ready line"
    );
    assert!(
        sink.snapshot(|s| payload(&s.bytes).is_some_and(|range| s.bytes[range] == expected)),
        "the flood arrives complete and in order"
    );
    assert_eq!(sink.overlaps.load(std::sync::atomic::Ordering::SeqCst), 0);
    child.control.close(Duration::from_secs(1)).expect("close");
}

/// Printable lines, so a terminal in canonical mode passes them unchanged.
fn lines(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| {
            if i % 64 == 63 {
                b'\n'
            } else {
                b'a' + (i % 26) as u8
            }
        })
        .collect()
}

pub fn pty_input_backpressure(env: &Env) {
    let marker = env.marker("m");
    let data = lines(256 * 1024);
    let expect = data.len().to_string();
    let (child, _sink) = env.spawn_pty(&[
        "--marker",
        &arg(&marker),
        "--read-after",
        "1500",
        "--expect",
        &expect,
    ]);
    let mut input = child.input;
    let wait = Duration::from_millis(100);
    let mut sent = 0;
    let mut partial = false;
    let deadline = Instant::now() + WAIT;
    while sent < data.len() {
        assert!(Instant::now() < deadline, "all input goes through");
        let started = Instant::now();
        let n = input.write(&data[sent..], wait).expect("write");
        assert!(
            started.elapsed() <= wait + SLACK,
            "write blocked {:?}",
            started.elapsed()
        );
        partial |= sent + n < data.len();
        sent += n;
    }
    assert!(
        partial,
        "the stopped reader made at least one write partial"
    );
    let line = wait_marker(&marker, WAIT, |l| l.starts_with("input ")).expect("input marker");
    assert_eq!(
        line,
        format!("input {} {:016x}", data.len(), fnv1a64(&data))
    );
    let _ = child.control.close(Duration::from_secs(1));
}

pub fn pty_input_closed(env: &Env) {
    let (child, sink) = env.spawn_pty(&["--no-read"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let mut input = child.input;
    let chunk = lines(64 * 1024);
    // Fill the input until a write takes nothing.
    let deadline = Instant::now() + WAIT;
    while input
        .write(&chunk, Duration::from_millis(50))
        .expect("fill")
        > 0
    {
        assert!(Instant::now() < deadline, "the input fills up");
    }
    // The writer says when it calls `write`; the input is full and nothing reads it, so that call
    // cannot return before the close begins, whichever of the two the OS sees first.
    let len = chunk.len();
    let (calling, called) = std::sync::mpsc::channel();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = calling.send(());
        let result = input.write(&chunk, Duration::from_secs(30));
        let result = result.map_err(|e| match e {
            ade_platform::PlatformError::InputUnsettled { len } => ("input_unsettled", len),
            other => (other.code(), 0),
        });
        let _ = tx.send((result, Instant::now()));
    });
    called.recv_timeout(WAIT).expect("the writer runs");
    let close_began = Instant::now();
    let _report = child.control.close(Duration::from_secs(1)).expect("close");
    let (result, returned) = rx.recv_timeout(WAIT).expect("the blocked write returns");
    assert!(
        returned >= close_began,
        "the write returned before the close began"
    );
    assert!(
        returned - close_began <= INPUT_CLOSE_BOUND + SLACK,
        "write returned {:?} after close began",
        returned - close_began
    );
    match result {
        Ok(n) => assert!(n > 0 && n <= len, "Ok only with a count: {n}"),
        Err(("closed", _)) => {}
        // Windows: a cancelled overlapped write that has not completed within 100 ms (1.4.3).
        Err(("input_unsettled", unsettled)) if env.windows => assert_eq!(unsettled, len),
        Err((code, _)) => panic!("the blocked write returned {code}"),
    }
}

pub fn pty_resize_reported(env: &Env) {
    let marker = env.marker("m");
    let (child, _sink) = env.spawn_pty(&["--report-size", "--marker", &arg(&marker)]);
    wait_marker(&marker, WAIT, |l| l == "size 80x24").expect("initial size");
    child.control.resize(size(100, 40)).expect("resize");
    assert_eq!(child.control.size(), size(100, 40));
    wait_marker(&marker, WAIT, |l| l == "size 100x40").expect("new size reported");
    let _ = child.control.close(Duration::from_secs(1));
}

pub fn pty_resize_while_flooding(env: &Env) {
    let flood = MIB.to_string();
    let (child, sink) = env.spawn_pty(&["--flood", &flood, "--no-read"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    for (cols, rows) in [(100, 30), (120, 40), (90, 20)] {
        let started = Instant::now();
        child.control.resize(size(cols, rows)).expect("resize");
        assert!(started.elapsed() <= RESIZE_BOUND + SLACK);
    }
    assert!(
        sink.wait(WAIT, |s| s.bytes.len() >= MIB),
        "the flood completes"
    );
    let _ = child.control.close(Duration::from_secs(1));
}

pub fn pty_size_range(env: &Env) {
    for (cols, rows) in [(2, 1), (500, 500)] {
        assert!(PtySize::new(cols, rows, 0, 0).is_ok());
    }
    for (cols, rows) in [(1, 1), (501, 1), (2, 0), (2, 501)] {
        assert_eq!(
            PtySize::new(cols, rows, 0, 0).err().map(|e| e.code()),
            Some("invalid_input")
        );
    }
    let sized = PtySize::new(2, 1, 640, 480).expect("size");
    let (child, _sink) = env.spawn_pty_sized(&["--no-read"], sized);
    let big = PtySize::new(500, 500, 0, 0).expect("size");
    child
        .control
        .resize(big)
        .expect("resize to the largest size");
    if env.windows {
        child
            .control
            .resize(PtySize::new(80, 24, 640, 480).expect("size"))
            .expect("resize");
        assert_eq!(
            child.control.size().pixels(),
            (0, 0),
            "pixels read back as 0"
        );
    }
    let _ = child.control.close(Duration::from_secs(1));
}

pub fn pty_interrupt_foreground(env: &Env) {
    for raw in [false, true] {
        let marker = env.marker(if raw { "raw" } else { "cooked" });
        let mut args = vec!["--grandchild", "--marker"];
        let path = arg(&marker);
        args.push(&path);
        if raw {
            args.push("--raw");
            if env.windows {
                args.extend(["--expect", "1"]);
            }
        }
        let (child, sink) = env.spawn_pty(&args);
        assert!(sink.wait_bytes(b"ready", WAIT));
        wait_marker(&marker, WAIT, |l| l.starts_with("grandchild ")).expect("grandchild");
        let delivery = child.control.interrupt_foreground().expect("interrupt");
        let mut input = child.input;
        if env.windows {
            assert_eq!(delivery, Delivery::AsInput(0x03));
            input.write(&[0x03], WAIT).expect("write Ctrl-C");
            if raw {
                ctrl_c_read(&marker);
            } else {
                wait_marker(&marker, WAIT, |l| l.starts_with("signal CTRL_C"))
                    .expect("interrupted");
            }
        } else {
            assert_eq!(delivery, Delivery::Sent);
            wait_marker(&marker, WAIT, |l| l == "grandchild-signal SIGINT")
                .expect("the foreground grandchild sees SIGINT");
            wait_marker(&marker, WAIT, |l| l == "signal SIGINT").expect("the root sees SIGINT");
        }
        let _ = child.control.close(Duration::from_secs(1));
    }
    if !env.windows {
        // Typed Ctrl-C interrupts only while ISIG is on.
        for raw in [false, true] {
            let marker = env.marker(if raw { "typed-raw" } else { "typed" });
            let path = arg(&marker);
            let mut args = vec!["--marker", path.as_str()];
            if raw {
                args.extend(["--raw", "--expect", "1"]);
            }
            let (child, sink) = env.spawn_pty(&args);
            assert!(sink.wait_bytes(b"ready", WAIT));
            let mut input = child.input;
            input.write(&[0x03], WAIT).expect("write Ctrl-C");
            if raw {
                ctrl_c_read(&marker);
            } else {
                wait_marker(&marker, WAIT, |l| l == "signal SIGINT").expect("interrupted");
            }
            let _ = child.control.close(Duration::from_secs(1));
        }
    }
}

/// In raw mode the fixture reads the typed Ctrl-C as the byte 0x03 and is not interrupted.
fn ctrl_c_read(marker: &std::path::Path) {
    let read = wait_marker(marker, WAIT, |l| l.starts_with("input ")).expect("raw mode reads it");
    assert_eq!(read, format!("input 1 {:016x}", fnv1a64(&[0x03])));
    let lines = markers(marker);
    assert!(
        !lines.iter().any(|l| l.starts_with("signal ")),
        "no interrupt in raw mode: {lines:?}"
    );
}

pub fn pty_close_bounded(env: &Env) {
    let (child, sink) = env.spawn_pty(&["--ignore-hup", "--ignore-term"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let grace = Duration::from_secs(1);
    let started = Instant::now();
    let report = child.control.close(grace).expect("close");
    assert!(
        started.elapsed() <= grace + CLOSE_EXTRA + SLACK,
        "{:?}",
        started.elapsed()
    );
    assert!(report.forced);
    assert!(sink.wait_closed(WAIT).is_some(), "the reader ends");
    assert!(matches!(
        child.control.state(),
        TerminalState::Closed | TerminalState::Wedged { .. }
    ));
}

pub fn pty_close_keeps_root_status(env: &Env) {
    let marker = env.marker("m");
    let (child, sink) = env.spawn_pty(&["--grandchild", "--exit", "7", "--marker", &arg(&marker)]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    wait_marker(&marker, WAIT, |l| l.starts_with("grandchild ")).expect("grandchild");
    assert!(
        child.tree.wait(WAIT).expect("wait").is_some(),
        "the root exits first"
    );
    let report = child.control.close(Duration::from_secs(1)).expect("close");
    let seven = if env.windows {
        ExitStatus::WindowsCode { code: 7 }
    } else {
        ExitStatus::UnixCode { code: 7 }
    };
    assert_eq!(report.root, seven);
}

pub fn pty_drop_closes(env: &Env) {
    let (child, sink) = env.spawn_pty(&["--no-read", "--ignore-hup"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let record = child.tree.record().expect("record");
    drop(child);
    let gone = wait_until(Duration::from_secs(1) + CLOSE_EXTRA + WAIT, || {
        let found = env
            .platform
            .processes
            .find_survivors(std::slice::from_ref(&record))
            .expect("survivors");
        found[0].exact.is_empty()
    });
    assert!(gone, "dropping the child ends the terminal");
}

pub fn child_fds_only_stdio(env: &Env) {
    if env.windows {
        ade_platform::fixture_fs::left_out(
            "the Windows fixture checks inherited handles separately",
        );
        return; // Windows: `windows/piped_handle_list` (9.3).
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let noise: Vec<_> = (0..2)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let _listener = std::net::TcpListener::bind("127.0.0.1:0");
                    let _pipe = std::io::pipe();
                }
            })
        })
        .collect();
    for i in 0..20 {
        let marker = env.marker(&format!("fds{i}"));
        let args = ["--list-fds", "--exit", "0", "--marker", &arg(&marker)];
        if i % 2 == 0 {
            let (child, _sink) = env.spawn_pty(&args);
            assert!(child.tree.wait(WAIT).expect("wait").is_some());
        } else {
            let child = env.spawn_piped(
                &args,
                PipedStdio {
                    stdin: true,
                    stdout: true,
                    stderr: true,
                },
            );
            assert!(child.tree.wait(WAIT).expect("wait").is_some());
        }
        let line = wait_marker(&marker, WAIT, |l| l.starts_with("fds ")).expect("fds marker");
        assert_eq!(line, "fds 0,1,2", "fixture {i}");
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    for thread in noise {
        let _ = thread.join();
    }
}
