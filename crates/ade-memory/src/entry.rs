//! The `ade-memory` entry of one launch, per client (homes.md 4.2, 4.3).
//!
//! The server name is always `ade-memory`, so it never collides with a `basic-memory` server the
//! owner has; his own server is neither read nor changed, and agents get no prompt about memory.
//! The values are a path and a name, not secrets.

use std::{
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use serde_json::{Value, json};

use crate::{
    bundled::ModelNetwork,
    launcher::{BUNDLED_DIR_VAR, MODEL_NETWORK_VAR, OWNER_PROJECT_VAR},
};

pub const SERVER_NAME: &str = "ade-memory";

/// The most of a client's own JSON file read for server names (Claude Code's `.claude.json` also
/// holds history).
const MAX_NAMES_FILE: u64 = 32 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Option A: the named project of his Basic Memory.
    Owner { project: String },
    /// Option B: ADE's workspace folder.
    Bundled { dir: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryLaunch {
    pub mode: Mode,
    /// `<data>/bin/ade-memory`.
    pub launcher: PathBuf,
    /// Option B: the owner's choice about fetching the model, carried to the launcher.
    pub model_network: ModelNetwork,
}

impl MemoryLaunch {
    /// The variable of the active mode, and only that one. Codex passes a server the variables its
    /// entry names (`env_vars`), so these also go into a Codex launch's environment for a project
    /// with memory on.
    pub fn env(&self) -> Vec<(String, String)> {
        match &self.mode {
            Mode::Owner { project } => vec![(OWNER_PROJECT_VAR.to_owned(), project.clone())],
            Mode::Bundled { dir } => {
                vec![
                    (
                        BUNDLED_DIR_VAR.to_owned(),
                        dir.to_string_lossy().into_owned(),
                    ),
                    (
                        MODEL_NETWORK_VAR.to_owned(),
                        self.model_network.as_str().to_owned(),
                    ),
                ]
            }
        }
    }

    fn server(&self) -> Value {
        let env: serde_json::Map<String, Value> = self
            .env()
            .into_iter()
            .map(|(name, value)| (name, Value::String(value)))
            .collect();
        json!({
            "command": self.launcher.to_string_lossy(),
            "args": [],
            "env": env,
        })
    }

    /// Claude Code: the file passed with `--mcp-config <generation_dir>/claude-mcp.json`.
    pub fn claude_mcp_config(&self) -> Value {
        json!({"mcpServers": {SERVER_NAME: self.server()}})
    }

    /// Qwen Code: the value of `mcpServers.ade-memory` in the per-launch defaults file.
    pub fn qwen_server(&self) -> Value {
        self.server()
    }
}

/// 2.5 "Names": the owner's server wins over an ADE server of the same name, so ADE leaves its
/// entry out when the home's MCP map already has `ade-memory`. A `basic-memory` server of his
/// does not collide and stays.
pub fn suppressed_by(owner_server_names: &[String]) -> bool {
    owner_server_names.iter().any(|name| name == SERVER_NAME)
}

/// The names under `mcpServers` of a client's JSON file (Claude Code's `.claude.json`, Qwen Code's
/// `settings.json`), and nothing else of it. A missing or unreadable file has no names.
pub fn owner_server_names(file: &Path) -> Vec<String> {
    let mut bytes = Vec::new();
    let Ok(open) = File::open(file) else {
        return Vec::new();
    };
    if open
        .take(MAX_NAMES_FILE + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_NAMES_FILE
    {
        return Vec::new();
    }
    serde_json::from_slice::<Names>(&bytes)
        .map(|names| names.0)
        .unwrap_or_default()
}

struct Names(Vec<String>);

impl<'de> Deserialize<'de> for Names {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Top;
        impl<'de> Visitor<'de> for Top {
            type Value = Names;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Names, A::Error> {
                let mut names = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if key == "mcpServers" {
                        names = map.next_value::<Keys>()?.0;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Names(names))
            }
        }
        deserializer.deserialize_map(Top)
    }
}

struct Keys(Vec<String>);

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Keys;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map")
            }
            fn visit_unit<E>(self) -> Result<Keys, E> {
                Ok(Keys(Vec::new()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    map.next_value::<IgnoredAny>()?;
                    keys.push(key);
                }
                Ok(Keys(keys))
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_carry_only_the_active_modes_variable() {
        let owner = MemoryLaunch {
            mode: Mode::Owner {
                project: "ade-shop".into(),
            },
            launcher: PathBuf::from("/d/bin/ade-memory"),
            model_network: ModelNetwork::default(),
        };
        let config = owner.claude_mcp_config();
        let entry = &config["mcpServers"]["ade-memory"];
        assert_eq!(entry["command"], "/d/bin/ade-memory");
        assert_eq!(entry["args"], json!([]));
        assert_eq!(entry["env"], json!({"ADE_MEMORY_PROJECT": "ade-shop"}));
        let bundled = MemoryLaunch {
            mode: Mode::Bundled {
                dir: PathBuf::from("/d/memory/p1"),
            },
            launcher: PathBuf::from("/d/bin/ade-memory"),
            model_network: ModelNetwork::Never,
        };
        assert_eq!(
            bundled.qwen_server()["env"],
            json!({"ADE_MEMORY_DIR": "/d/memory/p1", "ADE_MEMORY_MODEL_NETWORK": "never"})
        );
        assert_eq!(config["mcpServers"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn only_his_own_ade_memory_name_suppresses_the_entry() {
        assert!(!suppressed_by(&["basic-memory".into()]));
        assert!(suppressed_by(&["x".into(), "ade-memory".into()]));
    }
}
