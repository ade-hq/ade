//! A letter that lies unread beside an idle agent which nothing wakes for it: the wait `unread`
//! (docs/contracts/waiting.md 2). The rule itself is in `agents/waits.rs`; here is what only the
//! running process knows of it, and when its notice is due.

use super::{
    Failure, Manager, Result, Running, Session,
    brought_back::{self, LetterWay, keeps_letters, waits_for_an_answer},
    mail_wake,
    open_wait::managed,
    rest, store_failure,
};
use crate::{
    agents::{
        open_wait,
        turn_end::ToldUnread,
        waits::{Reading, told_letters, unread_letters},
    },
    claude::Generation,
    ipc::control::grants,
    store::{Store, TerminalRecord},
    supervisor::Service,
    tasks::mail::{self, UnreadRecipient},
    wire::{
        accounts::parse_limit_timestamp,
        agents::{
            AccountClient, AdapterRole, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        },
        common::{Principal, PrincipalKind},
        control::ControlApprovalLetter,
        tasks::{TaskMail, TaskMailKept, TaskRaisedTo, TaskUnreadDispatch},
    },
};

/// How long the turn is over, and how long a wake of the core has to begin the next one.
const BOUND_MS: i64 = 60_000;
/// How long the row stands before its notice.
const NOTICE_MS: i64 = 5 * 60_000;

#[derive(Clone)]
struct Standing {
    /// The start of the state in which the agent stands.
    idle: i64,
    /// Since when the person's row has stood for this letter.
    row: i64,
    /// The oldest unread letter, which carries the row.
    letter: String,
}

/// The letter has gone up to the person as one that nobody reads (tasks.md 3.6).
fn went_up(letter: &TaskMail) -> bool {
    let raised = letter.raised.as_ref();
    raised.is_some_and(|raised| raised.to == TaskRaisedTo::Owner)
}

/// Found by the look at the tab once a second. Once found, it lasts as long as the agent stands
/// there with a letter that nothing is about to bring.
#[derive(Default)]
pub(super) struct Unwoken(Option<Standing>);

/// Who brings a letter to an agent that stands idle (tasks.md 3.3).
enum Waker {
    /// The wait that the agent keeps open.
    ItsWait,
    Core,
    Nobody,
}

fn waker(adapter: &Generation) -> Waker {
    let binding = &adapter.binding;
    if managed(adapter) || binding.client == AccountClient::OpenCode2 {
        Waker::Core
    } else if open_wait::wakes(binding.client).is_some()
        && binding.session.verification == AdapterVerification::Verified
    {
        Waker::ItsWait
    } else {
        Waker::Nobody
    }
}

/// Since when the agent stands in no turn.
fn idle_since(process: &Running, adapter: &Generation) -> Option<i64> {
    let binding = &adapter.binding;
    let stands = match binding.session.verification {
        AdapterVerification::Verified => binding.state == AdapterState::WaitingInput,
        // These say nothing before their first turn, so a session that was taken up again without
        // a message stands until somebody writes to it.
        AdapterVerification::Pending => {
            binding.session_mode == AdapterSessionMode::Resume
                && matches!(
                    binding.client,
                    AccountClient::Codex | AccountClient::Antigravity
                )
                && matches!(
                    binding.state,
                    AdapterState::Starting | AdapterState::Unknown
                )
                && !adapter.prompt_passed()
                && process.writer.owner_input().submissions == 0
        }
        _ => false,
    };
    stands
        .then(|| parse_limit_timestamp(&binding.state_since))
        .flatten()
}

fn reads_now(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    task: Option<&str>,
) -> bool {
    if super::key_sign_in::held(store, adapter)
        || keeps_letters(service, store, terminal, process, adapter).is_some()
    {
        // An open wait hands nothing over there either.
        return false;
    }
    service.mail.waits.takes_notice_now(
        &adapter.binding.role_id,
        terminal,
        process.generation,
        task,
    ) || match waker(adapter) {
        // A running turn ends with a Stop that asks for the wait.
        Waker::ItsWait => adapter.binding.state == AdapterState::Running,
        Waker::Core => managed(adapter) || mail_wake::wakes_now(process, adapter),
        Waker::Nobody => false,
    }
}

pub(crate) struct DispatchIdle {
    pub(crate) position: u64,
    pub(crate) binding: AdapterSession,
    pub(crate) last_write: Option<i64>,
}

enum DispatchStanding {
    Mail,
    Blocked,
    Standing(Option<DispatchIdle>),
}

pub(crate) enum DispatchReadiness {
    Mail,
    Unread(TaskUnreadDispatch),
    KeyRefused(TaskUnreadDispatch, Failure),
    Resume(DispatchIdle),
    /// The gate owns the stop. A fresh request queues, but cannot stop or restart this source.
    Removing(DispatchIdle),
}

impl DispatchReadiness {
    pub(crate) fn idle(self) -> Result<Option<DispatchIdle>> {
        match self {
            Self::Resume(idle) => Ok(Some(idle)),
            Self::KeyRefused(_, refusal) => Err(refusal),
            _ => Ok(None),
        }
    }
}

pub(super) fn no_first_turn(adapter: &Generation) -> bool {
    !adapter.prompt_passed()
        && adapter.last_input().is_none()
        && !adapter.began_turn()
        && adapter.turn.end.is_none()
}

fn before_first_turn(process: &Running, adapter: &Generation) -> bool {
    no_first_turn(adapter) && no_dispatch_input(process)
}

fn can_resume(adapter: &Generation) -> bool {
    adapter.binding.session.resumable
        || adapter
            .transcript()
            .is_ok_and(|found| found.is_some_and(|main| adapter.resumes_from(&main)))
}

/// Called after the common dispatch checks, for both the queue and plan removal.
fn first_turn_idle(process: &Running, adapter: &Generation) -> Option<DispatchIdle> {
    let binding = &adapter.binding.session;
    (binding.client == AccountClient::ClaudeCode
        && binding.verification == AdapterVerification::Verified
        && verified_resume_source(adapter).is_some()
        && before_first_turn(process, adapter)
        && can_resume(adapter))
    .then(|| DispatchIdle {
        position: 0,
        binding: binding.clone(),
        last_write: None,
    })
}

fn no_dispatch_input(process: &Running) -> bool {
    process.writer.owner_input().position == 0 && process.writer.resting_since(None)
}

pub(super) fn verified_resume_source(adapter: &Generation) -> Option<&AdapterSession> {
    if adapter.binding.session_mode != AdapterSessionMode::Resume {
        return None;
    }
    let session = &adapter.binding.session;
    adapter.previous.as_ref().filter(|prior| {
        prior.verification == AdapterVerification::Verified
            && prior.client == session.client
            && prior.id.is_some()
            && prior.id == session.id
    })
}

fn pristine_binding(adapter: &Generation) -> Option<&AdapterSession> {
    if adapter.binding.session.verification != AdapterVerification::Pending
        || !no_first_turn(adapter)
    {
        return None;
    }
    verified_resume_source(adapter)
}

pub(super) fn pristine(process: &Running, adapter: &Generation) -> Option<DispatchIdle> {
    let prior = pristine_binding(adapter)?;
    if (idle_since(process, adapter).is_none() && adapter.carried().is_none())
        || !no_dispatch_input(process)
    {
        return None;
    }
    Some(DispatchIdle {
        position: 0,
        binding: prior.clone(),
        last_write: None,
    })
}

/// Codex mail checks the narrower person mark under the writer lock. Terminal reports can
/// advance the dispatch position without a person touching the resumed generation.
pub(super) fn pristine_codex_mail<'a>(
    process: &Running,
    adapter: &'a Generation,
    at: i64,
) -> Option<&'a AdapterSession> {
    if adapter.binding.client != AccountClient::Codex
        || adapter.binding.session.verification != AdapterVerification::Pending
        || !idle_since(process, adapter).is_some_and(|since| at.saturating_sub(since) >= BOUND_MS)
        || adapter.prompt_passed()
        || adapter.began_turn()
        || adapter.turn.end.is_some()
    {
        return None;
    }
    verified_resume_source(adapter)
}

impl Unwoken {
    /// The start of the state in which nothing wakes the agent.
    pub(super) fn idle(&self) -> Option<i64> {
        self.0.as_ref().map(|standing| standing.idle)
    }

    /// One look, and whether it found something new. `deaf`: the role stands without the wait that
    /// it should keep open.
    pub(super) fn look(
        &mut self,
        service: &Service,
        store: &Store,
        (session, process, adapter): (&Session, &Running, &Generation),
        deaf: bool,
        at: i64,
    ) -> bool {
        let before = self.idle();
        let stood = self.0.take();
        self.0 = idle_since(process, adapter).and_then(|idle| {
            let known = stood.filter(|standing| standing.idle == idle);
            let Ok(letters) = mail_wake::letters(service, store, session, process, adapter, &[])
            else {
                return known;
            };
            let Ok(queued) = unread_letters(store, &adapter.binding.role_id) else {
                return known;
            };
            let oldest = queued.first()?;
            let sent = letters
                .iter()
                .filter(|letter| {
                    queued
                        .binary_search_by(|unread| unread.id.cmp(&letter.id))
                        .is_ok()
                })
                .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
                .min()?;
            if matches!(waker(adapter), Waker::Core)
                && waits_for_an_answer(service, store, &session.id, process, adapter)
            {
                return None;
            }
            // The row stays when another letter comes to carry it, and its five minutes begin anew.
            let known = known.map(|standing| {
                if standing.letter == oldest.id {
                    standing
                } else {
                    Standing {
                        row: at,
                        letter: oldest.id.clone(),
                        ..standing
                    }
                }
            });
            let due = || {
                // Where the core itself wakes the agent, it has had the time to.
                let from = match waker(adapter) {
                    Waker::ItsWait => return deaf,
                    Waker::Core if adapter.binding.client == AccountClient::OpenCode2 => {
                        idle.max(sent).max(mail_wake::person_acted(process))
                    }
                    Waker::Core => idle.max(sent),
                    Waker::Nobody => idle,
                };
                at.saturating_sub(from) >= BOUND_MS
            };
            known.or_else(|| {
                due().then_some(Standing {
                    idle,
                    row: at,
                    letter: oldest.id.clone(),
                })
            })
        });
        self.idle() != before
    }
}

impl Manager {
    fn dispatch_stands(
        &self,
        service: &Service,
        store: &Store,
        (session, process): (&Session, &Running),
        adapter: &Generation,
        task: Option<&str>,
    ) -> Result<DispatchStanding> {
        let state = adapter.binding.state;
        if state == AdapterState::Running
            || reads_now(service, store, &session.id, process, adapter, task)
        {
            return Ok(DispatchStanding::Mail);
        }
        if matches!(state, AdapterState::AtLimit | AdapterState::WaitingApproval) {
            return Ok(DispatchStanding::Blocked);
        }
        if idle_since(process, adapter).is_none() {
            return Ok(DispatchStanding::Mail);
        }
        let role = &adapter.binding.role_id;
        if process.ownership_waits()
            || process.writer.line_stands()
            || process.writer.message_queued()
            || self.other_stop_pending(service, session)
            || session.moving().is_some()
            || process.keeps_stop()
            || process.writer.handover_held()
            || service.mail.waits.open_for_role(role)
            || adapter.turn.has_wake_up()
            || store
                .role_waits_for_answer(role)
                .map_err(crate::store::dispatch_journal::at!())?
            || process.work_since(service, adapter, &session.id).is_some()
        {
            return Ok(DispatchStanding::Blocked);
        }
        let first_turn = first_turn_idle(process, adapter);
        if first_turn.is_some()
            && (store
                .running_move(role)
                .map_err(crate::store::dispatch_journal::at!())?
                .is_some()
                || store
                    .unfinished_handover(role)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .is_some())
        {
            return Ok(DispatchStanding::Blocked);
        }
        Ok(DispatchStanding::Standing(first_turn))
    }

    /// The gate has already checked plan membership and holds the lifecycle and store locks.
    pub(super) fn removal_idle(
        &self,
        service: &Service,
        store: &Store,
        session: &Session,
        process: &Running,
        adapter: &Generation,
    ) -> Result<Option<DispatchIdle>> {
        let DispatchStanding::Standing(Some(idle)) =
            self.dispatch_stands(service, store, (session, process), adapter, None)?
        else {
            return Ok(None);
        };
        Ok(store
            .moved_here(&session.id, adapter)
            .map_err(store_failure)?
            .map(|_| idle))
    }

    pub(crate) fn pristine_resume(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        role: &AdapterRole,
    ) -> Result<Option<DispatchIdle>> {
        let Some(session) = self.get(&row.id) else {
            return Ok(None);
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == row.generation)
        else {
            return Ok(None);
        };
        let Some(adapter) = store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
        else {
            return Ok(None);
        };
        if self.about_to_end(service, &session, &process)
            || process.keeps_stop()
            || process.writer.line_stands()
            || process.writer.message_queued()
            || process.writer.handover_held()
            || service.mail.waits.open_for_role(&role.id)
            || adapter.turn.has_wake_up()
            || store
                .role_waits_for_answer(&role.id)
                .map_err(store_failure)?
            || process.work_since(service, &adapter, &row.id).is_some()
        {
            return Ok(None);
        }
        Ok(pristine(&process, &adapter))
    }

    /// Read the wake and idle evidence before a dispatch writes its journal entry.
    pub(crate) fn dispatch_idle(
        &self,
        service: &Service,
        store: &Store,
        principal: &Principal,
        row: &TerminalRecord,
        role: &AdapterRole,
        task: &str,
    ) -> Result<DispatchReadiness> {
        self.dispatch_idle_with_refusal(service, store, principal, (row, role), task, None)
    }

    /// Recheck the source of a queued dispatch whose billing read has already refused it.
    pub(in crate::pty) fn dispatch_idle_with_refusal(
        &self,
        service: &Service,
        store: &Store,
        principal: &Principal,
        (row, role): (&TerminalRecord, &AdapterRole),
        task: &str,
        metered: Option<&str>,
    ) -> Result<DispatchReadiness> {
        let Some(session) = self.get(&row.id) else {
            return Ok(DispatchReadiness::Mail);
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == row.generation)
        else {
            return Ok(DispatchReadiness::Mail);
        };
        let unread = |resume, resume_by_owner, kept| {
            DispatchReadiness::Unread(TaskUnreadDispatch {
                role: role.key.clone(),
                title: role.shown_title().into(),
                resume,
                resume_by_owner,
                kept,
            })
        };
        if process.ownership_waits() {
            return Ok(unread(false, false, None));
        }
        let Some(adapter) = store
            .claude_generation(&row.id, row.generation)
            .map_err(crate::store::dispatch_journal::at!())?
        else {
            return Ok(DispatchReadiness::Mail);
        };
        if super::key_sign_in::held(store, &adapter) {
            return Ok(DispatchReadiness::Unread(TaskUnreadDispatch {
                role: role.key.clone(),
                title: role.shown_title().into(),
                resume: false,
                resume_by_owner: false,
                kept: Some(TaskMailKept::KeySignIn),
            }));
        }
        if adapter.binding.state == AdapterState::Running {
            return Ok(DispatchReadiness::Mail);
        }
        let kept = brought_back::kept(service, store, &row.id, &process, &adapter);
        let unread = |resume, resume_by_owner| TaskUnreadDispatch {
            role: role.key.clone(),
            title: role.shown_title().into(),
            resume,
            resume_by_owner,
            kept,
        };
        // In a dialogue a task is a letter like any other. A person's own task puts the agent to work.
        let person = matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone);
        if kept.is_some() && managed(&adapter) && !person {
            return Ok(DispatchReadiness::Unread(unread(false, false)));
        }
        let first_turn = match self.dispatch_stands(
            service,
            store,
            (&session, &process),
            &adapter,
            Some(task),
        )? {
            DispatchStanding::Mail => return Ok(DispatchReadiness::Mail),
            DispatchStanding::Blocked => {
                return Ok(DispatchReadiness::Unread(unread(false, false)));
            }
            DispatchStanding::Standing(first_turn) => first_turn,
        };
        let position = process.writer.owner_input().position;
        let binding = &adapter.binding.session;
        if let Some(refusal) = Self::dispatch_key_refusal(service, store, row, binding)? {
            return Ok(DispatchReadiness::KeyRefused(unread(false, false), refusal));
        }
        let allowed = self.idle_dispatch_account_allowed(
            service,
            store,
            principal,
            (row, role),
            binding,
            metered,
        )?;
        let pending = process
            .gate_pending
            .load(std::sync::atomic::Ordering::Acquire);
        if let Some(idle) = first_turn {
            if let Some(moved) = store
                .moved_here(&row.id, &adapter)
                .map_err(crate::store::dispatch_journal::at!())?
                && let Some(plan) =
                    crate::pty::lifecycle::managed_plan::read(store, &role.project_id)?
                && store
                    .outside_plan(&plan.plan, &role.id, &moved.to_account_id)
                    .map_err(crate::store::dispatch_journal::at!())?
            {
                return Ok(DispatchReadiness::Removing(idle));
            }
            if allowed && !pending {
                return Ok(DispatchReadiness::Resume(idle));
            }
        }
        if !allowed || pending {
            return Ok(DispatchReadiness::Unread(unread(false, false)));
        }
        if binding.client == AccountClient::ClaudeCode
            && binding.verification == AdapterVerification::Verified
        {
            // The adapter can confirm idle before the usage pass marks its transcript resumable.
            if let rest::Rest::Ready { last_write, .. } = self.role_rest(&row.id, &adapter)
                && can_resume(&adapter)
            {
                return Ok(DispatchReadiness::Resume(DispatchIdle {
                    position,
                    binding: binding.clone(),
                    last_write,
                }));
            }
        }
        if let Some(idle) = pristine(&process, &adapter) {
            return Ok(DispatchReadiness::Resume(idle));
        }
        let resumable = binding.verification == AdapterVerification::Verified
            && binding.resumable
            && binding.client != AccountClient::OpenCode2;
        let can_resume = resumable
            && grants::check_role_mutation(store, principal, "agent.relaunch", &role.id).is_ok();
        Ok(DispatchReadiness::Unread(unread(
            can_resume,
            resumable && !can_resume,
        )))
    }

    /// What keeps the letters from this role's agent.
    pub(crate) fn letter_kept(
        &self,
        service: &Service,
        store: &Store,
        role: &str,
    ) -> Option<TaskMailKept> {
        match self.letter_way(service, store, role) {
            LetterWay::Kept(kept) => Some(kept),
            LetterWay::Open | LetterWay::Asks => None,
        }
    }

    /// Whether the letters of this role's agent wait. A turn that runs can still read them, and where
    /// nothing would bring them by itself nobody asks who pays.
    pub(crate) fn letter_way(&self, service: &Service, store: &Store, role: &str) -> LetterWay {
        self.way_now(service, store, role)
            .unwrap_or(LetterWay::Open)
    }

    fn way_now(&self, service: &Service, store: &Store, role: &str) -> Option<LetterWay> {
        let (terminal, generation) = store.live_generation(role).ok().flatten()?;
        let process = self.get(&terminal)?.running()?;
        if process.generation != generation {
            return None;
        }
        let adapter = store.claude_generation(&terminal, generation).ok()??;
        if super::key_sign_in::held(store, &adapter) {
            return Some(LetterWay::Kept(TaskMailKept::KeySignIn));
        }
        if self.turn_runs(store, (&terminal, generation)) {
            return None;
        }
        if let Some(kept) = brought_back::kept(service, store, &terminal, &process, &adapter) {
            return Some(LetterWay::Kept(kept));
        }
        let waits = &service.mail.waits;
        let begins = match process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
        {
            Some(runtime) => runtime.stands(),
            None => waits.takes_mail_now(role, &terminal, generation),
        };
        begins.then(|| brought_back::asks_first(service, store, &terminal, &process, &adapter))
    }

    /// How a letter written now reaches this role's agent (control.md 5.2). Asked before the
    /// letter stands in the mailbox, since an open wait takes it at once.
    pub(crate) fn letter_reader(
        &self,
        service: &Service,
        store: &Store,
        role: &str,
    ) -> ControlApprovalLetter {
        use ControlApprovalLetter as Reader;
        let running =
            store
                .live_generation(role)
                .ok()
                .flatten()
                .and_then(|(terminal, generation)| {
                    let process = self.get(&terminal)?.running()?;
                    (process.generation == generation).then_some((terminal, process))
                });
        let Some((terminal, process)) = running else {
            return Reader::Stopped;
        };
        let Ok(Some(adapter)) = store.claude_generation(&terminal, process.generation) else {
            return Reader::Unwoken;
        };
        let state = adapter.binding.state;
        if matches!(state, AdapterState::WaitingApproval | AdapterState::AtLimit) {
            return Reader::Later;
        }
        if reads_now(service, store, &terminal, &process, &adapter, None) {
            Reader::Woken
        } else {
            Reader::Unwoken
        }
    }

    /// Tell the resolved recipient, or return whether to tell the person. Both share the
    /// five-minute wait and remember which letters they have told.
    pub(crate) fn tells_unread(
        &self,
        service: &Service,
        store: &mut Store,
        (terminal, adapter): (&str, &Generation),
        reading: &Reading,
        recipient: UnreadRecipient,
        at: i64,
    ) -> bool {
        let generation = adapter.generation;
        let row = self
            .get(terminal)
            .and_then(|session| session.running())
            .filter(|process| process.generation == generation)
            .and_then(|process| {
                let open_wait = process.open_wait.lock().expect("open wait poisoned");
                open_wait.unwoken.0.as_ref().map(|standing| standing.row)
            });
        if row.is_none_or(|row| at.saturating_sub(row) < NOTICE_MS) {
            return false;
        }
        let role = &adapter.binding.role_id;
        let queued = &reading.queued;
        let Some(letter) = queued.first() else {
            return false;
        };
        let for_person = matches!(recipient, UnreadRecipient::Owner);
        let prior = adapter
            .turn
            .told_unread
            .as_ref()
            .filter(|told| told.letter == letter.id);
        if prior.is_some_and(|told| !for_person || !told.role_mail) {
            return false;
        }
        let sent = queued
            .iter()
            .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
            .min()
            .unwrap_or_default();
        let Ok(known) = told_letters(store, role, sent, !for_person) else {
            return false;
        };
        let news = queued
            .iter()
            .any(|letter| !known.contains(&letter.id) && (!for_person || !went_up(letter)));
        if !news {
            return false;
        }
        let notice = match recipient {
            UnreadRecipient::Owner => None,
            UnreadRecipient::RoleMail { to, work } => {
                let Ok(Some((_, title, _))) = store.mail_role(role) else {
                    return false;
                };
                let notice =
                    mail::unread_notice(to.clone(), work, &title, letter, queued.len(), at);
                Some((to, notice))
            }
        };
        let mut adapter = adapter.clone();
        adapter.turn.told_unread = Some(ToldUnread {
            letter: letter.id.clone(),
            generation: prior.map_or(generation, |told| told.generation),
            since: parse_limit_timestamp(&reading.wait.since).unwrap_or(at),
            role_mail: !for_person,
        });
        let letters = queued.iter().map(|letter| letter.id.clone());
        if let Some((to, notice)) = notice {
            adapter
                .turn
                .told_roles
                .extend(letters.map(|letter| (letter, to.clone())));
            match store.save_claude_with_unread_notice(terminal, &adapter, &notice) {
                Ok(()) => mail::flush(service, store),
                Err(_) => service.trace("mail.unread_notice_failed"),
            }
            return false;
        }
        adapter.turn.told_letters.extend(letters);
        store.save_claude(terminal, &adapter).is_ok()
    }
}

#[cfg(test)]
impl Manager {
    /// As if the row had stood for this much longer.
    pub(crate) fn test_unread_later(&self, terminal: &str, by: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        let mut open_wait = process.open_wait.lock().unwrap();
        open_wait.unwoken.0.as_mut().unwrap().row -= by;
    }
}
