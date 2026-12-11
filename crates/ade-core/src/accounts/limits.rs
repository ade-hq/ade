//! Account-level readings from admitted adapter reports and one-shot probes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

use chrono::DateTime;
use serde_json::{Number, Value};

use super::{Result, claude_usage, codex, get, store_error};
use crate::{
    ipc::internal,
    store::{Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::accounts::{
        AccountClient, AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict,
        ReadLimitsResult, SignInSource, SignInState,
    },
};

pub(crate) struct Policy {
    pub(crate) room_percent: u8,
    pub(crate) fresh_ms: i64,
    pub(crate) min_interval_ms: i64,
    probes: Mutex<HashMap<String, Weak<Mutex<()>>>>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            room_percent: 90,
            fresh_ms: 300_000,
            min_interval_ms: 60_000,
            probes: Mutex::default(),
        }
    }
}

impl Policy {
    fn probe_lock(&self, id: &str) -> Arc<Mutex<()>> {
        let mut probes = self.probes.lock().expect("account probes poisoned");
        probes.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = probes.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        probes.insert(id.into(), Arc::downgrade(&lock));
        lock
    }

    fn reading(
        &self,
        source: LimitSource,
        windows: Vec<AccountLimitWindow>,
        complete: bool,
        at: i64,
    ) -> AccountLimitReading {
        let verdict = if windows.iter().any(|window| {
            window.reached || used(window).is_some_and(|used| used > f64::from(self.room_percent))
        }) {
            LimitVerdict::Full
        } else if complete
            && !windows.is_empty()
            && windows.iter().all(|window| used(window).is_some())
        {
            LimitVerdict::Room
        } else {
            LimitVerdict::Unknown
        };
        let mut reading = AccountLimitReading {
            source,
            read_at: timestamp(at),
            verdict,
            windows,
        };
        self.refresh_verdict(&mut reading, at, false);
        reading
    }

    pub(super) fn refresh_verdict(
        &self,
        reading: &mut AccountLimitReading,
        at: i64,
        for_move: bool,
    ) {
        reading.verdict = reading.verdict_at(at, for_move.then_some(self.fresh_ms));
    }
}

impl Service {
    pub(crate) fn read_account_limits(&self, id: &str) -> Result<ReadLimitsResult> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let lock = self.accounts.limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let (row, source) = {
            let mut store = handle.lock().expect("store poisoned");
            let mut row = get(&store, id)?;
            let at = now();
            let source = match row.account.client {
                AccountClient::Codex => LimitSource::CodexAppServer,
                AccountClient::ClaudeCode => {
                    if store.has_live_claude_account(id).map_err(store_error)? {
                        return Ok(self.limit_result(id, row.account.limits, at));
                    }
                    if store
                        .claude_usage_probe_blocked(id, claude_usage::VERSION)
                        .map_err(store_error)?
                        || !claude_usage::eligible(&row)
                    {
                        if store
                            .save_account_limits(&mut row, None, at)
                            .map_err(store_error)?
                        {
                            self.publish_account(row, false);
                        }
                        return Ok(self.limit_result(id, None, at));
                    }
                    LimitSource::ClaudeUsageCommand
                }
                _ => return Ok(self.limit_result(id, row.account.limits, at)),
            };
            let cached = row.account.limits.as_ref().is_some_and(|reading| {
                reading.source == source
                    && reading
                        .age_ms(at)
                        .is_some_and(|age| age < self.accounts.limits.min_interval_ms)
            });
            if cached {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            (row, source)
        };

        let timeout = self.accounts.vendor_timeout;
        let (windows, block_probe) = if source == LimitSource::ClaudeUsageCommand {
            match claude_usage::read_limits(&self.platform, &row, timeout) {
                Some(claude_usage::Outcome::Reading(windows)) => (Some(windows), false),
                Some(claude_usage::Outcome::Block) => (None, true),
                None => (None, false),
            }
        } else {
            (
                Some(
                    codex::read_limits(&self.platform, &row, timeout).filter(|windows| {
                        windows.len() <= 32
                            && windows.iter().all(|window| {
                                window.name.chars().count() <= 64
                                    && window.window_minutes != Some(0)
                            })
                    }),
                ),
                false,
            )
        };
        let mut store = handle.lock().expect("store poisoned");
        // An intervening statusline update can supersede a reading while the
        // reason to block the idle probe still applies.
        if block_probe {
            store
                .block_claude_usage_probe(id, claude_usage::VERSION)
                .map_err(store_error)?;
        }
        let mut current = get(&store, id)?;
        let at = now();
        // A reading taken across a sign-in change belongs to neither sign-in.
        let same_home = current.file_id == row.file_id
            && current.canonical == row.canonical
            && current.account.sign_in.state == row.account.sign_in.state
            && current.account.sign_in.identity == row.account.sign_in.identity;
        let superseded = source == LimitSource::ClaudeUsageCommand
            && (current.account.kind != row.account.kind
                || current.account.sign_in != row.account.sign_in
                || current.account.limits != row.account.limits
                || store.has_live_claude_account(id).map_err(store_error)?);
        if same_home && !superseded {
            let reading = windows.map(|windows| {
                let complete = windows.is_some();
                self.accounts
                    .limits
                    .reading(source, windows.unwrap_or_default(), complete, at)
            });
            if store
                .save_account_limits(&mut current, reading, at)
                .map_err(store_error)?
            {
                self.publish_account(current.clone(), false);
            }
        }
        Ok(self.limit_result(id, current.account.limits, at))
    }

    fn limit_result(
        &self,
        id: &str,
        mut reading: Option<AccountLimitReading>,
        at: i64,
    ) -> ReadLimitsResult {
        if let Some(reading) = &mut reading {
            self.accounts.limits.refresh_verdict(reading, at, false);
        }
        ReadLimitsResult {
            account_id: id.into(),
            reading,
        }
    }

    pub(crate) fn record_claude_limits(
        &self,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        payload: &serde_json::Map<String, Value>,
        at: i64,
    ) -> std::result::Result<Option<String>, StoreError> {
        let Some(rate_limits) = payload
            .get("rate_limits")
            .and_then(Value::as_object)
            .filter(|limits| !limits.is_empty())
        else {
            return Ok(None);
        };
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(None);
        };
        let Some(mut row) = store.account(&binding.account_id)? else {
            return Ok(None);
        };
        let (windows, complete) = claude_windows(rate_limits);
        let reading =
            self.accounts
                .limits
                .reading(LimitSource::ClaudeStatusline, windows, complete, at);
        if !store.save_account_limits(&mut row, Some(reading), at)? {
            return Ok(None);
        }
        let id = row.account.id.clone();
        self.publish_account(row, false);
        // The caller checks the gates of 4.4 for the generations on this account.
        Ok(Some(id))
    }
}

impl Service {
    /// What an admitted Qwen Code report says about the account the generation runs under
    /// (adapters.md 6.4; accounts.md 1.5 and 4.1).
    pub(crate) fn record_qwen_effect(
        &self,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        effect: crate::agents::qwen::Effect,
        at: i64,
    ) -> std::result::Result<(), StoreError> {
        use crate::agents::qwen::Effect;

        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(());
        };
        let Some(mut row) = store.account(&binding.account_id)? else {
            return Ok(());
        };
        if row.account.client != AccountClient::QwenCode {
            return Ok(());
        }
        let changed = match effect {
            Effect::QuotaExhausted => {
                // The 402 carries no reset time that the CLI keeps (adapters.md 6.4).
                let window = AccountLimitWindow {
                    name: "quota".into(),
                    used_percent: None,
                    resets_at: None,
                    window_minutes: None,
                    reached: true,
                };
                let reading = self.accounts.limits.reading(
                    LimitSource::QwenQuotaError,
                    vec![window],
                    true,
                    at,
                );
                store.save_account_limits(&mut row, Some(reading), at)?
            }
            Effect::SignInExpired => {
                let mut sign_in = row.account.sign_in.clone();
                sign_in.state = SignInState::Expired;
                sign_in.source = SignInSource::Session;
                sign_in.checked_at = Some(timestamp(at));
                store.save_account_sign_in(&mut row, sign_in, at)?
            }
        };
        if changed {
            self.publish_account(row, false);
        }
        Ok(())
    }
}

fn claude_windows(rate_limits: &serde_json::Map<String, Value>) -> (Vec<AccountLimitWindow>, bool) {
    let mut windows = Vec::new();
    let mut complete = true;
    for name in ["five_hour", "seven_day", "spend_limit"] {
        let Some(body) = rate_limits.get(name) else {
            continue;
        };
        let Some(body) = body.as_object() else {
            complete = false;
            continue;
        };
        let mut used_percent = body
            .get("used_percentage")
            .and_then(Value::as_number)
            .cloned();
        let mut reached = false;
        match used_percent.as_ref().and_then(Number::as_f64) {
            Some(value) if name == "spend_limit" && value > 100.0 => {
                used_percent = Some(Number::from(100));
                reached = true;
            }
            Some(value) if (0.0..=100.0).contains(&value) => reached = value == 100.0,
            _ => used_percent = None,
        }
        let resets_at = body
            .get("resets_at")
            .and_then(Value::as_i64)
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
            .map(|reset| timestamp(reset.timestamp_millis()));
        complete &= !body.contains_key("resets_at") || resets_at.is_some();
        windows.push(AccountLimitWindow {
            name: name.into(),
            used_percent,
            resets_at,
            window_minutes: None,
            reached,
        });
    }
    complete &= rate_limits.len() == windows.len();
    (windows, complete)
}

fn used(window: &AccountLimitWindow) -> Option<f64> {
    window.used_percent.as_ref().and_then(Number::as_f64)
}
