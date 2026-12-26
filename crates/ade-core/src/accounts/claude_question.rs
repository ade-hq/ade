//! What the core asks Claude Code about an account's folder, and in which order (accounts.md 1.5).
//!
//! The question about the limits comes first and alone, since it waits for the renewal of a
//! sign-in that has run out. `claude auth status` waits only 8.5 s for one and then loses it, so
//! it runs only where the question has shown that nothing is left to renew or to lose.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use ade_platform::{FileId, Stage};

use super::{
    Result,
    claude_usage::{self, Answer, Outcome, PROOF_MS, Said},
    get,
    model_catalog::claude_list,
    store_error,
    whole_run::{self, HELD, Input, Look, Run, Turn},
};
use crate::{
    ipc::{error, internal},
    store::AccountRecord,
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            AccountLimitWindow, AccountSignIn, HomeLocation, LimitSource, LimitVerdict, Payer,
            ReadLimitsResult, SignInSource, SignInState, parse_limit_timestamp,
        },
        agents::AccountClient,
        common::ErrorCode,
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
    /// A role goes on under the account it had.
    Again,
    /// A start that rests on an announced time alone, with no reading that proves it (ADE-835).
    /// Only what the client says now counts: not the stored sign-in, and not an answer that it gave
    /// earlier, since a key can have been signed in since.
    ByTime,
}

#[derive(Clone)]
pub(super) enum Live {
    SignIn(AccountSignIn),
    Nobody,
    NoAnswer,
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
#[derive(Default)]
pub(crate) struct Proofs {
    given: Mutex<HashMap<String, (FileId, i64)>>,
    logins: Mutex<HashMap<String, (FileId, i64)>>,
}

impl Proofs {
    /// A client's saved copy can outlive the sign-in it belongs to.
    pub(super) fn login_ended(&self, row: &AccountRecord, at: i64) {
        let id = &row.account.id;
        self.given.lock().expect("proofs poisoned").remove(id);
        self.logins
            .lock()
            .expect("logins poisoned")
            .insert(id.clone(), (row.file_id.clone(), at));
    }

    fn before_login(&self, row: &AccountRecord, given: i64) -> bool {
        self.logins
            .lock()
            .expect("logins poisoned")
            .get(&row.account.id)
            .is_some_and(|(folder, at)| *folder == row.file_id && given < *at)
    }

    fn note(&self, row: &AccountRecord, given: i64) {
        let proof = (row.file_id.clone(), given);
        let mut proofs = self.given.lock().expect("proofs poisoned");
        proofs.insert(row.account.id.clone(), proof);
    }

    /// When the numbers were given that still prove the sign-in.
    fn given(&self, row: &AccountRecord) -> Option<i64> {
        let proofs = self.given.lock().expect("proofs poisoned");
        let (folder, given) = proofs.get(&row.account.id)?;
        let stands = *folder == row.file_id && (0..=PROOF_MS).contains(&(now() - given));
        stands.then_some(*given)
    }

    #[cfg(test)]
    pub(crate) fn age(&self, by: i64) {
        let mut proofs = self.given.lock().expect("proofs poisoned");
        proofs.values_mut().for_each(|(_, given)| *given -= by);
    }
}

/// An answer that named a plan.
struct Named {
    folder: FileId,
    sign_in: AccountSignIn,
    at: i64,
    /// Its numbers when their time is unknown.
    undated: Option<Vec<AccountLimitWindow>>,
}

/// The last such answer of each account. It serves only roles that go on under their own account
/// (accounts.md 4.4 and 5.3), and nothing of it is stored.
#[derive(Default)]
pub(crate) struct Answers(Mutex<HashMap<String, Named>>);

impl Answers {
    fn note(&self, row: &AccountRecord, undated: Option<Vec<AccountLimitWindow>>) {
        let named = Named {
            folder: row.file_id.clone(),
            sign_in: row.account.sign_in.clone(),
            at: now(),
            undated,
        };
        let mut answers = self.0.lock().expect("answers poisoned");
        answers.insert(row.account.id.clone(), named);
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

/// The longest time from the client's word about who pays to a start that nobody pressed. A key that
/// is signed in outside adehq meanwhile is not seen (accounts.md 5.3).
const WORD_MS: i64 = 5_000;

/// When a client was asked who is signed in, and when it answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Word {
    pub(crate) asked: i64,
    pub(crate) at: i64,
}

/// What a client said when it was asked who is signed in, right before a start of the core's own.
#[derive(Clone)]
struct Told {
    folder: FileId,
    stored: AccountSignIn,
    word: Word,
    live: Live,
}

/// The last such answer of each account and folder of work, whose settings can change the sign-in.
/// It serves the start it was asked for, and those that asked while the client had not answered yet.
/// Only an answer by which nobody starts is shared for longer. Nothing of it is stored.
#[derive(Default)]
pub(crate) struct SignedIn {
    told: Mutex<HashMap<(String, PathBuf), Told>>,
    /// When adehq itself last learned of a change of the account: a sign-in tab closed, a check of
    /// the sign-in, an edit. No answer to an earlier question counts after it.
    ended: Mutex<HashMap<String, i64>>,
}

impl SignedIn {
    /// `asked`: when the question was put. The answer counts for nobody when it returns no answer.
    pub(super) fn note(&self, row: &AccountRecord, cwd: &Path, live: Live, asked: i64) -> Live {
        if asked < self.ended_at(&row.account.id) {
            return Live::NoAnswer;
        }
        let told = Told {
            folder: row.file_id.clone(),
            stored: row.account.sign_in.clone(),
            word: Word { asked, at: now() },
            live: live.clone(),
        };
        let mut answers = self.told.lock().expect("sign-in answers poisoned");
        answers.insert((row.account.id.clone(), cwd.to_owned()), told);
        live
    }

    pub(super) fn end(&self, account: &str) {
        let mut ended = self.ended.lock().expect("ended answers poisoned");
        ended.insert(account.to_owned(), now());
    }

    /// Whether adehq learned nothing of the account since the answer of that time.
    pub(crate) fn stands(&self, account: &str, told: i64) -> bool {
        told > self.ended_at(account)
    }

    fn ended_at(&self, account: &str) -> i64 {
        let ended = self.ended.lock().expect("ended answers poisoned");
        ended.get(account).copied().unwrap_or(0)
    }

    /// The last word, for the same folder and the sign-in stored then, while adehq has learned
    /// nothing newer of the account.
    fn last(&self, row: &AccountRecord, cwd: &Path) -> Option<Told> {
        let answers = self.told.lock().expect("sign-in answers poisoned");
        let told = answers.get(&(row.account.id.clone(), cwd.to_owned()))?;
        let counts = told.folder == row.file_id
            && told.stored == row.account.sign_in
            && self.stands(&row.account.id, told.word.at);
        counts.then(|| told.clone())
    }

    /// The answer for a start that was `due` then: only one that the client gave after it.
    fn since(&self, row: &AccountRecord, cwd: &Path, due: i64) -> Option<Live> {
        let told = self.last(row, cwd)?;
        (told.word.at > due).then_some(told.live)
    }

    /// The last answer while it keeps an agent from starting: for a minute, and a missing one for
    /// `interval`. A look that starts nobody goes by it. One that names the plan is never given here,
    /// since the start that it would let be made asks for itself.
    pub(super) fn against(&self, row: &AccountRecord, cwd: &Path, interval: i64) -> Option<Live> {
        let told = self.last(row, cwd)?;
        let bound = match told.live {
            Live::NoAnswer => interval.min(PROOF_MS),
            _ => PROOF_MS,
        };
        ((0..bound).contains(&(now() - told.word.at))
            && super::moves::of_the_plan(row, told.live.clone()).is_err())
        .then_some(told.live)
    }

    /// As if the answers had been given `by` earlier.
    #[cfg(test)]
    pub(crate) fn age(&self, by: i64) {
        let mut answers = self.told.lock().expect("sign-in answers poisoned");
        for told in answers.values_mut() {
            told.word.asked -= by;
            told.word.at -= by;
        }
        let mut ended = self.ended.lock().expect("ended answers poisoned");
        ended.values_mut().for_each(|at| *at -= by);
    }
}

impl Service {
    /// What the numbers of an unknown time say of a session that goes on under its own account: the
    /// verdict by the start bound, and when a full window resets.
    pub(crate) fn undated_verdict(
        &self,
        row: &AccountRecord,
    ) -> Option<(LimitVerdict, Option<i64>)> {
        let windows = (self.accounts.answers).read(row, |named| named.undated.clone())??;
        let (limits, at) = (&self.accounts.limits, now());
        let reading = limits.reading(LimitSource::ClaudeUsageControl, windows, true, at);
        let verdict = limits.start_verdict(Some(&reading), at);
        Some((verdict, limits.closed_until(&reading)))
    }

    pub(crate) fn undated_room(&self, row: &AccountRecord) -> bool {
        (self.undated_verdict(row)).is_some_and(|(verdict, _)| verdict == LimitVerdict::Room)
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
    pub(super) fn read_claude_limits(&self, id: &str, beside: bool) -> Result<ReadLimitsResult> {
        Ok(self.claude_reading(id, beside, false)?.0)
    }

    /// The reading, and whether the client was asked. `for_models`: a person or a form waits for
    /// the list of models, so it is asked for whatever its age, and waited for.
    pub(super) fn claude_reading(
        &self,
        id: &str,
        beside: bool,
        for_models: bool,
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
            };
            // A session has brought newer numbers since the last answer. The client would only
            // repeat that answer, and the core would have to hold it.
            let read = (row.account.limits.as_ref())
                .and_then(|reading| parse_limit_timestamp(&reading.read_at));
            let repeats = unavailable.is_none()
                && read
                    .zip(self.accounts.proofs.given(&row))
                    .is_some_and(|(read, given)| read > given);
            if repeats
                || asked.is_some_and(|asked| {
                    at.saturating_sub(asked) < self.accounts.limits.min_interval_ms
                })
            {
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
                if let Asked::Unable(why, _turn) = self.ask_claude(&row, turn, ask, models)? {
                    self.store_claude_answer(&row, Answer::none(why), None, ask)?;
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
    pub(super) fn ask_claude(
        &self,
        row: &AccountRecord,
        turn: Turn,
        ask: Ask,
        models: Models,
    ) -> Result<Asked> {
        let timeout = self.accounts.vendor_timeout;
        let until = Instant::now() + timeout;
        if let Some(why) = claude_usage::unaskable(row) {
            return Ok(Asked::Unable(why, turn));
        }
        let question = match claude_usage::prepare(&self.platform, row, timeout) {
            Ok(question) => question,
            // It can go well the next time, so nothing else may run in its place.
            Err(why @ UsageNoneWhy::ClaudeProbeFailed) => {
                self.store_claude_answer(row, Answer::none(why), None, ask)?;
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
        let asked = now();
        let look: Look = {
            let state = state.clone();
            Box::new(move |output, last| claude_usage::after_answer(output, &state, asked, last))
        };
        let late = {
            let service = self.self_weak.get().cloned();
            let (row, state) = (row.clone(), state.clone());
            let version = question.version.clone();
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
                    .store_claude_answer(&row, answer, Some(&version), ask)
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
                look,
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
            self.store_claude_answer(row, answer, Some(&question.version), ask)?;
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
    fn claude_state_file(&self, row: &AccountRecord) -> PathBuf {
        let folder = if row.account.home.location == HomeLocation::ClientDefault {
            self.platform.paths.home()
        } else {
            row.canonical.as_path()
        };
        folder.join(".claude.json")
    }

    /// The client did not answer in time. The last reading stays, with its own time.
    fn no_claude_answer(&self, row: &AccountRecord, ask: Ask) -> Result<()> {
        if ask != Ask::Idle {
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
            self.publish_account(current, false);
        }
        Ok(())
    }

    /// Stores what the client said about the account as it was when it was asked.
    fn store_claude_answer(
        &self,
        row: &AccountRecord,
        mut answer: Answer,
        version: Option<&str>,
        ask: Ask,
    ) -> Result<()> {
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
            return Ok(());
        };
        // Another folder than the account's: a person has just said that it takes the account's
        // place, and that check stores what it finds. Or the account went elsewhere meanwhile.
        if current.file_id != row.file_id || current.canonical != row.canonical {
            return Ok(());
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
            return Ok(());
        }
        let at = now();
        if let Some(said @ (Said::Nobody | Said::Refused)) = answer.said {
            self.forget_claude_models(id);
            let sign_in = ended(&current.account.sign_in, said == Said::Refused, at);
            store
                .save_account_sign_in(&mut current, sign_in, at)
                .map_err(store_error)?;
            store
                .save_account_limits(&mut current, None, at)
                .map_err(store_error)?;
            self.publish_account(current, false);
            return Ok(());
        }
        let answer = if answer
            .read_at
            .is_some_and(|given| self.accounts.proofs.before_login(&current, given))
        {
            Answer::none(UsageNoneWhy::ClaudeNoAnswer)
        } else {
            answer
        };
        if let (Outcome::Reading(..), Some(given)) = (&answer.outcome, answer.read_at) {
            self.accounts.proofs.note(&current, given);
        }
        if matches!(answer.said, Some(Said::Named | Said::Fresh)) {
            self.accounts.answers.note(&current, answer.undated);
        }
        if current.account.limits != row.account.limits
            || ask != Ask::Beside && store.has_live_claude_account(id).map_err(store_error)?
        {
            return Ok(());
        }
        let changed = match (answer.outcome, answer.read_at) {
            (Outcome::Reading(source, windows), Some(given)) => {
                let kept = current.account.limits.clone();
                let newer = kept
                    .as_ref()
                    .and_then(|kept| parse_limit_timestamp(&kept.read_at))
                    .is_none_or(|kept| kept < given);
                if ask == Ask::Beside && !newer {
                    return Ok(());
                }
                // Numbers from the client's own copy: the service gave nothing new.
                let old = (ask != Ask::Beside && at - given > PROOF_MS)
                    .then_some(UsageNoneWhy::ClaudeNoAnswer);
                let reading = if newer {
                    let limits = &self.accounts.limits;
                    Some(limits.reading(source, windows, true, given))
                } else {
                    kept
                };
                store.save_claude_limits(&mut current, reading, old, at)
            }
            (Outcome::Unavailable(why) | Outcome::Block(why), _) if ask != Ask::Beside => {
                store.save_claude_limit_failure(&mut current, why, at)
            }
            _ => return Ok(()),
        };
        if changed.map_err(store_error)? {
            self.publish_account(current, false);
        }
        Ok(())
    }

    /// The sign-in that a session on `row` would use in `cwd`, where a settings file of the
    /// project can change it (accounts.md 5.3, check 4).
    pub(super) fn live_claude_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        start: Start,
    ) -> Result<Live> {
        // No question about the limits comes first by an announced time, nor in a folder that is
        // never asked for them.
        if start == Start::ByTime
            || start != Start::ByHand && claude_usage::unaskable(row).is_some()
        {
            return Ok(self.status_before_start(row, cwd, None, start));
        }
        // An answer about the limits leaves nothing to renew, so none is asked again before the
        // question about the sign-in. It says nothing of who pays.
        let renewed = |row: &AccountRecord| {
            start == Start::Again
                && (self.claude_proved(row) || self.accounts.answers.read(row, |_| ()).is_some())
        };
        if renewed(row) {
            return Ok(self.status_before_start(row, cwd, None, start));
        }
        let Some(turn) = self.turn_before_start(row) else {
            return Ok(Live::NoAnswer);
        };
        // What another check has learned while this one waited for the folder counts here too.
        let handle = self.store_handle().ok_or_else(internal)?;
        let current = get(&handle.lock().expect("store poisoned"), &row.account.id)?;
        if current.file_id == row.file_id && renewed(&current) {
            return Ok(self.status_before_start(row, cwd, Some(turn), start));
        }
        let asked = if current.file_id == row.file_id && self.claude_proved(&current) {
            Asked::Said(Some(Said::Fresh), Some(turn))
        } else {
            self.ask_claude(row, turn, Ask::Beside, Models::NotAsked)?
        };
        let turn = match asked {
            Asked::Said(Some(Said::Nobody | Said::Refused), _) => return Ok(Live::Nobody),
            Asked::Said(Some(Said::Fresh), turn) => turn,
            // Whether there is room was judged before.
            Asked::Said(Some(Said::Named), turn) if start == Start::Again => turn,
            // The client has ended without a word that adehq knows, and the next time can be no
            // better.
            Asked::Said(None, turn) if start == Start::Again => turn,
            // The service refuses the numbers for some minutes after several starts in a row. The
            // stored ones say whether there is room, and without room nothing more is asked.
            Asked::Said(Some(Said::Named), turn) if self.claude_room(&row.account.id)? => turn,
            Asked::Unable(_, turn) => Some(turn),
            Asked::Said(Some(Said::Organisation), turn) => turn,
            Asked::Said(..) | Asked::NoAnswer => return Ok(Live::NoAnswer),
        };
        if start != Start::ByHand {
            return Ok(self.status_before_start(row, cwd, turn, start));
        }
        let Some(turn) = turn.or_else(|| self.turn_for_status(row)) else {
            return Ok(Live::NoAnswer);
        };
        let asked = now();
        let live = self.live_status(row, cwd, turn);
        // The core moves an agent by this question too, and its start then asks no second time.
        Ok(match live {
            Live::SignIn(_) => self.accounts.signed_in.note(row, cwd, live, asked),
            silent => silent,
        })
    }

    /// The folder once a client that ends soon has left it.
    fn turn_before_start(&self, row: &AccountRecord) -> Option<Turn> {
        self.claude_turn(row).or_else(|| {
            let gone = !self.holds_claude(row, HELD);
            gone.then(|| self.claude_turn(row))?
        })
    }

    /// The right to ask who is signed in: beside a client that has given the limits and is held.
    fn turn_for_status(&self, row: &AccountRecord) -> Option<Turn> {
        let until = Instant::now() + self.accounts.vendor_timeout;
        let folder = row.canonical.as_path();
        self.accounts.folders.enter_beside(folder, until)
    }

    fn live_status(&self, row: &AccountRecord, cwd: &Path, turn: Turn) -> Live {
        self.claude_status(row, false, Some(cwd), turn)
            .filter(|answer| answer.state != SignInState::Unknown)
            .map_or(Live::NoAnswer, Live::SignIn)
    }

    /// Who is signed in now, for a start of the core's own: the stored word does not count, and no
    /// answer that the client gave before this start was due, since a key can have been signed in
    /// outside adehq. A question that is still open serves all who ask meanwhile. An answer by which
    /// nobody starts serves every look of the next minute, but none by an announced time.
    fn status_before_start(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        turn: Option<Turn>,
        start: Start,
    ) -> Live {
        let due = now();
        let interval = self.accounts.limits.min_interval_ms;
        if start != Start::ByTime
            && let Some(live) = self.accounts.signed_in.against(row, cwd, interval)
        {
            return live;
        }
        let turn = turn.or_else(|| self.turn_for_status(row));
        // Another agent's question can have been answered while this one waited for the folder.
        if let Some(live) = self.accounts.signed_in.since(row, cwd, due) {
            return live;
        }
        let Some(turn) = turn else {
            return Live::NoAnswer;
        };
        let asked = now();
        let live = self.live_status(row, cwd, turn);
        let live = self.note_sign_in(row, cwd, live, asked);
        self.store_lost_sign_in(row, &live);
        live
    }

    /// Keeps what the client said for the start that asked, and lets every agent that waits for a
    /// word about this account look at once. Each of them asks for its own start.
    pub(super) fn note_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        live: Live,
        asked: i64,
    ) -> Live {
        let live = self.accounts.signed_in.note(row, cwd, live, asked);
        if matches!(live, Live::SignIn(_)) {
            self.wake_who_waits_for_the_payer(&row.account.id);
        }
        live
    }

    /// Lets every agent that waits for a word about who pays on this account look at once. Under no
    /// lock on the store.
    pub(super) fn wake_who_waits_for_the_payer(&self, account: &str) {
        self.pty.sign_in_told(account);
        crate::supervisor::duty::sign_in_told(self, account);
    }

    /// The client's word that lets a start that nobody pressed be made now, right before the spawn:
    /// its last one about this account and folder names the plan, came after the start was `due` and
    /// is a few seconds old at the most. What it said for an earlier start is no word for this one.
    /// `None` for a client that has no such question. `Err`: the client is asked again first.
    pub(crate) fn plan_told_lately(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        due: i64,
    ) -> std::result::Result<Option<Word>, ()> {
        if !matches!(
            row.account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) {
            return Ok(None);
        }
        let at = now();
        #[cfg(test)]
        let at = at
            + crate::supervisor::duty::aged(&row.account.id)
            + crate::supervisor::duty::later(&row.account.id);
        #[cfg(test)]
        let due = crate::supervisor::duty::due_anew(&row.account.id).unwrap_or(due);
        let told = self.accounts.signed_in.last(row, cwd).ok_or(())?;
        let fresh = told.word.at > due && (0..=WORD_MS).contains(&(at - told.word.at));
        (fresh && super::moves::of_the_plan(row, told.live).is_ok())
            .then_some(Some(told.word))
            .ok_or(())
    }

    /// Before a start in `cwd` that no person pressed, by an agent or by the plan, outside every lock
    /// on the store: a client that never said who pays is asked, and so is one whose account is stored
    /// as a plan's, since a key can have been signed in outside adehq. Another way of paying is
    /// stored, and the rules of a start go by it. `Err`: no answer, and nothing starts.
    pub(crate) fn ask_before_start(&self, id: &str, cwd: &Path) -> Result<()> {
        self.ask_who_pays(id);
        let Some(row) = self.by_a_stored_plan(id)? else {
            return Ok(());
        };
        let silent = || {
            error(
                ErrorCode::AccountUnusable,
                "The client did not say who is signed in to the account, so nothing was started \
                 there. Try again in a minute.",
                true,
                serde_json::json!({"reason": "billing_unverified", "account_id": id}),
            )
        };
        match self.plan_pays_now(&row, cwd) {
            // With nobody signed in the client says so itself.
            Ok(()) | Err((false, "sign_in")) => return Ok(()),
            Err((true, _)) => return Err(silent()),
            Err((false, _)) => {}
        }
        // A settings file of the folder can name a key of its own, and the account keeps its plan.
        match self.sign_in_now(&row, row.canonical.as_path()) {
            Live::SignIn(told) => self.store_other_payer(&row, told)?,
            Live::Nobody => return Ok(()),
            Live::NoAnswer => return Err(silent()),
        }
        if self.by_a_stored_plan(id)?.is_none() {
            return Ok(());
        }
        Err(error(
            ErrorCode::AccountUnusable,
            "Another sign-in than the plan's pays for work in this folder",
            false,
            serde_json::json!({"reason": "billing_route", "account_id": id}),
        ))
    }

    /// The same right before such a start takes its last locks, for a word that is too old by then.
    /// When the start became `due`, if it goes by the client's word: an account that is known as
    /// paid goes by the person's own. `Err` also where it has become known as paid only now.
    pub(crate) fn word_before_start(&self, id: &str, cwd: &Path, due: i64) -> Result<Option<i64>> {
        let Some(row) = self.by_a_stored_plan(id)? else {
            return Ok(None);
        };
        if self.plan_told_lately(&row, cwd, due).is_ok() {
            return Ok(Some(due));
        }
        self.ask_before_start(id, cwd)?;
        let handle = self.store_handle().ok_or_else(internal)?;
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        super::moves::metered_refusal(&row).map_or(Ok(Some(due)), Err)
    }

    /// Whether the client of this account gave no answer to that question a moment ago.
    pub(crate) fn silent_lately(&self, id: &str, cwd: &Path) -> Result<bool> {
        let interval = self.accounts.limits.min_interval_ms;
        Ok(self.by_a_stored_plan(id)?.is_some_and(|row| {
            let told = (self.accounts.signed_in).against(&row, cwd, interval);
            matches!(told, Some(Live::NoAnswer))
        }))
    }

    /// Whether a start that no person pressed can go by the plan of this account now.
    pub(crate) fn plan_pays_before_start(&self, id: &str, cwd: &Path) -> Result<bool> {
        self.ask_before_start(id, cwd)?;
        let handle = self.store_handle().ok_or_else(internal)?;
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        Ok(!row.account.is_metered()
            && !matches!(
                row.account.sign_in.state,
                SignInState::SignedOut | SignInState::Expired
            ))
    }

    /// The account, when only what is stored says that its plan pays. One that is known to cost money
    /// needs no word of its client: the rules of a start ask the person there.
    fn by_a_stored_plan(&self, id: &str) -> Result<Option<AccountRecord>> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        let goes_by_it = matches!(
            row.account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) && !row.account.is_metered()
            && row.account.payer() == Payer::Plan
            && row.account.sign_in.state == SignInState::SignedIn;
        Ok(goes_by_it.then_some(row))
    }

    /// Another way of paying than the stored one takes its place, and the numbers of the plan go.
    fn store_other_payer(&self, row: &AccountRecord, told: AccountSignIn) -> Result<()> {
        if told.state != SignInState::SignedIn || told.method == row.account.sign_in.method {
            return Ok(());
        }
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        let mut current = get(&store, &row.account.id)?;
        if current.file_id != row.file_id || current.account.sign_in != row.account.sign_in {
            return Ok(());
        }
        let at = now();
        store
            .save_account_sign_in(&mut current, told, at)
            .and_then(|_| store.save_account_limits(&mut current, None, at))
            .map_err(store_error)?;
        self.publish_account(current, false);
        Ok(())
    }

    /// The account says that nobody is signed in. The status can lose a sign-in itself, when a
    /// renewal takes longer than it waits, and nobody would learn of that otherwise.
    fn store_lost_sign_in(&self, row: &AccountRecord, live: &Live) {
        let Live::SignIn(told) = live else {
            return;
        };
        if matches!(told.state, SignInState::SignedOut | SignInState::Expired) {
            let mut answer = Answer::none(UsageNoneWhy::ClaudeNoAnswer);
            answer.said = Some(Said::Nobody);
            if self
                .store_claude_answer(row, answer, None, Ask::Beside)
                .is_err()
            {
                self.trace("account.lost_sign_in_not_stored");
            }
        }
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
        // A client that is held can still lose the sign-in whose plan it has just named, so its word
        // replaces nothing that is known.
        let counts = signed_in || row.account.sign_in.state == SignInState::Unknown;
        let Some(turn) = self.claude_turn(row) else {
            let named = counts && self.holds_claude(row, Duration::ZERO);
            return Ok(named.then(|| by_answer(at)));
        };
        let turn = if signed_in {
            turn
        } else {
            let models = if self.claude_models_wanted(row) {
                Models::Waited
            } else {
                Models::NotAsked
            };
            match self.ask_claude(row, turn, Ask::Check, models)? {
                // A person has asked, and a folder that is never asked has no other answer.
                Asked::Unable(_, turn)
                | Asked::Said(Some(Said::Fresh | Said::Nobody), Some(turn)) => turn,
                Asked::Said(Some(Said::Refused), _) => {
                    return Ok(Some(ended(&row.account.sign_in, true, at)));
                }
                Asked::Said(Some(Said::Named | Said::Organisation), turn) => {
                    return Ok((counts || turn.is_some()).then(|| by_answer(at)));
                }
                // Proved, and handed over early because the deadline was near.
                Asked::Said(Some(Said::Fresh), None) => return Ok(Some(by_answer(at))),
                Asked::Said(..) | Asked::NoAnswer => return Ok(None),
            }
        };
        Ok(self.claude_status(row, show_who, None, turn))
    }
}
