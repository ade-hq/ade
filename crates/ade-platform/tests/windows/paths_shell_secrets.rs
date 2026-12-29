//! Native Windows paths and shell rows (card W3; contract 4, 5, 9.3, 10), with the descriptors the
//! platform sets read back from the OS.
#![cfg(target_os = "windows")]

#[path = "../contract/mod.rs"]
mod suite;

#[path = "acl.rs"]
mod acl;

use std::fs::{self, File};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Command;

use ade_platform::{CaseSensitivity, EnvSource, PlatformError, ShellKind, UserId};
use suite::harness::{Env, bounded, native_own_paths};
use windows_sys::Win32::Foundation::{ERROR_PRIVILEGE_NOT_HELD, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::{CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, READ_CONTROL,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_EXPAND_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};

crate::paths_tests!(crate::suite::harness::native_own_paths);
crate::shell_tests!(crate::suite::harness::native_own_paths);

mod windows_secrets {
    use crate::suite::harness::{bounded, native};
    use crate::suite::secrets::windows;

    macro_rules! rows {
        ($($name:ident),+ $(,)?) => {
            $(
                #[test]
                fn $name() {
                    bounded(stringify!($name), || windows::$name(&native(stringify!($name))));
                }
            )+
        };
    }

    rows!(
        windows_secret_status,
        windows_secret_round_trip,
        windows_secret_size_cap,
        windows_secret_list,
        windows_secret_redaction_and_invalid_ids,
        windows_secret_two_instances_and_foreign,
        windows_secret_rejects_invalid_labels_and_long_targets,
        windows_secret_concurrent_fixture_writes,
    );

    #[test]
    #[ignore = "isolated Windows Credential Manager probe"]
    fn windows_secret_concurrent_mutations_probe() {
        const NAME: &str = "windows_secret_concurrent_mutations_probe";
        bounded(NAME, || {
            windows::windows_secret_mutations_probe(&native(NAME), false);
        });
    }

    #[test]
    #[ignore = "isolated Windows Credential Manager probe"]
    fn windows_secret_locked_mutations_probe() {
        const NAME: &str = "windows_secret_locked_mutations_probe";
        bounded(NAME, || {
            windows::windows_secret_mutations_probe(&native(NAME), true);
        });
    }
}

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

/// The removal of a checkout takes out junctions alone: not folders, and not what a junction leads
/// to (core-ipc 4.4.5).
#[test]
fn a_junction_is_told_from_a_folder_and_removed_without_its_target() {
    bounded(
        "a_junction_is_told_from_a_folder_and_removed_without_its_target",
        || {
            let env = native_own_paths("junction_removal");
            let (target, link) = (env.dir.join("target"), env.dir.join("link"));
            fs::create_dir_all(&target).expect("dirs");
            fs::write(target.join("file"), "somebody's").expect("file");
            let made = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .args([&link, &target])
                .status()
                .expect("run mklink");
            assert!(made.success());
            let is_junction = |path: &Path| {
                let metadata = fs::symlink_metadata(path).expect("metadata");
                ade_platform::is_junction(path, &metadata).expect("the entry can be asked")
            };
            assert!(is_junction(&link));
            assert!(!is_junction(&target));
            assert!(!is_junction(&target.join("file")));
            fs::remove_dir(&link).expect("remove the junction");
            assert!(fs::symlink_metadata(&link).is_err());
            let kept = fs::read_to_string(target.join("file")).expect("the target stays");
            assert_eq!(kept, "somebody's");
        },
    );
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

#[test]
fn windows_rename_directory_links() {
    bounded("windows_rename_directory_links", || {
        let env = native_own_paths("windows_rename_directory_links");
        let paths = &env.platform.paths;
        let target = env.dir.join("target");
        fs::create_dir(&target).expect("target");
        fs::write(target.join("file"), b"kept").expect("target file");
        let id = paths.file_id(&target).expect("target identity");
        let from = env.dir.join("link");
        let to = env.dir.join("renamed");
        let check_rename = || {
            paths.durable_rename(&from, &to).expect("rename link");
            assert!(!from.exists());
            assert_eq!(paths.file_id(&target).expect("original target"), id);
            assert_eq!(paths.file_id(&to).expect("link target"), id);
            assert_eq!(fs::read(target.join("file")).expect("file"), b"kept");
        };

        let text = target.to_str().expect("UTF-8");
        let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
        let status = Command::new("cmd.exe")
            .current_dir(&env.dir)
            .args(["/d", "/c", "mklink", "/J", "link", plain])
            .status()
            .expect("mklink");
        assert!(status.success());
        check_rename();
        let meta = fs::symlink_metadata(&to).expect("junction metadata");
        assert!(ade_platform::is_junction(&to, &meta).expect("junction"));
        fs::remove_dir(&to).expect("remove junction");

        match paths.link_directory(&target, &from) {
            Ok(()) => {
                check_rename();
                assert!(fs::symlink_metadata(&to).expect("symlink").is_symlink());
                writeln!(std::io::stdout(), "Directory symbolic link renamed").expect("log");
            }
            Err(PlatformError::Io { source, .. })
                if source.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD as i32) =>
            {
                writeln!(
                    std::io::stdout(),
                    "Cannot create directory symlink: {source}"
                )
                .expect("log");
            }
            Err(error) => panic!("create directory symlink: {error}"),
        }
    });
}

#[test]
fn windows_rename_requires_shared_write_and_delete() {
    bounded("windows_rename_requires_shared_write_and_delete", || {
        let env = native_own_paths("windows_rename_requires_shared_write_and_delete");
        let paths = &env.platform.paths;
        let from = env.dir.join("file");
        let to = env.dir.join("renamed");
        fs::write(&from, b"kept").expect("file");
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&from)
            .expect("reader");
        assert!(paths.sync_file(&reader).is_err(), "writing is denied");
        assert!(matches!(
            paths.durable_rename(&from, &to),
            Err(PlatformError::Io { op: "open the rename source", source })
                if source.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
        ));
        assert_eq!(fs::read(&from).expect("original"), b"kept");
        assert!(!to.exists());
        drop(reader);
        paths
            .durable_rename(&from, &to)
            .expect("rename after close");
        assert_eq!(fs::read(&to).expect("moved"), b"kept");
    });
}

#[test]
fn windows_case_probe_preserves_an_existing_file() {
    bounded("windows_case_probe_preserves_an_existing_file", || {
        let env = native_own_paths("windows_case_probe_preserves_an_existing_file");
        let probe = env
            .dir
            .join(format!(".ade-case-probe-{}", std::process::id()));
        fs::write(&probe, b"kept").expect("existing file");
        assert_eq!(
            env.platform
                .paths
                .case_sensitivity(&env.dir)
                .expect("probe"),
            CaseSensitivity::Unknown
        );
        assert_eq!(fs::read(probe).expect("existing file"), b"kept");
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

/// One value of the user's `Environment` key, gone again when the test ends or fails.
struct UserVariable(Vec<u16>);

impl UserVariable {
    fn set(name: &str, value: &str) -> Self {
        let name = wide(name);
        let value = wide(value);
        // SAFETY: NUL-terminated names, and a value whose size is given in bytes.
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide("Environment").as_ptr(),
                name.as_ptr(),
                REG_EXPAND_SZ,
                value.as_ptr().cast(),
                std::mem::size_of_val(&value[..]) as u32,
            )
        };
        assert_eq!(code, 0, "write a user variable");
        Self(name)
    }
}

impl Drop for UserVariable {
    fn drop(&mut self) {
        // SAFETY: NUL-terminated names.
        unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                wide("Environment").as_ptr(),
                self.0.as_ptr(),
            )
        };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// 5.3: every call reads the profile anew, so what an installer has just added is there without a
/// refresh, and nothing of this process's own environment comes along. The row writes a variable of
/// its own instead of a PATH entry, because a killed run must not leave the user's PATH changed.
#[test]
fn windows_env_registry_refresh() {
    bounded("windows_env_registry_refresh", || {
        let env = native_own_paths("windows_env_registry_refresh");
        let name = format!("AdeEnvRefresh{}", std::process::id());
        let read = || {
            let base = env
                .platform
                .shells
                .base_environment(false)
                .expect("base environment");
            assert_eq!(base.source, EnvSource::UserProfileBlock);
            assert!(base.warnings.is_empty(), "{:?}", base.warnings);
            base.env
        };
        let before = read();
        for expected in [
            "Path",
            "SystemRoot",
            "ComSpec",
            "USERPROFILE",
            "LOCALAPPDATA",
        ] {
            assert!(before.get(expected.as_ref()).is_some(), "{expected}");
        }
        assert!(before.get(name.as_ref()).is_none());
        // Cargo sets it for this process alone.
        assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
        assert!(before.get("CARGO_PKG_NAME".as_ref()).is_none());

        let variable = UserVariable::set(&name, r"%SystemRoot%\Папка a=b");
        let root = before.get("SystemRoot".as_ref()).expect("SystemRoot");
        let mut expected = root.to_owned();
        expected.push(r"\Папка a=b");
        assert_eq!(read().get(name.as_ref()), Some(expected.as_os_str()));
        drop(variable);
        assert!(read().get(name.as_ref()).is_none());
    });
}

/// 5.2: every shell in the list is there and starts in the base environment. PowerShell 7 comes
/// first where it is installed, else Windows PowerShell, and the first is the default. Git Bash is
/// Git's own and not WSL's `bash.exe`.
#[test]
fn windows_shells_start() {
    bounded("windows_shells_start", || {
        let env = native_own_paths("windows_shells_start");
        let shells = env.platform.shells.available().expect("shells");
        let kinds: Vec<&ShellKind> = shells.iter().map(|shell| &shell.kind).collect();
        assert!(kinds.contains(&&ShellKind::WindowsPowerShell), "{kinds:?}");
        assert!(kinds.contains(&&ShellKind::Cmd), "{kinds:?}");
        let first = if kinds.contains(&&ShellKind::Pwsh) {
            ShellKind::Pwsh
        } else {
            ShellKind::WindowsPowerShell
        };
        assert_eq!(kinds[0], &first, "{kinds:?}");
        let default = env.platform.shells.default_shell().expect("default shell");
        assert_eq!(default, shells[0]);
        let files = std::env::var_os("ProgramFiles").expect("ProgramFiles");
        for (kind, file) in [
            (ShellKind::Pwsh, r"PowerShell\7\pwsh.exe"),
            (ShellKind::GitBash, r"Git\bin\bash.exe"),
        ] {
            if Path::new(&files).join(file).is_file() {
                assert!(kinds.contains(&&kind), "{kind:?} is installed: {kinds:?}");
            }
        }
        let base = env
            .platform
            .shells
            .base_environment(false)
            .expect("base environment");
        for shell in &shells {
            assert!(shell.program.is_file(), "{shell:?}");
            let args: &[&str] = match shell.kind {
                ShellKind::Cmd => &["/D", "/C", "exit 7"],
                ShellKind::GitBash => &["-c", "[ -n \"$MSYSTEM\" ] && exit 7"],
                _ => &[
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "exit 7",
                ],
            };
            let status = Command::new(&shell.program)
                .args(args)
                .env_clear()
                .envs(base.env.iter())
                .status()
                .expect("start the shell");
            assert_eq!(status.code(), Some(7), "{shell:?}");
        }
    });
}
