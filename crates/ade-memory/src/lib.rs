//! Project memory on Basic Memory (homes.md section 4, card S11-d).
//!
//! - `config`, `detect`: what is installed on the owner's machine, read without running anything.
//! - `owner`: option A, memory on his installation, after his consent to one plan.
//! - `bundled`: option B, ADE's own pinned runtime and per-project workspaces.
//! - `launcher`: the `ade-memory` program every memory entry runs.
//! - `entry`, `project`: the per-client entries of a launch and the project's switch and record.
//!
//! The crate never writes into the owner's Basic Memory itself. The one write that reaches it is
//! `owner::enable`, which runs his own program after consent.

pub mod bmdb;
pub mod bundled;
pub mod config;
pub mod detect;
pub mod entry;
pub mod launcher;
pub mod owner;
pub mod process;
pub mod project;

use std::ffi::OsStr;

use ade_platform::{HostOs, host_os};

use config::EnvMap;

/// `env` without any `BASIC_MEMORY_*` variable. Names compare case-insensitively on Windows only.
pub fn without_basic_memory(env: &EnvMap) -> EnvMap {
    env.iter()
        .filter(|(name, _)| !is_basic_memory_variable(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn is_basic_memory_variable(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    if host_os() == HostOs::Windows {
        name.to_ascii_uppercase().starts_with("BASIC_MEMORY_")
    } else {
        name.starts_with("BASIC_MEMORY_")
    }
}
