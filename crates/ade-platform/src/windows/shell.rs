//! Windows shells and base environment (contract section 5). Owned by card W3; this is P0's stub (contract section 10).

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use crate::{
    BaseEnvironment, Environment, NativeContext, Paths, PlatformError, ProcessSupervisor,
    ShellInfo, Shells,
};

pub(crate) fn shells(
    _ctx: &Arc<NativeContext>,
    _paths: &Arc<dyn Paths>,
    _processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn Shells>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

const WHAT: &str = "Windows shells (card W3)";

impl Shells for Stub {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn base_environment(&self, _refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn resolve_program(&self, _name: &OsStr, _env: &Environment) -> Result<PathBuf, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }
}
