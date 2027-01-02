//! Where no letter and no brief of another agent begins a turn until a person says so
//! (docs/contracts/accounts.md 1.7, 5.3): a session that was only brought back with its window, where
//! a key pays for its next turn or nobody can say who does, and a session whose payer has changed
//! while the agent worked.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::json;
use uuid::Uuid;

use super::{
    Manager, Result, Running, Session, enter, input,
    lifecycle::{SharedStore, paid_elsewhere, payers, pays_now},
    standing::SignedIn,
    store_failure, terminal,
};
use crate::{
    accounts::{
        claude_question::over_since,
        claude_usage::PROOF_MS,
        moves::{Payers, PaysNow, signed_out},
    },
    claude::Generation,
    ipc::{error, internal},
    store::{AccountRecord, Store, StoreError, TerminalRecord},
    supervisor::{Service, now, timestamp},
    tasks::mail,
    wire::{
        accounts::{Account, AccountClient, AccountKind, PaidElsewhere, PaidElsewhereKind},
        agents::{AdapterState, GoOnArgs, GoOnResult},
        common::{CoreState, ErrorCode, Principal},
        events::SubscriptionData,
        tasks::{TaskMailDeliveryState, TaskMailKept, TaskMailUpdatedData},
        terminals::{LettersHeld, SignedOut, Terminal},
    },
};

/// Until the settings are read again.
pub(super) const LOOK_AGAIN_MS: i64 = 5_000;
/// How long a client may take to say who pays before a letter says that it is being asked.
pub(crate) const ASKING_MS: i64 = 3_000;
/// How long it may stay silent before that waits for the person.
const LONG_SILENCE_MS: i64 = 30 * 60_000;
/// While something waits for its answer it is asked every 65 s. After a longer pause than this nothing
/// waited, or the computer slept, and the next silence is another one.
const SAME_SILENCE_MS: i64 = 5 * 60_000;

/// Who pays for the turns of a session.
#[derive(Default)]
pub(super) struct Payer {
    read: Mutex<Read>,
    /// What keeps the letters has changed, and those that wait have yet to say so.
    letters_differ: AtomicBool,
}

/// Who pays for the next turn there, as last read.
#[derive(Default)]
struct Read {
    again_at: i64,
    /// The session has only been brought back.
    rests: bool,
    elsewhere: Option<PaidElsewhere>,
    /// That is why the letters wait.
    keeps: bool,
    /// All that names another payer now.
    payers: Payers,
    /// Those of them that have the person's word: what was known as this generation began, and what
    /// they were shown at a press. Each only while it stays.
    agreed: Payers,
    /// Another one has come since that word, which is over with it.
    over: bool,
    failed: bool,
    /// How often another payer has come during the work, and when the last one did.
    changes: u64,
    since: i64,
    word: Option<Word>,
    /// The person's answers to the agent's own questions, each with the id of the line on a silent
    /// client that they had read beside the button. Such an answer goes out while that line stands.
    answers: HashMap<String, String>,
    /// When an open wait of the agent last found its end held. No letter need be there for that: it
    /// can be the result of a check, the word of a delivery or the wait's own end.
    event_held_at: Option<i64>,
    /// Something waits here for a client that has been silent for long.
    silence: Option<LettersHeld>,
}

impl Read {
    /// What is there now, and what of it has nobody's word yet. A look that finds a payer gone ends the
    /// word for it, so the same one is another change when it comes back.
    fn finds(&mut self, payers: Payers) -> Option<PaidElsewhere> {
        self.agreed.stay_in(&payers);
        let new = payers.without_a_word(&self.agreed);
        self.over = !payers.is_empty() && (self.over || !new.is_empty());
        // The one that is shown already stays, or one change would be told as two.
        let shown = self.elsewhere.take().filter(|shown| new.has(shown));
        self.payers = payers;
        shown.or_else(|| new.first())
    }

    /// An open wait looks twice a second, so an older mark is of a wait that is gone.
    fn holds_event(&self) -> bool {
        (self.event_held_at).is_some_and(|at| (0..LOOK_AGAIN_MS).contains(&(now() - at)))
    }

    /// The change of the payer that keeps the letters from this generation.
    fn changed(&self, generation: u64) -> Option<LettersHeld> {
        (self.keeps && !self.rests).then(|| LettersHeld {
            id: format!("payer:{generation}:{}", self.changes),
            since: timestamp(self.since),
            paid_elsewhere: self.elsewhere.clone(),
            signed_out: None,
        })
    }
}

/// The person let this session go on, whoever pays for it.
struct Word {
    /// What they were shown when they said so.
    about: String,
    /// What paid in place of the plan then. Nothing where the client did not say who does.
    payer: Option<PaidElsewhere>,
    /// The sign-in that was there then.
    signed_in: SignedIn,
}

impl Payer {
    /// For a generation that is about to begin on this account.
    pub(super) fn at_start(
        service: &Service,
        store: &Store,
        account: Option<&str>,
        cwd: &Path,
    ) -> Self {
        let account = account.and_then(|id| store.account(id).ok().flatten());
        let agreed = account.map(|row| payers(service, &row, cwd).at_start());
        Self {
            read: Mutex::new(Read {
                agreed: agreed.unwrap_or_default(),
                ..Read::default()
            }),
            letters_differ: AtomicBool::new(false),
        }
    }
}

/// The account of this generation and its tab. Nothing without an account.
fn seat(
    store: &Store,
    terminal: &str,
    adapter: &Generation,
) -> std::result::Result<Option<(AccountRecord, TerminalRecord)>, StoreError> {
    let Some(account) = store.claude_account(terminal, adapter.generation)? else {
        return Ok(None);
    };
    Ok(store
        .account(&account.account_id)?
        .zip(store.terminal(terminal)?))
}

/// What pays in place of the plan, only for a session that no person has put to work since it was
/// brought back.
pub(super) fn waits_for_a_person(
    service: &Service,
    store: &Store,
    terminal: &str,
    adapter: &Generation,
) -> Option<PaidElsewhere> {
    if !adapter.brought_back {
        return None;
    }
    let session = adapter.binding.session.id.as_deref();
    match seat(store, terminal, adapter) {
        Ok(seat) => seat.and_then(|(row, tab)| {
            paid_elsewhere(service, &row, session, tab.cwd_canonical.as_path())
        }),
        Err(_) => {
            service.trace("brought_back.read_failed");
            Some(PaidElsewhere::unnamed())
        }
    }
}

/// Brings what is known of the payer up to date, for a session that is looked at several times a
/// second. No client is asked.
fn look<'a>(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &'a Running,
    adapter: &Generation,
) -> std::sync::MutexGuard<'a, Read> {
    let rests = adapter.brought_back && !process.person_wrote();
    let mut read = process.payer.read.lock().expect("payer poisoned");
    let at = now();
    // A clock that was set back does not make the last look a later one.
    let just_read = (1..=LOOK_AGAIN_MS).contains(&(read.again_at - at));
    if just_read && read.rests == rests {
        return read;
    }
    let before = read.keeps.then(|| read.elsewhere.clone());
    read.failed = false;
    if rests {
        // What pays from here on is seen also while nobody has written yet.
        if let Ok(Some((row, tab))) = seat(store, terminal, adapter) {
            read.finds(payers(service, &row, tab.cwd_canonical.as_path()));
        }
        read.elsewhere = waits_for_a_person(service, store, terminal, adapter);
        read.word = None;
        read.keeps = read.elsewhere.is_some();
    } else {
        match seat(store, terminal, adapter) {
            // The provider of one conversation of Codex is no sign-in, and does not change.
            Ok(seat) => {
                let known = seat.map(|(row, tab)| {
                    let payers = payers(service, &row, tab.cwd_canonical.as_path());
                    // The kind of the account is what the person called it, whenever they did.
                    if row.account.kind != AccountKind::Subscription {
                        read.agreed = payers.clone();
                        read.over = false;
                    }
                    payers
                });
                let shown = read.elsewhere.clone();
                let new = read.finds(known.unwrap_or_default());
                read.keeps = read.over;
                read.elsewhere = new.or_else(|| {
                    let still = shown.filter(|shown| read.payers.has(shown));
                    still.or_else(|| read.payers.first())
                });
                let told = before
                    .as_ref()
                    .is_some_and(|kept| !read.rests && *kept == read.elsewhere);
                // The word was for one payer. It is over with the next one, and with the plan.
                let word = read.word.as_ref();
                let payer = word.and_then(|word| word.payer.as_ref());
                if read.keeps || payer.is_some_and(|payer| !read.payers.has(payer)) {
                    read.word = None;
                }
                if read.keeps && !told {
                    read.changes += 1;
                    read.since = at;
                }
            }
            // What was read last stands, and nothing begins on it.
            Err(_) => {
                service.trace("changed_payer.read_failed");
                read.failed = true;
            }
        }
    }
    read.rests = rests;
    read.again_at = at.saturating_add(LOOK_AGAIN_MS);
    if before != read.keeps.then(|| read.elsewhere.clone()) {
        process.says_who_pays();
    }
    read
}

/// What keeps the letters from this session, as far as adehq knows by itself.
pub(super) fn keeps_letters(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> Option<PaidElsewhere> {
    let read = look(service, store, terminal, process, adapter);
    read.elsewhere.clone().filter(|_| read.keeps)
}

/// Whether a letter that is there may begin a turn now. On the plan the client has to have said lately
/// that it still pays, for the sign-in that is in the folder. `stands`: the turn would begin at once,
/// so without such an answer the client is to be asked. The caller holds the store, so it is asked by
/// `Manager::ask_who_pays`, and the letter waits for a later look.
pub(super) fn may_begin(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    stands: bool,
) -> bool {
    if super::key_sign_in::held(store, adapter) {
        return false;
    }
    let (keeps, known) = {
        let read = look(service, store, terminal, process, adapter);
        if read.failed || read.keeps && read.rests {
            return false;
        }
        (read.keeps, read.elsewhere.is_some())
    };
    if !keeps && let Some(goes_on) = the_word(service, store, terminal, process, adapter, stands) {
        return goes_on;
    }
    // Another payer that was there from the start is the person's word. The other clients have no
    // answer to who is signed in that a letter could wait for.
    if !keeps && known || adapter.binding.client != AccountClient::ClaudeCode {
        return !keeps;
    }
    let row = match seat(store, terminal, adapter) {
        Ok(Some((row, _))) => row,
        Ok(None) => return !keeps,
        Err(_) => return false,
    };
    if keeps {
        // The client named it, or the settings do. Only another sign-in is a reason to ask it again.
        if stands && !service.pty.asked_about(service, &row) {
            service.pty.wants_an_answer(&row, terminal, adapter);
        }
        return false;
    }
    if !service.pty.plan_pays(service, &row) {
        if stands {
            service.pty.wants_an_answer(&row, terminal, adapter);
        }
        return false;
    }
    // The settings can have changed since the last look.
    process.payer.read.lock().expect("payer poisoned").again_at = 0;
    let read = look(service, store, terminal, process, adapter);
    !read.keeps && !read.failed
}

/// The answers of the person that may begin a turn although the client does not say who pays. They read
/// that beside the button, and it is still the same silence. Where a payer is known, or nobody is signed
/// in, none may.
fn let_through(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> Vec<String> {
    {
        let mut read = process.payer.read.lock().expect("payer poisoned");
        // One that has come, or whose question is gone, needs it no more.
        read.answers.retain(|letter, _| {
            let letter = store.mail(letter).ok().flatten();
            letter.is_some_and(|letter| letter.delivery.state == TaskMailDeliveryState::Queued)
        });
        if read.answers.is_empty() {
            return Vec::new();
        }
    }
    let row = seat(store, terminal, adapter).ok().flatten();
    let read_beside = || {
        let shown = in_silence(service, row.as_ref().map(|(row, _)| row), process)?;
        let read = process.payer.read.lock().expect("payer poisoned");
        let answers = read.answers.iter().filter(|(_, line)| **line == shown.id);
        Some(
            answers
                .map(|(letter, _)| letter.clone())
                .collect::<Vec<_>>(),
        )
    };
    if read_beside().is_none_or(|answers| answers.is_empty()) {
        return Vec::new();
    }
    // The settings can have changed since the last look.
    process.payer.read.lock().expect("payer poisoned").again_at = 0;
    if look(service, store, terminal, process, adapter).failed {
        return Vec::new();
    }
    let mut answers = read_beside().unwrap_or_default();
    // In the order in which they were written.
    answers.sort();
    answers
}

/// The one of them that a dialogue has not been told of.
pub(super) fn answer_let_through(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    noticed: &[String],
) -> Option<Uuid> {
    let answers = let_through(service, store, terminal, process, adapter);
    let answer = answers.iter().find(|answer| !noticed.contains(*answer))?;
    Uuid::parse_str(answer).ok()
}

/// Whether the person's word still lets the session go on, nothing without one. It is for the sign-in
/// that was there at the press, so another one is asked about first, and the word stands where the
/// client names the same payer again.
fn the_word(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    stands: bool,
) -> Option<bool> {
    let mut read = process.payer.read.lock().expect("payer poisoned");
    let word = read.word.as_mut()?;
    if adapter.binding.client != AccountClient::ClaudeCode {
        return Some(true);
    }
    let Ok(Some((row, _))) = seat(store, terminal, adapter) else {
        return Some(false);
    };
    if word.payer.is_none() && service.pty.plan_pays(service, &row) {
        read.word = None;
        return None;
    }
    let nobody = (service.pty.silence(service, &row)).is_some_and(|one| one.signed_out.is_some());
    let mut goes_on = !nobody && word.signed_in.still_stands(service, Some(&row));
    if !goes_on && word.payer.is_some() && service.pty.asked_about(service, &row) {
        word.signed_in = SignedIn::before(&row, service.sign_in_mark(&row));
        goes_on = true;
    }
    // Where the client did not say who pays, it is still asked, so that its answer is learnt.
    if stands && (!goes_on || word.payer.is_none()) {
        service.pty.wants_an_answer(&row, terminal, adapter);
    }
    Some(goes_on)
}

/// Why the letters and events for a session wait since its payer changed during the work. `letters`:
/// some are there. An event is known from the wait that holds it. While the client only does not
/// answer, nothing is known to have changed.
fn held(
    service: &Service,
    row: Option<&AccountRecord>,
    process: &Running,
    letters: bool,
) -> Option<LettersHeld> {
    let read = process.payer.read.lock().expect("payer poisoned");
    let generation = process.generation;
    if read.rests {
        return None;
    }
    let changed = read.changed(generation);
    if changed.is_some() {
        return changed;
    }
    let waiting = letters || read.holds_event();
    let row = row.filter(|row| waiting && row.account.client == AccountClient::ClaudeCode)?;
    let silence = service.pty.silence(service, row);
    let nobody = (silence.as_ref()).is_some_and(|one| one.signed_out.is_some());
    let goes_on = match &read.word {
        Some(word) => !nobody && word.signed_in.still_stands(service, Some(row)),
        // It was there from the start.
        None => read.elsewhere.is_some(),
    };
    drop(read);
    let silence = silence?;
    (!goes_on && !service.pty.plan_pays(service, row)).then(|| LettersHeld {
        id: silence.id(generation),
        since: timestamp(silence.since),
        paid_elsewhere: None,
        signed_out: silence.signed_out,
    })
}

/// What a letter would wait for there while the client does not say who is signed in, and nothing else is
/// known.
fn in_silence(
    service: &Service,
    row: Option<&AccountRecord>,
    process: &Running,
) -> Option<LettersHeld> {
    held(service, row, process, true)
        .filter(|held| held.paid_elsewhere.is_none() && held.signed_out.is_none())
}

/// Since when a client has not said who pays, about which sign-in, and whether it has said that
/// nobody is signed in.
struct Silence {
    since: i64,
    about: SignedIn,
    signed_out: Option<SignedOut>,
}

impl Silence {
    /// Each of its lines on the tab has its own, so that a press answers only for the one it was at.
    fn id(&self, generation: u64) -> String {
        let why = match self.signed_out {
            None => "",
            Some(SignedOut::Nobody) => ":nobody",
            Some(SignedOut::Expired) => ":expired",
        };
        format!("payer_unanswered:{generation}:{}{why}", self.since)
    }
}

impl Running {
    /// The row, the tab and the letters that wait say why.
    fn says_who_pays(&self) {
        self.adapter_dirty.store(true, Ordering::Release);
        self.payer.letters_differ.store(true, Ordering::Release);
    }

    /// Notes whether an open wait of the agent has to hold what it would bring.
    fn holds_event(&self, held: bool) {
        let mut read = self.payer.read.lock().expect("payer poisoned");
        let before = read.holds_event();
        read.event_held_at = held.then(now);
        if before != held {
            self.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// The agent has left a wait that was held, and the tab no longer says so.
    fn forgets_an_event(&self) {
        let mut read = self.payer.read.lock().expect("payer poisoned");
        if read.event_held_at.is_some() && !read.holds_event() {
            read.event_held_at = None;
            self.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// The change of the payer that kept them at the last look, or the long silence about who pays.
    pub(super) fn payer_changed(&self) -> Option<LettersHeld> {
        let read = self.payer.read.lock().expect("payer poisoned");
        (read.changed(self.generation)).or_else(|| read.silence.clone())
    }

    fn waits_in_silence(&self, silence: Option<LettersHeld>) {
        let mut read = self.payer.read.lock().expect("payer poisoned");
        if read.silence != silence {
            read.silence = silence;
            self.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// What kept the letters from this session at the last look.
    pub(super) fn letters_kept(&self) -> Option<PaidElsewhere> {
        let read = self.payer.read.lock().expect("payer poisoned");
        if !read.keeps || read.rests && self.person_wrote() {
            return None;
        }
        read.elsewhere.clone()
    }

    /// Whether a person has written to the agent since this generation began: a line sent in the
    /// tab, or a message in the dialogue.
    pub(super) fn person_wrote(&self) -> bool {
        let runtime = self.managed.lock().expect("managed transport poisoned");
        match runtime.as_ref() {
            Some(runtime) => runtime.person_wrote(),
            None => self.writer.owner_input().submissions > 0,
        }
    }
}

/// Whether a letter for this session waits only because its client does not say who pays. The tab says
/// so, and writing to the agent would not help.
pub(super) fn waits_for_an_answer(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> bool {
    let row = seat(store, terminal, adapter).ok().flatten();
    held(service, row.as_ref().map(|(row, _)| row), process, true)
        .is_some_and(|held| held.paid_elsewhere.is_none())
}

/// The account and the silence that something waits for there, where its client is one of the `long`
/// silent ones.
fn long_silence(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    long: &HashSet<String>,
) -> Option<(String, LettersHeld)> {
    let adapter = store
        .claude_generation(terminal, process.generation)
        .ok()??;
    let (row, _) = seat(store, terminal, &adapter).ok()??;
    let account = row.account.id.clone();
    if !long.contains(&account) {
        return None;
    }
    let letters = store.role_queued_mail(&adapter.binding.role_id).ok()?;
    held(service, Some(&row), process, !letters.is_empty())
        .filter(|held| held.paid_elsewhere.is_none())
        .map(|held| (account, held))
}

/// What becomes of a letter that is there now.
pub(crate) enum LetterWay {
    /// adehq keeps it from nobody.
    Open,
    /// The client is asked who pays, and has not taken long yet.
    Asks,
    Kept(TaskMailKept),
}

/// Whether a letter that would begin a turn there waits until the client has said who pays. Nobody is
/// asked for this look.
pub(super) fn asks_first(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> LetterWay {
    if super::key_sign_in::held(store, adapter) {
        return LetterWay::Kept(TaskMailKept::KeySignIn);
    }
    if adapter.binding.client != AccountClient::ClaudeCode
        || may_begin(service, store, terminal, process, adapter, false)
    {
        return LetterWay::Open;
    }
    let row = seat(store, terminal, adapter).ok().flatten();
    if row.is_some_and(|(row, _)| service.pty.asks_long(&row.account.id)) {
        LetterWay::Kept(TaskMailKept::Asking)
    } else {
        LetterWay::Asks
    }
}

/// What the sender of a letter for this session hears about why it waits.
pub(super) fn kept(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> Option<TaskMailKept> {
    use PaidElsewhereKind::{Key, KeyCommand};
    if super::key_sign_in::held(store, adapter) {
        return Some(TaskMailKept::KeySignIn);
    }
    match keeps_letters(service, store, terminal, process, adapter) {
        Some(payer) if matches!(payer.kind, Key | KeyCommand) => Some(TaskMailKept::Key),
        Some(_) => Some(TaskMailKept::Unknown),
        None => waits_for_an_answer(service, store, terminal, process, adapter)
            .then_some(TaskMailKept::Unknown),
    }
}

/// What the clients were asked for letters that wait, by account.
#[derive(Default)]
pub(super) struct Questions(Mutex<HashMap<String, Question>>);

impl Questions {
    /// Until this is dropped, on whatever way out, no word of the client counts for the account.
    fn renews<'a>(&'a self, account: &'a str) -> Renews<'a> {
        let renews = Renews(self, account);
        renews.set(true);
        renews
    }
}

struct Renews<'a>(&'a Questions, &'a str);

impl Renews<'_> {
    fn set(&self, renews: bool) {
        if let Ok(mut questions) = self.0.0.lock() {
            questions.entry(self.1.into()).or_default().renews = renews;
        }
    }
}

impl Drop for Renews<'_> {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[derive(Default)]
struct Question {
    /// The session whose letter waits for an answer.
    wanted: Option<(String, u64)>,
    /// Since when a letter has waited for it.
    wanted_since: Option<i64>,
    /// Once that is long: whether some letter has said so.
    said: Option<bool>,
    asked_at: Option<i64>,
    /// The sign-in was over, and the client is asked about the next one. If it names the plan, the
    /// limits are read anew. Until that is done its word does not count.
    renews: bool,
    /// The sign-in that was there then.
    about: Option<SignedIn>,
    paid: Option<Paid>,
    /// Since when it has not said who pays, and for which sign-in.
    silent: Option<(i64, SignedIn)>,
    /// It has said that nobody is signed in there, and of which sign-in.
    signed_out: Option<(SignedOut, SignedIn)>,
    /// When it last did not.
    silent_at: Option<i64>,
    /// The person has been told of this silence.
    silence_told: bool,
}

/// The client has said that the plan pays.
struct Paid {
    asked_at: i64,
    at: i64,
    signed_in: SignedIn,
}

/// What the client said, each with the sign-in that it was asked about.
enum Said {
    Plan(SignedIn),
    /// adehq knew of another payer without asking it.
    Unasked(SignedIn),
    /// Another payer, and it has a name. Beside it the client can say that nobody is signed in.
    Another(SignedIn, Option<SignedOut>),
    /// It did not answer, could not be asked, or nobody is signed in. The tab says so.
    Nothing(SignedIn, Option<SignedOut>),
    /// It was about a sign-in in whose place another one is stored by now.
    Late,
}

impl Question {
    fn takes_long(&self) -> bool {
        (self.wanted_since).is_some_and(|since| now() - since >= ASKING_MS)
    }

    /// The client has said nothing again about this sign-in, or has answered. Whether the tabs have
    /// something new to say. That nobody is signed in stays said of the same sign-in however long the
    /// client then says nothing, also where another payer was there in between, so no line from before
    /// it comes back.
    fn hears(
        &mut self,
        silence: Option<SignedIn>,
        signed_out: Option<(SignedOut, SignedIn)>,
    ) -> bool {
        let before = self.silent.take();
        let known = self.signed_out.take();
        let still = |about: &SignedIn| silence.as_ref() == Some(about);
        self.signed_out = signed_out.or_else(|| known.clone().filter(|(_, about)| still(about)));
        let other = self.signed_out != known;
        let goes_on = (before.as_ref())
            .filter(|(_, about)| self.is_silent_still() && still(about))
            .map(|(since, _)| *since);
        self.silence_told &= goes_on.is_some();
        self.silent_at = silence.is_some().then(now);
        self.silent = silence.map(|about| (goes_on.unwrap_or_else(now), about));
        other || self.silent != before
    }

    fn is_silent_still(&self) -> bool {
        (self.silent_at).is_some_and(|at| (0..SAME_SILENCE_MS).contains(&(now() - at)))
    }

    fn is_silent_for_long(&self) -> bool {
        self.is_silent_still()
            && (self.silent.as_ref()).is_some_and(|(since, _)| now() - since >= LONG_SILENCE_MS)
    }

    /// Nobody waits for the client any more. Whether some letter still says that somebody does.
    fn settles(&mut self) -> bool {
        self.wanted_since = None;
        self.said.take() == Some(true)
    }
}

/// Whether `at` is no longer ago than one answer serves. A clock that was set back makes it older.
fn lately(at: i64) -> bool {
    (0..PROOF_MS).contains(&(now() - at))
}

pub(super) fn publish_letters(service: &Service, store: &Store, role: &str) {
    let Ok(letters) = store.role_queued_mail(role) else {
        service.trace("changed_payer.letters_failed");
        return;
    };
    for message in letters {
        let data = Box::new(TaskMailUpdatedData { message });
        mail::publish(service, store, SubscriptionData::MailUpdated(data));
    }
}

/// What the one account-level notice of a half-hour silence or sign-out names.
struct SilenceToTell {
    account: Account,
    signed_out: Option<SignedOut>,
    count: usize,
    single: Option<(String, String)>,
    terminal: String,
    project: String,
}

impl Manager {
    /// Whether the client said lately that the plan pays, for the sign-in that is there now.
    fn plan_pays(&self, service: &Service, row: &AccountRecord) -> bool {
        let renews = {
            let questions = self.questions.0.lock().expect("questions poisoned");
            (questions.get(&row.account.id)).is_some_and(|question| question.renews)
        };
        if renews {
            return false;
        }
        if service.plan_just_named(row) {
            return true;
        }
        let questions = self.questions.0.lock().expect("questions poisoned");
        questions
            .get(&row.account.id)
            .and_then(|question| question.paid.as_ref())
            .is_some_and(|paid| {
                lately(paid.at)
                    // It has not said since then that nobody is signed in.
                    && !over_since(row, paid.asked_at)
                    && paid.signed_in.still_stands(service, Some(row))
            })
    }

    /// Whether the last question was about the sign-in that is there now. Where adehq does not see
    /// it, nobody can say so.
    fn asked_about(&self, service: &Service, row: &AccountRecord) -> bool {
        let questions = self.questions.0.lock().expect("questions poisoned");
        questions
            .get(&row.account.id)
            .and_then(|question| question.about.as_ref())
            .is_some_and(|signed_in| {
                signed_in.is_seen() && signed_in.still_stands(service, Some(row))
            })
    }

    fn wants_an_answer(&self, row: &AccountRecord, terminal: &str, adapter: &Generation) {
        let mut questions = self.questions.0.lock().expect("questions poisoned");
        let question = questions.entry(row.account.id.clone()).or_default();
        question.wanted = Some((terminal.into(), adapter.generation));
        question.wanted_since.get_or_insert_with(now);
    }

    /// Whether the client of this account has taken so long that a letter says so.
    fn asks_long(&self, account: &str) -> bool {
        let questions = self.questions.0.lock().expect("questions poisoned");
        questions.get(account).is_some_and(Question::takes_long)
    }

    /// Why the letters and events for this tab wait since its payer changed, and the silence of its
    /// client that a person's answer would meet, whether or not something waits.
    pub(super) fn letters_held(
        &self,
        service: &Service,
        store: &Store,
        tab: &Terminal,
        letters: bool,
    ) -> std::result::Result<(Option<LettersHeld>, Option<String>), StoreError> {
        let process = self.get(&tab.id).and_then(|session| session.running());
        let Some(process) = process.filter(|process| process.generation == tab.generation) else {
            return Ok((None, None));
        };
        let account = store.claude_account(&tab.id, tab.generation)?;
        let row = match account {
            Some(account) => store.account(&account.account_id)?,
            None => None,
        };
        let silent = in_silence(service, row.as_ref(), &process).map(|held| held.id);
        Ok((held(service, row.as_ref(), &process, letters), silent))
    }

    /// Since when the client has not said who pays, where the sign-in that it was asked about is still
    /// the one in the folder. Of another one nobody has asked it yet.
    fn silence(&self, service: &Service, row: &AccountRecord) -> Option<Silence> {
        let questions = self.questions.0.lock().expect("questions poisoned");
        let question = questions.get(&row.account.id)?;
        let (since, about) = question.silent.clone()?;
        let signed_out = question.signed_out.as_ref().map(|(why, _)| *why);
        drop(questions);
        let there = SignedIn::before(row, service.sign_in_mark(row));
        (about == there).then_some(Silence {
            since,
            about,
            signed_out,
        })
    }

    /// A silence about a sign-in that is gone is over, and the tabs no longer say it.
    fn forgets_old_silences(&self, service: &Service, store: &SharedStore) {
        let silent: Vec<_> = {
            let questions = self.questions.0.lock().expect("questions poisoned");
            let silent = questions.iter().filter(|(_, one)| one.silent.is_some());
            silent.map(|(account, _)| account.clone()).collect()
        };
        for account in silent {
            let row = store.lock().expect("store poisoned").account(&account);
            let Ok(Some(row)) = row else {
                continue;
            };
            if self.silence(service, &row).is_none() {
                let mut questions = self.questions.0.lock().expect("questions poisoned");
                if let Some(question) = questions.get_mut(&account) {
                    question.hears(None, None);
                }
                drop(questions);
                self.payers_changed();
            }
        }
    }

    /// Handle agent.go_on: the letters and events that wait since the payer changed come now, and so
    /// do the next ones, until another payer or another session is there (accounts.md 1.7).
    pub(crate) fn let_go_on(
        &self,
        service: &Service,
        principal: &Principal,
        args: &GoOnArgs,
    ) -> Result<GoOnResult> {
        let _pass = enter(&service.lan.fence, principal)?;
        let shared = service.store_handle().ok_or_else(internal)?;
        let store = shared.lock().expect("store poisoned");
        let tab = terminal(&store, &args.terminal_id)?;
        let session = self.session(&tab)?;
        let process = session.running().ok_or_else(|| input::ended(0))?;
        let adapter = store
            .claude_generation(&tab.id, process.generation)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if let Some(refusal) = adapter
            .key_sign_in_refusal
            .as_ref()
            .filter(|_| super::key_sign_in::held(&store, &adapter))
        {
            return Err(super::key_sign_in::refusal(
                &refusal.account_id,
                adapter.binding.client,
            ));
        }
        let row = seat(&store, &tab.id, &adapter)
            .map_err(store_failure)?
            .map(|(row, _)| row);
        process.payer.read.lock().expect("payer poisoned").again_at = 0;
        drop(look(service, &store, &tab.id, &process, &adapter));
        let shown = held(service, row.as_ref(), &process, true);
        let mut read = process.payer.read.lock().expect("payer poisoned");
        // A second press of the same button finds it done.
        if read.word.as_ref().is_some_and(|word| word.about == args.id) {
            return Ok(GoOnResult {});
        }
        let shown = shown.filter(|shown| shown.id == args.id);
        // A turn would only fail there, and the letter would be spent on it.
        if (shown.as_ref()).is_some_and(|shown| shown.signed_out.is_some()) {
            return Err(error(
                ErrorCode::Conflict,
                "Nobody is signed in to the agent's account",
                false,
                json!({"reason": "signed_out"}),
            ));
        }
        // Of a silent client the person was shown only the sign-in that it was asked about.
        let signed_in = row.zip(shown).and_then(|(row, shown)| {
            if shown.paid_elsewhere.is_some() {
                return Some(SignedIn::before(&row, service.sign_in_mark(&row)));
            }
            let silence = self.silence(service, &row)?;
            (silence.id(process.generation) == args.id).then_some(silence.about)
        });
        let Some(signed_in) = signed_in else {
            return Err(error(
                ErrorCode::Conflict,
                "Something else pays for the agent's work now",
                false,
                json!({"reason": "payer_changed"}),
            ));
        };
        let payer = read.elsewhere.clone();
        if let Some(payer) = payer.as_ref().filter(|_| read.keeps) {
            let there = read.payers.clone();
            read.agreed.take(payer, &there);
        }
        read.word = Some(Word {
            about: args.id.clone(),
            payer,
            signed_in,
        });
        read.over = false;
        read.keeps = false;
        read.again_at = 0;
        drop(read);
        process.says_who_pays();
        // An open wait hands over at once what it held.
        service.mail.waits.changed.notify_waiters();
        Ok(GoOnResult {})
    }

    /// The person has answered this agent's question beside the line `shown` on its silent client.
    pub(crate) fn answered_at_silence(
        &self,
        store: &Store,
        role: &str,
        letter: &str,
        shown: String,
    ) {
        let Ok(Some((terminal, generation))) = store.live_generation(role) else {
            return;
        };
        let process = self.get(&terminal).and_then(|session| session.running());
        if let Some(process) = process.filter(|process| process.generation == generation) {
            // Whether that line is still there is looked at as the answer goes, for each by itself.
            let mut read = process.payer.read.lock().expect("payer poisoned");
            read.answers.insert(letter.into(), shown);
        }
    }

    /// The answers of the person that an open wait of this generation may bring while the rest waits.
    pub(crate) fn answers_let_through(
        &self,
        service: &Service,
        store: &Store,
        (terminal, generation): (&str, u64),
    ) -> Vec<String> {
        let process = self.get(terminal).and_then(|session| session.running());
        let Some(process) = process.filter(|process| process.generation == generation) else {
            return Vec::new();
        };
        match store.claude_generation(terminal, generation) {
            Ok(Some(adapter)) => let_through(service, store, terminal, &process, &adapter),
            _ => Vec::new(),
        }
    }

    /// Whether this letter is such an answer.
    pub(crate) fn lets_through(
        &self,
        service: &Service,
        store: &Store,
        role: &str,
        letter: &str,
    ) -> bool {
        let live = store.live_generation(role).ok().flatten();
        live.is_some_and(|(terminal, generation)| {
            self.answers_let_through(service, store, (&terminal, generation))
                .iter()
                .any(|answer| answer == letter)
        })
    }

    /// The line of this role's tab, for whoever has just written there.
    pub(crate) fn role_letters_held(
        &self,
        service: &Service,
        store: &Store,
        role: &str,
    ) -> Option<LettersHeld> {
        let (terminal, _) = store.live_generation(role).ok().flatten()?;
        let tab = store.terminal(&terminal).ok()??;
        let account = store.claude_account(&tab.id, tab.generation).ok()?;
        let row = account.and_then(|account| store.account(&account.account_id).ok()?);
        let process = self.get(&tab.id)?.running()?;
        held(service, row.as_ref(), &process, true)
    }

    /// Whether the end of an open wait of this generation may begin a turn now. `ends`: it brings what
    /// has come, or the agent's own time for it is over, so the client may have to be asked first. Any
    /// other answer, and a single look, is held only where another payer is known already.
    pub(crate) fn wait_may_end(
        &self,
        service: &Service,
        store: &Store,
        (terminal, generation): (&str, u64),
        ends: bool,
    ) -> bool {
        let process = self.get(terminal).and_then(|session| session.running());
        let Some(process) = process.filter(|process| process.generation == generation) else {
            return true;
        };
        match store.claude_generation(terminal, generation) {
            Ok(Some(adapter)) if super::key_sign_in::held(store, &adapter) => false,
            Ok(Some(adapter)) if ends => {
                let may = may_begin(service, store, terminal, &process, &adapter, true);
                process.holds_event(!may);
                may
            }
            Ok(Some(adapter)) => {
                keeps_letters(service, store, terminal, &process, &adapter).is_none()
            }
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// Whether a turn of this generation goes on, so that nothing the agent waits for begins one. Not
    /// where the state is not known.
    pub(crate) fn turn_runs(&self, store: &Store, (terminal, generation): (&str, u64)) -> bool {
        let process = self.get(terminal).and_then(|session| session.running());
        let Some(process) = process.filter(|process| process.generation == generation) else {
            return false;
        };
        if let Some(runtime) = (process.managed.lock())
            .expect("managed transport poisoned")
            .as_ref()
        {
            return runtime.turn_runs();
        }
        let adapter = store.claude_generation(terminal, generation);
        adapter.is_ok_and(|adapter| {
            adapter.is_some_and(|adapter| adapter.binding.state == AdapterState::Running)
        })
    }

    /// Asks each client for which a letter waits who pays, at most once in the time that one answer
    /// serves. Called every second with no lock held, unless the last pass still waits for a client.
    /// A client that says nothing has changed nothing: the letter waits and it is asked again.
    pub(crate) fn ask_who_pays(&self, service: &Service) {
        if service.status_data().core.state != CoreState::Ready || self.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        for process in (self.all().into_iter()).filter_map(|session| session.running()) {
            process.forgets_an_event();
        }
        self.forgets_old_silences(service, &store);
        let due: Vec<_> = {
            let mut questions = self.questions.0.lock().expect("questions poisoned");
            questions
                .iter_mut()
                .filter(|(_, question)| !question.asked_at.is_some_and(lately))
                .filter_map(|(account, question)| {
                    let wanted = question.wanted.take()?;
                    question.asked_at = Some(now());
                    Some((account.clone(), wanted))
                })
                .collect()
        };
        for (account, (terminal, generation)) in due {
            let Some(answer) =
                self.asked_who_pays(service, &store, &account, &terminal, generation)
            else {
                // Nobody was asked, so the next letter there need not wait for its turn.
                let mut questions = self.questions.0.lock().expect("questions poisoned");
                let question = questions.entry(account.clone()).or_default();
                question.asked_at = None;
                let said = question.settles();
                drop(questions);
                if said {
                    self.letters_differ(&store, &account);
                }
                continue;
            };
            let mut questions = self.questions.0.lock().expect("questions poisoned");
            let question = questions.entry(account.clone()).or_default();
            let said = question.settles();
            (question.about, question.paid) = (None, None);
            let mut signed_out = None;
            let silence = match answer {
                Said::Plan(signed_in) => {
                    let at = now();
                    question.paid = Some(Paid {
                        asked_at: question.asked_at.unwrap_or(at),
                        at,
                        signed_in,
                    });
                    None
                }
                Said::Unasked(signed_in) => {
                    // What the client said of the sign-in before that still holds.
                    signed_out = question.signed_out.clone();
                    question.about = Some(signed_in);
                    None
                }
                Said::Another(signed_in, why) => {
                    // Another payer alone says nothing of the sign-in: what the client has said of
                    // the same one still holds.
                    let known = question.signed_out.clone();
                    let known = known.filter(|(_, about)| *about == signed_in);
                    signed_out = why.map(|why| (why, signed_in.clone())).or(known);
                    question.about = Some(signed_in);
                    None
                }
                Said::Nothing(about, why) => {
                    signed_out = why.map(|why| (why, about.clone()));
                    Some(about)
                }
                Said::Late => {
                    // What it said is over. The next question comes in its usual time.
                    drop(questions);
                    if said {
                        self.letters_differ(&store, &account);
                    }
                    continue;
                }
            };
            let turned = question.hears(silence, signed_out);
            drop(questions);
            self.reads_the_payer_again();
            if turned {
                self.payers_changed();
            }
            if said {
                self.letters_differ(&store, &account);
            }
        }
        self.letters_say_why(service, &store);
    }

    /// The letters of a client that takes long say once that it is asked who pays. Called every
    /// second, beside the pass that waits for the client.
    pub(crate) fn says_who_is_asked(&self, service: &Service) {
        if service.status_data().core.state != CoreState::Ready || self.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        let due: Vec<_> = {
            let mut questions = self.questions.0.lock().expect("questions poisoned");
            questions
                .iter_mut()
                .filter(|(_, question)| question.said.is_none() && question.takes_long())
                .map(|(account, question)| {
                    question.said = Some(false);
                    account.clone()
                })
                .collect()
        };
        for account in due {
            for (session, process) in self.on_account(&store, &account) {
                let store = store.lock().expect("store poisoned");
                let adapter = store.claude_generation(&session.id, process.generation);
                let Ok(Some(adapter)) = adapter else {
                    continue;
                };
                let role = &adapter.binding.role_id;
                if !matches!(
                    self.letter_way(service, &store, role),
                    LetterWay::Kept(TaskMailKept::Asking)
                ) {
                    continue;
                }
                {
                    let mut questions = self.questions.0.lock().expect("questions poisoned");
                    let question = questions.get_mut(&account);
                    // The answer has come since, and tells them more.
                    let Some(question) = question.filter(|question| question.takes_long()) else {
                        continue;
                    };
                    question.said = Some(true);
                }
                publish_letters(service, &store, role);
            }
        }
    }

    /// Where a letter or an event has waited half an hour for a client that does not say who pays, that
    /// waits for the person, until the client answers, the person lets the agent go on or nothing
    /// waits there. The person is told once for the account. Called every second, beside the pass that
    /// waits for the client.
    pub(crate) fn tells_of_silence(&self, service: &Arc<Service>) {
        if service.status_data().core.state != CoreState::Ready || self.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        let long: HashSet<String> = {
            let questions = self.questions.0.lock().expect("questions poisoned");
            let silent = questions.iter().filter(|(_, one)| one.is_silent_for_long());
            silent.map(|(account, _)| account.clone()).collect()
        };
        let mut waiting = BTreeMap::<String, Vec<(Arc<Session>, Arc<Running>)>>::new();
        for session in self.all() {
            let Some(process) = session.running() else {
                continue;
            };
            let silence = if long.is_empty() {
                None
            } else {
                let store = store.lock().expect("store poisoned");
                long_silence(service, &store, &session.id, &process, &long)
            };
            let silence = silence.map(|(account, silence)| {
                let tabs = waiting.entry(account).or_default();
                tabs.push((session, process.clone()));
                silence
            });
            process.waits_in_silence(silence);
        }
        #[cfg(test)]
        for account in waiting.keys() {
            super::tests_hook::passes("before silence is told", account);
        }
        for (account, tabs) in waiting {
            let Some(told) = self.silence_to_tell(service, &store, &account, tabs) else {
                continue;
            };
            service.trace("changed_payer.silence_told");
            let single = told.single.as_ref();
            service.notifications.silent_about_payer(
                service,
                &told.account,
                told.signed_out,
                told.count,
                single.map(|(agent, project)| (agent.as_str(), project.as_str())),
                (&told.terminal, &told.project),
            );
        }
    }

    /// Who waits for the client of this account, for the one notice of its silence or sign-out. A
    /// press and the handing over of a letter need the store, so what still waits is looked at under
    /// its lock and marked as told there. A tab counts where the silence is its row: at a limit that
    /// is the limit.
    fn silence_to_tell(
        &self,
        service: &Service,
        store: &SharedStore,
        account: &str,
        mut tabs: Vec<(Arc<Session>, Arc<Running>)>,
    ) -> Option<SilenceToTell> {
        let told = |question: &Question| question.silence_told;
        if (self.questions.0.lock().expect("questions poisoned"))
            .get(account)
            .is_none_or(told)
        {
            return None;
        }
        tabs.sort_by(|(a, _), (b, _)| a.id.cmp(&b.id));
        let long = HashSet::from([account.to_owned()]);
        let store = store.lock().expect("store poisoned");
        let mut rows = Vec::new();
        let mut signed_out = None;
        for (session, process) in tabs {
            let silence = long_silence(service, &store, &session.id, &process, &long)
                .map(|(_, silence)| silence);
            process.waits_in_silence(silence.clone());
            let Some(silence) = silence else {
                continue;
            };
            let Some(tab) = store.terminal(&session.id).ok().flatten() else {
                continue;
            };
            let Ok(view) = self.load_view(service, &store, tab) else {
                continue;
            };
            if view
                .waits
                .as_ref()
                .is_some_and(|wait| wait.id == silence.id)
            {
                signed_out = signed_out.or(silence.signed_out);
                rows.push(view);
            }
        }
        let first = rows.first()?;
        let project = first.project_id.clone()?;
        let single = (rows.len() == 1)
            .then(|| {
                let role = store
                    .role_record(&first.agent.as_ref()?.role_id, false)
                    .ok()??;
                let project = store.project(&project).ok()??;
                Some((role.shown_title().to_owned(), project.name))
            })
            .flatten();
        let account_row = store.account(account).ok()??.account;
        let mut questions = self.questions.0.lock().expect("questions poisoned");
        let question = questions.get_mut(account)?;
        // The client may have answered since.
        if !question.is_silent_for_long() || std::mem::replace(&mut question.silence_told, true) {
            return None;
        }
        Some(SilenceToTell {
            account: account_row,
            signed_out,
            count: rows.len(),
            single,
            terminal: first.id.clone(),
            project,
        })
    }

    fn on_account(&self, store: &SharedStore, account: &str) -> Vec<(Arc<Session>, Arc<Running>)> {
        let store = store.lock().expect("store poisoned");
        let running = self.all().into_iter().filter_map(|session| {
            let process = session.running()?;
            Some((session, process))
        });
        running
            .filter(|(session, process)| {
                let seat = store.claude_account(&session.id, process.generation);
                seat.is_ok_and(|seat| seat.is_some_and(|seat| seat.account_id == account))
            })
            .collect()
    }

    fn letters_differ(&self, store: &SharedStore, account: &str) {
        for (_, process) in self.on_account(store, account) {
            process.payer.letters_differ.store(true, Ordering::Release);
        }
    }

    /// The letters that wait where another payer has come, or gone, say so to whoever reads them.
    fn letters_say_why(&self, service: &Service, store: &SharedStore) {
        for session in self.all() {
            let Some(process) = session.running() else {
                continue;
            };
            if !process.payer.letters_differ.swap(false, Ordering::AcqRel) {
                continue;
            }
            let store = store.lock().expect("store poisoned");
            let adapter = store.claude_generation(&session.id, process.generation);
            let Ok(Some(adapter)) = adapter else {
                continue;
            };
            publish_letters(service, &store, &adapter.binding.role_id);
        }
    }

    fn asked_who_pays(
        &self,
        service: &Service,
        store: &SharedStore,
        account: &str,
        terminal: &str,
        generation: u64,
    ) -> Option<Said> {
        let (row, tab) = {
            let store = store.lock().expect("store poisoned");
            let row = store.account(account).ok().flatten();
            row.zip(store.terminal(terminal).ok().flatten())?
        };
        if tab.generation != generation {
            return None;
        }
        let before = service.sign_in_mark(&row);
        let _renews = signed_out(row.account.sign_in.state).map(|_| self.questions.renews(account));
        let said = pays_now(service, &row, tab.cwd_canonical.as_path());
        let Some(said) = service.renews_what_is_known(&row, said) else {
            service.trace("changed_payer.late_answer");
            return Some(Said::Late);
        };
        Some(match said {
            PaysNow::Plan => Said::Plan(SignedIn::answered(service, &row, before)),
            PaysNow::Untold(signed_out) => {
                service.trace("changed_payer.unanswered");
                Said::Nothing(SignedIn::before(&row, before), signed_out)
            }
            PaysNow::Named => {
                service.trace("changed_payer.unpaid");
                Said::Unasked(SignedIn::before(&row, before))
            }
            PaysNow::Another(signed_out) => {
                service.trace("changed_payer.unpaid");
                Said::Another(SignedIn::before(&row, before), signed_out)
            }
        })
    }

    /// The tabs say whether a client is silent.
    fn payers_changed(&self) {
        let running = self.all().into_iter();
        for process in running.filter_map(|session| session.running()) {
            process.says_who_pays();
        }
    }

    /// Lets every session see at its next look what has just become known.
    pub(crate) fn reads_the_payer_again(&self) {
        let running = self
            .all()
            .into_iter()
            .filter_map(|session| session.running());
        running.for_each(|process| {
            process.payer.read.lock().expect("payer poisoned").again_at = 0;
        });
    }

    /// As if the clock had been set back by this much since the last look at each payer.
    #[cfg(test)]
    pub(crate) fn sets_the_clock_back(&self, ms: i64) {
        for process in (self.all().into_iter()).filter_map(|session| session.running()) {
            process.payer.read.lock().expect("payer poisoned").again_at += ms;
        }
    }

    /// As if the clients had been silent for so much longer, and had last been asked so long ago.
    #[cfg(test)]
    pub(crate) fn age_silence(&self, longer: i64, since_the_last: i64) {
        let mut questions = self.questions.0.lock().expect("questions poisoned");
        for question in questions.values_mut() {
            if let Some((since, _)) = &mut question.silent {
                *since -= longer;
            }
            question.silent_at = question.silent_at.map(|at| at - since_the_last);
        }
    }

    /// Since when adehq itself knows that the client of this account is silent.
    #[cfg(test)]
    pub(crate) fn silent_since(&self, account: &str) -> Option<i64> {
        let questions = self.questions.0.lock().expect("questions poisoned");
        let silent = questions.get(account)?.silent.as_ref();
        silent.map(|(since, _)| *since)
    }

    /// Lets the next questions come as if this time had passed since the last ones.
    #[cfg(test)]
    pub(crate) fn age_questions(&self, ms: i64) {
        let mut questions = self.questions.0.lock().expect("questions poisoned");
        for question in questions.values_mut() {
            question.asked_at = question.asked_at.map(|at| at - ms);
            if let Some(paid) = &mut question.paid {
                paid.asked_at -= ms;
                paid.at -= ms;
            }
        }
    }
}
