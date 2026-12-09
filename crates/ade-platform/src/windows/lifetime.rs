//! Windows core lifetime (contract section 3). Owned by card W2; this is P0's stub (contract section 10).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::{
    Autostart, BoxFuture, CoreLifetime, CoreStatus, IfCoreRunning, Installed, InstanceGuard,
    InstanceRecord, NativeContext, Paths, PlatformError, ProcessSupervisor, StartWait, Started,
    StopCause, Stopped,
};

pub(crate) fn core_lifetime(
    _ctx: &Arc<NativeContext>,
    _paths: &Arc<dyn Paths>,
    _processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn CoreLifetime>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

const WHAT: &str = "Windows core lifetime (card W2)";

impl CoreLifetime for Stub {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn notify_ready(&self) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    /// Stub: nothing can ask a stub to stop, so this never resolves.
    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(std::future::pending())
    }

    fn install(&self, _core_exe: &Path) -> Result<Installed, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn start(&self, _wait: StartWait) -> Result<Started, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn stop(&self, _budget: Duration) -> Result<Stopped, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn stop_and_hold(&self, _budget: Duration) -> Result<InstanceGuard, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn status(&self) -> Result<CoreStatus, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn set_autostart(
        &self,
        _enabled: bool,
        _if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }
}
