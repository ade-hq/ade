//! Linux: assembles the platform from the OS cards' modules (contract section 10). Owned by P0;
//! each card replaces only its own files, whose constructors keep the signatures called here.
//! The systemd unit template `ade-core.service.in` (L2) sits beside these files.
mod cgroup;
mod ipc;
mod lifetime;
mod machine;
mod paths;
mod pidfd;
mod process;
mod pty;
mod sandbox;
mod secrets;
mod shell;

use std::sync::Arc;

use crate::{DesktopLink, NativeContext, Paths, Platform, PlatformError};

pub(crate) use machine::{card_memory, covering_mount, gpu_devices, inference_memory, rocm_host};
pub(crate) use paths::{exchange_entries, repair_private_file};
pub(crate) use process::{
    process_children, process_facts, process_program, process_runs, processes_in,
};
pub(crate) use shell::recorded_home;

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
    let sandbox = sandbox::sandbox(&ctx)?;
    Ok(Platform {
        machine_load: Arc::new(machine::LinuxMachineLoad),
        network: Arc::new(crate::unix::network::UnixNetwork),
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
