//! Worktree sandbox validation and per-generation mounts. All paths below are host paths.
//! The private Claude parent lives outside generated settings so crash recovery can
//! reconcile it even after the adapter's settings have been removed.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{
    LaunchSpec,
    MountAccess::{self, ReadOnly, ReadWrite},
    NetworkPolicy, Paths, SandboxMount, SandboxProfile, open_regular_nofollow,
};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::{Language, git::GitRunner, wire::agents::AccountClient};

#[derive(Debug)]
pub(super) struct SetupError(pub &'static str);
impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for SetupError {}

fn setup(reason: &'static str) -> io::Error {
    io::Error::other(SetupError(reason))
}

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

/// The launch's own folders as the mounts spell them.
struct Places {
    home: PathBuf,
    generation: PathBuf,
    state: PathBuf,
    /// The default Claude Code home, which runs on a private view.
    private: bool,
}

pub(super) struct Prepared {
    pub profile: SandboxProfile,
    pub proxy: Option<Box<dyn ade_platform::SandboxProxy>>,
}

fn canonical(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.canonicalize()? != path || path.parent().is_none() {
        return Err(setup("A sandbox path was moved or redirected"));
    }
    Ok(())
}

/// The home the mounts use. The user's own home may be reached through a link, as /home is on
/// Fedora Atomic, only when it is spelled as the system's account record spells it. Under any
/// other record it must be its own canonical path, as every other path must.
fn real_home(owner: &Path, recorded: Option<&Path>) -> io::Result<PathBuf> {
    let home = if recorded == Some(owner) && owner.is_absolute() {
        owner.canonicalize()?
    } else {
        owner.into()
    };
    canonical(&home)?;
    Ok(home)
}

/// A path spelled below the written home, spelled below the real one.
fn below(path: &Path, written: &Path, home: &Path) -> PathBuf {
    path.strip_prefix(written)
        .map_or_else(|_| path.into(), |rest| home.join(rest))
}

// A check walks the same sources and closes protected files as soon as it has inspected them.
struct Mounts<'a>(Option<&'a mut Vec<SandboxMount>>);

impl Mounts<'_> {
    fn add(&mut self, mount: impl FnOnce() -> SandboxMount) {
        if let Some(mounts) = &mut self.0 {
            mounts.push(mount());
        }
    }

    fn bind(&mut self, path: &Path, access: MountAccess) -> io::Result<()> {
        canonical(path)?;
        self.add(|| SandboxMount::Bind {
            source: path.into(),
            destination: path.into(),
            access,
        });
        Ok(())
    }

    fn protect(&mut self, path: &Path) -> io::Result<()> {
        canonical(path)?;
        let file = open_regular_nofollow(path)?;
        self.add(|| SandboxMount::BindFile {
            source: Arc::new(file),
            destination: path.into(),
            access: ReadOnly,
        });
        Ok(())
    }
}

// Git needs lock-and-rename access to directories, even on the first fetch.
// During preparation, create missing components individually after checking their parents.
fn directory(root: &Path, relative: &Path, create: bool) -> io::Result<Option<PathBuf>> {
    let mut path = root.to_owned();
    for component in relative.iter() {
        if component == ".." {
            return Err(setup("Invalid Git directory"));
        }
        path.push(component);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
        } else {
            match fs::symlink_metadata(&path) {
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        canonical(&path)?;
        if !path.is_dir() {
            return Err(setup("Expected a Git directory"));
        }
    }
    Ok(Some(path))
}

// A future generation may have no directory yet. Inspect the existing prefix, including links
// whose targets are missing.
fn directory_prefix(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(metadata) => {
                if ancestor.parent().is_some() {
                    canonical(ancestor)?;
                }
                return if metadata.is_dir() {
                    Ok(())
                } else {
                    Err(io::ErrorKind::NotADirectory.into())
                };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

impl Checkout<'_> {
    pub fn validate(&self, runner: &GitRunner) -> io::Result<()> {
        for p in [self.project, self.path, self.common, self.admin] {
            canonical(p)?;
        }
        let invalid =
            || setup("The sandbox needs a ready linked worktree on its registered branch");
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

    fn mounts(&self, mounts: &mut Mounts<'_>) -> io::Result<()> {
        mounts.bind(self.path, ReadWrite)?;
        mounts.protect(&self.path.join(".git"))?;
        mounts.bind(self.admin, ReadWrite)?;
        for name in ["gitdir", "commondir", "config.worktree"] {
            let file = self.admin.join(name);
            if name != "config.worktree" || fs::symlink_metadata(&file).is_ok() {
                mounts.protect(&file)?;
            }
        }
        mounts.bind(&self.common.join("objects"), ReadWrite)?;
        let create = mounts.0.is_some();
        for prefix in ["refs", "logs/refs"] {
            if let Some(remote) =
                directory(self.common, &Path::new(prefix).join("remotes"), create)?
            {
                mounts.bind(&remote, ReadWrite)?;
            }
            let own = Path::new(prefix).join("heads").join(self.branch);
            let Some(parent) = directory(self.common, own.parent().unwrap(), create)? else {
                continue;
            };
            mounts.bind(&parent, ReadWrite)?;
            // A future loose entry here can shadow a packed sibling. Existing
            // loose siblings (including entire subdirectories) stay read-only.
            for entry in fs::read_dir(&parent)? {
                let entry = entry?;
                let path = entry.path();
                canonical(&path)?;
                if path == self.common.join(&own) {
                    if !entry.file_type()?.is_file() {
                        return Err(setup("Invalid branch ref"));
                    }
                } else if entry.file_type()?.is_dir() {
                    mounts.bind(&path, ReadOnly)?;
                } else {
                    mounts.protect(&path)?;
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
    fn validate(
        &self,
        spec: &LaunchSpec,
        checkout: &Checkout<'_>,
        recorded: Option<&Path>,
    ) -> io::Result<Places> {
        let key = match self.client {
            AccountClient::ClaudeCode => "CLAUDE_CONFIG_DIR",
            AccountClient::Codex => "CODEX_HOME",
            AccountClient::QwenCode => "QWEN_HOME",
            AccountClient::Antigravity => "",
            AccountClient::OpenCode2 => {
                return Err(setup("OpenCode 2 requires its private server"));
            }
        };
        let selected = variable(spec, key);
        let default = self.owner.join(self.client.plain_home());
        let effective = selected.unwrap_or(&default);
        let invalid = || {
            setup("The client home does not match the selected account or overlaps the repository")
        };
        let home = real_home(self.owner, recorded)?;
        let [generation, state] =
            [self.generation, self.state].map(|path| below(path, self.owner, &home));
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
                    // A grant holding the written spelling could redirect its link.
                    self.owner,
                    &home,
                    checkout.project,
                    checkout.path,
                    checkout.common,
                    &generation,
                    &state,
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
        let private = self.client == AccountClient::ClaudeCode && selected.is_none();
        Ok(Places {
            home,
            generation,
            state,
            private,
        })
    }

    pub fn prepare(
        &self,
        platform: &ade_platform::Platform,
        runner: &GitRunner,
        checkout: &Checkout<'_>,
        spec: &mut LaunchSpec,
    ) -> io::Result<Prepared> {
        let recorded = ade_platform::recorded_home();
        self.prepare_recorded(recorded.as_deref(), platform, runner, checkout, spec)
    }

    /// `prepare` under a given account record, so that a case can set it.
    pub fn prepare_recorded(
        &self,
        recorded: Option<&Path>,
        platform: &ade_platform::Platform,
        runner: &GitRunner,
        checkout: &Checkout<'_>,
        spec: &mut LaunchSpec,
    ) -> io::Result<Prepared> {
        checkout.validate(runner)?;
        let mut mounts = Vec::new();
        let mut sources = Mounts(Some(&mut mounts));
        self.mounts(recorded, platform, checkout, spec, &mut sources)?;
        let proxy = if needs_proxy(self.client, &self.storage[0], || platform.secrets.status())? {
            let proxy = start_proxy(platform)?;
            sources.bind(proxy.socket(), ReadOnly)?;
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

    #[cfg_attr(
        test,
        allow(dead_code, reason = "included by the sandbox integration test")
    )]
    pub fn check(
        &self,
        platform: &ade_platform::Platform,
        checkout: &Checkout<'_>,
        spec: &LaunchSpec,
    ) -> io::Result<()> {
        // Restart has already validated the registered checkout with Git.
        let recorded = ade_platform::recorded_home();
        self.mounts(
            recorded.as_deref(),
            platform,
            checkout,
            spec,
            &mut Mounts(None),
        )
    }

    fn mounts(
        &self,
        recorded: Option<&Path>,
        platform: &ade_platform::Platform,
        checkout: &Checkout<'_>,
        spec: &LaunchSpec,
        mounts: &mut Mounts<'_>,
    ) -> io::Result<()> {
        let places = self.validate(spec, checkout, recorded)?;
        if places.private {
            private_home(platform.paths.as_ref(), &places, checkout, mounts)?;
        }
        for grant in self.storage {
            mounts.bind(grant, ReadWrite)?;
        }
        checkout.mounts(mounts)?;
        if let Some(runtime) = variable(spec, "XDG_RUNTIME_DIR") {
            if !runtime.starts_with("/run/user") && !runtime.starts_with("/tmp") {
                return Err(setup("Unsupported XDG runtime path"));
            }
            canonical(runtime)?;
            mounts.add(|| SandboxMount::Tmpfs {
                destination: runtime.into(),
                access: ReadWrite,
            });
        }
        if !platform.sandbox.is_socket(self.socket) {
            return Err(setup("ADE socket unavailable"));
        }
        mounts.bind(self.socket, ReadOnly)?;
        if mounts.0.is_some() {
            mounts.bind(&places.generation, ReadOnly)?;
        } else {
            directory_prefix(&places.generation)?;
        }
        for exe in self
            .executables
            .iter()
            .map(PathBuf::as_path)
            .chain([spec.program.as_path()])
        {
            let target = exe.canonicalize()?;
            if !target.is_file() {
                return Err(setup("Missing client or ADE executable"));
            }
            mounts.bind(&target, ReadOnly)?;
        }
        Ok(())
    }
}

pub(super) fn start_proxy(
    platform: &ade_platform::Platform,
) -> io::Result<Box<dyn ade_platform::SandboxProxy>> {
    platform
        .sandbox
        .secret_service(&Uuid::now_v7().to_string())
        .map_err(|_| setup("Check xdg-dbus-proxy and the desktop session bus"))
}

pub(super) fn codex_config(home: &Path) -> io::Result<Option<toml::Table>> {
    match fs::read_to_string(home.join("config.toml")) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|_| setup("Unsupported Codex credential store setting")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn needs_proxy(
    client: AccountClient,
    home: &Path,
    status: impl FnOnce() -> ade_platform::SecretStoreState,
) -> io::Result<bool> {
    use ade_platform::SecretStoreState;
    let auto = match client {
        AccountClient::Antigravity => false,
        AccountClient::Codex => {
            let invalid = || setup("Unsupported Codex credential store setting");
            let Some(config) = codex_config(home)? else {
                return Ok(false);
            };
            match config
                .get("cli_auth_credentials_store")
                .map(toml::Value::as_str)
            {
                None | Some(Some("file" | "ephemeral")) => return Ok(false),
                Some(Some("keyring")) => false,
                Some(Some("auto")) => true,
                _ => return Err(invalid()),
            }
        }
        _ => return Ok(false),
    };
    match status() {
        SecretStoreState::Available => Ok(true),
        SecretStoreState::Locked => Err(setup("Unlock the login keyring for this account")),
        SecretStoreState::Unavailable { .. }
            if auto
                && home
                    .join("auth.json")
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file()) =>
        {
            Ok(false)
        }
        SecretStoreState::Unavailable { .. } => {
            Err(setup("Secret Service is unavailable for this account"))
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

fn private_home(
    paths: &dyn Paths,
    places: &Places,
    checkout: &Checkout<'_>,
    mounts: &mut Mounts<'_>,
) -> io::Result<()> {
    let owner = &places.home;
    let view = places.state.join("home");
    let base = places.state.join("base");
    let metadata = view.join(METADATA);
    let projects = places.state.join("projects.json");
    if mounts.0.is_some() {
        paths.ensure_private_dir(&view).map_err(io::Error::other)?;
        canonical(&view)?;
    } else {
        directory_prefix(&view)?;
        for path in [&base, &metadata, &projects] {
            match path.symlink_metadata() {
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
    }
    let data = read_optional(&owner.join(METADATA))?.unwrap_or_else(|| b"{}".to_vec());
    parse(&data)?;
    if mounts.0.is_some() {
        write_private(paths, &base, &data)?;
        write_private(paths, &metadata, &data)?;
    }
    mounts.add(|| SandboxMount::Bind {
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
            let target = fs::read_link(&path)?;
            mounts.add(|| SandboxMount::Symlink {
                target,
                destination: path,
            });
        } else {
            mounts.bind(&path, ReadOnly)?;
        }
    }
    if mounts.0.is_some() {
        write_private(
            paths,
            &projects,
            &serde_json::to_vec(&[checkout.project, checkout.path])?,
        )?;
    }
    Ok(())
}

// Keep untouched values as raw JSON. Claude metadata can contain integers and
// decimal values that do not round-trip through a floating point representation.
type Object = BTreeMap<String, Box<RawValue>>;
type Conflicts = BTreeMap<String, Vec<String>>;

/// `key, other (/main); key (/work)`: the keys that differ, with the project entry they stand in.
fn conflict_words(conflicts: &Conflicts) -> String {
    let entries: Vec<_> = conflicts
        .iter()
        .map(|(entry, keys)| format!("{} ({entry})", keys.join(", ")))
        .collect();
    entries.join("; ")
}

fn parse(text: &[u8]) -> io::Result<Object> {
    serde_json::from_slice(text).map_err(|_| setup("Invalid Claude Code metadata"))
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
pub(super) fn recover(
    paths: &dyn Paths,
    lock: &Mutex<()>,
    owner: &Path,
    state: &Path,
    language: Language,
) -> io::Result<Option<String>> {
    let Some(data) = read_optional(&state.join("projects.json"))? else {
        return Ok(None);
    };
    if state.join("conflicts.json").try_exists()? {
        return Ok(None);
    }
    let [project, checkout]: [PathBuf; 2] = serde_json::from_slice(&data)?;
    reconcile(paths, lock, owner, state, [&project, &checkout], language)
}

fn reconcile(
    paths: &dyn Paths,
    lock: &Mutex<()>,
    owner: &Path,
    state: &Path,
    [project, checkout]: [&Path; 2],
    language: Language,
) -> io::Result<Option<String>> {
    let Some(base) = read_optional(&state.join("base"))? else {
        return Ok(None);
    };
    let _guard = lock
        .lock()
        .map_err(|_| setup("Claude Code metadata lock unavailable"))?;
    let base = member(&parse(&base)?, "projects")?;
    let private =
        read_optional(&state.join("home").join(METADATA))?.unwrap_or_else(|| b"{}".to_vec());
    let run = member(&parse(&private)?, "projects")?;
    let host = owner.join(METADATA);
    let entry = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| setup("Invalid project path"))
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
        let keys = conflict_words(&conflicts);
        return Ok(Some(match language {
            Language::English => format!(
                "Claude Code settings changed both inside and outside the sandbox ({worktree}): {keys}"
            ),
            Language::Russian => format!(
                "Настройки Claude Code изменились и в песочнице, и вне её ({worktree}): {keys}"
            ),
        }));
    }
    Err(setup(
        "Claude Code settings kept changing during reconciliation",
    ))
}
