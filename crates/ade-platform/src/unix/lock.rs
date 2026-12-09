//! Unix instance locks and atomic instance records (contract 3.1).
#![cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "used by the macOS lifetime card")
)]

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::api::lifetime::InstanceHold;
use crate::portable::names::INSTANCE_FILE;
use crate::{InstanceRecord, PlatformError, Rendezvous};

pub(crate) struct Lock {
    _file: File,
    record_path: PathBuf,
    published: std::sync::atomic::AtomicBool,
}

impl Lock {
    pub(crate) fn try_acquire(
        rendezvous: &Rendezvous,
        uid: u32,
    ) -> Result<Option<Self>, PlatformError> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&rendezvous.lock)
            .map_err(|e| PlatformError::io("open the instance lock", e))?;
        check_private_file(&file, uid, "instance lock", false)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                _file: file,
                record_path: rendezvous.runtime_dir.join(INSTANCE_FILE),
                published: std::sync::atomic::AtomicBool::new(false),
            })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(PlatformError::io("lock the instance", e)),
        }
    }
}

fn check_private_file(
    file: &File,
    uid: u32,
    what: &'static str,
    allow_unlinked: bool,
) -> Result<(), PlatformError> {
    let meta = file.metadata().map_err(|e| PlatformError::io(what, e))?;
    let links = meta.nlink();
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o077 != 0
        || links > 1
        || (links == 0 && !allow_unlinked)
    {
        return Err(PlatformError::PermissionDenied {
            what,
            detail: "expected an owner-only regular file without hard links".into(),
        });
    }
    Ok(())
}

impl InstanceHold for Lock {
    fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec(record)
            .map_err(|e| PlatformError::io("encode the instance record", io::Error::other(e)))?;
        atomic_write(&self.record_path, &bytes)
            .map_err(|e| PlatformError::io("publish the instance record", e))?;
        self.published.store(true, Ordering::Release);
        Ok(())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.published.load(Ordering::Acquire) {
            let _ = fs::remove_file(&self.record_path);
        }
    }
}

pub(crate) fn read_record(
    rendezvous: &Rendezvous,
    uid: u32,
) -> Result<Option<InstanceRecord>, PlatformError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(rendezvous.runtime_dir.join(INSTANCE_FILE))
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PlatformError::io("open the instance record", e)),
    };
    // Atomic publication or a clean stop can unlink the previous record after open.
    check_private_file(&file, uid, "instance record", true)?;
    let mut bytes = Vec::new();
    file.take(16 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| PlatformError::io("read the instance record", e))?;
    let record: InstanceRecord = serde_json::from_slice(&bytes)
        .map_err(|e| PlatformError::io("decode the instance record", io::Error::other(e)))?;
    if record.endpoint != rendezvous.endpoint {
        return Err(PlatformError::Conflict {
            what: "instance record",
            reason: "the recorded endpoint differs from the resolved endpoint".into(),
        });
    }
    Ok(Some(record))
}

pub(crate) fn atomic_write(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (mut file, temp) = TempFile::create(parent, "publish")?;
    file.write_all(bytes)?;
    fs::rename(&temp.0, destination)
}

/// Owns an exclusive temporary name in a directory chosen by the caller.
pub(crate) struct TempFile(pub(crate) PathBuf);

impl TempFile {
    pub(crate) fn create(dir: &Path, label: &str) -> io::Result<(File, Self)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..32 {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".ade-{label}-{}-{n}", std::process::id()));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => return Ok((file, Self(path))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
