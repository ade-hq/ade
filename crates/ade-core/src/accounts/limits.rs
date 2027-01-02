//! Account-level readings from admitted adapter reports and one-shot probes.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::DateTime;
use serde_json::{Number, Value};
use tokio::sync::{RwLock, RwLockReadGuard};

use super::{Result, claude_usage, codex, get, sign_in::After, store_error};
use crate::{
    agents::opencode::quota,
    ipc::{Fault, internal},
    pick::{Purpose, Room},
    store::{AccountRecord, Store, StoreError},
    supervisor::{Service, duty, now, timestamp},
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

#[derive(Default)]
pub(super) struct LimitRead {
    pub(super) fresh: Option<String>,
    pub(super) codex_unanswered_at: Option<i64>,
    pub(super) after_stop: Option<i64>,
    pub(super) floor_until: Option<i64>,
    pub(super) waiting: Option<super::recovery_payer::Waiting>,
    /// Present only for a recovery that needs the charge answer.
    pub(super) charge_question: Option<Arc<AtomicBool>>,
}

pub(super) struct CodexLimitAnswer {
    pub(super) result: ReadLimitsResult,
    pub(super) observed: bool,
    fresh: Option<String>,
    unanswered_at: Option<i64>,
}

pub(crate) struct Policy {
    pub(crate) room_percent: Room,
    pub(crate) fresh_ms: i64,
    pub(crate) min_interval_ms: i64,
    probes: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    codex_reads: RwLock<()>,
    message_reads: Mutex<HashSet<(String, i64)>>,
    /// When each account was last asked beside its live session, as it counts for a start. The
    /// store keeps no time of a question that failed there.
    beside: Mutex<HashMap<String, i64>>,
    /// Only an unanswered Antigravity check that stores nothing needs a separate
    /// time. Count it even if the client never reached its usage command.
    agy_asked: Mutex<HashMap<String, i64>>,
    /// A pending Qwen failure is resolved by a hook of a live generation in this core.
    qwen_successes: Mutex<HashMap<String, i64>>,
    pub(crate) qwen_console: super::qwen_console::Readings,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            room_percent: Room::default(),
            fresh_ms: super::extra_usage::DEFAULT_FRESH_MS,
            min_interval_ms: 60_000,
            probes: Mutex::default(),
            codex_reads: RwLock::default(),
            message_reads: Mutex::default(),
            beside: Mutex::default(),
            agy_asked: Mutex::default(),
            qwen_successes: Mutex::default(),
            qwen_console: super::qwen_console::Readings::default(),
        }
    }
}

impl Policy {
    /// Called after the core has signalled these reads to stop, before taking the store slot.
    pub(crate) async fn drain_codex_reads(&self) {
        drop(self.codex_reads.write().await);
    }

    pub(super) fn probe_lock(&self, id: &str) -> Arc<Mutex<()>> {
        let mut probes = self.probes.lock().expect("account probes poisoned");
        probes.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = probes.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        probes.insert(id.into(), Arc::downgrade(&lock));
        lock
    }

    fn note_beside(&self, id: &str, at: i64) {
        let mut beside = self.beside.lock().expect("account probes poisoned");
        beside.insert(id.into(), at);
    }

    pub(super) fn note_agy(&self, id: &str, at: i64) {
        let mut asked = self.agy_asked.lock().expect("account probes poisoned");
        asked.insert(id.into(), at);
    }

    pub(super) fn asked_after_stop(
        &self,
        store: &Store,
        id: &str,
        stop: i64,
        at: i64,
    ) -> Result<bool> {
        Ok(store
            .limits_last_question(id)
            .map_err(store_error)?
            .is_some_and(|asked| {
                asked > stop && (0..self.min_interval_ms).contains(&at.saturating_sub(asked))
            }))
    }

    fn asked_agy(&self, id: &str, at: i64, after: Option<i64>) -> bool {
        let asked = self.agy_asked.lock().expect("account probes poisoned");
        asked.get(id).is_some_and(|last| {
            after.is_none_or(|stop| *last > stop) && at.saturating_sub(*last) < self.min_interval_ms
        })
    }

    fn beside_floor(&self, id: &str, at: i64, within: i64, after: Option<i64>) -> Option<i64> {
        let beside = self.beside.lock().expect("account probes poisoned");
        beside
            .get(id)
            .filter(|asked| {
                after.is_none_or(|stop| **asked > stop)
                    && (0..within).contains(&at.saturating_sub(**asked))
            })
            .map(|asked| asked.saturating_add(within))
    }

    #[cfg(test)]
    pub(crate) fn age_beside(&self, by: i64) {
        let mut beside = self.beside.lock().expect("account probes poisoned");
        beside.values_mut().for_each(|asked| *asked -= by);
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
    fn closed(&self, window: &AccountLimitWindow, proved_off: bool) -> bool {
        window.reached
            || used(window)
                .is_some_and(|used| self.room_percent.full_for(Purpose::Start, used, proved_off))
    }

    /// When every window that takes no start has reset, if all of them say when.
    pub(crate) fn closed_until(
        &self,
        reading: &AccountLimitReading,
        proved_off: bool,
    ) -> Option<i64> {
        let closed = reading
            .windows
            .iter()
            .filter(|window| self.closed(window, proved_off));
        let resets = closed.map(|window| parse_limit_timestamp(window.resets_at.as_deref()?));
        resets.collect::<Option<Vec<_>>>()?.into_iter().max()
    }

    /// The verdict by the start bound (accounts.md 4.2). The stored one goes by the move bound,
    /// so this compares the windows. `full` needs one window; `room` needs every one of them.
    #[cfg(test)]
    pub(crate) fn start_verdict(
        &self,
        reading: Option<&AccountLimitReading>,
        at: i64,
    ) -> LimitVerdict {
        self.start_verdict_at(reading, at, false)
    }

    pub(crate) fn start_verdict_at(
        &self,
        reading: Option<&AccountLimitReading>,
        at: i64,
        proved_off: bool,
    ) -> LimitVerdict {
        let Some(reading) = reading
            .filter(|reading| reading.verdict_at(at, Some(self.fresh_ms)) != LimitVerdict::Unknown)
        else {
            return LimitVerdict::Unknown;
        };
        if reading
            .windows
            .iter()
            .any(|window| self.closed(window, proved_off))
        {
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

/// Whether Claude Code is asked for the limits of an account on which a session runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Beside {
    Never,
    /// For a role that stands at its limit.
    Standing,
    /// For a start, or the choice of an account.
    Start,
}

impl Service {
    fn read_opencode_limits(
        &self,
        initial: &AccountRecord,
        fresh: &mut Option<String>,
    ) -> Result<ReadLimitsResult> {
        let id = &initial.account.id;
        let handle = self.store_handle().ok_or_else(internal)?;
        let endpoint = {
            let store = handle.lock().expect("store poisoned");
            self.pty.opencode_endpoint(&store, id)
        };
        self.require_account_home(initial)?;
        // Without a running server nothing is asked, and the last answer stays.
        let asked_at = now();
        let answer = endpoint.map(|endpoint| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| runtime.block_on(endpoint.quota()))
                .map_or(quota::Answer::Unread, |data| quota::answer(data, now()))
        });
        let at = now();
        let mut store = handle.lock().expect("store poisoned");
        let mut row = get(&store, id)?;
        self.require_account_home(initial)?;
        self.require_account_home(&row)?;
        if row.account.updated_at == initial.account.updated_at
            && row.file_id == initial.file_id
            && let Some(answer) = answer
        {
            let read_at = match &answer {
                quota::Answer::Windows(reading) => Some(reading.read_at.clone()),
                _ => None,
            };
            if self
                .save_opencode_answer(&mut store, &mut row, answer, asked_at, at)
                .map_err(store_error)?
            {
                *fresh = read_at;
                self.publish_account(row.clone(), false);
            }
        }
        Ok(self.limit_result(id, row.account.limits, at))
    }

    /// Keeps what one question to OpenCode gave (usage.md 2.2); true when the account changed.
    fn save_opencode_answer(
        &self,
        store: &mut Store,
        row: &mut AccountRecord,
        answer: quota::Answer,
        asked_at: i64,
        at: i64,
    ) -> std::result::Result<bool, StoreError> {
        match answer {
            quota::Answer::Windows(reading) => {
                store.save_limit_answer(row, reading, None, asked_at, at)
            }
            // The reason stands in place of a reading, so the account's `limits` stays null.
            quota::Answer::NoWindows => {
                let why = UsageNoneWhy::OpencodeNoWindows;
                store.save_claude_limits(row, None, Some(why), at)
            }
            // A failure takes no answer's place: the last windows stay with their time, and so
            // does «reports no limits».
            quota::Answer::Unread => match row.account.limits.clone() {
                Some(last) if !last.windows.is_empty() => {
                    store.save_claude_limits(row, Some(last), Some(UsageNoneWhy::NoReading), at)
                }
                _ if row.limit_failure.is_some() => Ok(false),
                _ => {
                    let source = LimitSource::OpenCode2Console;
                    let failed = self.accounts.limits.reading(source, Vec::new(), false, at);
                    store.save_account_limits(row, Some(failed), at)
                }
            },
        }
    }

    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_account_limits(&self, id: &str) -> Result<ReadLimitsResult> {
        self.read_limits(id, Beside::Never)
    }

    /// For a role that stands at its limit (4.3): the idle probe also beside a live session, whose
    /// status line reports nothing while it stands. The session's last reading stays when the
    /// probe cannot run or fails, as without a network.
    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_limits_beside_session(&self, id: &str) -> Result<ReadLimitsResult> {
        self.read_limits(id, Beside::Standing)
    }

    /// For a start, or the choice of an account, that has no reading to go by (4.3): the same
    /// probe beside a session that stands idle and reports nothing new.
    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_limits_for_start(&self, id: &str) -> Result<Option<String>> {
        let mut read = LimitRead::default();
        self.read_limits_with(id, Beside::Start, &mut read, None)?;
        Ok(read.fresh)
    }

    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_limits_for_recovery(
        &self,
        id: &str,
        waiting: Option<super::recovery_payer::Waiting>,
    ) -> Result<ReadLimitsResult> {
        let mut read = LimitRead {
            waiting,
            ..LimitRead::default()
        };
        self.read_limits_with(id, Beside::Start, &mut read, None)
    }

    /// A recent question from before the stop cannot stand in for this one.
    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_limits_after_stop(&self, id: &str, since: i64) -> Result<ReadLimitsResult> {
        self.read_limits_with(
            id,
            Beside::Start,
            &mut LimitRead {
                after_stop: Some(since),
                ..LimitRead::default()
            },
            None,
        )
    }

    /// A person's accepted message also asks about the live session's hold. The message and
    /// other terminal input can proceed while the reader works.
    pub(crate) fn read_limits_after_message(&self, question: Option<(String, i64)>) {
        let (Some(question), Some(runtime), Some(service)) = (
            question,
            self.runtime_handle.get(),
            self.self_weak.get().and_then(Weak::upgrade),
        ) else {
            return;
        };
        let reads = &self.accounts.limits.message_reads;
        if !reads
            .lock()
            .expect("message quota reads poisoned")
            .insert(question.clone())
        {
            return;
        }
        runtime.spawn_blocking(move || {
            let (account, since) = &question;
            if let Ok(_active) = service.active_requests.try_read() {
                let _ = service.read_limits_after_stop(account, *since);
            }
            service
                .accounts
                .limits
                .message_reads
                .lock()
                .expect("message quota reads poisoned")
                .remove(&question);
        });
    }

    /// Share the reader's interval and report whether the question reached the program.
    #[cfg_attr(test, track_caller)]
    pub(crate) fn read_recovery_charge_limits(
        &self,
        id: &str,
        waiting: Option<super::recovery_payer::Waiting>,
    ) -> (bool, Option<i64>) {
        let sent = Arc::new(AtomicBool::new(false));
        let mut read = LimitRead {
            waiting,
            charge_question: Some(Arc::clone(&sent)),
            ..LimitRead::default()
        };
        let _ = self.read_limits_with(id, Beside::Start, &mut read, None);
        (sent.load(Ordering::Relaxed), read.floor_until)
    }

    #[cfg_attr(test, track_caller)]
    pub(super) fn read_pressed_limits(
        &self,
        id: &str,
        after_stop: Option<i64>,
    ) -> Result<super::extra_usage::PressedLimitAnswer> {
        let mut read = LimitRead {
            after_stop,
            ..LimitRead::default()
        };
        let mut proof = None;
        self.read_limits_with(id, Beside::Start, &mut read, Some(&mut proof))?;
        Ok(super::extra_usage::PressedLimitAnswer {
            fresh: read.fresh,
            codex_unanswered_at: read.codex_unanswered_at,
            proof,
        })
    }

    #[cfg_attr(test, track_caller)]
    fn read_limits(&self, id: &str, beside: Beside) -> Result<ReadLimitsResult> {
        self.read_limits_with(id, beside, &mut LimitRead::default(), None)
    }

    pub(super) fn begin_codex_quota_read(&self) -> Result<RwLockReadGuard<'_, ()>> {
        let read = self
            .accounts
            .limits
            .codex_reads
            .try_read()
            .map_err(|_| Fault::ShuttingDown.into_error())?;
        self.pty.check_stopping()?;
        Ok(read)
    }

    #[cfg_attr(test, track_caller)]
    fn read_limits_with(
        &self,
        id: &str,
        beside: Beside,
        read: &mut LimitRead,
        proof: Option<&mut Option<super::agy_usage::Proof>>,
    ) -> Result<ReadLimitsResult> {
        // Take the read guard first so the store handle is dropped before it on every exit path.
        let codex_read = self.begin_codex_quota_read()?;
        let handle = self.store_handle().ok_or_else(internal)?;
        {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            if row.account.key.is_some() {
                return Ok(self.limit_result(id, None, now()));
            }
            if row.account.client != AccountClient::Codex {
                drop(codex_read);
            }
            if row.account.client == AccountClient::ClaudeCode {
                let live = store.has_live_claude_account(id).map_err(store_error)?;
                // A move reads its source at the limit. It gets the session's own reading, and
                // does not wait behind a slow probe of a role that stands there.
                if beside == Beside::Never && live && self.check_account_home(&row).is_ok() {
                    return Ok(self.limit_result(id, row.account.limits, now()));
                }
                drop(store);
                return match beside {
                    Beside::Standing => self.ask_beside_session(id, beside, read),
                    Beside::Start if live => self.ask_beside_session(id, beside, read),
                    Beside::Start | Beside::Never => self.read_claude_limits(id, false, read),
                };
            }
        }
        let lock = self.accounts.limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let (row, source, quota_scope) = {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            if row.account.client == AccountClient::Codex {
                self.pty.check_stopping()?;
            }
            let at = now();
            let Some(source) = row.account.client.definition().capabilities.limit_probe else {
                return Ok(self.limit_result(id, row.account.limits, at));
            };
            self.require_account_home(&row)?;
            if source == LimitSource::AgyUsage
                && proof.is_none()
                && self.accounts.limits.asked_agy(id, at, read.after_stop)
            {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            // A first check or authentication error stores its time with unknown.
            // A complete report stores the time with the reading.
            let failure_age = (source == LimitSource::AgyUsage
                && row.account.sign_in.state == SignInState::Unknown)
                .then(|| parse_limit_timestamp(row.account.sign_in.checked_at.as_deref()?))
                .flatten()
                .map(|checked| at.saturating_sub(checked));
            let reading_age = row
                .account
                .limits
                .as_ref()
                .filter(|reading| reading.source == source)
                // A failed read of OpenCode is stored without windows and is asked again at once.
                .filter(|reading| {
                    source != LimitSource::OpenCode2Console || !reading.windows.is_empty()
                })
                .and_then(|reading| reading.age_ms(at));
            // A failed question of Codex can leave an older reading in its place.
            let kept_age = (source == LimitSource::CodexAppServer)
                .then_some(row.limit_failure)
                .flatten()
                .map(|(_, failed)| at.saturating_sub(failed));
            let interval = self.accounts.limits.min_interval_ms;
            // A broken payer cannot accept quota evidence, but its probes still use the interval.
            if source == LimitSource::CodexAppServer
                && row.charges.codex_scope_broken()
                && let Some(until) = store
                    .discarded_codex_quota_asked_at(id)
                    .map(|asked| asked.saturating_add(interval))
                    .filter(|until| *until > at)
            {
                read.floor_until = Some(until);
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            // A press needs its own Antigravity proof. Other reads keep the interval.
            if !(source == LimitSource::AgyUsage && proof.is_some())
                && if let Some(stop) = read.after_stop {
                    self.accounts
                        .limits
                        .asked_after_stop(&store, id, stop, at)?
                } else {
                    read.floor_until = [failure_age, reading_age, kept_age]
                        .into_iter()
                        .flatten()
                        .min()
                        .filter(|age| *age < interval)
                        .map(|age| at.saturating_add(interval.saturating_sub(age)));
                    read.floor_until.is_some()
                }
            {
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            let quota_scope = if source == LimitSource::CodexAppServer {
                store.codex_quota_scope(&row)
            } else {
                None
            };
            (row, source, quota_scope)
        };

        if source == LimitSource::OpenCode2Console {
            return self.read_opencode_limits(&row, &mut read.fresh);
        }
        if source == LimitSource::AgyUsage {
            // The one run that checks the sign-in also gives the reading, and both are stored
            // together under the sign-in check's own stale-result rules (accounts.md 1.5, 4.1).
            let mut inspection = super::agy_usage::LaunchInspection::default();
            let result = self.probe_sign_in_keeping_agy(
                row,
                None,
                After::Request,
                proof.is_some().then_some(&mut inspection),
                &mut read.fresh,
            )?;
            if let Some(proof) = proof {
                *proof = inspection.proof;
            }
            return Ok(self.limit_result(id, result.account.limits, now()));
        }
        self.require_account_home(&row)?;
        let asked_at = now();
        let answer = codex::read_report(self, &row, read.charge_question.as_deref())?;
        let mut store = handle.lock().expect("store poisoned");
        self.pty.check_stopping()?;
        let current = get(&store, id)?;
        self.require_account_home(&row)?;
        self.require_account_home(&current)?;
        if current.charges.codex_scope_broken() && current.file_id == row.file_id {
            store.note_discarded_codex_quota(id, asked_at);
        }
        // A reading taken across a sign-in change belongs to neither sign-in.
        if super::codex_reset::same_account(&row, &current) {
            if store.codex_quota_scope_matches(&current, quota_scope) {
                let answer = self.record_codex_limit_answer(
                    &mut store, current, source, answer, asked_at, false,
                )?;
                read.fresh = answer.fresh;
                read.codex_unanswered_at = answer.unanswered_at;
                return Ok(answer.result);
            }
            // The usage-account inventory can still settle a reset receipt.
            if let Some(answer) = &answer.0 {
                super::codex_reset::reconcile(&store, answer).map_err(store_error)?;
            }
        }
        Ok(self.limit_result(id, current.account.limits, now()))
    }

    pub(super) fn record_codex_limit_answer(
        &self,
        store: &mut Store,
        mut current: AccountRecord,
        source: LimitSource,
        (answer, unanswered): (Option<codex::Reading>, bool),
        asked_at: i64,
        post_reset: bool,
    ) -> Result<CodexLimitAnswer> {
        let at = now();
        if let Some(answer) = &answer {
            super::codex_reset::reconcile(store, answer).map_err(store_error)?;
        }
        let mut credits = None;
        let mut reset_grants = None;
        let mut usage_allowed = false;
        let windows = answer.and_then(|answer| {
            usage_allowed = answer.ordinary_usage_allowed.unwrap_or(!post_reset);
            let windows = answer.windows;
            credits = answer.credits;
            reset_grants = answer.reset_grants;
            (windows.len() <= 32
                && windows.iter().all(|window| {
                    window.name.chars().count() <= 64 && window.window_minutes != Some(0)
                }))
            .then_some(windows)
        });
        let observed = windows.is_some();
        let complete = observed && usage_allowed;
        let mut reading =
            self.accounts
                .limits
                .reading(source, windows.unwrap_or_default(), complete, at);
        let evidence = credits
            .as_ref()
            .filter(|_| observed)
            .and_then(|credits| super::extra_usage::Observation::codex(credits, asked_at));
        reading.codex_credits = credits;
        reading.codex_reset_grants = reset_grants;
        // A failed question proves no room: a used-up window holds until its reset, or until
        // a good answer comes.
        let mut failure = None;
        if !observed
            && let Some(last) = &current.account.limits
            && last.used_up_at(at)
        {
            reading.clone_from(last);
            failure = Some(UsageNoneWhy::NoReading);
        }
        let unanswered =
            unanswered && reading.windows.is_empty() && reading.codex_credits.is_none();
        let sample = observed.then(|| reading.clone());
        let previous = current.account.overage;
        let saved = store
            .save_limit_answer_and_charges(&mut current, reading, failure, (asked_at, at), evidence)
            .map_err(store_error)?;
        if saved {
            self.notify_extra_charges(previous, &current.account);
            self.publish_account_after_limit_answer(store, current.clone());
        }
        // A late reply may save credit evidence while the newer quota sample stays in place.
        let observed = saved
            && sample.is_some()
            && current.account.limits == sample
            && store
                .limits_asked_at(&current.account.id)
                .map_err(store_error)?
                == Some(asked_at);
        Ok(CodexLimitAnswer {
            result: self.limit_result(&current.account.id, current.account.limits, at),
            observed,
            fresh: sample
                .filter(|_| observed && complete)
                .map(|reading| reading.read_at),
            unanswered_at: (saved && unanswered).then_some(asked_at),
        })
    }

    /// Starts that come together wait here for one question, and one that failed is not repeated
    /// within the interval. A role that stands at its limit has its own times
    /// (`agents/standing.rs`) and is never held back.
    #[cfg_attr(test, track_caller)]
    fn ask_beside_session(
        &self,
        id: &str,
        beside: Beside,
        read: &mut LimitRead,
    ) -> Result<ReadLimitsResult> {
        let limits = &self.accounts.limits;
        let interval = limits.min_interval_ms;
        let lock = limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let at = now();
        let counts = if beside == Beside::Start {
            let handle = self.store_handle().ok_or_else(internal)?;
            let row = get(&handle.lock().expect("store poisoned"), id)?;
            // Whether the stored reading is enough is for the caller to say: one that shows room can
            // lack the window that a share needs.
            if let Some(until) = limits.beside_floor(id, at, interval, read.after_stop) {
                read.floor_until = Some(until);
                return Ok(self.limit_result(id, row.account.limits, at));
            }
            true
        } else {
            // Such roles can ask one after another. That must not hold a start back for longer
            // than one interval. A look from before the newest stop does not stand for this one.
            let handle = self.store_handle().ok_or_else(internal)?;
            let stop = handle
                .lock()
                .expect("store poisoned")
                .newest_limit_stop(id, None, at)
                .map_err(store_error)?
                .map(|stop| stop.since);
            limits
                .beside_floor(id, at, interval.saturating_mul(2), stop)
                .is_none()
        };
        if counts {
            limits.note_beside(id, at);
        }
        self.read_claude_limits(id, true, read)
    }

    pub(super) fn limit_result(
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

    /// A limit that a client tells with its reset, on an account that nobody can ask: no question
    /// will show it, so it is that account's reading (recovery.md, "Limits and resets"). One without
    /// a reset says nothing of the account. The limit of one model is never told so
    /// (`claude::used_up_until`).
    pub(crate) fn record_claude_refusal(
        &self,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        reset: Option<i64>,
    ) -> std::result::Result<Option<String>, StoreError> {
        let at = now();
        let (Some(reset), Some(binding)) = (reset, store.claude_account(terminal, generation)?)
        else {
            return Ok(None);
        };
        let unaskable = |row: &AccountRecord| {
            row.account.client == AccountClient::ClaudeCode && duty::cannot_be_asked(row)
        };
        let Some(mut row) = store.account(&binding.account_id)?.filter(unaskable) else {
            return Ok(None);
        };
        // The client names no window here: the distance of its reset tells which one. A weekly
        // limit told less than five hours before its reset is so stored as five_hour: the end is
        // right, only the name is not.
        let name = match reset - at <= 5 * 60 * 60 * 1000 {
            true => "five_hour",
            false => "seven_day",
        };
        // A window that has ended is kept too: `duty::as_after_reset` reads it as empty, and
        // without it the reading would be a part one, which no share can be judged on.
        let dated = |window: &&AccountLimitWindow| {
            let end = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            window.name != name && end.is_some()
        };
        let known = row
            .account
            .limits
            .iter()
            .flat_map(|reading| &reading.windows);
        let mut windows: Vec<_> = known.filter(dated).cloned().collect();
        windows.push(AccountLimitWindow {
            name: name.into(),
            model: None,
            used_percent: Some(Number::from(100)),
            resets_at: Some(timestamp(reset)),
            window_minutes: None,
            reached: true,
        });
        windows.sort_by_key(|window| window.name != "five_hour");
        let complete =
            ["five_hour", "seven_day"].map(|name| windows.iter().any(|one| one.name == name));
        let reading = self.accounts.limits.reading(
            LimitSource::ClaudeStatusline,
            windows,
            complete == [true; 2],
            at,
        );
        if !save_told(store, &mut row, reading, at)? {
            return Ok(None);
        }
        let id = row.account.id.clone();
        self.publish_account(row, false);
        Ok(Some(id))
    }

    #[cfg(test)]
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
        self.record_claude_reported_limits(
            store,
            (terminal, generation),
            rate_limits,
            (at, None),
            &mut None,
        )
    }

    pub(crate) fn record_claude_reported_limits(
        &self,
        store: &mut Store,
        (terminal, generation): (&str, u64),
        rate_limits: &serde_json::Map<String, Value>,
        (at, began_at): (i64, Option<i64>),
        confirmed_at: &mut Option<i64>,
    ) -> std::result::Result<Option<String>, StoreError> {
        if rate_limits.is_empty() {
            return Ok(None);
        }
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
        let verdict = |row: &AccountRecord| Some(row.account.limits.as_ref()?.verdict);
        let before = verdict(&row);
        let revokes = began_at
            .zip(*confirmed_at)
            .is_some_and(|(began, confirmed)| {
                began >= confirmed && windows.iter().any(|window| full_claude_window(window, at))
            });
        if revokes {
            *confirmed_at = None;
        }
        if let Some(kept) = row.account.limits.as_ref()
            && began_at.is_none()
            && kept
                .windows
                .iter()
                .any(|window| full_claude_window(window, at))
            && !windows.iter().any(|window| {
                full_claude_window(window, at)
                    && !kept.windows.iter().any(|old| {
                        full_claude_window(old, at)
                            && old.name == window.name
                            && old.resets_at == window.resets_at
                    })
            })
        {
            // A cached line cannot advance the cutoff for a question or another session's turn.
            return Ok(None);
        }
        if lowers_full_claude_window(&row, &windows, at) {
            let Some(began_at) = began_at else {
                return Ok(None);
            };
            let Some(sample_at) = row
                .account
                .limits
                .as_ref()
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
            else {
                return Ok(None);
            };
            let cutoff = store
                .claude_vendor_stop_since(&row.account.id, sample_at)?
                .unwrap_or(sample_at);
            if began_at <= cutoff {
                return Ok(revokes.then_some(row.account.id));
            }
        }
        let asked = match &row.account.limits {
            Some(reading) => store.limit_evidence_at(&row.account.id, reading)?,
            None => None,
        };
        let reading =
            self.accounts
                .limits
                .reading(LimitSource::ClaudeStatusline, windows, complete, at);
        if !save_told(store, &mut row, reading, at)? {
            return Ok(revokes.then_some(row.account.id));
        }
        let id = row.account.id.clone();
        // The same room says more to an agent that has stopped since the last question.
        if verdict(&row) == before && !store.stopped_at_limit_between(&id, asked, at)? {
            self.publish_account(row, false);
        } else {
            // Agents that stopped at this account's limit can now know that it is over.
            self.publish_account_after_limit_answer(store, row);
        }
        // The caller checks the gates of 4.4 for the generations on this account.
        Ok(Some(id))
    }
}

/// A session can repeat cached figures or omit a window. Keep a full vendor window until
/// its reset unless a quota answer or a verified later turn establishes newer evidence.
pub(super) fn lowers_full_claude_window(
    row: &AccountRecord,
    windows: &[AccountLimitWindow],
    at: i64,
) -> bool {
    let reset =
        |window: &AccountLimitWindow| window.resets_at.as_deref().and_then(parse_limit_timestamp);
    row.account
        .limits
        .iter()
        .flat_map(|one| &one.windows)
        .any(|kept| {
            full_claude_window(kept, at)
                && !windows.iter().any(|next| {
                    next.name == kept.name
                        && full_claude_window(next, at)
                        && reset(kept).is_none_or(|same| reset(next) == Some(same))
                })
        })
}

fn full_claude_window(window: &AccountLimitWindow, at: i64) -> bool {
    matches!(window.name.as_str(), "five_hour" | "seven_day")
        && window.model.is_none()
        && (window.reached || used(window).is_some_and(|value| value >= 100.0))
        && window
            .resets_at
            .as_deref()
            .and_then(parse_limit_timestamp)
            .is_none_or(|reset| reset > at)
}

/// Stores what a session of the account told. It says nothing of the account's plan, so the reason
/// that such a plan is never asked stays beside the numbers.
fn save_told(
    store: &mut Store,
    row: &mut AccountRecord,
    reading: AccountLimitReading,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    let why = row.limit_failure.map(|(why, _)| why);
    let plan = why.filter(|why| *why == UsageNoneWhy::ClaudePlanUnsupported);
    store.save_claude_limits(row, Some(reading), plan, at)
}

impl Service {
    pub(crate) fn qwen_success_before_report(
        &self,
        store: &Store,
        terminal: &str,
        generation: u64,
    ) -> std::result::Result<Option<i64>, StoreError> {
        Ok(store
            .claude_account(terminal, generation)?
            .and_then(|binding| {
                self.accounts
                    .limits
                    .qwen_successes
                    .lock()
                    .expect("Qwen successes poisoned")
                    .get(&binding.account_id)
                    .copied()
            }))
    }

    #[cfg(test)]
    pub(crate) fn record_qwen_effect(
        &self,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        effect: crate::agents::qwen::Effect,
        at: i64,
    ) -> std::result::Result<(), StoreError> {
        self.record_timed_qwen_effect(store, terminal, generation, effect, (at, at))
    }

    /// What an admitted Qwen Code report says about the account the generation runs under
    /// (adapters.md 6.4; accounts.md 1.5 and 4.1).
    pub(crate) fn record_timed_qwen_effect(
        &self,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        effect: crate::agents::qwen::Effect,
        (evidence_at, at): (i64, i64),
    ) -> std::result::Result<(), StoreError> {
        use crate::agents::qwen::Effect;
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(());
        };
        let Some(mut row) = store.account(&binding.account_id)? else {
            return Ok(());
        };
        if row.account.client != AccountClient::QwenCode || self.check_account_home(&row).is_err() {
            return Ok(());
        }
        let policy = &self.accounts.limits;
        let changed = if effect == Effect::QuotaExhausted && evidence_at != at {
            save_qwen_quota(policy, store, &mut row, evidence_at, at)?
        } else {
            apply_qwen_effect(policy, store, &mut row, effect, at)?
        };
        if effect == Effect::TurnSucceeded {
            let mut successes = policy
                .qwen_successes
                .lock()
                .expect("Qwen successes poisoned");
            let latest = successes
                .entry(row.account.id.clone())
                .or_insert(evidence_at);
            *latest = (*latest).max(evidence_at);
        }
        if changed {
            self.publish_account_after_limit_answer(store, row);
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
        Effect::QuotaExhausted => save_qwen_quota(policy, store, row, at, at)?,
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

fn save_qwen_quota(
    policy: &Policy,
    store: &mut Store,
    row: &mut AccountRecord,
    since: i64,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    if row.account.limits.as_ref().is_some_and(|reading| {
        reading.source == LimitSource::QwenQuotaError
            && parse_limit_timestamp(&reading.read_at).is_some_and(|read_at| read_at > since)
    }) {
        return Ok(false);
    }
    // The 402 carries no reset time that the CLI keeps (adapters.md 6.4).
    let window = AccountLimitWindow {
        name: "quota".into(),
        model: None,
        used_percent: None,
        resets_at: None,
        window_minutes: None,
        reached: true,
    };
    let reading = policy.reading(LimitSource::QwenQuotaError, vec![window], true, since);
    store.save_account_limits(row, Some(reading), at)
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
        let window_minutes = (name == "seven_day" && resets_at.is_some()).then_some(10_080);
        windows.push(AccountLimitWindow {
            name: name.into(),
            model: None,
            used_percent,
            resets_at,
            window_minutes,
            reached,
        });
    }
    complete &= rate_limits.len() == windows.len();
    (windows, complete)
}

pub(super) fn used(window: &AccountLimitWindow) -> Option<f64> {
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
        account_fixture(AccountClient::QwenCode)
    }

    fn account_fixture(client: AccountClient) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let home = root.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let canonical = platform.paths.canonicalize(&home).unwrap();
        let row = AccountRecord {
            account: Account {
                key: None,
                payer_ref: None,
                spending: None,
                id: "01a254bc-f780-7003-8003-5eed00000003".into(),
                client,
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
                sign_in: AccountSignIn::default(),
                limits: None,
                ceiling: None,
                projection: Projection::None,
                projection_state: None,
                created_at: timestamp(AT),
                updated_at: timestamp(AT),
            },
            limit_failure: None,
            charges: Default::default(),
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

    fn keeps_the_stop(client: AccountClient, source: LimitSource) {
        use crate::agents::standing::Standing;

        let mut fx = account_fixture(client);
        let reading = |percent: u32, at| {
            Policy::default().reading(
                source,
                vec![AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(Number::from(percent)),
                    resets_at: Some(timestamp(AT + 60_000)),
                    window_minutes: None,
                    reached: percent == 100,
                }],
                true,
                at,
            )
        };
        let full = reading(100, AT + 10);
        fx.store
            .save_limit_answer(&mut fx.row, full.clone(), None, AT + 8, AT + 10)
            .unwrap();
        let late = reading(20, AT + 20);
        fx.store
            .save_limit_answer(&mut fx.row, late.clone(), None, AT - 1, AT + 20)
            .unwrap();

        let id = fx.row.account.id.clone();
        let mut stored = fx.store.account(&id).unwrap().unwrap();
        assert_eq!(stored.account.limits.as_ref(), Some(&full));
        assert_eq!(fx.store.limits_asked_at(&id).unwrap(), Some(AT + 8));
        let mut standing = Standing::new(1, AT);
        standing.observe(Some(&late), Some(AT - 1), AT + 20);
        assert!(!standing.proved());
        standing.observe(stored.account.limits.as_ref(), Some(AT + 8), AT + 20);
        assert!(!standing.proved());

        let room = reading(20, AT + 30);
        fx.store
            .save_limit_answer(&mut stored, room.clone(), None, AT + 24, AT + 30)
            .unwrap();
        let saved = fx.store.account(&id).unwrap().unwrap().account.limits;
        assert_eq!(saved.as_ref(), Some(&room));
        let evidence = fx.store.limit_evidence_at(&id, &room).unwrap();
        standing.observe(saved.as_ref(), evidence, AT + 30);
        assert!(standing.proved());
    }

    /// A used-up window, asked for at 8 and answered at 10, and another answer.
    #[test]
    fn an_answer_whose_question_overlaps_leaves_a_used_up_window_that_still_holds() {
        for (client, source) in [
            (AccountClient::Codex, LimitSource::CodexAppServer),
            (AccountClient::ClaudeCode, LimitSource::ClaudeUsageControl),
            (AccountClient::Antigravity, LimitSource::AgyUsage),
            (AccountClient::OpenCode2, LimitSource::OpenCode2Console),
        ] {
            let reading = |percent: Option<u32>, reset: Option<i64>, at| {
                let windows = percent.map(|percent| AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(Number::from(percent)),
                    resets_at: reset.map(timestamp),
                    window_minutes: None,
                    reached: percent == 100,
                });
                let complete = windows.is_some();
                Policy::default().reading(source, windows.into_iter().collect(), complete, at)
            };
            let (hour, ended) = (Some(AT + 3_600_000), Some(AT + 15));
            // The window's reset, the other answer, the start of its question, whether it is taken.
            for (reset, percent, asked, taken) in [
                (hour, Some(20), AT + 8, false),
                (hour, None, AT + 8, false),
                (hour, Some(20), AT + 9, false),
                (hour, None, AT + 9, false),
                (hour, Some(20), AT + 10, false),
                (hour, None, AT + 10, false),
                (None, Some(20), AT + 10, false),
                (None, None, AT + 10, false),
                (hour, Some(20), AT + 11, true),
                (None, Some(20), AT + 11, true),
                (hour, Some(100), AT + 9, true),
                (ended, Some(20), AT + 9, true),
                (ended, None, AT + 9, true),
            ] {
                let mut fx = account_fixture(client);
                let full = reading(Some(100), reset, AT + 10);
                fx.store
                    .save_limit_answer(&mut fx.row, full.clone(), None, AT + 8, AT + 10)
                    .unwrap();
                let other = reading(percent, hour, AT + 20);
                fx.store
                    .save_limit_answer(&mut fx.row, other.clone(), None, asked, AT + 20)
                    .unwrap();
                let id = fx.row.account.id.clone();
                let saved = fx.store.account(&id).unwrap().unwrap().account.limits;
                let expected = if taken { other } else { full };
                assert_eq!(
                    saved,
                    Some(expected),
                    "{client:?}: reset {reset:?}, then {percent:?} asked at {asked}"
                );
            }
        }
    }

    /// A used-up window asked for at 8, and room asked for at 10. The two overlap when the window was
    /// seen at 10 or later, and then it stays, whichever answer comes first.
    #[test]
    fn a_used_up_window_stays_against_an_overlapping_question_in_either_order() {
        for (client, source) in [
            (AccountClient::Codex, LimitSource::CodexAppServer),
            (AccountClient::ClaudeCode, LimitSource::ClaudeUsageControl),
            (AccountClient::Antigravity, LimitSource::AgyUsage),
            (AccountClient::OpenCode2, LimitSource::OpenCode2Console),
        ] {
            let reading = |percent: u32, reset: Option<i64>, at| {
                let window = AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(Number::from(percent)),
                    resets_at: reset.map(timestamp),
                    window_minutes: None,
                    reached: percent == 100,
                };
                Policy::default().reading(source, vec![window], true, at)
            };
            for reset in [Some(AT + 3_600_000), None] {
                // When the window was seen, whether it comes first, when the second answer is saved,
                // whether the window stays.
                for (seen, first, saved, stays) in [
                    (AT + 12, true, AT + 15, true),
                    (AT + 12, false, AT + 15, true),
                    (AT + 10, true, AT + 15, true),
                    (AT + 10, false, AT + 15, true),
                    (AT + 9, true, AT + 15, false),
                    (AT + 9, false, AT + 15, false),
                    // The clock was set back after the room had come: nothing says which was first.
                    (AT + 9, false, AT + 9, true),
                ] {
                    let mut fx = account_fixture(client);
                    let full = reading(100, reset, seen);
                    let room = reading(20, Some(AT + 3_600_000), AT + 14);
                    let mut answers = [(full.clone(), AT + 8), (room.clone(), AT + 10)];
                    if !first {
                        answers.reverse();
                    }
                    for ((answer, asked), at) in answers.into_iter().zip([AT + 14, saved]) {
                        fx.store
                            .save_limit_answer(&mut fx.row, answer, None, asked, at)
                            .unwrap();
                    }
                    let id = fx.row.account.id.clone();
                    assert_eq!(
                        fx.store.account(&id).unwrap().unwrap().account.limits,
                        Some(if stays { full } else { room }),
                        "{client:?}: used up until {reset:?}, seen at {seen}, first {first}, then saved at {saved}"
                    );
                }
            }
        }
    }

    /// Two used-up windows, asked for at 8 and at 10, with different resets. The later question
    /// decides, whenever the window of the earlier one was seen and whichever answer comes first.
    #[test]
    fn of_two_used_up_windows_the_later_question_stays_in_either_order() {
        for (client, source) in [
            (AccountClient::Codex, LimitSource::CodexAppServer),
            (AccountClient::ClaudeCode, LimitSource::ClaudeUsageControl),
            (AccountClient::Antigravity, LimitSource::AgyUsage),
            (AccountClient::OpenCode2, LimitSource::OpenCode2Console),
        ] {
            let full = |reset: i64, at| {
                let window = AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(Number::from(100)),
                    resets_at: Some(timestamp(reset)),
                    window_minutes: None,
                    reached: true,
                };
                Policy::default().reading(source, vec![window], true, at)
            };
            let (sooner, later) = (AT + 3_600_000, AT + 7_200_000);
            for (earlier_reset, later_reset) in [(sooner, later), (later, sooner)] {
                for seen in [AT + 9, AT + 10, AT + 12] {
                    for first in [true, false] {
                        let mut fx = account_fixture(client);
                        let stays = full(later_reset, AT + 11);
                        let mut answers = [
                            (full(earlier_reset, seen), AT + 8),
                            (stays.clone(), AT + 10),
                        ];
                        if !first {
                            answers.reverse();
                        }
                        for ((answer, asked), at) in answers.into_iter().zip([AT + 14, AT + 15]) {
                            fx.store
                                .save_limit_answer(&mut fx.row, answer, None, asked, at)
                                .unwrap();
                        }
                        let id = fx.row.account.id.clone();
                        assert_eq!(
                            fx.store.account(&id).unwrap().unwrap().account.limits,
                            Some(stays),
                            "{client:?}: the earlier question replaced the later one, its window seen at {seen}, until {earlier_reset}, first {first}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn codex_room_asked_before_the_stop_does_not_replace_it() {
        keeps_the_stop(AccountClient::Codex, LimitSource::CodexAppServer);
    }

    #[test]
    fn claude_room_asked_before_the_stop_does_not_replace_it() {
        keeps_the_stop(AccountClient::ClaudeCode, LimitSource::ClaudeUsageControl);
    }

    #[test]
    fn antigravity_room_asked_before_the_stop_does_not_replace_it() {
        keeps_the_stop(AccountClient::Antigravity, LimitSource::AgyUsage);
    }

    #[test]
    fn opencode_room_asked_before_the_stop_does_not_replace_it() {
        keeps_the_stop(AccountClient::OpenCode2, LimitSource::OpenCode2Console);
    }

    #[test]
    fn a_quota_answer_from_the_future_does_not_block_a_write_after_a_clock_correction() {
        let mut fx = account_fixture(AccountClient::Codex);
        let answer = |at| Policy::default().reading(LimitSource::CodexAppServer, vec![], false, at);
        fx.store
            .save_limit_answer(
                &mut fx.row,
                answer(AT + 60_000),
                None,
                AT + 60_000,
                AT + 60_000,
            )
            .unwrap();
        assert!(
            fx.store
                .save_limit_answer(&mut fx.row, answer(AT + 2), None, AT + 1, AT + 2)
                .unwrap()
        );
        assert_eq!(
            fx.store.limits_asked_at(&fx.row.account.id).unwrap(),
            Some(AT + 1)
        );
    }

    #[test]
    fn stale_account_and_charge_writes_keep_the_quota_handoff() {
        let mut fx = account_fixture(AccountClient::Codex);
        let id = fx.row.account.id.clone();
        let due = AT + 30 * 60_000;
        assert_eq!(
            fx.store
                .claim_undated_limit_read(&id, AT, Some(due))
                .unwrap(),
            Some(true)
        );
        fx.store
            .change_accounts(&[Change::PutAccount(&fx.row)])
            .unwrap();
        let answer = Policy::default().reading(LimitSource::CodexAppServer, vec![], false, AT + 1);
        fx.store
            .save_limit_answer(&mut fx.row, answer, None, AT + 1, AT + 1)
            .unwrap();
        assert_eq!(fx.store.undated_limit_due(&id).unwrap(), Some(due));
        assert_eq!(
            fx.store
                .claim_undated_limit_read(&id, due, Some(due + 1))
                .unwrap(),
            Some(false)
        );
        assert_eq!(fx.store.undated_limit_due(&id).unwrap(), Some(due + 1));
        let stale = fx.store.account(&id).unwrap().unwrap();
        fx.store.clear_undated_limit_account(&id).unwrap();
        fx.store
            .change_accounts(&[Change::PutAccount(&stale)])
            .unwrap();
        assert!(!fx.store.undated_limit_handed_off(&id).unwrap());
    }

    #[test]
    fn quota_and_charge_recovery_waits_keep_each_others_evidence() {
        use crate::accounts::extra_usage::RecoveryWait;

        let mut fx = account_fixture(AccountClient::Codex);
        let id = fx.row.account.id.clone();
        let due = AT + 30 * 60_000;
        let charge = RecoveryWait {
            home: fx.row.canonical.clone(),
            file_id: fx.row.file_id.clone(),
            started_at: AT,
            asked_at: AT + 1,
            next_at: AT + 60_000,
            floor_until: None,
            notified: false,
        };
        fx.store
            .claim_undated_limit_read(&id, AT, Some(due))
            .unwrap();
        // Recovery planned from a row read before the quota claim.
        fx.store
            .save_extra_charge_recovery_wait(&fx.row, Some(charge.clone()))
            .unwrap();
        assert_eq!(fx.store.undated_limit_due(&id).unwrap(), Some(due));

        fx.store
            .claim_undated_limit_read(&id, due, Some(due + 1))
            .unwrap();
        let answer = Policy::default().reading(LimitSource::CodexAppServer, vec![], false, due);
        fx.store
            .save_limit_answer(&mut fx.row, answer, None, due, due)
            .unwrap();
        let saved = fx.store.account(&id).unwrap().unwrap();
        assert_eq!(saved.charges.evidence.recovery_wait.as_ref(), Some(&charge));
        assert_eq!(fx.store.undated_limit_due(&id).unwrap(), Some(due + 1));

        fx.store.clear_undated_limit_account(&id).unwrap();
        let saved = fx.store.account(&id).unwrap().unwrap();
        assert_eq!(saved.charges.evidence.recovery_wait.as_ref(), Some(&charge));
        fx.store
            .claim_undated_limit_read(&id, due, Some(due + 2))
            .unwrap();
        fx.store
            .save_extra_charge_recovery_wait(&fx.row, None)
            .unwrap();
        let saved = fx.store.account(&id).unwrap().unwrap();
        assert_eq!(saved.charges.evidence.recovery_wait, None);
        assert_eq!(fx.store.undated_limit_due(&id).unwrap(), Some(due + 2));
    }

    /// Event: another program holds the store for a moment, and the quota answer comes then. The
    /// reading is stored by a transaction that reads first, for which SQLite waits only when the
    /// write lock is taken at its beginning.
    #[test]
    fn a_limit_reading_is_kept_when_another_writer_lets_go_at_once() {
        let mut fixture = fixture();
        let held = rusqlite::Connection::open(fixture.store.status().unwrap().path).unwrap();
        held.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let asked = fixture.store.let_go_when_asked(held);
        assert!(fixture.apply(Effect::QuotaExhausted));
        assert!(
            asked.try_recv().is_ok(),
            "SQLite did not ask the core to wait"
        );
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

    #[test]
    fn a_qwen_quota_event_leaves_no_quota_to_ask_for() {
        use crate::agents::standing::Standing;

        let mut fx = fixture();
        assert!(fx.apply(Effect::QuotaExhausted));
        let account = fx
            .store
            .account(&fx.row.account.id)
            .unwrap()
            .unwrap()
            .account;
        let reading = account.limits.unwrap();
        let evidence = fx.store.limit_evidence_at(&account.id, &reading).unwrap();
        let mut standing = Standing::new(1, AT);
        assert!(
            !standing.observe(Some(&reading), evidence, AT + 1_000),
            "Qwen's full quota event leaves no answer to ask for"
        );
        assert!(standing.over(AT + 1_000).is_none());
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
