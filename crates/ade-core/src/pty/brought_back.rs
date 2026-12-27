//! Where no letter and no brief of another agent begins a turn until a person says so
//! (docs/contracts/accounts.md 1.7, 5.3): a session that was only brought back with its window, where
//! a key pays for its next turn or nobody can say who does, and a session whose payer has changed
//! while the agent worked.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, atomic::Ordering},
};

use super::{
    Manager, Running,
    lifecycle::{SharedStore, check_own_account_pays, named_in_settings, paid_elsewhere},
    standing::SignedIn,
};
use crate::{
    accounts::{claude_usage::PROOF_MS, moves::no_answer},
    claude::Generation,
    store::{AccountRecord, Store, StoreError, TerminalRecord},
    supervisor::{Service, now},
    wire::{
        accounts::{AccountClient, AccountKind, PaidElsewhere, PaidElsewhereKind},
        agents::AdapterState,
        common::CoreState,
    },
};

/// Until the settings are read again.
pub(super) const LOOK_AGAIN_MS: i64 = 5_000;

/// Who pays for the turns of a session.
#[derive(Default)]
pub(super) struct Payer {
    /// What was known to pay in place of the plan as this generation began. It is the person's word.
    at_start: Option<PaidElsewhere>,
    read: Mutex<Read>,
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
    failed: bool,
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
        Self {
            at_start: account.and_then(|row| paid_elsewhere(service, &row, None, cwd)),
            read: Mutex::default(),
        }
    }

    /// Whether what pays there now has paid from the start: the same kind, by the same file or
    /// variable. Of a key that took the place of another one nothing is seen, since none is read.
    fn paid_from_the_start(
        &self,
        service: &Service,
        row: &AccountRecord,
        cwd: &Path,
        elsewhere: &PaidElsewhere,
    ) -> bool {
        // The kind of the account is what the person called it, whenever they did.
        if row.account.kind != AccountKind::Subscription {
            return true;
        }
        self.at_start.as_ref().is_some_and(|known| {
            // While the settings name the same key or token, the client that names a key means that
            // one. Behind an address or an unreadable file the sign-in counts for itself.
            let confirmed = !matches!(
                known.kind,
                PaidElsewhereKind::Address | PaidElsewhereKind::Unreadable
            ) && *elsewhere == PaidElsewhere::by_key()
                && named_in_settings(service, row, cwd).as_ref() == Some(known);
            known == elsewhere || confirmed
        })
    }
}

/// The account of this generation and its tab. Nothing without an account.
fn seat(
    store: &Store,
    terminal: &str,
    adapter: &Generation,
) -> Result<Option<(AccountRecord, TerminalRecord)>, StoreError> {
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
    if at < read.again_at && read.rests == rests {
        return read;
    }
    let before = read.keeps.then(|| read.elsewhere.clone());
    read.failed = false;
    if rests {
        read.elsewhere = waits_for_a_person(service, store, terminal, adapter);
        read.keeps = read.elsewhere.is_some();
    } else {
        match seat(store, terminal, adapter) {
            // The provider of one conversation of Codex is no sign-in, and does not change.
            Ok(seat) => {
                let found = seat.and_then(|(row, tab)| {
                    let cwd = tab.cwd_canonical.as_path();
                    let elsewhere = paid_elsewhere(service, &row, None, cwd)?;
                    let known = process
                        .payer
                        .paid_from_the_start(service, &row, cwd, &elsewhere);
                    Some((elsewhere, !known))
                });
                read.keeps = found.as_ref().is_some_and(|(_, changed)| *changed);
                read.elsewhere = found.map(|(elsewhere, _)| elsewhere);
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
        // The row says why.
        process.adapter_dirty.store(true, Ordering::Release);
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
    let (keeps, known) = {
        let read = look(service, store, terminal, process, adapter);
        if read.failed || read.keeps && read.rests {
            return false;
        }
        (read.keeps, read.elsewhere.is_some())
    };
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

impl Running {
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

/// What the clients were asked for letters that wait, by account.
#[derive(Default)]
pub(super) struct Questions(Mutex<HashMap<String, Question>>);

#[derive(Default)]
struct Question {
    /// The session whose letter waits for an answer.
    wanted: Option<(String, u64)>,
    asked_at: Option<i64>,
    /// The sign-in that was there then.
    about: Option<SignedIn>,
    /// When the client said that the plan pays, and for which sign-in.
    paid: Option<(i64, SignedIn)>,
}

/// Whether `at` is no longer ago than one answer serves. A clock that was set back makes it older.
fn lately(at: i64) -> bool {
    (0..PROOF_MS).contains(&(now() - at))
}

impl Manager {
    /// Whether the client said lately that the plan pays, for the sign-in that is there now.
    fn plan_pays(&self, service: &Service, row: &AccountRecord) -> bool {
        if service.plan_just_named(row) {
            return true;
        }
        let questions = self.questions.0.lock().expect("questions poisoned");
        questions
            .get(&row.account.id)
            .and_then(|question| question.paid.as_ref())
            .is_some_and(|(at, signed_in)| {
                lately(*at) && signed_in.still_stands(service, Some(row))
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
            Ok(Some(adapter)) if ends => {
                may_begin(service, store, terminal, &process, &adapter, true)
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
            let Some((about, paid)) =
                self.asked_who_pays(service, &store, &account, &terminal, generation)
            else {
                // Nobody was asked, so the next letter there need not wait for its turn.
                let mut questions = self.questions.0.lock().expect("questions poisoned");
                questions.entry(account).or_default().asked_at = None;
                continue;
            };
            let mut questions = self.questions.0.lock().expect("questions poisoned");
            let question = questions.entry(account).or_default();
            question.about = about;
            question.paid = paid.map(|signed_in| (now(), signed_in));
            drop(questions);
            self.reads_the_payer_again();
        }
    }

    /// The sign-in that the client was asked about, unless it said nothing, and the same one where it
    /// says that the plan pays.
    fn asked_who_pays(
        &self,
        service: &Service,
        store: &SharedStore,
        account: &str,
        terminal: &str,
        generation: u64,
    ) -> Option<(Option<SignedIn>, Option<SignedIn>)> {
        let (row, tab) = {
            let store = store.lock().expect("store poisoned");
            let row = store.account(account).ok().flatten();
            row.zip(store.terminal(terminal).ok().flatten())?
        };
        if tab.generation != generation {
            return None;
        }
        let before = service.sign_in_mark(&row);
        match check_own_account_pays(service, &row, "", tab.cwd_canonical.as_path()) {
            Ok(()) => Some((None, Some(SignedIn::answered(service, &row, before)))),
            Err(cause) if no_answer(&cause) => {
                service.trace("changed_payer.unanswered");
                Some((None, None))
            }
            Err(_) => {
                service.trace("changed_payer.unpaid");
                Some((Some(SignedIn::before(&row, before)), None))
            }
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

    /// Lets the next questions come as if this time had passed since the last ones.
    #[cfg(test)]
    pub(crate) fn age_questions(&self, ms: i64) {
        let mut questions = self.questions.0.lock().expect("questions poisoned");
        for question in questions.values_mut() {
            question.asked_at = question.asked_at.map(|at| at - ms);
            if let Some((at, _)) = &mut question.paid {
                *at -= ms;
            }
        }
    }
}
