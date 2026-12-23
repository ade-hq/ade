//! Native Windows paths rows (card W3's paths half; contract 4, 9.3, 10), with the descriptors the
//! platform sets read back from the OS.
//!
//! Shells and the secret store stay with the rest of W3: on Windows they still return
//! `Unsupported` (contract 5, 6, "Windows"), so their groups are not mounted here.
#![cfg(target_os = "windows")]

#[path = "../contract/mod.rs"]
mod suite;

#[path = "acl.rs"]
mod acl;

use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Command;

use ade_platform::UserId;
use suite::harness::{Env, bounded, native_own_paths};
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::{CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, READ_CONTROL,
};

crate::paths_tests!(crate::suite::harness::native_own_paths);
// The search is the one part of the shells that Windows has so far.
crate::contract_group!(shell, crate::suite::harness::native_own_paths, shell: shell_resolve_program);

fn user(env: &Env) -> String {
    match env.platform.processes.current_user() {
        UserId::Sid(sid) => sid,
        other => panic!("Windows names users by SID, not {other:?}"),
    }
}

/// The owner and DACL of `path`, a file or a directory.
fn security_of(path: &Path) -> acl::Security {
    let handle = fs::OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .expect("open for READ_CONTROL");
    acl::read(handle.as_raw_handle(), SE_FILE_OBJECT)
}

/// Owner the user (or the token's default owner, Administrators when elevated, for an object
/// that existed before), a protected DACL, and exactly the user and SYSTEM with full access (4.6).
fn assert_private(env: &Env, path: &Path, inherit: u8) {
    let user = user(env);
    let read = security_of(path);
    assert!(
        read.owner == user || read.owner == acl::default_owner(),
        "{}: {read:?}",
        path.display()
    );
    assert!(read.protected, "{}: {read:?}", path.display());
    let entry = |sid: &str| acl::Entry {
        kind: acl::ALLOWED,
        flags: inherit,
        mask: FILE_ALL_ACCESS,
        sid: sid.to_owned(),
    };
    assert_eq!(
        read.entries,
        [entry(&user), entry(acl::SYSTEM)],
        "{}",
        path.display()
    );
}

const DIRECTORY: u8 = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;

/// New directories, their missing parents, and a directory that existed with the inherited
/// descriptor of its parent all end up private, read back from the OS.
#[test]
fn windows_private_dir_descriptor() {
    bounded("windows_private_dir_descriptor", || {
        let env = native_own_paths("windows_private_dir_descriptor");
        let paths = &env.platform.paths;
        let nested = env.dir.join("fresh").join("a").join("b");
        paths.ensure_private_dir(&nested).expect("private dirs");
        for dir in [
            env.dir.join("fresh"),
            env.dir.join("fresh").join("a"),
            nested,
        ] {
            assert_private(&env, &dir, DIRECTORY);
        }

        let existing = env.dir.join("existing");
        fs::create_dir(&existing).expect("a directory with an inherited ACL");
        paths.ensure_private_dir(&existing).expect("narrow it");
        assert_private(&env, &existing, DIRECTORY);
        // Again: already private, nothing to change.
        paths.ensure_private_dir(&existing).expect("again");
        assert_private(&env, &existing, DIRECTORY);

        // A file made inside a private directory inherits from it.
        let inside = existing.join("note.txt");
        fs::write(&inside, "x").expect("a file");
        let read = security_of(&inside);
        assert!(
            read.entries
                .iter()
                .all(|e| e.sid == user(&env) || e.sid == acl::SYSTEM),
            "{read:?}"
        );
    });
}

/// The search reads `Path` in any letter case, takes the folders in their order, and names every
/// match, a program before the command file beside it (5.1).
#[test]
fn windows_program_search() {
    bounded("windows_program_search", || {
        let env = native_own_paths("windows_program_search");
        let shells = &env.platform.shells;
        let first = env.dir.join("first Папка");
        let second = env.dir.join("second");
        for dir in [&first, &second] {
            fs::create_dir_all(dir).expect("a folder of PATH");
            fs::write(dir.join("tool.cmd"), "").expect("a command file");
        }
        fs::write(second.join("tool.exe"), "").expect("a program");
        fs::write(first.join("tool"), "").expect("a file without an extension");
        let mut search = ade_platform::Environment::new();
        search.set(
            "Path",
            std::env::join_paths([first.as_path(), Path::new("relative"), &second]).expect("PATH"),
        );
        let name = std::ffi::OsStr::new("tool");
        assert_eq!(
            shells.find_programs(name, &search),
            [
                first.join("tool.cmd"),
                second.join("tool.exe"),
                second.join("tool.cmd")
            ]
        );
        assert_eq!(
            shells.resolve_program(name, &search).expect("the first"),
            first.join("tool.cmd")
        );
        search.set("PATHEXT", ".EXE");
        assert_eq!(
            shells.find_programs(name, &search),
            [second.join("tool.exe")]
        );
    });
}

/// `ensure_private_file` narrows a file that inherited its parent's entries, keeps its contents,
/// and `create_private_file` makes one private from the start.
#[test]
fn windows_private_file_descriptor() {
    bounded("windows_private_file_descriptor", || {
        let env = native_own_paths("windows_private_file_descriptor");
        let paths = &env.platform.paths;
        let loose = env.dir.join("loose.txt");
        fs::write(&loose, "secret\n").expect("a file with an inherited ACL");
        let file = File::open(&loose).expect("open");
        paths.ensure_private_file(&file).expect("narrow it");
        drop(file);
        assert_private(&env, &loose, 0);
        assert_eq!(fs::read_to_string(&loose).expect("read"), "secret\n");

        let made = env.dir.join("made.txt");
        drop(
            paths
                .create_private_file(&made)
                .expect("create a private file"),
        );
        assert_private(&env, &made, 0);
    });
}

/// A junction (made without any privilege, unlike a symbolic link) is followed by
/// `canonicalize` and refused by `ensure_private_dir` (4.3, 4.6).
#[test]
fn windows_junctions() {
    bounded("windows_junctions", || {
        let env = native_own_paths("windows_junctions");
        let paths = &env.platform.paths;
        let root = env.dir.join("root-dir");
        let outside = env.dir.join("outside");
        fs::create_dir_all(root.join("inner")).expect("dirs");
        fs::create_dir_all(&outside).expect("dirs");
        let junction = |link: &Path, target: &Path| {
            let status = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .status()
                .expect("run mklink");
            assert!(status.success(), "mklink /J {}", link.display());
        };
        let plain = |path: &Path| {
            let text = path.to_str().expect("UTF-8").to_owned();
            text.strip_prefix(r"\\?\")
                .map(str::to_owned)
                .unwrap_or(text)
        };
        let in_link = env.dir.join("in-junction");
        let out_link = root.join("out-junction");
        junction(
            Path::new(&plain(&in_link)),
            Path::new(&plain(&root.join("inner"))),
        );
        junction(Path::new(&plain(&out_link)), Path::new(&plain(&outside)));

        let canonical_root = paths.canonicalize(&root).expect("root");
        let via_in = paths.canonicalize(&in_link).expect("into the root");
        assert!(paths.is_within(&canonical_root, &via_in), "{via_in:?}");
        let via_out = paths.canonicalize(&out_link).expect("out of the root");
        assert!(!paths.is_within(&canonical_root, &via_out), "{via_out:?}");

        assert!(
            paths.ensure_private_dir(&in_link).is_err(),
            "a junction is refused"
        );
    });
}

/// 4.8 on Windows: a directory flushes through `FlushFileBuffers` on its own handle, a file open
/// only for reading flushes too, and the free space of the volume reads for the package store
/// while the other machine counters stay unsupported (ADE-276).
#[test]
fn windows_flush_and_free_space() {
    bounded("windows_flush_and_free_space", || {
        let env = native_own_paths("windows_flush_and_free_space");
        let paths = &env.platform.paths;
        let file = env.dir.join("file");
        fs::write(&file, b"data").expect("file");
        paths
            .sync_file(&File::open(&file).expect("open for reading"))
            .expect("flush a file open for reading");
        paths.sync_dir(&env.dir).expect("flush a directory");
        assert!(paths.sync_dir(&env.dir.join("missing")).is_err());

        let load = &env.platform.machine_load;
        let space = load.disk_space(&env.dir).expect("free space");
        assert!(space.total_bytes > 0, "{space:?}");
        assert!(space.available_bytes <= space.total_bytes, "{space:?}");
        assert!(
            load.read(&env.dir).is_err(),
            "machine load stays unsupported"
        );
    });
}
