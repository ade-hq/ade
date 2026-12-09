//! The `fake/` rows of 9.3: behaviour only an injected fault can produce, run against the fakes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ade_platform::fake::{
    CancelRace, CloseModel, Durability, FakeContainment, FakeFaults, InputModel, file_trace,
    trace_flushes_waiting,
};
use ade_platform::{
    CLOSE_EXTRA, OutputEnd, PtyOutput, RESIZE_BOUND, SPAWN_BOUND, Settled, Stage, TerminalState,
    Trace, UnitState, Verdict, publish_backup,
};

use super::harness::{Collect, Env, SLACK, WAIT, fake_with, size, wait_until};

fn windows(name: &'static str, faults: impl FnOnce(&mut FakeFaults)) -> Env {
    fake_with(name, FakeContainment::Job, faults)
}

pub fn pty_output_fence() {
    let env = windows("fence", |f| {
        f.close = CloseModel::PseudoConsole { hang: true }
    });
    let (child, sink) = env.spawn_pty(&["--flood", "8388608", "--ignore-hup", "--no-read"]);
    assert!(
        sink.wait(WAIT, |s| s.bytes.len() > 64 * 1024),
        "the child floods"
    );
    let control = Arc::new(child.control);
    let closer = {
        let control = control.clone();
        std::thread::spawn(move || control.close(Duration::from_secs(1)))
    };
    control.detach_output();
    let calls = sink.snapshot(|s| s.calls.len());
    let respawn = env.spawn_pty(&["--echo"]);
    assert!(respawn.1.wait_bytes(b"ready", WAIT));
    let report = closer.join().expect("closer").expect("close");
    assert!(report.forced);
    if let Some(handle) = env.fake_handle() {
        handle.release_hung_calls();
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        sink.snapshot(|s| s.calls.len()),
        calls,
        "no call after detach_output returned"
    );
    assert!(
        sink.snapshot(|s| !s.calls.contains(&'c')),
        "not even closed"
    );
    let own = respawn.1.snapshot(|s| s.bytes.clone());
    assert!(
        !own.contains(&b'?'),
        "the respawn's sink sees no flood bytes"
    );
    let _ = respawn.0.control.close(Duration::from_secs(1));
}

/// Counts sink calls made before the test set `returned`, which it does right after `spawn`
/// returns (decision 24).
#[derive(Default)]
struct Fenced {
    returned: AtomicBool,
    early: AtomicUsize,
    inner: Collect,
}

impl Fenced {
    fn check(&self) {
        if !self.returned.load(Ordering::SeqCst) {
            self.early.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl PtyOutput for Fenced {
    fn bytes(&self, chunk: &[u8]) {
        self.check();
        self.inner.bytes(chunk);
    }

    fn settled(&self, result: Settled) {
        self.check();
        self.inner.settled(result);
    }

    fn closed(&self, end: OutputEnd) {
        self.check();
        self.inner.closed(end);
    }
}

pub fn pty_sink_after_spawn() {
    // The child runs and writes its ready line while `spawn` still takes 300 ms after building its
    // return value, so the line exists before `spawn` returns and must not reach the sink before.
    let env = fake_with("after", FakeContainment::Cgroup, |f| {
        f.spawn_return_delay = Some(Duration::from_millis(300));
    });
    let sink = Arc::new(Fenced::default());
    let child = env
        .platform
        .pty
        .spawn(&env.spec(&["--echo"]), size(80, 24), sink.clone())
        .expect("spawn");
    sink.returned.store(true, Ordering::SeqCst);
    assert!(sink.inner.wait_bytes(b"ready", WAIT));
    let _ = child.control.close(Duration::from_secs(1));
    assert!(sink.inner.wait_closed(WAIT).is_some());
    assert_eq!(
        sink.early.load(Ordering::SeqCst),
        0,
        "a sink call came before spawn returned"
    );

    let env = fake_with("abandoned", FakeContainment::Cgroup, |f| {
        f.spawn_delay = Some(SPAWN_BOUND + Duration::from_millis(500));
    });
    let sink = Arc::new(Collect::default());
    let err = env
        .platform
        .pty
        .spawn(&env.spec(&["--echo"]), size(80, 24), sink.clone())
        .err()
        .expect("the spawn passes its bound");
    assert_eq!(err.code(), "timeout");
    assert_eq!(sink.wait_closed(WAIT).as_deref(), Some("abandoned"));
    assert!(
        sink.snapshot(|s| s.bytes.is_empty()),
        "no bytes from an abandoned spawn"
    );
}

pub fn pty_spawn_timeout_abandons() {
    let env = fake_with("timeout", FakeContainment::Cgroup, |f| {
        f.spawn_delay = Some(SPAWN_BOUND + Duration::from_millis(500));
    });
    let sink = Arc::new(Collect::default());
    let started = Instant::now();
    let err = env
        .platform
        .pty
        .spawn(&env.spec(&["--echo"]), size(80, 24), sink.clone())
        .err()
        .expect("timeout");
    assert_eq!(err.code(), "timeout");
    assert!(
        started.elapsed() <= SPAWN_BOUND + SLACK,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(sink.wait_closed(WAIT).as_deref(), Some("abandoned"));
    // The trace event follows the late child's creation; the sink may hear of it first.
    let abandoned = || {
        env.trace
            .lines()
            .into_iter()
            .find(|l| l.contains("\"stage\":\"spawn_abandoned\""))
    };
    assert!(
        wait_until(WAIT, || abandoned().is_some()),
        "the late child is traced"
    );
    let line = abandoned().expect("traced");
    let pid: u32 = serde_json::from_str::<serde_json::Value>(&line).expect("json")["pid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .expect("pid");
    let handle = env.fake_handle().expect("fake");
    assert!(
        wait_until(WAIT, || handle.identity_of(pid).is_none()),
        "the late child is killed"
    );
}

pub fn pty_input_cancel_races() {
    // More than the fake's input buffer holds, so each write waits and is cancelled at `wait`.
    let chunk = vec![b'y'; 64 * 1024];
    let env = windows("in-full", |f| {
        f.input = InputModel::Overlapped {
            cancel: CancelRace::CompletesInFull,
        };
    });
    let (child, sink) = env.spawn_pty(&["--no-read"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let mut input = child.input;
    let n = input
        .write(&chunk, Duration::from_millis(100))
        .expect("write");
    assert_eq!(
        n,
        chunk.len(),
        "a cancelled write that completed in full returns the full count"
    );
    let _ = child.control.close(Duration::from_secs(1));

    let env = windows("late", |f| {
        f.input = InputModel::Overlapped {
            cancel: CancelRace::Late(Duration::from_millis(400)),
        };
    });
    let (child, sink) = env.spawn_pty(&["--no-read"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let mut input = child.input;
    let err = input
        .write(&chunk, Duration::from_millis(100))
        .expect_err("unsettled");
    assert!(
        matches!(err, ade_platform::PlatformError::InputUnsettled { len } if len == chunk.len()),
        "{err}"
    );
    assert_eq!(
        child.control.state(),
        TerminalState::InputFaulted { len: chunk.len() }
    );
    let again = input
        .write(b"more", Duration::from_millis(100))
        .expect_err("repeats");
    assert_eq!(again.code(), "input_unsettled");
    child.control.close(Duration::from_secs(1)).expect("close");
    assert!(sink.wait_closed(WAIT).is_some());
    let calls = sink.snapshot(|s| s.calls.clone());
    let settled = calls
        .iter()
        .position(|c| *c == 's')
        .expect("Settled::Input arrives");
    let closed = calls.iter().position(|c| *c == 'c').expect("closed");
    assert!(settled < closed, "{calls:?}");
    assert!(sink.snapshot(|s| {
        s.settled
            .iter()
            .any(|r| matches!(r, Settled::Input { len, .. } if *len == chunk.len()))
    }));
}

pub fn pty_resize_settled() {
    // Each OS resize takes 2.5 bounds, so every call below times out while the one before it is
    // still running: 100 runs and applies, 110 waits and is replaced by 120 before it runs, and 120
    // applies. Margins between the steps are about a second.
    let delay = RESIZE_BOUND * 5 / 2;
    let env = fake_with("resize", FakeContainment::Cgroup, |f| {
        f.resize_delay = Some(delay);
    });
    let (child, sink) = env.spawn_pty(&["--no-read"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let control = &child.control;
    for cols in [100, 110, 120] {
        let started = Instant::now();
        let err = control
            .resize(size(cols, 30))
            .expect_err("the resize outlives its bound");
        assert_eq!(err.code(), "timeout");
        assert!(
            started.elapsed() <= RESIZE_BOUND + SLACK,
            "{:?}",
            started.elapsed()
        );
    }
    let want = vec![
        Settled::Resize {
            size: size(100, 30),
            applied: true,
        },
        Settled::Resize {
            size: size(110, 30),
            applied: false,
        },
        Settled::Resize {
            size: size(120, 30),
            applied: true,
        },
    ];
    assert!(
        sink.wait(WAIT, |s| s.settled.len() >= 3),
        "{:?}",
        sink.snapshot(|s| s.settled.clone())
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        sink.snapshot(|s| s.settled.clone()),
        want,
        "exactly one result per timed-out call, in order"
    );
    assert_eq!(control.size(), size(120, 30));
    let _ = control.close(Duration::from_secs(1));
}

pub fn pty_close_hung_pseudoconsole() {
    let env = windows("hung", |f| {
        f.close = CloseModel::PseudoConsole { hang: true }
    });
    let (child, sink) = env.spawn_pty(&["--ignore-hup", "--grandchild"]);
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
    assert_eq!(report.unit, UnitState::Empty, "the job was killed");
    assert_eq!(
        child.control.state(),
        TerminalState::Wedged {
            call: "ClosePseudoConsole"
        }
    );
    env.fake_handle().expect("fake").release_hung_calls();
    assert!(wait_until(WAIT, || child.control.state() == TerminalState::Closed));
}

pub fn tree_unit_unknown() {
    let env = fake_with("unknown", FakeContainment::Cgroup, |f| {
        f.unit_check_hangs = true;
        f.members_check_hangs = true;
    });
    let child = env.spawn_piped(
        &["--no-read"],
        ade_platform::PipedStdio {
            stdin: true,
            stdout: false,
            stderr: false,
        },
    );
    let started = Instant::now();
    let unit = child.tree.unit().expect("unit");
    assert!(matches!(unit, UnitState::Unknown { .. }), "{unit:?}");
    assert!(started.elapsed() <= ade_platform::MEMBERS_BOUND + SLACK);
    assert!(!child.tree.members().expect("members").complete);
    for state in [
        UnitState::Live { members: 1 },
        UnitState::NoneFound,
        UnitState::Found {
            members: Vec::new(),
        },
        UnitState::Unknown { reason: "x" },
    ] {
        assert!(!state.proves_empty(), "{state:?}");
    }
    assert!(UnitState::Empty.proves_empty());
}

const FINAL: &str = "store-v3.db";

fn leftover(dir: &Path, name: &str, hex: &str, body: &[u8]) -> PathBuf {
    let path = dir.join(format!("{name}.tmp-{hex}"));
    std::fs::write(&path, body).expect("leftover");
    path
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Valid: a body that starts with "good"; Invalid: "bad"; anything else is inconclusive.
fn by_body(path: &Path) -> Result<Verdict, String> {
    let body = std::fs::read(path).map_err(|e| e.to_string())?;
    if body.starts_with(b"good") {
        Ok(Verdict::Valid)
    } else if body == b"bad" {
        Ok(Verdict::Invalid {
            reason: "corrupt".into(),
        })
    } else {
        Err("check could not finish".into())
    }
}

pub fn backup_publish_outcomes() {
    let run = |label: &'static str,
               faults: fn(&mut FakeFaults),
               write_ok: bool,
               verdict: Result<Verdict, String>| {
        let env = fake_with(label, FakeContainment::Cgroup, faults);
        let dir = env.dir.join("backups");
        std::fs::create_dir_all(&dir).expect("dir");
        let final_path = dir.join(FINAL);
        let verdict = std::cell::RefCell::new(Some(verdict));
        let result = publish_backup(
            env.platform.paths.as_ref(),
            &final_path,
            &mut |temp| {
                std::fs::write(temp, b"new").map_err(|e| e.to_string())?;
                if write_ok {
                    Ok(())
                } else {
                    Err("disk full".into())
                }
            },
            &mut |_| verdict.borrow_mut().take().unwrap_or(Ok(Verdict::Valid)),
        );
        (result, names(&dir), env)
    };

    let (ok, files, _env) = run("ok", |_| {}, true, Ok(Verdict::Valid));
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(files, [FINAL]);

    let (err, files, _env) = run("write", |_| {}, false, Ok(Verdict::Valid));
    assert!(matches!(
        err,
        Err(ade_platform::PlatformError::Backup { step: "write", .. })
    ));
    assert!(files.is_empty(), "{files:?}");

    let (err, files, _env) = run(
        "verify",
        |_| {},
        true,
        Ok(Verdict::Invalid {
            reason: "bad".into(),
        }),
    );
    assert!(matches!(
        err,
        Err(ade_platform::PlatformError::Backup { step: "verify", .. })
    ));
    assert!(files.is_empty(), "{files:?}");

    let (err, files, _env) = run("verify-err", |_| {}, true, Err("busy".into()));
    assert!(matches!(
        err,
        Err(ade_platform::PlatformError::Backup { step: "verify", .. })
    ));
    assert!(files.is_empty(), "{files:?}");

    let (err, files, _env) = run(
        "unsupported",
        |f| f.paths.rename = Durability::Unsupported,
        true,
        Ok(Verdict::Valid),
    );
    assert_eq!(err.err().map(|e| e.code()), Some("unsupported"));
    assert!(files.is_empty(), "{files:?}");

    let (err, files, _env) = run(
        "not-durable",
        |f| {
            f.paths.rename = Durability::Fails;
            f.paths.sync_dir = Durability::Fails;
        },
        true,
        Ok(Verdict::Valid),
    );
    assert_eq!(err.err().map(|e| e.code()), Some("not_durable"));
    assert_eq!(files, [FINAL], "renamed but not durable");

    let (ok, files, _env) = run(
        "repeated",
        |f| f.paths.rename = Durability::Fails,
        true,
        Ok(Verdict::Valid),
    );
    assert!(ok.is_ok(), "a repeated directory flush settles it: {ok:?}");
    assert_eq!(files, [FINAL]);

    // Conflict: the final name exists and stays as it was.
    let env = fake_with("conflict", FakeContainment::Cgroup, |_| {});
    let dir = env.dir.join("backups");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join(FINAL), b"old").expect("existing");
    let err = publish_backup(
        env.platform.paths.as_ref(),
        &dir.join(FINAL),
        &mut |temp| std::fs::write(temp, b"new").map_err(|e| e.to_string()),
        &mut |_| Ok(Verdict::Valid),
    );
    assert_eq!(err.err().map(|e| e.code()), Some("conflict"));
    assert_eq!(names(&dir), [FINAL]);
    assert_eq!(std::fs::read(dir.join(FINAL)).expect("read"), b"old");

    // Leftovers of each crash point are settled first and never count for this call. Every one is
    // checked, the one named after this call's own final name included.
    let env = fake_with("leftovers", FakeContainment::Cgroup, |_| {});
    let dir = env.dir.join("backups");
    std::fs::create_dir_all(&dir).expect("dir");
    leftover(&dir, "store-v2.db", "0123456789abcdef", b"good");
    let inconclusive = leftover(&dir, "store-v1.db", "00000000000000aa", b"???");
    leftover(&dir, "store-v0.db", "00000000000000bb", b"bad");
    let same = leftover(&dir, FINAL, "00000000000000cc", b"good");
    leftover(&dir, FINAL, "00000000000000dd", b"bad");
    let failed = publish_backup(
        env.platform.paths.as_ref(),
        &dir.join(FINAL),
        &mut |_| Err("disk full".into()),
        &mut by_body,
    );
    assert!(failed.is_err(), "no leftover lets the migration start");
    let mut expected = vec![
        "store-v1.db.tmp-00000000000000aa".to_owned(),
        "store-v2.db".to_owned(),
        format!("{FINAL}.tmp-00000000000000cc"),
    ];
    expected.sort();
    assert_eq!(names(&dir), expected);
    let published = publish_backup(
        env.platform.paths.as_ref(),
        &dir.join(FINAL),
        &mut |temp| std::fs::write(temp, b"good").map_err(|e| e.to_string()),
        &mut by_body,
    )
    .expect("publish");
    assert_eq!(published.retained, [inconclusive.clone(), same.clone()]);
    assert!(published.recovered.is_empty() && published.unconfirmed.is_empty());
    assert!(dir.join(FINAL).exists());
    assert!(dir.join("store-v2.db").exists());

    // An older valid leftover whose rename completes but whose directory flush fails: with the
    // repeated flush it is recovered; when that fails too it is reported where it now is, apart from
    // the retained ones, and this call's own backup is still the one at the final name.
    for (label, repeat_fails) in [("leftover-flush", false), ("leftover-unconfirmed", true)] {
        let env = fake_with(label, FakeContainment::Cgroup, |_| {});
        let dir = env.dir.join("backups");
        std::fs::create_dir_all(&dir).expect("dir");
        let older = dir.join("store-v2.db");
        let temp = leftover(&dir, "store-v2.db", "0123456789abcdef", b"good-old");
        if let Some(handle) = env.fake_handle() {
            handle.set_faults(|f| {
                f.paths.not_durable_onto = vec![older.clone()];
                if repeat_fails {
                    f.paths.sync_dir = Durability::Fails;
                }
            });
        }
        let published = publish_backup(
            env.platform.paths.as_ref(),
            &dir.join(FINAL),
            &mut |temp| std::fs::write(temp, b"good-new").map_err(|e| e.to_string()),
            &mut by_body,
        )
        .expect("the new backup is published");
        let older_list = vec![older.clone()];
        let (recovered, unconfirmed) = if repeat_fails {
            (Vec::new(), older_list)
        } else {
            (older_list, Vec::new())
        };
        assert_eq!(
            published,
            ade_platform::Published {
                recovered,
                retained: Vec::new(),
                unconfirmed,
            },
            "{label}"
        );
        assert!(!temp.exists(), "{label}: the leftover's old name is gone");
        assert_eq!(names(&dir), ["store-v2.db", FINAL], "{label}");
        assert_eq!(std::fs::read(&older).expect("older"), b"good-old");
        assert_eq!(
            std::fs::read(dir.join(FINAL)).expect("final"),
            b"good-new",
            "{label}: the final name holds this call's backup"
        );
    }
}

/// A trace writer whose first write waits for the test, emits one more event through the trace
/// and then fails; later writes succeed.
struct FailOnce {
    release: std::sync::mpsc::Receiver<()>,
    trace: Arc<std::sync::OnceLock<std::sync::Weak<Trace>>>,
    failed: bool,
    lines: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl std::io::Write for FailOnce {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !self.failed {
            self.failed = true;
            let _ = self.release.recv();
            if let Some(trace) = self.trace.get().and_then(std::sync::Weak::upgrade) {
                trace.emit("t", None, Stage::SpawnBegin);
            }
            return Err(std::io::Error::other("injected write failure"));
        }
        self.lines
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A flush settles by event sequence. An event whose write failed keeps every flush that
/// covers it incomplete, even when newer events are written while that flush waits.
pub fn trace_flush_after_failed_write() {
    let (release, released) = std::sync::mpsc::channel();
    let slot = Arc::new(std::sync::OnceLock::new());
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let trace = Arc::new(
        file_trace(Box::new(FailOnce {
            release: released,
            trace: slot.clone(),
            failed: false,
            lines: lines.clone(),
        }))
        .expect("trace"),
    );
    let _ = slot.set(Arc::downgrade(&trace));
    // Event 1, urgent: the writer takes it at once and waits inside its first write.
    trace.emit("t", None, Stage::SpawnBegin);
    let flusher = {
        let trace = trace.clone();
        std::thread::spawn(move || trace.flush(WAIT))
    };
    assert!(
        wait_until(WAIT, || trace_flushes_waiting(&trace) == 1),
        "the flush waits"
    );
    // The flush's target is event 1 alone. Its write fails while event 2 arrives, and the resumed
    // writer writes event 2 at once.
    release.send(()).expect("release the writer");
    let mark = flusher.join().expect("the flush returns");
    assert_eq!(
        (mark.target, mark.written, mark.dropped),
        (1, 0, 0),
        "{mark:?}"
    );
    assert!(!mark.complete, "a failed event keeps the flush incomplete");
    assert_eq!(mark.writer_error, Some("write"));
    let mark = trace.flush(WAIT);
    assert_eq!(
        (mark.target, mark.written, mark.dropped),
        (2, 1, 0),
        "{mark:?}"
    );
    assert!(!mark.complete, "event 1 never reaches the file");
    let text = String::from_utf8(lines.lock().unwrap_or_else(|p| p.into_inner()).clone())
        .expect("UTF-8 lines");
    let events: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(events.len(), 1, "{text}");
    assert!(
        serde_json::from_str::<serde_json::Value>(events[0]).is_ok(),
        "{text}"
    );
}
