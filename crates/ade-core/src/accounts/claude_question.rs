//! What the core asks Claude Code about an account's folder, and in which order (accounts.md 1.5).
//!
//! The question about the limits comes first and alone, since it waits for the renewal of a
//! sign-in that has run out. `claude auth status` waits only 8.5 s for one and then loses it, so
//! it runs only where the question has shown that nothing is left to renew or to lose.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use ade_platform::{FileId, HostOs, Stage, host_os};

use super::{
    Result,
    claude_usage::{self, Answer, Outcome, PROOF_MS, Said},
    get,
    limits::LimitRead,
    model_catalog::claude_list,
    recovery_payer::{self, Waiting},
    sign_in::ClaudeOwner,
    sign_in_mark::Mark,
    store_error,
    whole_run::{self, HELD, Input, Look, Run, Turn},
};
use crate::{
    ipc::internal,
    store::{AccountRecord, Episode, Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountLimitWindow, AccountSignIn, HomeLocation, LimitSource,
            LimitVerdict, Payer, ReadLimitsResult, SignInSource, SignInState,
            parse_limit_timestamp,
        },
        usage::UsageNoneWhy,
    },
};

/// Who wants to know, which decides what is stored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    /// A reading of an account on which no session runs.
    Idle,
    /// A reading beside a live session, whose own reports count more than a failure of this one.
    Beside,
    /// A check of the sign-in: `claude auth status` follows and says who is signed in.
    Check,
}

/// Whether the client is also asked for its models, after the limits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Models {
    NotAsked,
    /// The caller takes the limits at once, and the list is kept when it comes.
    Later,
    /// The caller takes both, so it waits for the list as well.
    Waited,
    /// As `Waited`, for a refresh of the list: also of a client that brought none lately.
    Anyway,
}

pub(super) enum Asked {
    /// This folder or this version is never asked.
    Unable(UsageNoneWhy, Turn),
    /// The client has answered. Without `Said` that tells nothing of the sign-in. Without a turn
    /// the client is held, since it can be renewing the sign-in, and keeps the folder.
    Said(Option<Said>, Option<Turn>),
    /// The client goes on without us, or could not even be asked for its version.
    NoAnswer,
}

/// What a start on an account needs to know of its sign-in (accounts.md 5.3, check 4).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    /// A person moves a role there.
    ByHand,
    /// The core moves a role there by itself.
    Automatic,
    /// Nobody pressed for a start whose room is judged elsewhere: who pays now?
    Unpressed { renew_charges: bool },
    /// A role goes on under the account it had.
    Again,
    /// A start that rests on an announced time alone, with no reading that proves it (ADE-835).
    /// Only what the client says now counts: not the stored sign-in, and not an answer that it gave
    /// earlier, since a key can have been signed in since.
    ByTime,
}

pub(super) enum Live {
    SignIn(AccountSignIn),
    /// Nobody is signed in there, or the service has refused the sign-in, which is over then.
    Nobody(AccountSignIn),
    NoAnswer,
    /// No answer to a move by hand, where nobody can ask for new numbers. The first word of the
    /// client counts for the whole try, so no later step of it asks again.
    Silent,
    /// The client has just said that it is on a plan of an organisation, which gives no numbers.
    /// What was read before is none any more, and adehq moves nobody by itself without them.
    NoNumbers,
}

/// The sign-in as the answer to the question tells it: a plan of claude.ai.
pub(super) fn by_answer(at: i64) -> AccountSignIn {
    AccountSignIn {
        state: SignInState::SignedIn,
        source: SignInSource::VendorStatus,
        method: Some("claude.ai".into()),
        checked_at: Some(timestamp(at)),
        ..AccountSignIn::default()
    }
}

fn numbers_at(denied: Option<&AccountSignIn>, asked: i64) -> AccountSignIn {
    let named = denied.and_then(given_at);
    by_answer(named.map_or(asked, |named| named.min(asked)))
}

fn fresh_numbers(denied: Option<&AccountSignIn>, asked: i64) -> AccountSignIn {
    // A fresh quota answer proves a sign-in after a sign-out, but cannot identify the payer.
    let still_counts = denied.filter(|word| {
        word.state != SignInState::SignedOut || given_at(word).is_none_or(|at| at >= asked)
    });
    numbers_at(still_counts, asked)
}

/// The account when its client has no sign-in any more. It is `expired` only when our own question
/// met the refusal of the service. Without that a person can have signed out as well.
fn ended(stored: &AccountSignIn, refused: bool, at: i64) -> AccountSignIn {
    AccountSignIn {
        state: if refused {
            SignInState::Expired
        } else {
            SignInState::SignedOut
        },
        source: SignInSource::VendorStatus,
        checked_at: Some(timestamp(at)),
        expires_at: None,
        ..stored.clone()
    }
}

/// A lost sign-in stays lost until a new one: after the refusal the client says no more than that
/// nobody is signed in.
pub(super) fn still_lost(stored: &AccountSignIn, told: AccountSignIn) -> AccountSignIn {
    if stored.state == SignInState::Expired && told.state == SignInState::SignedOut {
        AccountSignIn {
            state: SignInState::Expired,
            ..told
        }
    } else {
        told
    }
}

/// When the numbers of each account's last answer were given, and in which folder. The status line
/// of a session replaces the stored numbers, but it takes away no proof of the sign-in.
pub(crate) struct Proofs {
    /// Since when this run of the core knows what the clients say. What they named before is
    /// forgotten, so numbers that are older do not say who pays.
    since: i64,
    /// With the sign-in that was in the folder before the question.
    given: Mutex<HashMap<String, (FileId, i64, Mark)>>,
    /// A discarded quota answer counts only toward the minimum time between questions.
    discarded: Mutex<HashMap<String, (FileId, i64)>>,
    logins: Mutex<HashMap<String, (FileId, i64)>>,
    charge_questions: Mutex<HashMap<String, ChargeQuestion>>,
    /// What the client last named where that was another sign-in than the plan's, or none. Numbers
    /// prove nothing there until it names the plan again.
    denied: Mutex<HashMap<String, (FileId, AccountSignIn)>>,
    /// Where the client last named the plan, whatever is stored, and the sign-in that was in the
    /// folder when it was asked.
    plans: Mutex<HashMap<String, Plan>>,
    copy_owners: Mutex<HashMap<String, CopyOwner>>,
}

fn revoke_for_owner(previous: Option<&ClaudeOwner>, current: Option<&ClaudeOwner>) -> bool {
    current.is_none() || previous.is_some_and(|known| Some(known) != current)
}

#[test]
fn a_first_known_owner_keeps_consent_but_a_changed_or_lost_owner_does_not() {
    let a = ClaudeOwner {
        login: "a".into(),
        organization: uuid::Uuid::now_v7(),
    };
    let b = ClaudeOwner {
        login: "b".into(),
        organization: a.organization,
    };
    assert!(!revoke_for_owner(None, Some(&a)));
    assert!(!revoke_for_owner(Some(&a), Some(&a)));
    assert!(revoke_for_owner(Some(&a), Some(&b)));
    assert!(revoke_for_owner(Some(&a), None));
    assert!(revoke_for_owner(None, None));
}

struct CopyOwner {
    folder: FileId,
    at: i64,
    owner: Option<ClaudeOwner>,
}

struct Plan {
    folder: FileId,
    at: i64,
    mark: Option<Mark>,
}

/// When the client was asked for this answer.
fn given_at(answer: &AccountSignIn) -> Option<i64> {
    parse_limit_timestamp(answer.checked_at.as_deref()?)
}

/// The same for the answer that is stored. `None` where that one says nothing.
fn stored_at(row: &AccountRecord) -> Option<i64> {
    let stored = &row.account.sign_in;
    given_at(stored).filter(|_| stored.state != SignInState::Unknown)
}

/// Whether adehq has stored that nobody is signed in there, or that the sign-in has expired.
fn is_over(row: &AccountRecord) -> bool {
    matches!(
        row.account.sign_in.state,
        SignInState::SignedOut | SignInState::Expired
    )
}

/// The same, and it was heard no earlier than `at`.
pub(crate) fn over_since(row: &AccountRecord, at: i64) -> bool {
    is_over(row) && stored_at(row).is_some_and(|stored| stored >= at)
}

struct ChargeQuestion {
    folder: FileId,
    sign_in: AccountSignIn,
    at: i64,
}

impl Default for Proofs {
    fn default() -> Self {
        Self {
            since: now(),
            given: Mutex::default(),
            discarded: Mutex::default(),
            logins: Mutex::default(),
            charge_questions: Mutex::default(),
            denied: Mutex::default(),
            plans: Mutex::default(),
            copy_owners: Mutex::default(),
        }
    }
}

impl Proofs {
    pub(super) fn same_copy_organization(
        &self,
        store: &Store,
        accounts: &[String],
    ) -> Option<bool> {
        let owners = self.copy_owners.lock().expect("copy owners poisoned");
        let at = now();
        let mut organization = None;
        for id in accounts {
            let account = store.account(id).ok()??;
            let known = owners.get(id)?;
            if !known.folder.same_object(&account.file_id)
                || !(0..super::sign_in::FRESH_MS).contains(&at.saturating_sub(known.at))
                || account.account.sign_in.state != SignInState::SignedIn
            {
                return None;
            }
            let current = known.owner.as_ref()?.organization;
            if organization.is_some_and(|prior| prior != current) {
                return Some(false);
            }
            organization = Some(current);
        }
        organization.map(|_| true)
    }

    /// Identity stays in memory; only the approval is removed when a known login changes.
    pub(super) fn note_copy_owner(
        &self,
        store: &Store,
        row: &AccountRecord,
        at: i64,
        owner: Option<&ClaudeOwner>,
    ) -> std::result::Result<bool, StoreError> {
        let mut owners = self.copy_owners.lock().expect("copy owners poisoned");
        let id = &row.account.id;
        let previous = owners
            .get(id)
            .filter(|previous| previous.folder.same_object(&row.file_id));
        if previous.is_some_and(|previous| previous.at > at) {
            return Ok(false);
        }
        if revoke_for_owner(previous.and_then(|known| known.owner.as_ref()), owner) {
            store.revoke_claude_copy_account(id)?;
        }
        owners.insert(
            id.clone(),
            CopyOwner {
                folder: row.file_id.clone(),
                at,
                owner: owner.cloned(),
            },
        );
        Ok(true)
    }

    /// A client's saved copy can outlive the sign-in it belongs to.
    pub(super) fn login_ended(&self, row: &AccountRecord, at: i64) {
        let id = &row.account.id;
        self.given.lock().expect("proofs poisoned").remove(id);
        self.discarded.lock().expect("proofs poisoned").remove(id);
        self.logins
            .lock()
            .expect("logins poisoned")
            .insert(id.clone(), (row.file_id.clone(), at));
    }

    fn asked_about_charges(&self, row: &AccountRecord, at: i64) {
        let question = ChargeQuestion {
            folder: row.file_id.clone(),
            sign_in: row.account.sign_in.clone(),
            at,
        };
        self.charge_questions
            .lock()
            .expect("charge questions poisoned")
            .insert(row.account.id.clone(), question);
    }

    fn last_charge_question(&self, row: &AccountRecord) -> Option<i64> {
        let questions = self
            .charge_questions
            .lock()
            .expect("charge questions poisoned");
        let question = questions.get(&row.account.id)?;
        (question.folder == row.file_id && question.sign_in == row.account.sign_in)
            .then_some(question.at)
    }

    /// What the client said when it was asked who is signed in, whoever asked and for whatever.
    /// Whether the account shows another payer from now on.
    #[must_use]
    pub(super) fn told(
        &self,
        row: &AccountRecord,
        live: &AccountSignIn,
        mark: Option<Mark>,
    ) -> bool {
        let method = |key: Option<AccountSignIn>| key.and_then(|key| key.method);
        let before = method(self.named_key(row));
        self.keep(row, live, mark);
        method(self.named_key(row)) != before
    }

    fn keep(&self, row: &AccountRecord, live: &AccountSignIn, mark: Option<Mark>) {
        let word = match row.account.client {
            AccountClient::Codex => "chatgpt",
            _ => "claude.ai",
        };
        let plan = live.state == SignInState::SignedIn && live.method.as_deref() == Some(word);
        let id = &row.account.id;
        let mut denied = self.denied.lock().expect("proofs poisoned");
        let mut plans = self.plans.lock().expect("proofs poisoned");
        if plan {
            denied.remove(id);
            let named = Plan {
                folder: row.file_id.clone(),
                at: given_at(live).unwrap_or_else(now),
                mark,
            };
            plans.insert(id.clone(), named);
        } else {
            plans.remove(id);
            denied.insert(id.clone(), (row.file_id.clone(), live.clone()));
        }
    }

    /// That other sign-in, unless the client that is signed in now by what is stored said so later. Of
    /// two answers of the same moment the stricter one counts, which is this one.
    pub(super) fn denied(&self, row: &AccountRecord) -> Option<AccountSignIn> {
        let denied = self.denied.lock().expect("proofs poisoned");
        let (folder, live) = denied.get(&row.account.id)?;
        let given = given_at(live).unwrap_or_else(now);
        let signed_in = row.account.sign_in.state == SignInState::SignedIn;
        let stands = !signed_in || stored_at(row).is_none_or(|stored| stored <= given);
        (*folder == row.file_id && stands).then(|| live.clone())
    }

    /// The plan by the numbers alone, to be stored. They do not say who is signed in, so they never
    /// count as newer than another sign-in that the client has named.
    pub(crate) fn by_numbers(&self, row: &AccountRecord, at: i64) -> AccountSignIn {
        numbers_at(self.denied(row).as_ref(), at)
    }

    /// Whether the client named the plan when it was last asked who is signed in. Numbers alone do
    /// not say it. Another sign-in that is stored counts from the same moment on.
    pub(super) fn names_the_plan(&self, row: &AccountRecord) -> bool {
        let plans = self.plans.lock().expect("proofs poisoned");
        (plans.get(&row.account.id)).is_some_and(|named| {
            named.folder == row.file_id && stored_at(row).is_none_or(|stored| stored < named.at)
        })
    }

    /// Whether it did so within the time for which one answer serves others.
    fn named_the_plan_lately(&self, row: &AccountRecord) -> bool {
        let plans = self.plans.lock().expect("proofs poisoned");
        let named = plans.get(&row.account.id);
        named.is_some_and(|named| (0..=PROOF_MS).contains(&(now() - named.at)))
    }

    /// The sign-in in the folder for which the client last named the plan.
    pub(crate) fn plan_mark(&self, row: &AccountRecord) -> Option<Mark> {
        let plans = self.plans.lock().expect("proofs poisoned");
        let named = plans.get(&row.account.id)?;
        (named.mark.clone()).filter(|_| named.folder == row.file_id)
    }

    /// Whether the client has named a key since it last named the plan, whatever is stored.
    pub(crate) fn names_a_key(&self, row: &AccountRecord) -> bool {
        self.named_key(row).is_some()
    }

    /// The sign-in with that key.
    pub(super) fn named_key(&self, row: &AccountRecord) -> Option<AccountSignIn> {
        self.denied(row).filter(|live| {
            let mut account = row.account.clone();
            account.sign_in = live.clone();
            account.payer() == Payer::Key
        })
    }

    fn before_login(&self, row: &AccountRecord, given: i64) -> bool {
        self.logins
            .lock()
            .expect("logins poisoned")
            .get(&row.account.id)
            .is_some_and(|(folder, at)| *folder == row.file_id && given < *at)
    }

    fn note(&self, row: &AccountRecord, given: i64, mark: Mark) {
        let proof = (row.file_id.clone(), given, mark);
        let mut proofs = self.given.lock().expect("proofs poisoned");
        proofs.insert(row.account.id.clone(), proof);
    }

    fn note_discarded(&self, row: &AccountRecord, asked_at: i64) {
        let mut discarded = self.discarded.lock().expect("proofs poisoned");
        let id = &row.account.id;
        if discarded
            .get(id)
            .is_none_or(|(folder, previous)| *folder != row.file_id || asked_at > *previous)
        {
            discarded.insert(id.clone(), (row.file_id.clone(), asked_at));
        }
    }

    fn discarded_at(&self, row: &AccountRecord) -> Option<i64> {
        let discarded = self.discarded.lock().expect("proofs poisoned");
        let (folder, at) = discarded.get(&row.account.id)?;
        (*folder == row.file_id).then_some(*at)
    }

    /// When the numbers were given that still prove the sign-in.
    fn given(&self, row: &AccountRecord) -> Option<i64> {
        self.proof(row).map(|(given, _)| given)
    }

    fn proof(&self, row: &AccountRecord) -> Option<(i64, Mark)> {
        let proofs = self.given.lock().expect("proofs poisoned");
        let (folder, given, mark) = proofs.get(&row.account.id)?;
        let stands = *folder == row.file_id && (0..=PROOF_MS).contains(&(now() - given));
        stands.then(|| (*given, mark.clone()))
    }

    #[cfg(test)]
    pub(crate) fn age(&self, by: i64) {
        let mut proofs = self.given.lock().expect("proofs poisoned");
        proofs.values_mut().for_each(|(_, given, _)| *given -= by);
    }

    /// As if the clients had last named the plan `by` earlier.
    #[cfg(test)]
    pub(crate) fn age_plans(&self, by: i64) {
        let mut plans = self.plans.lock().expect("proofs poisoned");
        plans.values_mut().for_each(|named| named.at -= by);
    }

    /// As if adehq had been started again since: what the clients named before is forgotten.
    #[cfg(test)]
    pub(crate) fn forget_names(&self) {
        self.denied.lock().expect("proofs poisoned").clear();
        self.plans.lock().expect("proofs poisoned").clear();
    }
}

/// An answer that named a plan.
struct Named {
    folder: FileId,
    sign_in: AccountSignIn,
    at: i64,
    /// The sign-in that was in the folder before the question.
    mark: Mark,
    /// Its numbers when their time is unknown.
    undated: Option<Vec<AccountLimitWindow>>,
    recovery: Option<recovery_payer::Answer>,
}

/// The last such answer of each account. It serves only roles that go on under their own account
/// (accounts.md 4.4 and 5.3), and nothing of it is stored.
#[derive(Default)]
pub(crate) struct Answers(Mutex<HashMap<String, Named>>);

impl Answers {
    fn note(
        &self,
        row: &AccountRecord,
        undated: Option<Vec<AccountLimitWindow>>,
        mark: Mark,
        recovery: Option<recovery_payer::Answer>,
    ) {
        let mut answers = self.0.lock().expect("answers poisoned");
        let recovery = recovery.or_else(|| {
            let old = answers.get_mut(&row.account.id)?;
            if old.folder == row.file_id && old.sign_in == row.account.sign_in {
                old.recovery.take()
            } else {
                None
            }
        });
        answers.insert(
            row.account.id.clone(),
            Named {
                folder: row.file_id.clone(),
                sign_in: row.account.sign_in.clone(),
                at: now(),
                mark,
                undated,
                recovery,
            },
        );
    }

    /// What `read` takes from the answer while it counts: as long as numbers prove a sign-in, for
    /// the same folder and the sign-in that was stored then.
    fn read<T>(&self, row: &AccountRecord, read: impl FnOnce(&Named) -> T) -> Option<T> {
        let answers = self.0.lock().expect("answers poisoned");
        let named = answers.get(&row.account.id)?;
        let counts = named.folder == row.file_id
            && named.sign_in == row.account.sign_in
            && (0..=PROOF_MS).contains(&(now() - named.at));
        counts.then(|| read(named))
    }
}

impl Service {
    pub(crate) fn keep_recovery_payer(
        &self,
        row: &AccountRecord,
        waiting: Waiting,
        cwd: Option<&Path>,
        asked_at: i64,
        mark: Mark,
    ) {
        if waiting.account != row.account.id || !mark.allows_start(&self.sign_in_mark(row)) {
            return;
        }
        let mut answers = self.accounts.answers.0.lock().expect("answers poisoned");
        let named = answers
            .entry(row.account.id.clone())
            .or_insert_with(|| Named {
                folder: row.file_id.clone(),
                sign_in: row.account.sign_in.clone(),
                at: asked_at,
                mark: mark.clone(),
                undated: None,
                recovery: None,
            });
        if named.folder == row.file_id && named.sign_in == row.account.sign_in {
            named.recovery = Some(recovery_payer::Answer {
                waiting,
                cwd: cwd.map(Path::to_owned),
                asked_at,
                mark,
            });
        }
    }

    pub(crate) fn take_recovery_payer(
        &self,
        row: &AccountRecord,
        episode: &Episode,
        cwd: &Path,
    ) -> Option<(i64, Mark)> {
        if self.accounts.proofs.denied(row).is_some() {
            return None;
        }
        let current = self.sign_in_mark(row);
        let mut answers = self.accounts.answers.0.lock().expect("answers poisoned");
        let named = answers.get_mut(&row.account.id)?;
        let answer = named.recovery.as_mut()?;
        if named.folder != row.file_id
            || named.sign_in != row.account.sign_in
            || !(0..=PROOF_MS).contains(&(now() - answer.asked_at))
            || !answer.mark.allows_start(&current)
        {
            named.recovery = None;
            return None;
        }
        if answer.cwd.as_deref().is_some_and(|asked| asked != cwd) || !answer.waiting.take(episode)
        {
            return None;
        }
        Some((answer.asked_at, answer.mark.clone()))
    }

    /// What the numbers of an unknown time say of a session that goes on under its own account: the
    /// verdict by the start bound, and when a full window resets.
    pub(crate) fn undated_verdict(
        &self,
        row: &AccountRecord,
    ) -> Option<(LimitVerdict, Option<i64>)> {
        let windows = (self.accounts.answers).read(row, |named| named.undated.clone())??;
        let (limits, at) = (&self.accounts.limits, now());
        let reading = limits.reading(LimitSource::ClaudeUsageControl, windows, true, at);
        let proved_off = row.vendor_off(at).is_some();
        let verdict = limits.start_verdict_at(Some(&reading), at, proved_off);
        Some((verdict, limits.closed_until(&reading, proved_off)))
    }

    pub(crate) fn undated_room(&self, row: &AccountRecord) -> bool {
        (self.undated_verdict(row)).is_some_and(|(verdict, _)| verdict == LimitVerdict::Room)
    }

    /// The same by an answer that came after `since`.
    pub(crate) fn undated_room_since(&self, row: &AccountRecord, since: i64) -> bool {
        (self.accounts.answers.read(row, |named| named.at)).is_some_and(|at| at > since)
            && self.undated_room(row)
    }

    /// Whether an answer of the last minute proves the sign-in.
    fn claude_proved(&self, row: &AccountRecord) -> bool {
        let stored = row.account.limits.as_ref().is_some_and(|reading| {
            reading.source == LimitSource::ClaudeUsageControl
                && reading.age_ms(now()).is_some_and(|age| age <= PROOF_MS)
        });
        row.limit_failure.is_none()
            && row.account.sign_in.state == SignInState::SignedIn
            && (stored || self.accounts.proofs.given(row).is_some())
    }

    /// The same for a start before which nobody asks who pays: what the client named before this run
    /// of the core is forgotten, so older numbers do not speak for it.
    fn proves_who_pays(&self, row: &AccountRecord) -> bool {
        let since = self.accounts.proofs.since;
        let read_now = row.account.limits.as_ref().is_some_and(|reading| {
            parse_limit_timestamp(&reading.read_at).is_some_and(|read| read >= since)
        });
        self.claude_proved(row) && (read_now || self.accounts.proofs.given(row).is_some())
    }

    /// How the sign-in of Claude Code in the folder of `row` looks now.
    pub(crate) fn sign_in_mark(&self, row: &AccountRecord) -> Mark {
        let home = self.platform.paths.home();
        let profiles = if host_os() == HostOs::Windows {
            home.join("AppData").join("Roaming").join("Anthropic")
        } else {
            home.join(".config").join("anthropic")
        };
        Mark::of(
            row.canonical.as_path(),
            &self.claude_state_file(row),
            &profiles,
        )
    }

    /// Whether somebody has signed in there since the client last named the plan, or nobody can say.
    /// A client that renews its sign-in while it is asked changes the folder too, so the next
    /// question notes the new one. Without any such word there is nothing to compare.
    fn signed_in_since(&self, row: &AccountRecord) -> bool {
        let named = [
            self.accounts.answers.read(row, |named| named.mark.clone()),
            self.accounts.proofs.proof(row).map(|(_, mark)| mark),
            self.accounts.proofs.plan_mark(row),
        ];
        let mut named = named.into_iter().flatten().peekable();
        named.peek().is_some() && {
            let now = self.sign_in_mark(row);
            !named.any(|then| then.is_still(&now))
        }
    }

    /// Whether nobody has to ask who pays there right now: the client named the plan a moment ago, and
    /// the same sign-in is still in the folder. If it has said since then that nobody is signed in, that
    /// counts. The settings are looked at elsewhere.
    pub(crate) fn plan_just_named(&self, row: &AccountRecord) -> bool {
        let proofs = &self.accounts.proofs;
        !recovery_payer::scoped()
            && proofs.named_the_plan_lately(row)
            && (!is_over(row) && row.account.payer() == Payer::Plan || proofs.names_the_plan(row))
            && proofs
                .plan_mark(row)
                .is_some_and(|then| then.is_still(&self.sign_in_mark(row)))
    }

    /// The right to run Claude Code in the folder of `row`. `None` when a client of the core is
    /// still there after the time a reading may take.
    pub(super) fn claude_turn(&self, row: &AccountRecord) -> Option<Turn> {
        let until = Instant::now() + self.accounts.vendor_timeout;
        self.accounts.folders.enter(row.canonical.as_path(), until)
    }

    fn holds_claude(&self, row: &AccountRecord, bound: Duration) -> bool {
        let folder = row.canonical.as_path();
        self.accounts.folders.holds(folder, bound)
    }

    /// Whether the account has no list of models, or one that is old.
    fn claude_models_wanted(&self, row: &AccountRecord) -> bool {
        let lists = &self.accounts.model_catalogs.lists;
        lists
            .kept(self.platform.paths.as_ref(), row)
            .is_none_or(|kept| now() - kept.read_at >= claude_list::FRESH_MS)
    }

    /// Drops the list and the remembered miss: whoever is in the folder now is asked anew.
    pub(super) fn forget_claude_models(&self, id: &str) {
        let lists = &self.accounts.model_catalogs.lists;
        lists.remove(self.platform.paths.as_ref(), id);
    }

    /// The reading of a Claude Code account from its client (accounts.md 4.1).
    #[cfg_attr(test, track_caller)]
    pub(super) fn read_claude_limits(
        &self,
        id: &str,
        beside: bool,
        reading: &mut LimitRead,
    ) -> Result<ReadLimitsResult> {
        Ok(self.claude_reading_with(id, beside, false, reading)?.0)
    }

    /// The reading, and whether the client was asked. `for_models`: a person or a form waits for
    /// the list of models, so it is asked for whatever its age, and waited for.
    #[cfg_attr(test, track_caller)]
    pub(super) fn claude_reading(
        &self,
        id: &str,
        beside: bool,
        for_models: bool,
    ) -> Result<(ReadLimitsResult, bool)> {
        self.claude_reading_with(id, beside, for_models, &mut LimitRead::default())
    }

    #[cfg_attr(test, track_caller)]
    fn claude_reading_with(
        &self,
        id: &str,
        beside: bool,
        for_models: bool,
        reading: &mut LimitRead,
    ) -> Result<(ReadLimitsResult, bool)> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let before = get(&handle.lock().expect("store poisoned"), id)?;
        self.require_account_home(&before)?;
        let folder = before.canonical.as_path();
        let turn = if for_models {
            let until = Instant::now() + self.accounts.vendor_timeout;
            self.accounts.folders.enter_after(folder, until)
        } else if self.accounts.folders.lingers(folder) {
            // The client there has just brought the numbers, and is being asked for its models.
            let kept = before.account.limits;
            return Ok((self.limit_result(id, kept, now()), false));
        } else {
            self.claude_turn(&before)
        };
        let (row, turn) = {
            let mut store = handle.lock().expect("store poisoned");
            // What came in while another client had the folder.
            let mut row = get(&store, id)?;
            let at = now();
            self.require_account_home(&row)?;
            if row.canonical != before.canonical
                || !beside && store.has_live_claude_account(id).map_err(store_error)?
            {
                return Ok((self.limit_result(id, row.account.limits, at), false));
            }
            let unavailable = claude_usage::unavailable(&row);
            // From our own question on, since the numbers can be older than it.
            let asked = match (&row.limit_failure, &row.account.limits) {
                (Some((_, asked)), _) => Some(*asked),
                (None, Some(reading))
                    if unavailable.is_none()
                        && reading.source == LimitSource::ClaudeUsageControl =>
                {
                    store.limits_stored_at(id).map_err(store_error)?
                }
                _ => None,
            }
            .max(self.accounts.proofs.discarded_at(&row));
            // A session has brought newer numbers since the last answer. The client would only
            // repeat that answer, and the core would have to hold it.
            let read = (row.account.limits.as_ref())
                .and_then(|reading| parse_limit_timestamp(&reading.read_at));
            // The newer numbers cannot answer a question that recovery still needs to put.
            let repeats = reading.charge_question.is_none()
                && unavailable.is_none()
                && read
                    .zip(self.accounts.proofs.given(&row))
                    .is_some_and(|(read, given)| read > given);
            let interval = self.accounts.limits.min_interval_ms;
            let recent = if let Some(stop) = reading.after_stop {
                self.accounts
                    .limits
                    .asked_after_stop(&store, id, stop, at)?
            } else {
                reading.floor_until = asked
                    .filter(|asked| at.saturating_sub(*asked) < interval)
                    .map(|asked| asked.saturating_add(interval));
                repeats || reading.floor_until.is_some()
            };
            if recent {
                return Ok((self.limit_result(id, row.account.limits, at), false));
            }
            if let Some(why) = unavailable {
                // The reason itself is all that is known of a plan that is never asked again.
                // A folder that cannot be asked keeps its last numbers: only a sign-out, or a
                // sign-in that has expired, takes them away.
                if !beside
                    && why != UsageNoneWhy::ClaudePlanUnsupported
                    && matches!(
                        row.account.sign_in.state,
                        SignInState::SignedOut | SignInState::Expired
                    )
                    && store
                        .save_account_limits(&mut row, None, at)
                        .map_err(store_error)?
                {
                    self.publish_account(row.clone(), false);
                }
                return Ok((self.limit_result(id, row.account.limits, at), false));
            }
            (row, turn)
        };
        let ask = if beside { Ask::Beside } else { Ask::Idle };
        let mut asked = false;
        match turn {
            None => self.no_claude_answer(&row, ask)?,
            Some(turn) => {
                let models = if for_models {
                    Models::Anyway
                } else if self.claude_models_wanted(&row) {
                    Models::Later
                } else {
                    Models::NotAsked
                };
                if let Asked::Unable(why, _turn) =
                    self.ask_claude_recording(&row, turn, ask, models, reading)?
                {
                    self.store_claude_answer(&row, Answer::none(why), None, ask, None, None)?;
                } else {
                    asked = true;
                }
            }
        }
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        Ok((self.limit_result(id, row.account.limits, now()), asked))
    }

    /// Asks the client in the folder of `row` for the limits. What it says is stored, also when
    /// it comes after the caller has stopped waiting.
    #[cfg_attr(test, track_caller)]
    pub(super) fn ask_claude(
        &self,
        row: &AccountRecord,
        turn: Turn,
        ask: Ask,
        models: Models,
    ) -> Result<Asked> {
        self.ask_claude_recording(row, turn, ask, models, &mut LimitRead::default())
    }

    #[cfg_attr(test, track_caller)]
    fn ask_claude_recording(
        &self,
        row: &AccountRecord,
        turn: Turn,
        ask: Ask,
        models: Models,
        reading: &mut LimitRead,
    ) -> Result<Asked> {
        let timeout = self.accounts.vendor_timeout;
        let until = Instant::now() + timeout;
        if let Some(why) = claude_usage::unaskable(row) {
            return Ok(Asked::Unable(why, turn));
        }
        let question = match claude_usage::prepare(&self.platform, row, |program, env| {
            super::detection::version(&self.platform, env, program, timeout)
        }) {
            Ok(question) => question,
            // It can go well the next time, so nothing else may run in its place.
            Err(why @ UsageNoneWhy::ClaudeProbeFailed) => {
                self.store_claude_answer(row, Answer::none(why), None, ask, None, None)?;
                return Ok(Asked::NoAnswer);
            }
            Err(why) => return Ok(Asked::Unable(why, turn)),
        };
        let blocked = self
            .store_handle()
            .ok_or_else(internal)?
            .lock()
            .expect("store poisoned")
            .claude_usage_probe_blocked(&row.account.id, &question.version)
            .map_err(store_error)?;
        if blocked {
            let why = row
                .limit_failure
                .map(|(why, _)| why)
                .filter(|why| {
                    matches!(
                        why,
                        UsageNoneWhy::ClaudeModelCall | UsageNoneWhy::ClaudeCaptureIncomplete
                    )
                })
                .unwrap_or(UsageNoneWhy::ProbeBlocked);
            return Ok(Asked::Unable(why, turn));
        }
        let lists = &self.accounts.model_catalogs.lists;
        // A client that gives no list would be held for it at every reading.
        let models = match models {
            Models::Later | Models::Waited if lists.missed(row, &question.version, now()) => {
                Models::NotAsked
            }
            models => models,
        };
        let follows = models != Models::NotAsked;
        self.require_account_home(row)?;
        let state = self.claude_state_file(row);
        // Before the client runs: a sign-in that comes while it answers is none that it speaks of.
        let mark = self.sign_in_mark(row);
        let asked = now();
        let look: Look = {
            let state = state.clone();
            Box::new(move |output, last| claude_usage::after_answer(output, &state, asked, last))
        };
        #[cfg(test)]
        let caller = std::panic::Location::caller();
        let sent = {
            let charge_question = reading.charge_question.clone();
            let service = self.self_weak.get().cloned();
            let row = row.clone();
            Box::new(move || {
                if let Some(sent) = charge_question {
                    sent.store(true, Ordering::Relaxed);
                }
                if let Some(service) = service.and_then(|service| service.upgrade()) {
                    #[cfg(test)]
                    {
                        let file = caller.file();
                        let road = file.rsplit_once("/src/").map_or(file, |(_, road)| road);
                        let tag = format!("{} road={road}:{}", row.account.id, caller.line());
                        service
                            .platform
                            .trace
                            .emit(&tag, None, Stage::Core("test.usage_origin"));
                    }
                    service.accounts.proofs.asked_about_charges(&row, asked);
                }
            })
        };
        let late = {
            let service = self.self_weak.get().cloned();
            let (row, state) = (row.clone(), state.clone());
            let (version, mark) = (question.version.clone(), mark.clone());
            move |(output, proof)| {
                let Some(service) = service.and_then(|service| service.upgrade()) else {
                    return;
                };
                let answer = claude_usage::answer_after(Some(output), proof, &state, asked);
                if follows {
                    service.note_no_models(&row, &version, &answer);
                }
                service.trace("account.claude_usage_late");
                if service
                    .store_claude_answer(&row, answer, Some(&version), ask, Some(mark), None)
                    .is_err()
                {
                    service.trace("account.claude_usage_late_lost");
                }
            }
        };
        let run = whole_run::run(
            &self.platform,
            &question.spec,
            Some(Input {
                frame: claude_usage::CONTROL_REQUEST,
                sent: Some(sent),
                look,
                introduces: false,
                follow: follows.then(|| claude_usage::list_follow_up(models == Models::Later)),
            }),
            claude_usage::OUTPUT_BYTES,
            turn,
            until,
            late,
        );
        let (answer, turn) = match run {
            Run::GoesOn => {
                self.no_claude_answer(row, ask)?;
                return Ok(Asked::NoAnswer);
            }
            Run::Ended(output, proof, turn) => {
                let answer = claude_usage::answer_after(output, proof, &state, asked);
                if follows {
                    self.note_no_models(row, &question.version, &answer);
                }
                (answer, Some(turn))
            }
            // By the look that decided it, so that the two cannot differ.
            Run::Held(output, given) => {
                let answer = claude_usage::answer_given(Some(output), asked, |_| given);
                (answer, None)
            }
        };
        let said = answer.said;
        let gone = matches!(said, Some(Said::Nobody | Said::Refused));
        if gone {
            self.forget_claude_models(&row.account.id);
        }
        if ask != Ask::Check || !gone {
            let waiting = reading.waiting.take();
            reading.fresh = self.store_claude_answer(
                row,
                answer,
                Some(&question.version),
                ask,
                Some(mark),
                waiting.map(|waiting| (waiting, asked)),
            )?;
        }
        Ok(Asked::Said(said, turn))
    }

    /// A client that was to be asked for its models and brought none is not asked again for as
    /// long as a list counts, unless somebody who wanted the folder cut its turn short.
    fn note_no_models(&self, row: &AccountRecord, version: &str, answer: &Answer) {
        if matches!(answer.said, Some(Said::Fresh))
            && answer.list.is_none()
            && !self.accounts.folders.gives_way(row.canonical.as_path())
        {
            let lists = &self.accounts.model_catalogs.lists;
            lists.miss(row, version, now());
        }
    }

    /// The file in which the client keeps its own state: in the account's folder, but beside the
    /// client's default one.
    pub(super) fn claude_state_file(&self, row: &AccountRecord) -> PathBuf {
        let folder = if row.account.home.location == HomeLocation::ClientDefault {
            self.platform.paths.home()
        } else {
            row.canonical.as_path()
        };
        folder.join(".claude.json")
    }

    /// The client did not answer in time. The last reading stays, with its own time.
    fn no_claude_answer(&self, row: &AccountRecord, ask: Ask) -> Result<()> {
        // A question that the stop of the core cut off had no time to be answered.
        if ask != Ask::Idle || self.pty.check_stopping().is_err() {
            return Ok(());
        }
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        let mut current = get(&store, &row.account.id)?;
        // The answer can have come in the meantime.
        if current.account.limits == row.account.limits
            && current.limit_failure == row.limit_failure
            && current.account.sign_in == row.account.sign_in
            && store
                .save_claude_limit_failure(&mut current, UsageNoneWhy::ClaudeNoAnswer, now())
                .map_err(store_error)?
        {
            self.publish_account_after_limit_answer(&store, current);
        }
        Ok(())
    }

    /// The client has no sign-in any more, and the limits were those of the one that is over.
    fn store_ended(
        &self,
        store: &mut Store,
        mut current: AccountRecord,
        refused: bool,
        at: i64,
    ) -> Result<()> {
        self.forget_claude_models(&current.account.id);
        let sign_in = ended(&current.account.sign_in, refused, at);
        store
            .save_account_sign_in(&mut current, sign_in, at)
            .map_err(store_error)?;
        store
            .save_account_limits(&mut current, None, at)
            .map_err(store_error)?;
        self.publish_account_after_limit_answer(store, current);
        Ok(())
    }

    /// The same where only who is signed in was asked, about the account as it was then. A key that has
    /// come into the settings since says nothing of the sign-in in the folder. Whether the answer is
    /// about the sign-in that is stored now.
    pub(super) fn sign_in_is_over(&self, asked: &AccountRecord, refused: bool) -> Result<bool> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        let current = get(&store, &asked.account.id)?;
        let same = current.file_id == asked.file_id;
        // Known already, also where this question has stored it.
        if same && current.account.sign_in.state != SignInState::SignedIn {
            return Ok(true);
        }
        if !same || current.account.sign_in != asked.account.sign_in {
            return Ok(false);
        }
        self.store_ended(&mut store, current, refused, now())?;
        Ok(true)
    }

    /// Stores what the client said about the account as it was when it was asked. `mark`: the sign-in
    /// in its folder then.
    fn store_claude_answer(
        &self,
        row: &AccountRecord,
        mut answer: Answer,
        version: Option<&str>,
        ask: Ask,
        mark: Option<Mark>,
        waiting: Option<(Waiting, i64)>,
    ) -> Result<Option<String>> {
        if answer.undated.is_some() {
            // The client has renamed the field or changed its shape: adehq has to follow.
            self.platform.trace.emit(
                version.unwrap_or_default(),
                None,
                Stage::Core("account.claude_usage_undated"),
            );
        }
        let id = &row.account.id;
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        // A folder can be looked at before it is an account.
        let Some(mut current) = store.account(id).map_err(store_error)? else {
            return Ok(None);
        };
        // Another folder than the account's: a person has just said that it takes the account's
        // place, and that check stores what it finds. Or the account went elsewhere meanwhile.
        if current.file_id != row.file_id || current.canonical != row.canonical {
            return Ok(None);
        }
        // A status-line update can supersede a reading while the block still applies.
        if let (Outcome::Block(_), Some(version)) = (&answer.outcome, version) {
            store
                .block_claude_usage_probe(id, version)
                .map_err(store_error)?;
        }
        self.require_account_home(row)?;
        self.require_account_home(&current)?;
        // Only an answer that proves the sign-in has a list. It counts also where the account has
        // no sign-in stored yet, as when it is added. A list can also come after its check has
        // stored what the numbers proved: it counts for a signed-in account with no sign-in
        // command ended since.
        if let Some(list) = answer.list.take()
            && current.account.kind == row.account.kind
            && (current.account.sign_in == row.account.sign_in
                || current.account.sign_in.state == SignInState::SignedIn
                    && answer
                        .read_at
                        .is_some_and(|given| !self.accounts.proofs.before_login(&current, given)))
        {
            let lists = &self.accounts.model_catalogs.lists;
            lists.keep(self.platform.paths.as_ref(), &current, list, now());
        }
        // An answer from across a sign-in change belongs to neither sign-in.
        if current.account.kind != row.account.kind
            || current.account.sign_in != row.account.sign_in
            || current.account.sign_in.state != SignInState::SignedIn
        {
            return Ok(None);
        }
        let at = now();
        if let Some(said @ (Said::Nobody | Said::Refused)) = answer.said {
            self.store_ended(&mut store, current, said == Said::Refused, at)?;
            return Ok(None);
        }
        let answer = if answer
            .read_at
            .is_some_and(|given| self.accounts.proofs.before_login(&current, given))
        {
            Answer::none(UsageNoneWhy::ClaudeNoAnswer)
        } else {
            answer
        };
        let mark = mark.unwrap_or(Mark::Unreadable);
        let stale_for_full = if let (Outcome::Reading(_, windows), Some(given), Some(asked_at)) =
            (&answer.outcome, answer.read_at, answer.asked_at)
            && super::limits::lowers_full_claude_window(&current, windows, at)
            && let Some(sample_at) = current
                .account
                .limits
                .as_ref()
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
            && store
                .claude_vendor_stop_since(id, sample_at)
                .map_err(store_error)?
                .map_or(given.min(asked_at) < sample_at, |stop| {
                    given.min(asked_at) <= stop
                }) {
            self.accounts.proofs.note_discarded(&current, asked_at);
            true
        } else {
            if let (Outcome::Reading(..), Some(given)) = (&answer.outcome, answer.read_at) {
                self.accounts.proofs.note(&current, given, mark.clone());
            }
            if matches!(answer.said, Some(Said::Named | Said::Fresh)) {
                let recovery = waiting.filter(|(waiting, _)| waiting.account == *id).map(
                    |(waiting, asked_at)| recovery_payer::Answer {
                        waiting,
                        cwd: None,
                        asked_at,
                        mark: mark.clone(),
                    },
                );
                self.accounts
                    .answers
                    .note(&current, answer.undated, mark, recovery);
            }
            false
        };
        let previous = current.account.overage;
        let positive = answer
            .asked_at
            .filter(|_| answer.extra_usage == Some(true))
            .map(|asked| super::extra_usage::Observation::claude(true, asked));
        let observation = positive.or_else(|| {
            let given = answer.read_at?;
            let asked = answer.asked_at?;
            (answer.extra_usage == Some(false)
                && matches!(&answer.outcome, Outcome::Reading(..))
                && at - given <= PROOF_MS)
                .then(|| super::extra_usage::Observation::claude(false, given.min(asked)))
        });
        if stale_for_full
            || current.account.limits != row.account.limits
            || ask != Ask::Beside && store.has_live_claude_account(id).map_err(store_error)?
        {
            // These numbers cannot replace the current reading. The same sign-in can still
            // have given a charge answer independently, including after a press stopped waiting.
            if let Some(observation) = observation
                && store
                    .save_charge_observation(&mut current, observation, at)
                    .map_err(store_error)?
            {
                self.notify_extra_charges(previous, &current.account);
                self.publish_account_after_limit_answer(&store, current);
            }
            return Ok(None);
        }
        let mut fresh = None;
        let changed = match (answer.outcome, answer.read_at, answer.asked_at) {
            (Outcome::Reading(source, windows), Some(given), Some(asked_at)) => {
                let kept = current.account.limits.clone();
                let newer = kept
                    .as_ref()
                    .and_then(|kept| parse_limit_timestamp(&kept.read_at))
                    .is_none_or(|kept| kept < given);
                // Numbers from the client's own copy: the service gave nothing new.
                let old = (ask != Ask::Beside && at - given > PROOF_MS)
                    .then_some(UsageNoneWhy::ClaudeNoAnswer);
                if newer {
                    let reading = self.accounts.limits.reading(source, windows, true, given);
                    if old.is_none() && given >= asked_at {
                        fresh = Some(reading.read_at.clone());
                    }
                    store.save_limit_answer_and_charges(
                        &mut current,
                        reading,
                        old,
                        (asked_at, at),
                        observation,
                    )
                } else if let Some(observation) = observation {
                    store.save_charge_observation(&mut current, observation, at)
                } else if ask == Ask::Beside {
                    return Ok(None);
                } else {
                    match old {
                        Some(why) => store.save_claude_limit_failure(&mut current, why, at),
                        None => store.save_claude_limits(&mut current, kept, None, at),
                    }
                }
            }
            (Outcome::Unavailable(why @ UsageNoneWhy::ClaudeVersionUnsupported), _, _)
                if ask == Ask::Beside =>
            {
                let kept = current.account.limits.clone();
                store.save_claude_limits(&mut current, kept, Some(why), at)
            }
            (Outcome::Unavailable(_), _, _) if ask == Ask::Beside && positive.is_some() => positive
                .map_or(Ok(false), |observation| {
                    store.save_charge_observation(&mut current, observation, at)
                }),
            (Outcome::Unavailable(why), _, _) if positive.is_some() => {
                store.save_claude_failure_and_charges(&mut current, why, at, positive)
            }
            (Outcome::Unavailable(why) | Outcome::Block(why), _, _) if ask != Ask::Beside => {
                store.save_claude_limit_failure(&mut current, why, at)
            }
            _ => return Ok(None),
        };
        if changed.map_err(store_error)? {
            self.notify_extra_charges(previous, &current.account);
            self.publish_account_after_limit_answer(&store, current);
            return Ok(fresh);
        }
        Ok(None)
    }

    /// The sign-in that a session on `row` would use in `cwd`, where a settings file of the
    /// project can change it (accounts.md 5.3, check 4).
    pub(super) fn live_claude_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        start: Start,
        sign_in: Option<&AccountSignIn>,
    ) -> Result<Live> {
        // No numbers and no stored word speak for a client that has named a key: until it names the
        // plan again it is asked like the target of a move.
        let denied = self.accounts.proofs.denied(row);
        // adehq takes the agent there by itself, and no session of the agent has worked there.
        let elsewhere = start == Start::Automatic;
        let asks_who = matches!(start, Start::Again | Start::Unpressed { .. });
        // Also where the client named a key before, which makes the start `Automatic` below.
        let unpressed = matches!(start, Start::Unpressed { .. });
        let renew_charges = matches!(
            start,
            Start::Unpressed {
                renew_charges: true
            }
        );
        let start = match start {
            Start::Again | Start::Unpressed { .. } if denied.is_some() => Start::Automatic,
            // Its word was given for another sign-in than the one that is there now.
            Start::Again if self.signed_in_since(row) => Start::Automatic,
            start => start,
        };
        let waited_turn = || {
            self.claude_turn(row).or_else(|| {
                let gone = !self.holds_claude(row, HELD);
                gone.then(|| self.claude_turn(row))?
            })
        };
        // Where nobody can ask for the limits, only who is signed in is asked.
        if start == Start::ByTime
            || start != Start::ByHand && claude_usage::unaskable(row).is_some()
        {
            if let Some(sign_in) = sign_in {
                return Ok(Live::SignIn(sign_in.clone()));
            }
            let live = waited_turn().map(|turn| self.live_status(row, cwd, turn));
            return Ok(live.unwrap_or(Live::NoAnswer));
        }
        // One answer serves every role that goes on: its client can still be held in the folder, and
        // the next one would say the same.
        let told = |row: &AccountRecord| {
            !recovery_payer::scoped()
                && start == Start::Again
                && (self.proves_who_pays(row) || self.accounts.answers.read(row, |_| ()).is_some())
                && !self.signed_in_since(row)
        };
        if told(row) {
            return Ok(Live::SignIn(by_answer(now())));
        }
        // A move is not refused for a client that ends soon. A role that goes on asks again.
        let next_turn = || match start {
            Start::Again => self.claude_turn(row),
            _ => waited_turn(),
        };
        let by_hand = start == Start::ByHand;
        let mut alone = by_hand && claude_usage::gets_no_numbers(row);
        let Some(turn) = next_turn() else {
            return Ok(if alone { Live::Silent } else { Live::NoAnswer });
        };
        // What another check has learned while this one waited for the folder counts here too.
        let handle = self.store_handle().ok_or_else(internal)?;
        let (current, last_question) = {
            let store = handle.lock().expect("store poisoned");
            let current = get(&store, &row.account.id)?;
            let stored = store
                .limits_asked_at(&row.account.id)
                .map_err(store_error)?;
            let question = self
                .accounts
                .proofs
                .last_charge_question(&current)
                .max(stored);
            (current, question)
        };
        if current.file_id == row.file_id && told(&current) {
            return Ok(Live::SignIn(by_answer(now())));
        }
        // These starts ask below who is signed in, so numbers from before this run serve them too.
        // The usage question can have no charge field in its reply. That is no evidence of free
        // usage, but sending the same question again will not make the numbers more recent.
        let recently_asked = last_question.is_some_and(|at| {
            !self.accounts.proofs.before_login(&current, at)
                && (0..=self.accounts.limits.fresh_ms).contains(&now().saturating_sub(at))
        });
        let fresh = start != Start::Again
            && self.claude_proved(&current)
            && (!matches!(start, Start::Automatic | Start::Unpressed { .. })
                || recently_asked && !renew_charges
                || !self.extra_charges_need_reading(&current));
        let asked = if current.file_id == row.file_id && fresh {
            Asked::Said(Some(Said::Fresh), Some(turn))
        } else {
            self.ask_claude(row, turn, Ask::Beside, Models::NotAsked)?
        };
        // The service has just taken the sign-in, so nothing is left to renew.
        let proved = matches!(asked, Asked::Said(Some(Said::Fresh), _));
        let turn = match asked {
            Asked::Said(Some(said @ (Said::Nobody | Said::Refused)), _) => {
                let stored = &current.account.sign_in;
                return Ok(Live::Nobody(ended(stored, said == Said::Refused, now())));
            }
            Asked::Said(Some(Said::Named | Said::Fresh), _) if start == Start::Again => {
                return Ok(Live::SignIn(by_answer(now())));
            }
            Asked::Said(Some(Said::Fresh), turn) => turn,
            // The client has ended without a word that adehq knows, and the next time can be no
            // better. It has run in the folder, so it can say who is signed in. The stored sign-in
            // does not speak for a client that says nothing: that start waits.
            Asked::Said(None, turn) if asks_who => turn,
            // Whether there is room is judged elsewhere, also for an account that has given no
            // number yet (accounts.md 3.4), so only the word on who pays is still open.
            Asked::Said(Some(Said::Named), turn) if unpressed => turn,
            // The service refuses the numbers for some minutes after several starts in a row. The
            // stored ones say whether there is room, and without room nothing more is asked.
            Asked::Said(Some(Said::Named), turn) if self.claude_room(&row.account.id)? => turn,
            // A version that does not know the question about the limits, or whose answers cannot be
            // read, still says who is signed in.
            Asked::Unable(_, turn) => {
                alone = by_hand && !claude_usage::told_since_refused(row);
                Some(turn)
            }
            Asked::Said(Some(Said::Organisation), _) if elsewhere => return Ok(Live::NoNumbers),
            Asked::Said(Some(Said::Organisation), turn) => {
                alone = by_hand;
                turn
            }
            Asked::Said(..) | Asked::NoAnswer => return Ok(Live::NoAnswer),
        };
        // A confirmed mailbox press has already asked who pays. The charge question and
        // its refusals above still apply before the live sign-in can be reused.
        if let Some(sign_in) = sign_in {
            return Ok(Live::SignIn(sign_in.clone()));
        }
        let live = match turn.or_else(next_turn) {
            Some(turn) if proved => live(self.claude_status_now(row, false, Some(cwd), turn)),
            Some(turn) => self.live_status(row, cwd, turn),
            None => Live::NoAnswer,
        };
        Ok(match live {
            Live::NoAnswer if alone => Live::Silent,
            live => live,
        })
    }

    fn live_status(&self, row: &AccountRecord, cwd: &Path, turn: Turn) -> Live {
        live(self.claude_status(row, false, Some(cwd), turn))
    }

    /// Whether the stored reading shows room and is fresh enough for a move, by the time at which
    /// the service gave it.
    fn claude_room(&self, id: &str) -> Result<bool> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        Ok(self.move_verdict(row.account.limits) == LimitVerdict::Room)
    }

    /// The sign-in for a check. `signed_in` is true right after a sign-in that the client itself
    /// called done, which leaves nothing to renew. `None`: no answer that a check may rest on, so
    /// what is stored stays, with its time.
    pub(super) fn check_claude_sign_in(
        &self,
        row: &AccountRecord,
        show_who: bool,
        signed_in: bool,
    ) -> Result<Option<AccountSignIn>> {
        let at = now();
        // The question about the limits reads no settings, so it would not know of a key there.
        if !signed_in && let Some(told) = self.told_by_settings(row, None) {
            return Ok(told);
        }
        // A client that is held can still lose the sign-in whose plan it has just named, so its word
        // replaces nothing that is known.
        let counts = signed_in || row.account.sign_in.state == SignInState::Unknown;
        let Some(turn) = self.claude_turn(row) else {
            let named = counts && self.holds_claude(row, Duration::ZERO);
            return Ok(named.then(|| self.accounts.proofs.by_numbers(row, at)));
        };
        let (turn, renews) = if signed_in {
            (turn, false)
        } else {
            let models = if self.claude_models_wanted(row) {
                Models::Waited
            } else {
                Models::NotAsked
            };
            match self.ask_claude(row, turn, Ask::Check, models)? {
                // A person has asked, and a folder that is never asked has no other answer.
                Asked::Unable(_, turn) => (turn, true),
                Asked::Said(Some(Said::Fresh | Said::Nobody), Some(turn)) => (turn, false),
                Asked::Said(Some(Said::Refused), _) => {
                    return Ok(Some(ended(&row.account.sign_in, true, at)));
                }
                // It names the plan of the folder, and has named a key since: which one is it?
                Asked::Said(Some(Said::Named | Said::Organisation), Some(turn))
                    if self.accounts.proofs.denied(row).is_some() =>
                {
                    (turn, true)
                }
                Asked::Said(Some(Said::Named | Said::Organisation), turn) => {
                    let numbers = || self.accounts.proofs.by_numbers(row, at);
                    return Ok((counts || turn.is_some()).then(numbers));
                }
                // Proved, and handed over early because the deadline was near.
                Asked::Said(Some(Said::Fresh), None) => {
                    let denied = self.accounts.proofs.denied(row);
                    return Ok(Some(fresh_numbers(denied.as_ref(), at)));
                }
                Asked::Said(..) | Asked::NoAnswer => return Ok(None),
            }
        };
        Ok(if renews {
            self.claude_status(row, show_who, None, turn)
        } else {
            self.claude_status_now(row, show_who, None, turn)
        })
    }
}

fn live(told: Option<AccountSignIn>) -> Live {
    match told.filter(|answer| answer.state != SignInState::Unknown) {
        Some(live) => Live::SignIn(live),
        None => Live::NoAnswer,
    }
}

#[cfg(test)]
mod fresh_reading {
    use super::*;

    const ASKED: i64 = 1_800_000_000_000;

    fn signed_out(at: i64) -> AccountSignIn {
        AccountSignIn {
            state: SignInState::SignedOut,
            checked_at: Some(timestamp(at)),
            ..AccountSignIn::default()
        }
    }

    fn key(at: i64) -> AccountSignIn {
        AccountSignIn {
            method: Some("api_key".into()),
            ..by_answer(at)
        }
    }

    #[test]
    fn fresh_numbers_after_sign_out_count_from_the_question() {
        let before = signed_out(ASKED - 1);
        assert_eq!(fresh_numbers(Some(&before), ASKED), by_answer(ASKED));
        assert_eq!(numbers_at(Some(&before), ASKED), by_answer(ASKED - 1));
    }

    #[test]
    fn sign_out_during_the_question_is_at_least_as_recent_as_the_numbers() {
        for at in [ASKED, ASKED + 1] {
            let out = signed_out(at);
            let answer = fresh_numbers(Some(&out), ASKED);
            assert_eq!(given_at(&answer), Some(ASKED));
            assert!(out.checked_at >= answer.checked_at);
        }
    }

    #[test]
    fn fresh_numbers_do_not_outrank_a_key_named_before_the_question() {
        assert_eq!(
            fresh_numbers(Some(&key(ASKED - 1)), ASKED),
            by_answer(ASKED - 1)
        );
    }

    #[test]
    fn fresh_numbers_do_not_outrank_a_key_named_during_the_question() {
        let later = key(ASKED + 1);
        let answer = fresh_numbers(Some(&later), ASKED);
        assert_eq!(given_at(&answer), Some(ASKED));
        assert!(later.checked_at > answer.checked_at);
    }
}
