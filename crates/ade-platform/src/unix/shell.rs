//! Unix login shell lookup and environment probing (contract 5).

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

use crate::portable::names::ENV_DUMP_FLAG;
use crate::unix::lock::TempFile;
use crate::{
    BASE_ENVIRONMENT_BOUND, EnvWarning, Environment, LaunchSpec, Paths, PipedStdio, PlatformError,
    ProcessSupervisor, ShellInfo, ShellKind, Signal,
};

/// Reads the current user's entry of the password database. None when it has none. The entry's
/// strings live only while `read` runs, so it copies what it keeps.
pub(crate) fn user_record<T>(read: impl FnOnce(&libc::passwd) -> T) -> io::Result<Option<T>> {
    let mut size = 4096;
    loop {
        let mut buffer = vec![0; size];
        let mut user = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: all outputs are writable for the duration of the call. getuid is infallible.
        let status = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                user.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            )
        };
        if status == libc::ERANGE && size < 1024 * 1024 {
            size *= 2;
            continue;
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
        if result.is_null() {
            return Ok(None);
        }
        // SAFETY: a successful lookup with a non-null result filled user and put
        // the NUL-terminated fields in buffer, which is still live.
        return Ok(Some(read(unsafe { &*user.as_ptr() })));
    }
}

pub(crate) fn login_shell() -> Result<ShellInfo, PlatformError> {
    let login = user_record(|user| {
        // SAFETY: the entry's strings are NUL-terminated and live during this call.
        unsafe { CStr::from_ptr(user.pw_shell) }.to_bytes().to_vec()
    })
    .map_err(|e| PlatformError::io("read the login shell", e))?
    .ok_or_else(|| PlatformError::NotFound {
        what: "login shell",
        detail: "no passwd entry for the current user".into(),
    })?;
    let program = if login.is_empty() {
        PathBuf::from("/bin/sh")
    } else {
        PathBuf::from(OsStr::from_bytes(&login))
    };
    if !program.is_absolute() || !executable(&program) {
        return Err(PlatformError::NotFound {
            what: "login shell",
            detail: program.display().to_string(),
        });
    }
    Ok(shell_info(program))
}

pub(crate) fn shell_info(program: PathBuf) -> ShellInfo {
    let kind = match program.file_name().and_then(OsStr::to_str) {
        Some("bash") => ShellKind::Bash,
        Some("zsh") => ShellKind::Zsh,
        Some("fish") => ShellKind::Fish,
        Some("sh" | "dash") => ShellKind::Sh,
        name => ShellKind::Other(name.unwrap_or("shell").into()),
    };
    ShellInfo {
        kind,
        program,
        args: vec!["-l".into()],
        version: None,
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: path is NUL-terminated and valid for the duration of access.
    unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
}

pub(crate) fn resolve_program(name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
    let path = Path::new(name);
    if path.is_absolute() && executable(path) {
        return Ok(path.into());
    }
    if !name.as_bytes().contains(&b'/')
        && let Some(search) = env.get(OsStr::new("PATH"))
    {
        let cwd = std::env::current_dir().map_err(|e| PlatformError::io("resolve PATH", e))?;
        for dir in std::env::split_paths(search) {
            let candidate = cwd.join(dir).join(name);
            if executable(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err(PlatformError::NotFound {
        what: "executable",
        detail: "no executable at the requested path or on PATH".into(),
    })
}

pub(crate) fn inherited() -> Environment {
    let mut env = Environment::new();
    for (name, value) in std::env::vars_os() {
        env.set(name, value);
    }
    env
}

fn quote(path: &Path, kind: &ShellKind) -> OsString {
    let mut quoted = vec![b'\''];
    for &byte in path.as_os_str().as_bytes() {
        match (byte, kind) {
            (b'\\' | b'\'', ShellKind::Fish) => quoted.extend([b'\\', byte]),
            (b'\'', _) => quoted.extend_from_slice(b"'\\''"),
            _ => quoted.push(byte),
        }
    }
    quoted.push(b'\'');
    OsString::from_vec(quoted)
}

fn drain(pipe: Option<Box<dyn Read + Send>>) -> Option<Receiver<usize>> {
    let mut pipe = pipe?;
    let (send, receive) = sync_channel(1);
    std::thread::Builder::new()
        .name("ade-shell-output".into())
        .spawn(move || {
            let bytes = io::copy(&mut pipe, &mut io::sink()).unwrap_or(0);
            let _ = send.send(usize::try_from(bytes).unwrap_or(usize::MAX));
        })
        .ok()?;
    Some(receive)
}

fn decode_dump(file: std::fs::File) -> Result<Environment, EnvWarning> {
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| EnvWarning::ProbeOutputMissing)?;
    let data = bytes
        .strip_suffix(&[0])
        .ok_or(EnvWarning::ProbeOutputMissing)?;
    let mut env = Environment::new();
    for entry in data.split(|byte| *byte == 0) {
        let sep = entry
            .iter()
            .position(|byte| *byte == b'=')
            .filter(|&n| n != 0)
            .ok_or(EnvWarning::ProbeOutputMissing)?;
        env.set(
            OsStr::from_bytes(&entry[..sep]),
            OsStr::from_bytes(&entry[sep + 1..]),
        );
    }
    Ok(env)
}

pub(crate) fn probe(
    paths: &dyn Paths,
    processes: &dyn ProcessSupervisor,
    shell: &ShellInfo,
    probe_exe: &Path,
    deadline: Instant,
    warnings: &mut Vec<EnvWarning>,
) -> Result<Environment, EnvWarning> {
    let runtime = paths
        .rendezvous()
        .map_err(|_| EnvWarning::ProbeOutputMissing)?
        .runtime_dir;
    paths
        .ensure_private_dir(&runtime)
        .map_err(|_| EnvWarning::ProbeOutputMissing)?;
    let (file, temp) =
        TempFile::create(&runtime, "login-env").map_err(|_| EnvWarning::ProbeOutputMissing)?;
    let mut command = OsString::from("exec ");
    command.push(quote(probe_exe, &shell.kind));
    command.push(" ");
    command.push(ENV_DUMP_FLAG);
    command.push(" ");
    command.push(quote(&temp.0, &shell.kind));
    let mut args = shell.args.clone();
    if matches!(
        shell.kind,
        ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish
    ) {
        args.push("-i".into());
    }
    args.extend(["-c".into(), command]);
    let mut env = inherited();
    env.set("HOME", paths.home().as_os_str());
    let spec = LaunchSpec {
        program: shell.program.clone(),
        args,
        cwd: paths.home().into(),
        env,
        tag: "login-shell-environment".into(),
        sandbox: None,
    };
    let timed_out = || EnvWarning::ProbeTimedOut {
        after: BASE_ENVIRONMENT_BOUND,
    };
    let child = processes
        .spawn_piped(
            &spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: true,
            },
        )
        .map_err(|error| match error {
            PlatformError::Timeout { .. } => timed_out(),
            _ => EnvWarning::ProbeOutputMissing,
        })?;
    let stdout = drain(child.stdout);
    let stderr = drain(child.stderr);
    // Leave time for the supervisor to terminate and reap the unit, including a profile's children.
    let remaining = deadline.saturating_duration_since(Instant::now());
    let status = child.tree.wait(remaining.saturating_sub(crate::KILL_WAIT));
    let stopped = child.tree.stop(Signal::Terminate, Duration::ZERO);
    let bytes = [stdout, stderr]
        .into_iter()
        .flatten()
        .fold(0usize, |total, channel| {
            total.saturating_add(
                channel
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap_or(0),
            )
        });
    if bytes > 0 {
        warnings.push(EnvWarning::ProbeNoise { bytes });
    }
    match status {
        Ok(None) => Err(timed_out()),
        Ok(Some(crate::ExitStatus::UnixCode { code: 0 })) if stopped.is_ok() => decode_dump(file),
        Ok(Some(status)) if stopped.is_ok() => Err(EnvWarning::ProbeExited { status }),
        _ => Err(EnvWarning::ProbeOutputMissing),
    }
}
