//! ADE-562, a diagnosis that never merges: who opens and closes a store and lets go of the
//! instance lock, and when. Kept in memory and told only for a core that was not ready.
use std::{
    backtrace::Backtrace,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

struct Note {
    at: Instant,
    file: PathBuf,
    what: String,
    thread: String,
    trace: Option<Backtrace>,
}

static NOTES: Mutex<Vec<Note>> = Mutex::new(Vec::new());

pub(crate) fn note(file: &Path, what: impl Into<String>, trace: bool) {
    let trace = trace.then(Backtrace::force_capture);
    let thread = std::thread::current();
    let note = Note {
        at: Instant::now(),
        file: file.to_owned(),
        what: what.into(),
        thread: format!("{} {:?}", thread.name().unwrap_or("unnamed"), thread.id()),
        trace,
    };
    NOTES.lock().unwrap().push(note);
}

/// Notes its own drop, so a field of this type marks where its owner's fields are dropped.
pub(crate) struct Closing {
    pub(crate) file: PathBuf,
    pub(crate) what: &'static str,
    pub(crate) trace: bool,
}

impl Drop for Closing {
    fn drop(&mut self) {
        note(&self.file, self.what, self.trace);
    }
}

/// The notes of the files under `root`, in milliseconds before now. Function names only.
pub(crate) fn told(root: &Path) -> String {
    let notes = NOTES.lock().unwrap();
    let mut told = String::new();
    for note in notes.iter().filter(|note| note.file.starts_with(root)) {
        let before = note.at.elapsed().as_micros() as f64 / 1000.0;
        let _ = write!(told, "\n  -{before:.2} ms [{}] {}", note.thread, note.what);
        if let Some(trace) = &note.trace {
            let trace = trace.to_string();
            for name in trace
                .lines()
                .map(str::trim)
                .filter(|line| !line.starts_with("at ") && line.contains("ade_core"))
                .filter(|line| !line.contains("probe562"))
                .take(12)
            {
                let _ = write!(told, "\n      {name}");
            }
        }
    }
    told
}
