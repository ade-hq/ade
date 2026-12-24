//! macOS: assembles the platform from the OS cards' modules (contract section 10). Owned by P0;
//! each card replaces only its own files, whose constructors keep the signatures called here.
//!
mod full_screen;
pub use full_screen::on_full_screen;
mod identity;
mod ipc;
mod kqueue;
mod launchd;
mod libproc;
pub(crate) use libproc::{
    is_same_file, process_children, process_facts, process_program, process_runs,
};
mod lifetime;
pub(crate) mod locale;
mod machine;
#[cfg(feature = "window")]
pub(crate) mod message;
pub(crate) mod notices;
mod paths;
pub(crate) use paths::path_for_file;
mod process;
mod pty;
mod quit;
pub use quit::on_quit_request;
mod secrets;
mod shell;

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
        reason: "no sandbox on macOS until S9 qualifies one (contract section 7)",
    });
    Ok(Platform {
        machine_load: Arc::new(machine::MacMachineLoad::default()),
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
