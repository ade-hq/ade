//! Client identities and the adapter contracts implemented by the core.

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, HostOs, host_os, portable::win_search};
use serde_json::Value;

use crate::{
    agents::{
        antigravity,
        claude::{LaunchAccount, LaunchPlan, LaunchRequest},
        codex, opencode, qwen,
    },
    store::AccountRecord,
    supervisor::Service,
    wire::{
        accounts::{AccountKind, AccountOverage, LimitSource, Payer},
        agents::{AccountClient, AdapterReportSource},
        terminals::{AgentLaunchPayer, AgentLaunchTerms},
    },
};

pub(crate) mod start;

/// Related client lines can share a family while keeping separate account and session identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientFamily {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity,
    OpenCode,
}

/// The core's adapter revision for a client. It is independent of the installed CLI version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAdapter {
    ClaudeCodeV1,
    CodexV1,
    QwenCodeV1,
    AntigravityV1,
    OpenCode2V1,
}

pub(crate) enum LaunchMode<'a> {
    Role,
    Tab {
        model: Option<&'a str>,
        billing: LaunchBilling<'a>,
    },
}

pub(crate) struct LaunchBilling<'a> {
    pub service: &'a Service,
    pub account: &'a AccountRecord,
    pub cwd: &'a Path,
}

pub(crate) struct PreparedLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub settings: Option<Value>,
    pub terms: Option<AgentLaunchTerms>,
}

impl ClientAdapter {
    pub const fn version(self) -> i64 {
        match self {
            Self::ClaudeCodeV1
            | Self::CodexV1
            | Self::QwenCodeV1
            | Self::AntigravityV1
            | Self::OpenCode2V1 => 1,
        }
    }

    /// Prepare the client process before adding a role's session and reporting options.
    pub(crate) fn prepare_launch(
        self,
        account: &LaunchAccount,
        owner_home: &Path,
        env: &mut Environment,
        mode: LaunchMode<'_>,
    ) -> io::Result<PreparedLaunch> {
        let mut launch = PreparedLaunch {
            program: account.program.clone(),
            args: Vec::new(),
            settings: None,
            terms: None,
        };
        match self {
            Self::ClaudeCodeV1 => {
                if let Some(home) = &account.home {
                    env.set("CLAUDE_CONFIG_DIR", home.as_os_str());
                } else {
                    env.remove(OsStr::new("CLAUDE_CONFIG_DIR"));
                }
                if account.kind == AccountKind::Subscription {
                    crate::accounts::billing_route::subscription_environment(
                        AccountClient::ClaudeCode,
                        env,
                    );
                }
            }
            Self::CodexV1 => codex::account_environment(env, account),
            Self::QwenCodeV1 => launch.args = qwen::prepare_account(account, owner_home, env),
            Self::AntigravityV1 => {
                launch.settings = antigravity::prepare_account(account, owner_home, env)?;
            }
            Self::OpenCode2V1 => {
                let model = match &mode {
                    LaunchMode::Role => None,
                    LaunchMode::Tab { model, .. } => *model,
                };
                opencode::prepare_account(account, env, model)?;
                if let Some(model) = model {
                    launch.args = vec!["--model".into(), model.into(), "--standalone".into()];
                }
            }
        }
        if let LaunchMode::Tab { billing, .. } = mode {
            launch.terms = Some(billing.terms(env));
        }
        Ok(launch)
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
            Self::OpenCode2V1 => opencode::launch(request, env, at),
        }
    }
}

impl LaunchBilling<'_> {
    fn terms(self, env: &Environment) -> AgentLaunchTerms {
        let account = &self.account.account;
        let route = self.service.paid_elsewhere(self.account, self.cwd, env);
        let payer = if route.as_ref().is_some_and(|route| route.is_key()) {
            AgentLaunchPayer::Key
        } else if route.is_some()
            || !account.client.definition().capabilities.payer_shown
            || matches!(account.payer(), Payer::Untold | Payer::Token)
        {
            AgentLaunchPayer::Unknown
        } else {
            AgentLaunchPayer::Subscription
        };
        let overage = if payer == AgentLaunchPayer::Key {
            AccountOverage::None
        } else {
            account.overage
        };
        AgentLaunchTerms {
            payer,
            overage,
            route,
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
    /// ADE passes the role's answer language and permission to it (control.md 4.1).
    pub role_profile: bool,
    /// The account plan may choose it by itself. Not so where ADE does not know its cost or what
    /// is left: such a client starts when a start asks for it, an agent that asks for it waits for
    /// the person (control.md 5.1), and no work goes on there without a person (accounts.md 1.4).
    /// The kind that its account is stored with changes none of this.
    pub plan_may_choose: bool,
    /// ADE can tell how much of a subscription of this client is used, so a ceiling and a share
    /// can be checked. Not so for Qwen Code and OpenCode (accounts.md 4.4).
    pub use_measured: bool,
    /// Something can show ADE who pays for a session there. Not so for Antigravity and OpenCode, so
    /// no plan, move or recovery goes there, and a start that names nobody goes on as one on an
    /// account that nobody has checked (accounts.md 3.4).
    pub payer_shown: bool,
}

pub(crate) enum WindowsInstall {
    UserHome(&'static [&'static str]),
    LocalAppData(&'static [&'static str]),
}

#[derive(Clone, Copy)]
pub(crate) struct XdgRoot {
    pub variable: &'static str,
    pub account_child: &'static str,
    pub owner_default: &'static str,
}

pub(crate) const OPENCODE_ROOTS: [XdgRoot; 4] = [
    XdgRoot {
        variable: "XDG_CONFIG_HOME",
        account_child: "config",
        owner_default: ".config",
    },
    XdgRoot {
        variable: "XDG_DATA_HOME",
        account_child: "data",
        owner_default: ".local/share",
    },
    XdgRoot {
        variable: "XDG_CACHE_HOME",
        account_child: "cache",
        owner_default: ".cache",
    },
    XdgRoot {
        variable: "XDG_STATE_HOME",
        account_child: "state",
        owner_default: ".local/state",
    },
];

pub(crate) enum HomeLayout {
    Fixed,
    Vendor(&'static str),
    Xdg(&'static [XdgRoot]),
}

impl HomeLayout {
    pub(crate) fn variables(&self) -> Vec<&'static str> {
        match self {
            Self::Fixed => Vec::new(),
            Self::Vendor(name) => vec![name],
            Self::Xdg(roots) => roots.iter().map(|root| root.variable).collect(),
        }
    }

    pub(crate) fn multi_account(&self) -> bool {
        !matches!(self, Self::Fixed)
    }

    /// Whether an account can be the home that the person's own client uses. ADE starts OpenCode 2
    /// only with a folder of its own for all four roots, so its account is never the person's.
    pub(crate) fn shares_owner_home(&self) -> bool {
        !matches!(self, Self::Xdg(_))
    }

    pub(crate) fn owner_paths(
        &self,
        env: Option<&Environment>,
        home: &Path,
        default: &str,
    ) -> Vec<PathBuf> {
        let absolute = |variable: &str| {
            env.and_then(|env| env.get(std::ffi::OsStr::new(variable)))
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        match self {
            Self::Fixed => vec![home.join(default)],
            Self::Vendor(variable) => [Some(home.join(default)), absolute(variable)]
                .into_iter()
                .flatten()
                .collect(),
            Self::Xdg(roots) => roots
                .iter()
                .map(|root| {
                    absolute(root.variable)
                        .unwrap_or_else(|| home.join(root.owner_default))
                        .join("opencode")
                })
                .collect(),
        }
    }
}

pub struct ClientDefinition {
    pub id: AccountClient,
    pub family: ClientFamily,
    pub adapter: ClientAdapter,
    pub description: ClientDescription,
    pub executable: &'static str,
    pub(crate) windows_install: WindowsInstall,
    /// The package that holds the client in the npm registry. `start` knows how npm starts it.
    pub(crate) npm_package: Option<&'static str>,
    pub(crate) launch_version_probe: bool,
    pub storage_name: &'static str,
    pub default_home: &'static str,
    pub(crate) home_layout: HomeLayout,
    pub launch_available: bool,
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
            ClientAdapter::OpenCode2V1 => self
                .home_layout
                .owner_paths(Some(env), owner_home, self.default_home)
                .remove(0),
        }
    }
}

impl AccountClient {
    /// Clients offered through the product launch and install paths.
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::QwenCode,
        Self::Antigravity,
    ];

    pub const REGISTERED: [Self; 5] = {
        let [claude, codex, qwen, antigravity] = Self::ALL;
        [claude, codex, qwen, antigravity, Self::OpenCode2]
    };

    pub const fn definition(self) -> &'static ClientDefinition {
        match self {
            Self::ClaudeCode => &CLAUDE_CODE,
            Self::Codex => &CODEX,
            Self::QwenCode => &QWEN_CODE,
            Self::Antigravity => &ANTIGRAVITY,
            Self::OpenCode2 => &OPENCODE_2,
        }
    }

    pub(crate) fn stored_definition(
        self,
        adapter_version: i64,
    ) -> Option<&'static ClientDefinition> {
        match (self, adapter_version) {
            (Self::ClaudeCode, 1) => Some(&CLAUDE_CODE),
            (Self::Codex, 1) => Some(&CODEX),
            (Self::QwenCode, 1) => Some(&QWEN_CODE),
            (Self::Antigravity, 1) => Some(&ANTIGRAVITY),
            (Self::OpenCode2, 1) => Some(&OPENCODE_2),
            _ => None,
        }
    }

    pub(crate) fn program(self) -> &'static str {
        self.definition().executable
    }

    /// Whether the client reports the end of each of its turns. A stop after a hand-in is stored
    /// for that report to prove. For a client without it the core keeps the stop itself and reads
    /// the end from the client's own server (tasks.md 2.2).
    pub(crate) fn reports_turn_end(self) -> bool {
        match self {
            Self::ClaudeCode | Self::Codex | Self::QwenCode | Self::Antigravity => true,
            Self::OpenCode2 => false,
        }
    }

    /// The client whose program file this is, by its name alone: `codex`, `codex.exe`, npm's
    /// `codex.cmd`, or any other ending the Windows search accepts.
    pub(crate) fn from_program(program: &Path) -> Option<Self> {
        let name = match program.extension().and_then(std::ffi::OsStr::to_str) {
            Some(ext) if win_search::starts(ext) => program.file_stem()?,
            _ => program.file_name()?,
        };
        let name = name.to_str()?.to_ascii_lowercase();
        Self::REGISTERED
            .into_iter()
            .find(|client| client.program() == name)
    }

    pub(crate) fn home_variable(self) -> Option<&'static str> {
        match self.definition().home_layout {
            HomeLayout::Vendor(name) => Some(name),
            HomeLayout::Fixed | HomeLayout::Xdg(_) => None,
        }
    }

    pub(crate) fn owner_paths(self, env: Option<&Environment>, home: &Path) -> Vec<PathBuf> {
        let definition = self.definition();
        definition
            .home_layout
            .owner_paths(env, home, definition.default_home)
    }

    pub(crate) fn storage_name(self) -> &'static str {
        self.definition().storage_name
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

/// What is said of a worker or reviewer that runs on after its hand-in: to whoever gave it the
/// task, once, and under `role list` (tasks.md 2.2). It names no reason, since none is certain.
pub(crate) fn still_runs(key: &str) -> String {
    format!(
        "{key} still runs after its hand-in. Give it the next task, or stop it with: ade role \
         stop {key}"
    )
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
    npm_package: Some("@anthropic-ai/claude-code"),
    launch_version_probe: true,
    storage_name: "claude_code",
    default_home: ".claude",
    home_layout: HomeLayout::Vendor("CLAUDE_CONFIG_DIR"),
    launch_available: true,
    rulesync_target: "claudecode",
    report_sources: &[
        AdapterReportSource::ClaudeHook,
        AdapterReportSource::ClaudeStatusline,
    ],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::ClaudeUsageCommand),
        effort_options: &["low", "medium", "high", "xhigh", "max", "ultracode"],
        sandbox_replay: true,
        role_profile: true,
        plan_may_choose: true,
        use_measured: true,
        payer_shown: true,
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
    npm_package: Some("@openai/codex"),
    // Launch-scoped hooks depend on the version (homes.md 3.2).
    launch_version_probe: true,
    storage_name: "codex",
    default_home: ".codex",
    home_layout: HomeLayout::Vendor("CODEX_HOME"),
    launch_available: true,
    rulesync_target: "codexcli",
    report_sources: &[
        AdapterReportSource::CodexNotify,
        AdapterReportSource::CodexHook,
    ],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::CodexAppServer),
        effort_options: &["low", "medium", "high", "xhigh", "max", "ultra"],
        sandbox_replay: false,
        role_profile: true,
        plan_may_choose: true,
        use_measured: true,
        payer_shown: true,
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
    npm_package: Some("@qwen-code/qwen-code"),
    launch_version_probe: true,
    storage_name: "qwen_code",
    default_home: ".qwen",
    home_layout: HomeLayout::Vendor("QWEN_HOME"),
    launch_available: true,
    rulesync_target: "qwencode",
    report_sources: &[AdapterReportSource::QwenHook],
    capabilities: ClientCapabilities {
        limit_probe: None,
        effort_options: &["low", "medium", "high", "xhigh", "max"],
        sandbox_replay: false,
        role_profile: true,
        plan_may_choose: true,
        use_measured: false,
        payer_shown: true,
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
    npm_package: None,
    launch_version_probe: true,
    storage_name: "antigravity",
    default_home: ".gemini/antigravity-cli",
    home_layout: HomeLayout::Fixed,
    launch_available: true,
    rulesync_target: "antigravity-cli",
    report_sources: &[AdapterReportSource::AntigravityHook],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::AgyUsage),
        effort_options: &["none", "low", "medium", "high", "xhigh", "max"],
        sandbox_replay: false,
        role_profile: true,
        plan_may_choose: true,
        use_measured: true,
        payer_shown: false,
    },
};

/// OpenCode 2 starts where a real client has run through ADE. No such run was made on macOS or
/// Windows, so there it stays listed and off.
const fn opencode_starts_on(host: HostOs) -> bool {
    matches!(host, HostOs::Linux)
}

const OPENCODE_2: ClientDefinition = ClientDefinition {
    id: AccountClient::OpenCode2,
    family: ClientFamily::OpenCode,
    adapter: ClientAdapter::OpenCode2V1,
    description: ClientDescription::new(
        "Current OpenCode. Choose it for new setups and OpenCode 2 plugins.",
        "Текущая версия OpenCode, для новых настроек и плагинов OpenCode 2.",
    ),
    executable: "opencode2",
    windows_install: WindowsInstall::LocalAppData(&["opencode", "bin", "opencode2.exe"]),
    npm_package: None,
    launch_version_probe: true,
    storage_name: "open_code2",
    default_home: ".config/opencode",
    home_layout: HomeLayout::Xdg(&OPENCODE_ROOTS),
    launch_available: opencode_starts_on(host_os()),
    rulesync_target: "opencode",
    report_sources: &[AdapterReportSource::OpenCode2Server],
    capabilities: ClientCapabilities {
        limit_probe: Some(LimitSource::OpenCode2Console),
        effort_options: &[],
        sandbox_replay: false,
        role_profile: true,
        plan_may_choose: false,
        use_measured: false,
        payer_shown: false,
    },
};

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// ADE does not know the cost of OpenCode or what is left: it runs on any provider.
    #[test]
    fn the_plan_may_choose_every_client_but_opencode() {
        for client in AccountClient::REGISTERED {
            assert_eq!(
                client.definition().capabilities.plan_may_choose,
                client != AccountClient::OpenCode2,
                "{client:?}"
            );
        }
    }

    /// The plan, a move and a recovery take no account of the others.
    #[test]
    fn antigravity_and_opencode_never_show_who_pays() {
        for client in AccountClient::REGISTERED {
            assert_eq!(
                client.definition().capabilities.payer_shown,
                !matches!(
                    client,
                    AccountClient::Antigravity | AccountClient::OpenCode2
                ),
                "{client:?}"
            );
        }
    }

    #[test]
    fn opencode_starts_on_linux_alone() {
        assert!(opencode_starts_on(HostOs::Linux));
        assert!(!opencode_starts_on(HostOs::Macos));
        assert!(!opencode_starts_on(HostOs::Windows));
        for client in AccountClient::REGISTERED {
            let starts = client != AccountClient::OpenCode2 || host_os() == HostOs::Linux;
            assert_eq!(client.definition().launch_available, starts, "{client:?}");
        }
    }

    #[test]
    fn registry_agrees_with_persisted_ids_and_report_ownership() {
        let mut clients = HashSet::new();
        let mut reports = HashSet::new();
        for client in AccountClient::REGISTERED {
            let definition = client.definition();
            assert!(clients.insert(definition.id));
            assert_eq!(definition.id, client);
            assert_eq!(serde_json::json!(client), definition.storage_name);
            assert_eq!(
                client
                    .stored_definition(definition.adapter.version())
                    .map(|row| row.id),
                Some(client)
            );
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
