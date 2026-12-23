//! The core's own program, as the agents it starts run it: their hooks name its path.
//!
//! A package update puts another file at that path while this core runs on. The new file is the
//! better forwarder as long as its reports reach this core, so its build does not matter, only the
//! protocol it speaks (adapters.md 3). The core asks it when it starts an agent: it runs the new
//! file's forwarder with a test report, over the same endpoint the agent's hooks will use. A file
//! that has passed is not asked again: a move or a handover asks before it stops the agent, and
//! the start after the stop must not depend on a second answer in time.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use ade_platform::without_console;
use serde_json::json;
use uuid::Uuid;

use crate::{
    ipc::{error, internal},
    pty::lifecycle::terminal_environment,
    supervisor::Service,
    wire::common::{Error, ErrorCode},
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

/// The forwarder itself gives up after `FORWARD_BOUND`; this ends a program that is none.
const TEST_BOUND: Duration = Duration::from_secs(5);

/// The path an agent's hooks name. Fails when the file there was replaced by one whose reports do
/// not reach this core: the agent would work unseen until the core restarts.
///
/// The caller does not hold the store's lock.
pub(crate) fn forwarder(service: &Service) -> Result<PathBuf> {
    let own = ade_platform::own_exe().map_err(|_| internal())?;
    if ade_platform::own_exe_replaced() && !serves(service, own)? {
        service.trace("forwarder.replaced_incompatible");
        return Err(error(
            ErrorCode::Unavailable,
            "The updated program cannot report to the running core. Restart the core.",
            true,
            json!({"reason": "core_replaced"}),
        ));
    }
    Ok(own.to_owned())
}

/// Whether the file at `program` can report here, from its last answer if it is still that file.
fn serves(service: &Service, program: &Path) -> Result<bool> {
    // Read before the test: a file that lands during it is another one to the next start.
    let file = ade_platform::file_identity(program);
    let serving = &service.adapter_reports.serving;
    if file.is_some() && *serving.lock().expect("serving file poisoned") == file {
        return Ok(true);
    }
    service.trace("forwarder.replaced_asked");
    let delivered = delivers(service, program)?;
    if delivered {
        *serving.lock().expect("serving file poisoned") = file;
    }
    Ok(delivered)
}

/// Whether a report that `program` forwards arrives here.
fn delivers(service: &Service, program: &Path) -> Result<bool> {
    let mut env = terminal_environment(service)?;
    #[cfg(feature = "test-loopback")]
    super::set_test_hook_endpoint(service, &mut env);
    let id = Uuid::now_v7().to_string();
    env.set("ADE_TERMINAL_ID", &id);
    env.set("ADE_GENERATION", "1");
    let mut command = Command::new(program);
    command
        .args(["--ade-hook", "claude_hook", "Stop"])
        .env_clear()
        .envs(env.iter())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    service.adapter_reports.await_test(&id);
    if let Ok(mut child) = without_console(&mut command).spawn() {
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(b"{}");
        }
        // The forwarder ends after the core has handled its report.
        let deadline = Instant::now() + TEST_BOUND;
        while matches!(child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(!service.adapter_reports.end_test(&id))
}
