//! Shell and environment rows of 9.3 (contract 5).

use std::ffi::OsStr;
use std::time::{Duration, Instant};

use ade_platform::{BASE_ENVIRONMENT_BOUND, EnvSource, EnvWarning, Environment};

use super::harness::{Env, SLACK};

pub fn shell_default_found(env: &Env) {
    let default = env.platform.shells.default_shell().expect("default shell");
    assert!(default.program.is_absolute());
    let available = env.platform.shells.available().expect("available");
    assert!(available.iter().any(|s| s.program == default.program));
}

/// Writes a startup file into this test's own home: `paths.home()` must lie under the test's scratch
/// directory, or nothing is written (decision 26). Each test has its own home, so no two rows share
/// a profile.
fn write_profile(env: &Env, name: &str, text: &str) {
    let home = env.platform.paths.home().to_path_buf();
    assert!(
        home.starts_with(&env.dir),
        "paths.home() {} is not under the test root {}: no profile is written",
        home.display(),
        env.dir.display()
    );
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(home.join(name), text).expect("profile");
}

fn path_has(env: &Environment, entry: &str) -> bool {
    env.get(OsStr::new("PATH"))
        .is_some_and(|p| std::env::split_paths(p).any(|d| d.as_os_str() == entry))
}

pub fn shell_env_has_login_path(env: &Env) {
    if !env.probes_profiles() {
        ade_platform::fixture_fs::left_out("the fixture needs a native Unix login shell");
        return;
    }
    write_profile(
        env,
        ".bash_profile",
        "export PATH=\"$PATH:/ade-test/profile-bin\"\n[ -f ~/.bashrc ] && . ~/.bashrc\n",
    );
    write_profile(env, ".bashrc", "export PATH=\"$PATH:/ade-test/rc-bin\"\n");
    let base = env
        .platform
        .shells
        .base_environment(true)
        .expect("base environment");
    assert!(
        matches!(base.source, EnvSource::LoginShell { .. }),
        "{:?}",
        base.source
    );
    assert!(path_has(&base.env, "/ade-test/profile-bin"));
    assert!(path_has(&base.env, "/ade-test/rc-bin"));
}

pub fn shell_env_noisy_profile(env: &Env) {
    if !env.probes_profiles() {
        ade_platform::fixture_fs::left_out("the fixture needs a native Unix login shell");
        return;
    }
    write_profile(
        env,
        ".bash_profile",
        "echo hello from the profile\necho to stderr >&2\nexport PATH=\"$PATH:/ade-test/noisy\"\n",
    );
    let base = env
        .platform
        .shells
        .base_environment(true)
        .expect("base environment");
    assert!(
        path_has(&base.env, "/ade-test/noisy"),
        "the environment is intact"
    );
    assert!(
        base.warnings
            .iter()
            .any(|w| matches!(w, EnvWarning::ProbeNoise { bytes } if *bytes > 0)),
        "{:?}",
        base.warnings
    );
}

pub fn shell_env_hanging_profile(env: &Env) {
    if !env.probes_profiles() {
        ade_platform::fixture_fs::left_out("the fixture needs a native Unix login shell");
        return;
    }
    write_profile(env, ".bash_profile", "sleep 60\n");
    let started = Instant::now();
    let base = env
        .platform
        .shells
        .base_environment(true)
        .expect("base environment");
    assert!(started.elapsed() <= BASE_ENVIRONMENT_BOUND + SLACK + Duration::from_secs(1));
    assert_eq!(base.source, EnvSource::Inherited);
    assert!(
        base.warnings
            .iter()
            .any(|w| matches!(w, EnvWarning::ProbeTimedOut { .. }))
    );
}

pub fn shell_env_locale_fallback(env: &Env) {
    if env.windows {
        let base = env
            .platform
            .shells
            .base_environment(true)
            .expect("base environment");
        assert!(
            base.env.get(OsStr::new("LANG")).is_none(),
            "no LANG on Windows"
        );
        return;
    }
    if !env.probes_profiles() {
        let base = env
            .platform
            .shells
            .base_environment(true)
            .expect("base environment");
        let utf8 = ["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|n| {
            base.env
                .get(OsStr::new(n))
                .and_then(OsStr::to_str)
                .is_some_and(|v| v.to_ascii_uppercase().replace('-', "").contains("UTF8"))
        });
        assert!(utf8, "the fallback leaves a UTF-8 locale");
        return;
    }
    write_profile(
        env,
        ".bash_profile",
        "unset LC_ALL LC_CTYPE\nexport LANG=C\n",
    );
    let base = env
        .platform
        .shells
        .base_environment(true)
        .expect("base environment");
    if cfg!(target_os = "linux") {
        assert_eq!(
            base.env.get(OsStr::new("LANG")),
            Some(OsStr::new("C.UTF-8"))
        );
    }
    write_profile(
        env,
        ".bash_profile",
        "unset LANG LC_CTYPE\nexport LC_ALL=en_US.UTF-8\n",
    );
    let base = env
        .platform
        .shells
        .base_environment(true)
        .expect("base environment");
    assert_eq!(
        base.env.get(OsStr::new("LC_ALL")),
        Some(OsStr::new("en_US.UTF-8"))
    );
    assert!(base.env.get(OsStr::new("LANG")).is_none());
}

pub fn shell_resolve_program(env: &Env) {
    let bin = env.dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let name = if env.windows && !env.is_fake() {
        "ade-test-prog.cmd"
    } else {
        "ade-test-prog"
    };
    let program = bin.join(name);
    std::fs::write(&program, b"#!/bin/sh\nexit 0\n").expect("program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let mut search = Environment::new();
    search.set("PATH", bin.as_os_str());
    if env.windows {
        search.set("PATHEXT", ".COM;.EXE;.BAT;.CMD");
    }
    let found = env
        .platform
        .shells
        .resolve_program(OsStr::new("ade-test-prog"), &search)
        .expect("resolve");
    assert!(found.is_absolute());
    assert_eq!(found, program);
    assert_eq!(
        env.platform
            .shells
            .resolve_program(OsStr::new("ade-no-such-program"), &search)
            .err()
            .map(|e| e.code()),
        Some("not_found")
    );
}
