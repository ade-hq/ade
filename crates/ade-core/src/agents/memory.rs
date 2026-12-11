//! The `ade-memory` entry in a launch (homes.md 4.2, 4.3, 2.5): per launch, never in a home.
//!
//! Claude Code gets `--mcp-config <generation_dir>/claude-mcp.json`, Qwen Code gets
//! `mcpServers.ade-memory` in its per-launch defaults file, and a Codex launch gets the variable of
//! the active mode in its environment (the home's `ade-memory` key, which ships with S11-b, passes it
//! on). Antigravity waits for S11-c's recording of the workspace plugin.

use std::{ffi::OsString, io, path::Path};

use ade_memory::entry::{MemoryLaunch, SERVER_NAME, suppressed_by};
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
}

impl LaunchPlan {
    /// Add the memory entry of a project whose memory is on. `owner_server_names` are the names in
    /// the home's own MCP map (`ade_memory::entry::owner_server_names`).
    pub fn attach_memory(
        &mut self,
        memory: &MemoryLaunch,
        owner_server_names: &[String],
        generation_dir: &Path,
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
                let Some(settings) = self.settings.as_mut() else {
                    return Ok(MemoryAttach::NoDefaultsFile);
                };
                let Some(root) = settings.as_object_mut() else {
                    return Ok(MemoryAttach::NoDefaultsFile);
                };
                let servers = root
                    .entry("mcpServers")
                    .or_insert_with(|| Value::Object(Default::default()));
                let Some(servers) = servers.as_object_mut() else {
                    return Ok(MemoryAttach::NoDefaultsFile);
                };
                servers.insert(SERVER_NAME.to_owned(), memory.qwen_server());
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
