//! Paths rows of 9.3 (contract 4).

use std::path::Path;
use std::process::Command;

use ade_platform::CaseSensitivity;

use super::harness::Env;

pub fn paths_dirs_private(env: &Env) {
    let paths = &env.platform.paths;
    let dirs = paths.dirs().clone();
    for dir in [
        &dirs.config,
        &dirs.state,
        &dirs.data,
        &dirs.cache,
        &dirs.logs,
    ] {
        paths.ensure_private_dir(dir).expect("private dir");
        assert!(dir.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", dir.display());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dirs.state.join("private-file");
        std::fs::write(&path, "secret\n").expect("file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("loose");
        let file = std::fs::File::open(&path).expect("open");
        paths.ensure_private_file(&file).expect("private file");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o7777;
        assert_eq!(mode, 0o600, "a file with looser bits is narrowed");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "secret\n");
    }
    #[cfg(unix)]
    {
        let target = env.dir.join("target");
        std::fs::create_dir_all(&target).expect("target");
        let link = env.dir.join("link");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        assert!(
            paths.ensure_private_dir(&link).is_err(),
            "a link is refused"
        );
    }
}

pub fn paths_root_override(env: &Env) {
    let dirs = env.platform.paths.dirs().clone();
    let root = env.dir.join("root");
    for dir in [
        &dirs.config,
        &dirs.state,
        &dirs.data,
        &dirs.cache,
        &dirs.logs,
        &dirs.runtime,
    ] {
        assert!(
            dir.starts_with(&root),
            "{} is outside the test root",
            dir.display()
        );
    }
    let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
    assert!(rendezvous.lock.starts_with(&root));
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global"))
        .args(["-c", "user.name=ADE test", "-c", "user.email=test@invalid"])
        .args(args)
        .output()
        .expect("git runs")
}

pub fn git_hooks_path_empty(env: &Env) {
    let repo = env.dir.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    assert!(git(&repo, &["init", "-q"]).status.success());
    let marker = env.dir.join("hook-ran");
    let hook = repo.join(".git/hooks/pre-commit");
    let script = format!(
        "#!/bin/sh\necho ran > '{}'\n",
        marker.display().to_string().replace('\\', "/")
    );
    #[cfg(unix)]
    ade_platform::fixture_fs::write_script(&hook, &script, 0o755).expect("hook");
    #[cfg(not(unix))]
    std::fs::write(&hook, script).expect("hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let empty = env.platform.paths.empty_dir().expect("empty dir");
    let hooks = format!("core.hooksPath={}", empty.display());
    std::fs::write(repo.join("a"), b"a").expect("file");
    assert!(git(&repo, &["add", "a"]).status.success());
    assert!(
        git(&repo, &["-c", &hooks, "commit", "-q", "-m", "a"])
            .status
            .success()
    );
    assert!(!marker.exists(), "no hook runs with the option");
    std::fs::write(repo.join("b"), b"b").expect("file");
    assert!(git(&repo, &["add", "b"]).status.success());
    assert!(git(&repo, &["commit", "-q", "-m", "b"]).status.success());
    assert!(marker.exists(), "the hook runs without it");
    std::fs::write(empty.join("intruder"), b"x").expect("file");
    assert_eq!(
        env.platform.paths.empty_dir().err().map(|e| e.code()),
        Some("conflict")
    );
}

pub fn paths_canonical_links(env: &Env) {
    let paths = &env.platform.paths;
    let root = env.dir.join("root-dir");
    let outside = env.dir.join("outside");
    std::fs::create_dir_all(root.join("inner")).expect("dirs");
    std::fs::create_dir_all(&outside).expect("dirs");
    let canonical_root = paths.canonicalize(&root).expect("root");
    let new = paths
        .canonicalize(&root.join("inner").join("new-task"))
        .expect("new path");
    assert!(new.as_str().ends_with("new-task"));
    assert!(paths.is_within(&canonical_root, &new));
    assert!(paths.is_within(&canonical_root, &canonical_root));
    let sibling = paths
        .canonicalize(&env.dir.join("root-dir2"))
        .expect("sibling");
    assert!(
        !paths.is_within(&canonical_root, &sibling),
        "component-wise prefix"
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("inner"), env.dir.join("in-link")).expect("symlink");
        std::os::unix::fs::symlink(&outside, root.join("out-link")).expect("symlink");
        let via_in = paths
            .canonicalize(&env.dir.join("in-link"))
            .expect("into the root");
        assert!(paths.is_within(&canonical_root, &via_in));
        let via_out = paths
            .canonicalize(&root.join("out-link"))
            .expect("out of the root");
        assert!(!paths.is_within(&canonical_root, &via_out));
    }
    assert!(paths.canonicalize(Path::new("relative/path")).is_err());
}

pub fn paths_file_id_aliases(env: &Env) {
    let paths = &env.platform.paths;
    let file = env.dir.join("file");
    std::fs::write(&file, b"x").expect("file");
    let id = paths.file_id(&file).expect("file id");
    assert_eq!(paths.file_id(&file).expect("again"), id);
    let other = env.dir.join("other");
    std::fs::write(&other, b"y").expect("file");
    assert_ne!(paths.file_id(&other).expect("other"), id);
    #[cfg(unix)]
    {
        let hard = env.dir.join("hard");
        std::fs::hard_link(&file, &hard).expect("hard link");
        assert_eq!(paths.file_id(&hard).expect("hard"), id);
        let soft = env.dir.join("soft");
        std::os::unix::fs::symlink(&file, &soft).expect("symlink");
        assert_eq!(paths.file_id(&soft).expect("soft"), id);
    }
    if paths.case_sensitivity(&env.dir).expect("probe") == CaseSensitivity::Insensitive {
        assert_eq!(
            paths.file_id(&env.dir.join("FILE")).expect("case alias"),
            id
        );
    }
}

pub fn paths_case_probe(env: &Env) {
    let paths = &env.platform.paths;
    let answer = paths.case_sensitivity(&env.dir).expect("probe");
    assert_ne!(answer, CaseSensitivity::Unknown);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = env.dir.join("locked");
        std::fs::create_dir_all(&locked).expect("dir");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let writable = std::fs::write(locked.join("probe"), b"").is_ok();
        if !writable {
            assert_eq!(
                paths.case_sensitivity(&locked).expect("probe"),
                CaseSensitivity::Unknown
            );
        }
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700));
    }
}

pub fn paths_durable_rename(env: &Env) {
    let paths = &env.platform.paths;
    let from = env.dir.join("from");
    let to = env.dir.join("to");
    std::fs::write(&from, b"data").expect("file");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&from)
        .expect("open");
    paths.sync_file(&file).expect("sync");
    drop(file);
    paths.durable_rename(&from, &to).expect("rename");
    assert!(!from.exists());
    assert_eq!(std::fs::read(&to).expect("read"), b"data");
    let again = env.dir.join("again");
    std::fs::write(&again, b"new").expect("file");
    assert_eq!(
        paths.durable_rename(&again, &to).err().map(|e| e.code()),
        Some("conflict")
    );
    assert_eq!(
        std::fs::read(&to).expect("read"),
        b"data",
        "the target is untouched"
    );
    assert!(again.exists());
    match paths.sync_dir(&env.dir) {
        Ok(()) => {}
        Err(e) => assert_eq!(e.code(), "unsupported", "{e}"),
    }
}

pub fn paths_durable_rename_directory(env: &Env) {
    let paths = &env.platform.paths;
    let from = env.dir.join("from");
    let to = env.dir.join("to");
    std::fs::create_dir_all(from.join("nested")).expect("source tree");
    std::fs::write(from.join("file"), b"outer").expect("outer file");
    std::fs::write(from.join("nested/file"), b"inner").expect("inner file");

    // macOS checks directory F_FULLFSYNC before it moves anything.
    #[cfg(target_os = "macos")]
    if matches!(
        paths.sync_dir(&env.dir),
        Err(ade_platform::PlatformError::Unsupported { .. })
    ) {
        assert!(matches!(
            paths.durable_rename(&from, &to),
            Err(ade_platform::PlatformError::Unsupported { .. })
        ));
        assert!(from.join("nested/file").is_file());
        assert!(!to.exists());
        return;
    }

    paths.durable_rename(&from, &to).expect("rename directory");
    assert!(!from.exists());
    std::fs::create_dir(&from).expect("second source");
    std::fs::write(from.join("other"), b"new").expect("second source file");
    assert!(matches!(
        paths.durable_rename(&from, &to),
        Err(ade_platform::PlatformError::Conflict { .. })
    ));
    assert_eq!(std::fs::read(from.join("other")).expect("source"), b"new");
    assert!(!to.join("other").exists());
    assert_eq!(std::fs::read(to.join("file")).expect("outer"), b"outer");
    assert_eq!(
        std::fs::read(to.join("nested/file")).expect("inner"),
        b"inner"
    );
}
