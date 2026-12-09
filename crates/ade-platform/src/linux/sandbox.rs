//! Linux sandbox capability for S1 (contract section 7).

use std::sync::Arc;

use crate::api::sandbox::NoSandbox;
use crate::{NativeContext, PlatformError, Sandbox};

/// S1: no sandbox on any OS; S2's sandboxed-launcher card brings bubblewrap here (section 7).
pub(crate) fn sandbox(_ctx: &Arc<NativeContext>) -> Result<Arc<dyn Sandbox>, PlatformError> {
    Ok(Arc::new(NoSandbox {
        reason: "S1 has no sandbox; S2 adds bubblewrap (contract section 7)",
    }))
}
