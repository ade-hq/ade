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
    pick::{Purpose, Room},
    store::{AccountRecord, Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::accounts::{
        AccountClient, AccountLimitReading, AccountLimitWindow, AccountSignIn, LimitSource,
        LimitVerdict, ReadLimitsResult, SignInSource, SignInState, parse_limit_timestamp,
    },
    wire::usage::UsageNoneWhy,
};

/// The version used by the legacy block fixture.
#[cfg(test)]
pub(crate) const CLAUDE_USAGE_VERSION: &str = "2.1.341";

/// What the probe tests before it runs anything: the platform, the sign-in method, the home
/// and the managed settings files (usage.md 2.2).
pub(crate) fn claude_probe_unavailable(row: &AccountRecord) -> Option<UsageNoneWhy> {
    claude_usage::unavailable(row)
}

pub(crate) struct Policy {
    pub(crate) room_percent: Room,
    pub(crate) fresh_ms: i64,
    pub(crate) min_interval_ms: i64,
    probes: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    pub(crate) qwen_console: super::qwen_console::Readings,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            room_percent: Room::default(),
            fresh_ms: 300_000,
            min_interval_ms: 60_000,
            probes: Mutex::default(),
            qwen_console: super::qwen_console::Readings::default(),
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

    pub(crate) fn reading(
        &self,
        source: LimitSource,
        windows: Vec<AccountLimitWindow>,
        complete: bool,
        at: i64,
    ) -> AccountLimitReading {
        let verdict = if source == LimitSource::ClaudeUsageControl
            && windows.iter().any(|window| window.used_percent.is_none())
        {
            LimitVerdict::Unknown
        } else if windows.iter().any(|window| {
            window.reached || used(window).is_some_and(|used| self.full(Purpose::Move, used))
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
            codex_credits: None,
            codex_reset_grants: None,
            incomplete: false,
        };
        // Without any window there is nothing to add to: such a reading is unknown as it is.
        reading.incomplete = !complete && !reading.windows.is_empty();
        self.refresh_verdict(&mut reading, at, false);
        reading
    }

    fn full(&self, purpose: Purpose, used: f64) -> bool {
        self.room_percent.full(purpose, used)
    }

    /// Whether a window takes no start, nor its own session back.
    pub(crate) fn closed(&self, window: &AccountLimitWindow) -> bool {
        window.reached || used(window).is_some_and(|used| self.full(Purpose::Start, used))
    }

    /// When every window that takes no start has reset, if all of them say when.
    pub(crate) fn closed_until(&self, reading: &AccountLimitReading) -> Option<i64> {
        let closed = reading.windows.iter().filter(|window| self.closed(window));
        let resets = closed.map(|window| parse_limit_timestamp(window.resets_at.as_deref()?));
        resets.collect::<Option<Vec<_>>>()?.into_iter().max()
    }

    /// The verdict by the start bound (accounts.md 4.2). The stored one goes by the move bound,
    /// so this compares the windows. `full` needs one window; `room` needs every one of them.
    pub(crate) fn start_verdict(
        &self,
        reading: Option<&AccountLimitReading>,
        at: i64,
    ) -> LimitVerdict {
        let Some(reading) = reading
            .filter(|reading| reading.verdict_at(at, Some(self.fresh_ms)) != LimitVerdict::Unknown)
        else {
            return LimitVerdict::Unknown;
        };
        if reading.windows.iter().any(|window| self.closed(window)) {
            return LimitVerdict::Full;
        }
        // The move bound can call a reading `full` before it looks at the rest of it.
        let open = |window: &AccountLimitWindow| {
            used(window).is_some()
                && window.resets_at.as_deref().is_none_or(|reset| {
                    parse_limit_timestamp(reset).is_some_and(|reset| reset >= at)
                })
        };
        if !reading.incomplete && !reading.windows.is_empty() && reading.windows.iter().all(open) {
            LimitVerdict::Room
        } else {
            LimitVerdict::Unknown
        }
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
    fn read_opencode_limits(&self, initial: &AccountRecord) -> Result<ReadLimitsResult> {
        let id = &initial.account.id;
        let handle = self.store_handle().ok_or_else(internal)?;
        let endpoint = {
            let store = handle.lock().expect("store poisoned");
            self.pty.opencode_endpoint(&store, id)
        };
        self.require_account_home(initial)?;
        let reading = endpoint.and_then(|endpoint| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            let data = runtime.block_on(endpoint.quota()).ok()?;
            crate::agents::opencode::quota::read(data, now())
        });
        let at = now();
        let mut store = handle.lock().expect("store poisoned");
        let mut row = get(&store, id)?;
        self.require_account_home(initial)?;
        self.require_account_home(&row)?;
        if row.account.updated_at == initial.account.updated_at
            && row.file_id == initial.file_id
            && let Some(reading) = reading
            && store
                .save_account_limits(&mut row, Some(reading), at)
                .map_err(store_error)?
        {
            self.publish_account(row.clone(), false);
        }
        Ok(self.limit_result(id, row.account.limits, at))
    }

    pub(crate) fn read_account_limits(&self, id: &str) -> Result<ReadLimitsResult> {
        self.read_limits(id, false)
    }

    /// For a role that stands at its limit (4.3): the idle probe also beside a live session, whose
    /// status line reports nothing while it stands. The session's last reading stays when the
    /// probe cannot run or fails, as without a network.
    pub(crate) fn read_limits_beside_session(&self, id: &str) -> Result<ReadLimitsResult> {
        self.read_limits(id, true)
    }

    fn read_limits(&self, id: &str, beside: bool) -> Result<ReadLimitsResult> {
        let handle = self.store_handle().ok_or_else(internal)?;
        if !beside {
            // A move reads its source at the limit. It gets the session's own reading, and does
            // not wait behind a slow probe of a role that stands there.
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            if row.account.client == AccountClient::ClaudeCode
                && self.check_account_home(&row).is_ok()
                && store.has_live_claude_account(id).map_err(store_error)?
            {
                return Ok(self.limit_result(id, row.account.limits, now()));
            }
        }
        let lock = self.accounts.limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let (row, source) = {
            let mut store = handle.lock().expect("store poisoned");
            let mut row = get(&store, id)?;
            let at = now();
            let Some(source) = row.account.client.definition().capabilities.limit_probe else {
                return Ok(self.limit_result(id, row.account.limits, at));
            };
            self.require_account_home(&row)?;
            if source == LimitSource::ClaudeUsageCommand
                && !beside
                && store.has_live_claude_account(id).map_err(store_error)?
            {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            let failure_age = match source {
                LimitSource::ClaudeUsageCommand => row.limit_failure.map(|(_, checked)| checked),
                // A failed agy read stores only the sign-in attempt's time.
                LimitSource::AgyUsage if row.account.sign_in.state == SignInState::Unknown => row
                    .account
                    .sign_in
                    .checked_at
                    .as_deref()
                    .and_then(parse_limit_timestamp),
                _ => None,
            }
            .map(|checked| at.saturating_sub(checked));
            let claude_unavailable = source == LimitSource::ClaudeUsageCommand
                && claude_usage::unavailable(&row).is_some();
            let reading_age = row
                .account
                .limits
                .as_ref()
                .filter(|reading| {
                    !claude_unavailable
                        && (reading.source == source
                            || (source == LimitSource::ClaudeUsageCommand
                                && reading.source == LimitSource::ClaudeUsageControl))
                })
                .and_then(|reading| reading.age_ms(at));
            if failure_age
                .or(reading_age)
                .is_some_and(|age| age < self.accounts.limits.min_interval_ms)
            {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            if claude_unavailable && beside {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            if claude_unavailable {
                self.require_account_home(&row)?;
                if store
                    .save_account_limits(&mut row, None, at)
                    .map_err(store_error)?
                {
                    self.publish_account(row, false);
                }
                return Ok(self.limit_result(id, None, at));
            }
            (row, source)
        };

        if source == LimitSource::OpenCode2Console {
            return self.read_opencode_limits(&row);
        }
        if source == LimitSource::AgyUsage {
            // The one run that checks the sign-in also gives the reading, and both are stored
            // together under the sign-in check's own stale-result rules (accounts.md 1.5, 4.1).
            let result = self.probe_sign_in(row, None, false)?;
            return Ok(self.limit_result(id, result.account.limits, now()));
        }
        let timeout = self.accounts.vendor_timeout;
        let idle_claude = source == LimitSource::ClaudeUsageCommand;
        let mut credits = None;
        let mut reset_grants = None;
        self.require_account_home(&row)?;
        let (source, windows, failure, block_version) = if idle_claude {
            static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
            let first = FIRST.swap(false, std::sync::atomic::Ordering::SeqCst);
            if (crate::probe("reads-twice") || (first && crate::probe("reads-twice-first")))
                && let Ok(extra) = claude_usage::prepare(&self.platform, &row, timeout)
            {
                let _ = extra.read(&self.platform, &row);
            }
            let (outcome, version) = match claude_usage::prepare(&self.platform, &row, timeout) {
                Ok(probe) => {
                    let version = probe.version.clone();
                    let blocked = handle
                        .lock()
                        .expect("store poisoned")
                        .claude_usage_probe_blocked(id, &version)
                        .map_err(store_error)?;
                    let outcome = if blocked {
                        let why = row
                            .limit_failure
                            .map(|(why, _)| why)
                            .filter(|why| {
                                matches!(
                                    why,
                                    UsageNoneWhy::ClaudeModelCall
                                        | UsageNoneWhy::ClaudeCaptureIncomplete
                                )
                            })
                            .unwrap_or(UsageNoneWhy::ProbeBlocked);
                        claude_usage::Outcome::Unavailable(why)
                    } else {
                        self.require_account_home(&row)?;
                        probe.read(&self.platform, &row)
                    };
                    (outcome, Some(version))
                }
                Err(why) => (claude_usage::Outcome::Unavailable(why), None),
            };
            match outcome {
                claude_usage::Outcome::Reading(source, windows) => {
                    (source, Some(windows), None, None)
                }
                claude_usage::Outcome::Unavailable(why) => (source, None, Some(why), None),
                claude_usage::Outcome::Block(why) => (source, None, Some(why), version),
            }
        } else {
            let windows = codex::read_report(&self.platform, &row, timeout).and_then(|reading| {
                let windows = reading.windows;
                credits = reading.credits;
                reset_grants = reading.reset_grants;
                (windows.len() <= 32
                    && windows.iter().all(|window| {
                        window.name.chars().count() <= 64 && window.window_minutes != Some(0)
                    }))
                .then_some(windows)
            });
            (source, windows, None, None)
        };
        let mut store = handle.lock().expect("store poisoned");
        let mut current = get(&store, id)?;
        self.require_account_home(&row)?;
        self.require_account_home(&current)?;
        // A status-line update can supersede a reading while the block still applies.
        if let Some(version) = block_version
            && current.file_id == row.file_id
            && current.canonical == row.canonical
        {
            store
                .block_claude_usage_probe(id, &version)
                .map_err(store_error)?;
        }
        let at = now();
        // A reading taken across a sign-in change belongs to neither sign-in.
        let same_home = current.file_id == row.file_id
            && current.canonical == row.canonical
            && current.account.sign_in.state == row.account.sign_in.state
            && current.account.sign_in.identity == row.account.sign_in.identity;
        let superseded = idle_claude
            && (current.account.kind != row.account.kind
                || current.account.sign_in != row.account.sign_in
                || current.account.limits != row.account.limits
                || beside && failure.is_some()
                || !beside && store.has_live_claude_account(id).map_err(store_error)?);
        if same_home && !superseded {
            let changed = if let Some(why) = failure {
                store.save_claude_limit_failure(&mut current, why, at)
            } else {
                let complete = windows.is_some();
                let mut reading =
                    self.accounts
                        .limits
                        .reading(source, windows.unwrap_or_default(), complete, at);
                reading.codex_credits = credits;
                reading.codex_reset_grants = reset_grants;
                store.save_account_limits(&mut current, Some(reading), at)
            };
            if changed.map_err(store_error)? {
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
        if self.check_account_home(&row).is_err() {
            return Ok(None);
        }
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
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(());
        };
        let Some(mut row) = store.account(&binding.account_id)? else {
            return Ok(());
        };
        if row.account.client != AccountClient::QwenCode || self.check_account_home(&row).is_err() {
            return Ok(());
        }
        let changed = apply_qwen_effect(&self.accounts.limits, store, &mut row, effect, at)?;
        if changed {
            self.publish_account(row, false);
        }
        Ok(())
    }
}

/// The account's change for one effect of Qwen Code's adapter; true when something was stored.
pub(crate) fn apply_qwen_effect(
    policy: &Policy,
    store: &mut Store,
    row: &mut AccountRecord,
    effect: crate::agents::qwen::Effect,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    use crate::agents::qwen::Effect;

    Ok(match effect {
        Effect::QuotaExhausted => {
            // The 402 carries no reset time that the CLI keeps (adapters.md 6.4).
            let window = AccountLimitWindow {
                name: "quota".into(),
                model: None,
                used_percent: None,
                resets_at: None,
                window_minutes: None,
                reached: true,
            };
            let reading = policy.reading(LimitSource::QwenQuotaError, vec![window], true, at);
            store.save_account_limits(row, Some(reading), at)?
        }
        Effect::SignInExpired => {
            let mut sign_in = row.account.sign_in.clone();
            sign_in.state = SignInState::Expired;
            sign_in.source = SignInSource::Session;
            sign_in.checked_at = Some(timestamp(at));
            store.save_account_sign_in(row, sign_in, at)?
        }
        Effect::SignedIn => lift_expired(store, row, at)?,
        Effect::TurnSucceeded => {
            // A reading the adapter recorded from a 402 has no reset time; a successful request
            // on the account is what ends it (accounts.md 4.1).
            let cleared = row
                .account
                .limits
                .as_ref()
                .is_some_and(|reading| reading.source == LimitSource::QwenQuotaError)
                && store.save_account_limits(row, None, at)?;
            // A role that left this account on its quota may come back: the quota has proved
            // itself again (accounts.md 5.3 check 2). A sign-in change does not do this.
            store.clear_open_departures(&row.account.id)?;
            lift_expired(store, row, at)? || cleared
        }
    })
}

/// Lifts an `expired` mark that the adapter set from a session (`source: session`): the account
/// is back to what its home says, `configured` with a credential file and `unknown` without one
/// (accounts.md 1.5).
fn lift_expired(
    store: &mut Store,
    row: &mut AccountRecord,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    let marked = &row.account.sign_in;
    if marked.state != SignInState::Expired || marked.source != SignInSource::Session {
        return Ok(false);
    }
    let present = row.canonical.as_path().join("oauth_creds.json").is_file();
    let restored = AccountSignIn {
        state: if present {
            SignInState::Configured
        } else {
            SignInState::Unknown
        },
        source: if present {
            SignInSource::CredentialPresent
        } else {
            SignInSource::None
        },
        method: None,
        identity: None,
        plan: None,
        expires_at: None,
        checked_at: Some(timestamp(at)),
    };
    store.save_account_sign_in(row, restored, at)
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
            model: None,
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

#[cfg(test)]
mod qwen_tests {
    use ade_platform::{
        InstanceGuard, Platform,
        fake::{self, FakeConfig},
    };
    use tempfile::TempDir;

    use super::*;
    use crate::{
        agents::qwen::Effect,
        store::Change,
        wire::accounts::{
            Account, AccountHome, AccountKind, AccountOverage, HomeLocation, HomeOrigin, HomeState,
            Projection,
        },
    };

    const AT: i64 = 1_796_855_000_000;

    struct Fixture {
        root: TempDir,
        _platform: Platform,
        _guard: InstanceGuard,
        store: Store,
        row: AccountRecord,
    }

    /// A stored Qwen Code account whose home is `<root>/home`.
    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let home = root.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let canonical = platform.paths.canonicalize(&home).unwrap();
        let row = AccountRecord {
            account: Account {
                id: "01a254bc-f780-7003-8003-5eed00000003".into(),
                client: AccountClient::QwenCode,
                label: "Qwen".into(),
                kind: AccountKind::Subscription,
                limit_ceiling_percent: None,
                overage: AccountOverage::Unknown,
                home: AccountHome {
                    path: home.to_str().unwrap().into(),
                    canonical_path: Some(canonical.as_str().into()),
                    location: HomeLocation::Elsewhere,
                    origin: HomeOrigin::Adopted,
                    state: HomeState::Ok,
                },
                is_default: false,
                sign_in: AccountSignIn::default(),
                limits: None,
                ceiling: None,
                projection: Projection::None,
                projection_state: None,
                created_at: timestamp(AT),
                updated_at: timestamp(AT),
            },
            limit_failure: None,
            file_id: platform.paths.file_id(&home).unwrap(),
            canonical,
            sole_writer_confirmed_at: None,
            created_at: AT,
            updated_at: AT,
            removed_at: None,
            profile_retired: false,
        };
        store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
        Fixture {
            root,
            _platform: platform,
            _guard: guard,
            store,
            row,
        }
    }

    impl Fixture {
        fn apply(&mut self, effect: Effect) -> bool {
            let changed = apply_qwen_effect(
                &Policy::default(),
                &mut self.store,
                &mut self.row,
                effect,
                AT + 1_000,
            )
            .unwrap();
            // What is stored is what the row says.
            let stored = self.store.account(&self.row.account.id).unwrap().unwrap();
            assert_eq!(stored.account.limits, self.row.account.limits);
            assert_eq!(stored.account.sign_in, self.row.account.sign_in);
            changed
        }

        fn sign_in(&self) -> (SignInState, SignInSource) {
            let sign_in = &self.row.account.sign_in;
            (sign_in.state, sign_in.source)
        }
    }

    /// Adapter review B6: a successful turn ends the reading the 402 made.
    #[test]
    fn a_successful_turn_clears_the_quota_reading_the_adapter_recorded() {
        let mut fx = fixture();
        assert!(fx.apply(Effect::QuotaExhausted));
        let reading = fx.row.account.limits.clone().unwrap();
        assert_eq!(reading.source, LimitSource::QwenQuotaError);
        assert_eq!(reading.verdict, LimitVerdict::Full);
        assert!(reading.windows[0].reached && reading.windows[0].resets_at.is_none());

        assert!(fx.apply(Effect::TurnSucceeded));
        assert!(
            fx.row.account.limits.is_none(),
            "the reading stayed full after a successful turn"
        );
        // Nothing left to clear: nothing is written.
        assert!(!fx.apply(Effect::TurnSucceeded));
    }

    /// ADE-95 review B2: a role that left the account on its undated quota stop may return after
    /// a successful subscription turn on it, and not before.
    #[test]
    fn a_successful_turn_ends_the_undated_departures_and_a_sign_in_change_does_not() {
        let mut fx = fixture();
        let id = fx.row.account.id.clone();
        let dated = 1_900_000_000_000;
        let put = |fx: &mut Fixture, role: &str, until: Option<i64>| {
            fx.store
                .apply(&[Change::PutDeparture(crate::store::Departure {
                    role_key: role,
                    account_id: &fx.row.account.id,
                    until,
                })])
                .unwrap();
        };
        put(&mut fx, "role-one", None);
        put(&mut fx, "role-two", None);
        put(&mut fx, "role-dated", Some(dated));
        // A quota stop, a sign-out, a sign-in again and a reading that a sign-in change cleared
        // do not end a departure.
        assert!(fx.apply(Effect::QuotaExhausted));
        assert!(fx.apply(Effect::SignInExpired));
        fx.apply(Effect::SignedIn);
        fx.store
            .save_account_limits(&mut fx.row, None, AT + 2_000)
            .unwrap();
        for role in ["role-one", "role-two"] {
            assert_eq!(fx.store.departure(role, &id).unwrap(), Some(None));
        }
        // The turn that succeeded ends the undated ones for every role, and the dated one stays.
        fx.apply(Effect::TurnSucceeded);
        for role in ["role-one", "role-two"] {
            assert_eq!(fx.store.departure(role, &id).unwrap(), None, "{role}");
        }
        assert_eq!(
            fx.store.departure("role-dated", &id).unwrap(),
            Some(Some(dated))
        );
    }

    #[test]
    fn a_successful_turn_leaves_a_reading_of_another_source_alone() {
        let mut fx = fixture();
        let window = AccountLimitWindow {
            model: None,
            name: "quota".into(),
            used_percent: None,
            resets_at: None,
            window_minutes: None,
            reached: true,
        };
        let other = Policy::default().reading(LimitSource::AgyUsage, vec![window], true, AT);
        fx.store
            .save_account_limits(&mut fx.row, Some(other.clone()), AT)
            .unwrap();
        assert!(!fx.apply(Effect::TurnSucceeded));
        assert_eq!(fx.row.account.limits, Some(other));
    }

    /// Adapter review B5: signing in again lifts the mark the adapter set, and only that mark.
    #[test]
    fn signing_in_again_or_a_successful_turn_lifts_the_expired_mark() {
        for lifting in [Effect::SignedIn, Effect::TurnSucceeded] {
            let mut fx = fixture();
            assert!(fx.apply(Effect::SignInExpired));
            assert_eq!(fx.sign_in(), (SignInState::Expired, SignInSource::Session));

            // Without a credential file the account is back to unknown, with one to configured.
            assert!(fx.apply(lifting));
            assert_eq!(fx.sign_in(), (SignInState::Unknown, SignInSource::None));
            assert!(fx.apply(Effect::SignInExpired));
            std::fs::write(fx.root.path().join("home/oauth_creds.json"), "{}").unwrap();
            assert!(fx.apply(lifting));
            assert_eq!(
                fx.sign_in(),
                (SignInState::Configured, SignInSource::CredentialPresent)
            );
            assert!(!fx.apply(lifting), "a sign-in that is not expired changed");
        }
    }

    #[test]
    fn an_expired_mark_from_a_vendor_check_is_not_the_adapters_to_lift() {
        let mut fx = fixture();
        let mut sign_in = fx.row.account.sign_in.clone();
        sign_in.state = SignInState::Expired;
        sign_in.source = SignInSource::VendorStatus;
        fx.store
            .save_account_sign_in(&mut fx.row, sign_in, AT)
            .unwrap();
        assert!(!fx.apply(Effect::SignedIn));
        assert!(!fx.apply(Effect::TurnSucceeded));
        assert_eq!(
            fx.sign_in(),
            (SignInState::Expired, SignInSource::VendorStatus)
        );
    }
}
