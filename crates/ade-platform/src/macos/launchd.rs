//! The bundled LaunchAgent and its launchctl service target (contract 3.3).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::portable::launchctl::{Job, job};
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
        match job(&output) {
            Some(Job::Runs(pid)) => Ok(Some(pid)),
            Some(Job::HasNoProcess) => Ok(None),
            None => Err(PlatformError::Conflict {
                what: SERVICE,
                reason: "launchctl did not report a recognized running state".into(),
            }),
        }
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

/// The switch for an agent whose plist is in the bundle. macOS says `NotFound` until it has seen
/// the agent once, so for such an agent that is off (ADE-668).
fn status(state: SMAppServiceStatus) -> Autostart {
    match state {
        SMAppServiceStatus::Enabled => Autostart::On,
        SMAppServiceStatus::RequiresApproval => Autostart::NeedsUserApproval,
        SMAppServiceStatus::NotRegistered | SMAppServiceStatus::NotFound => Autostart::Off,
        _ => Autostart::Unavailable {
            reason: "SMAppService returned an unknown registration state".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_macos_has_not_seen_yet_is_off() {
        assert_eq!(status(SMAppServiceStatus::NotFound), Autostart::Off);
        assert_eq!(status(SMAppServiceStatus::NotRegistered), Autostart::Off);
        assert_eq!(status(SMAppServiceStatus::Enabled), Autostart::On);
    }

    #[test]
    fn outside_the_bundle_start_at_login_is_unavailable() {
        // This test binary is in no bundle, so SMAppService is not asked.
        let state = Agent::new(0, false).autostart();
        assert!(matches!(state, Autostart::Unavailable { .. }), "{state:?}");
    }
}
