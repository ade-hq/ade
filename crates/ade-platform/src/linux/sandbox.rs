//! Linux role isolation. Bubblewrap (LGPL-2.0-or-later, https://github.com/containers/bubblewrap)
//! is an optional system executable. No shell runs on the role's slave before the client.

use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    Environment, ExitStatus, LaunchSpec, MountAccess, NativeContext, NetworkPolicy, OutputEnd,
    PlatformError, PtyChild, PtyOutput, PtySize, PtySystem, SPAWN_BOUND, Sandbox,
    SandboxCapability, SandboxLaunch, SandboxMount, SandboxProfile, Settled,
};

pub(crate) fn sandbox(_ctx: &Arc<NativeContext>) -> Result<Arc<dyn Sandbox>, PlatformError> {
    Ok(Arc::new(Bubblewrap))
}

struct Bubblewrap;
const PROGRAM: &str = "/usr/bin/bwrap";
const MISSING: &str = "Install Bubblewrap to use the worktree sandbox";
const SETUP: &str = "Bubblewrap could not launch the client. Check user namespaces, mount permissions and the client executable";

fn failed(reason: &str) -> PlatformError {
    PlatformError::InvalidInput {
        what: "worktree sandbox",
        reason: reason.into(),
    }
}

fn descriptor(files: &mut Vec<Arc<File>>, file: File) -> OsString {
    let fd = file.as_raw_fd();
    files.push(Arc::new(file));
    fd.to_string().into()
}

fn mount(
    args: &mut Vec<OsString>,
    files: &mut Vec<Arc<File>>,
    item: &SandboxMount,
) -> Result<(), PlatformError> {
    use SandboxMount::*;
    let dest = match item {
        Bind { destination, .. }
        | BindFile { destination, .. }
        | Tmpfs { destination, .. }
        | Mask { destination }
        | Symlink { destination, .. } => destination,
    };
    if !dest.is_absolute()
        || dest == Path::new("/")
        || dest.components().any(|p| p == Component::ParentDir)
    {
        return Err(failed("Invalid sandbox mount destination"));
    }
    let push = |args: &mut Vec<OsString>, option: &str| {
        args.push(option.into());
        args.push(dest.into());
    };
    match item {
        Bind { source, access, .. } => {
            if !source.is_absolute() || fs::canonicalize(source).as_ref().ok() != Some(source) {
                return Err(failed("Sandbox mount source moved or is not canonical"));
            }
            args.push(
                if *access == MountAccess::ReadOnly {
                    "--ro-bind"
                } else {
                    "--bind"
                }
                .into(),
            );
            args.push(source.into());
            args.push(dest.into());
        }
        BindFile { source, access, .. } => {
            // Reopen the pinned inode for an independent offset on a second spawn.
            let file = File::open(format!("/proc/self/fd/{}", source.as_raw_fd()))
                .map_err(|e| PlatformError::io("duplicate sandbox input", e))?;
            let meta = file
                .metadata()
                .map_err(|e| PlatformError::io("inspect sandbox file", e))?;
            if !meta.is_file() {
                return Err(failed("Expected a regular sandbox file"));
            }
            let mode = if meta.permissions().mode() & 0o111 != 0 {
                "0700"
            } else {
                "0600"
            };
            args.extend(["--perms".into(), mode.into()]);
            args.push(
                if *access == MountAccess::ReadOnly {
                    "--ro-bind-data"
                } else {
                    "--bind-data"
                }
                .into(),
            );
            args.push(descriptor(files, file));
            args.push(dest.into());
        }
        Tmpfs { access, .. } => {
            args.extend(["--perms".into(), "0700".into()]);
            push(args, "--tmpfs");
            if *access == MountAccess::ReadOnly {
                push(args, "--remount-ro");
            }
        }
        Mask { .. } => {
            push(args, "--tmpfs");
            push(args, "--remount-ro");
        }
        Symlink { target, .. } => {
            args.push("--symlink".into());
            args.push(target.into());
            args.push(dest.into());
        }
    }
    Ok(())
}

impl Sandbox for Bubblewrap {
    fn capability(&self) -> SandboxCapability {
        match Command::new(PROGRAM).arg("--version").env_clear().output() {
            Ok(output) if output.status.success() => SandboxCapability::Bubblewrap {
                program: PROGRAM.into(),
                version: String::from_utf8_lossy(&output.stdout).trim().into(),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                SandboxCapability::None { reason: MISSING }
            }
            _ => SandboxCapability::None {
                reason: "Cannot execute /usr/bin/bwrap",
            },
        }
    }

    fn wrap(
        &self,
        spec: &LaunchSpec,
        profile: &SandboxProfile,
    ) -> Result<LaunchSpec, PlatformError> {
        Self::build(spec, profile, None)
    }

    fn spawn(
        &self,
        pty: &dyn PtySystem,
        spec: &LaunchSpec,
        profile: &SandboxProfile,
        size: PtySize,
        output: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        // A memory file lets the launcher write its final status even when our
        // startup observer has already returned. Closing a pipe could cause SIGPIPE.
        // SAFETY: constant C string, and a successful call returns a new owned fd.
        let fd = unsafe { libc::memfd_create(c"ade-bwrap".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(PlatformError::io(
                "sandbox status",
                io::Error::last_os_error(),
            ));
        }
        // SAFETY: fd is valid and has no other owner.
        let reader = unsafe { File::from_raw_fd(fd) };
        let writer = reader
            .try_clone()
            .map_err(|e| PlatformError::io("sandbox status", e))?;
        let wrapped = Self::build(spec, profile, Some(writer))?;
        let child = pty.spawn(&wrapped, size, output)?;
        drop(wrapped);
        if !confirmed(&reader, &child) {
            let _ = child.control.close(Duration::ZERO);
            return Err(failed(SETUP));
        }
        Ok(child)
    }

    fn preflight(&self, pty: &dyn PtySystem) -> Result<(), PlatformError> {
        if !Path::new(PROGRAM).exists() {
            return Err(PlatformError::NotFound {
                what: "Bubblewrap",
                detail: MISSING.into(),
            });
        }
        let spec = LaunchSpec {
            program: "/usr/bin/test".into(),
            args: vec!["-t".into(), "0".into()],
            cwd: "/".into(),
            env: Environment::new(),
            tag: "sandbox-probe:1".into(),
            sandbox: None,
        };
        let profile = SandboxProfile {
            mounts: vec![],
            network: NetworkPolicy::Host,
            die_with_parent: false,
        };
        let child = self.spawn(
            pty,
            &spec,
            &profile,
            PtySize::new(80, 24, 0, 0)?,
            Arc::new(Discard),
        )?;
        let status = child.tree.wait(SPAWN_BOUND);
        let _ = child.control.close(Duration::ZERO);
        match status? {
            Some(ExitStatus::UnixCode { code: 0 }) => Ok(()),
            _ => Err(failed(
                "Bubblewrap requires an interactive PTY and user namespaces",
            )),
        }
    }
}

impl Bubblewrap {
    fn build(
        spec: &LaunchSpec,
        profile: &SandboxProfile,
        status: Option<File>,
    ) -> Result<LaunchSpec, PlatformError> {
        spec.check()?;
        if spec.sandbox.is_some() {
            return Err(failed("Already wrapped"));
        }
        let mut args: Vec<OsString> = [
            "--unshare-user",
            "--unshare-pid",
            "--unshare-ipc",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/",
            "/",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/var/tmp",
            "--tmpfs",
            "/run",
            "--tmpfs",
            "/sys",
            "--remount-ro",
            "/sys",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        // systemd-resolved often keeps the resolver behind a link into /run.
        if let Ok(path) = Path::new("/etc/resolv.conf").canonicalize()
            && path.starts_with("/run")
        {
            args.push("--ro-bind".into());
            args.push(path.clone().into());
            args.push(path.into());
        }
        if profile.die_with_parent {
            args.push("--die-with-parent".into());
        }
        if profile.network == NetworkPolicy::None {
            args.push("--unshare-net".into());
        }
        let mut files = Vec::new();
        if let Some(file) = status {
            args.push("--json-status-fd".into());
            args.push(descriptor(&mut files, file));
        }
        for item in &profile.mounts {
            mount(&mut args, &mut files, item)?;
        }
        args.push("--chdir".into());
        args.push(spec.cwd.clone().into());
        args.push("--".into());
        args.push(spec.program.clone().into());
        args.extend_from_slice(&spec.args);
        let mut wrapped = spec.clone();
        wrapped.program = PathBuf::from(PROGRAM);
        wrapped.args = args;
        for key in ["TMPDIR", "TMP", "TEMP"] {
            wrapped.env.set(key, "/tmp");
        }
        wrapped.sandbox = Some(SandboxLaunch { files });
        Ok(wrapped)
    }
}

// The initial JSON record only identifies the namespace init. For an interactive
// client wait until its child has actually exec'd. For a short-lived command
// bwrap emits exit-code only after a successful exec, even for nonzero exits.
fn confirmed(reader: &File, child: &PtyChild) -> bool {
    let deadline = Instant::now() + SPAWN_BOUND;
    let wrapper = fs::canonicalize(PROGRAM).unwrap_or_else(|_| PROGRAM.into());
    while Instant::now() < deadline {
        let finished = matches!(child.tree.try_wait(), Ok(Some(_)));
        let mut buf = [0; 2048];
        let Ok(n) = reader.read_at(&mut buf, 0) else {
            return false;
        };
        let mut pid = None;
        for line in buf[..n].split_inclusive(|&b| b == b'\n') {
            if !line.ends_with(b"\n") {
                break;
            }
            let Ok(record) = serde_json::from_slice::<serde_json::Value>(line) else {
                return false;
            };
            if record["exit-code"].is_number() {
                return true;
            }
            pid = record["child-pid"].as_u64();
        }
        if finished {
            return false;
        }
        if let Some(init) = pid
            && let Ok(children) = fs::read_to_string(format!("/proc/{init}/task/{init}/children"))
            && children.split_whitespace().any(|pid| {
                fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe != wrapper)
            })
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

struct Discard;
impl PtyOutput for Discard {
    fn bytes(&self, _: &[u8]) {}
    fn settled(&self, _: Settled) {}
    fn closed(&self, _: OutputEnd) {}
}
