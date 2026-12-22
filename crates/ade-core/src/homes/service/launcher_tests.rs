//! The launcher of a Windows launch follows the core (`ensure_launcher`). The rule is tested here
//! with `HostOs::Windows` given as a value, on Linux too: a copy of the core is a plain file there
//! as on Windows.

use std::{
    cell::Cell,
    fs, io,
    time::{Duration, SystemTime},
};

use super::*;

fn program(path: &Path, bytes: &[u8], age: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(age))
        .unwrap();
}

/// A data folder with a copy of an old core in `bin/ade-hook.exe`, and a newer core beside it.
fn outdated_copy() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let old = scratch.path().join("old-core");
    let new = scratch.path().join("new-core");
    program(&old, b"old", 1_000_000);
    program(&new, b"the newer core", 2_000_000);
    let launcher = data.join("bin").join("ade-hook.exe");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    ade_platform::copy_executable(&old, &launcher).unwrap();
    (scratch, data, new, launcher)
}

#[test]
fn a_windows_copy_of_an_older_core_is_replaced_whole() {
    let (_scratch, data, new, launcher) = outdated_copy();
    assert!(!same_program(&launcher, &new));
    ensure_launcher(
        HostOs::Windows,
        &data,
        &new,
        "ade-hook.exe",
        ade_platform::copy_executable,
    )
    .unwrap();
    assert_eq!(fs::read(&launcher).unwrap(), b"the newer core");
    assert!(same_program(&launcher, &new));
    let beside: Vec<_> = fs::read_dir(data.join("bin")).unwrap().collect();
    assert_eq!(beside.len(), 1, "no half-written file stays beside it");
}

#[test]
fn a_windows_copy_that_is_the_current_core_is_not_written_again() {
    let (_scratch, data, new, launcher) = outdated_copy();
    ade_platform::copy_executable(&new, &launcher).unwrap();
    let writes = Cell::new(0);
    ensure_launcher(HostOs::Windows, &data, &new, "ade-hook.exe", |_, _| {
        writes.set(writes.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(writes.get(), 0);
    assert_eq!(fs::read(&launcher).unwrap(), b"the newer core");
}

#[test]
fn a_copy_that_a_running_hook_holds_stays_and_the_next_launch_tries_again() {
    let (_scratch, data, new, launcher) = outdated_copy();
    let locked = || io::Error::from(io::ErrorKind::PermissionDenied);
    // This launch: the file cannot be replaced. The launch goes on with the old copy.
    ensure_launcher(HostOs::Windows, &data, &new, "ade-hook.exe", |_, _| {
        Err(locked())
    })
    .unwrap();
    assert_eq!(fs::read(&launcher).unwrap(), b"old");
    // The next launch, the file free again: replaced.
    ensure_launcher(
        HostOs::Windows,
        &data,
        &new,
        "ade-hook.exe",
        ade_platform::copy_executable,
    )
    .unwrap();
    assert_eq!(fs::read(&launcher).unwrap(), b"the newer core");
}

#[test]
fn linux_and_macos_leave_a_launcher_that_already_leads_to_a_program() {
    for os in [HostOs::Linux, HostOs::Macos] {
        let (_scratch, data, new, launcher) = outdated_copy();
        let writes = Cell::new(0);
        ensure_launcher(os, &data, &new, "ade-hook.exe", |_, _| {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(writes.get(), 0, "{os:?}");
        assert_eq!(fs::read(&launcher).unwrap(), b"old", "{os:?}");
    }
}

#[test]
fn a_missing_launcher_is_made_on_every_platform_and_on_windows_by_the_staged_copy() {
    for os in [HostOs::Linux, HostOs::Macos, HostOs::Windows] {
        let scratch = tempfile::tempdir().unwrap();
        let data = scratch.path().join("data");
        let core = scratch.path().join("core");
        program(&core, b"core", 1_000_000);
        let staged = Cell::new(0);
        ensure_launcher(os, &data, &core, "ade-hook", |from, to| {
            staged.set(staged.get() + 1);
            ade_platform::copy_executable(from, to)
        })
        .unwrap();
        assert_eq!(
            fs::read(data.join("bin").join("ade-hook")).unwrap(),
            b"core"
        );
        // Only Windows copies; elsewhere the launcher is a link and the replace step is not used.
        assert_eq!(staged.get(), usize::from(os == HostOs::Windows), "{os:?}");
    }
}

#[test]
fn a_first_windows_copy_that_cannot_be_made_is_an_error_and_leaves_nothing_behind() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let core = scratch.path().join("core");
    program(&core, b"core", 1_000_000);
    let refused = ensure_launcher(HostOs::Windows, &data, &core, "ade-hook.exe", |_, _| {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    });
    assert!(refused.is_err());
    assert!(!data.join("bin").join("ade-hook.exe").exists());
}
