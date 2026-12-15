//! Client identities and the adapter contracts implemented by the core.

use std::{
    io,
    path::{Path, PathBuf},
};

use ade_platform::Environment;

use crate::{
    agents::{
        antigravity,
        claude::{LaunchPlan, LaunchRequest},
        codex, qwen,
    },
    wire::{
        accounts::LimitSource,
        agents::{AccountClient, AdapterReportSource},
    },
};

/// Related client lines can share a family while keeping separate account and session identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientFamily {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity,
}

/// The core's adapter revision for a client. It is independent of the installed CLI version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAdapter {
    ClaudeCodeV1,
    CodexV1,
    QwenCodeV1,
    AntigravityV1,
}

impl ClientAdapter {
    pub const fn version(self) -> i64 {
        match self {
            Self::ClaudeCodeV1 | Self::CodexV1 | Self::QwenCodeV1 | Self::AntigravityV1 => 1,
        }
    }

    pub(crate) fn launch(
        self,
        request: LaunchRequest<'_>,
        env: Environment,
        at: i64,
    ) -> io::Result<LaunchPlan> {
        match self {
            Self::ClaudeCodeV1 => LaunchPlan::build(request, env, at),
            Self::CodexV1 => codex::launch(request, env, at),
            Self::QwenCodeV1 => qwen::launch(request, env, at),
            Self::AntigravityV1 => antigravity::launch(request, env, at),
        }
    }
}

pub struct ClientDescription {
    en: &'static str,
    ru: &'static str,
}

impl ClientDescription {
    const fn new(en: &'static str, ru: &'static str) -> Self {
        assert!(
            !en.trim_ascii().is_empty(),
            "English client description is required"
        );
        assert!(
            !ru.trim_ascii().is_empty(),
            "Russian client description is required"
        );
        Self { en, ru }
    }

    pub const fn en(&self) -> &'static str {
        self.en
    }

    pub const fn ru(&self) -> &'static str {
        self.ru
    }
}

pub struct ClientCapabilities {
    pub limit_probe: Option<LimitSource>,
    pub effort_options: &'static [&'static str],
    pub sandbox_replay: bool,
}

pub(crate) enum WindowsInstall {
    UserHome(&'static [&'static str]),
    LocalAppData(&'static [&'static str]),
}

pub struct ClientDefinition {
    pub id: AccountClient,
    pub family: ClientFamily,
    pub adapter: ClientAdapter,
    pub description: ClientDescription,
    pub executable: &'static str,
    pub(crate) windows_install: WindowsInstall,
    pub(crate) launch_version_probe: bool,
    pub storage_name: &'static str,
    pub default_home: &'static str,
    pub home_variable: Option<&'static str>,
    pub rulesync_target: &'static str,
    pub report_sources: &'static [AdapterReportSource],
    pub capabilities: ClientCapabilities,
}

impl ClientDefinition {
    pub(crate) fn resume_home(
        &self,
        env: &Environment,
        cwd: &Path,
        owner_home: &Path,
        account_home: Option<&Path>,
    ) -> PathBuf {
        match self.adapter {
            ClientAdapter::ClaudeCodeV1 | ClientAdapter::CodexV1 => {
                account_home.map_or_else(|| owner_home.join(self.default_home), Path::to_path_buf)
            }
            ClientAdapter::QwenCodeV1 => qwen::runtime_dir(env, cwd, owner_home, account_home),
            ClientAdapter::AntigravityV1 => antigravity::agy_home(owner_home),
        }
    }
}

impl AccountClient {
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::QwenCode,
        Self::Antigravity,
    ];

    pub const fn definition(self) -> &'static ClientDefinition {
        match self {
            Self::ClaudeCode => &CLAUDE_CODE,
            Self::Codex => &CODEX,
            Self::QwenCode => &QWEN_CODE,
            Self::Antigravity => &ANTIGRAVITY,
        }
    }

    pub(crate) fn stored_definition(
        self,
        adapter_version: i64,
    ) -> Option<&'static ClientDefinition> {
        let definition = self.definition();
        (definition.adapter.version() == adapter_version).then_some(definition)
    }

    pub(crate) fn program(self) -> &'static str {
        self.definition().executable
    }

    pub(crate) fn home_variable(self) -> Option<&'static str> {
        self.definition().home_variable
    }

    pub(crate) fn storage_name(self) -> &'static str {
        self.definition().storage_name
    }

    pub(crate) fn default_home(self, owner_home: &Path) -> PathBuf {
        owner_home.join(self.definition().default_home)
    }

    pub fn rulesync_target(self) -> &'static str {
        self.definition().rulesync_target
    }

    pub fn slug(self) -> &'static str {
        self.definition().storage_name
    }

    pub fn plain_home(self) -> &'static str {
        self.definition().default_home
    }
}

const CLAUDE_CODE: ClientDefinition = ClientDefinition {
    id: AccountClient::ClaudeCode,
    family: ClientFamily::ClaudeCode,
    adapter: ClientAdapter::ClaudeCodeV1,
    description: ClientDescription::new(
        "Anthropic’s terminal coding agent for Claude models.",
        "Терминальный агент Anthropic для работы с кодом на моделях Claude.",
    ),
    executable: "claude",
    windows_install: WindowsInstall::UserHome(&[".local", "bin", "claude.exe"]),
    launch_version_probe: true,
    storage_name: "claude_code",
    default_home: ".claude",
    home_variable: Some("CLAUDE_CONFIG_DIR"),
    rulesync_target: "claudecode",
    report_sources: &[
        AdapterReportSource::ClaudeHook,
        AdapterReportSource::ClaudeStatusline,
    ],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::ClaudeUsageCommand),
        effort_options: &["low", "medium", "high", "xhigh", "max", "ultracode"],
        sandbox_replay: true,
    },
};

const CODEX: ClientDefinition = ClientDefinition {
    id: AccountClient::Codex,
    family: ClientFamily::Codex,
    adapter: ClientAdapter::CodexV1,
    description: ClientDescription::new(
        "OpenAI’s terminal coding agent for Codex models.",
        "Терминальный агент OpenAI для работы с кодом на моделях Codex.",
    ),
    executable: "codex",
    windows_install: WindowsInstall::LocalAppData(&[
        "Programs",
        "OpenAI",
        "Codex",
        "bin",
        "codex.exe",
    ]),
    launch_version_probe: false,
    storage_name: "codex",
    default_home: ".codex",
    home_variable: Some("CODEX_HOME"),
    rulesync_target: "codexcli",
    report_sources: &[
        AdapterReportSource::CodexNotify,
        AdapterReportSource::CodexHook,
    ],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::CodexAppServer),
        effort_options: &["low", "medium", "high", "xhigh", "max", "ultra"],
        sandbox_replay: false,
    },
};

const QWEN_CODE: ClientDefinition = ClientDefinition {
    id: AccountClient::QwenCode,
    family: ClientFamily::QwenCode,
    adapter: ClientAdapter::QwenCodeV1,
    description: ClientDescription::new(
        "The Qwen team’s terminal coding agent for Qwen and configured model providers.",
        "Терминальный агент команды Qwen для работы с кодом через Qwen и настроенных поставщиков моделей.",
    ),
    executable: "qwen",
    windows_install: WindowsInstall::LocalAppData(&["qwen-code", "bin", "qwen.cmd"]),
    launch_version_probe: true,
    storage_name: "qwen_code",
    default_home: ".qwen",
    home_variable: Some("QWEN_HOME"),
    rulesync_target: "qwencode",
    report_sources: &[AdapterReportSource::QwenHook],
    capabilities: ClientCapabilities {
        limit_probe: None,
        effort_options: &["low", "medium", "high", "xhigh", "max"],
        sandbox_replay: false,
    },
};

const ANTIGRAVITY: ClientDefinition = ClientDefinition {
    id: AccountClient::Antigravity,
    family: ClientFamily::Antigravity,
    adapter: ClientAdapter::AntigravityV1,
    description: ClientDescription::new(
        "Google’s Antigravity coding agent for terminal sessions with a Google account.",
        "Терминальный агент Google Antigravity для работы с кодом через аккаунт Google.",
    ),
    executable: "agy",
    windows_install: WindowsInstall::LocalAppData(&["agy", "bin", "agy.exe"]),
    launch_version_probe: true,
    storage_name: "antigravity",
    default_home: ".gemini/antigravity-cli",
    home_variable: None,
    rulesync_target: "antigravity-cli",
    report_sources: &[AdapterReportSource::AntigravityHook],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::AgyUsage),
        effort_options: &["none", "low", "medium", "high", "xhigh", "max"],
        sandbox_replay: false,
    },
};

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn registry_agrees_with_persisted_ids_and_report_ownership() {
        let mut clients = HashSet::new();
        let mut reports = HashSet::new();
        for client in AccountClient::ALL {
            let definition = client.definition();
            assert!(clients.insert(definition.id));
            assert_eq!(definition.id, client);
            assert_eq!(serde_json::json!(client), definition.storage_name);
            assert!(!definition.description.en().trim().is_empty());
            assert!(!definition.description.ru().trim().is_empty());
            for source in definition.report_sources {
                assert!(reports.insert(*source));
                assert_eq!(source.client(), client);
            }
        }
    }

    #[test]
    #[should_panic(expected = "English client description is required")]
    fn rejects_missing_english_description() {
        ClientDescription::new("", "Описание");
    }

    #[test]
    #[should_panic(expected = "Russian client description is required")]
    fn rejects_missing_russian_description() {
        ClientDescription::new("Description", " ");
    }
}
