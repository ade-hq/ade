//! ADE-640, a probe and never merged: what one start of git costs, taken apart.
#![cfg(unix)]

use std::ffi::{OsString, c_int};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ade_platform::{
    Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, PlatformConfig, ProcessSupervisor,
};

#[repr(C)]
struct Limit {
    soft: u64,
    hard: u64,
}

unsafe extern "C" {
    fn getrlimit(resource: c_int, limit: *mut Limit) -> c_int;
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
}

const NOFILE: c_int = if cfg!(target_os = "macos") { 8 } else { 7 };
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;
/// A product start above this limit would take minutes on macOS.
const HIGHEST: u64 = 2_000_000;

fn limit() -> Limit {
    let mut limit = Limit { soft: 0, hard: 0 };
    // SAFETY: getrlimit fills the two fields.
    assert_eq!(unsafe { getrlimit(NOFILE, &mut limit) }, 0);
    limit
}

/// The loop that a child runs before exec on macOS, in this process.
fn mark_descriptors(end: c_int) -> Duration {
    let begun = Instant::now();
    for fd in 3..end {
        // SAFETY: marks an open descriptor close-on-exec, and is refused for any other number.
        unsafe {
            fcntl(fd, F_SETFD, FD_CLOEXEC);
        }
    }
    begun.elapsed()
}

#[derive(Clone, Copy, Debug)]
enum Start {
    /// The standard library's own, which can use `posix_spawn`.
    Standard,
    /// The standard library's with an empty step before exec, which forces fork and exec.
    Fork,
    /// `spawn_piped`, as the product starts git.
    Product,
}

struct Place {
    _folder: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    git: PathBuf,
    env: Environment,
    platform: Platform,
}

impl Place {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|file| file.is_absolute() && file.is_file())
            .unwrap();
        let home = root.join("home");
        let repo = root.join("repo");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::write(home.join("gitconfig"), "").unwrap();
        let mut env = Environment::new();
        env.set("PATH", path);
        env.set("HOME", home.as_os_str());
        env.set("GIT_CONFIG_GLOBAL", home.join("gitconfig").as_os_str());
        env.set("GIT_CONFIG_NOSYSTEM", "1");
        env.set("LC_ALL", "C");
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(format!("p{}", std::process::id())),
            ..PlatformConfig::default()
        })
        .unwrap();
        let place = Self {
            _folder: folder,
            root,
            repo,
            git,
            env,
            platform,
        };
        place.git(&["init", "-q", "--initial-branch=main"]);
        for (name, value) in [
            ("maintenance.auto", "false"),
            ("gc.auto", "0"),
            ("user.name", "Probe"),
            ("user.email", "probe@example.invalid"),
        ] {
            place.git(&["config", name, value]);
        }
        for number in 0..5 {
            fs::write(
                place.repo.join(format!("file{number}")),
                format!("{number}\n"),
            )
            .unwrap();
        }
        place.git(&["add", "--all"]);
        place.git(&["commit", "-q", "-m", "files"]);
        place
    }

    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(&self.repo)
            .env_clear()
            .envs(self.env.iter())
            .stdin(Stdio::null());
        command
    }

    fn git(&self, args: &[&str]) -> Duration {
        let begun = Instant::now();
        let output = self.command(&self.git, args).output().unwrap();
        let took = begun.elapsed();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        took
    }
}

/// From the beginning until the start returned, the output ended and the exit was known.
fn call(
    processes: &dyn ProcessSupervisor,
    place: &Place,
    start: Start,
    program: &Path,
    args: &[&str],
) -> [Duration; 3] {
    let mut output = Vec::new();
    let begun = Instant::now();
    if matches!(start, Start::Product) {
        let mut child = processes
            .spawn_piped(
                &LaunchSpec {
                    program: program.to_owned(),
                    args: args.iter().map(OsString::from).collect(),
                    cwd: place.repo.clone(),
                    env: place.env.clone(),
                    tag: "git:probe:1".into(),
                    sandbox: None,
                },
                PipedStdio {
                    stdin: false,
                    stdout: true,
                    stderr: false,
                },
            )
            .unwrap();
        let started = begun.elapsed();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        let read = begun.elapsed();
        let status = child.tree.wait(Duration::from_secs(60)).unwrap();
        assert!(matches!(status, Some(ExitStatus::UnixCode { code: 0 })));
        return [started, read, begun.elapsed()];
    }
    let mut command = place.command(program, args);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    if matches!(start, Start::Fork) {
        // SAFETY: the step does nothing.
        unsafe {
            command.pre_exec(|| Ok(()));
        }
    }
    let mut child = command.spawn().unwrap();
    let started = begun.elapsed();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut output)
        .unwrap();
    let read = begun.elapsed();
    assert!(child.wait().unwrap().success());
    [started, read, begun.elapsed()]
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

fn at(times: &mut [Duration], part: f64) -> f64 {
    times.sort();
    let last = times.len() - 1;
    millis(times[(last as f64 * part).round() as usize])
}

fn row(
    place: &Place,
    label: &str,
    start: Start,
    program: &Path,
    args: &[&str],
    calls: usize,
    at_once: usize,
) {
    let processes = place.platform.processes.as_ref();
    let begun = Instant::now();
    let samples: Vec<[Duration; 3]> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..at_once)
            .map(|_| {
                scope.spawn(move || {
                    (0..calls)
                        .map(|_| call(processes, place, start, program, args))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    let wall = millis(begun.elapsed()) / calls as f64;
    let [started, read, ended] = [0, 1, 2].map(|part| {
        let mut times: Vec<_> = samples.iter().map(|sample| sample[part]).collect();
        (at(&mut times, 0.5), at(&mut times, 0.9))
    });
    println!(
        "PROBE B limit={} {label:<14} {start:<9} at_once={at_once} calls={calls} ms median/p90: start {:.2}/{:.2} output {:.2}/{:.2} exit {:.2}/{:.2} wall per call {wall:.2}",
        limit().soft,
        started.0,
        started.1,
        read.0,
        read.1,
        ended.0,
        ended.1,
        start = format!("{start:?}"),
    );
}

#[test]
fn limits() {
    let limit = limit();
    println!("PROBE D soft={} hard={}", limit.soft, limit.hard);
    for end in [256, 10_240, 65_536, 1_048_576] {
        let mut times: Vec<_> = (0..5).map(|_| mark_descriptors(end)).collect();
        println!(
            "PROBE D the loop to {end}: median {:.3} ms",
            at(&mut times, 0.5)
        );
    }
}

#[test]
fn one_call() {
    let calls: usize = std::env::var("PROBE_CALLS").unwrap().parse().unwrap();
    let place = Place::new();
    let tool = Path::new("/usr/bin/true");
    let git = place.git.clone();
    let programs: [(&str, &Path, &[&str]); 4] = [
        ("true", tool, &[]),
        ("git version", &git, &["--version"]),
        ("git status", &git, &["status", "--porcelain"]),
        ("git worktrees", &git, &["worktree", "list", "--porcelain"]),
    ];
    let product = limit().soft <= HIGHEST;
    if !product {
        println!("PROBE B no product starts: the limit is {}", limit().soft);
    }
    for at_once in [1, 3] {
        for (label, program, args) in programs {
            for start in [Start::Standard, Start::Fork, Start::Product] {
                if product || !matches!(start, Start::Product) {
                    row(&place, label, start, program, args, calls, at_once);
                }
            }
        }
    }
    // A core holds more memory than this test, and fork copies the page tables.
    let ballast = std::hint::black_box(vec![1_u8; 200 << 20]);
    for start in [Start::Standard, Start::Fork, Start::Product] {
        if product || !matches!(start, Start::Product) {
            row(&place, "true +200 MB", start, tool, &[], calls, 1);
        }
    }
    assert_eq!(std::hint::black_box(&ballast)[199 << 20], 1);
}

#[test]
fn flushes() {
    const ROUNDS: usize = 30;
    let place = Place::new();
    let mut times: [[Vec<Duration>; 2]; 3] = Default::default();
    for round in 0..ROUNDS {
        // Each round runs both, in turn first.
        for without in [round % 2 == 1, round % 2 == 0] {
            let name = format!("w{round}{without}");
            let folder = place.root.join(&name);
            let folder = folder.to_str().unwrap();
            fs::write(place.repo.join("file0"), &name).unwrap();
            let run = |args: &[&str]| {
                let setting: &[&str] = if without {
                    &["-c", "core.fsync=none"]
                } else {
                    &[]
                };
                place.git(&[setting, args].concat())
            };
            let kind = usize::from(without);
            times[0][kind].push(run(&["commit", "-q", "-a", "-m", "change"]));
            times[1][kind].push(run(&["worktree", "add", "-q", "-b", &name, folder]));
            times[2][kind].push(run(&["worktree", "remove", folder]));
        }
    }
    for (label, [as_is, without]) in ["commit", "worktree add", "worktree remove"]
        .into_iter()
        .zip(&mut times)
    {
        println!(
            "PROBE C {label:<15} ms median/p90: as it is {:.2}/{:.2} without flushes {:.2}/{:.2}",
            at(as_is, 0.5),
            at(as_is, 0.9),
            at(without, 0.5),
            at(without, 0.9),
        );
    }

    fs::write(place.repo.join("file0"), "traced").unwrap();
    let folder = place.root.join("traced");
    let folder = folder.to_str().unwrap();
    for args in [
        &["commit", "-q", "-a", "-m", "change"][..],
        &["worktree", "add", "-q", "-b", "traced", folder],
        &["worktree", "remove", folder],
    ] {
        let trace = place.root.join("trace");
        let status = place
            .command(&place.git, args)
            .env("GIT_TRACE2_EVENT", &trace)
            .status()
            .unwrap();
        assert!(status.success());
        let events = fs::read_to_string(&trace).unwrap();
        fs::remove_file(&trace).unwrap();
        let children = events.matches("\"event\":\"child_start\"").count();
        println!(
            "PROBE C trace of {} {}: {children} child processes",
            args[0], args[1]
        );
        for event in events.lines().filter(|line| line.contains("\"fsync\"")) {
            println!("PROBE C   {event}");
        }
    }

    // `sync_all` asks macOS for the full flush of the drive, as git and the product do.
    let mut plain = Vec::new();
    let mut flushed = Vec::new();
    for round in 0..ROUNDS {
        for flush in [round % 2 == 0, round % 2 == 1] {
            let begun = Instant::now();
            let mut file = File::create(place.root.join("flush")).unwrap();
            file.write_all(b"forty bytes, about the size of one ref.\n")
                .unwrap();
            if flush {
                file.sync_all().unwrap();
            }
            drop(file);
            let took = begun.elapsed();
            let times = if flush { &mut flushed } else { &mut plain };
            times.push(took);
        }
    }
    println!(
        "PROBE C one small file ms median/p90: written {:.3}/{:.3} and flushed {:.3}/{:.3}",
        at(&mut plain, 0.5),
        at(&mut plain, 0.9),
        at(&mut flushed, 0.5),
        at(&mut flushed, 0.9),
    );
}
