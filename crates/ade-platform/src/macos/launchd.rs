//! The bundled LaunchAgent and its launchctl service target (contract 3.3).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::{Autostart, PlatformError};

const LABEL: &str = "io.github.dxvsi.ade.core";
const PLIST: &str = "io.github.dxvsi.ade.core.plist";
const CONTROL_BOUND: Duration = Duration::from_secs(2);
const SERVICE: &str = "macOS LaunchAgent";

/// PROBE ADE-630 and ADE-668, not for main: what SMAppService itself answers.
fn probe(line: &str) {
    use std::io::Write;
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let log = Path::new(&home).join("Library/Logs/ADE/smappservice.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log);
    if let Ok(mut file) = file {
        drop(writeln!(file, "core {}: {line}", std::process::id()));
    }
}

pub(super) struct Agent {
    uid: u32,
    isolated: bool,
}

impl Agent {
    pub(super) fn new(uid: u32, isolated: bool) -> Self {
        Self { uid, isolated }
    }

    fn available(&self) -> bool {
        if self.isolated {
            return false;
        }
        crate::own_exe().is_ok_and(bundled_plist)
    }

    pub(super) fn autostart(&self) -> Autostart {
        if self.isolated {
            return Autostart::Off;
        }
        if !self.available() {
            probe("the plist is not found beside the program");
            return Autostart::Unavailable {
                reason: "the executable is outside the app bundle".into(),
            };
        }
        let name = NSString::from_str(PLIST);
        // SAFETY: The current bundle has the named agent plist in Contents/Library/LaunchAgents.
        let state = unsafe { SMAppService::agentServiceWithPlistName(&name).status() };
        probe(&format!("read, status {}", state.0));
        status(state)
    }

    pub(super) fn set_registered(&self, enabled: bool) -> Result<Autostart, PlatformError> {
        if !self.available() {
            return if enabled {
                Err(PlatformError::unsupported(
                    "LaunchAgent registration outside the app bundle",
                ))
            } else {
                Ok(Autostart::Off)
            };
        }

        let name = NSString::from_str(PLIST);
        // SAFETY: The current bundle has the named plist. SMAppService checks registration
        // permission itself. We keep the Objective-C objects within this synchronous call.
        let (result, state) = unsafe {
            let agent = SMAppService::agentServiceWithPlistName(&name);
            let before = agent.status();
            let result = if enabled {
                agent.registerAndReturnError()
            } else {
                agent.unregisterAndReturnError()
            };
            let after = agent.status();
            let answer = match &result {
                Ok(()) => "no error".to_owned(),
                Err(error) => format!(
                    "error {} {}: {}",
                    error.domain(),
                    error.code(),
                    error.localizedDescription()
                ),
            };
            probe(&format!(
                "switch to {enabled}, status {} before, {} after, {answer}",
                before.0, after.0
            ));
            (result, status(after))
        };
        if matches!(
            (&state, enabled),
            (Autostart::On | Autostart::NeedsUserApproval, true) | (Autostart::Off, false)
        ) {
            return Ok(state);
        }
        match result {
            Ok(()) => Ok(state),
            Err(error) => Err(PlatformError::Conflict {
                what: SERVICE,
                reason: format!(
                    "registration change refused (SMAppService code {})",
                    error.code()
                ),
            }),
        }
    }

    pub(super) fn kickstart(&self, bound: Duration) -> Result<(), PlatformError> {
        self.control(&["kickstart"], bound).map(drop)
    }

    pub(super) fn pid(&self, bound: Duration) -> Result<Option<u32>, PlatformError> {
        let output = self.control(&["print"], bound)?;
        // The report is diagnostic output. Use it only for status and to
        // refuse an unregister operation when we cannot establish the state.
        if let Some(value) = output
            .lines()
            .find_map(|line| line.strip_prefix("\tpid = "))
        {
            if let Ok(pid) = value.parse::<u32>()
                && pid != 0
            {
                return Ok(Some(pid));
            }
        } else if output.lines().any(|line| line == "\tstate = not running") {
            return Ok(None);
        }
        Err(PlatformError::Conflict {
            what: SERVICE,
            reason: "launchctl did not report a recognized running state".into(),
        })
    }

    fn control(&self, args: &[&str], bound: Duration) -> Result<String, PlatformError> {
        let bound = bound.min(CONTROL_BOUND);
        let deadline = Instant::now() + bound;
        let target = format!("gui/{}/{LABEL}", self.uid);
        let mut child = Command::new("/bin/launchctl")
            .args(args)
            .arg(target)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| PlatformError::io("start launchctl", e))?;
        loop {
            match child.try_wait() {
                Ok(Some(exit)) if exit.success() => break,
                Ok(Some(exit)) => {
                    return Err(PlatformError::Conflict {
                        what: SERVICE,
                        reason: format!("launchctl {} refused the service ({exit})", args[0]),
                    });
                }
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(10)),
                    );
                }
                result => {
                    let _ = child.kill();
                    thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return Err(match result {
                        Err(error) => PlatformError::io("wait for launchctl", error),
                        Ok(_) => PlatformError::Timeout {
                            what: "launchctl",
                            after: bound,
                        },
                    });
                }
            }
        }
        // launchctl has exited. Read only the small report of this one job.
        let mut output = String::new();
        if let Some(pipe) = child.stdout.take() {
            pipe.take(16 * 1024)
                .read_to_string(&mut output)
                .map_err(|e| PlatformError::io("read launchctl result", e))?;
        }
        Ok(output)
    }
}

fn bundled_plist(exe: &Path) -> bool {
    let Some(contents) = exe.parent().and_then(Path::parent) else {
        return false;
    };
    contents.file_name().is_some_and(|name| name == "Contents")
        && contents
            .parent()
            .and_then(Path::extension)
            .is_some_and(|ext| ext == "app")
        && contents.join("Library/LaunchAgents").join(PLIST).is_file()
}

fn status(state: SMAppServiceStatus) -> Autostart {
    match state {
        SMAppServiceStatus::Enabled => Autostart::On,
        SMAppServiceStatus::RequiresApproval => Autostart::NeedsUserApproval,
        SMAppServiceStatus::NotRegistered => Autostart::Off,
        SMAppServiceStatus::NotFound => Autostart::Unavailable {
            reason: "the bundled LaunchAgent was not found by SMAppService".into(),
        },
        _ => Autostart::Unavailable {
            reason: "SMAppService returned an unknown registration state".into(),
        },
    }
}
