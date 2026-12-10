//! Bounded stdout capture for the vendor's read-only commands.

use std::{
    io::Read,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use ade_platform::{ExitStatus, LaunchSpec, PipedStdio, Platform, Signal};

pub(super) const STOP_GRACE: Duration = Duration::from_secs(2);

pub(super) fn vendor_output(
    platform: &Platform,
    spec: &LaunchSpec,
    timeout: Duration,
    max_bytes: u64,
) -> Option<(u32, Vec<u8>)> {
    let until = Instant::now() + timeout;
    let mut child = platform
        .processes
        .spawn_piped(
            spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    let output = child.stdout.take();
    let (tx, rx) = mpsc::sync_channel(1);
    if let Some(output) = output {
        thread::spawn(move || {
            let mut data = Vec::new();
            let result = output
                .take(max_bytes + 1)
                .read_to_end(&mut data)
                .map(|_| data);
            let _ = tx.send(result);
        });
    }
    let status = child
        .tree
        .wait(until.saturating_duration_since(Instant::now()));
    let bytes = rx.recv_timeout(until.saturating_duration_since(Instant::now()));
    let _ = child.tree.stop(Signal::Terminate, STOP_GRACE);
    let status = match status.ok()?? {
        ExitStatus::UnixCode { code } => u32::from(code),
        ExitStatus::WindowsCode { code } => code,
        _ => return None,
    };
    let bytes = bytes.ok()?.ok()?;
    (bytes.len() as u64 <= max_bytes).then_some((status, bytes))
}
