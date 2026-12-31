use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{Weak, mpsc},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    store::AccountRecord,
    supervisor::timestamp,
    supervisor::{Service, now},
    wire::accounts::{
        Account, AccountClient, AccountKind, AccountOverage, AccountSignIn, CodexCredits,
        CodexTopUp, ExtraChargeSource, ExtraCharges, LastKnownExtraCharges, Payer, SignInState,
    },
};

pub(crate) const DEFAULT_FRESH_MS: i64 = 300_000;
pub(crate) const PRESSED_CHARGE_WAIT: Duration = Duration::from_secs(5);
const STOP_LOOK: Duration = Duration::from_millis(100);

pub(crate) fn chatgpt_sign_in(sign_in: &AccountSignIn) -> bool {
    sign_in.state == SignInState::SignedIn && sign_in.method.as_deref() == Some("chatgpt")
}

/// The seconds that one press of a person may still spend on questions about limits and extra
/// charges, however many accounts it asks and however often it chooses. Only the waiting counts.
pub(crate) struct PressedWait {
    left: Cell<Duration>,
    gate_read: Cell<Option<(String, PressedLimitAnswer)>>,
}

#[derive(Default)]
pub(crate) struct PressedLimitAnswer {
    pub(crate) fresh: Option<String>,
    pub(crate) codex_unanswered_at: Option<i64>,
    pub(crate) proof: Option<super::agy_usage::Proof>,
}

impl Default for PressedWait {
    fn default() -> Self {
        Self {
            left: Cell::new(PRESSED_CHARGE_WAIT),
            gate_read: Cell::new(None),
        }
    }
}

impl PressedWait {
    pub(crate) fn is_spent(&self) -> bool {
        self.left.get().is_zero()
    }

    pub(crate) fn deadline(&self) -> Instant {
        Instant::now() + self.left.get()
    }

    /// The time of the reading that this question brought, if one came in what is left.
    /// An answer to a question from before `stop` cannot stand in for this one.
    pub(crate) fn ask_after(
        &self,
        service: &Service,
        account: String,
        stop: Option<i64>,
    ) -> (Option<String>, Option<i64>) {
        let answer = self.ask_with_proof(service, account.clone(), stop);
        let times = (answer.fresh.clone(), answer.codex_unanswered_at);
        self.gate_read.set(Some((account, answer)));
        times
    }

    /// The start gate returns only whether it asked. Keep its answer with the press for the launch.
    pub(crate) fn take_gate_read(&self, account: &str) -> Option<PressedLimitAnswer> {
        let (asked, answer) = self.gate_read.take()?;
        (asked == account).then_some(answer)
    }

    pub(crate) fn ask_with_proof(
        &self,
        service: &Service,
        account: String,
        stop: Option<i64>,
    ) -> PressedLimitAnswer {
        self.with_time(|until| service.wait_for_pressed_charge_reading(account, stop, until))
            .unwrap_or_default()
    }

    pub(crate) fn with_time<T>(&self, run: impl FnOnce(Instant) -> T) -> T {
        let (left, began) = (self.left.get(), Instant::now());
        let result = run(began + left);
        self.left.set(left.saturating_sub(began.elapsed()));
        result
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProgramAnswer {
    Possible,
    None,
    ZeroCredits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Observation {
    pub(crate) source: ExtraChargeSource,
    pub(crate) answer: ProgramAnswer,
    pub(crate) at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unconfirmed: bool,
}

impl Observation {
    pub(super) fn antigravity_credits_on(at: i64) -> Self {
        Self {
            source: ExtraChargeSource::AntigravitySettings,
            ..Self::claude(true, at)
        }
    }

    pub(super) fn claude(enabled: bool, at: i64) -> Self {
        Self {
            source: ExtraChargeSource::ClaudeUsage,
            answer: if enabled {
                ProgramAnswer::Possible
            } else {
                ProgramAnswer::None
            },
            at,
            unconfirmed: false,
        }
    }

    pub(super) fn codex(credits: &CodexCredits, at: i64) -> Option<Self> {
        let balance = credits.balance.as_ref().and_then(|value| value.as_f64());
        let answer = if credits.has_credits == Some(true)
            || credits.unlimited == Some(true)
            || balance.is_some_and(|amount| amount > 0.0)
        {
            ProgramAnswer::Possible
        } else if credits.has_credits == Some(false)
            && credits.unlimited == Some(false)
            && balance == Some(0.0)
        {
            ProgramAnswer::ZeroCredits
        } else {
            return None;
        };
        Some(Self {
            source: ExtraChargeSource::CodexCredits,
            answer,
            at,
            unconfirmed: false,
        })
    }

    pub(super) fn fresh(self, at: i64, fresh_ms: i64) -> bool {
        !self.unconfirmed && (0..=fresh_ms).contains(&at.saturating_sub(self.at))
    }

    pub(crate) fn without_confirmation(mut self) -> Self {
        self.unconfirmed = true;
        self
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignInScope {
    method: Option<String>,
    identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
}

impl SignInScope {
    pub(super) fn of(sign_in: &AccountSignIn) -> Option<Self> {
        (sign_in.state == SignInState::SignedIn).then(|| Self {
            method: sign_in.method.clone(),
            identity: sign_in.identity.clone(),
            plan: None,
        })
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) program: Option<Observation>,
    sign_in: Option<SignInScope>,
    /// The saved answer no longer applies, even when the recorded sign-in has not changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_scope_broken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recovery_wait: Option<RecoveryWait>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) undated_limit_wait: Option<UndatedLimitWait>,
}

/// One retry schedule for all recoveries on this account and sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryWait {
    pub(crate) home: ade_platform::CanonicalPath,
    pub(crate) file_id: ade_platform::FileId,
    pub(crate) started_at: i64,
    pub(crate) asked_at: i64,
    pub(crate) next_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) floor_until: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) notified: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UndatedLimitWait {
    pub(crate) due_at: Option<i64>,
    // An older record was only created by the handoff.
    #[serde(default = "undated_handoff_started")]
    pub(crate) handed_off: bool,
    /// The notified stop of each terminal, by its original generation and time.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) told: BTreeMap<String, (u64, i64)>,
    /// The terminal and time of the last immediate account notice that was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) immediate_notice: Option<(String, i64)>,
}

fn undated_handoff_started() -> bool {
    true
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answers {
    /// The separately stored answer, when a program observation changed what the account shows.
    pub(crate) person: Option<AccountOverage>,
    pub(crate) evidence: Evidence,
    pub(crate) codex_top_up: Option<CodexTopUp>,
    pub(crate) contradicted: bool,
    /// The store's freshness policy. Neither this nor a classification is saved as evidence.
    pub(crate) fresh_ms: i64,
}

impl AccountRecord {
    /// Evidence that the vendor itself will stop this subscription without charging extra.
    /// In particular neither a person's answer nor Codex's zero balance is such evidence.
    /// Antigravity's off reading belongs to its launch pin, not the stored account.
    pub(crate) fn vendor_off(&self, at: i64) -> Option<Observation> {
        let account = &self.account;
        if account.client != AccountClient::ClaudeCode
            || ade_platform::host_os() == ade_platform::HostOs::Windows
            || account.kind != AccountKind::Subscription
            || account.payer() != Payer::Plan
            || account.sign_in.state != SignInState::SignedIn
            || account.sign_in.method.as_deref() != Some("claude.ai")
            || self.charges.person(account) == AccountOverage::Possible
        {
            return None;
        }
        self.charges.evidence.program.filter(|answer| {
            answer.source == ExtraChargeSource::ClaudeUsage
                && answer.answer == ProgramAnswer::None
                && answer.fresh(at, self.charges.fresh_ms)
        })
    }

    pub(crate) fn may_charge(&self, at: i64) -> bool {
        self.account.is_metered() && self.vendor_off(at).is_none()
    }

    pub(crate) fn plan_may_take(&self, at: i64) -> bool {
        !self.may_charge(at) && self.account.payer() != Payer::Token
    }
}

pub(crate) fn same_codex_payer(before: &AccountSignIn, after: &AccountSignIn) -> bool {
    before.state == after.state
        && before.method == after.method
        && before.identity == after.identity
        && before.plan == after.plan
}

impl Answers {
    pub(crate) fn person(&self, account: &Account) -> AccountOverage {
        self.person.unwrap_or(account.overage)
    }

    pub(crate) fn set_person(&mut self, account: &mut Account, answer: AccountOverage) {
        self.person = Some(answer);
        if account.client == AccountClient::Codex {
            self.reopen_codex_scope(account);
            self.codex_top_up = (answer == AccountOverage::None).then_some(CodexTopUp::Off);
        }
    }

    pub(crate) fn set_codex_top_up(&mut self, account: &Account, answer: CodexTopUp) {
        if (self.evidence.codex_scope_broken || answer == CodexTopUp::DontKnow)
            && self.person(account) == AccountOverage::None
        {
            self.person = Some(AccountOverage::Unknown);
        }
        self.reopen_codex_scope(account);
        self.codex_top_up = Some(answer);
    }

    fn reopen_codex_scope(&mut self, account: &Account) {
        if std::mem::take(&mut self.evidence.codex_scope_broken) {
            // Older builds could save program observations while this scope was broken.
            self.reset_sign_in(account, false);
            self.evidence.sign_in = SignInScope::of(&account.sign_in).map(|mut scope| {
                scope.plan.clone_from(&account.sign_in.plan);
                scope
            });
        }
    }

    pub(crate) fn codex_scope_broken(&self) -> bool {
        self.evidence.codex_scope_broken
    }

    pub(crate) fn break_codex_scope(&mut self, account: &Account) {
        self.reset_sign_in(account, false);
        self.evidence.sign_in = None;
        self.evidence.codex_scope_broken = true;
    }

    /// Keep the last definite sign-in across a silent check, which may still clear the quota.
    pub(crate) fn observe_sign_in(
        &mut self,
        account: &Account,
        observed: &AccountSignIn,
        silent: bool,
        replaced: bool,
    ) {
        let claude = account.client == AccountClient::ClaudeCode;
        let codex = account.client == AccountClient::Codex;
        if !matches!(
            account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) {
            return;
        }
        let previous = self
            .evidence
            .sign_in
            .take()
            .or_else(|| SignInScope::of(&account.sign_in))
            .or_else(|| {
                // Preserve a known break if a later status command gives no answer.
                (claude
                    && matches!(
                        account.sign_in.state,
                        SignInState::SignedOut | SignInState::Expired
                    ))
                .then(SignInScope::default)
            });
        if silent && !replaced {
            self.evidence.sign_in = previous;
            return;
        }
        if !replaced && codex && self.evidence.codex_scope_broken && !chatgpt_sign_in(observed) {
            return;
        }
        if !replaced && codex && observed.state == SignInState::Expired {
            // A later unnamed sign-in cannot establish that the subscription is the same.
            self.evidence.sign_in = Some(previous.unwrap_or_default());
            self.evidence.program = self.evidence.program.map(Observation::without_confirmation);
            return;
        }
        let mut current =
            SignInScope::of(observed).or_else(|| (claude && replaced).then(SignInScope::default));
        let unidentified_return = codex
            && account.sign_in.state != SignInState::SignedIn
            && previous
                .as_ref()
                .is_some_and(|scope| scope.identity.is_none())
            && current.is_some();
        let previous_plan = previous
            .as_ref()
            .and_then(|scope| scope.plan.as_ref())
            .or(account.sign_in.plan.as_ref());
        let changed_plan = codex
            && previous.is_some()
            && chatgpt_sign_in(observed)
            && previous_plan != observed.plan.as_ref();
        let changed_identity = previous.as_ref().is_some_and(|previous| {
            current.as_ref().is_none_or(|current| {
                previous.method != current.method || previous.identity != current.identity
            })
        });
        let was_broken = std::mem::take(&mut self.evidence.codex_scope_broken);
        let changed = replaced
            || was_broken
            || unidentified_return
            || changed_plan
            || changed_identity
            || matches!(
                observed.state,
                SignInState::SignedOut | SignInState::Expired
            );
        if changed {
            // A key, sign-out or expiry already stops a Claude plan start. Retract
            // the person's no when a new subscription sign-in can use it again.
            let resets_person = !claude
                || current
                    .as_ref()
                    .is_some_and(|scope| scope.method.as_deref() == Some("claude.ai"));
            self.reset_sign_in(account, resets_person);
        }
        if codex && let Some(scope) = &mut current {
            scope.plan = observed.plan.clone();
        }
        self.evidence.sign_in = current;
    }

    fn reset_sign_in(&mut self, account: &Account, resets_person: bool) {
        if resets_person && self.person(account) == AccountOverage::None {
            self.person = Some(AccountOverage::Unknown);
        }
        self.codex_top_up = None;
        self.contradicted = false;
        self.evidence.program = None;
        self.evidence.recovery_wait = None;
    }

    fn program_overage(&self, answer: ProgramAnswer) -> Option<AccountOverage> {
        match answer {
            ProgramAnswer::Possible => Some(AccountOverage::Possible),
            ProgramAnswer::None => Some(AccountOverage::None),
            ProgramAnswer::ZeroCredits => {
                (self.codex_top_up == Some(CodexTopUp::Off)).then_some(AccountOverage::None)
            }
        }
    }

    /// Display only: the last program answer, including an expired one. The failure flag lets
    /// read-only plan summaries leave out an account whose last check did not confirm its answer.
    pub(crate) fn last_known_extra_charges(&self) -> Option<LastKnownExtraCharges> {
        if self.evidence.codex_scope_broken {
            return None;
        }
        let observation = self.evidence.program?;
        Some(LastKnownExtraCharges {
            overage: self.program_overage(observation.answer)?,
            source: observation.source,
            checked_at: timestamp(observation.at),
            check_failed: observation.unconfirmed,
        })
    }

    pub(crate) fn reconcile(&mut self, account: &mut Account, at: i64, fresh_ms: i64) {
        self.fresh_ms = fresh_ms;
        let person = self.person(account);
        let broken = self.evidence.codex_scope_broken;
        let observation = self.evidence.program.filter(|one| one.fresh(at, fresh_ms));
        let program_answer = observation.and_then(|one| self.program_overage(one.answer));
        let (answer, source) = if broken {
            (AccountOverage::Unknown, None)
        } else if account.kind != AccountKind::Subscription {
            (person, None)
        } else if person == AccountOverage::Possible || self.codex_top_up == Some(CodexTopUp::On) {
            (AccountOverage::Possible, Some(ExtraChargeSource::Person))
        } else if let Some(answer) = program_answer {
            (answer, observation.map(|one| one.source))
        } else if self.contradicted {
            match self.evidence.program {
                Some(one) if one.answer != ProgramAnswer::Possible => {
                    (AccountOverage::Unknown, None)
                }
                one => (AccountOverage::Possible, one.map(|answer| answer.source)),
            }
        } else {
            (
                person,
                (person != AccountOverage::Unknown).then_some(ExtraChargeSource::Person),
            )
        };
        // A broken scope discards quota evidence, including zero credits.
        let needs_new_answer = broken
            && account.client == AccountClient::Codex
            && account.kind == AccountKind::Subscription
            && chatgpt_sign_in(&account.sign_in);
        let ask_codex_top_up = answer == AccountOverage::Unknown
            && self.codex_top_up.is_none()
            && (needs_new_answer
                || observation.is_some_and(|one| one.answer == ProgramAnswer::ZeroCredits));
        account.overage = answer;
        let last_known = self.last_known_extra_charges();
        account.extra_charges = (source.is_some()
            || last_known.is_some()
            || ask_codex_top_up
            || self.codex_top_up.is_some())
        .then(|| ExtraCharges {
            source,
            checked_at: observation
                .filter(|one| Some(one.source) == source)
                .map(|one| timestamp(one.at)),
            ask_codex_top_up,
            codex_top_up: self.codex_top_up,
            last_known,
        });
    }
}

impl Service {
    /// `wait`: what is left of the press. Without one, this question is the press's only one.
    pub(super) fn read_limits_for_press(
        &self,
        id: &str,
        wait: Option<&PressedWait>,
    ) -> Option<String> {
        self.read_limits_for_press_after(id, None, wait).0
    }

    pub(super) fn read_limits_for_press_after(
        &self,
        id: &str,
        stop: Option<i64>,
        wait: Option<&PressedWait>,
    ) -> (Option<String>, Option<i64>) {
        match wait {
            Some(wait) => wait.ask_after(self, id.into(), stop),
            None => PressedWait::default().ask_after(self, id.into(), stop),
        }
    }

    /// The pressed start can stop waiting without cancelling the account's ordinary quota probe.
    /// That probe owns the same per-account interval and locks as an explicit account check.
    fn wait_for_pressed_charge_reading(
        &self,
        id: String,
        after_stop: Option<i64>,
        until: Instant,
    ) -> Option<PressedLimitAnswer> {
        let service = self.self_weak.get().and_then(Weak::upgrade)?;
        let runtime = self.runtime_handle.get()?;
        let (done, replied) = mpsc::sync_channel(1);
        #[cfg(test)]
        let quota = service.stop_probe("pressed_quota_task");
        runtime.spawn_blocking(move || {
            #[cfg(test)]
            let _quota = quota;
            let answer = if Instant::now() < until {
                service.read_pressed_limits(&id, after_stop).ok()
            } else {
                None
            };
            let _ = done.send(answer);
        });
        // Nobody waits for the answer any more once the core stops.
        while self.pty.check_stopping().is_ok() {
            let left = until.saturating_duration_since(Instant::now());
            match replied.recv_timeout(left.min(STOP_LOOK)) {
                Err(mpsc::RecvTimeoutError::Timeout) if left > STOP_LOOK => {}
                answer => return answer.ok().flatten(),
            }
        }
        None
    }

    /// Reuse the quota read and its per-account interval when the money evidence needs renewal.
    /// Callers do this before committing a launch, outside the store lock.
    pub(crate) fn extra_charges_need_reading(&self, account: &AccountRecord) -> bool {
        account.account.kind == AccountKind::Subscription
            && match account.account.client {
                AccountClient::Antigravity => {
                    account.charges.person(&account.account) == AccountOverage::None
                        && account.charges.evidence.program.is_some_and(|one| {
                            one.source == ExtraChargeSource::AntigravitySettings
                                && one.answer == ProgramAnswer::Possible
                        })
                }
                AccountClient::ClaudeCode | AccountClient::Codex => !account
                    .charges
                    .evidence
                    .program
                    .is_some_and(|one| one.fresh(now(), self.accounts.limits.fresh_ms)),
                _ => false,
            }
    }
}
