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
use serde_json::{Map, Value, json};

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
    let names = owner_names(plan.generation.binding.client, home);
    let qwen_defaults = qwen_owner_defaults(plan, home);
    plan.attach_memory(&memory, &names, generation_dir, qwen_defaults)
}

/// The names in the home's own MCP map, for the name rule of 2.5: the owner's server wins.
pub(super) fn owner_names(client: AccountClient, home: &HomeFacts<'_>) -> Vec<String> {
    match client {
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
    }
}

/// The owner's own Qwen defaults file, for a launch whose hooks are off (see `attach_memory`).
pub(super) fn qwen_owner_defaults(plan: &LaunchPlan, home: &HomeFacts<'_>) -> Option<Value> {
    (plan.generation.binding.client == AccountClient::QwenCode)
        .then(|| {
            super::qwen::owner_defaults(
                &plan.spec.env,
                home.cwd,
                home.owner_home,
                home.account_home,
            )
        })
        .flatten()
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
                self.claude_servers(generation_dir)
                    .insert(SERVER_NAME.to_owned(), memory.qwen_server());
                Ok(MemoryAttach::Attached)
            }
            AccountClient::QwenCode => {
                let Some(servers) = self.qwen_servers(generation_dir, qwen_defaults) else {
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

impl LaunchPlan {
    /// The `mcpServers` map of the launch's one Claude Code file, `claude-mcp.json` of the
    /// generation directory. The first caller adds the file and its `--mcp-config` option (before
    /// the prompt separator, so the prompt stays the last argument); later callers add to the same
    /// file. ADE writes no second file.
    pub(super) fn claude_servers(&mut self, generation_dir: &Path) -> &mut Map<String, Value> {
        let index = match self
            .files
            .iter()
            .position(|(name, _)| name == Path::new(CLAUDE_MCP_FILE))
        {
            Some(index) => index,
            None => {
                let path = generation_dir.join(CLAUDE_MCP_FILE);
                let at = self
                    .spec
                    .args
                    .iter()
                    .position(|arg| arg == "--")
                    .unwrap_or(self.spec.args.len());
                self.spec.args.insert(at, path.clone().into_os_string());
                self.spec.args.insert(at, OsString::from("--mcp-config"));
                if let Some(recorded) = self.recorded["args"].as_array_mut() {
                    let at = recorded
                        .iter()
                        .position(|arg| arg == "--")
                        .unwrap_or(recorded.len());
                    recorded.insert(at, Value::String(path.to_string_lossy().into_owned()));
                    recorded.insert(at, Value::String("--mcp-config".to_owned()));
                }
                self.files
                    .push((CLAUDE_MCP_FILE.into(), json!({"mcpServers": {}})));
                self.files.len() - 1
            }
        };
        let root = self.files[index].1.as_object_mut();
        // The file is ADE's own and always has this shape.
        let servers = root
            .and_then(|root| root.get_mut("mcpServers"))
            .and_then(Value::as_object_mut);
        servers.expect("claude-mcp.json is ADE's own file with an mcpServers map")
    }

    /// The `mcpServers` map of the launch's Qwen Code defaults file, or `None` when there is
    /// nowhere to put it (hooks off or an unsupported version, and the owner's own defaults file
    /// cannot be carried). With hooks on the file is ADE's `settings` with the hooks; with hooks
    /// off it is a file of the generation directory that carries the owner's own content and no
    /// hook, made by the first caller and used by the later ones. `owner_defaults` is the owner's
    /// own defaults file (an empty object when he has none).
    pub(super) fn qwen_servers(
        &mut self,
        generation_dir: &Path,
        owner_defaults: Option<Value>,
    ) -> Option<&mut Map<String, Value>> {
        let file = super::qwen::SETTINGS_FILE;
        let target = if self.settings.is_some() {
            self.settings.as_mut()
        } else if self.files.iter().any(|(name, _)| name == Path::new(file)) {
            self.files
                .iter_mut()
                .find(|(name, _)| name == Path::new(file))
                .map(|(_, value)| value)
        } else {
            let defaults = owner_defaults.filter(has_room_for_servers)?;
            self.files.push((file.into(), defaults));
            self.spec.env.set(
                "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
                generation_dir.join(file).as_os_str(),
            );
            if let Some(recorded) = self.recorded["env_names"].as_array_mut() {
                recorded.push(Value::String("QWEN_CODE_SYSTEM_DEFAULTS_PATH".into()));
            }
            self.files.last_mut().map(|(_, value)| value)
        }?;
        if !has_room_for_servers(target) {
            return None;
        }
        target
            .as_object_mut()?
            .entry("mcpServers")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
    }
}

/// A settings object whose `mcpServers`, when it has one, is a map.
fn has_room_for_servers(settings: &Value) -> bool {
    settings
        .as_object()
        .is_some_and(|root| root.get("mcpServers").is_none_or(Value::is_object))
}
