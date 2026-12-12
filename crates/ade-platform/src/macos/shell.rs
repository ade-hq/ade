//! macOS login shell and cached base environment (contract 5).

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::portable::names::CORE_EXE;
use crate::unix::shell;
use crate::{
    BASE_ENVIRONMENT_BOUND, BaseEnvironment, EnvSource, EnvWarning, Environment, NativeContext,
    Paths, PlatformError, ProcessSupervisor, ShellInfo, Shells,
};

pub(super) fn shells(
    ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn Shells>, PlatformError> {
    Ok(Arc::new(MacShells {
        paths: paths.clone(),
        processes: processes.clone(),
        probe_exe: ctx.probe_exe.clone(),
        cache: Mutex::new(None),
    }))
}

struct MacShells {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
    probe_exe: Option<PathBuf>,
    cache: Mutex<Option<BaseEnvironment>>,
}

impl Shells for MacShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        shell::login_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        let default = self.default_shell()?;
        let mut list = vec![default];
        let search = self.base_environment(false)?.env;
        for name in ["bash", "zsh", "fish"] {
            let system_shell = PathBuf::from("/bin").join(name);
            let program = shell::resolve_program(OsStr::new(name), &search)
                .or_else(|_| shell::resolve_program(system_shell.as_os_str(), &search));
            if let Ok(program) = program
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
            env.set("LANG", super::locale::utf8_locale());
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::fake::{self, FakeConfig};
    use crate::unix::lock::TempFile;

    #[test]
    fn shell_env_with_fake_supervisor() {
        let (_file, reservation) =
            TempFile::create(&std::env::temp_dir(), "m3-shell").expect("scratch path");
        let root = reservation.0.with_extension("fixture");
        let (platform, handle) =
            fake::platform(FakeConfig::new(root.clone())).expect("fake supervisor");
        let paths = fake::test_paths(&root, "m3shell").expect("test paths");
        fs::create_dir(paths.home()).expect("scratch home");
        let runtime = paths.dirs().runtime.clone();
        let login = shell::login_shell().expect("login shell");
        handle.register_program(
            &login.program,
            Arc::new(move |child, args| {
                assert_eq!(args.first().map(String::as_str), Some("-l"));
                if matches!(
                    login.kind,
                    crate::ShellKind::Bash | crate::ShellKind::Zsh | crate::ShellKind::Fish
                ) {
                    assert_eq!(args.get(1).map(String::as_str), Some("-i"));
                }
                assert!(
                    args.last()
                        .is_some_and(|command| command.contains("--ade-env-dump"))
                );
                let dump = fs::read_dir(&runtime)
                    .expect("runtime")
                    .map(|entry| entry.expect("runtime entry").path())
                    .find(|path| {
                        path.file_name().is_some_and(|name| {
                            name.as_encoded_bytes().starts_with(b".ade-login-env-")
                        })
                    })
                    .expect("environment dump");
                fs::write(dump, b"PATH=/ade-test/fake\0LANG=C\0").expect("probe data");
                child.write_out(b"fake profile noise").expect("probe noise");
            }),
        );
        let shells = MacShells {
            paths,
            processes: platform.processes,
            probe_exe: Some(Path::new("/fixture").into()),
            cache: Mutex::new(None),
        };
        let base = shells.base_environment(false).expect("base environment");

        fs::remove_dir_all(&root).expect("remove scratch directory");
        assert!(
            matches!(base.source, EnvSource::LoginShell { .. }),
            "shell probe warnings: {:?}",
            base.warnings
        );
        assert_eq!(
            base.env.get(OsStr::new("PATH")),
            Some(OsStr::new("/ade-test/fake"))
        );
        assert!(
            base.env
                .get(OsStr::new("LANG"))
                .and_then(OsStr::to_str)
                .is_some_and(|lang| lang.ends_with(".UTF-8"))
        );
        assert!(
            base.warnings
                .iter()
                .any(|warning| matches!(warning, EnvWarning::ProbeNoise { bytes: 18 }))
        );
    }
}
