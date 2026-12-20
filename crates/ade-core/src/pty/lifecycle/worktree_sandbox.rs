//! Per-generation mounts for an admitted, ready role. All paths below are host paths.
//! The private Claude parent lives outside generated settings so crash recovery can
//! reconcile it even after the adapter's settings have been removed.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    os::unix::{fs::FileTypeExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::{
    LaunchSpec,
    MountAccess::{self, ReadOnly, ReadWrite},
    NetworkPolicy, Paths, SandboxMount, SandboxProfile, open_regular_nofollow,
};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::{git::GitRunner, wire::agents::AccountClient};

pub(super) struct Checkout<'a> {
    pub project: &'a Path,
    pub common: &'a Path,
    pub admin: &'a Path,
    pub path: &'a Path,
    pub branch: &'a str,
}

pub(super) struct Bindings<'a> {
    pub client: AccountClient,
    pub owner: &'a Path,
    /// First the registered home, then the account's individually validated grants.
    pub storage: &'a [PathBuf],
    pub generation: &'a Path,
    pub state: &'a Path,
    pub socket: &'a Path,
    pub executables: &'a [PathBuf],
}

pub(super) struct Prepared {
    pub profile: SandboxProfile,
    pub proxy: Option<Proxy>,
}

fn canonical(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.canonicalize()? != path || path.parent().is_none() {
        return Err(io::Error::other("A sandbox path was moved or redirected"));
    }
    Ok(())
}

fn bind(mounts: &mut Vec<SandboxMount>, path: &Path, access: MountAccess) -> io::Result<()> {
    canonical(path)?;
    mounts.push(SandboxMount::Bind {
        source: path.into(),
        destination: path.into(),
        access,
    });
    Ok(())
}

fn protect(mounts: &mut Vec<SandboxMount>, path: &Path) -> io::Result<()> {
    canonical(path)?;
    mounts.push(SandboxMount::BindFile {
        source: Arc::new(open_regular_nofollow(path)?),
        destination: path.into(),
        access: ReadOnly,
    });
    Ok(())
}

// Git needs lock-and-rename access to directories, even on the first fetch.
// Create missing components individually after checking their parents.
fn directory(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut path = root.to_owned();
    for component in relative.iter() {
        if component == ".." {
            return Err(io::Error::other("Invalid Git directory"));
        }
        path.push(component);
        match fs::create_dir(&path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        canonical(&path)?;
        if !path.is_dir() {
            return Err(io::Error::other("Expected a Git directory"));
        }
    }
    Ok(path)
}

impl Checkout<'_> {
    pub fn validate(&self, runner: &GitRunner) -> io::Result<()> {
        for p in [self.project, self.path, self.common, self.admin] {
            canonical(p)?;
        }
        let invalid = || {
            io::Error::other("The sandbox needs a ready linked worktree on its registered branch")
        };
        if self.path.starts_with(self.project)
            || self.project.starts_with(self.path)
            || self.common.starts_with(self.path)
            || runner
                .sandbox_branch(self.project, self.path, self.common, self.admin)
                .map_err(|_| invalid())?
                != self.branch
        {
            return Err(invalid());
        }
        let backlink = fs::read_to_string(self.admin.join("gitdir"))?;
        if self
            .admin
            .join(backlink.trim_end_matches('\n'))
            .canonicalize()?
            != self.path.join(".git")
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn mounts(&self, mounts: &mut Vec<SandboxMount>) -> io::Result<()> {
        bind(mounts, self.path, ReadWrite)?;
        protect(mounts, &self.path.join(".git"))?;
        bind(mounts, self.admin, ReadWrite)?;
        for name in ["gitdir", "commondir", "config.worktree"] {
            let file = self.admin.join(name);
            if name != "config.worktree" || fs::symlink_metadata(&file).is_ok() {
                protect(mounts, &file)?;
            }
        }
        bind(mounts, &self.common.join("objects"), ReadWrite)?;
        for prefix in ["refs", "logs/refs"] {
            let remote = directory(self.common, &Path::new(prefix).join("remotes"))?;
            bind(mounts, &remote, ReadWrite)?;
            let own = Path::new(prefix).join("heads").join(self.branch);
            let parent = directory(self.common, own.parent().unwrap())?;
            bind(mounts, &parent, ReadWrite)?;
            // A future loose entry here can shadow a packed sibling. Existing
            // loose siblings (including entire subdirectories) stay read-only.
            for entry in fs::read_dir(&parent)? {
                let entry = entry?;
                let path = entry.path();
                canonical(&path)?;
                if path == self.common.join(&own) {
                    if !entry.file_type()?.is_file() {
                        return Err(io::Error::other("Invalid branch ref"));
                    }
                } else if entry.file_type()?.is_dir() {
                    bind(mounts, &path, ReadOnly)?;
                } else {
                    protect(mounts, &path)?;
                }
            }
        }
        Ok(())
    }
}

fn variable<'a>(spec: &'a LaunchSpec, name: &str) -> Option<&'a Path> {
    spec.env.get(OsStr::new(name)).map(Path::new)
}

impl Bindings<'_> {
    fn validate(&self, spec: &LaunchSpec, checkout: &Checkout<'_>) -> io::Result<bool> {
        let key = match self.client {
            AccountClient::ClaudeCode => "CLAUDE_CONFIG_DIR",
            AccountClient::Codex => "CODEX_HOME",
            AccountClient::QwenCode => "QWEN_HOME",
            AccountClient::Antigravity => "",
            AccountClient::OpenCode2 => {
                return Err(io::Error::other("OpenCode 2 requires its private server"));
            }
        };
        let selected = variable(spec, key);
        let default = self.owner.join(self.client.plain_home());
        let effective = selected.unwrap_or(&default);
        let invalid = || {
            io::Error::other(
                "The client home does not match the selected account or overlaps the repository",
            )
        };
        canonical(self.owner)?;
        if variable(spec, "HOME") != Some(self.owner)
            || effective.canonicalize()? != *self.storage.first().ok_or_else(invalid)?
            || spec.cwd != checkout.path
        {
            return Err(invalid());
        }
        for grant in self.storage {
            canonical(grant)?;
            if !grant.is_dir()
                || [
                    self.owner,
                    checkout.project,
                    checkout.path,
                    checkout.common,
                    self.generation,
                    self.state,
                ]
                .iter()
                .any(|p| p.starts_with(grant))
                || [checkout.project, checkout.path, checkout.common]
                    .iter()
                    .any(|p| grant.starts_with(p))
            {
                return Err(invalid());
            }
        }
        Ok(self.client == AccountClient::ClaudeCode && selected.is_none())
    }

    pub fn prepare(
        &self,
        platform: &ade_platform::Platform,
        runner: &GitRunner,
        checkout: &Checkout<'_>,
        spec: &mut LaunchSpec,
    ) -> io::Result<Prepared> {
        checkout.validate(runner)?;
        let private = self.validate(spec, checkout)?;
        let mut mounts = Vec::new();
        if private {
            seed(platform.paths.as_ref(), self.owner, self.state, &mut mounts)?;
        }
        for grant in self.storage {
            bind(&mut mounts, grant, ReadWrite)?;
        }
        checkout.mounts(&mut mounts)?;
        if let Some(runtime) = variable(spec, "XDG_RUNTIME_DIR") {
            if !runtime.starts_with("/run/user") && !runtime.starts_with("/tmp") {
                return Err(io::Error::other("Unsupported XDG runtime path"));
            }
            canonical(runtime)?;
            mounts.push(SandboxMount::Tmpfs {
                destination: runtime.into(),
                access: ReadWrite,
            });
        }
        if !self.socket.symlink_metadata()?.file_type().is_socket() {
            return Err(io::Error::other("ADE socket unavailable"));
        }
        bind(&mut mounts, self.socket, ReadOnly)?;
        bind(&mut mounts, self.generation, ReadOnly)?;
        for exe in self
            .executables
            .iter()
            .map(PathBuf::as_path)
            .chain([&*spec.program])
        {
            let target = exe.canonicalize()?;
            if !target.is_file() {
                return Err(io::Error::other("Missing client or ADE executable"));
            }
            bind(&mut mounts, &target, ReadOnly)?;
        }
        let proxy = if needs_proxy(self.client, &self.storage[0])? {
            match platform.secrets.status() {
                ade_platform::SecretStoreState::Available => (),
                ade_platform::SecretStoreState::Locked => {
                    return Err(io::Error::other(
                        "Unlock the login keyring for this account",
                    ));
                }
                _ => {
                    return Err(io::Error::other(
                        "Secret Service is unavailable for this account",
                    ));
                }
            }
            let proxy = Proxy::start()?;
            bind(&mut mounts, &proxy.socket, ReadOnly)?;
            spec.env.set("DBUS_SESSION_BUS_ADDRESS", proxy.address()?);
            Some(proxy)
        } else {
            spec.env.remove(OsStr::new("DBUS_SESSION_BUS_ADDRESS"));
            None
        };
        // The PTY spawn thread is short-lived. The existing process tree owns
        // termination, not PR_SET_PDEATHSIG on that individual thread.
        Ok(Prepared {
            profile: SandboxProfile {
                mounts,
                network: NetworkPolicy::Host,
                die_with_parent: false,
            },
            proxy,
        })
    }
}

pub(super) fn needs_proxy(client: AccountClient, home: &Path) -> io::Result<bool> {
    match client {
        AccountClient::Antigravity => Ok(true),
        AccountClient::Codex => {
            let invalid = || io::Error::other("Unsupported Codex credential store setting");
            let config = match fs::read_to_string(home.join("config.toml")) {
                Ok(text) => toml::from_str::<toml::Table>(&text).map_err(|_| invalid())?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e),
            };
            match config
                .get("cli_auth_credentials_store")
                .map(toml::Value::as_str)
            {
                None | Some(Some("file" | "ephemeral")) => Ok(false),
                Some(Some("keyring" | "auto")) => Ok(true),
                _ => Err(invalid()),
            }
        }
        _ => Ok(false),
    }
}

/// System helper (LGPL-2.1-or-later, https://github.com/flatpak/xdg-dbus-proxy).
/// Its lifetime fd also goes away on a core crash.
pub(super) struct Proxy {
    child: Child,
    lifetime: UnixStream,
    socket: PathBuf,
}

impl Proxy {
    fn start() -> io::Result<Self> {
        let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| io::Error::other("Secret Service requires the session bus"))?;
        let directory = PathBuf::from(format!("/tmp/ade-bus-{}", Uuid::now_v7()));
        let socket = directory.join("bus");
        let (lifetime, remote) = UnixStream::pair()?;
        lifetime.set_read_timeout(Some(Duration::from_secs(3)))?;
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let child = Command::new("/usr/bin/xdg-dbus-proxy")
            .arg("--fd=0")
            .arg(bus)
            .arg(&socket)
            .args(["--filter", "--talk=org.freedesktop.secrets"])
            .stdin(Stdio::from(std::os::fd::OwnedFd::from(remote)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                let _ = fs::remove_dir(&directory);
                io::Error::other("Install xdg-dbus-proxy for Secret Service sign-in")
            })?;
        let mut proxy = Self {
            child,
            lifetime,
            socket,
        };
        proxy
            .lifetime
            .read_exact(&mut [0])
            .map_err(|_| io::Error::other("Secret Service proxy did not become ready"))?;
        Ok(proxy)
    }

    fn address(&self) -> io::Result<String> {
        Ok(format!(
            "unix:path={}",
            self.socket
                .to_str()
                .ok_or_else(|| io::Error::other("Invalid proxy path"))?
        ))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.socket);
        if let Some(dir) = self.socket.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

const METADATA: &str = ".claude.json";

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut file = match open_regular_nofollow(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn write_private(paths: &dyn Paths, path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = paths.create_private_file(path).map_err(io::Error::other)?;
    file.write_all(data)?;
    file.sync_all()
}

fn seed(
    paths: &dyn Paths,
    owner: &Path,
    state: &Path,
    mounts: &mut Vec<SandboxMount>,
) -> io::Result<()> {
    let view = state.join("home");
    paths.ensure_private_dir(&view).map_err(io::Error::other)?;
    canonical(&view)?;
    let data = read_optional(&owner.join(METADATA))?.unwrap_or_else(|| b"{}".to_vec());
    parse(&data)?;
    write_private(paths, &state.join("base"), &data)?;
    write_private(paths, &view.join(METADATA), &data)?;
    mounts.push(SandboxMount::Bind {
        source: view,
        destination: owner.into(),
        access: ReadWrite,
    });
    for entry in fs::read_dir(owner)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name() == METADATA {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            mounts.push(SandboxMount::Symlink {
                target: fs::read_link(&path)?,
                destination: path,
            });
        } else {
            bind(mounts, &path, ReadOnly)?;
        }
    }
    Ok(())
}

// Keep untouched values as raw JSON. Claude metadata can contain integers and
// decimal values that do not round-trip through a floating point representation.
type Object = BTreeMap<String, Box<RawValue>>;
type Conflicts = BTreeMap<String, Vec<String>>;
fn parse(text: &[u8]) -> io::Result<Object> {
    serde_json::from_slice(text).map_err(|_| io::Error::other("Invalid Claude Code metadata"))
}
fn member(obj: &Object, key: &str) -> io::Result<Object> {
    obj.get(key)
        .map_or_else(|| Ok(Object::new()), |v| parse(v.get().as_bytes()))
}
fn raw(obj: &Object) -> io::Result<Box<RawValue>> {
    serde_json::value::to_raw_value(obj).map_err(io::Error::other)
}
fn equal(a: Option<&RawValue>, b: Option<&RawValue>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.get() == b.get()
                || matches!(
                    (serde_json::from_str::<serde_json::Value>(a.get()),serde_json::from_str::<serde_json::Value>(b.get())),
                    (Ok(a),Ok(b)) if a==b
                )
        }
        _ => false,
    }
}

fn merge(
    base: &Object,
    run: &Object,
    host: &mut Object,
    entries: [&str; 2],
) -> io::Result<(bool, Conflicts)> {
    let mut conflicts = Conflicts::new();
    let mut projects = member(host, "projects")?;
    let mut changed = false;
    for entry in entries {
        let before = member(base, entry)?;
        let after = member(run, entry)?;
        let mut current = member(&projects, entry)?;
        let mut edited = false;
        for key in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            let old = before.get(key).map(AsRef::as_ref);
            let new = after.get(key).map(AsRef::as_ref);
            let live = current.get(key).map(AsRef::as_ref);
            if equal(old, new) || equal(live, new) {
                continue;
            }
            if !equal(old, live) {
                conflicts.entry(entry.into()).or_default().push(key.clone());
                continue;
            }
            if let Some(value) = after.get(key) {
                current.insert(key.clone(), value.clone());
            } else {
                current.remove(key);
            }
            edited = true;
        }
        if edited {
            projects.insert(entry.into(), raw(&current)?);
            changed = true;
        }
    }
    if changed {
        host.insert("projects".into(), raw(&projects)?);
    }
    Ok((changed, conflicts))
}

/// Called after the process tree ends, including on recovery. Keep unresolved
/// changes with their base and key index; the notice never contains values.
pub(super) fn reconcile(
    paths: &dyn Paths,
    lock: &Mutex<()>,
    owner: &Path,
    state: &Path,
    project: &Path,
    checkout: &Path,
) -> io::Result<Option<String>> {
    let Some(base) = read_optional(&state.join("base"))? else {
        return Ok(None);
    };
    let _guard = lock
        .lock()
        .map_err(|_| io::Error::other("Claude Code metadata lock unavailable"))?;
    let base = member(&parse(&base)?, "projects")?;
    let private =
        read_optional(&state.join("home").join(METADATA))?.unwrap_or_else(|| b"{}".to_vec());
    let run = member(&parse(&private)?, "projects")?;
    let host = owner.join(METADATA);
    let entry = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Invalid project path"))
    };
    let main = entry(project)?;
    let worktree = entry(checkout)?;
    for _ in 0..3 {
        let observed = read_optional(&host)?;
        let mut live = parse(observed.as_deref().unwrap_or(b"{}"))?;
        let (changed, conflicts) = merge(&base, &run, &mut live, [&main, &worktree])?;
        if changed {
            let tmp = owner.join(format!(".ade-claude-{}.tmp", Uuid::now_v7()));
            let replace = || -> io::Result<bool> {
                write_private(paths, &tmp, &serde_json::to_vec(&live)?)?;
                if read_optional(&host)? != observed {
                    return Ok(false);
                }
                fs::rename(&tmp, &host)?;
                Ok(true)
            };
            let result = replace();
            if !matches!(result, Ok(true)) {
                let _ = fs::remove_file(tmp);
            }
            if !result? {
                continue;
            }
        }
        if conflicts.is_empty() {
            fs::remove_dir_all(state)?;
            return Ok(None);
        }
        let index = serde_json::to_string(&conflicts)?;
        let path = state.join("conflicts.json");
        if !path.try_exists()? {
            write_private(paths, &path, index.as_bytes())?;
        }
        return Ok(Some(format!(
            "Claude Code settings changed in both sessions ({worktree}) {index}"
        )));
    }
    Err(io::Error::other(
        "Claude Code settings kept changing during reconciliation",
    ))
}
