//! A letter that lies unread beside an idle agent which nothing wakes for it: the wait `unread`
//! (docs/contracts/waiting.md 2). The rule itself is in `agents/waits.rs`; here is what only the
//! running process knows of it, and when its notice is due.

use super::{Manager, Running, Session, mail_wake, open_wait::managed};
use crate::{
    agents::{
        open_wait,
        turn_end::ToldUnread,
        waits::{told_letters, unread_letters},
    },
    claude::Generation,
    store::Store,
    supervisor::Service,
    tasks::mail::{self, UnreadRecipient},
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AccountClient, AdapterSessionMode, AdapterState, AdapterVerification},
        control::ControlApprovalLetter,
        tasks::{TaskMail, TaskRaisedTo},
        terminals::Waits,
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
        let woken = match waker(&adapter) {
            // A running turn ends with a `Stop`, which asks for the wait.
            Waker::ItsWait => {
                state == AdapterState::Running
                    || service
                        .mail
                        .waits
                        .takes_mail_now(role, &terminal, process.generation)
            }
            Waker::Core => managed(&adapter) || mail_wake::wakes_now(&process, &adapter),
            Waker::Nobody => false,
        };
        if woken {
            Reader::Woken
        } else {
            Reader::Unwoken
        }
    }

    /// Tell the dispatcher of a worker or reviewer, or return whether to tell the person. Both
    /// share the five-minute wait and remember which letters they have told.
    pub(crate) fn tells_unread(
        &self,
        service: &Service,
        store: &mut Store,
        terminal: &str,
        generation: u64,
        wait: &Waits,
        at: i64,
    ) -> bool {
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
        let Ok(Some(mut adapter)) = store.claude_generation(terminal, generation) else {
            return false;
        };
        let role = adapter.binding.role_id.clone();
        let Ok(queued) = unread_letters(store, &role) else {
            return false;
        };
        let Some(letter) = queued.first() else {
            return false;
        };
        let sent = queued
            .iter()
            .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
            .min()
            .unwrap_or_default();
        let Ok(recipient) = mail::unread_recipient(store, &role, at) else {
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
        let Ok(known) = told_letters(store, &role, sent, !for_person) else {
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
                let Ok(Some(reader)) = store.role(&role) else {
                    return false;
                };
                let notice =
                    mail::unread_notice(to.clone(), work, &reader.title, letter, queued.len(), at);
                Some((to, notice))
            }
        };
        adapter.turn.told_unread = Some(ToldUnread {
            letter: letter.id.clone(),
            generation: prior.map_or(generation, |told| told.generation),
            since: parse_limit_timestamp(&wait.since).unwrap_or(at),
            role_mail: !for_person,
        });
        let letters = queued.into_iter().map(|letter| letter.id);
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
