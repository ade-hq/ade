//! Vendor auth status is interpreted in memory. Only the typed sign-in state is persisted.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use ade_platform::{Environment, ExitStatus, LaunchSpec};
use chrono::DateTime;
use serde::Deserialize;

use super::{
    Result, agy_usage, claude_question, codex, detection, get, invalid, new_account,
    sign_in_mark::Mark,
    store_error, unusable,
    whole_run::{self, Output, Run, Turn},
};
use crate::{
    ipc::{error, internal},
    store::{AccountRecord, Change, Store},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            Account, AccountClient, AccountKind, AccountLimitWindow, AccountResult, AccountSignIn,
            CheckSignInResult, LimitSource, ProbeHomeArgs, ProbeHomeResult, SignInSource,
            SignInState, parse_limit_timestamp,
        },
        common::{ErrorCode, Principal},
        usage::UsageNoneWhy,
    },
};

const STATUS_BYTES: usize = 64 * 1024;
pub(super) const FRESH_MS: i64 = 10 * 60 * 1000;

/// What a check of the sign-in follows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// Somebody asked for it.
    Request,
    /// A registration can restore a reading even when the sign-in is unknown.
    Registration,
    /// A sign-in tab closed by the person or ended without a success code.
    Tab,
    /// A sign-in tab whose command ended with success.
    SignIn,
}

/// The check gave no answer that the core understands.
fn unknown(at: i64) -> AccountSignIn {
    AccountSignIn {
        checked_at: Some(timestamp(at)),
        ..AccountSignIn::default()
    }
}

/// Whether an account may take the folder of `row`: no other account has it, and it is not the
/// folder of a retired registration (accounts.md 2.3).
fn home_is_free(store: &Store, row: &AccountRecord) -> Result<()> {
    let taken = (store.accounts().map_err(store_error)?.into_iter())
        .find(|other| other.account.id != row.account.id && other.canonical == row.canonical);
    if let Some(other) = taken {
        return Err(error(
            ErrorCode::HomeTaken,
            "Another account has this home",
            false,
            serde_json::json!({"account_id": other.account.id}),
        ));
    }
    if store
        .retired_profile_identity(&row.file_id)
        .map_err(store_error)?
    {
        return Err(error(
            ErrorCode::Conflict,
            "This home belongs to a retired registration",
            false,
            serde_json::json!({"state": "profile_retired"}),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    config_directory: Option<String>,
    auth_method: Method,
    login_expires_at: Option<Expiry>,
    email: Option<String>,
    org_id: Option<serde_json::Value>,
    subscription_type: Option<String>,
}

/// The selected Claude subscription's owner, from a status answer in its canonical home.
/// This stays in memory, outside the stored sign-in and the wire.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ClaudeOwner {
    pub(crate) login: String,
    pub(crate) organization: uuid::Uuid,
}

impl Status {
    fn owner(&self, state: SignInState) -> Option<ClaudeOwner> {
        if state != SignInState::SignedIn || self.auth_method != Method::Subscription {
            return None;
        }
        let login = self.email.as_ref().filter(|email| {
            email.len() <= 254
                && !email.chars().any(char::is_whitespace)
                && email.split_once('@').is_some_and(|(name, domain)| {
                    !name.is_empty() && !domain.is_empty() && !domain.contains('@')
                })
        })?;
        Some(ClaudeOwner {
            login: login.clone(),
            organization: uuid::Uuid::parse_str(self.org_id.as_ref()?.as_str()?).ok()?,
        })
    }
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
    pub(super) fn account_registered(&self, account: &Account) {
        if reads_sign_in(account.client) {
            self.refresh_when(&account.id, After::Registration, reads_sign_in);
        }
    }

    /// The check after the person closes a sign-in tab. For Qwen Code it is the
    /// presence check, which may lift the mark of an expired sign-in (accounts.md 1.5).
    pub(crate) fn refresh_sign_in(&self, id: &str) {
        self.refresh_when(id, After::Tab, reads_sign_in);
    }

    /// The check after a sign-in tab whose command ended by itself. OpenCode 2's ends with 0 only
    /// when it stored a sign-in (accounts.md 1.5), and that is all ADE learns of it: to ask OpenCode
    /// takes one more server on the account. An end without a sign-in changes nothing.
    pub(crate) fn sign_in_tab_exited(&self, id: &str, status: Option<&ExitStatus>) {
        let stored = matches!(
            status,
            Some(ExitStatus::UnixCode { code: 0 } | ExitStatus::WindowsCode { code: 0 })
        );
        let after = if stored { After::SignIn } else { After::Tab };
        self.refresh_when(id, after, |client| {
            reads_sign_in(client) || (client == AccountClient::OpenCode2 && stored)
        });
    }

    fn refresh_when(&self, id: &str, after: After, reads: impl Fn(AccountClient) -> bool) {
        let at = now();
        let Some(store) = self.store_handle() else {
            return;
        };
        let row = {
            let store = store.lock().expect("store poisoned");
            let Ok(row) = get(&store, id) else {
                return;
            };
            if row.account.client == AccountClient::ClaudeCode
                && after == After::SignIn
                && self
                    .accounts
                    .proofs
                    .note_copy_owner(&store, &row, at, None)
                    .is_err()
            {
                self.trace("account.claude_copy_consent_revoke_failed");
                return;
            }
            row
        };
        if !reads(row.account.client) {
            return;
        }
        if row.account.client == AccountClient::ClaudeCode
            && matches!(after, After::Tab | After::SignIn)
        {
            self.accounts.proofs.login_ended(&row, at);
        }
        // A sign-in in the same folder can be another person's, and the check below may ask.
        if row.account.client == AccountClient::ClaudeCode && after == After::SignIn {
            self.forget_claude_models(&row.account.id);
        }
        match self.probe_sign_in(row, None, after) {
            Ok(result)
                if after == After::SignIn
                    && (result.account.client == AccountClient::ClaudeCode
                        || result.account.client == AccountClient::Codex
                            && result.account.limits.is_none())
                    && result.account.sign_in.state == SignInState::SignedIn =>
            {
                // The sign-in and the empty reading have been published. Use the ordinary
                // reader once, with its own folder lock and eligibility checks.
                let _ = self.read_account_limits(id);
            }
            Err(cause) if cause.code != ErrorCode::NotFound => {
                self.trace("account.sign_in_check_failed")
            }
            _ => {}
        }
    }

    pub(crate) fn check_sign_in(
        &self,
        id: &str,
        principal: Option<&Principal>,
    ) -> Result<CheckSignInResult> {
        let store = self.store_handle().ok_or_else(internal)?;
        let row = get(&store.lock().expect("store poisoned"), id)?;
        if !checks_sign_in(row.account.client) {
            return Err(error(
                ErrorCode::Unsupported,
                "Sign-in checks are unavailable for this client",
                false,
                serde_json::json!({"what": "account.check_sign_in"}),
            ));
        }
        let AccountResult { account } =
            self.probe_sign_in(row.clone(), principal, After::Request)?;
        let settings = self.settings_in_the_way(&row, &account.sign_in);
        Ok(CheckSignInResult { account, settings })
    }

    /// Take the folder now at the account's path as the account's own. The client's ordinary check
    /// runs on it first, and the folder's number is stored with the answer in one write, when
    /// `accept` agrees. Label, ceiling, default mark and the places in the plans stay.
    pub(super) fn rebind_home(
        &self,
        registered: &AccountRecord,
        principal: Option<&Principal>,
        accept: impl FnOnce(&AccountSignIn) -> bool,
    ) -> Result<Option<AccountResult>> {
        let client = registered.account.client;
        let home = self.inspect_home(
            &registered.account.home.path,
            client,
            "account.check_sign_in",
        )?;
        let mut snapshot = registered.clone();
        snapshot.account.home.canonical_path = Some(home.canonical.as_str().into());
        snapshot.account.home.location = home.location;
        snapshot.canonical = home.canonical;
        snapshot.file_id = home.file_id;
        if client == AccountClient::ClaudeCode {
            // It tells of the former folder. Of this one nothing is known yet.
            snapshot.account.sign_in = AccountSignIn::default();
        }
        let store = self.store_handle().ok_or_else(internal)?;
        home_is_free(&store.lock().expect("store poisoned"), &snapshot)?;
        // Qwen Code's check is the one after a registration: it may lift an expired mark, which
        // told of the former folder.
        let after = if client == AccountClient::QwenCode {
            After::Registration
        } else {
            After::Request
        };
        self.probe_registered(
            registered,
            snapshot,
            principal,
            after,
            (None, &mut None),
            accept,
        )
    }

    pub(super) fn refresh_before_launch(
        &self,
        row: AccountRecord,
        principal: Option<&Principal>,
    ) -> Result<()> {
        self.require_account_home(&row)?;
        // Claude Code: a start does not wait for the question that has to come first, so it goes
        // by what is stored (accounts.md 1.5).
        if !reads_sign_in(row.account.client)
            || row.account.client == AccountClient::ClaudeCode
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
        self.probe_sign_in(row, principal, After::Request)
            .map(|_| ())
    }

    #[cfg_attr(test, track_caller)]
    pub(super) fn probe_sign_in(
        &self,
        snapshot: AccountRecord,
        principal: Option<&Principal>,
        after: After,
    ) -> Result<AccountResult> {
        self.probe_sign_in_keeping_agy(snapshot, principal, after, None, &mut None)
    }

    #[cfg_attr(test, track_caller)]
    pub(super) fn probe_sign_in_keeping_agy(
        &self,
        snapshot: AccountRecord,
        principal: Option<&Principal>,
        after: After,
        keep: Option<&mut agy_usage::LaunchInspection>,
        fresh_reading: &mut Option<String>,
    ) -> Result<AccountResult> {
        let registered = snapshot.clone();
        self.probe_registered(
            &registered,
            snapshot,
            principal,
            after,
            (keep, fresh_reading),
            |_| true,
        )?
        .ok_or_else(internal)
    }

    /// `snapshot` is `registered`, or the same account with the folder it is about to get. `None`
    /// when `accept` turned the answer down; nothing is stored then.
    #[cfg_attr(test, track_caller)]
    fn probe_registered(
        &self,
        registered: &AccountRecord,
        snapshot: AccountRecord,
        principal: Option<&Principal>,
        after: After,
        (keep, fresh_reading): (
            Option<&mut agy_usage::LaunchInspection>,
            &mut Option<String>,
        ),
        accept: impl FnOnce(&AccountSignIn) -> bool,
    ) -> Result<Option<AccountResult>> {
        let rebinds =
            snapshot.canonical != registered.canonical || snapshot.file_id != registered.file_id;
        self.require_account_home(&snapshot)?;
        let started = now();
        // Antigravity's one run gives the sign-in and the windows together (accounts.md 1.5).
        let client = snapshot.account.client;
        let mut inspection = agy_usage::LaunchInspection::default();
        let (answer, windows) = if client == AccountClient::Antigravity {
            #[cfg(test)]
            if std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some() {
                eprintln!(
                    "ADE1170 wake agy_ask account={} caller={} thread={:?} asked_at={started}",
                    snapshot.account.id,
                    std::panic::Location::caller(),
                    std::thread::current().id(),
                );
            }
            agy_probe(
                self,
                &snapshot,
                started,
                keep.is_some().then_some(&mut inspection),
            )
        } else if rebinds && client == AccountClient::OpenCode2 {
            // It has no check (accounts.md 1.5), so what the sign-in tab learned stays.
            (Some(snapshot.account.sign_in.clone()), None)
        } else {
            (self.read_sign_in(&snapshot, false, after)?, None)
        };
        let replied = answer.is_some();
        let sign_in = match answer {
            Some(sign_in) => sign_in,
            // What is stored tells of the former folder.
            None if rebinds => unknown(now()),
            // A first check records its time. An ended sign-in tab can have changed the person.
            None if after != After::Request
                && matches!(client, AccountClient::Codex | AccountClient::Antigravity) =>
            {
                unknown(started)
            }
            None => {
                if client == AccountClient::Antigravity {
                    self.accounts.limits.note_agy(&snapshot.account.id, started);
                    if let Some(keep) = keep {
                        *keep = inspection;
                    }
                }
                let store = self.store_handle().ok_or_else(internal)?;
                let row = get(&store.lock().expect("store poisoned"), &snapshot.account.id)?;
                #[cfg(test)]
                if client == AccountClient::Antigravity
                    && std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some()
                {
                    let store = store.lock().expect("store poisoned");
                    let id = &snapshot.account.id;
                    eprintln!(
                        "ADE1170 wake agy_reply account={id} thread={:?} asked_at={started} \
                         at={} result=silent stored_at={:?} stored_asked_at={:?}",
                        std::thread::current().id(),
                        now(),
                        store.limits_stored_at(id).ok().flatten(),
                        store.limits_asked_at(id).ok().flatten(),
                    );
                }
                return Ok(Some(AccountResult {
                    account: self.account_view(row),
                }));
            }
        };
        if !accept(&sign_in) {
            return Ok(None);
        }
        let store = self.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        let _pass = principal
            .map(|principal| self.lan.fence.pass(principal))
            .transpose()
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut row = get(&store, &snapshot.account.id)?;
        self.require_account_home(&snapshot)?;
        if rebinds {
            home_is_free(&store, &snapshot)?;
        } else {
            self.require_account_home(&row)?;
        }
        let at = now();
        // Keep observations from the current home and auth kind, in probe-start order.
        // A restoration resets the observation before starting its own check.
        if row.account.kind != snapshot.account.kind
            || row.canonical != registered.canonical
            || !row.file_id.same_object(&registered.file_id)
            || if rebinds {
                // The row's times tell of the former folder. But a person recorded meanwhile is
                // not the one this answer was compared with.
                row.account.sign_in.identity != registered.account.sign_in.identity
            } else {
                match &row.account.sign_in.checked_at {
                    Some(checked) => sign_in.checked_at.as_ref().is_some_and(|at| checked >= at),
                    None => row.updated_at != snapshot.updated_at,
                }
            }
        {
            #[cfg(test)]
            if client == AccountClient::Antigravity
                && std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some()
            {
                let id = &snapshot.account.id;
                eprintln!(
                    "ADE1170 wake agy_reply account={id} thread={:?} asked_at={started} \
                     at={at} result=stale stored_at={:?} stored_asked_at={:?}",
                    std::thread::current().id(),
                    store.limits_stored_at(id).ok().flatten(),
                    store.limits_asked_at(id).ok().flatten(),
                );
            }
            return Ok(Some(AccountResult {
                account: self.account_view(row),
            }));
        }
        if rebinds {
            row.canonical = snapshot.canonical;
            row.file_id = snapshot.file_id;
            row.account.home.canonical_path = snapshot.account.home.canonical_path;
            row.account.home.location = snapshot.account.home.location;
        }
        let sign_in = if row.account.client == AccountClient::ClaudeCode {
            claude_question::still_lost(&row.account.sign_in, sign_in)
        } else {
            sign_in
        };
        // Claude Code gives no identity. A successful login always starts a new reading.
        // On other tab endings the check's own question can already have saved fresh numbers.
        let fresh = after == After::Tab
            && row.account.limits != snapshot.account.limits
            && row.account.limits.as_ref().is_some_and(|reading| {
                reading.source == LimitSource::ClaudeUsageControl
                    && parse_limit_timestamp(&reading.read_at).is_some_and(|given| given >= started)
            });
        // The home signed out, signed in or changed identity: the stored
        // reading may be another sign-in's, so the gates wait for a new one
        // (accounts.md 4.3, 4.4).
        let tab_ended = matches!(after, After::Tab | After::SignIn);
        let changed = row.account.sign_in.state != sign_in.state
            || row.account.sign_in.identity != sign_in.identity
            || row.account.sign_in.method != sign_in.method
            || client == AccountClient::ClaudeCode && tab_ended && !fresh
            // A matching method alone cannot identify the person who logged in.
            || client == AccountClient::Codex
                && tab_ended
                && (row.account.sign_in.identity.is_none() || sign_in.identity.is_none())
            // A plan that is never asked again gets its question after a new sign-in.
            || after == After::SignIn
                && matches!(
                    row.limit_failure,
                    Some((UsageNoneWhy::ClaudePlanUnsupported, _))
                );
        let limit_terms = crate::tasks::ended::limit_account_terms(&row);
        let silent = sign_in.state == SignInState::Unknown
            && (!replied || client == AccountClient::ClaudeCode);
        let claude_login = client == AccountClient::ClaudeCode
            && after == After::SignIn
            && sign_in.state == SignInState::SignedIn;
        let prior_sign_in = &row.account.sign_in;
        let pace_binding_changed = rebinds
            || claude_login
            || tab_ended && client == AccountClient::Codex && changed
            || sign_in.state == SignInState::SignedIn
                && (prior_sign_in.identity.is_some() && prior_sign_in.identity != sign_in.identity
                    || prior_sign_in.method.is_some() && prior_sign_in.method != sign_in.method);
        row.charges
            .observe_sign_in(&row.account, &sign_in, silent, rebinds || claude_login);
        row.account.sign_in = sign_in;
        self.require_account_home(&row)?;
        if client == AccountClient::Antigravity {
            // A complete report replaces the windows. Authentication required clears them.
            let observation = agy_usage::credits_at(row.canonical.as_path())
                .is_ok_and(|on| on)
                .then(|| super::extra_usage::Observation::antigravity_credits_on(started));
            if let Some(windows) = windows {
                let reading =
                    self.accounts
                        .limits
                        .reading(LimitSource::AgyUsage, windows, true, at);
                let read_at = reading.read_at.clone();
                if store
                    .save_limit_answer_and_charges(
                        &mut row,
                        reading,
                        None,
                        (started, at),
                        observation,
                    )
                    .map_err(store_error)?
                {
                    *fresh_reading = Some(read_at);
                }
            } else {
                row.charges.evidence.program = observation;
                row.charges.contradicted |= observation.is_some();
                store
                    .save_account_limits(&mut row, None, at)
                    .map_err(store_error)?;
            }
        } else if changed {
            store
                .save_account_limits(&mut row, None, at)
                .map_err(store_error)?;
        }
        row.charges
            .reconcile(&mut row.account, at, self.accounts.limits.fresh_ms);
        row.touch(now());
        store
            .change_accounts(&[Change::PutAccount(&row)])
            .map_err(store_error)?;
        #[cfg(test)]
        if client == AccountClient::Antigravity
            && std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some()
        {
            let id = &row.account.id;
            eprintln!(
                "ADE1170 wake agy_reply account={id} thread={:?} asked_at={started} \
                 at={at} result=committed fresh={} stored_at={:?} stored_asked_at={:?}",
                std::thread::current().id(),
                fresh_reading.is_some(),
                store.limits_stored_at(id).ok().flatten(),
                store.limits_asked_at(id).ok().flatten(),
            );
        }
        if pace_binding_changed || crate::pick::pace::signed_out(&row, at) {
            store.discard_account_pace(&row.account.id);
        }
        if changed {
            self.accounts.model_catalogs.unbind_api(&row.account.id);
        }
        if let Some(keep) = keep {
            *keep = inspection;
        }
        Ok(Some(AccountResult {
            account: self.publish_account_with_limit_answer(&store, row, limit_terms),
        }))
    }

    /// The client's own answer for the home of `row`, run now. `show_who`
    /// keeps Claude Code's e-mail and plan for display; a stored account
    /// discards them (1.5), and Codex's identity is stored as before. `None`: no usable answer.
    fn read_sign_in(
        &self,
        row: &AccountRecord,
        show_who: bool,
        after: After,
    ) -> Result<Option<AccountSignIn>> {
        let at = now();
        let after_tab = after != After::Request;
        let sign_in = match row.account.client {
            AccountClient::ClaudeCode => {
                let told = self.check_claude_sign_in(row, show_who, after == After::SignIn)?;
                return Ok(match after {
                    After::Request => told.filter(|answer| answer.state != SignInState::Unknown),
                    After::Registration => told,
                    After::Tab | After::SignIn => Some(told.unwrap_or_else(|| unknown(at))),
                });
            }
            AccountClient::Codex => {
                let told = codex::sign_in(&self.platform, row, self.accounts.vendor_timeout, at);
                if let Some(live) = told
                    .as_ref()
                    .filter(|live| live.state != SignInState::Unknown)
                {
                    self.client_told(row, live, None);
                }
                told
            }
            AccountClient::QwenCode => Some(qwen_presence(row, at, after_tab)),
            AccountClient::Antigravity => agy_probe(self, row, at, None).0,
            // Only `sign_in_tab_exited` comes here with it: its tab stored a sign-in.
            AccountClient::OpenCode2 => after_tab.then(|| AccountSignIn {
                state: SignInState::Configured,
                source: SignInSource::CredentialPresent,
                checked_at: Some(timestamp(at)),
                ..AccountSignIn::default()
            }),
        };
        Ok(sign_in)
    }

    /// The sign-in a folder holds, asked of the client before any account
    /// exists for it (accounts.md 2.2). Nothing is stored. The folder is
    /// treated as a subscription home, so the variables that would outrank
    /// its stored sign-in are removed (1.7).
    pub(crate) fn probe_home(&self, args: &ProbeHomeArgs) -> Result<ProbeHomeResult> {
        if !checks_sign_in(args.client) {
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
        let store = self.store_handle().ok_or_else(internal)?;
        let registered = {
            let store = store.lock().expect("store poisoned");
            let registered = store
                .accounts()
                .map_err(store_error)?
                .into_iter()
                .find(|row| {
                    row.account.client == args.client
                        && (row.canonical == home.canonical || row.account.home.path == args.path)
                });
            if registered.is_none()
                && !self.plain_history_allowed(
                    &store.history_accounts().map_err(store_error)?,
                    args.client,
                    home.canonical.as_path(),
                )
            {
                return Err(invalid("/args/path", "home_changed"));
            }
            registered
        };
        if let Some(registered) = &registered {
            self.require_account_home(registered)?;
            if registered.canonical != home.canonical
                || !registered.file_id.same_object(&home.file_id)
            {
                return Err(unusable(&registered.account.id, "home_changed"));
            }
        }
        let row = new_account(
            args.client,
            String::new(),
            AccountKind::Subscription,
            home,
            now(),
        );
        let binding = registered.as_ref().unwrap_or(&row);
        self.require_account_home(binding)?;
        let sign_in = self
            .read_sign_in(&row, true, After::Request)?
            .unwrap_or_else(|| unknown(now()));
        self.require_account_home(binding)?;
        Ok(ProbeHomeResult { sign_in })
    }

    /// The qualified program, with `env` made the account's.
    fn opencode_sign_in_program(&self, home: &Path, env: &mut Environment) -> Result<PathBuf> {
        crate::agents::opencode::prepare_home(&self.platform, home).map_err(|_| internal())?;
        *env = crate::agents::opencode::sign_in_environment(std::mem::take(env), home);
        crate::claude::LaunchAccount::qualified_opencode(&self.platform, home, env)
            .map(|(program, _)| program)
    }

    /// The answer of `claude auth status` in `cwd` or in the home of `row`, asked at once: beside an
    /// introduced client, and where the client has just proved the sign-in, lost it or made it.
    /// Everybody else goes by `claude_status`. Nothing is stored. The client is never cut off, since
    /// it can be renewing the sign-in: `None` when it goes on after the time a check may take, and
    /// when the client that it ran beside has left before the answer.
    pub(super) fn claude_status_now(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
    ) -> Option<AccountSignIn> {
        let until = Instant::now() + self.accounts.vendor_timeout;
        self.claude_status_until(row, show_who, cwd, turn, until)
    }

    pub(super) fn claude_status_until(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
        until: Instant,
    ) -> Option<AccountSignIn> {
        self.claude_status_with_owner(row, show_who, cwd, turn, until)
            .map(|(sign_in, _)| sign_in)
    }

    /// A live ownership question in the same working directory as the resumed client.
    pub(crate) fn claude_resume_owner(
        &self,
        row: &AccountRecord,
        cwd: &Path,
    ) -> Option<ClaudeOwner> {
        if row.account.client != AccountClient::ClaudeCode {
            return None;
        }
        let turn = self.claude_turn(row)?;
        let until = Instant::now() + self.accounts.vendor_timeout;
        self.claude_status_with_owner(row, false, Some(cwd), turn, until)?
            .1
    }

    fn claude_status_with_owner(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
        until: Instant,
    ) -> Option<(AccountSignIn, Option<ClaudeOwner>)> {
        let (at, mark) = (now(), self.sign_in_mark(row));
        let output = match self.claude_status_command(row, cwd) {
            None => None,
            Some(spec) => {
                let run = whole_run::run(
                    &self.platform,
                    &spec,
                    None,
                    STATUS_BYTES,
                    turn,
                    until,
                    |_| {},
                );
                match run {
                    Run::Ended(output, _, turn) if turn.kept() => output,
                    Run::Ended(..) => return None,
                    Run::Held(..) | Run::GoesOn => return None,
                }
            }
        };
        let mut told = output.and_then(|output| self.told_by_status(row, at, show_who, &output));
        if let Some((live, owner)) = &mut told {
            let broke = live.state == SignInState::SignedOut
                || (live.state == SignInState::SignedIn
                    && live.method.as_deref().is_some_and(|method| {
                        method != Method::None.name() && method != Method::Subscription.name()
                    }));
            if (broke || owner.is_some())
                && self.note_claude_copy_login(row, at, owner.as_ref()) != Some(true)
            {
                *owner = None;
            }
            self.client_told(row, live, Some(mark));
        }
        Some(told.unwrap_or_else(|| (unknown(at), None)))
    }

    fn note_claude_copy_login(
        &self,
        observed: &AccountRecord,
        at: i64,
        owner: Option<&ClaudeOwner>,
    ) -> Option<bool> {
        let handle = self.store_handle()?;
        let store = handle.lock().expect("store poisoned");
        let current = get(&store, &observed.account.id).ok()?;
        if current.canonical != observed.canonical
            || !current.file_id.same_object(&observed.file_id)
            || current
                .account
                .sign_in
                .checked_at
                .as_deref()
                .and_then(parse_limit_timestamp)
                .is_some_and(|checked| checked > at)
        {
            return None;
        }
        self.accounts
            .proofs
            .note_copy_owner(&store, &current, at, owner)
            .ok()
    }

    /// Remembers the answer, and for Claude Code how the sign-in looked before the question. The
    /// windows get the account where it shows another payer now.
    pub(super) fn client_told(
        &self,
        row: &AccountRecord,
        live: &AccountSignIn,
        mark: Option<Mark>,
    ) {
        if !self.accounts.proofs.told(row, live, mark) {
            return;
        }
        let Some(store) = self.store_handle() else {
            return;
        };
        let store = store.lock().expect("store poisoned");
        if let Ok(current) = super::get(&store, &row.account.id)
            && current.file_id == row.file_id
        {
            self.publish_account(current, false);
        }
    }

    /// Whether the program that answers `claude auth status` is not there at all. With no
    /// environment to look in, that is not known.
    pub(super) fn claude_missing(&self) -> bool {
        let client = AccountClient::ClaudeCode;
        let base = self.platform.shells.base_environment(false);
        base.is_ok_and(|base| detection::missing(&self.platform, client, &base.env))
    }

    fn claude_status_command(&self, row: &AccountRecord, cwd: Option<&Path>) -> Option<LaunchSpec> {
        let home = row.canonical.as_path();
        self.check_account_home(row).ok()?;
        let mut env = self.platform.shells.base_environment(false).ok()?.env;
        let program = detection::program(&self.platform, AccountClient::ClaudeCode, &env)?;
        super::launch::apply_environment(&mut env, row);
        self.check_account_home(row).ok()?;
        Some(LaunchSpec {
            program,
            args: vec!["auth".into(), "status".into()],
            cwd: cwd.unwrap_or(home).to_owned(),
            env,
            tag: format!("account.check_sign_in:{}", uuid::Uuid::now_v7()),
            sandbox: None,
        })
    }

    fn told_by_status(
        &self,
        row: &AccountRecord,
        at: i64,
        show_who: bool,
        output: &Output,
    ) -> Option<(AccountSignIn, Option<ClaudeOwner>)> {
        self.check_account_home(row).ok()?;
        let code = output.code?;
        let status: Status = serde_json::from_slice(&output.bytes).ok()?;
        let reported = self
            .platform
            .paths
            .canonicalize(Path::new(status.config_directory.as_deref()?))
            .ok();
        if reported.as_ref() != Some(&row.canonical) {
            self.trace("account.claude_config_directory_mismatch");
            return None;
        }
        let expiry = match status.login_expires_at.as_ref() {
            Some(expiry) => Some(expiry.millis()?),
            None => None,
        };
        let state = match code {
            0 if expiry.is_some_and(|expires| expires <= at) => SignInState::Expired,
            0 => SignInState::SignedIn,
            1 => SignInState::SignedOut,
            _ => return None,
        };
        let owner = status.owner(state);
        Some((
            AccountSignIn {
                state,
                source: SignInSource::VendorStatus,
                method: Some(status.auth_method.name().into()),
                identity: status.email.filter(|value| show_who && value.len() <= 254),
                plan: status
                    .subscription_type
                    .filter(|value| show_who && value.len() <= 64),
                expires_at: expiry.map(timestamp),
                checked_at: Some(timestamp(at)),
            },
            owner,
        ))
    }

    pub(crate) fn sign_in_account(&self, store: &Store, id: &str) -> Result<AccountRecord> {
        let row = get(store, id)?;
        self.require_account_home(&row)?;
        super::require_launch_available(row.account.client, "account.sign_in")?;
        if !signs_in_by_tab(&row.account) {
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
        Ok(row)
    }

    pub(crate) fn account_login_command(
        &self,
        binding: &crate::wire::accounts::AccountBinding,
        env: &mut Environment,
    ) -> Result<(PathBuf, &'static [&'static str])> {
        let args = login_args(binding.client).ok_or_else(internal)?;
        if binding.client == AccountClient::OpenCode2 {
            let store = self.store_handle().ok_or_else(internal)?;
            let account =
                self.sign_in_account(&store.lock().expect("store poisoned"), &binding.account_id)?;
            let program = self.opencode_sign_in_program(account.canonical.as_path(), env)?;
            return Ok((program, args));
        }
        let program = detection::program(&self.platform, binding.client, env)
            .ok_or_else(|| unusable(&binding.account_id, "client_not_installed"))?;
        Ok((program, args))
    }
}

/// Whether the client's own sign-in sets this account up. OpenCode's one command takes a provider's
/// sign-in or its key, so there the kind says only who pays (accounts.md 1.8).
fn signs_in_by_tab(account: &Account) -> bool {
    account.client == AccountClient::OpenCode2 || !account.has_no_plan()
}

fn login_args(client: AccountClient) -> Option<&'static [&'static str]> {
    match client {
        AccountClient::ClaudeCode => Some(&["auth", "login"]),
        AccountClient::Codex => Some(&["login"]),
        // The owner types `/auth` in the tab (accounts.md 1.8).
        AccountClient::QwenCode => Some(&[]),
        AccountClient::OpenCode2 => Some(&["--standalone", "auth", "login"]),
        AccountClient::Antigravity => None,
    }
}

/// Clients whose own status command `account.check_sign_in` and `account.probe_home` run.
fn checks_sign_in(client: AccountClient) -> bool {
    matches!(
        client,
        AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::Antigravity
    )
}

/// Clients whose sign-in the core reads on its own: those above, and Qwen Code by the presence of
/// its credential file (accounts.md 1.5).
fn reads_sign_in(client: AccountClient) -> bool {
    checks_sign_in(client) || client == AccountClient::QwenCode
}

/// Antigravity's sign-in and reading from one run of `agy usage --json` (accounts.md 1.5, 4.1):
/// a complete report is `signed_in` with its windows. The explicit authentication error gives
/// `unknown` with no windows. A failed check supplies neither. The report names no account.
fn agy_probe(
    service: &Service,
    row: &AccountRecord,
    at: i64,
    keep: Option<&mut agy_usage::LaunchInspection>,
) -> (Option<AccountSignIn>, Option<Vec<AccountLimitWindow>>) {
    let mut inspection = agy_usage::LaunchInspection::default();
    let collect = keep.is_some();
    let answer = agy_usage::inspect(
        &service.platform,
        row,
        service.accounts.vendor_timeout,
        collect.then_some(&mut inspection.proof),
        collect.then_some(&mut inspection.version),
        true,
    );
    if let Some(keep) = keep {
        inspection.unanswered = answer.is_none()
            && inspection
                .version
                .as_ref()
                .is_some_and(agy_usage::LaunchVersion::supports_subscription_proof);
        *keep = inspection;
    }
    match answer {
        Some(agy_usage::Answer::Windows(windows)) => (
            Some(AccountSignIn {
                state: SignInState::SignedIn,
                source: SignInSource::VendorStatus,
                checked_at: Some(timestamp(at)),
                ..AccountSignIn::default()
            }),
            Some(windows),
        ),
        Some(agy_usage::Answer::AuthenticationRequired) => (Some(unknown(at)), None),
        None => (None, None),
    }
}

/// Qwen Code's sign-in from the files alone (accounts.md 1.5): `configured` while the home holds
/// `oauth_creds.json`, `unknown` without it. The file is never opened. A mark that a session set
/// (`expired`, source `session`) stays, except that the check after the sign-in tab lifts it when
/// the file was written after the mark was set.
fn qwen_presence(row: &AccountRecord, at: i64, after_tab: bool) -> AccountSignIn {
    let file = fs::metadata(row.canonical.as_path().join("oauth_creds.json"))
        .ok()
        .filter(fs::Metadata::is_file);
    let marked = &row.account.sign_in;
    if marked.state == SignInState::Expired && marked.source == SignInSource::Session {
        let written_after = file
            .as_ref()
            .and_then(|metadata| metadata.modified().ok())
            .zip(
                marked
                    .checked_at
                    .as_deref()
                    .and_then(|value| DateTime::parse_from_rfc3339(value).ok()),
            )
            .is_some_and(|(written, marked_at)| {
                DateTime::<chrono::Utc>::from(written) > marked_at.to_utc()
            });
        if !(after_tab && written_after) {
            return marked.clone();
        }
    }
    let (state, source) = if file.is_some() {
        (SignInState::Configured, SignInSource::CredentialPresent)
    } else {
        (SignInState::Unknown, SignInSource::None)
    };
    AccountSignIn {
        state,
        source,
        checked_at: Some(timestamp(at)),
        ..AccountSignIn::default()
    }
}

/// What `account.sign_in` records in the `env_names` of the tab it opens. The prefix `ADE_` is
/// reserved, so no caller's `env` can write it (core-ipc 4.5.3), and the name goes where the
/// terminal's other stored data goes, so it outlives the process (accounts.md 1.8).
pub(crate) const SIGN_IN_MARK: &str = "ADE_ACCOUNT_SIGN_IN";

/// Whether `row` is the sign-in tab of an account of `client`. Qwen Code's tab runs a bare `qwen`,
/// which a role or the owner's own tab runs too, so only the mark says it (accounts.md 1.8), and
/// OpenCode 2 has two program names. Claude Code's and Codex's tabs are told by their command,
/// which no other tab runs.
pub(crate) fn is_account_login(client: AccountClient, row: &crate::store::TerminalRecord) -> bool {
    if matches!(client, AccountClient::QwenCode | AccountClient::OpenCode2) {
        return row.env_names.iter().any(|name| name == SIGN_IN_MARK);
    }
    login_args(client).is_some_and(|args| {
        row.shell.args == args
            && Path::new(&row.shell.program)
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(client.program()))
    })
}

#[cfg(test)]
mod tests {
    use std::{
        fs::File,
        time::{Duration, UNIX_EPOCH},
    };

    use ade_platform::fake::{self, FakeConfig};
    use tempfile::TempDir;

    use super::*;
    use crate::wire::accounts::{
        AccountHome, AccountOverage, HomeLocation, HomeOrigin, HomeState, Projection,
    };

    /// 2026-12-09, in milliseconds.
    const MARKED: i64 = 1_796_855_000_000;

    /// A stored Qwen Code account whose home is `<root>/home`, with `sign_in` as its stored state.
    fn qwen_row(root: &TempDir, sign_in: AccountSignIn) -> AccountRecord {
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let home = root.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let canonical = platform.paths.canonicalize(&home).unwrap();
        AccountRecord {
            account: Account {
                id: "01a254bc-f780-7003-8003-5eed00000003".into(),
                client: AccountClient::QwenCode,
                label: "Qwen".into(),
                kind: AccountKind::Subscription,
                limit_ceiling_percent: None,
                overage: AccountOverage::Unknown,
                extra_charges: None,
                antigravity_google_cloud: false,
                home: AccountHome {
                    path: home.to_str().unwrap().into(),
                    canonical_path: Some(canonical.as_str().into()),
                    location: HomeLocation::Elsewhere,
                    origin: HomeOrigin::Adopted,
                    state: HomeState::Ok,
                    changed: false,
                    signed_in_as: None,
                },
                is_default: false,
                sign_in,
                limits: None,
                ceiling: None,
                projection: Projection::None,
                projection_state: None,
                created_at: timestamp(MARKED),
                updated_at: timestamp(MARKED),
            },
            limit_failure: None,
            charges: Default::default(),
            file_id: platform.paths.file_id(&home).unwrap(),
            canonical,
            sole_writer_confirmed_at: None,
            created_at: MARKED,
            updated_at: MARKED,
            removed_at: None,
            profile_retired: false,
        }
    }

    /// What the adapter stores when a session ends with the vendor's sign-in message.
    fn expired_mark() -> AccountSignIn {
        AccountSignIn {
            state: SignInState::Expired,
            source: SignInSource::Session,
            checked_at: Some(timestamp(MARKED)),
            ..AccountSignIn::default()
        }
    }

    /// `<home>/oauth_creds.json` with content that is not a credential, last written `offset_ms`
    /// after the mark.
    fn credential_file(row: &AccountRecord, offset_ms: i64) {
        let file = File::create(row.canonical.as_path().join("oauth_creds.json")).unwrap();
        let written = UNIX_EPOCH + Duration::from_millis((MARKED + offset_ms) as u64);
        file.set_modified(written).unwrap();
    }

    /// Event: the person saves an OpenCode account as an API key, the choice for a provider's key,
    /// and presses its sign-in.
    #[test]
    fn a_key_or_credit_is_set_up_in_the_tab_of_opencode_alone() {
        let root = tempfile::tempdir().unwrap();
        let mut account = qwen_row(&root, AccountSignIn::default()).account;
        for client in [
            AccountClient::ClaudeCode,
            AccountClient::Codex,
            AccountClient::QwenCode,
            AccountClient::OpenCode2,
        ] {
            account.client = client;
            for (kind, opens) in [
                (AccountKind::Subscription, true),
                (AccountKind::ApiKey, client == AccountClient::OpenCode2),
                (AccountKind::Prepaid, client == AccountClient::OpenCode2),
            ] {
                account.kind = kind;
                assert_eq!(signs_in_by_tab(&account), opens, "{client:?} {kind:?}");
            }
        }
    }

    #[test]
    fn a_home_without_the_credential_file_is_unknown() {
        let root = tempfile::tempdir().unwrap();
        let row = qwen_row(&root, AccountSignIn::default());
        let read = qwen_presence(&row, MARKED, false);
        assert_eq!(
            (read.state, read.source),
            (SignInState::Unknown, SignInSource::None)
        );
        assert_eq!(read.checked_at, Some(timestamp(MARKED)));
        // A folder of that name is not a credential.
        fs::create_dir(row.canonical.as_path().join("oauth_creds.json")).unwrap();
        let read = qwen_presence(&row, MARKED, false);
        assert_eq!(read.state, SignInState::Unknown);
    }

    #[test]
    fn the_credential_file_makes_the_sign_in_configured_and_nothing_more() {
        let root = tempfile::tempdir().unwrap();
        let row = qwen_row(&root, AccountSignIn::default());
        credential_file(&row, -60_000);
        let read = qwen_presence(&row, MARKED, false);
        assert_eq!(
            (read.state, read.source),
            (SignInState::Configured, SignInSource::CredentialPresent)
        );
        // The file is not read, so nothing of the person or the plan is known.
        assert_eq!(
            (read.method, read.identity, read.plan, read.expires_at),
            (None, None, None, None)
        );
    }

    #[test]
    fn a_mark_from_a_session_stays_through_every_check_but_one() {
        let root = tempfile::tempdir().unwrap();
        let row = qwen_row(&root, expired_mark());
        // The file is older than the mark: the sign-in it holds is the one that expired.
        credential_file(&row, -60_000);
        for after_tab in [false, true] {
            assert_eq!(
                qwen_presence(&row, MARKED + 1_000, after_tab),
                expired_mark()
            );
        }
        // A newer file is not enough for a check that no sign-in tab ended.
        credential_file(&row, 60_000);
        assert_eq!(qwen_presence(&row, MARKED + 1_000, false), expired_mark());
        // The check after the sign-in tab lifts the mark.
        let read = qwen_presence(&row, MARKED + 120_000, true);
        assert_eq!(
            (read.state, read.source),
            (SignInState::Configured, SignInSource::CredentialPresent)
        );
        assert_eq!(read.checked_at, Some(timestamp(MARKED + 120_000)));
    }

    #[test]
    fn a_sign_in_tab_that_wrote_no_file_leaves_the_mark() {
        let root = tempfile::tempdir().unwrap();
        let row = qwen_row(&root, expired_mark());
        assert_eq!(qwen_presence(&row, MARKED + 1_000, true), expired_mark());
    }

    #[test]
    fn only_qwen_code_has_a_sign_in_tab_without_a_status_check() {
        for client in [
            AccountClient::ClaudeCode,
            AccountClient::Codex,
            AccountClient::Antigravity,
        ] {
            assert!(checks_sign_in(client) && reads_sign_in(client));
        }
        assert!(!checks_sign_in(AccountClient::QwenCode));
        assert!(reads_sign_in(AccountClient::QwenCode));
        assert_eq!(login_args(AccountClient::QwenCode), Some(&[][..]));
        assert!(login_args(AccountClient::Antigravity).is_none());
    }
}
