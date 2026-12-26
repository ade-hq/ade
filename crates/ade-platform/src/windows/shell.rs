//! Windows shells (contract section 5): the search for programs, the installed shells, and the
//! environment of the user's profile.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles;

use super::paths::known_folder;
use super::spawn::system_file;
use super::win::{from_wide_ptr, wide};
use crate::desktop::editors::absolute_dirs;
use crate::portable::{win_search, win_shells};
use crate::{
    BaseEnvironment, EnvSource, EnvWarning, Environment, NativeContext, Paths, PlatformError,
    ProcessSupervisor, ShellInfo, ShellKind, Shells,
};

pub(crate) fn shells(
    _ctx: &Arc<NativeContext>,
    _paths: &Arc<dyn Paths>,
    _processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn Shells>, PlatformError> {
    Ok(Arc::new(WinShells))
}

struct WinShells;

impl WinShells {
    /// PATH covers the Store, winget, Scoop and the .NET tool as well as the installer.
    fn powershell(&self, env: &Environment) -> Option<PathBuf> {
        self.resolve_program(OsStr::new("pwsh.exe"), env)
            .ok()
            .or_else(|| win_shells::powershell_in(&known_folder(&FOLDERID_ProgramFiles).ok()?))
    }

    /// Never a `bash.exe` from PATH: the one in the system directory starts WSL.
    fn git_bash(&self, env: &Environment) -> Option<PathBuf> {
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .filter_map(git_install)
            .find_map(|install| win_shells::git_bash_in(&install))
            .or_else(|| {
                self.find_programs(OsStr::new("git.exe"), env)
                    .iter()
                    .find_map(|git| win_shells::git_bash_of(git))
            })
    }
}

/// `%ComSpec%` when it is `cmd.exe`, because ADE starts it with `cmd.exe`'s own arguments, else the
/// system's.
fn command_prompt(env: &Environment) -> Option<PathBuf> {
    env.get(OsStr::new("ComSpec"))
        .map(PathBuf::from)
        .filter(|file| {
            file.is_absolute()
                && file.is_file()
                && file
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        })
        .or_else(|| in_system("cmd.exe"))
}

fn in_system(name: &str) -> Option<PathBuf> {
    let file = PathBuf::from(OsString::from_wide(&system_file(name).ok()?));
    file.is_file().then_some(file)
}

/// The folder Git for Windows was installed in, as its installer records it: for one user or for
/// the machine.
fn git_install(root: HKEY) -> Option<PathBuf> {
    let key = wide(OsStr::new(r"Software\GitForWindows"));
    let value = wide(OsStr::new("InstallPath"));
    let mut text = [0u16; 1024];
    let mut size = std::mem::size_of_val(&text) as u32;
    // SAFETY: NUL-terminated names and a buffer of `size` bytes, which the call leaves terminated.
    let code = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    // SAFETY: on success the buffer holds a NUL-terminated string.
    (code == 0).then(|| {
        PathBuf::from(OsString::from_wide(&unsafe {
            from_wide_ptr(text.as_ptr())
        }))
    })
}

fn installed(kind: ShellKind, program: Option<PathBuf>, args: &[&str]) -> Option<ShellInfo> {
    Some(ShellInfo {
        kind,
        program: program?,
        args: args.iter().map(OsString::from).collect(),
        version: None,
    })
}

impl Shells for WinShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.available()?
            .into_iter()
            .next()
            .ok_or_else(|| PlatformError::NotFound {
                what: "shell",
                detail: "neither PowerShell nor cmd.exe is installed".into(),
            })
    }

    /// The default first.
    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        let env = self.base_environment(false)?.env;
        Ok([
            installed(ShellKind::Pwsh, self.powershell(&env), &["-NoLogo"]),
            installed(
                ShellKind::WindowsPowerShell,
                in_system(r"WindowsPowerShell\v1.0\powershell.exe"),
                &["-NoLogo"],
            ),
            installed(ShellKind::Cmd, command_prompt(&env), &[]),
            installed(ShellKind::GitBash, self.git_bash(&env), &["--login", "-i"]),
        ]
        .into_iter()
        .flatten()
        .collect())
    }

    fn claude_registry_policy_seen(&self) -> bool {
        crate::claude_registry_policy_seen()
    }

    fn base_environment(&self, _refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        Ok(match super::env::from_profile() {
            Ok(env) => BaseEnvironment {
                env,
                source: EnvSource::UserProfileBlock,
                warnings: Vec::new(),
            },
            // The call never fails for this (5.1); the source and the warning say it.
            Err(_) => {
                let mut env = Environment::new();
                for (name, value) in std::env::vars_os() {
                    env.set(name, value);
                }
                BaseEnvironment {
                    env,
                    source: EnvSource::Inherited,
                    warnings: vec![EnvWarning::ProbeOutputMissing],
                }
            }
        })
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
