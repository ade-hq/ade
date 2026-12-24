//! Whether a client started «as the client» asks the person before it acts (adapters.md 2.1.3).
//! The answer comes from the client's own settings for one account and folder, by the vendor's
//! documentation and source of the version named at each rule. What those do not settle is
//! `Unknown`. Nothing else that the settings say leaves this module.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, HostOs, host_os};
use serde_json::Value;

use super::{
    checkout::main_checkout,
    claude::{self, Layer, version_at_least},
    folder_trust::same_folder,
    qwen,
};
use crate::{
    accounts::{billing_route::project_ancestors, model_catalog::codex::system_layers},
    wire::agents::{
        AccountClient,
        ClientPrompts::{self, Asks, DoesNotAsk, Reviews, Unknown},
    },
};

/// One start as the client's settings see it.
pub(crate) struct Start<'a> {
    /// The settings folder of the account.
    pub home: &'a Path,
    pub cwd: &'a Path,
    pub env: &'a Environment,
    /// The installed client. Asked only where the answer needs it: what a client does with nothing
    /// set changed between versions.
    pub version: &'a dyn Fn() -> Option<String>,
    /// Claude Code runs without its own screen and ADE shows its questions.
    pub managed: bool,
}

impl Start<'_> {
    fn since(&self, version: (u32, u32, u32)) -> bool {
        (self.version)().is_some_and(|installed| version_at_least(&installed, version))
    }
}

pub(crate) fn answer(client: AccountClient, start: &Start<'_>) -> ClientPrompts {
    match client {
        AccountClient::ClaudeCode => claude::settings_layers(start.home, start.cwd, start.env)
            .map_or(Unknown, |layers| claude_code(&layers, start)),
        AccountClient::Codex => codex(start).unwrap_or(Unknown),
        AccountClient::QwenCode => qwen_code(start).unwrap_or(Unknown),
        // Not verified at the source.
        AccountClient::Antigravity | AccountClient::OpenCode2 => Unknown,
    }
}

/// Claude Code 2.1.357: "Which mode a session starts in", `permissions.defaultMode`,
/// `disableAutoMode` and `permissions.denyInsteadOfPrompting` of its settings reference.
fn claude_code(layers: &[Layer], start: &Start<'_>) -> ClientPrompts {
    // A program of the company's that can replace every policy.
    if layers
        .iter()
        .any(|layer| set(&layer.settings["policyHelper"]))
    {
        return Unknown;
    }
    let mode = layers
        .iter()
        .find(|layer| set(&layer.settings["permissions"]["defaultMode"]));
    let project = mode.is_some_and(|layer| layer.project);
    let mode = mode.map(|layer| layer.settings["permissions"]["defaultMode"].as_str());
    let answer = match mode {
        Some(Some("default" | "manual" | "acceptEdits" | "plan")) => Asks,
        Some(Some("dontAsk")) => DoesNotAsk,
        // From a project these two have no effect since 2.1.257, and what then applies beside a
        // mode of the person's own is not documented.
        Some(Some("bypassPermissions" | "auto")) if project => Unknown,
        Some(Some("bypassPermissions")) => {
            if layers
                .iter()
                .any(|layer| claude::forbids_bypass(&layer.settings))
            {
                Unknown
            } else {
                DoesNotAsk
            }
        }
        Some(Some("auto")) | None if without_auto(layers) => Asks,
        Some(Some("auto")) => Reviews,
        // Without its own screen it starts in the asking mode (2.1.302).
        None if start.managed && start.since((2, 1, 302)) => Asks,
        // Before that it depends on the plan of the account.
        None if !start.managed && start.since((2, 1, 283)) => Reviews,
        None | Some(_) => Unknown,
    };
    // It refuses what it would have asked about. A project cannot set it.
    let refuses = layers.iter().any(|layer| {
        !layer.project && layer.settings["permissions"]["denyInsteadOfPrompting"] == true
    });
    match answer {
        Asks | Reviews if refuses && start.since((2, 1, 319)) => DoesNotAsk,
        Asks | Reviews if refuses => Unknown,
        answer => answer,
    }
}

fn without_auto(layers: &[Layer]) -> bool {
    const KEY: &str = "disableAutoMode";
    layers.iter().any(|layer| {
        layer.settings[KEY] == "disable" || layer.settings["permissions"][KEY] == "disable"
    })
}

fn set(value: &Value) -> bool {
    !value.is_null()
}

/// Codex rust-v0.180.0: `core/src/config/mod.rs` and `core/src/exec_policy.rs`. `None`: unknown.
fn codex(start: &Start<'_>) -> Option<ClientPrompts> {
    const DECIDING: &[&str] = &[
        "approval_policy",
        "approvals_reviewer",
        "default_permissions",
        "sandbox_mode",
    ];
    /// These change which file decides, or whether Codex reviews its own questions.
    const TURNING: &[&str] = &[
        "include",
        "model_provider",
        "model_providers",
        "openai_base_url",
        "profile",
        "project_root_markers",
    ];
    let mut elsewhere = system_layers(start.env);
    // What the company's server sent last.
    elsewhere.push(start.home.join("cloud-config-bundle-cache.json"));
    if host_os() == HostOs::Windows {
        elsewhere.push(start.home.join("managed_config.toml"));
    }
    if !elsewhere
        .iter()
        .all(|path| matches!(path.try_exists(), Ok(false)))
        || cloud_policy(start.home).ok()?
    {
        return None;
    }
    // Codex reads a project's file only in a trusted folder, so one that decides anything leaves
    // the answer open.
    for dir in project_ancestors(start.cwd) {
        let project = toml_table(&dir.join(".codex/config.toml")).ok()?;
        if has(&project, DECIDING) || has(&project, TURNING) || reviewer_switch(&project) {
            return None;
        }
    }
    let own = toml_table(&start.home.join("config.toml")).ok()?;
    if has(&own, TURNING) {
        return None;
    }
    let text = |key: &str| own.get(key).map(|value| value.as_str().unwrap_or_default());
    match text("approval_policy") {
        // The sandbox still limits it: it refuses instead of asking.
        Some("never") => return Some(DoesNotAsk),
        Some("on-request" | "on-failure") => {}
        // A folder the person marked untrusted has a stricter policy of its own.
        None if !untrusted(&own, start.cwd) => {}
        _ => return None,
    }
    let workspace = match (text("sandbox_mode"), text("default_permissions")) {
        // Only what Codex takes for a dangerous command still asks.
        (Some("danger-full-access"), None) | (None, Some(":danger-full-access")) => {
            return Some(DoesNotAsk);
        }
        (None | Some("workspace-write"), None) | (None, Some(":workspace")) => true,
        (Some("read-only"), None) | (None, Some(":read-only")) => false,
        _ => return None,
    };
    match text("approvals_reviewer") {
        Some("user") => Some(Asks),
        Some("auto_review") => Some(Reviews),
        Some(_) => None,
        None if !workspace => Some(Asks),
        None => (!reviewer_switch(&own) && start.since((0, 180, 0))).then_some(Reviews),
    }
}

fn has(settings: &toml::Table, keys: &[&str]) -> bool {
    keys.iter().any(|key| settings.contains_key(*key))
}

/// Whether the settings turn Codex's own review of questions on or off.
fn reviewer_switch(settings: &toml::Table) -> bool {
    settings
        .get("features")
        .and_then(|features| features.get("guardian_approval"))
        .is_some()
}

fn cloud_policy(home: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(home) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        entries => entries?,
    };
    for entry in entries {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("managed-config-") && name.ends_with(".json") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the person marked the folder of this start untrusted. `None`: it cannot be read.
pub(crate) fn codex_untrusted(start: &Start<'_>) -> Option<bool> {
    let own = toml_table(&start.home.join("config.toml")).ok()?;
    Some(untrusted(&own, start.cwd))
}

fn untrusted(settings: &toml::Table, cwd: &Path) -> bool {
    let checkout = main_checkout(cwd);
    settings
        .get("projects")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| {
            entry.get("trust_level").and_then(toml::Value::as_str) == Some("untrusted")
        })
        .any(|(path, _)| {
            [Some(cwd), checkout.as_deref()]
                .into_iter()
                .flatten()
                .any(|folder| same_folder(Path::new(path), folder))
        })
}

/// An empty table for no file. `Err`: it is there and cannot be read.
fn toml_table(path: &Path) -> io::Result<toml::Table> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(error) => Err(error),
    }
}

/// Qwen Code 0.29.9: `packages/cli/src/config/config.ts`. `None`: unknown.
fn qwen_code(start: &Start<'_>) -> Option<ClientPrompts> {
    let files: [PathBuf; 4] = qwen::billing_settings(start.env, start.cwd, start.home);
    let mut layers = Vec::new();
    for path in files {
        layers.extend(qwen::read_settings(&path).ok()?);
    }
    // Trust in the folder decides then, or a migration of an older file.
    if layers.iter().any(|settings| {
        settings["security"]["folderTrust"]["enabled"] == true || set(&settings["approvalMode"])
    }) {
        return None;
    }
    let mode = layers
        .iter()
        .map(|settings| &settings["tools"]["approvalMode"])
        .find(|mode| set(mode));
    let Some(mode) = mode else {
        return start.since(qwen::MIN_VERSION).then_some(Reviews);
    };
    match mode.as_str()?.trim().to_lowercase().as_str() {
        "yolo" => Some(DoesNotAsk),
        "default" | "plan" | "auto-edit" | "auto_edit" | "autoedit" => Some(Asks),
        "auto" => Some(Reviews),
        _ => None,
    }
}

#[cfg(test)]
#[path = "client_prompts_tests.rs"]
mod tests;
