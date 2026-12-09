//! Windows local IPC endpoint (contract section 2). Owned by card W2; this is P0's stub (contract section 10).

use std::sync::Arc;
use std::time::Duration;

use crate::{
    BoxFuture, EndpointAddress, InstanceGuard, IpcConnection, IpcListener, LocalIpc, NativeContext,
    Paths, PlatformError, ProcessSupervisor,
};

pub(crate) fn local_ipc(
    _ctx: &Arc<NativeContext>,
    _paths: &Arc<dyn Paths>,
    _processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn LocalIpc>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

const WHAT: &str = "Windows local IPC (card W2)";

impl LocalIpc for Stub {
    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn bind(&self, _guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn connect(&self, _timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async { Err(PlatformError::unsupported(WHAT)) })
    }
}
