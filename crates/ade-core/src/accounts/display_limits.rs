//! Vendor reads for the usage view. Only a Claude model-call block is stored.

use std::time::Instant;

use ade_platform::{CanonicalPath, FileId};

use super::{agy_usage, claude_usage, codex, sign_in_mark::Mark, versions, whole_run};
use crate::{
    agents::opencode::quota,
    store::AccountRecord,
    supervisor::{Service, now},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, AccountSignIn, LimitSource,
            SignInState, parse_limit_timestamp,
        },
        usage::UsageNoneWhy,
    },
};

const MINUTE: i64 = 60_000;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    folder: CanonicalPath,
    file: FileId,
    sign_in: AccountSignIn,
    client: AccountClient,
    kind: AccountKind,
}

impl Scope {
    pub(crate) fn of(row: &AccountRecord) -> Self {
        let mut sign_in = row.account.sign_in.clone();
        // A successful sign-in check can advance its time without changing the sign-in.
        sign_in.checked_at = None;
        Self {
            folder: row.canonical.clone(),
            file: row.file_id.clone(),
            sign_in,
            client: row.account.client,
            kind: row.account.kind,
        }
    }

    pub(crate) fn client(&self) -> AccountClient {
        self.client
    }

    pub(crate) fn matches(&self, row: &AccountRecord) -> bool {
        *self == Self::of(row)
    }
}

pub(crate) enum Sample {
    Deferred(i64),
    Working(Scope),
    Answered(Scope, AccountLimitReading),
    Failed(Scope, UsageNoneWhy),
}

impl Service {
    pub(crate) fn visible_limits_interval(&self) -> i64 {
        let fresh = self.accounts.limits.fresh_ms;
        fresh
            .saturating_sub((fresh / 5).min(MINUTE))
            .max(self.accounts.limits.min_interval_ms)
    }

    pub(crate) fn sample_visible_limits(&self, id: &str) -> Sample {
        let at = now();
        let defer = Sample::Deferred(at + MINUTE);
        let Ok(codex_read) = self.begin_codex_quota_read() else {
            return defer;
        };
        let Some(handle) = self.store_handle() else {
            return defer;
        };
        let probe = self.accounts.limits.probe_lock(id);
        let Ok(_probe) = probe.try_lock() else {
            return Sample::Deferred(at + 5_000);
        };
        let (row, scope, endpoint) = {
            let store = handle.lock().expect("store poisoned");
            let Ok(Some(row)) = store.account(id) else {
                return defer;
            };
            if row.account.client != AccountClient::Codex {
                drop(codex_read);
            }
            let scope = Scope::of(&row);
            self.usage.visible.observe_account(&row, &scope, at);
            if row.account.kind != AccountKind::Subscription
                || matches!(
                    row.account.sign_in.state,
                    SignInState::SignedOut | SignInState::Expired
                )
                || row.account.client == AccountClient::QwenCode
            {
                return defer;
            }
            let asked = store
                .limits_last_question(id)
                .ok()
                .flatten()
                .into_iter()
                .chain(store.limits_stored_at(id).ok().flatten())
                .map(|last| last.saturating_add(self.accounts.limits.min_interval_ms));
            let fresh = row
                .account
                .limits
                .as_ref()
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
                .map(|read| read.saturating_add(self.visible_limits_interval()));
            if let Some(due) = asked.chain(fresh).max().filter(|due| *due > at) {
                return Sample::Deferred(due);
            }
            let endpoint = (row.account.client == AccountClient::OpenCode2)
                .then(|| self.pty.opencode_endpoint(&store, id))
                .flatten();
            (row, scope, endpoint)
        };
        if self.require_account_home(&row).is_err() || !self.usage.visible.wants(id) {
            return defer;
        }
        let result = match row.account.client {
            AccountClient::ClaudeCode => self.sample_visible_claude(&row, &scope),
            AccountClient::Codex => {
                let Ok((report, _)) = codex::read_report(self, &row, None) else {
                    return defer;
                };
                let windows = report.map(|report| report.windows).filter(|windows| {
                    !windows.is_empty()
                        && windows.len() <= 32
                        && windows.iter().all(|window| {
                            window.name.chars().count() <= 64 && window.window_minutes != Some(0)
                        })
                });
                match windows {
                    Some(windows) => Sample::Answered(
                        scope.clone(),
                        self.accounts.limits.reading(
                            LimitSource::CodexAppServer,
                            windows,
                            true,
                            now(),
                        ),
                    ),
                    None => Sample::Failed(scope.clone(), UsageNoneWhy::CodexNoWindows),
                }
            }
            AccountClient::Antigravity => match agy_usage::display_usage(self, &row) {
                Some(agy_usage::Answer::Windows(windows)) => Sample::Answered(
                    scope.clone(),
                    self.accounts
                        .limits
                        .reading(LimitSource::AgyUsage, windows, true, now()),
                ),
                Some(agy_usage::Answer::AuthenticationRequired) => {
                    Sample::Failed(scope.clone(), UsageNoneWhy::SignedOut)
                }
                None => Sample::Failed(scope.clone(), UsageNoneWhy::AgyNoWindows),
            },
            AccountClient::OpenCode2 => {
                let Some(endpoint) = endpoint else {
                    return defer;
                };
                let answer = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|runtime| runtime.block_on(endpoint.quota()))
                    .map(|data| quota::answer(data, now()));
                match answer {
                    Ok(quota::Answer::Windows(reading)) => Sample::Answered(scope.clone(), reading),
                    Ok(quota::Answer::NoWindows) => return defer,
                    _ => Sample::Failed(scope.clone(), UsageNoneWhy::NoReading),
                }
            }
            AccountClient::QwenCode => return defer,
        };
        let current = handle
            .lock()
            .expect("store poisoned")
            .account(id)
            .ok()
            .flatten();
        if current.is_some_and(|current| {
            scope.matches(&current) && self.require_account_home(&current).is_ok()
        }) {
            result
        } else {
            Sample::Deferred(now() + 5_000)
        }
    }

    fn sample_visible_claude(&self, row: &AccountRecord, scope: &Scope) -> Sample {
        let id = row.account.id.as_str();
        let later = || Sample::Deferred(now() + MINUTE);
        if claude_usage::unavailable(row).is_some() {
            return later();
        }
        let Some(handle) = self.store_handle() else {
            return later();
        };
        {
            let store = handle.lock().expect("store poisoned");
            if !self.pty.claude_account_idle(&store, id).unwrap_or(false) {
                return Sample::Working(scope.clone());
            }
        }
        let until = Instant::now() + self.accounts.vendor_timeout;
        let question = claude_usage::prepare(&self.platform, row, |program, env| {
            versions::verified_program(
                self,
                AccountClient::ClaudeCode,
                program.to_owned(),
                env,
                until.saturating_duration_since(Instant::now()),
            )
        });
        let question = match question {
            Ok(question) => question,
            Err(UsageNoneWhy::ClaudeVersionUnsupported) => {
                return Sample::Failed(scope.clone(), UsageNoneWhy::ClaudeVersionUnsupported);
            }
            Err(why) => return Sample::Failed(scope.clone(), why),
        };
        let Some(turn) = self
            .accounts
            .folders
            .try_enter_idle(row.canonical.as_path())
        else {
            return Sample::Deferred(now() + 5_000);
        };
        if !self.usage.visible.wants(id) || self.require_account_home(row).is_err() {
            return later();
        }
        let mark = self.sign_in_mark(row);
        {
            let store = handle.lock().expect("store poisoned");
            if !store
                .account(id)
                .ok()
                .flatten()
                .is_some_and(|current| scope.matches(&current))
                || store
                    .claude_usage_probe_blocked(id, &question.version)
                    .unwrap_or(true)
            {
                return later();
            }
            if !self.pty.claude_account_idle(&store, id).unwrap_or(false) {
                return Sample::Working(scope.clone());
            }
        }
        let state = self.claude_state_file(row);
        let asked = now();
        let look: whole_run::Look = {
            let state = state.clone();
            Box::new(move |output: &[u8], last| {
                claude_usage::after_answer(output, &state, asked, last)
            })
        };
        let late = {
            let service = self.self_weak.get().cloned();
            let (id, scope, state, mark, version) = (
                id.to_owned(),
                scope.clone(),
                state.clone(),
                mark.clone(),
                question.version.clone(),
            );
            move |(output, proof)| {
                if let Some(service) = service.and_then(|service| service.upgrade()) {
                    let answer = claude_usage::answer_after(Some(output), proof, &state, asked);
                    if let Sample::Answered(scope, reading) =
                        service.display_claude_answer(&id, &scope, &mark, &version, answer)
                    {
                        service.keep_late_visible_limits(&id, asked, scope, reading);
                    }
                }
            }
        };
        match whole_run::run(
            &self.platform,
            &question.spec,
            Some(whole_run::Input {
                frame: claude_usage::CONTROL_REQUEST,
                sent: None,
                look,
                introduces: false,
                follow: None,
            }),
            claude_usage::OUTPUT_BYTES,
            turn,
            until,
            late,
        ) {
            whole_run::Run::Ended(output, proof, _turn) => self.display_claude_answer(
                id,
                scope,
                &mark,
                &question.version,
                claude_usage::answer_after(output, proof, &state, asked),
            ),
            whole_run::Run::Held(output, given) => self.display_claude_answer(
                id,
                scope,
                &mark,
                &question.version,
                claude_usage::answer_given(Some(output), asked, |_| given),
            ),
            whole_run::Run::GoesOn => Sample::Failed(scope.clone(), UsageNoneWhy::ClaudeNoAnswer),
        }
    }

    fn display_claude_answer(
        &self,
        id: &str,
        scope: &Scope,
        mark: &Mark,
        version: &str,
        answer: claude_usage::Answer,
    ) -> Sample {
        let defer = || Sample::Deferred(now() + MINUTE);
        let Some(handle) = self.store_handle() else {
            return defer();
        };
        let current = {
            let mut store = handle.lock().expect("store poisoned");
            let Ok(Some(current)) = store.account(id) else {
                return defer();
            };
            if current.canonical != scope.folder
                || current.file_id != scope.file
                || current.account.client != scope.client
                || self.require_account_home(&current).is_err()
            {
                return defer();
            }
            // A model call applies to this account home and version even if the sign-in changed.
            if matches!(
                &answer.outcome,
                claude_usage::Outcome::Block(UsageNoneWhy::ClaudeModelCall)
            ) && store.block_claude_usage_probe(id, version).is_err()
            {
                return Sample::Failed(scope.clone(), UsageNoneWhy::ClaudeProbeFailed);
            }
            current
        };
        if !scope.matches(&current) || !mark.is_still(&self.sign_in_mark(&current)) {
            return defer();
        }
        let saved_at = current
            .account
            .limits
            .as_ref()
            .and_then(|reading| parse_limit_timestamp(&reading.read_at));
        match (answer.outcome, answer.read_at) {
            (claude_usage::Outcome::Reading(source, windows), Some(at))
                if !windows.is_empty() && saved_at.is_none_or(|saved| saved < at) =>
            {
                Sample::Answered(
                    scope.clone(),
                    self.accounts.limits.reading(source, windows, true, at),
                )
            }
            (claude_usage::Outcome::Block(why) | claude_usage::Outcome::Unavailable(why), _) => {
                Sample::Failed(scope.clone(), why)
            }
            _ => Sample::Failed(scope.clone(), UsageNoneWhy::ClaudeNoAnswer),
        }
    }
}
