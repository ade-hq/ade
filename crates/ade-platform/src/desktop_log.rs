//! `desktop.log` beside the core's `core.log` (contract 4.2): why the desktop window could not
//! open or why its project view opened slowly.

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;

use crate::log_file::keep_newest;
use crate::{Paths, PlatformError, build_id};

const FILE: &str = "desktop.log";
static WRITER: Mutex<()> = Mutex::new(());
/// The file never grows past this; a start that would pass it drops the oldest half first.
const MAX_FILE: usize = 64 * 1024;
/// How much of one reason is kept, from its beginning, where the error or the panic's place is.
const MAX_REASON: usize = 8 * 1024;

/// Adds one reason with the time, the build and the system, and returns the file's path.
pub fn record_desktop_failure(paths: &dyn Paths, reason: &str) -> Result<PathBuf, PlatformError> {
    append(paths, |time| entry(time, reason))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectOpeningStep {
    ProjectView,
    OverviewContent,
    FirstFrame,
}

/// Records a slow opening with a timestamp, one fixed step and elapsed milliseconds.
pub fn record_project_opening_slow(
    paths: &dyn Paths,
    step: ProjectOpeningStep,
    step_ms: u64,
    total_ms: u64,
) -> Result<(), PlatformError> {
    if total_ms < 1_000 || step_ms > total_ms {
        return Ok(());
    }
    let step = match step {
        ProjectOpeningStep::ProjectView => "project_view",
        ProjectOpeningStep::OverviewContent => "overview_content",
        ProjectOpeningStep::FirstFrame => "first_frame",
    };
    append(paths, |time| {
        format!("{time} project opening slow step={step} step_ms={step_ms} total_ms={total_ms}\n\n")
    })
    .map(|_| ())
}

fn append(paths: &dyn Paths, entry: impl FnOnce(&str) -> String) -> Result<PathBuf, PlatformError> {
    let _writer = WRITER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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

    let entry = entry(&chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    let length = file.seek(SeekFrom::End(0)).map_err(failed)?;
    if length + entry.len() as u64 > MAX_FILE as u64 {
        keep_newest(&mut file, MAX_FILE as u64 / 2, b"\n\n").map_err(failed)?;
    }
    file.write_all(entry.as_bytes()).map_err(failed)?;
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
