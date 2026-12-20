//! The sandbox hook (contract section 7).

use crate::{PtyChild, PtyOutput, PtySize, PtySystem};
use std::{fs::File, path::PathBuf, sync::Arc};

use crate::error::PlatformError;
use crate::types::LaunchSpec;

pub trait SandboxProxy: Send + Sync {
    fn socket(&self) -> &std::path::Path;
    fn address(&self) -> std::io::Result<String>;
}

pub trait Sandbox: Send + Sync {
    fn is_socket(&self, _path: &std::path::Path) -> bool {
        false
    }
    fn secret_service(&self, _id: &str) -> std::io::Result<Box<dyn SandboxProxy>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    /// A real PTY probe, including namespace creation, before replacing a running role.
    fn preflight(&self, _pty: &dyn PtySystem) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported("sandbox"))
    }
    /// Confirm exec before returning the contained process to the lifecycle.
    fn spawn(
        &self,
        _pty: &dyn PtySystem,
        _spec: &LaunchSpec,
        _profile: &SandboxProfile,
        _size: PtySize,
        _output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        Err(PlatformError::unsupported("sandbox"))
    }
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
    /// Applied in order, including narrower read-only overrides.
    pub mounts: Vec<SandboxMount>,
    pub network: NetworkPolicy,
    pub die_with_parent: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MountAccess {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Debug)]
pub enum SandboxMount {
    Bind {
        source: PathBuf,
        destination: PathBuf,
        access: MountAccess,
    },
    BindFile {
        source: Arc<File>,
        destination: PathBuf,
        access: MountAccess,
    },
    Tmpfs {
        destination: PathBuf,
        access: MountAccess,
    },
    Mask {
        destination: PathBuf,
    },
    Symlink {
        target: PathBuf,
        destination: PathBuf,
    },
}

/// Only the platform can prepare a wrapped command and select its inherited descriptors.
#[derive(Clone)]
pub struct SandboxLaunch {
    #[cfg(target_os = "linux")]
    pub(crate) files: Vec<Arc<File>>,
    #[cfg(not(target_os = "linux"))]
    _private: (),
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
