//! Generation-specific units beneath a delegated cgroup v2 service or scope.
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Instant;

use zbus::{Connection, OwnedObjectPath, OwnedVariant};

use crate::PlatformError;
use crate::api::process::SUPERVISOR_BOUND;

const MOUNT: &str = "/sys/fs/cgroup";
const PREFIX: &str = "ade-tree-";
const SYSTEMD: &str = "org.freedesktop.systemd1";
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn delegated() -> Option<PathBuf> {
    let current = fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = current.lines().find_map(|line| line.strip_prefix("0::"))?;
    let unit_path = path.strip_suffix("/core").unwrap_or(path);
    let interface = match unit_path {
        name if name.ends_with(".service") => "org.freedesktop.systemd1.Service",
        name if name.ends_with(".scope") => "org.freedesktop.systemd1.Scope",
        _ => return None,
    };
    // Native construction is synchronous. Own the runtime on this thread to allow callers that
    // already have a runtime, and bound the whole probe, including connection and authentication.
    let delegated = thread::scope(|scope| {
        thread::Builder::new()
            .name("ade-cgroup-delegation".into())
            .spawn_scoped(scope, || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()?;
                runtime.block_on(async {
                    tokio::time::timeout(
                        SUPERVISOR_BOUND,
                        user_unit_delegated(unit_path, interface),
                    )
                    .await
                    .ok()
                    .flatten()
                })
            })
            .ok()?
            .join()
            .ok()?
    })?;
    delegated.then(|| Path::new(MOUNT).join(unit_path.trim_start_matches('/')))
}

async fn user_unit_delegated(unit_path: &str, interface: &str) -> Option<bool> {
    let bus = Connection::session().await.ok()?;
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnitByPID",
            &(std::process::id(),),
        )
        .await
        .ok()?;
    let unit: OwnedObjectPath = reply.body().deserialize().ok()?;
    let control_group = unit_property(&bus, &unit, interface, "ControlGroup").await?;
    if String::try_from(control_group).ok()? != unit_path {
        return Some(false);
    }
    bool::try_from(unit_property(&bus, &unit, interface, "Delegate").await?).ok()
}

async fn unit_property(
    bus: &Connection,
    unit: &OwnedObjectPath,
    interface: &str,
    property: &str,
) -> Option<OwnedVariant> {
    bus.call_method(
        Some(SYSTEMD),
        unit.as_str(),
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &(interface, property),
    )
    .await
    .ok()?
    .body()
    .deserialize()
    .ok()
}

pub(super) struct Cgroup {
    path: PathBuf,
}

impl Cgroup {
    pub(super) fn create(parent: &Path, tag: &str) -> Result<(Self, File), PlatformError> {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = RandomState::new().hash_one(tag);
        let path = parent.join(format!(
            "{PREFIX}{}-{next:x}-{nonce:016x}",
            std::process::id()
        ));
        fs::create_dir(&path).map_err(containment)?;
        let unit = Self { path };
        let join = OpenOptions::new()
            .write(true)
            .open(unit.path.join("cgroup.procs"))
            .map_err(containment)?;
        // Check before spawn that this kernel and delegation allow a whole-unit kill.
        OpenOptions::new()
            .write(true)
            .open(unit.path.join("cgroup.kill"))
            .map_err(containment)?;
        Ok((unit, join))
    }

    pub(super) fn record_path(&self) -> String {
        let relative = self.path.strip_prefix(MOUNT).expect("cgroup mount");
        format!("/{}", relative.to_string_lossy())
    }

    pub(super) fn path_for_record(path: &str) -> Option<PathBuf> {
        let relative = Path::new(path.strip_prefix('/')?);
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || !relative
                .file_name()?
                .as_bytes()
                .starts_with(PREFIX.as_bytes())
        {
            return None;
        }
        Some(Path::new(MOUNT).join(relative))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn kill(&self) -> Result<(), PlatformError> {
        match fs::write(self.path.join("cgroup.kill"), b"1") {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound && absent(&self.path)? => Ok(()),
            Err(error) => Err(containment(error)),
        }
    }
}

impl Drop for Cgroup {
    fn drop(&mut self) {
        // A failed stop leaves the generation's directory available for recovery.
        if let Ok(false) = populated(&self.path) {
            remove_empty_tree(&self.path, Instant::now());
        }
    }
}

fn remove_empty_tree(path: &Path, start: Instant) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if start.elapsed() >= std::time::Duration::from_secs(1) {
            return;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_tree(&entry.path(), start);
        }
    }
    let _ = fs::remove_dir(path);
}

fn absent(path: &Path) -> Result<bool, PlatformError> {
    match File::open(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(containment(error)),
    }
}

pub(super) fn populated(path: &Path) -> Result<bool, PlatformError> {
    let contents = match fs::read_to_string(path.join("cgroup.events")) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound && absent(path)? => return Ok(false),
        Err(error) => return Err(containment(error)),
    };
    match contents
        .lines()
        .find_map(|line| line.strip_prefix("populated "))
    {
        Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(PlatformError::Containment {
            reason: "invalid populated value from cgroup.events".into(),
        }),
    }
}

pub(super) fn contains(path: &Path, pid: u32) -> bool {
    membership(path, pid).unwrap_or(false)
}

pub(super) fn membership(path: &Path, pid: u32) -> Option<bool> {
    let contents = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let relative = contents
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))?;
    Some(Path::new(MOUNT).join(relative).starts_with(path))
}

/// Every child cgroup has its own cgroup.procs. A failed read marks the snapshot incomplete.
pub(super) fn pids(path: &Path, deadline: Instant) -> (BTreeSet<u32>, bool) {
    let mut pids = BTreeSet::new();
    let mut complete = true;
    let mut dirs = vec![path.to_owned()];
    while let Some(dir) = dirs.pop() {
        if Instant::now() >= deadline {
            return (pids, false);
        }
        match fs::read_to_string(dir.join("cgroup.procs")) {
            Ok(list) => {
                for pid in list.lines() {
                    match pid.parse() {
                        Ok(pid) => {
                            pids.insert(pid);
                        }
                        Err(_) => complete = false,
                    }
                }
            }
            Err(_) => complete = false,
        }
        match fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    if Instant::now() >= deadline {
                        return (pids, false);
                    }
                    match entry.and_then(|entry| Ok((entry.file_type()?, entry.path()))) {
                        Ok((kind, path)) if kind.is_dir() => dirs.push(path),
                        Ok(_) => {}
                        Err(_) => complete = false,
                    }
                }
            }
            Err(_) => complete = false,
        }
    }
    (pids, complete)
}

pub(super) fn containment(error: io::Error) -> PlatformError {
    PlatformError::Containment {
        reason: error.to_string(),
    }
}
