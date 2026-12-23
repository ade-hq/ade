//! Windows shells (contract section 5): the search for programs. The default shell and the base
//! environment are not built yet and return `Unsupported`.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use crate::desktop::editors::absolute_dirs;
use crate::portable::win_search;
use crate::{
    BaseEnvironment, Environment, NativeContext, Paths, PlatformError, ProcessSupervisor,
    ShellInfo, Shells,
};

pub(crate) fn shells(
    _ctx: &Arc<NativeContext>,
    _paths: &Arc<dyn Paths>,
    _processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn Shells>, PlatformError> {
    Ok(Arc::new(WinShells))
}

struct WinShells;

const WHAT: &str = "Windows shells (card W3)";

impl Shells for WinShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn base_environment(&self, _refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.find_programs(name, env)
            .into_iter()
            .next()
            .ok_or_else(|| PlatformError::NotFound {
                what: "executable",
                detail: "no executable at the requested path or on PATH".into(),
            })
    }

    fn find_programs(&self, name: &OsStr, env: &Environment) -> Vec<PathBuf> {
        let extensions = env.get(OsStr::new("PATHEXT")).map_or_else(
            || win_search::extensions(win_search::DEFAULT_PATHEXT),
            |value| win_search::extensions(&value.to_string_lossy()),
        );
        let dirs: Vec<PathBuf> = env
            .get(OsStr::new("PATH"))
            .into_iter()
            .flat_map(absolute_dirs)
            .collect();
        win_search::matches(name, &dirs, &extensions).collect()
    }
}
