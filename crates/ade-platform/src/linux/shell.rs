//! Linux login shell and cached base environment (contract 5).

use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::portable::names::CORE_EXE;
use crate::unix::shell;
use crate::{
    BASE_ENVIRONMENT_BOUND, BaseEnvironment, EnvSource, EnvWarning, Environment, NativeContext,
    Paths, PlatformError, ProcessSupervisor, ShellInfo, Shells,
};

/// `pw_dir` of the current user, as the record spells it. None when the lookup fails.
pub(crate) fn recorded_home() -> Option<PathBuf> {
    let home = shell::user_record(|user| {
        // SAFETY: the entry's strings are NUL-terminated and live during this call.
        unsafe { CStr::from_ptr(user.pw_dir) }.to_bytes().to_vec()
    })
    .ok()
    .flatten()?;
    Some(PathBuf::from(OsString::from_vec(home))).filter(|home| home.is_absolute())
}

pub(super) fn shells(
    ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn Shells>, PlatformError> {
    Ok(Arc::new(LinuxShells {
        paths: paths.clone(),
        processes: processes.clone(),
        probe_exe: ctx.probe_exe.clone(),
        cache: Mutex::new(None),
    }))
}

struct LinuxShells {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
    probe_exe: Option<PathBuf>,
    cache: Mutex<Option<BaseEnvironment>>,
}

impl Shells for LinuxShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        shell::login_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        let default = self.default_shell()?;
        let mut list = vec![default];
        let mut search = shell::inherited();
        if search.get(OsStr::new("PATH")).is_none() {
            search.set("PATH", "/usr/bin:/bin");
        }
        for name in ["bash", "zsh", "fish", "sh"] {
            if let Ok(program) = shell::resolve_program(OsStr::new(name), &search)
                && !list.iter().any(|found| found.program == program)
            {
                list.push(shell::shell_info(program));
            }
        }
        Ok(list)
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let deadline = Instant::now() + BASE_ENVIRONMENT_BOUND;
        {
            let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if !refresh && let Some(cached) = cache.as_ref() {
                return Ok(cached.clone());
            }
        }
        let mut warnings = Vec::new();
        let result = (|| {
            let login = self
                .default_shell()
                .map_err(|_| EnvWarning::ProbeOutputMissing)?;
            let exe = self
                .probe_exe
                .clone()
                .map(Ok)
                .unwrap_or_else(|| self.paths.bundled_exe(CORE_EXE))
                .map_err(|_| EnvWarning::ProbeOutputMissing)?;
            let env = shell::probe(
                &*self.paths,
                &*self.processes,
                &login,
                &exe,
                deadline,
                &mut warnings,
            )?;
            Ok((env, EnvSource::LoginShell { kind: login.kind }))
        })();
        let (mut env, source) = match result {
            Ok(result) => result,
            Err(warning) => {
                warnings.push(warning);
                (shell::inherited(), EnvSource::Inherited)
            }
        };
        if !["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|name| {
            env.get(OsStr::new(name))
                .and_then(OsStr::to_str)
                .is_some_and(|v| v.to_ascii_uppercase().replace('-', "").contains("UTF8"))
        }) {
            env.set("LANG", "C.UTF-8");
        }
        let result = BaseEnvironment {
            env,
            source,
            warnings,
        };
        *self.cache.lock().unwrap_or_else(|p| p.into_inner()) = Some(result.clone());
        Ok(result)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        shell::resolve_program(name, env)
    }
}
