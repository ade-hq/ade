//! A letter that lies unread beside an idle agent which nothing wakes for it: the wait `unread`
//! (docs/contracts/waiting.md 2). The rule itself is in `agents/waits.rs`; here is what only the
//! running process knows of it, and when its notice is due.

use super::{
    Manager, Result, Running, Session, mail_wake, open_wait::managed, rest, store_failure,
};
use crate::{
    agents::{
        open_wait,
        turn_end::ToldUnread,
        waits::{oldest_unread, told_letters},
    },
    claude::Generation,
    ipc::control::grants,
    store::{Store, TerminalRecord},
    supervisor::Service,
    wire::{
        accounts::{MoveState, parse_limit_timestamp},
        agents::{
            AccountClient, AdapterRole, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        },
        common::Principal,
        control::ControlApprovalLetter,
        tasks::{TaskMail, TaskRaisedTo, TaskUnreadDispatch},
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

fn reads_now(
    service: &Service,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    task: Option<&str>,
) -> bool {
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

pub(crate) enum DispatchReadiness {
    Mail,
    Unread(TaskUnreadDispatch),
    Resume(DispatchIdle),
}

impl DispatchReadiness {
    pub(crate) fn idle(self) -> Option<DispatchIdle> {
        match self {
            Self::Resume(idle) => Some(idle),
            _ => None,
        }
    }
}

fn before_first_turn(process: &Running, adapter: &Generation) -> bool {
    !adapter.prompt_passed()
        && adapter.last_input().is_none()
        && !adapter.began_turn()
        && adapter.turn.end.is_none()
        && process.writer.owner_input().position == 0
        && process.writer.resting_since(None)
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

fn pristine(process: &Running, adapter: &Generation) -> Option<DispatchIdle> {
    if adapter.binding.session.verification != AdapterVerification::Pending
        || (idle_since(process, adapter).is_none() && adapter.carried().is_none())
        || !before_first_turn(process, adapter)
    {
        return None;
    }
    let prior = verified_resume_source(adapter)?;
    Some(DispatchIdle {
        position: 0,
        binding: prior.clone(),
        last_write: None,
    })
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
            let sent = letters
                .iter()
                .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
                .min()?;
            let Ok(Some(oldest)) = oldest_unread(store, &adapter.binding.role_id) else {
                return known;
            };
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
                    letter: oldest.id,
                })
            })
        });
        self.idle() != before
    }
}

impl Manager {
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
        let Some(session) = self.get(&row.id) else {
            return Ok(DispatchReadiness::Mail);
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == row.generation)
        else {
            return Ok(DispatchReadiness::Mail);
        };
        let Some(adapter) = store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
        else {
            return Ok(DispatchReadiness::Mail);
        };
        let state = adapter.binding.state;
        if state == AdapterState::Running
            || reads_now(service, &row.id, &process, &adapter, Some(task))
        {
            return Ok(DispatchReadiness::Mail);
        }
        let unread = |resume, resume_by_owner| {
            DispatchReadiness::Unread(TaskUnreadDispatch {
                role: role.key.clone(),
                title: role.title.clone(),
                resume,
                resume_by_owner,
            })
        };
        if matches!(state, AdapterState::AtLimit | AdapterState::WaitingApproval) {
            return Ok(unread(false, false));
        }
        if idle_since(&process, &adapter).is_none() {
            return Ok(DispatchReadiness::Mail);
        }
        if process.writer.line_stands()
            || process.writer.message_queued()
            || self.about_to_end(service, &session, &process)
            || process.keeps_stop()
            || process.writer.handover_held()
            || service.mail.waits.open_for_role(&role.id)
            || adapter.turn.has_wake_up()
            || store
                .role_waits_for_answer(&role.id)
                .map_err(store_failure)?
            || process.work_since(service, &adapter, &row.id).is_some()
        {
            return Ok(unread(false, false));
        }
        let position = process.writer.owner_input().position;
        let binding = &adapter.binding.session;
        if !self.idle_dispatch_account_allowed(store, row, role, binding)? {
            return Ok(unread(false, false));
        }
        if binding.client == AccountClient::ClaudeCode
            && binding.verification == AdapterVerification::Verified
        {
            let rest = match self.role_rest(&row.id, &adapter) {
                rest::Rest::Ready { last_write, .. } => Some(last_write),
                // A bare explicit resume may report nothing more before its first turn.
                // A generation moved by the core needs its own report of idle.
                _ if verified_resume_source(&adapter).is_some()
                    && before_first_turn(&process, &adapter)
                    && session.moving().is_none()
                    && !store
                        .latest_account_move(&row.id)
                        .map_err(store_failure)?
                        .is_some_and(|moved| {
                            moved.op_id.is_none()
                                && moved.state == MoveState::Done
                                && moved.generation + 1 == row.generation
                        }) =>
                {
                    Some(None)
                }
                _ => None,
            };
            // The adapter can confirm idle before the usage pass marks its transcript resumable.
            if let Some(last_write) = rest
                && (binding.resumable
                    || adapter
                        .transcript()
                        .is_ok_and(|found| found.is_some_and(|main| adapter.resumes_from(&main))))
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
        Ok(unread(can_resume, resumable && !can_resume))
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
        if reads_now(service, &terminal, &process, &adapter, None) {
            Reader::Woken
        } else {
            Reader::Unwoken
        }
    }

    /// Whether the person is to be told of this wait now: five minutes after its row, and once. It
    /// is noted with the stored turn first, so nobody is told again after a restart. Not at all while
    /// each unread letter has gone up to the person already or they were told of it this way: that
    /// was the same matter.
    pub(crate) fn tells_unread(
        &self,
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
        let Ok(Some(letter)) = oldest_unread(store, &role) else {
            return false;
        };
        let told = adapter.turn.told_unread.as_ref();
        if told.is_some_and(|told| told.letter == letter.id) {
            return false;
        }
        let Ok(queued) = store.role_queued_mail(&role) else {
            return false;
        };
        let sent = queued
            .iter()
            .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
            .min()
            .unwrap_or_default();
        let Ok(known) = told_letters(store, &role, sent) else {
            return false;
        };
        let news = queued
            .iter()
            .any(|letter| !went_up(letter) && !known.contains(&letter.id));
        if !news {
            return false;
        }
        adapter.turn.told_unread = Some(ToldUnread {
            letter: letter.id,
            generation,
            since: parse_limit_timestamp(&wait.since).unwrap_or(at),
        });
        // The notice says that the agent does not read, so it tells of all that lies there.
        adapter
            .turn
            .told_letters
            .extend(queued.into_iter().map(|letter| letter.id));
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
