//! Windows PTY (contract 1.4). Owned by card W1; this is P0's stub (contract section 10).

use std::sync::Arc;

use crate::{LaunchSpec, NativeContext, PlatformError, PtyChild, PtyOutput, PtySize, PtySystem};

pub(crate) fn pty_system(_ctx: &Arc<NativeContext>) -> Result<Arc<dyn PtySystem>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

impl PtySystem for Stub {
    fn spawn(
        &self,
        _spec: &LaunchSpec,
        _size: PtySize,
        _output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        Err(PlatformError::unsupported("Windows PTY (card W1)"))
    }
}
