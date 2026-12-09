//! macOS process trees and survivors (contract 1.5). Owned by card M1; this is P0's stub (contract section 10).

use std::sync::Arc;

use crate::{
    BootId, ExactSurvivor, KillOutcome, LaunchSpec, NativeContext, PipedChild, PipedStdio,
    PlatformError, ProcessIdentity, ProcessSupervisor, RecordedTree, Survivors, UserId,
};

pub(crate) fn supervisor(
    _ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn ProcessSupervisor>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

const WHAT: &str = "macOS process trees (card M1)";

impl ProcessSupervisor for Stub {
    fn spawn_piped(
        &self,
        _spec: &LaunchSpec,
        _stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn find_survivors(&self, _recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn kill_survivor(&self, _survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn current(&self) -> Result<ProcessIdentity, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    /// Stub: Unknown, which disables every reboot-dependent path (decision 18).
    fn boot_id(&self) -> BootId {
        BootId::Unknown
    }

    fn current_user(&self) -> UserId {
        // SAFETY: getuid has no preconditions and cannot fail.
        UserId::Uid(unsafe { libc::getuid() })
    }
}
