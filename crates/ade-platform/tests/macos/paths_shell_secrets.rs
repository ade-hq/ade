//! Native macOS paths and shell rows of the platform contract. The Keychain rows use a
//! disposable keychain in the secret store's unit tests.

#![cfg(target_os = "macos")]

#[path = "../contract/mod.rs"]
mod suite;

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use ade_platform::{
    BASE_ENVIRONMENT_BOUND, CaseSensitivity, EnvSource, EnvWarning, PathRefusal, PlatformError,
    ShellKind,
};
use suite::harness::{Env, bounded, native_own_paths};

contract_group!(paths, crate::suite::harness::native_own_paths, paths:
    paths_dirs_private, paths_root_override, git_hooks_path_empty, paths_canonical_links,
    paths_file_id_aliases, paths_case_probe, paths_durable_rename_directory);
contract_group!(shell, crate::suite::harness::native_own_paths, shell: shell_default_found, shell_resolve_program);
contract_group!(core_log, crate::suite::harness::native, lifetime: lifetime_core_log_bounded);

#[test]
fn paths_macos_stored_spelling() {
    bounded("paths_macos_stored_spelling", || {
        let env = native_own_paths("paths_macos_stored_spelling");
        let paths = &env.platform.paths;
        let mixed = env.dir.join("MixedCase");
        fs::create_dir(&mixed).expect("directory");
        fs::set_permissions(&mixed, fs::Permissions::from_mode(0o755)).expect("loose mode");
        paths
            .ensure_private_dir(&mixed)
            .expect("narrow existing directory");
        assert_eq!(
            fs::metadata(&mixed).expect("mode").permissions().mode() & 0o7777,
            0o700
        );
        let canonical = paths.canonicalize(&mixed).expect("canonical path");
        let link = env.dir.join("link");
        paths
            .link_directory(&mixed, &link)
            .expect("make a directory link");
        assert_eq!(
            paths.canonicalize(&link).expect("resolve the link"),
            canonical
        );
        if paths.case_sensitivity(&env.dir).expect("probe") == CaseSensitivity::Insensitive {
            assert_eq!(
                paths
                    .canonicalize(&env.dir.join("mixedcase"))
                    .expect("alias"),
                canonical
            );
            let child = paths
                .canonicalize(&env.dir.join("mixedcase/NewChild"))
                .expect("missing child");
            assert_eq!(child.as_str(), format!("{}/NewChild", canonical.as_str()));
        }
        assert!(matches!(
            paths.canonicalize(&env.dir.join("missing/./new")),
            Err(PlatformError::UnsupportedPath {
                reason: PathRefusal::DotComponent
            })
        ));
    });
}

#[test]
fn paths_durable_rename() {
    bounded("paths_durable_rename", || {
        let env = native_own_paths("paths_durable_rename");
        let paths = &env.platform.paths;
        let from = env.dir.join("from");
        let to = env.dir.join("to");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&from)
            .expect("file");
        (&file).write_all(b"source").expect("write file");
        paths
            .sync_file(&file)
            .expect("F_FULLFSYNC on a regular file");
        let directory = fs::File::open(&env.dir).expect("directory");
        // SAFETY: the directory descriptor is live and F_FULLFSYNC takes no extra argument.
        let native_sync = unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_FULLFSYNC) };
        if native_sync == -1 {
            let error = io::Error::last_os_error();
            assert!(matches!(
                error.raw_os_error(),
                Some(libc::EINVAL | libc::ENOTSUP | libc::EOPNOTSUPP | libc::ENOSYS | libc::ENOTTY)
            ));
            assert!(matches!(
                paths.sync_dir(&env.dir),
                Err(PlatformError::Unsupported { .. })
            ));
            assert!(matches!(
                paths.durable_rename(&from, &to),
                Err(PlatformError::Unsupported { .. })
            ));
            assert_eq!(fs::read(&from).expect("source retained"), b"source");
            assert!(!to.exists());
            writeln!(
                io::stdout(),
                "macOS directory F_FULLFSYNC refused with {error}; rename left both paths untouched"
            )
            .expect("log");
            return;
        }
        paths
            .sync_dir(&env.dir)
            .expect("F_FULLFSYNC on a directory");
        paths.durable_rename(&from, &to).expect("rename");
        assert!(!from.exists());
        assert_eq!(fs::read(&to).expect("destination"), b"source");
        fs::write(&from, b"another").expect("another file");
        assert!(matches!(
            paths.durable_rename(&from, &to),
            Err(PlatformError::Conflict { .. })
        ));
        assert_eq!(fs::read(&from).expect("source retained"), b"another");
        assert_eq!(fs::read(&to).expect("destination retained"), b"source");
        writeln!(
            io::stdout(),
            "macOS directory F_FULLFSYNC accepted; exclusive rename and conflict checked"
        )
        .expect("log");
    });
}

fn write_profiles(env: &Env, login: &str, interactive: &str) {
    let shells = &env.platform.shells;
    let home = env.platform.paths.home();
    assert!(
        home.starts_with(&env.dir),
        "test profiles need a scratch home"
    );
    match shells.default_shell().expect("login shell").kind {
        ShellKind::Bash => {
            let profile = format!("{login}\n[ ! -f ~/.bashrc ] || . ~/.bashrc\n");
            fs::write(home.join(".bash_profile"), profile).expect("bash profile");
            fs::write(home.join(".bashrc"), interactive).expect("bashrc");
        }
        ShellKind::Zsh => {
            fs::write(home.join(".zprofile"), login).expect("zprofile");
            fs::write(home.join(".zshrc"), interactive).expect("zshrc");
        }
        kind => panic!("macOS CI shell profile fixtures require Bash or Zsh, found {kind:?}"),
    }
}

fn run_shell_row(name: &'static str, check: fn(&Env)) {
    bounded(name, move || check(&native_own_paths(name)));
}

#[test]
fn shell_env_has_login_path() {
    run_shell_row("shell_env_has_login_path", |env| {
        let shells = &env.platform.shells;
        write_profiles(
            env,
            "export PATH=\"$PATH:/ade-test/login\"",
            "export PATH=\"$PATH:/ade-test/interactive\"",
        );
        let base = shells.base_environment(true).expect("probe");
        assert!(matches!(base.source, EnvSource::LoginShell { .. }));
        let path = base.env.get(OsStr::new("PATH")).expect("PATH");
        for entry in ["/ade-test/login", "/ade-test/interactive"] {
            assert!(std::env::split_paths(path).any(|dir| dir.as_os_str() == entry));
        }
        write_profiles(env, "export PATH=/ade-test/refreshed", "");
        assert_eq!(
            shells
                .base_environment(false)
                .expect("cached")
                .env
                .get(OsStr::new("PATH")),
            Some(path)
        );
        assert_eq!(
            shells
                .base_environment(true)
                .expect("refreshed")
                .env
                .get(OsStr::new("PATH")),
            Some(OsStr::new("/ade-test/refreshed"))
        );
    });
}

#[test]
fn shell_env_noisy_profile() {
    run_shell_row("shell_env_noisy_profile", |env| {
        write_profiles(
            env,
            "echo profile-output\necho profile-error >&2",
            "export M3_FIXTURE=present",
        );
        let base = env.platform.shells.base_environment(true).expect("probe");
        assert_eq!(
            base.env.get(OsStr::new("M3_FIXTURE")),
            Some(OsStr::new("present"))
        );
        assert!(base.warnings.iter().any(|warning| matches!(warning, EnvWarning::ProbeNoise { bytes } if *bytes >= "profile-output\nprofile-error\n".len())));
    });
}

#[test]
fn shell_env_hanging_profile() {
    run_shell_row("shell_env_hanging_profile", |env| {
        write_profiles(
            env,
            "echo $$ > \"$HOME/hanging-shell-pid\"\nexec /bin/sleep 60",
            "",
        );
        let started = Instant::now();
        let base = env.platform.shells.base_environment(true).expect("probe");
        assert!(started.elapsed() <= BASE_ENVIRONMENT_BOUND + suite::harness::SLACK);
        assert_eq!(base.source, EnvSource::Inherited);
        assert!(
            base.warnings
                .iter()
                .any(|warning| matches!(warning, EnvWarning::ProbeTimedOut { .. }))
        );
        let pid: i32 = fs::read_to_string(env.platform.paths.home().join("hanging-shell-pid"))
            .expect("shell reached profile")
            .trim()
            .parse()
            .expect("profile pid");
        assert!(pid > 1, "expected the spawned profile pid");
        // SAFETY: signal zero checks existence and sends no signal.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    });
}

#[test]
fn shell_env_locale_fallback() {
    run_shell_row("shell_env_locale_fallback", |env| {
        let shells = &env.platform.shells;
        write_profiles(env, "unset LC_ALL LC_CTYPE\nexport LANG=C", "");
        let base = shells.base_environment(true).expect("probe");
        assert!(matches!(base.source, EnvSource::LoginShell { .. }));
        let lang = base
            .env
            .get(OsStr::new("LANG"))
            .and_then(OsStr::to_str)
            .expect("LANG");
        let (language, region) = lang
            .strip_suffix(".UTF-8")
            .and_then(|base| base.split_once('_'))
            .expect("language_REGION.UTF-8");
        assert!(!language.is_empty() && !region.is_empty());
        write_profiles(env, "unset LANG LC_CTYPE\nexport LC_ALL=en_US.UTF-8", "");
        let base = shells.base_environment(true).expect("probe");
        assert_eq!(
            base.env.get(OsStr::new("LC_ALL")),
            Some(OsStr::new("en_US.UTF-8"))
        );
        assert!(base.env.get(OsStr::new("LANG")).is_none());
    });
}
