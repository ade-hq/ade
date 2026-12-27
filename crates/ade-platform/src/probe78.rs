//! Probe only, never merged: the steps of every core's stop, written for each that takes long.
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

static STEPS: Mutex<Vec<(Instant, PathBuf, String)>> = Mutex::new(Vec::new());

fn steps() -> std::sync::MutexGuard<'static, Vec<(Instant, PathBuf, String)>> {
    STEPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn step(folder: &Path, step: impl Into<String>) {
    steps().push((Instant::now(), folder.to_path_buf(), step.into()));
}

fn write(line: &str) {
    eprintln!("{line}");
    let Some(file) = std::env::var_os("ADE_PROBE_STOPS") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(file, "{line}");
    }
}

fn since(root: &Path, asked: Instant) -> String {
    let steps = steps();
    let found: Vec<String> = steps
        .iter()
        .filter(|(at, folder, _)| *at >= asked && folder.starts_with(root))
        .map(|(at, _, step)| format!("{step}@{}", at.duration_since(asked).as_millis()))
        .collect();
    if found.is_empty() {
        "none: the service had not seen the request".into()
    } else {
        found.join(", ")
    }
}

/// After a wait for a core to let go of its lock. Says nothing of a stop under three seconds.
pub(crate) fn waited(root: &Path, asked: Instant, budget: Duration, released: bool) {
    let took = asked.elapsed();
    if released && took <= Duration::from_secs(3) {
        return;
    }
    let case = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    write(&format!(
        "STOP | {case} | waited {} ms of {} | released {released} | {} | {}",
        took.as_millis(),
        budget.as_millis(),
        since(root, asked),
        root.display(),
    ));
    if !released {
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(40));
            write(&format!(
                "LATER | {case} | 40 s after the forced stop | {}",
                since(&root, asked)
            ));
        });
    }
}
