//! The pure parts of `Paths` (contract 4.1 to 4.4, 9.4): which path forms S1 refuses, for Unix and
//! Windows inputs alike; the component-wise `is_within`; the test-root layout; `bundled_exe`.
//! The OS-specific parts (resolving links, file ids) live in each OS's `paths.rs`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::api::paths::AdeDirs;
use crate::error::{PathRefusal, PlatformError};

/// Which OS's path grammar a string follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PathStyle {
    Unix,
    Windows,
}

fn is_sep(style: PathStyle, c: char) -> bool {
    match style {
        PathStyle::Unix => c == '/',
        PathStyle::Windows => c == '\\' || c == '/',
    }
}

fn is_drive_root(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// The input of `canonicalize` (4.3), before anything touches the disk. Returns the path with a
/// local extended prefix (`\\?\C:\`) removed. Refuses a relative path, UNC and device forms.
pub fn check_input(path: &str, style: PathStyle) -> Result<&str, PathRefusal> {
    match style {
        PathStyle::Unix => {
            if path.starts_with('/') {
                Ok(path)
            } else {
                Err(PathRefusal::NotAbsolute)
            }
        }
        PathStyle::Windows => {
            let mut chars = path.chars();
            let first_two_seps = matches!(
                (chars.next(), chars.next()),
                (Some(a), Some(b)) if is_sep(style, a) && is_sep(style, b)
            );
            if first_two_seps {
                let rest = &path[2..];
                let mut rest_chars = rest.chars();
                let device_like = matches!(
                    (rest_chars.next(), rest_chars.next()),
                    (Some('?' | '.'), Some(c)) if is_sep(style, c)
                );
                if !device_like {
                    return Err(PathRefusal::Unc);
                }
                let after = &rest[2..];
                let unc = after
                    .get(..3)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("unc"))
                    && after
                        .get(3..)
                        .is_some_and(|rest| rest.starts_with(|c| is_sep(style, c)));
                if unc {
                    return Err(PathRefusal::Unc);
                }
                // Only the exact `\\?\` prefix in front of a drive is a local extended path.
                if path.starts_with(r"\\?\") && is_drive_root(after) {
                    return Ok(after);
                }
                return Err(PathRefusal::Device);
            }
            if path.starts_with(r"\??\") {
                return Err(PathRefusal::Device);
            }
            if is_drive_root(path) {
                Ok(path)
            } else {
                Err(PathRefusal::NotAbsolute)
            }
        }
    }
}

/// The part of a path that does not exist yet must be plain names (4.3).
pub fn check_new_tail<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<(), PathRefusal> {
    for name in names {
        if name == "." || name == ".." {
            return Err(PathRefusal::DotComponent);
        }
    }
    Ok(())
}

/// Windows: the result of `GetFinalPathNameByHandleW` without its `\\?\` prefix; a path under
/// `\\?\UNC\` (a drive mapped to a share) is refused as `Unc` (4.3).
pub fn strip_final_path(path: &str) -> Result<&str, PathRefusal> {
    match path.strip_prefix(r"\\?\") {
        Some(rest)
            if rest
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"UNC\")) =>
        {
            Err(PathRefusal::Unc)
        }
        Some(rest) if is_drive_root(rest) => Ok(rest),
        Some(_) => Err(PathRefusal::Device),
        None => check_input(path, PathStyle::Windows),
    }
}

fn components(path: &str, style: PathStyle) -> impl Iterator<Item = &str> {
    path.split(move |c| is_sep(style, c))
        .filter(|part| !part.is_empty())
}

/// Component-wise: `path` equals `root` or lies below it, never by string prefix, so
/// `/home/a/project2` is not within `/home/a/project`. Both are canonical (4.3).
pub fn is_within(root: &str, path: &str, style: PathStyle) -> bool {
    let mut path_parts = components(path, style);
    for root_part in components(root, style) {
        match path_parts.next() {
            Some(part) if part == root_part => {}
            _ => return false,
        }
    }
    // A Unix root "/" has no components; a Windows root must at least name the same drive.
    root.starts_with(|c| is_sep(style, c)) == path.starts_with(|c| is_sep(style, c))
}

/// `PlatformConfig::root_override`: every ADE directory under one test root (4.2).
pub fn override_dirs(root: &Path) -> AdeDirs {
    AdeDirs {
        config: root.join("config"),
        state: root.join("state"),
        data: root.join("data"),
        cache: root.join("cache"),
        logs: root.join("logs"),
        runtime: root.join("run"),
    }
}

/// The path this program was started from, read once: the first call is at the program's start.
/// When a package update replaces the file of a running program, Linux answers `current_exe` with
/// ` (deleted)` at the end, a path nobody can start; this one then names the new file. Whoever
/// hands the path to another program, or looks for a file beside it, takes it from here.
pub fn own_exe() -> std::io::Result<&'static Path> {
    static OWN: OnceLock<PathBuf> = OnceLock::new();
    if let Some(path) = OWN.get() {
        return Ok(path);
    }
    let path = std::env::current_exe()?;
    Ok(OWN.get_or_init(|| path))
}

/// Whether another file, or none, has taken the place of the one this program runs from. Only
/// Linux tells; elsewhere this is always false.
pub fn own_exe_replaced() -> bool {
    own_exe().is_ok_and(|own| std::env::current_exe().is_ok_and(|now| now != own))
}

/// The executable `name` (with this OS's suffix) beside the running executable (9.4).
pub fn bundled_exe(name: &str) -> Result<PathBuf, PlatformError> {
    let current = own_exe().map_err(|e| PlatformError::io("current_exe", e))?;
    let dir = current.parent().ok_or_else(|| PlatformError::NotFound {
        what: "executable directory",
        detail: current.display().to_string(),
    })?;
    bundled_exe_in(dir, name)
}

pub fn bundled_exe_in(dir: &Path, name: &str) -> Result<PathBuf, PlatformError> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err(PlatformError::InvalidInput {
            what: "executable name",
            reason: "a bare file name is required".into(),
        });
    }
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(PlatformError::NotFound {
            what: "bundled executable",
            detail: path.display().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use PathRefusal::*;
    use PathStyle::{Unix, Windows};

    #[test]
    fn unix_inputs() {
        assert_eq!(check_input("/home/a", Unix), Ok("/home/a"));
        assert_eq!(check_input("home/a", Unix), Err(NotAbsolute));
        assert_eq!(check_input("", Unix), Err(NotAbsolute));
        assert_eq!(check_input("./a", Unix), Err(NotAbsolute));
    }

    #[test]
    fn windows_inputs() {
        assert_eq!(check_input(r"C:\Users\a", Windows), Ok(r"C:\Users\a"));
        assert_eq!(check_input("C:/Users/a", Windows), Ok("C:/Users/a"));
        assert_eq!(check_input(r"\\?\C:\Users\a", Windows), Ok(r"C:\Users\a"));
        assert_eq!(check_input(r"\\server\share\x", Windows), Err(Unc));
        assert_eq!(check_input("//server/share/x", Windows), Err(Unc));
        assert_eq!(check_input(r"\\?\UNC\server\share", Windows), Err(Unc));
        assert_eq!(check_input(r"\\?\unc\server\share", Windows), Err(Unc));
        assert_eq!(check_input(r"\\.\UNC\server\share", Windows), Err(Unc));
        assert_eq!(check_input(r"\\.\pipe\x", Windows), Err(Device));
        assert_eq!(check_input(r"\\.\C:\x", Windows), Err(Device));
        assert_eq!(check_input("//./C:/x", Windows), Err(Device));
        assert_eq!(check_input(r"\\?\Volume{1}\x", Windows), Err(Device));
        assert_eq!(check_input(r"\??\C:\x", Windows), Err(Device));
        assert_eq!(check_input(r"C:x", Windows), Err(NotAbsolute));
        assert_eq!(check_input(r"\x", Windows), Err(NotAbsolute));
        assert_eq!(check_input(r"x\y", Windows), Err(NotAbsolute));
        assert_eq!(check_input("/home/a", Windows), Err(NotAbsolute));
    }

    #[test]
    fn new_tail_must_be_plain() {
        assert_eq!(check_new_tail(["a", "b"]), Ok(()));
        assert_eq!(check_new_tail(["a", ".."]), Err(DotComponent));
        assert_eq!(check_new_tail(["."]), Err(DotComponent));
        assert_eq!(check_new_tail(["..a", "a.."]), Ok(()));
    }

    #[test]
    fn final_path_prefix() {
        assert_eq!(strip_final_path(r"\\?\C:\p\a"), Ok(r"C:\p\a"));
        assert_eq!(strip_final_path(r"\\?\UNC\srv\share"), Err(Unc));
        assert_eq!(strip_final_path(r"\\?\Volume{x}\a"), Err(Device));
        assert_eq!(strip_final_path(r"C:\p"), Ok(r"C:\p"));
    }

    #[test]
    fn within_by_components() {
        assert!(is_within("/home/a/project", "/home/a/project", Unix));
        assert!(is_within("/home/a/project", "/home/a/project/x/y", Unix));
        assert!(!is_within("/home/a/project", "/home/a/project2", Unix));
        assert!(!is_within("/home/a/project", "/home/a", Unix));
        assert!(is_within("/", "/anything", Unix));
        assert!(is_within("/home/a/", "/home/a/b", Unix));
        assert!(is_within(r"C:\p", r"C:\p\x", Windows));
        assert!(!is_within(r"C:\p", r"C:\p2", Windows));
        assert!(!is_within(r"C:\p", r"D:\p\x", Windows));
        assert!(
            !is_within(r"C:\p", r"C:\P\x", Windows),
            "canonical forms compare as bytes"
        );
    }

    #[test]
    fn override_layout() {
        let dirs = override_dirs(Path::new("/r"));
        assert_eq!(dirs.config, Path::new("/r/config"));
        assert_eq!(dirs.state, Path::new("/r/state"));
        assert_eq!(dirs.data, Path::new("/r/data"));
        assert_eq!(dirs.cache, Path::new("/r/cache"));
        assert_eq!(dirs.logs, Path::new("/r/logs"));
        assert_eq!(dirs.runtime, Path::new("/r/run"));
    }

    #[test]
    fn bundled_exe_names() {
        let dir = std::env::temp_dir();
        assert_eq!(
            bundled_exe_in(&dir, "a/b").unwrap_err().code(),
            "invalid_input"
        );
        assert_eq!(
            bundled_exe_in(&dir, "ade-no-such-exe-1f3a")
                .unwrap_err()
                .code(),
            "not_found"
        );
    }
}
