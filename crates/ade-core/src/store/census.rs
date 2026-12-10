//! Write census for measurements (ADE-81). Built only with the `write-census`
//! feature and active only when `ADE_WRITE_CENSUS` names a file: every commit
//! on the store connection appends one line with the time, the tables it
//! changed and the first core frames of the call that made it.

use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::Write,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::Connection;

pub(super) fn install(mut connection: Connection) -> Connection {
    let Some(path) = std::env::var_os("ADE_WRITE_CENSUS") else {
        return connection;
    };
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else {
        return connection;
    };
    let file = Arc::new(Mutex::new(file));
    let tables = Arc::new(Mutex::new(BTreeSet::new()));
    let touched = tables.clone();
    let _ = connection.update_hook(Some(move |action, _: &str, table: &str, _| {
        touched
            .lock()
            .expect("census poisoned")
            .insert(format!("{action:?}:{table}"));
    }));
    let _ = connection.commit_hook(Some(move || {
        let tables = std::mem::take(&mut *tables.lock().expect("census poisoned"));
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        // Frame names followed by their source position, innermost first.
        let mut frames: Vec<String> = Vec::new();
        let mut name = String::new();
        for line in trace.lines().map(str::trim) {
            if let Some(position) = line.strip_prefix("at ") {
                if position.contains("/crates/ade-core/") && !position.contains("census.rs") {
                    let position = position
                        .rsplit("/crates/ade-core/")
                        .next()
                        .unwrap_or(position);
                    frames.push(position.to_owned());
                }
            } else {
                name.clear();
                name.push_str(line);
            }
        }
        let store = frames
            .iter()
            .find(|line| line.starts_with("src/store/"))
            .cloned()
            .unwrap_or_else(|| "?".into());
        let caller = frames
            .iter()
            .find(|line| !line.starts_with("src/store/"))
            .cloned()
            .unwrap_or_else(|| "?".into());
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis());
        let tables = tables.into_iter().collect::<Vec<_>>().join(",");
        let _ = writeln!(
            file.lock().expect("census poisoned"),
            "{millis}\t{tables}\t{store}\t{caller}"
        );
        false
    }));
    connection
}
