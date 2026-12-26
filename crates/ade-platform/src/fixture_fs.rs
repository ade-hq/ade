//! File system steps that tests of other crates need and that differ by OS: symbolic links and a file
//! that refuses to be opened. They keep those crates free of OS-specific code (`docs/contracts/platform.md`).

use std::{io, path::Path, process::Command};

/// Set by test programs when a child libtest harness replays the parent's case names.
pub const NESTED_TEST_HARNESS: &str = "ADE_NESTED_TEST_HARNESS";

/// Record that the test body cannot run on this host. Call from the libtest thread, including
/// the outer future of an async test. The raw stderr write bypasses libtest's output capture.
pub fn left_out(why: &str) {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let thread = std::thread::current();
    let case = thread.name().unwrap_or("main");
    assert_ne!(
        case, "tokio-runtime-worker",
        "record skips from the test itself"
    );
    // Serial libtest can run on the main thread without exposing the case name.
    let case = if case == "main" { "<unnamed>" } else { case };
    let count = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let prefix = if std::env::var_os(NESTED_TEST_HARNESS).is_some() {
        "nested harness "
    } else {
        ""
    };
    let line = format!("\n{prefix}left out, {count} so far: {case}: {why}\n");
    io::stderr().write_all(line.as_bytes()).unwrap();
}

/// Write executable test scripts outside the test process, so concurrent forks cannot inherit a writer.
pub fn write_script(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::{io::Write, process::Stdio};

        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\"", "ade-fixture"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()?;
        let result = writer.stdin.take().unwrap().write_all(text.as_bytes());
        let status = writer.wait()?;
        result?;
        if !status.success() {
            return Err(io::Error::other("fixture script writer failed"));
        }
        set_file_mode(path, mode)
    }
    #[cfg(windows)]
    {
        let _ = (path, text, mode);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Make `link` a symbolic link to the directory `target`.
pub fn link_directory(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link);
}

/// Make `link` a symbolic link to the file `target`.
pub fn link_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, link);
}

/// Make opening the file at `path` fail for a user who is not an administrator, while its name and kind
/// stay visible. Returns whether the OS can do that: Windows has no file mode that refuses a read.
pub fn deny_reading(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(false)
    }
}

/// Bind a Unix socket at `path`, as a server that listens there does, then remove it again. The path
/// must fit the OS limit of a socket path. Windows has no Unix socket in the standard library.
pub fn bind_unix_socket(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        drop(std::os::unix::net::UnixListener::bind(path)?);
        std::fs::remove_file(path)
    }
    #[cfg(windows)]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Run a Linux test child with its own umask.
pub fn command_with_umask_022() -> Option<Command> {
    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new("sh");
        command.args(["-c", "umask 022 && exec \"$@\"", "ade-mode-test"]);
        Some(command)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

pub fn file_mode(path: &Path) -> io::Result<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(std::fs::metadata(path)?.permissions().mode() & 0o7777)
    }
    #[cfg(windows)]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub fn set_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let _ = (path, mode);
        Err(io::ErrorKind::Unsupported.into())
    }
}
