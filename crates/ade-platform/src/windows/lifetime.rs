//! Windows core lifetime (contract section 3). ADE-276 brings the single-instance part the
//! endpoint needs: the instance lock, the atomic instance record and `running`. Starting, stopping
//! and autostart through the Task Scheduler, the stop event and the session window stay with card
//! W2 and return `Unsupported` here.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use super::process::live_identity;
use crate::api::lifetime::InstanceHold;
use crate::portable::names::INSTANCE_FILE;
use crate::{
    Autostart, BoxFuture, CoreLifetime, CoreStatus, IfCoreRunning, Installed, InstanceGuard,
    InstancePhase, InstanceRecord, NativeContext, Paths, PlatformError, ProcessSupervisor,
    Rendezvous, StartWait, Started, StopCause, Stopped,
};

const NOT_HERE: &str = "the Windows core service (Task Scheduler, stop event; card W2)";

pub(crate) fn core_lifetime(
    _ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn CoreLifetime>, PlatformError> {
    Ok(Arc::new(WinLifetime {
        paths: paths.clone(),
        processes: processes.clone(),
    }))
}

struct WinLifetime {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
}

/// The locked `core.lock`; released on drop and when the process dies (3.1).
struct Hold {
    _file: File,
    record_path: PathBuf,
    paths: Arc<dyn Paths>,
    published: AtomicBool,
}

impl InstanceHold for Hold {
    fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec(record)
            .map_err(|e| PlatformError::io("encode the instance record", io::Error::other(e)))?;
        atomic_write(&*self.paths, &self.record_path, &bytes)?;
        self.published.store(true, Ordering::Release);
        Ok(())
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if self.published.load(Ordering::Acquire) {
            let _ = fs::remove_file(&self.record_path);
        }
    }
}

/// A private temporary file beside `destination`, then a rename over it.
fn atomic_write(paths: &dyn Paths, destination: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = destination.parent().ok_or(PlatformError::InvalidInput {
        what: "instance record",
        reason: "the record path has no directory".into(),
    })?;
    let temp = parent.join(format!(
        ".ade-publish-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = paths.create_private_file(&temp)?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| PlatformError::io("write the instance record", e))?;
        drop(file);
        fs::rename(&temp, destination)
            .map_err(|e| PlatformError::io("publish the instance record", e))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

fn read_record(rendezvous: &Rendezvous) -> Result<Option<InstanceRecord>, PlatformError> {
    let file = match File::open(rendezvous.runtime_dir.join(INSTANCE_FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PlatformError::io("open the instance record", e)),
    };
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

fn session_id() -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: this process's id and an output slot.
    let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    (ok != 0).then_some(session)
}

impl WinLifetime {
    /// The record, if the process it names is alive and is that process (pid and creation time).
    fn live(&self, rendezvous: &Rendezvous) -> Result<Option<InstanceRecord>, PlatformError> {
        let Some(record) = read_record(rendezvous)? else {
            return Ok(None);
        };
        let live = live_identity(record.process.pid)
            .map_err(|e| PlatformError::io("check the recorded core", e))?;
        Ok((live.as_ref() == Some(&record.process)).then_some(record))
    }
}

impl CoreLifetime for WinLifetime {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&rendezvous.lock)
            .map_err(|e| PlatformError::io("open the instance lock", e))?;
        self.paths.ensure_private_file(&file)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(PlatformError::AlreadyRunning {
                    pid: self.live(&rendezvous)?.map(|record| record.process.pid),
                    endpoint: rendezvous.endpoint,
                });
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(PlatformError::io("lock the instance", e));
            }
        }
        let hold = Hold {
            _file: file,
            record_path: rendezvous.runtime_dir.join(INSTANCE_FILE),
            paths: self.paths.clone(),
            published: AtomicBool::new(false),
        };
        let record = InstanceRecord {
            process: self.processes.current()?,
            endpoint: rendezvous.endpoint,
            core_version: crate::build_id().into(),
            phase: InstancePhase::Starting,
            session: session_id(),
        };
        hold.write_record(&record)?;
        Ok(InstanceGuard::new(record, Box::new(hold)))
    }

    /// Nothing to tell: no service manager watches the core here yet.
    fn notify_ready(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    /// The stop event and the session window are card W2's; until then nothing asks.
    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(std::future::pending())
    }

    fn install(&self, _core_exe: &Path) -> Result<Installed, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn start(&self, _wait: StartWait) -> Result<Started, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        self.live(&self.paths.rendezvous()?)
    }

    fn stop(&self, _budget: Duration) -> Result<Stopped, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn stop_and_hold(&self, _budget: Duration) -> Result<InstanceGuard, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn status(&self) -> Result<CoreStatus, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }

    fn set_autostart(
        &self,
        _enabled: bool,
        _if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        Err(PlatformError::unsupported(NOT_HERE))
    }
}
