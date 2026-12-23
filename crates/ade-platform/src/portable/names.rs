//! Names ADE gives things on every OS (contract 4.2, 4.4): the product folder name, the names of
//! the core's endpoint, lock, unit, label and task, and the task-folder slug rule with the Windows
//! device names it refuses. The product name is still open, so it lives in one place.

use crate::api::paths::NameProblem;

/// The product folder name on Windows and macOS (`%LOCALAPPDATA%\ADE`, `~/Library/.../ADE`).
pub const PRODUCT_NAME: &str = "ADE";
/// The same name in lower case, for XDG folders on Linux (`~/.config/ade`) and Unix runtime names.
pub const PRODUCT_DIR_LOWER: &str = "ade";

/// The service name every secret is stored under (6.1).
pub const SECRET_SERVICE: &str = PRODUCT_NAME;

/// Runtime directory entries (2.1, 3.1).
pub const LOCK_FILE: &str = "core.lock";
pub const SOCKET_FILE: &str = "core.sock";
pub const INSTANCE_FILE: &str = "core.instance";

/// The systemd user unit's stem: `ade-core.service`, or `ade-core-<suffix>.service` in tests (3.3).
pub const SYSTEMD_UNIT_STEM: &str = "ade-core";
/// The LaunchAgent's label, and the stem of its plist in the bundle (3.3). Not fixed by the
/// contract; P0 derives it from the bundle identifier in `app/src-tauri/tauri.conf.json`.
pub const LAUNCHD_LABEL: &str = "io.github.dxvsi.ade.core";
/// `ADE\Core-<SID>` in Task Scheduler (3.3).
pub const WINDOWS_TASK_PREFIX: &str = "ADE\\Core-";
/// `ADE\ade-core-test-<run>`: the task of a test instance (9.3).
pub const WINDOWS_TEST_TASK_PREFIX: &str = "ADE\\ade-core-test-";
/// The `Run` value that starts the core at login when the task cannot be registered (3.3).
pub const WINDOWS_RUN_VALUE: &str = "ADE Core";
/// The same for a test instance: `ade-core-test-<run>`.
pub const WINDOWS_TEST_RUN_VALUE_PREFIX: &str = "ade-core-test-";
/// `\\.\pipe\ade-core-<SID>` (2.1).
pub const PIPE_PREFIX: &str = "\\\\.\\pipe\\ade-core-";
/// `Global\ade-core-stop-<SID>` (3.3).
pub const STOP_EVENT_PREFIX: &str = "Global\\ade-core-stop-";

/// The variable that adds the trace file sink (1.7).
pub const TRACE_ENV: &str = "ADE_PLATFORM_TRACE";
/// The core's first argument for the shell probe (5.3).
pub const ENV_DUMP_FLAG: &str = "--ade-env-dump";

/// Executables the app bundle places beside each other (9.4).
pub const CORE_EXE: &str = "ade-core";
pub const DESKTOP_EXE: &str = "ade-desktop";
pub const FIXTURE_EXE: &str = "ade-platform-fixture";

/// `base`, or `base-<suffix>` when a test instance suffix is set (`PlatformConfig::instance_suffix`).
pub fn with_suffix(base: &str, suffix: Option<&str>) -> String {
    match suffix {
        Some(suffix) => format!("{base}-{suffix}"),
        None => base.to_owned(),
    }
}

/// `PlatformConfig::instance_suffix`: 1 to 16 characters of [a-z0-9].
pub fn check_instance_suffix(suffix: &str) -> Result<(), String> {
    if suffix.is_empty() || suffix.len() > 16 {
        return Err(format!(
            "the suffix has {} characters, 1 to 16 are allowed",
            suffix.chars().count()
        ));
    }
    match suffix
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
    {
        Some(c) => Err(format!("{c:?} is not in [a-z0-9]")),
        None => Ok(()),
    }
}

/// The longest task-folder name (ADE-9b's rule, decision 10).
pub const SLUG_MAX: usize = 64;

/// Names Windows reserves in every directory, with or without an extension, that fit the slug rule.
pub const WINDOWS_DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Lowercase ASCII letters, digits and `-`, 1 to 64 characters, no `-` at either end, and none of
/// the Windows device names, on every OS (4.4).
pub fn check_slug(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    if let Some(c) = name
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-'))
    {
        return Err(NameProblem::BadChar(c));
    }
    if name.len() > SLUG_MAX {
        return Err(NameProblem::TooLong { max: SLUG_MAX });
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err(NameProblem::EdgeHyphen);
    }
    if WINDOWS_DEVICE_NAMES.contains(&name) {
        return Err(NameProblem::ReservedName);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_names_agree() {
        assert_eq!(PRODUCT_NAME.to_ascii_lowercase(), PRODUCT_DIR_LOWER);
        assert_eq!(with_suffix(SYSTEMD_UNIT_STEM, None), "ade-core");
        assert_eq!(with_suffix(SYSTEMD_UNIT_STEM, Some("t1")), "ade-core-t1");
        assert_eq!(PIPE_PREFIX, r"\\.\pipe\ade-core-");
        assert_eq!(STOP_EVENT_PREFIX, r"Global\ade-core-stop-");
        assert_eq!(WINDOWS_TASK_PREFIX, r"ADE\Core-");
    }

    #[test]
    fn instance_suffix_rule() {
        assert!(check_instance_suffix("a").is_ok());
        assert!(check_instance_suffix("abc123").is_ok());
        assert!(check_instance_suffix("0123456789abcdef").is_ok());
        assert!(check_instance_suffix("").is_err());
        assert!(check_instance_suffix("0123456789abcdefg").is_err());
        assert!(check_instance_suffix("Ab").is_err());
        assert!(check_instance_suffix("a-b").is_err());
        assert!(check_instance_suffix("é").is_err());
    }

    #[test]
    fn slug_rule() {
        for ok in [
            "a",
            "fix-login",
            "ade-10a",
            "0",
            "con1",
            "com10",
            "lpt0",
            "nul-x",
        ] {
            assert_eq!(check_slug(ok), Ok(()), "{ok}");
        }
        assert_eq!(check_slug(&"a".repeat(64)), Ok(()));
        assert_eq!(check_slug(""), Err(NameProblem::Empty));
        assert_eq!(
            check_slug(&"a".repeat(65)),
            Err(NameProblem::TooLong { max: 64 })
        );
        assert_eq!(check_slug("Fix"), Err(NameProblem::BadChar('F')));
        assert_eq!(check_slug("a_b"), Err(NameProblem::BadChar('_')));
        assert_eq!(check_slug("задача"), Err(NameProblem::BadChar('з')));
        assert_eq!(check_slug("a b"), Err(NameProblem::BadChar(' ')));
        assert_eq!(check_slug("a.b"), Err(NameProblem::BadChar('.')));
        assert_eq!(check_slug("-a"), Err(NameProblem::EdgeHyphen));
        assert_eq!(check_slug("a-"), Err(NameProblem::EdgeHyphen));
        assert_eq!(check_slug("-"), Err(NameProblem::EdgeHyphen));
    }

    #[test]
    fn windows_device_names_refused_everywhere() {
        for name in ["con", "nul", "com1", "lpt9", "prn", "aux", "com9", "lpt1"] {
            assert_eq!(check_slug(name), Err(NameProblem::ReservedName), "{name}");
        }
    }
}
