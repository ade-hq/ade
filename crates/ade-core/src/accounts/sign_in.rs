//! Vendor auth status is interpreted in memory. Only the typed sign-in state is persisted.

use std::path::{Path, PathBuf};

use ade_platform::{Environment, LaunchSpec};
use chrono::DateTime;
use serde::Deserialize;

use super::{
    Result, codex, detection, get, home_state, invalid, new_account, store_error, unusable,
    vendor_output,
};
use crate::{
    ipc::{error, internal},
    store::{AccountRecord, Change, Store},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            Account, AccountClient, AccountKind, AccountResult, AccountSignIn, HomeState,
            ProbeHomeArgs, ProbeHomeResult, SignInSource, SignInState,
        },
        common::{ErrorCode, Principal},
    },
};

const STATUS_BYTES: u64 = 64 * 1024;
const FRESH_MS: i64 = 10 * 60 * 1000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    config_directory: Option<String>,
    auth_method: Method,
    login_expires_at: Option<Expiry>,
    email: Option<String>,
    subscription_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expiry {
    Rfc3339(String),
    UnixMillis(i64),
}

impl Expiry {
    fn millis(&self) -> Option<i64> {
        match self {
            Self::Rfc3339(value) => {
                Some(DateTime::parse_from_rfc3339(value).ok()?.timestamp_millis())
            }
            Self::UnixMillis(value) => DateTime::from_timestamp_millis(*value).map(|_| *value),
        }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
enum Method {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "claude.ai")]
    Subscription,
    #[serde(rename = "oauth_token")]
    OAuthToken,
    #[serde(rename = "api_key")]
    ApiKey,
    #[serde(rename = "api_key_helper")]
    ApiKeyHelper,
    #[serde(rename = "third_party")]
    ThirdParty,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Subscription => "claude.ai",
            Self::OAuthToken => "oauth_token",
            Self::ApiKey => "api_key",
            Self::ApiKeyHelper => "api_key_helper",
            Self::ThirdParty => "third_party",
        }
    }
}

impl Service {
    pub(super) fn account_registered(&self, account: Account) {
        if login_args(account.client).is_some() {
            self.refresh_sign_in(&account.id);
        }
    }

    pub(crate) fn refresh_sign_in(&self, id: &str) {
        if let Err(cause) = self.check_sign_in(id, None)
            && cause.code != ErrorCode::NotFound
        {
            self.trace("account.sign_in_check_failed");
        }
    }

    pub(crate) fn check_sign_in(
        &self,
        id: &str,
        principal: Option<&Principal>,
    ) -> Result<AccountResult> {
        let store = self.store_handle().ok_or_else(internal)?;
        let row = get(&store.lock().expect("store poisoned"), id)?;
        if login_args(row.account.client).is_none() {
            return Err(error(
                ErrorCode::Unsupported,
                "Sign-in checks are unavailable for this client",
                false,
                serde_json::json!({"what": "account.check_sign_in"}),
            ));
        }
        self.probe_sign_in(row, principal)
    }

    pub(super) fn refresh_before_launch(
        &self,
        row: AccountRecord,
        principal: &Principal,
    ) -> Result<()> {
        if login_args(row.account.client).is_none()
            || row
                .account
                .sign_in
                .checked_at
                .as_deref()
                .is_some_and(|value| {
                    DateTime::parse_from_rfc3339(value)
                        .is_ok_and(|at| now().saturating_sub(at.timestamp_millis()) < FRESH_MS)
                })
        {
            return Ok(());
        }
        self.probe_sign_in(row, Some(principal)).map(|_| ())
    }

    fn probe_sign_in(
        &self,
        snapshot: AccountRecord,
        principal: Option<&Principal>,
    ) -> Result<AccountResult> {
        let sign_in = self.read_sign_in(&snapshot, false);
        let store = self.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        let _pass = principal
            .map(|principal| self.lan.fence.pass(principal))
            .transpose()
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut row = get(&store, &snapshot.account.id)?;
        let at = now();
        // Keep observations from the current home and auth kind, in probe-start order.
        // A restoration resets the observation before starting its own check.
        if row.account.kind != snapshot.account.kind
            || row.canonical != snapshot.canonical
            || row.file_id != snapshot.file_id
            || match &row.account.sign_in.checked_at {
                Some(checked) => sign_in.checked_at.as_ref().is_some_and(|at| checked >= at),
                None => row.updated_at != snapshot.updated_at,
            }
        {
            return Ok(AccountResult {
                account: self.account_view(row),
            });
        }
        // The home signed out, signed in or changed identity: the stored
        // reading may be another sign-in's, so the gates wait for a new one
        // (accounts.md 4.3, 4.4).
        let changed = row.account.sign_in.state != sign_in.state
            || row.account.sign_in.identity != sign_in.identity;
        row.account.sign_in = sign_in;
        if changed {
            store
                .save_account_limits(&mut row, None, at)
                .map_err(store_error)?;
        }
        row.touch(now());
        store
            .change_accounts(&[Change::PutAccount(&row)])
            .map_err(store_error)?;
        Ok(AccountResult {
            account: self.publish_account(row, false),
        })
    }

    /// The client's own answer for the home of `row`, run now. `show_who`
    /// keeps Claude Code's e-mail and plan for display; a stored account
    /// discards them (1.5), and Codex's identity is stored as before.
    fn read_sign_in(&self, row: &AccountRecord, show_who: bool) -> AccountSignIn {
        let at = now();
        match row.account.client {
            AccountClient::ClaudeCode => self.claude_status(row, at, show_who, None),
            AccountClient::Codex => {
                codex::sign_in(&self.platform, row, self.accounts.vendor_timeout, at)
            }
            _ => None,
        }
        .unwrap_or_else(|| AccountSignIn {
            checked_at: Some(timestamp(at)),
            ..AccountSignIn::default()
        })
    }

    /// The sign-in a folder holds, asked of the client before any account
    /// exists for it (accounts.md 2.2). Nothing is stored. The folder is
    /// treated as a subscription home, so the variables that would outrank
    /// its stored sign-in are removed (1.7).
    pub(crate) fn probe_home(&self, args: &ProbeHomeArgs) -> Result<ProbeHomeResult> {
        if login_args(args.client).is_none() {
            return Err(error(
                ErrorCode::Unsupported,
                "Sign-in checks are unavailable for this client",
                false,
                serde_json::json!({"what": "account.probe_home"}),
            ));
        }
        let home = self.inspect_home(&args.path, args.client, "account.probe_home")?;
        // Running a client in a folder can write its state files there, so
        // only a folder the owner was offered is asked (accounts.md 2.2).
        if !self.is_home_candidate(args.client, &home.canonical) {
            return Err(invalid("/args/path", "not_a_candidate"));
        }
        let row = new_account(
            args.client,
            String::new(),
            AccountKind::Subscription,
            home,
            now(),
        );
        Ok(ProbeHomeResult {
            sign_in: self.read_sign_in(&row, true),
        })
    }

    /// The sign-in Claude Code reports for the home of `row` when it runs in
    /// `cwd`, where a settings file of the project can change it (accounts.md
    /// 5.3 check 4). Nothing is stored.
    pub(crate) fn live_claude_sign_in(&self, row: &AccountRecord, cwd: &Path) -> AccountSignIn {
        let at = now();
        self.claude_status(row, at, false, Some(cwd))
            .unwrap_or_else(|| AccountSignIn {
                checked_at: Some(timestamp(at)),
                ..AccountSignIn::default()
            })
    }

    fn claude_status(
        &self,
        row: &AccountRecord,
        at: i64,
        show_who: bool,
        cwd: Option<&Path>,
    ) -> Option<AccountSignIn> {
        let home = row.canonical.as_path();
        if home_state(home) != HomeState::Ok {
            return None;
        }
        let mut env = self.platform.shells.base_environment(false).ok()?.env;
        let program = detection::program(&self.platform, AccountClient::ClaudeCode, &env)?;
        super::launch::apply_environment(&mut env, row);
        let (code, bytes) = vendor_output(
            &self.platform,
            &LaunchSpec {
                program,
                args: vec!["auth".into(), "status".into()],
                cwd: cwd.unwrap_or(home).to_owned(),
                env,
                tag: format!("account.check_sign_in:{}", uuid::Uuid::now_v7()),
                sandbox: None,
            },
            self.accounts.vendor_timeout,
            STATUS_BYTES,
        )?;
        let status: Status = serde_json::from_slice(&bytes).ok()?;
        let reported = self
            .platform
            .paths
            .canonicalize(Path::new(&status.config_directory?))
            .ok();
        if reported.as_ref() != Some(&row.canonical) {
            self.trace("account.claude_config_directory_mismatch");
            return None;
        }
        let expiry = match status.login_expires_at {
            Some(expiry) => Some(expiry.millis()?),
            None => None,
        };
        let state = match code {
            0 if expiry.is_some_and(|expires| expires <= at) => SignInState::Expired,
            0 => SignInState::SignedIn,
            1 => SignInState::SignedOut,
            _ => return None,
        };
        Some(AccountSignIn {
            state,
            source: SignInSource::VendorStatus,
            method: Some(status.auth_method.name().into()),
            identity: status.email.filter(|value| show_who && value.len() <= 254),
            plan: status
                .subscription_type
                .filter(|value| show_who && value.len() <= 64),
            expires_at: expiry.map(timestamp),
            checked_at: Some(timestamp(at)),
        })
    }

    pub(crate) fn sign_in_account(&self, store: &Store, id: &str) -> Result<AccountRecord> {
        let row = get(store, id)?;
        if row.account.kind != AccountKind::Subscription
            || matches!(
                row.account.sign_in.method.as_deref(),
                Some("apiKey" | "api_key" | "api_key_helper" | "third_party")
            )
        {
            return Err(invalid("/args/account_id", "owner_setup"));
        }
        if login_args(row.account.client).is_none() {
            return Err(error(
                ErrorCode::Unsupported,
                "Sign-in tabs are unavailable for this client",
                false,
                serde_json::json!({"what": "account.sign_in"}),
            ));
        }
        if home_state(row.canonical.as_path()) != HomeState::Ok {
            return Err(unusable(id, "home_missing"));
        }
        Ok(row)
    }

    pub(crate) fn account_login_command(
        &self,
        binding: &crate::wire::accounts::AccountBinding,
        env: &Environment,
    ) -> Result<(PathBuf, &'static [&'static str])> {
        let args = login_args(binding.client).ok_or_else(internal)?;
        let program = detection::program(&self.platform, binding.client, env)
            .ok_or_else(|| unusable(&binding.account_id, "client_not_installed"))?;
        Ok((program, args))
    }
}

fn login_args(client: AccountClient) -> Option<&'static [&'static str]> {
    match client {
        AccountClient::ClaudeCode => Some(&["auth", "login"]),
        AccountClient::Codex => Some(&["login"]),
        _ => None,
    }
}

pub(crate) fn is_account_login(
    client: AccountClient,
    shell: &crate::wire::terminals::Shell,
) -> bool {
    login_args(client).is_some_and(|args| {
        shell.args == args
            && Path::new(&shell.program)
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(client.program()))
    })
}
