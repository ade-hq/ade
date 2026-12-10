//! Account-level readings from admitted adapter reports and one-shot probes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

use chrono::DateTime;
use serde_json::{Number, Value};

use super::{Result, codex, get, store_error};
use crate::{
    ipc::internal,
    store::{Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::accounts::{
        AccountClient, AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict,
        ReadLimitsResult,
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
            window.reached || used(window).is_some_and(|used| used >= f64::from(self.room_percent))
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
        let too_old = for_move && age(reading, at).is_none_or(|age| age >= self.fresh_ms);
        let reset_passed = reading.verdict == LimitVerdict::Room
            && reading.windows.iter().any(|window| {
                window
                    .resets_at
                    .as_deref()
                    .is_some_and(|reset| parse_time(reset).is_none_or(|reset| reset < at))
            });
        if too_old || reset_passed {
            reading.verdict = LimitVerdict::Unknown;
        }
    }
}

impl Service {
    pub(crate) fn read_account_limits(&self, id: &str) -> Result<ReadLimitsResult> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let lock = self.accounts.limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let row = {
            let mut store = handle.lock().expect("store poisoned");
            let mut row = get(&store, id)?;
            let at = now();
            // Idle probing is deferred until the vendor command is qualified.
            if row.account.client == AccountClient::ClaudeCode
                && row.account.limits.is_some()
                && !store.has_live_claude_account(id).map_err(store_error)?
            {
                store
                    .save_account_limits(&mut row, None, at)
                    .map_err(store_error)?;
                self.publish_account(row, false);
                return Ok(self.limit_result(id, None, at));
            }
            let cached = row.account.limits.as_ref().is_some_and(|reading| {
                age(reading, at).is_some_and(|age| age > self.accounts.limits.min_interval_ms)
            });
            if row.account.client != AccountClient::Codex || cached {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            row
        };

        let windows = codex::read_limits(&self.platform, &row, self.accounts.vendor_timeout)
            .filter(|windows| {
                windows.len() <= 32
                    && windows.iter().all(|window| {
                        window.name.chars().count() <= 64 && window.window_minutes != Some(0)
                    })
            });
        let mut store = handle.lock().expect("store poisoned");
        let mut current = get(&store, id)?;
        let at = now();
        if current.file_id == row.file_id && current.canonical == row.canonical {
            let complete = windows.is_some();
            let reading = self.accounts.limits.reading(
                LimitSource::CodexAppServer,
                windows.unwrap_or_default(),
                complete,
                at,
            );
            store
                .save_account_limits(&mut current, Some(reading), at)
                .map_err(store_error)?;
            self.publish_account(current.clone(), false);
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
    ) -> std::result::Result<(), StoreError> {
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(());
        };
        let Some(mut row) = store.account(&binding.account_id)? else {
            return Ok(());
        };
        let (windows, complete) = claude_windows(payload.get("rate_limits"));
        let reading =
            self.accounts
                .limits
                .reading(LimitSource::ClaudeStatusline, windows, complete, at);
        store.save_account_limits(&mut row, Some(reading), at)?;
        self.publish_account(row, false);
        Ok(())
    }
}

fn claude_windows(rate_limits: Option<&Value>) -> (Vec<AccountLimitWindow>, bool) {
    let Some(rate_limits) = rate_limits.and_then(Value::as_object) else {
        return (Vec::new(), false);
    };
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
                used_percent = Some(Number::from(99));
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

fn parse_time(value: &str) -> Option<i64> {
    Some(DateTime::parse_from_rfc3339(value).ok()?.timestamp_millis())
}

fn age(reading: &AccountLimitReading, at: i64) -> Option<i64> {
    Some(at.saturating_sub(parse_time(&reading.read_at)?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn room_requires_a_complete_reading_with_known_unspent_windows() {
        let policy = Policy::default();
        let now = 1_800_000_000_000;
        let cases = [
            ("no windows", json!({}), LimitVerdict::Unknown),
            ("absent rate limits", Value::Null, LimitVerdict::Unknown),
            (
                "threshold with independently absent windows",
                json!({"five_hour":{"used_percentage":90,"resets_at":1_800_000_001}}),
                LimitVerdict::Room,
            ),
            (
                "any window above the threshold",
                json!({"five_hour":{"used_percentage":14},"seven_day":{"used_percentage":91}}),
                LimitVerdict::Full,
            ),
            (
                "at the cap with a missing sibling percentage",
                json!({"five_hour":{"used_percentage":100},"seven_day":{}}),
                LimitVerdict::Full,
            ),
            (
                "reported window with no percentage",
                json!({"five_hour":{"used_percentage":20},"seven_day":{}}),
                LimitVerdict::Unknown,
            ),
            (
                "unreadable sibling window",
                json!({"five_hour":{"used_percentage":20},"seven_day":"invalid"}),
                LimitVerdict::Unknown,
            ),
            (
                "expired reset",
                json!({"five_hour":{"used_percentage":20,"resets_at":1_799_999_999}}),
                LimitVerdict::Unknown,
            ),
            (
                "bad reset",
                json!({"five_hour":{"used_percentage":20,"resets_at":"invalid"}}),
                LimitVerdict::Unknown,
            ),
        ];
        let actual = cases.each_ref().map(|(case, payload, _)| {
            let (windows, complete) = claude_windows(Some(payload));
            (
                *case,
                policy
                    .reading(LimitSource::ClaudeStatusline, windows, complete, now)
                    .verdict,
            )
        });
        let expected = cases.each_ref().map(|(case, _, verdict)| (*case, *verdict));
        assert_eq!(actual, expected);
    }

    #[test]
    fn move_reading_can_age_out_before_the_window_resets() {
        let policy = Policy::default();
        let now = 1_800_000_000_000;
        let payload = json!({"five_hour":{"used_percentage":20,"resets_at":1_800_000_600}});
        let (windows, complete) = claude_windows(Some(&payload));
        let mut reading = policy.reading(LimitSource::ClaudeStatusline, windows, complete, now);
        policy.refresh_verdict(&mut reading, now + policy.fresh_ms, true);
        assert_eq!(reading.verdict, LimitVerdict::Room);
        policy.refresh_verdict(&mut reading, now + policy.fresh_ms + 1, false);
        assert_eq!(reading.verdict, LimitVerdict::Room);
        policy.refresh_verdict(&mut reading, now + policy.fresh_ms + 1, true);
        assert_eq!(reading.verdict, LimitVerdict::Unknown);
    }
}
