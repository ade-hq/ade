//! The `ade-memory` entry in a launch (homes.md 4.2, 4.3, 2.5): per launch, never in a home.
//!
//! Claude Code gets `--mcp-config <generation_dir>/claude-mcp.json`, Qwen Code gets
//! `mcpServers.ade-memory` in its per-launch defaults file, and a Codex launch gets the variable of
//! the active mode in its environment (the home's `ade-memory` key, which ships with S11-b, passes it
//! on). Antigravity waits for S11-c's recording of the workspace plugin.

use std::{ffi::OsString, io, path::Path};

use ade_memory::{
    entry::{MemoryLaunch, SERVER_NAME, owner_server_names, suppressed_by},
    launcher::install_launcher,
    project::launch_for_project,
};
use serde_json::Value;

use super::claude::LaunchPlan;
use crate::wire::agents::AccountClient;

pub const CLAUDE_MCP_FILE: &str = "claude-mcp.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryAttach {
    Attached,
    /// The home's MCP map already has a server named `ade-memory`; his wins (2.5 "Names").
    LeftOutOwnerName,
    /// A Qwen launch with no defaults file (hooks off or an unsupported version) has nowhere to put
    /// the entry, and ADE does not write the owner's own files instead.
    NoDefaultsFile,
    /// Antigravity: after S11-c.
    NotYet,
    /// The project's memory is off, or was never set up: nothing is attached.
    Off,
}

/// Where a launch's home keeps its own MCP map.
pub struct HomeFacts<'a> {
    pub cwd: &'a Path,
    pub owner_home: &'a Path,
    /// The account's home folder (`CLAUDE_CONFIG_DIR`, `QWEN_HOME`), when it has its own.
    pub account_home: Option<&'a Path>,
}

/// The ordinary role launch's step: read the project's switch and the record of its memory, and
/// attach the entry when memory is on. `data_dir` is ADE's data folder, `forwarder` the core binary
/// the `ade-memory` launcher links to.
pub fn attach_for_project(
    plan: &mut LaunchPlan,
    data_dir: &Path,
    project_id: &str,
    forwarder: &Path,
    home: &HomeFacts<'_>,
    generation_dir: &Path,
) -> io::Result<MemoryAttach> {
    let Some(memory) = launch_for_project(data_dir, project_id) else {
        return Ok(MemoryAttach::Off);
    };
    install_launcher(data_dir, forwarder)?;
    let client = plan.generation.binding.client;
    let names = match client {
        AccountClient::ClaudeCode => owner_server_names(
            &home
                .account_home
                .unwrap_or(home.owner_home)
                .join(".claude.json"),
        ),
        AccountClient::QwenCode => owner_server_names(&super::qwen::home_settings_file(
            home.owner_home,
            home.account_home,
        )),
        _ => Vec::new(),
    };
    let qwen_defaults = (client == AccountClient::QwenCode)
        .then(|| {
            super::qwen::owner_defaults(
                &plan.spec.env,
                home.cwd,
                home.owner_home,
                home.account_home,
            )
        })
        .flatten();
    plan.attach_memory(&memory, &names, generation_dir, qwen_defaults)
}

impl LaunchPlan {
    /// Add the memory entry of a project whose memory is on. `owner_server_names` are the names in
    /// the home's own MCP map (`ade_memory::entry::owner_server_names`).
    ///
    /// `qwen_defaults` is the owner's own Qwen defaults file (an empty object when he has none),
    /// used only for a Qwen launch whose hooks are off: ADE then writes a defaults file of its own
    /// that carries his content and the memory entry and no hooks. `None` when that file cannot be
    /// read, which is left alone.
    pub fn attach_memory(
        &mut self,
        memory: &MemoryLaunch,
        owner_server_names: &[String],
        generation_dir: &Path,
        qwen_defaults: Option<Value>,
    ) -> io::Result<MemoryAttach> {
        if suppressed_by(owner_server_names) {
            return Ok(MemoryAttach::LeftOutOwnerName);
        }
        match self.generation.binding.client {
            AccountClient::ClaudeCode => {
                let path = generation_dir.join(CLAUDE_MCP_FILE);
                let option = [
                    OsString::from("--mcp-config"),
                    path.clone().into_os_string(),
                ];
                // Before the prompt separator, so the prompt stays the last argument.
                let at = self
                    .spec
                    .args
                    .iter()
                    .position(|arg| arg == "--")
                    .unwrap_or(self.spec.args.len());
                for (offset, arg) in option.iter().enumerate() {
                    self.spec.args.insert(at + offset, arg.clone());
                }
                if let Some(recorded) = self.recorded["args"].as_array_mut() {
                    let at = recorded
                        .iter()
                        .position(|arg| arg == "--")
                        .unwrap_or(recorded.len());
                    recorded.insert(at, Value::String(path.to_string_lossy().into_owned()));
                    recorded.insert(at, Value::String("--mcp-config".to_owned()));
                }
                self.files
                    .push((CLAUDE_MCP_FILE.into(), memory.claude_mcp_config()));
                Ok(MemoryAttach::Attached)
            }
            AccountClient::QwenCode => {
                if let Some(settings) = self.settings.as_mut() {
                    // Hooks on: the defaults file is ADE's and carries the entry with the hooks.
                    return Ok(if put_server(settings, memory) {
                        MemoryAttach::Attached
                    } else {
                        MemoryAttach::NoDefaultsFile
                    });
                }
                // Hooks off: a defaults file with the owner's own content and the memory entry,
                // and no hook. The hooks switch and the memory switch are separate.
                let Some(mut defaults) = qwen_defaults else {
                    return Ok(MemoryAttach::NoDefaultsFile);
                };
                if !put_server(&mut defaults, memory) {
                    return Ok(MemoryAttach::NoDefaultsFile);
                }
                let file = super::qwen::SETTINGS_FILE;
                self.files.push((file.into(), defaults));
                self.spec.env.set(
                    "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
                    generation_dir.join(file).as_os_str(),
                );
                if let Some(recorded) = self.recorded["env_names"].as_array_mut() {
                    recorded.push(Value::String("QWEN_CODE_SYSTEM_DEFAULTS_PATH".into()));
                }
                Ok(MemoryAttach::Attached)
            }
            AccountClient::Codex => {
                let mut names = Vec::new();
                for (name, value) in memory.env() {
                    self.spec.env.set(&name, value);
                    names.push(Value::String(name));
                }
                if let Some(recorded) = self.recorded["env_names"].as_array_mut() {
                    recorded.extend(names);
                }
                Ok(MemoryAttach::Attached)
            }
            AccountClient::Antigravity => Ok(MemoryAttach::NotYet),
        }
    }
}

/// `mcpServers.ade-memory` in a settings object. False when the file's shape has no room for it.
fn put_server(settings: &mut Value, memory: &MemoryLaunch) -> bool {
    let Some(root) = settings.as_object_mut() else {
        return false;
    };
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Default::default()));
    let Some(servers) = servers.as_object_mut() else {
        return false;
    };
    servers.insert(SERVER_NAME.to_owned(), memory.qwen_server());
    true
}
