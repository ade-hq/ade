//! What kept the core from starting or answering, told apart for the interface (ADE-507): it has
//! words for each of these (`ui/src/data/start-reason.ts`), and the error's own text goes below
//! them. An error that is not here gets the general words.

use std::io::ErrorKind;

use ade_platform::PlatformError;

/// The window itself is ending the core or closing: not a failure.
#[cfg(not(feature = "e2e"))]
pub const STOPPED: &str = "stopped";
/// This process could not find or prepare its own folders; it stays so until it is started again.
pub const SESSION: &str = "session";

pub fn of(error: &PlatformError) -> Option<&'static str> {
    Some(match error {
        PlatformError::NotFound {
            what: "bundled executable" | "executable directory",
            ..
        } => "program_missing",
        PlatformError::Conflict { reason, .. }
            if reason.starts_with("the detached core exited (") =>
        {
            "exited"
        }
        // Windows: a job that lets no child out, and the task that is the only other way.
        PlatformError::Conflict { reason, .. } if reason.starts_with("the app runs in a job") => {
            "confined"
        }
        PlatformError::Timeout {
            what: "start the core through its task",
            ..
        } => "confined",
        // An earlier try is still running, or the core is being replaced (`CoreStarts`).
        PlatformError::Conflict {
            what: "core startup",
            ..
        }
        | PlatformError::Closed { .. } => "pending",
        PlatformError::Timeout {
            what: "wait for the previous core",
            ..
        } => "previous_core",
        PlatformError::Timeout {
            what: "connect to the core",
            ..
        } => "no_answer",
        PlatformError::Timeout { .. } => "start_timeout",
        PlatformError::PermissionDenied { .. } => "denied",
        PlatformError::RuntimeDirUnavailable { .. } => SESSION,
        PlatformError::Io { source, .. } => match source.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => "denied",
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "disk_full",
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use super::*;

    #[test]
    fn every_failed_start_has_its_own_cause() {
        let timeout = |what| PlatformError::Timeout {
            what,
            after: Duration::from_secs(10),
        };
        let conflict = |what, reason: &str| PlatformError::Conflict {
            what,
            reason: reason.into(),
        };
        let io = |kind| PlatformError::Io {
            op: "open the core log",
            source: io::Error::from(kind),
        };
        for (error, cause) in [
            (
                PlatformError::NotFound {
                    what: "bundled executable",
                    detail: "ade-core".into(),
                },
                Some("program_missing"),
            ),
            (
                conflict("Windows core", "the detached core exited (101)"),
                Some("exited"),
            ),
            (
                conflict(
                    "Windows core",
                    "the app runs in a job that forbids breakaway",
                ),
                Some("confined"),
            ),
            (timeout("start the core through its task"), Some("confined")),
            (
                conflict("core startup", "another start is being submitted"),
                Some("pending"),
            ),
            (
                PlatformError::Closed {
                    what: "the prior core start admission",
                },
                Some("pending"),
            ),
            (timeout("wait for the previous core"), Some("previous_core")),
            (timeout("connect to the core"), Some("no_answer")),
            (timeout("start detached core"), Some("start_timeout")),
            (io(io::ErrorKind::PermissionDenied), Some("denied")),
            (io(io::ErrorKind::StorageFull), Some("disk_full")),
            (io(io::ErrorKind::InvalidData), None),
            (conflict("Linux core service", "something else"), None),
        ] {
            assert_eq!(of(&error), cause, "{error}");
        }
    }
}
