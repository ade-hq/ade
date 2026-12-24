//! Bounded stdout capture for the vendor's read-only commands. A command that can renew a sign-in
//! is never run by it: at the bound it stops the client (`whole_run.rs`).

use std::{
    io::Read,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{ExitStatus, LaunchSpec, PipedStdio, Platform, Signal};

pub(crate) const STOP_GRACE: Duration = Duration::from_secs(2);

pub(super) fn vendor_output(
    platform: &Platform,
    spec: &LaunchSpec,
    timeout: Duration,
    max_bytes: u64,
) -> Option<(u32, Vec<u8>)> {
    let (code, bytes) = capture_vendor_output(platform, spec, timeout, max_bytes)?;
    Some((code?, bytes))
}

// None means spawn failed. A launched process can have no usable exit code
// when it is interrupted or stdout could not be fully captured within bounds.
pub(crate) fn capture_vendor_output(
    platform: &Platform,
    spec: &LaunchSpec,
    timeout: Duration,
    max_bytes: u64,
) -> Option<(Option<u32>, Vec<u8>)> {
    let until = Instant::now() + timeout;
    let spec = crate::clients::start::expand(platform, spec).ok()?;
    let mut child = platform
        .processes
        .spawn_piped(
            &spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    let Some(output) = child.stdout.take() else {
        let _ = child.tree.stop(Signal::Terminate, STOP_GRACE);
        return Some((None, Vec::new()));
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let data = Arc::new(Mutex::new(Vec::new()));
    let reader_data = Arc::clone(&data);
    thread::spawn(move || {
        let mut output = output.take(max_bytes + 1);
        let mut buffer = [0; 8192];
        let complete = loop {
            match output.read(&mut buffer) {
                Ok(0) => break true,
                Ok(count) => reader_data
                    .lock()
                    .expect("vendor output poisoned")
                    .extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break false,
            }
        };
        let _ = tx.send(complete);
    });
    let status = child
        .tree
        .wait(until.saturating_duration_since(Instant::now()));
    let complete = rx
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .unwrap_or(false);
    let _ = child.tree.stop(Signal::Terminate, STOP_GRACE);
    let bytes = std::mem::take(&mut *data.lock().expect("vendor output poisoned"));
    let code = match status.ok().flatten() {
        Some(ExitStatus::UnixCode { code }) => Some(u32::from(code)),
        Some(ExitStatus::WindowsCode { code }) => Some(code),
        _ => None,
    };
    let code = code.filter(|_| complete && bytes.len() as u64 <= max_bytes);
    Some((code, bytes))
}
