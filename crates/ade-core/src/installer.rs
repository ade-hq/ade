//! What the Windows installer and uninstaller ask of ADE (platform.md 9.4): they run this program
//! as `ade-core --installer <verb>` without a window and go by its exit code. The line on stderr is
//! for the installer's details list, whose font and code page are not ours, hence plain English.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use ade_platform::portable::names::CORE_EXE;
use ade_platform::{
    AdeDirs, Autostart, CoreLifetime, DEFAULT_STOP_BUDGET, HostOs, IfCoreRunning, PlatformConfig,
    PlatformError, host_os,
};

pub const FLAG: &str = "--installer";

const DONE: u8 = 0;
const FAILED: u8 = 1;
/// `starts-at-login` only: the person has not turned it on.
const NO: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    /// Ends the core in order. One that does not end in time is left running, and this fails.
    Stop,
    /// Names this program in the task and the login entry, and keeps start at login as it was.
    Register,
    /// The same with start at login on: an update that removed the old version first.
    RegisterAtLogin,
    StartsAtLogin,
    /// Removes the task and the login entry.
    Unregister,
    /// Deletes the person's ADE data. Here and not in the installer's script, whose recursive
    /// delete follows a junction into the folder it points to.
    DeleteData,
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Verb> {
    let verb = args.next()?;
    if args.next().is_some() {
        return None;
    }
    Some(match verb.to_str()? {
        "stop" => Verb::Stop,
        "register" => Verb::Register,
        "register-at-login" => Verb::RegisterAtLogin,
        "starts-at-login" => Verb::StartsAtLogin,
        "unregister" => Verb::Unregister,
        "delete-data" => Verb::DeleteData,
        _ => return None,
    })
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let Some(verb) = parse(args).filter(|_| host_os() == HostOs::Windows) else {
        eprintln!("{FLAG} serves the Windows installer only");
        return ExitCode::from(FAILED);
    };
    let answer = ade_platform::native(PlatformConfig::default()).and_then(|platform| {
        let core = platform.paths.bundled_exe(CORE_EXE)?;
        run(
            verb,
            platform.lifetime.as_ref(),
            platform.paths.dirs(),
            &core,
            DEFAULT_STOP_BUDGET,
        )
    });
    ExitCode::from(answer.unwrap_or_else(|error| {
        eprintln!("adehq: {error}");
        FAILED
    }))
}

fn run(
    verb: Verb,
    lifetime: &dyn CoreLifetime,
    dirs: &AdeDirs,
    core: &Path,
    budget: Duration,
) -> Result<u8, PlatformError> {
    match verb {
        Verb::Stop => {
            lifetime.stop_in_order(budget)?;
        }
        // A machine that refuses the task still starts the core from the window.
        Verb::Register => {
            lifetime.install(core)?;
        }
        Verb::RegisterAtLogin => {
            lifetime.install(core)?;
            let state = lifetime.set_autostart(true, IfCoreRunning::Keep)?;
            if state != Autostart::On {
                eprintln!("adehq: start at login: {state:?}");
                return Ok(FAILED);
            }
        }
        Verb::StartsAtLogin => {
            if lifetime.autostart()? != Autostart::On {
                return Ok(NO);
            }
        }
        Verb::Unregister => lifetime.uninstall()?,
        // ADE-470: ADE's own entries in Credential Manager go here, before the folders
        // (platform.md 9.4).
        Verb::DeleteData => {
            if !delete_data(dirs) {
                return Ok(FAILED);
            }
        }
    }
    Ok(DONE)
}

/// Deletes ADE's own folders, then the folder they share when nothing else is in it. One that
/// cannot be deleted does not keep the others.
fn delete_data(dirs: &AdeDirs) -> bool {
    let mut deleted = true;
    let all = [
        &dirs.config,
        &dirs.state,
        &dirs.data,
        &dirs.cache,
        &dirs.logs,
        &dirs.runtime,
    ];
    for dir in all {
        if let Err(error) = std::fs::remove_dir_all(dir)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("adehq: {} was not deleted: {error}", dir.display());
            deleted = false;
        }
    }
    if let Some(shared) = dirs.config.parent() {
        // Fails when a file that is not ADE's lies there, which then stays.
        let _ = std::fs::remove_dir(shared);
    }
    deleted
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::fake::{self, FakeConfig};
    use ade_platform::{Installed, Platform, StartWait};
    use std::fs;

    const SHORT: Duration = Duration::from_millis(100);

    fn ask(platform: &Platform, verb: Verb) -> Result<u8, PlatformError> {
        let core = std::env::current_exe().unwrap();
        run(
            verb,
            platform.lifetime.as_ref(),
            platform.paths.dirs(),
            &core,
            SHORT,
        )
    }

    #[test]
    fn a_verb_is_one_known_word() {
        let of = |args: &[&str]| parse(args.iter().map(OsString::from));
        assert_eq!(of(&["stop"]), Some(Verb::Stop));
        assert_eq!(of(&["delete-data"]), Some(Verb::DeleteData));
        assert_eq!(of(&[]), None);
        assert_eq!(of(&["Stop"]), None);
        assert_eq!(of(&["stop", "now"]), None);
    }

    #[test]
    fn a_core_that_does_not_end_in_time_fails_the_stop_and_lives() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        assert_eq!(ask(&platform, Verb::Stop).unwrap(), DONE, "nothing runs");

        platform.lifetime.start(StartWait::No).unwrap();
        assert_eq!(ask(&platform, Verb::Stop).unwrap(), DONE);
        assert!(platform.lifetime.running().unwrap().is_none());

        let guard = platform.lifetime.acquire_instance().unwrap();
        let refused = ask(&platform, Verb::Stop);
        assert!(
            matches!(refused, Err(PlatformError::Timeout { .. })),
            "{refused:?}"
        );
        assert!(platform.lifetime.running().unwrap().is_some());
        drop(guard);
    }

    #[test]
    fn start_at_login_outlives_an_update_and_goes_with_the_removal() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        assert_eq!(ask(&platform, Verb::Register).unwrap(), DONE);
        assert_eq!(ask(&platform, Verb::StartsAtLogin).unwrap(), NO);

        assert_eq!(ask(&platform, Verb::RegisterAtLogin).unwrap(), DONE);
        assert_eq!(ask(&platform, Verb::Register).unwrap(), DONE);
        assert_eq!(ask(&platform, Verb::StartsAtLogin).unwrap(), DONE);

        assert_eq!(ask(&platform, Verb::Unregister).unwrap(), DONE);
        assert_eq!(ask(&platform, Verb::StartsAtLogin).unwrap(), NO);
        let status = platform.lifetime.status().unwrap();
        assert_eq!(status.installed, Installed::No);
    }

    #[test]
    fn deleting_the_data_leaves_what_is_not_ours() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("ADE");
        let dirs = AdeDirs {
            config: shared.join("config"),
            state: shared.join("state"),
            data: shared.join("data"),
            cache: shared.join("cache"),
            logs: shared.join("logs"),
            runtime: shared.join("run"),
        };
        assert!(delete_data(&dirs), "nothing to delete");

        for dir in [&dirs.config, &dirs.state, &dirs.runtime] {
            fs::create_dir_all(dir.join("inner")).unwrap();
            fs::write(dir.join("inner/file"), b"x").unwrap();
        }
        let own = shared.join("mine.txt");
        fs::write(&own, b"x").unwrap();
        assert!(delete_data(&dirs));
        let left: Vec<_> = fs::read_dir(&shared)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(left, std::slice::from_ref(&own));

        fs::remove_file(own).unwrap();
        assert!(delete_data(&dirs));
        assert!(!shared.exists());
    }
}
