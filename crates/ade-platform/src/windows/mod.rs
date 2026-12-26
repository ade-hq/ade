//! Windows: assembles the platform from the OS cards' modules (contract section 10). Owned by P0;
//! each card replaces only its own files, whose constructors keep the signatures called here.
//! The Task Scheduler template `core-task.xml.in` (W2) sits beside these files.
mod conpty;
pub(crate) mod editors;
mod env;
mod ipc;
mod job;
mod lifetime;
mod machine;
pub(crate) mod message;
mod paths;
mod pipe;
mod pipes;
mod policy;
pub(crate) mod policy_probe;
mod process;
mod pty;
mod run_value;
mod schtasks;
mod secrets;
mod security;
mod session_window;
mod shell;
mod spawn;
mod win;

pub(crate) use paths::flush_file;
pub(crate) use policy::value_exists as policy_value_exists;
pub(crate) use process::{process_children, process_facts, process_program, process_runs};

use std::sync::Arc;

use crate::api::sandbox::NoSandbox;
use crate::{DesktopLink, NativeContext, Paths, Platform, PlatformError, Sandbox};

pub(crate) fn native_paths(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    match ctx.paths_override.clone() {
        Some(paths) => Ok(paths),
        None => paths::paths(ctx),
    }
}

pub(crate) fn native(ctx: Arc<NativeContext>) -> Result<Platform, PlatformError> {
    let processes = process::supervisor(&ctx)?;
    let pty = pty::pty_system(&ctx)?;
    let paths = native_paths(&ctx)?;
    let ipc = ipc::local_ipc(&ctx, &paths, &processes)?;
    let lifetime = lifetime::core_lifetime(&ctx, &paths, &processes)?;
    let shells = shell::shells(&ctx, &paths, &processes)?;
    let secrets = secrets::secret_store(&ctx)?;
    let sandbox: Arc<dyn Sandbox> = Arc::new(NoSandbox {
        reason: "no sandbox on Windows until S9 qualifies one (contract section 7)",
    });
    Ok(Platform {
        machine_load: Arc::new(machine::WinMachineLoad),
        network: Arc::new(crate::api::network::UnsupportedNetwork),
        pty,
        processes,
        ipc,
        lifetime,
        paths,
        shells,
        secrets,
        sandbox,
        desktop: Arc::new(DesktopLink::new(ctx.instance_suffix.as_deref())),
        trace: ctx.trace.clone(),
    })
}
