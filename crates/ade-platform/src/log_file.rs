//! Log files that stay bounded: past its limit a file loses its oldest entries, and the newest stay
//! whole (logging.md 2.5).

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Every start that gives the core `core.log` calls this first, with the handle the core will get
/// the file's path and `CORE_LOG_LIMIT`: past the limit, at most half of it stays. A log that cannot
/// be shortened keeps its newest lines and gets one more that says so; the core starts either way
/// (logging.md 2.6).
pub(crate) fn shorten_core_log(mut log: &File, path: &Path, limit: u64) {
    if let Err(error) = shorten(log, path, limit) {
        let time = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let line = format!(
            "{time}  WARN ade_platform::log_file: core.log not shortened error=\"{error}\"\n"
        );
        let _ = log.write_all(line.as_bytes());
    }
}

fn shorten(log: &File, path: &Path, limit: u64) -> io::Result<()> {
    if log.metadata()?.len() <= limit {
        return Ok(());
    }
    // The core's handle only appends, and Windows does not let such a handle shorten its file.
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    keep_newest(&mut file, limit / 2, b"\n")
}

/// Leaves the newest entries of `file`, at most `keep` bytes of them, and its position at the new
/// end. `end` ends an entry; an entry the cut falls into goes. The newest are written over the
/// oldest before the file is cut, so a failure in between loses none of them.
pub(crate) fn keep_newest(file: &mut File, keep: u64, end: &[u8]) -> io::Result<()> {
    let length = file.seek(SeekFrom::End(0))?;
    // One `end` further back: an entry that begins right at the cut is whole.
    let from = length.saturating_sub(keep + end.len() as u64);
    file.seek(SeekFrom::Start(from))?;
    let mut newest = Vec::new();
    file.read_to_end(&mut newest)?;
    let whole: &[u8] = newest
        .windows(end.len())
        .position(|bytes| bytes == end)
        .map_or(&[], |at| &newest[at + end.len()..]);
    file.rewind()?;
    file.write_all(whole)?;
    file.set_len(whole.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    const LIMIT: u64 = 20;

    /// A folder with a log of `old`, and the handle that a start opens for the core.
    fn with_log(name: &str, old: &[u8], check: impl FnOnce(&Path, File)) {
        let folder =
            std::env::temp_dir().join(format!("ade-log-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.log");
        std::fs::write(&path, old).unwrap();
        check(&path, OpenOptions::new().append(true).open(&path).unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn past_the_limit_the_newest_whole_lines_stay() {
        let cases: [(&str, &[u8], &[u8]); 6] = [
            (
                "cut in a line",
                b"first\nsecond\nthird\nfourth\n",
                b"fourth\n",
            ),
            (
                "cut between lines",
                b"first\nsecond\nsix\nthird\n",
                b"six\nthird\n",
            ),
            (
                "no last newline",
                b"first\nseconds\nthird ones\nfou",
                b"fou",
            ),
            ("one long line", b"longer than what may stay\n", b""),
            (
                "one long line without an end",
                b"longer than what may stay",
                b"",
            ),
            (
                "not UTF-8, cut in a character",
                b"\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\xd0\xb6\n\xff\xd0\n",
                b"\xff\xd0\n",
            ),
        ];
        for (name, old, kept) in cases {
            with_log("shortened", old, |path, mut log| {
                shorten_core_log(&log, path, LIMIT);
                assert_eq!(std::fs::read(path).unwrap(), kept, "{name}");
                log.write_all(b"next\n").unwrap();
                let next = [kept, b"next\n"].concat();
                assert_eq!(std::fs::read(path).unwrap(), next, "{name}, then the core");
            });
        }
    }

    #[test]
    fn a_log_at_the_limit_is_not_written() {
        let old = b"first\nseconds\nthird\n";
        assert_eq!(old.len() as u64, LIMIT);
        with_log("at-the-limit", old, |path, log| {
            log.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
                .unwrap();
            let before = log.metadata().unwrap().modified().unwrap();
            shorten_core_log(&log, path, LIMIT);
            assert_eq!(log.metadata().unwrap().modified().unwrap(), before);
            assert_eq!(std::fs::read(path).unwrap(), old);
        });
    }

    /// The path is a link on Unix, which is not followed, and names no file on Windows.
    #[test]
    fn a_log_that_cannot_be_shortened_stays_and_says_so() {
        let old = b"first\nsecond\nthird\nfourth\n";
        with_log("refused", old, |path, log| {
            let other = path.with_file_name("other.log");
            #[cfg(unix)]
            std::os::unix::fs::symlink(path, &other).unwrap();

            shorten_core_log(&log, &other, LIMIT);

            let text = std::fs::read_to_string(path).unwrap();
            let said = text
                .strip_prefix(std::str::from_utf8(old).unwrap())
                .unwrap();
            assert!(
                said.contains("  WARN ade_platform::log_file: core.log not shortened error=\""),
                "{said}"
            );
            assert_eq!(said.lines().count(), 1, "{said}");
        });
    }
}
