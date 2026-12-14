//! Errors (contract 1.2). `Display` and `Debug` carry operations, OS codes and paths only: never
//! environment values, argument values, terminal bytes or secret bytes.

use std::path::PathBuf;
use std::time::Duration;

use crate::api::ipc::{EndpointAddress, PeerRejection};
use crate::api::secrets::SecretStoreState;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PlatformError {
    #[error("{what} is not supported on this OS")]
    Unsupported { what: &'static str },
    #[error("{what} not found: {detail}")]
    NotFound { what: &'static str, detail: String },
    #[error("permission denied: {what}: {detail}")]
    PermissionDenied { what: &'static str, detail: String },
    #[error("another adehq core is running (pid {pid:?}, endpoint {endpoint:?})")]
    AlreadyRunning {
        pid: Option<u32>,
        endpoint: EndpointAddress,
    },
    #[error("invalid {what}: {reason}")]
    InvalidInput { what: &'static str, reason: String },
    #[error("path refused in S1: {reason:?}")]
    UnsupportedPath { reason: PathRefusal },
    #[error("path is {len} units long, the limit is {max}")]
    PathTooLong { len: usize, max: usize },
    #[error("runtime directory unavailable: {reason}")]
    RuntimeDirUnavailable { reason: String },
    #[error("could not contain the process tree: {reason}")]
    Containment { reason: String },
    #[error("{what} is closed")]
    Closed { what: &'static str },
    #[error("{what}: {reason}")]
    Conflict { what: &'static str, reason: String },
    #[error("Turning off start at login would stop the running adehq core.")]
    AutostartWouldStopCore,
    #[error("{what} did not finish within {after:?}")]
    Timeout { what: &'static str, after: Duration },
    #[error("connection refused: {reason:?}")]
    PeerRejected { reason: PeerRejection },
    #[error("secret store is {state:?}")]
    SecretStore { state: SecretStoreState },
    #[error("{what}: the user declined")]
    UserDenied { what: &'static str },
    #[error("{op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{op}: OS error {code:?}")]
    Os { op: &'static str, code: OsCode },
    /// Windows terminal input only (1.4.3): a cancelled write whose result is still unknown.
    #[error("terminal input: a write of {len} bytes has not settled")]
    InputUnsettled { len: usize },
    /// `durable_rename` only (4.8): `to` exists now, but its directory entry may not be durable.
    #[error("{path:?} was renamed but not made durable: {detail}")]
    NotDurable { path: PathBuf, detail: String },
    /// `publish_backup` only (4.9): the caller's write or verify step failed.
    #[error("backup {step} failed: {detail}")]
    Backup { step: &'static str, detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsCode {
    Errno(i32),
    Win32(u32),
    HResult(i32),
    OsStatus(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefusal {
    NotAbsolute,
    NotUtf8,
    Unc,
    Device,
    DotComponent,
}

impl PathRefusal {
    /// The wire's reason, spelled out so a mechanical case conversion cannot produce "not_utf8":
    /// NotUtf8 "non_utf8", Unc "unc", Device "device", DotComponent "dot_component". NotAbsolute has
    /// none: ADE-9b maps it to `invalid_argument` (its 2.9).
    pub fn wire_reason(&self) -> Option<&'static str> {
        match self {
            PathRefusal::NotAbsolute => None,
            PathRefusal::NotUtf8 => Some("non_utf8"),
            PathRefusal::Unc => Some("unc"),
            PathRefusal::Device => Some("device"),
            PathRefusal::DotComponent => Some("dot_component"),
        }
    }
}

impl PlatformError {
    /// Stable snake_case code. The set only grows.
    pub fn code(&self) -> &'static str {
        match self {
            PlatformError::Unsupported { .. } => "unsupported",
            PlatformError::NotFound { .. } => "not_found",
            PlatformError::PermissionDenied { .. } => "permission_denied",
            PlatformError::AlreadyRunning { .. } => "already_running",
            PlatformError::InvalidInput { .. } => "invalid_input",
            PlatformError::UnsupportedPath { .. } => "unsupported_path",
            PlatformError::PathTooLong { .. } => "path_too_long",
            PlatformError::RuntimeDirUnavailable { .. } => "runtime_dir_unavailable",
            PlatformError::Containment { .. } => "containment",
            PlatformError::Closed { .. } => "closed",
            PlatformError::Conflict { .. } => "conflict",
            PlatformError::AutostartWouldStopCore => "autostart_would_stop_core",
            PlatformError::Timeout { .. } => "timeout",
            PlatformError::PeerRejected { .. } => "peer_rejected",
            PlatformError::SecretStore { .. } => "secret_store",
            PlatformError::UserDenied { .. } => "user_denied",
            PlatformError::Io { .. } => "io",
            PlatformError::Os { .. } => "os",
            PlatformError::InputUnsettled { .. } => "input_unsettled",
            PlatformError::NotDurable { .. } => "not_durable",
            PlatformError::Backup { .. } => "backup",
        }
    }

    /// `Unsupported` for a method whose card has not landed yet (section 10's stubs).
    pub(crate) fn unsupported(what: &'static str) -> Self {
        PlatformError::Unsupported { what }
    }

    pub(crate) fn io(op: &'static str, source: std::io::Error) -> Self {
        PlatformError::Io { op, source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable() {
        let cases: Vec<(PlatformError, &str)> = vec![
            (PlatformError::Unsupported { what: "x" }, "unsupported"),
            (
                PlatformError::NotFound {
                    what: "x",
                    detail: String::new(),
                },
                "not_found",
            ),
            (
                PlatformError::PermissionDenied {
                    what: "x",
                    detail: String::new(),
                },
                "permission_denied",
            ),
            (
                PlatformError::AlreadyRunning {
                    pid: None,
                    endpoint: EndpointAddress::NamedPipe("p".into()),
                },
                "already_running",
            ),
            (
                PlatformError::InvalidInput {
                    what: "x",
                    reason: String::new(),
                },
                "invalid_input",
            ),
            (
                PlatformError::UnsupportedPath {
                    reason: PathRefusal::Unc,
                },
                "unsupported_path",
            ),
            (
                PlatformError::PathTooLong { len: 2, max: 1 },
                "path_too_long",
            ),
            (
                PlatformError::RuntimeDirUnavailable {
                    reason: String::new(),
                },
                "runtime_dir_unavailable",
            ),
            (
                PlatformError::Containment {
                    reason: String::new(),
                },
                "containment",
            ),
            (PlatformError::Closed { what: "x" }, "closed"),
            (
                PlatformError::Conflict {
                    what: "x",
                    reason: String::new(),
                },
                "conflict",
            ),
            (
                PlatformError::Timeout {
                    what: "x",
                    after: Duration::from_secs(1),
                },
                "timeout",
            ),
            (
                PlatformError::PeerRejected {
                    reason: PeerRejection::OtherUser,
                },
                "peer_rejected",
            ),
            (
                PlatformError::SecretStore {
                    state: SecretStoreState::Locked,
                },
                "secret_store",
            ),
            (PlatformError::UserDenied { what: "x" }, "user_denied"),
            (
                PlatformError::Io {
                    op: "x",
                    source: std::io::Error::other("e"),
                },
                "io",
            ),
            (
                PlatformError::Os {
                    op: "x",
                    code: OsCode::Errno(1),
                },
                "os",
            ),
            (PlatformError::InputUnsettled { len: 1 }, "input_unsettled"),
            (
                PlatformError::NotDurable {
                    path: PathBuf::from("/x"),
                    detail: String::new(),
                },
                "not_durable",
            ),
            (
                PlatformError::Backup {
                    step: "write",
                    detail: String::new(),
                },
                "backup",
            ),
        ];
        for (error, code) in cases {
            assert_eq!(error.code(), code, "{error:?}");
        }
    }

    #[test]
    fn wire_reasons_are_spelled_out() {
        assert_eq!(PathRefusal::NotAbsolute.wire_reason(), None);
        assert_eq!(PathRefusal::NotUtf8.wire_reason(), Some("non_utf8"));
        assert_eq!(PathRefusal::Unc.wire_reason(), Some("unc"));
        assert_eq!(PathRefusal::Device.wire_reason(), Some("device"));
        assert_eq!(
            PathRefusal::DotComponent.wire_reason(),
            Some("dot_component")
        );
    }
}
