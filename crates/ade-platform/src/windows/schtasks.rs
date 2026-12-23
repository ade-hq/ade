//! The user's Task Scheduler through `schtasks.exe` (contract 3.3). Only its exit code and ASCII
//! tags are read: its messages are in the system's language, and any failure exits 1.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::spawn;
use crate::PlatformError;
use crate::portable::core_task::RegisteredTask;

/// A loaded machine answers well within this; only a hung Task Scheduler service reaches it.
pub(super) const BOUND: Duration = Duration::from_secs(10);
const OUTPUT_MAX: u64 = 256 * 1024;

pub(super) struct Schtasks {
    pub(super) program: PathBuf,
    /// The task's path in the Task Scheduler library.
    pub(super) task: String,
}

impl Schtasks {
    pub(super) fn new(task: String) -> io::Result<Schtasks> {
        Ok(Schtasks {
            program: OsString::from_wide(&spawn::system_file("schtasks.exe")?).into(),
            task,
        })
    }

    /// None when the task does not exist or cannot be read: the exit code does not tell them apart.
    pub(super) fn query(&self) -> Result<Option<RegisteredTask>, PlatformError> {
        let output = self.call("/query", &["/xml".as_ref()], BOUND)?;
        Ok(output.map(|output| RegisteredTask::read(&output)))
    }

    /// Registers the task from `xml`, over one of the same name. False when Windows refuses.
    pub(super) fn create(&self, xml: &Path) -> Result<bool, PlatformError> {
        let args = ["/xml".as_ref(), xml.as_os_str(), "/f".as_ref()];
        Ok(self.call("/create", &args, BOUND)?.is_some())
    }

    /// Asks for one run and does not wait for it. False when there is no task to run.
    pub(super) fn run(&self, bound: Duration) -> Result<bool, PlatformError> {
        Ok(self.call("/run", &[], bound)?.is_some())
    }

    pub(super) fn delete(&self) -> Result<bool, PlatformError> {
        Ok(self.call("/delete", &["/f".as_ref()], BOUND)?.is_some())
    }

    /// The output of a call that succeeded; None when it failed or `schtasks.exe` may not run,
    /// which a policy can forbid.
    fn call(
        &self,
        verb: &str,
        args: &[&OsStr],
        bound: Duration,
    ) -> Result<Option<Vec<u8>>, PlatformError> {
        let mut command = Command::new(&self.program);
        command
            .arg(verb)
            .arg("/tn")
            .arg(&self.task)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let spawned = {
            let _lock = spawn::spawn_lock();
            command.spawn()
        };
        let mut child = match spawned {
            Ok(child) => child,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(PlatformError::io("start schtasks", e)),
        };
        // Read while it runs: a task's text can be longer than the pipe holds.
        let reader = child.stdout.take().map(|pipe| {
            thread::spawn(move || {
                let mut output = Vec::new();
                pipe.take(OUTPUT_MAX)
                    .read_to_end(&mut output)
                    .map(|_| output)
            })
        });
        let succeeded = wait(&mut child, bound)?;
        let output = match reader.map(thread::JoinHandle::join) {
            Some(Ok(output)) => output.map_err(|e| PlatformError::io("read schtasks", e))?,
            _ => Vec::new(),
        };
        Ok(succeeded.then_some(output))
    }
}

fn wait(child: &mut Child, bound: Duration) -> Result<bool, PlatformError> {
    let deadline = Instant::now() + bound;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::Timeout {
                    what: "schtasks",
                    after: bound,
                });
            }
            Err(e) => return Err(PlatformError::io("wait for schtasks", e)),
        }
    }
}
