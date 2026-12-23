//! `desktop.log` beside the core's `core.log` (contract 4.2): why the desktop window could not
//! open (ADE-480). An installed desktop has no console, so this file is the only trace.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use crate::{Paths, PlatformError, build_id};

const FILE: &str = "desktop.log";
/// The file never grows past this; a start that would pass it drops the oldest half first.
const MAX_FILE: usize = 64 * 1024;
/// How much of one reason is kept, from its beginning, where the error or the panic's place is.
const MAX_REASON: usize = 8 * 1024;

/// Adds one reason with the time, the build and the system, and returns the file's path.
pub fn record_desktop_failure(paths: &dyn Paths, reason: &str) -> Result<PathBuf, PlatformError> {
    let logs = &paths.dirs().logs;
    paths.ensure_private_dir(logs)?;
    let path = logs.join(FILE);
    let failed = |error| PlatformError::io("write the desktop log", error);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(failed)?;
    paths.ensure_private_file(&file)?;

    let entry = entry(
        &chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        reason,
    );
    let length = file.seek(SeekFrom::End(0)).map_err(failed)?;
    if length + entry.len() as u64 <= MAX_FILE as u64 {
        file.write_all(entry.as_bytes()).map_err(failed)?;
        return Ok(path);
    }
    let mut kept = Vec::new();
    file.seek(SeekFrom::Start(length.saturating_sub(MAX_FILE as u64 / 2)))
        .map_err(failed)?;
    file.read_to_end(&mut kept).map_err(failed)?;
    file.set_len(0).map_err(failed)?;
    file.rewind().map_err(failed)?;
    let mut whole = whole_entries(&kept).to_vec();
    whole.extend_from_slice(entry.as_bytes());
    file.write_all(&whole).map_err(failed)?;
    Ok(path)
}

/// A heading and the reason's lines, indented, with an empty line after them. The reason has no
/// empty line of its own, so an empty line always ends an entry.
fn entry(time: &str, reason: &str) -> String {
    let mut entry = format!(
        "{time} adehq {} {} {}\n",
        build_id(),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let reason = &reason[..reason.floor_char_boundary(MAX_REASON)];
    for line in reason.lines().filter(|line| !line.trim().is_empty()) {
        entry.push_str("  ");
        entry.push_str(line);
        entry.push('\n');
    }
    entry.push('\n');
    entry
}

/// What follows the first end of an entry: the cut falls inside one.
fn whole_entries(kept: &[u8]) -> &[u8] {
    kept.windows(2)
        .position(|pair| pair == b"\n\n")
        .map_or(&[], |end| &kept[end + 2..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::test_paths;

    fn in_folder(name: &str, check: impl FnOnce(&dyn Paths)) {
        let root =
            std::env::temp_dir().join(format!("ade-desktop-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        check(test_paths(&root, "log").unwrap().as_ref());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_reason_comes_with_its_time_build_and_system() {
        in_folder("written", |paths| {
            let path = record_desktop_failure(paths, "no window\n\ncaused by: no display").unwrap();
            assert_eq!(path, paths.dirs().logs.join("desktop.log"));
            let text = std::fs::read_to_string(path).unwrap();
            let (heading, reason) = text.split_once('\n').unwrap();
            let (time, system) = heading.split_once(' ').unwrap();
            assert!(chrono::DateTime::parse_from_rfc3339(time).is_ok(), "{time}");
            assert_eq!(
                system,
                format!(
                    "adehq {} {} {}",
                    build_id(),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                )
            );
            assert_eq!(reason, "  no window\n  caused by: no display\n\n");
        });
    }

    #[test]
    fn the_file_is_bounded_and_ends_with_the_newest_reason() {
        in_folder("bounded", |paths| {
            for number in 0..40 {
                let long = format!("reason {number} {}", "я".repeat(MAX_REASON));
                let path = record_desktop_failure(paths, &long).unwrap();
                let text = std::fs::read_to_string(path).unwrap();
                assert!(text.len() <= MAX_FILE, "{} bytes", text.len());
                let newest = text.trim_end().rsplit("\n\n").next().unwrap();
                assert!(newest.contains(&format!("  reason {number} ")));
                assert!(
                    text.split_terminator("\n\n")
                        .all(|entry| entry.contains(" adehq ")),
                    "an entry lost its heading"
                );
            }
        });
    }
}
