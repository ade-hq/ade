//! Running fake programs, and the fixture's emulation (contract 1.7), so the contract suite drives
//! the fakes with the same command lines it gives the real `ade-platform-fixture`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::fixture::{CURSOR_QUERY, FixtureArgs, Fnv1a64, READY_LINE, append_marker, flood_byte};
use super::paths::canonical_path;
use super::world::{Event, FakeProgram, ProcCtx, World};
use crate::Environment;
use crate::portable::names::FIXTURE_EXE;
use crate::types::{ExitStatus, Signal};

/// Registered programs need no on-disk executable, but directory aliases still refer to the same
/// program when a caller resolves a path before launch.
pub(super) fn key(path: &Path) -> PathBuf {
    canonical_path(path).map_or_else(|_| path.to_owned(), |path| path.as_path().to_owned())
}

/// The program for `path`: a registered one, or the fixture's emulation for any file whose stem is
/// `ade-platform-fixture`.
pub(crate) fn lookup(world: &World, path: &Path) -> Option<FakeProgram> {
    let key = key(path);
    if let Some(program) = world.lock().programs.get(&key).cloned() {
        return Some(program);
    }
    let stem = path.file_stem()?.to_str()?;
    (stem == FIXTURE_EXE).then(fixture_program)
}

pub(crate) fn fixture_program() -> FakeProgram {
    Arc::new(run_fixture)
}

/// Runs `program` on its own thread as process `pid`. A program that returns without ending its
/// process exits 0; one that panics exits 101.
pub(crate) fn start(
    world: Arc<World>,
    pid: u32,
    program: FakeProgram,
    args: Vec<String>,
    env: Environment,
) {
    let thread_world = world.clone();
    world.lock().exiting.insert(pid);
    let spawned = std::thread::Builder::new()
        .name(format!("fake-proc-{pid}"))
        .spawn(move || {
            let ctx = ProcCtx {
                world: thread_world.clone(),
                pid,
                env,
            };
            let result = catch_unwind(AssertUnwindSafe(|| program(ctx, args)));
            retire(
                &thread_world,
                pid,
                Some(if result.is_ok() { 0 } else { 101 }),
            );
        });
    if spawned.is_err() {
        retire(&world, pid, None);
    }
}

/// The end of `pid`'s program thread: ends the process (with `code`, or an unknown status when
/// the thread never ran), frees the pid for reuse and wakes every waiter, `reuse_pid` among
/// them. The only place a pid leaves `exiting`.
fn retire(world: &World, pid: u32, code: Option<u32>) {
    let mut state = world.lock();
    let status = code.map_or(ExitStatus::Unknown, |code| state.exit_status(code));
    state.end(pid, status);
    state.exiting.remove(&pid);
    drop(state);
    world.notify();
}

fn mark(args: &FixtureArgs, line: &str) {
    if let Some(marker) = &args.marker {
        let _ = append_marker(marker, line);
    }
}

fn finish(ctx: &ProcCtx, args: &FixtureArgs, code: u32) {
    mark(args, &format!("exit {code}"));
    ctx.exit(code);
}

fn run_fixture(ctx: ProcCtx, argv: Vec<String>) {
    let Ok(args) = FixtureArgs::parse(&argv) else {
        ctx.exit(2);
        return;
    };
    if args.as_grandchild {
        run_grandchild(&ctx, &args);
        return;
    }
    mark(&args, &format!("entry {}", ctx.pid()));
    ctx.catch_signals();
    if args.raw {
        ctx.set_isig(false);
    }
    if args.core_like {
        mark(&args, "core-like is not emulated by the fakes");
        ctx.exit(4);
        return;
    }
    if args.grandchild
        && ctx
            .spawn_child(
                PathBuf::from(FIXTURE_EXE),
                args.grandchild_args(),
                args.setsid,
            )
            .is_err()
    {
        return;
    }
    if ctx.write_out(READY_LINE).is_err() {
        return;
    }
    mark(&args, "ready");
    if args.query_cursor {
        if ctx.write_out(CURSOR_QUERY).is_err() {
            return;
        }
        mark(&args, "query-sent");
    }
    if let Some(total) = args.flood {
        let mut sent = 0u64;
        let mut chunk = Vec::with_capacity(8192);
        while sent < total {
            chunk.clear();
            let n = (total - sent).min(8192);
            chunk.extend((sent..sent + n).map(flood_byte));
            if ctx.write_out(&chunk).is_err() {
                return;
            }
            sent += n;
        }
        mark(&args, &format!("flooded {total}"));
    }
    if args.list_fds {
        mark(&args, "fds 0,1,2");
    }
    if args.report_size
        && let Some(size) = ctx.terminal_size()
    {
        mark(&args, &format!("size {}x{}", size.cols(), size.rows()));
    }
    if args.exits_after_setup() {
        finish(&ctx, &args, args.exit.unwrap_or(0));
        return;
    }

    let read_from = args
        .read_after_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    let mut eof = false;
    let mut total = 0u64;
    let mut hash = Fnv1a64::new();
    loop {
        let reading = args.reads() && !eof && read_from.is_none_or(|t| Instant::now() >= t);
        let Ok(event) = ctx.next_event(reading, Duration::from_millis(50)) else {
            return;
        };
        match event {
            Event::Signal(signal) => {
                mark(&args, &format!("signal {}", ctx.signal_label(signal)));
                let ignored = (signal == Signal::Hangup && args.ignore_hup)
                    || (signal == Signal::Terminate && args.ignore_term);
                if !ignored {
                    ctx.die_by(signal);
                    return;
                }
            }
            Event::Resize(size) => {
                if args.report_size {
                    mark(&args, &format!("size {}x{}", size.cols(), size.rows()));
                }
            }
            Event::Input(bytes) => {
                mark(&args, &format!("read {}", bytes.len()));
                if args.echo && ctx.write_out(&bytes).is_err() {
                    return;
                }
                if let Some(expect) = args.expect {
                    let take = (expect - total).min(bytes.len() as u64) as usize;
                    hash.update(&bytes[..take]);
                    total += take as u64;
                    if total >= expect {
                        mark(&args, &format!("input {expect} {:016x}", hash.finish()));
                        finish(&ctx, &args, args.exit.unwrap_or(0));
                        return;
                    }
                }
            }
            Event::Eof => {
                if args.ignore_hup {
                    eof = true;
                } else {
                    finish(&ctx, &args, args.exit.unwrap_or(0));
                    return;
                }
            }
            Event::Tick => {}
        }
    }
}

fn run_grandchild(ctx: &ProcCtx, args: &FixtureArgs) {
    ctx.catch_signals();
    if args.double_fork {
        let last = FixtureArgs {
            double_fork: false,
            setsid: false,
            ..args.clone()
        };
        let _ = ctx.spawn_child(PathBuf::from(FIXTURE_EXE), last.grandchild_args(), false);
        ctx.exit(0);
        return;
    }
    mark(args, &format!("grandchild {}", ctx.pid()));
    loop {
        match ctx.sleep(Duration::from_secs(1)) {
            Err(_) => return,
            Ok(Some(signal)) => {
                mark(
                    args,
                    &format!("grandchild-signal {}", ctx.signal_label(signal)),
                );
                if signal == Signal::Interrupt {
                    ctx.die_by(signal);
                    return;
                }
            }
            Ok(None) => {}
        }
    }
}
