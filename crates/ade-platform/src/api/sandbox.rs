//! The sandbox hook (contract section 7). Interface only in S1.

use std::path::PathBuf;

use crate::error::PlatformError;
use crate::types::LaunchSpec;

pub trait Sandbox: Send + Sync {
    fn capability(&self) -> SandboxCapability;
    /// A LaunchSpec that runs `spec` inside the sandbox (Linux: bwrap with arguments built from `profile`).
    fn wrap(
        &self,
        spec: &LaunchSpec,
        profile: &SandboxProfile,
    ) -> Result<LaunchSpec, PlatformError>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SandboxCapability {
    /// Used by injected test platforms. Native platforms never return this.
    Simulated,
    Bubblewrap {
        program: PathBuf,
        version: String,
    },
    None {
        reason: &'static str,
    },
}

pub fn worktree_sandbox_unavailable_reason() -> &'static str {
    match crate::host_os() {
        crate::HostOs::Linux => "sandbox_launcher_pending",
        crate::HostOs::Windows => "sandbox_windows_unavailable",
        crate::HostOs::Macos => "sandbox_macos_unavailable",
    }
}

#[derive(Clone, Debug)]
pub struct SandboxProfile {
    pub read_only: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    /// Not visible inside: other roles' homes and keys.
    pub hidden: Vec<PathBuf>,
    pub network: NetworkPolicy,
    pub die_with_parent: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NetworkPolicy {
    Host,
    None,
}

/// What Windows and macOS report until S9 qualifies a sandbox there (section 7), and what every OS
/// reports in S1.
pub(crate) struct NoSandbox {
    pub(crate) reason: &'static str,
}

impl Sandbox for NoSandbox {
    fn capability(&self) -> SandboxCapability {
        SandboxCapability::None {
            reason: self.reason,
        }
    }

    fn wrap(
        &self,
        _spec: &LaunchSpec,
        _profile: &SandboxProfile,
    ) -> Result<LaunchSpec, PlatformError> {
        Err(PlatformError::unsupported("sandbox"))
    }
}
