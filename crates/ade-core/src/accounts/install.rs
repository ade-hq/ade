//! Installing a missing client with the vendor's own installer (accounts.md 2.7).
//!
//! The core downloads the vendor's script to its own folder, logs the SHA-256, runs the file
//! unchanged as the owner with the account variables removed, shows the exit code and the output,
//! and detects the client again. It adds no check, no patch and no channel of its own (decision 45).

use std::{
    collections::{HashMap, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_platform::{
    Environment, ExitStatus, HostOs, LaunchSpec, PipedStdio, Signal, UserId, host_os,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Result, detection, progress};
use crate::{
    ipc::{Receipt, error, internal, not_found, object},
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        accounts::{
            AccountClient, AccountInstall, AccountInstallPlan, InstallArgs, InstallFailure,
            InstallNote, InstallPlatform, InstallResult, InstallState, ProfileEdit,
        },
        common::ErrorCode,
        events::SubscriptionData,
    },
};

/// The bounds of 2.7, step 1 and step 2.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const SCRIPT_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const RUN_BOUND: Duration = Duration::from_secs(600);
const OUTPUT_BYTES: usize = 32 * 1024;
const OUTPUT_EVERY: Duration = Duration::from_millis(250);
const STOP_GRACE: Duration = Duration::from_secs(2);
const READER_WAIT: Duration = Duration::from_secs(2);

impl InstallPlatform {
    pub(super) fn current() -> Self {
        match host_os() {
            HostOs::Linux => Self::Linux,
            HostOs::Macos => Self::Macos,
            HostOs::Windows => Self::Windows,
        }
    }
}

/// The latest install of each client, in memory (2.7).
#[derive(Default)]
pub(crate) struct Installs {
    latest: Mutex<HashMap<&'static str, AccountInstall>>,
    /// Set when the core begins to stop: no install starts, and a running one is stopped and cleaned
    /// up before the process ends (accounts.md 2.7, step 4).
    stopping: AtomicBool,
    wake: tokio::sync::Notify,
    /// How many installs are between admission and their cleanup.
    active: Arc<ActiveCount>,
    /// The origin the scripts are fetched from instead of the vendors' hosts. A test build only:
    /// a release build has no such field, so there is no mirror to point it at.
    #[cfg(feature = "test-loopback")]
    pub(crate) origin: std::sync::OnceLock<String>,
}

/// The hosts a hop of the script's download may name (ADE-90, B1).
#[derive(Clone)]
struct Hops {
    /// The vendor's hosts, https on port 443 only.
    vendor: Vec<String>,
    /// A test build's own origin: http, this host and this port only, and no vendor host.
    loopback: Option<(String, u16)>,
}

impl Hops {
    fn allows(&self, url: &reqwest::Url) -> bool {
        match &self.loopback {
            Some((host, port)) => {
                url.scheme() == "http"
                    && url.host_str() == Some(host.as_str())
                    && url.port_or_known_default() == Some(*port)
            }
            None => {
                url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && url.host_str().is_some_and(|host| {
                        self.vendor
                            .iter()
                            .any(|allowed| allowed.eq_ignore_ascii_case(host))
                    })
            }
        }
    }
}

#[derive(Default)]
struct ActiveCount {
    count: Mutex<usize>,
    idle: Condvar,
}

/// Keeps one install counted until its cleanup has run.
struct Active(Arc<ActiveCount>);

impl Drop for Active {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().expect("installs poisoned");
        *count -= 1;
        self.0.idle.notify_all();
    }
}

impl Installs {
    #[cfg(feature = "test-loopback")]
    fn source(&self, plan: &AccountInstallPlan, vendor: &[&str]) -> (String, Hops) {
        let vendor: Vec<String> = vendor.iter().map(|host| (*host).to_owned()).collect();
        let Some(origin) = self.origin.get() else {
            return (
                plan.script_url.clone(),
                Hops {
                    vendor,
                    loopback: None,
                },
            );
        };
        let path = plan.script_url.splitn(4, '/').nth(3).unwrap_or_default();
        let loopback = reqwest::Url::parse(origin)
            .ok()
            .and_then(|url| Some((url.host_str()?.to_owned(), url.port_or_known_default()?)));
        (format!("{origin}/{path}"), Hops { vendor, loopback })
    }

    #[cfg(not(feature = "test-loopback"))]
    fn source(&self, plan: &AccountInstallPlan, vendor: &[&str]) -> (String, Hops) {
        let vendor = vendor.iter().map(|host| (*host).to_owned()).collect();
        (
            plan.script_url.clone(),
            Hops {
                vendor,
                loopback: None,
            },
        )
    }

    /// The core is stopping: running installs stop themselves and clean up.
    pub(crate) fn begin_stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Resolves once `begin_stop` has been called.
    async fn stopped(&self) {
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.stopping() {
                return;
            }
            notified.await;
        }
    }

    /// Waits until no install is left between admission and its cleanup, up to `bound`.
    pub(crate) fn wait_idle(&self, bound: Duration) -> bool {
        let count = self.active.count.lock().expect("installs poisoned");
        let (count, _) = self
            .active
            .idle
            .wait_timeout_while(count, bound, |count| *count > 0)
            .expect("installs poisoned");
        *count == 0
    }

    fn enter(&self) -> Active {
        *self.active.count.lock().expect("installs poisoned") += 1;
        Active(self.active.clone())
    }

    fn get(&self, client: AccountClient) -> Option<AccountInstall> {
        self.latest
            .lock()
            .expect("installs poisoned")
            .get(client.storage_name())
            .cloned()
    }
}

fn running(install: &AccountInstall) -> bool {
    matches!(
        install.state,
        InstallState::Downloading | InstallState::Running | InstallState::Detecting
    )
}

/// One client's script on one OS. `hosts` are the only hosts a hop of the script's download may
/// name: the host of `url` first, then the vendor's own CDN host the E1 runs saw it redirect to
/// (ADE-90). Any other host ends the install.
struct Recipe {
    url: &'static str,
    shell: &'static str,
    hosts: &'static [&'static str],
}

fn recipe(client: AccountClient, os: InstallPlatform) -> Recipe {
    let windows = os == InstallPlatform::Windows;
    match (client, windows) {
        (AccountClient::OpenCode2, _) => unreachable!("disabled clients have no installer"),
        (AccountClient::ClaudeCode, false) => Recipe {
            url: "https://claude.ai/install.sh",
            shell: "bash",
            hosts: &["claude.ai", "downloads.claude.ai"],
        },
        (AccountClient::ClaudeCode, true) => Recipe {
            url: "https://claude.ai/install.ps1",
            shell: "powershell",
            hosts: &["claude.ai", "downloads.claude.ai"],
        },
        (AccountClient::Codex, false) => Recipe {
            url: "https://chatgpt.com/codex/install.sh",
            shell: "sh",
            hosts: &["chatgpt.com", "releases.openai.com"],
        },
        (AccountClient::Codex, true) => Recipe {
            url: "https://chatgpt.com/codex/install.ps1",
            shell: "powershell",
            hosts: &["chatgpt.com", "releases.openai.com"],
        },
        (AccountClient::QwenCode, false) => Recipe {
            url: "https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.sh",
            shell: "bash",
            hosts: &["qwen-code-assets.oss-cn-hangzhou.aliyuncs.com"],
        },
        (AccountClient::QwenCode, true) => Recipe {
            url: "https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.ps1",
            shell: "powershell",
            hosts: &["qwen-code-assets.oss-cn-hangzhou.aliyuncs.com"],
        },
        (AccountClient::Antigravity, false) => Recipe {
            url: "https://antigravity.google/cli/install.sh",
            shell: "bash",
            hosts: &["antigravity.google"],
        },
        (AccountClient::Antigravity, true) => Recipe {
            url: "https://antigravity.google/cli/install.ps1",
            shell: "powershell",
            hosts: &["antigravity.google"],
        },
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// Whether this build can run an install here: Linux only for now (2.7). The macOS and Windows
/// platform layers have no shell (`Shells::base_environment`, `resolve_program`) and no piped
/// spawn (`ProcessSupervisor::spawn_piped`) yet, so the offer is not shown there.
pub(super) fn offered() -> bool {
    InstallPlatform::current() == InstallPlatform::Linux
}

pub(super) fn has_recipe(client: AccountClient) -> bool {
    client != AccountClient::OpenCode2
}

/// The shell's name from `SHELL`, for the profile file the vendor's script picks.
fn shell_name(shell: &str) -> &str {
    shell.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// The profile files the vendor's script edits, as the E1 runs and the scripts show: Codex picks by
/// OS and shell, Qwen by shell and adds nothing for a shell it does not know, Antigravity's
/// `agy install` wrote all five. Claude edits none. Qwen's script for Bash takes `~/.bashrc`, or
/// `~/.bash_profile` when only that one exists (`[[ -f ... ]]`, regular files, existence only);
/// `home` is the `HOME` of the base environment the script runs with.
fn profile_files(
    client: AccountClient,
    os: InstallPlatform,
    shell: &str,
    home: Option<&Path>,
) -> Vec<&'static str> {
    let shell = shell_name(shell);
    let macos = os == InstallPlatform::Macos;
    match client {
        AccountClient::ClaudeCode | AccountClient::OpenCode2 => vec![],
        AccountClient::Codex => vec![match (macos, shell) {
            (true, "zsh") => "~/.zprofile",
            (true, "bash") => "~/.bash_profile",
            (false, "zsh") => "~/.zshrc",
            (false, "bash") => "~/.bashrc",
            _ => "~/.profile",
        }],
        AccountClient::QwenCode => match shell {
            "zsh" => vec!["~/.zshrc"],
            "bash" => {
                let has = |name: &str| home.is_some_and(|home| home.join(name).is_file());
                if !has(".bashrc") && has(".bash_profile") {
                    vec!["~/.bash_profile"]
                } else {
                    vec!["~/.bashrc"]
                }
            }
            "fish" => vec!["~/.config/fish/config.fish"],
            _ => vec![],
        },
        AccountClient::Antigravity => {
            vec![
                "~/.profile",
                "~/.bashrc",
                "~/.bash_profile",
                "~/.zshrc",
                "~/.zprofile",
            ]
        }
    }
}

/// What installing `client` would do on `os` for a user whose shell is `shell` and whose home is
/// `home` (the `SHELL` and `HOME` of the base environment): the table of 2.7, facts only.
pub(super) fn plan(
    client: AccountClient,
    os: InstallPlatform,
    shell: &str,
    home: Option<&Path>,
) -> AccountInstallPlan {
    let Recipe {
        url,
        shell: runner,
        hosts,
    } = recipe(client, os);
    let windows = os == InstallPlatform::Windows;
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .to_owned();
    let command = if windows {
        format!("{runner} -NoProfile -ExecutionPolicy Bypass -File <script>")
    } else {
        format!("{runner} <script>")
    };
    let macos = os == InstallPlatform::Macos;
    let (files, profile_edit, other_hosts, notes): (Vec<&str>, _, Vec<&str>, Vec<InstallNote>) =
        match (client, windows) {
            (AccountClient::OpenCode2, _) => unreachable!("disabled clients have no installer"),
            (AccountClient::ClaudeCode, false) => (
                vec![
                    "~/.local/bin/claude",
                    "~/.local/share/claude",
                    "~/.claude.json",
                    "~/.claude",
                ],
                ProfileEdit::None,
                vec![],
                vec![],
            ),
            (AccountClient::ClaudeCode, true) => (
                vec![
                    "%USERPROFILE%\\.local\\bin\\claude.exe",
                    "%USERPROFILE%\\.local\\share\\claude",
                    "%USERPROFILE%\\.claude.json",
                    "%USERPROFILE%\\.claude",
                ],
                ProfileEdit::None,
                vec![],
                vec![],
            ),
            (AccountClient::Codex, false) => (
                vec!["~/.local/bin/codex", "~/.codex/packages/standalone"],
                ProfileEdit::ShellProfile,
                vec![],
                vec![],
            ),
            (AccountClient::Codex, true) => (
                vec![
                    "%LOCALAPPDATA%\\Programs\\OpenAI\\Codex\\bin",
                    "%USERPROFILE%\\.codex\\packages\\standalone",
                ],
                ProfileEdit::UserPath,
                vec![],
                vec![InstallNote::WindowsSandboxAdmin],
            ),
            (AccountClient::QwenCode, false) => (
                vec!["~/.local/lib/qwen-code", "~/.local/bin/qwen"],
                ProfileEdit::ShellProfile,
                vec!["github.com"],
                vec![InstallNote::AlibabaBucket],
            ),
            (AccountClient::QwenCode, true) => (
                vec!["%LOCALAPPDATA%\\qwen-code"],
                ProfileEdit::UserPath,
                vec!["github.com"],
                vec![InstallNote::AlibabaBucket],
            ),
            (AccountClient::Antigravity, false) => (
                vec!["~/.local/bin/agy"],
                ProfileEdit::ShellProfile,
                vec!["storage.googleapis.com"],
                if macos {
                    vec![InstallNote::ClearsQuarantine]
                } else {
                    vec![InstallNote::NeedsSecretService]
                },
            ),
            (AccountClient::Antigravity, true) => (
                vec!["%LOCALAPPDATA%\\agy\\bin"],
                ProfileEdit::UserPath,
                vec!["storage.googleapis.com"],
                vec![],
            ),
        };
    // The hosts the script's own download passes through come first, then the ones the vendor's
    // script fetches its files from.
    let mut hosts_named: Vec<&str> = hosts.iter().skip(1).copied().collect();
    for extra in other_hosts {
        if !hosts_named.contains(&extra) {
            hosts_named.push(extra);
        }
    }
    let profile_files = if windows {
        Vec::new()
    } else {
        profile_files(client, os, shell, home)
    };
    // A shell the script does not know gets no edit at all.
    let profile_edit = match profile_edit {
        ProfileEdit::ShellProfile if profile_files.is_empty() => ProfileEdit::None,
        other => other,
    };
    AccountInstallPlan {
        platform: os,
        command,
        script_url: url.to_owned(),
        source_host: host,
        other_hosts: strings(&hosts_named),
        files: strings(&files),
        profile_edit,
        profile_files: strings(&profile_files),
        notes,
    }
}

/// The base environment without every variable that could steer the vendor's script to an account
/// or a key (2.7, step 2).
fn clean_environment(mut env: Environment) -> Environment {
    let names: Vec<OsString> = env
        .names()
        .filter(|name| name.to_str().is_some_and(removed_from_install))
        .map(OsStr::to_owned)
        .collect();
    for name in names {
        env.remove(&name);
    }
    env
}

fn removed_from_install(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    super::is_account_variable(name)
        || ["_API_KEY", "_AUTH_TOKEN", "_ACCESS_TOKEN", "_OAUTH_TOKEN"]
            .iter()
            .any(|suffix| upper.ends_with(suffix))
        || upper == "GOOGLE_APPLICATION_CREDENTIALS"
        || upper == "AGY_ADC_AUTH"
        // Claude's script runs as root only with this set (ADE-88 section 7); ADE never offers it.
        || upper == "CLAUDE_INSTALL_ALLOW_SUDO"
}

/// The last `OUTPUT_BYTES` of the script's lines, in arrival order.
#[derive(Default)]
struct Output {
    bytes: VecDeque<u8>,
    truncated: bool,
    revision: u64,
}

impl Output {
    fn push_line(&mut self, line: &[u8]) {
        self.bytes.extend(line);
        self.bytes.push_back(b'\n');
        if self.bytes.len() > OUTPUT_BYTES {
            let drop = self.bytes.len() - OUTPUT_BYTES;
            self.bytes.drain(..drop);
            self.truncated = true;
        }
        self.revision += 1;
    }

    fn text(&self) -> String {
        let (front, back) = self.bytes.as_slices();
        let mut bytes = [front, back].concat();
        if self.truncated {
            // The cut can fall inside a character.
            let skip = bytes
                .iter()
                .take_while(|byte| (**byte & 0b1100_0000) == 0b1000_0000)
                .count();
            bytes.drain(..skip);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// What a terminal would show for one line: no colour or title sequences, no control characters,
/// and after a carriage return only the last rewrite of the line.
fn clean_line(raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim_end_matches(['\n', '\r']);
    let shown = text.rsplit('\r').next().unwrap_or_default();
    let mut out = String::with_capacity(shown.len());
    let mut chars = shown.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}'
                            || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some())
                        {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            '\t' => out.push('\t'),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out.into_bytes()
}

fn read_lines(stream: Box<dyn Read + Send>, output: Arc<Mutex<Output>>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        loop {
            line.clear();
            // One line at a time, so the two streams interleave by line and never inside one.
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => output
                    .lock()
                    .expect("install output poisoned")
                    .push_line(&clean_line(&line)),
            }
        }
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn describe(cause: &reqwest::Error) -> &'static str {
    if cause.is_timeout() {
        "timed out"
    } else if cause.is_connect() {
        "could not connect"
    } else if cause.is_redirect() {
        "refused a redirect"
    } else {
        "the request failed"
    }
}

/// Step 1: the vendor's script, https only, bounded. The text of a failure is ADE's own and never
/// carries the address.
async fn download(url: String, hops: Hops) -> std::result::Result<Vec<u8>, String> {
    // reqwest's rustls-no-provider feature leaves the provider to the application; the ring
    // provider is already in ADE's cross-platform build.
    #[expect(
        deprecated,
        reason = "use the ring provider already in ADE's cross-platform build"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Every hop, the first included, stays on the recipe's vendor hosts (B1): a redirect to any
    // other host or over plain http ends the install before anything is saved or run.
    if !reqwest::Url::parse(&url).is_ok_and(|first| hops.allows(&first)) {
        return Err("a host that is not the vendor's".into());
    }
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if hops.allows(attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("a redirect away from the vendor's hosts")
        }
    });
    let http = reqwest::Client::builder()
        .redirect(policy)
        .retry(reqwest::retry::never())
        .http1_only()
        .no_proxy()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|_| "no web client".to_owned())?;
    let mut response = http
        .get(url)
        .send()
        .await
        .map_err(|cause| describe(&cause).to_owned())?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|cause| describe(&cause).to_owned())?
    {
        if body.len() + chunk.len() > SCRIPT_BYTES {
            return Err("the script is larger than 2 MiB".into());
        }
        body.extend_from_slice(&chunk);
    }
    if body.is_empty() {
        return Err("an empty answer".into());
    }
    Ok(body)
}

enum Outcome {
    Exited(Option<u32>),
    TimedOut,
    /// The core is stopping: the installer was stopped and its folder removed.
    Stopped,
    SpawnFailed(&'static str),
}

impl Service {
    /// `account.install`: admit, then run the install in the background (2.7).
    pub(crate) fn install_client(
        self: &Arc<Self>,
        receipt: &Receipt,
        args: &InstallArgs,
    ) -> Result<JsonObject> {
        let client = args.client;
        super::require_launch_available(client, "account.install")?;
        if !has_recipe(client) {
            return Err(error(
                ErrorCode::Unsupported,
                "This client has no managed installer",
                false,
                json!({"what": "account.install", "reason": "client"}),
            ));
        }
        let store = self.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(result);
        }
        if !offered() {
            return Err(error(
                ErrorCode::Unsupported,
                "Installing a client is not offered on this platform yet",
                false,
                json!({"what": "account.install", "reason": "platform"}),
            ));
        }
        // The vendor's scripts check for root themselves; ADE never runs one with elevated rights
        // and never sets Claude's override (2.7, B6).
        if self.platform.processes.current_user() == UserId::Uid(0) {
            return Err(error(
                ErrorCode::Conflict,
                "adehq runs with administrator rights, so it will not run an installer",
                false,
                json!({"state": "install_elevated"}),
            ));
        }
        if self.accounts.installs.stopping() {
            return Err(error(
                ErrorCode::ShuttingDown,
                "The core is stopping",
                true,
                json!({}),
            ));
        }
        let env = self
            .platform
            .shells
            .base_environment(false)
            .map_err(|cause| super::platform_error(&cause, "account.install"))?;
        if let Some(program) = detection::program(&self.platform, client, &env.env) {
            return Err(error(
                ErrorCode::Conflict,
                "This client is already installed",
                false,
                json!({"state": "client_installed", "program": program.to_string_lossy()}),
            ));
        }
        let os = InstallPlatform::current();
        let shell = env
            .env
            .get(OsStr::new("SHELL"))
            .map(|shell| shell.to_string_lossy().into_owned())
            .unwrap_or_default();
        let home = env.env.get(OsStr::new("HOME")).map(PathBuf::from);
        let plan = plan(client, os, &shell, home.as_deref());
        let (url, hops) = self
            .accounts
            .installs
            .source(&plan, recipe(client, os).hosts);
        let started = timestamp(now());
        let install = AccountInstall {
            install_id: Uuid::now_v7().to_string(),
            client,
            state: InstallState::Downloading,
            script_sha256: None,
            exit_code: None,
            output: String::new(),
            output_truncated: false,
            failure: None,
            failure_detail: None,
            program: None,
            version: None,
            started_at: started,
            finished_at: None,
        };
        let progress = progress();
        {
            let mut latest = self
                .accounts
                .installs
                .latest
                .lock()
                .expect("installs poisoned");
            if let Some(current) = latest.get(client.storage_name()).filter(|i| running(i)) {
                return Err(error(
                    ErrorCode::Conflict,
                    "This client is already being installed",
                    true,
                    json!({"state": "install_running", "install_id": current.install_id}),
                ));
            }
            if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(result);
            }
            latest.insert(client.storage_name(), install.clone());
        }
        let active = self.accounts.installs.enter();
        let result = object(InstallResult {
            install: install.clone(),
        });
        if let Err(failure) =
            self.finish_account_write(&mut store, receipt, &progress, &result, &[])
        {
            // Nothing runs for a receipt that did not settle.
            drop(active);
            self.accounts
                .installs
                .latest
                .lock()
                .expect("installs poisoned")
                .remove(client.storage_name());
            return Err(failure);
        }
        drop(store);
        self.hub.publish(
            SubscriptionData::AccountInstallUpdated {
                install: install.clone(),
            },
            None,
        );
        let service = self.clone();
        let id = install.install_id;
        tokio::spawn(async move {
            let _active = active;
            let downloaded = tokio::select! {
                result = download(url.clone(), hops) => result,
                () = service.accounts.installs.stopped() => return,
            };
            let worker = service.clone();
            let work = tokio::task::spawn_blocking(move || {
                worker.run_install(client, &id, &url, downloaded);
            });
            if work.await.is_err() {
                service.trace("account.install.worker_failed");
            }
        });
        Ok(result)
    }

    /// `account.install.get`: the latest install of one client.
    pub(crate) fn install_status(&self, client: AccountClient) -> Result<InstallResult> {
        self.accounts
            .installs
            .get(client)
            .map(|install| InstallResult { install })
            .ok_or_else(|| not_found("account_install", client.storage_name()))
    }

    fn update_install(
        &self,
        client: AccountClient,
        id: &str,
        change: impl FnOnce(&mut AccountInstall),
    ) {
        let snapshot = {
            let mut latest = self
                .accounts
                .installs
                .latest
                .lock()
                .expect("installs poisoned");
            let Some(install) = latest
                .get_mut(client.storage_name())
                .filter(|install| install.install_id == id)
            else {
                return;
            };
            change(install);
            install.clone()
        };
        self.hub.publish(
            SubscriptionData::AccountInstallUpdated { install: snapshot },
            None,
        );
    }

    fn fail_install(
        &self,
        client: AccountClient,
        id: &str,
        failure: InstallFailure,
        detail: Option<&str>,
    ) {
        self.update_install(client, id, |install| {
            install.state = InstallState::Failed;
            install.failure = Some(failure);
            install.failure_detail = detail.map(str::to_owned);
            install.finished_at = Some(timestamp(now()));
        });
    }

    /// Steps 1 (the end), 2, 3 and 4 of 2.7, on a blocking thread.
    fn run_install(
        self: &Arc<Self>,
        client: AccountClient,
        id: &str,
        url: &str,
        downloaded: std::result::Result<Vec<u8>, String>,
    ) {
        let script = match downloaded {
            Ok(script) => script,
            Err(detail) => {
                self.fail_install(client, id, InstallFailure::DownloadFailed, Some(&detail));
                return;
            }
        };
        let digest = hex(&Sha256::digest(&script));
        self.log_install(&format!(
            "{} install {id} client={} url={url} bytes={} sha256={digest}",
            timestamp(now()),
            client.storage_name(),
            script.len(),
        ));
        self.update_install(client, id, |install| {
            install.state = InstallState::Running;
            install.script_sha256 = Some(digest);
        });
        let output = Arc::new(Mutex::new(Output::default()));
        let folder = self.platform.paths.dirs().cache.join("install").join(id);
        let outcome = self.run_script(client, id, &folder, &script, &output);
        // Step 4: the script and its folder go, whatever the outcome.
        if fs::remove_dir_all(&folder).is_err() {
            self.trace("account.install.cleanup_failed");
        }
        let (text, truncated) = {
            let output = output.lock().expect("install output poisoned");
            (output.text(), output.truncated)
        };
        let code = match outcome {
            Outcome::Stopped => return,
            Outcome::SpawnFailed(detail) => {
                self.fail_install(client, id, InstallFailure::SpawnFailed, Some(detail));
                return;
            }
            Outcome::TimedOut => {
                self.update_install(client, id, |install| {
                    install.output = text;
                    install.output_truncated = truncated;
                });
                self.fail_install(client, id, InstallFailure::TimedOut, None);
                return;
            }
            Outcome::Exited(code) => code,
        };
        self.update_install(client, id, |install| {
            install.output = text;
            install.output_truncated = truncated;
            install.exit_code = code;
            if code == Some(0) {
                install.state = InstallState::Detecting;
            }
        });
        if code != Some(0) {
            self.fail_install(client, id, InstallFailure::ExitNonzero, None);
            return;
        }
        let environment = match self.platform.shells.base_environment(true) {
            Ok(base) => base.env,
            Err(_) => {
                self.fail_install(client, id, InstallFailure::NotFoundAfter, None);
                return;
            }
        };
        let Some(program) = detection::program(&self.platform, client, &environment) else {
            self.fail_install(client, id, InstallFailure::NotFoundAfter, None);
            return;
        };
        let version = detection::version(
            &self.platform,
            &environment,
            &program,
            self.accounts.vendor_timeout,
        );
        self.update_install(client, id, |install| {
            install.state = InstallState::Succeeded;
            install.program = Some(program.to_string_lossy().into_owned());
            install.version = version;
            install.finished_at = Some(timestamp(now()));
        });
    }

    fn run_script(
        &self,
        client: AccountClient,
        id: &str,
        folder: &Path,
        script: &[u8],
        output: &Arc<Mutex<Output>>,
    ) -> Outcome {
        if self.accounts.installs.stopping() {
            return Outcome::Stopped;
        }
        let os = InstallPlatform::current();
        let paths = self.platform.paths.as_ref();
        let name = if os == InstallPlatform::Windows {
            "install.ps1"
        } else {
            "install.sh"
        };
        let file = folder.join(name);
        let written = (|| {
            fs::create_dir_all(folder).ok()?;
            for directory in [folder.parent()?, folder] {
                paths.ensure_private_dir(directory).ok()?;
            }
            let mut handle = paths.create_private_file(&file).ok()?;
            handle.write_all(script).ok()?;
            paths.sync_file(&handle).ok()
        })();
        if written.is_none() {
            return Outcome::SpawnFailed("the script could not be saved");
        }
        let Ok(base) = self.platform.shells.base_environment(true) else {
            return Outcome::SpawnFailed("the environment could not be read");
        };
        let env = clean_environment(base.env);
        let shell = recipe(client, os).shell;
        let Ok(program) = self
            .platform
            .shells
            .resolve_program(OsStr::new(shell), &env)
        else {
            return Outcome::SpawnFailed("the shell was not found");
        };
        let mut args: Vec<OsString> = Vec::new();
        if os == InstallPlatform::Windows {
            args.extend(
                ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]
                    .into_iter()
                    .map(OsString::from),
            );
        }
        args.push(file.into_os_string());
        let spec = LaunchSpec {
            program,
            args,
            cwd: folder.to_owned(),
            env,
            tag: format!("account.install:{id}"),
            sandbox: None,
        };
        let Ok(mut child) = self.platform.processes.spawn_piped(
            &spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: true,
            },
        ) else {
            return Outcome::SpawnFailed("the installer could not be started");
        };
        let readers: Vec<JoinHandle<()>> = [child.stdout.take(), child.stderr.take()]
            .into_iter()
            .flatten()
            .map(|stream| read_lines(stream, output.clone()))
            .collect();
        let deadline = Instant::now() + RUN_BOUND;
        let mut sent = (0, Instant::now());
        let mut stopped = false;
        let status = loop {
            let wait = OUTPUT_EVERY.min(deadline.saturating_duration_since(Instant::now()));
            match child.tree.wait(wait) {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break Some(ExitStatus::Unknown),
            }
            if self.accounts.installs.stopping() {
                stopped = true;
                break None;
            }
            if Instant::now() >= deadline {
                break None;
            }
            let snapshot = {
                let output = output.lock().expect("install output poisoned");
                (output.revision != sent.0)
                    .then(|| (output.revision, output.text(), output.truncated))
            };
            if let Some((revision, text, truncated)) = snapshot
                && sent.1.elapsed() >= OUTPUT_EVERY
            {
                sent = (revision, Instant::now());
                self.update_install(client, id, |install| {
                    install.output = text;
                    install.output_truncated = truncated;
                });
            }
        };
        // The pipes close with the script; anything it left running is stopped with its tree.
        let waited = Instant::now();
        while readers.iter().any(|reader| !reader.is_finished()) && waited.elapsed() < READER_WAIT {
            thread::sleep(Duration::from_millis(20));
        }
        if child.tree.stop(Signal::Terminate, STOP_GRACE).is_err() {
            self.trace("account.install.stop_failed");
        }
        for reader in readers {
            if reader.is_finished() {
                let _ = reader.join();
            }
        }
        match status {
            None if stopped => Outcome::Stopped,
            None => Outcome::TimedOut,
            Some(ExitStatus::UnixCode { code }) => Outcome::Exited(Some(u32::from(code))),
            Some(ExitStatus::WindowsCode { code }) => Outcome::Exited(Some(code)),
            Some(_) => Outcome::Exited(None),
        }
    }

    /// The SHA-256 of the script goes into ADE's log, for information only.
    fn log_install(&self, line: &str) {
        let logs = &self.platform.paths.dirs().logs;
        let written = fs::create_dir_all(logs).and_then(|()| {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(logs.join("install.log"))?;
            writeln!(file, "{line}")
        });
        if written.is_err() {
            self.trace("account.install.log_failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_client_has_a_plan_on_every_os() {
        for os in [
            InstallPlatform::Linux,
            InstallPlatform::Macos,
            InstallPlatform::Windows,
        ] {
            for client in AccountClient::ALL {
                let plan = plan(client, os, "/bin/bash", None);
                assert!(plan.script_url.starts_with("https://"), "{client:?}");
                assert!(plan.command.contains("<script>"));
                assert!(plan.script_url.contains(&plan.source_host));
                assert!(!plan.files.is_empty());
                assert_eq!(
                    plan.command.starts_with("powershell"),
                    os == InstallPlatform::Windows
                );
            }
        }
    }

    #[test]
    fn the_plan_says_what_each_vendor_edits() {
        let edit = |client, os| plan(client, os, "/bin/bash", None).profile_edit;
        assert_eq!(
            edit(AccountClient::ClaudeCode, InstallPlatform::Linux),
            ProfileEdit::None
        );
        assert_eq!(
            edit(AccountClient::Codex, InstallPlatform::Macos),
            ProfileEdit::ShellProfile
        );
        assert_eq!(
            edit(AccountClient::QwenCode, InstallPlatform::Windows),
            ProfileEdit::UserPath
        );
        assert!(
            plan(
                AccountClient::Antigravity,
                InstallPlatform::Linux,
                "/bin/bash",
                None
            )
            .notes
            .contains(&InstallNote::NeedsSecretService)
        );
        assert!(
            plan(
                AccountClient::Antigravity,
                InstallPlatform::Macos,
                "/bin/zsh",
                None
            )
            .notes
            .contains(&InstallNote::ClearsQuarantine)
        );
        assert!(
            plan(
                AccountClient::QwenCode,
                InstallPlatform::Linux,
                "/bin/bash",
                None
            )
            .notes
            .contains(&InstallNote::AlibabaBucket)
        );
    }

    #[test]
    fn the_install_environment_loses_homes_and_keys_only() {
        let mut env = Environment::new();
        for name in [
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "QWEN_HOME",
            "ANTHROPIC_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "DASHSCOPE_API_KEY",
            "SOME_AUTH_TOKEN",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "AGY_ADC_AUTH",
            "CLAUDE_INSTALL_ALLOW_SUDO",
        ] {
            env.set(name, "value");
        }
        for name in ["HOME", "PATH", "XDG_CONFIG_HOME", "LANG"] {
            env.set(name, "value");
        }
        let cleaned = clean_environment(env);
        let mut left: Vec<String> = cleaned
            .names()
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["HOME", "LANG", "PATH", "XDG_CONFIG_HOME"]);
    }

    #[test]
    fn output_shows_what_a_terminal_would() {
        assert_eq!(clean_line(b"\x1b[32mok\x1b[0m done\r\n"), b"ok done");
        assert_eq!(clean_line(b"10%\r50%\r100%\n"), b"100%");
        assert_eq!(clean_line(b"\x1b]0;title\x07text\n"), b"text");
        assert_eq!(clean_line(b"a\x07b\tc\n"), b"ab\tc");
    }

    #[test]
    fn output_keeps_the_tail_and_a_whole_character_at_its_start() {
        let mut output = Output::default();
        let line = "é".repeat(100);
        for _ in 0..400 {
            output.push_line(line.as_bytes());
        }
        assert!(output.truncated);
        let text = output.text();
        assert!(text.len() <= OUTPUT_BYTES);
        assert!(!text.contains('\u{fffd}'));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn the_plan_names_the_profile_files_for_the_users_shell() {
        let files = |client, os, shell: &str| plan(client, os, shell, None).profile_files;
        use AccountClient::{Antigravity, ClaudeCode, Codex, QwenCode};
        use InstallPlatform::{Linux, Macos};
        // Codex's script picks by OS and shell, and `.profile` for another shell.
        assert_eq!(files(Codex, Linux, "/bin/bash"), ["~/.bashrc"]);
        assert_eq!(files(Codex, Linux, "/usr/bin/zsh"), ["~/.zshrc"]);
        assert_eq!(files(Codex, Macos, "/bin/zsh"), ["~/.zprofile"]);
        assert_eq!(files(Codex, Macos, "/bin/bash"), ["~/.bash_profile"]);
        assert_eq!(files(Codex, Linux, "/usr/bin/fish"), ["~/.profile"]);
        // Qwen's script knows bash, zsh and fish, and edits nothing for another shell.
        assert_eq!(files(QwenCode, Linux, "/bin/bash"), ["~/.bashrc"]);
        assert_eq!(files(QwenCode, Macos, "/bin/zsh"), ["~/.zshrc"]);
        assert_eq!(
            files(QwenCode, Linux, "/usr/bin/fish"),
            ["~/.config/fish/config.fish"]
        );
        assert!(files(QwenCode, Linux, "/bin/dash").is_empty());
        assert_eq!(
            plan(QwenCode, Linux, "/bin/dash", None).profile_edit,
            ProfileEdit::None
        );
        // Antigravity's `agy install` wrote all five in the E1 runs; Claude edits none.
        assert_eq!(files(Antigravity, Linux, "/bin/bash").len(), 5);
        assert!(files(ClaudeCode, Linux, "/bin/bash").is_empty());
    }

    #[test]
    fn qwens_bash_profile_follows_the_scripts_bashrc_or_bash_profile_rule() {
        let files = |home: &Path, shell: &str| {
            plan(
                AccountClient::QwenCode,
                InstallPlatform::Linux,
                shell,
                Some(home),
            )
            .profile_files
        };
        let home = |names: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            for name in names {
                fs::write(dir.path().join(name), "").unwrap();
            }
            dir
        };
        // Only `~/.bash_profile` exists: the script edits that one, and the plan names it.
        let only_profile = home(&[".bash_profile"]);
        assert_eq!(files(only_profile.path(), "/bin/bash"), ["~/.bash_profile"]);
        // `~/.bashrc` wins when it exists, with or without the other; neither gives `~/.bashrc`.
        assert_eq!(files(home(&[".bashrc"]).path(), "/bin/bash"), ["~/.bashrc"]);
        assert_eq!(
            files(home(&[".bashrc", ".bash_profile"]).path(), "/bin/bash"),
            ["~/.bashrc"]
        );
        assert_eq!(files(home(&[]).path(), "/bin/bash"), ["~/.bashrc"]);
        // The rule is the script's `-f`: a folder of that name is not a file.
        let folder = home(&[]);
        fs::create_dir(folder.path().join(".bashrc")).unwrap();
        fs::write(folder.path().join(".bash_profile"), "").unwrap();
        assert_eq!(files(folder.path(), "/bin/bash"), ["~/.bash_profile"]);
        // Only Bash is affected, and an unknown home gives the default.
        assert_eq!(files(only_profile.path(), "/bin/zsh"), ["~/.zshrc"]);
        assert_eq!(
            plan(
                AccountClient::QwenCode,
                InstallPlatform::Linux,
                "/bin/bash",
                None
            )
            .profile_files,
            ["~/.bashrc"]
        );
    }

    #[test]
    fn the_plan_lists_the_vendor_hosts_the_script_passes_through() {
        let others = |client, shell| plan(client, InstallPlatform::Linux, shell, None).other_hosts;
        assert_eq!(
            others(AccountClient::ClaudeCode, "/bin/bash"),
            ["downloads.claude.ai"]
        );
        assert_eq!(
            others(AccountClient::Codex, "/bin/bash"),
            ["releases.openai.com"]
        );
        assert_eq!(others(AccountClient::QwenCode, "/bin/bash"), ["github.com"]);
        // Every host a recipe allows is named by the plan: the source host or another host.
        for client in AccountClient::ALL {
            for os in [InstallPlatform::Linux, InstallPlatform::Windows] {
                let plan = plan(client, os, "/bin/bash", None);
                for host in recipe(client, os).hosts {
                    assert!(
                        *host == plan.source_host || plan.other_hosts.iter().any(|h| h == host),
                        "{client:?} {host}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_hop_must_stay_on_the_vendors_https_hosts() {
        let hops = Hops {
            vendor: vec!["claude.ai".into(), "downloads.claude.ai".into()],
            loopback: None,
        };
        let allows = |url: &str| hops.allows(&reqwest::Url::parse(url).unwrap());
        assert!(allows("https://claude.ai/install.sh"));
        assert!(allows(
            "https://DOWNLOADS.claude.ai/claude-code-releases/bootstrap.sh"
        ));
        assert!(!allows("https://example.com/install.sh"));
        assert!(!allows("https://claude.ai.example.com/install.sh"));
        assert!(!allows("https://notclaude.ai/install.sh"));
        assert!(!allows("http://claude.ai/install.sh"));
        assert!(!allows("https://claude.ai:8443/install.sh"));
        // A vendor name used as the user part of an address names the host after the at sign.
        assert!(!allows(&format!(
            "https://claude.ai{}evil.example/install.sh",
            '@'
        )));
        let test = Hops {
            vendor: vec!["claude.ai".into()],
            loopback: Some(("127.0.0.1".into(), 4000)),
        };
        let allows = |url: &str| test.allows(&reqwest::Url::parse(url).unwrap());
        assert!(allows("http://127.0.0.1:4000/install.sh"));
        assert!(!allows("http://127.0.0.1:4001/install.sh"));
        assert!(!allows("http://localhost:4000/install.sh"));
        assert!(!allows("https://claude.ai/install.sh"));
    }
}
