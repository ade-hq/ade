//! What wakes an idle agent on OpenCode for its mail (docs/contracts/tasks.md 3.3): one line that
//! the core gives the tab's own server. Nothing is typed into the terminal.

use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
};

use super::{Running, Session, open_wait::still_hears};
use crate::{
    agents::{
        continuation::Choice,
        open_wait::{hears_mail, read_mail},
        opencode::server::{Notice, runtime},
        turn_end::TurnOutcome,
    },
    claude::Generation,
    store::{Store, StoreError},
    supervisor::Service,
    wire::agents::{AccountClient, AdapterSessionMode, AdapterState},
};

/// How long the person has done nothing here before a letter wakes the agent. After a "no" they
/// often type at once what to do instead, and that goes first.
const QUIET_MS: i64 = 10_000;
/// Until the next try at a server that had work or a question open.
const LOOK_AGAIN_MS: i64 = 5_000;
/// Until the one repeat of a call that failed or got no answer.
const REPEAT_MS: i64 = 60_000;
/// What the person sees in the client.
const SHOWN: &str = "adehq: unread mail";

#[derive(Default)]
pub(super) struct MailWake {
    /// When the person last answered a request of the agent.
    answered: AtomicI64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What the agent did last before it stood, at work or waiting for the person. `None`: nothing
    /// yet in this generation.
    before: Option<AdapterState>,
    /// The letters that need no other notice in this generation.
    told: Vec<String>,
    /// The notice whose first call failed.
    failed: Option<String>,
    not_before: i64,
    call: Option<Call>,
}

struct Call {
    notice: String,
    letters: Vec<String>,
    answer: mpsc::Receiver<io::Result<bool>>,
}

impl MailWake {
    /// The person did something for this agent that is no key in its tab: they answered a request,
    /// from whatever place.
    pub(super) fn person_answered(&self, at: i64) {
        self.answered.fetch_max(at, Ordering::AcqRel);
    }
}

/// The one clock of the person's last action: a key in the tab, or an answer.
fn person_acted(process: &Running) -> i64 {
    let answered = process.mail_wake.answered.load(Ordering::Acquire);
    answered.max(process.writer.typed().unwrap_or_default())
}

/// Whether the person leaves the agent alone now. An unsent line in the tab does not count: the
/// notice leaves it as it is.
fn person_is_quiet(process: &Running, at: i64) -> bool {
    at.saturating_sub(person_acted(process)) >= QUIET_MS
}

/// Whether a letter may go to an agent whose turn was cut off. A "no" answers one request, so it
/// may; Escape in a running turn stops the agent.
fn cut_by_a_refusal(before: Option<AdapterState>) -> bool {
    before == Some(AdapterState::WaitingApproval)
}

/// Whether the agent only waits for its next message. After an error it does not: a turn that ran
/// into the account's limit ends in one too, and OpenCode does not tell them apart.
fn stands(adapter: &Generation, before: Option<AdapterState>) -> bool {
    if adapter.binding.state != AdapterState::WaitingInput {
        return false;
    }
    match &adapter.turn.end {
        Some(end) => match end.outcome {
            TurnOutcome::Done => true,
            TurnOutcome::Interrupted => cut_by_a_refusal(before),
            _ => false,
        },
        // Taken up again without a message, as after a restart of the core. The launch has
        // checked the session.
        None => {
            before.is_none()
                && !adapter.prompt_passed()
                && adapter.binding.session_mode == AdapterSessionMode::Resume
        }
    }
}

impl State {
    /// Takes in how the last call went. `false`: it still runs.
    fn settle(&mut self, service: &Service, at: i64) -> bool {
        let Some(call) = self.call.take() else {
            return true;
        };
        let answer = match call.answer.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => {
                self.call = Some(call);
                return false;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
        };
        match answer {
            Ok(true) => self.told.extend(call.letters),
            Ok(false) => self.not_before = at + LOOK_AGAIN_MS,
            Err(_) => {
                service.trace("mail_wake.failed");
                if self.failed.as_ref() == Some(&call.notice) {
                    self.told.extend(call.letters);
                } else {
                    self.failed = Some(call.notice);
                    self.not_before = at + REPEAT_MS;
                }
            }
        }
        true
    }
}

/// The role's unread letters, the oldest first, when nothing else is about to bring them.
fn letters(
    service: &Service,
    store: &Store,
    session: &Session,
    process: &Running,
    adapter: &Generation,
) -> Result<Vec<String>, StoreError> {
    let role = &adapter.binding.role_id;
    let queued = store.role_queued_mail(role)?;
    if queued.is_empty()
        || service.pty.about_to_end(service, session, process)
        || process.writer.handover_held()
        || !adapter.profile.current()
        || store.unfinished_handover(role)?.is_some()
        || service
            .mail
            .waits
            .takes_mail_now(role, &session.id, process.generation)
        || adapter.continuation == Some(Choice::AfterProof)
            && service.recovery.holds_mail(store, role, process.generation)
        || !still_hears(store, adapter, &session.id, |role| {
            role.control
                .as_ref()
                .is_some_and(|control| hears_mail(control.set))
        })
    {
        return Ok(Vec::new());
    }
    let mut letters: Vec<_> = queued.into_iter().map(|letter| letter.id).collect();
    letters.sort();
    Ok(letters)
}

/// One look at the tab, after its adapter was brought up to date.
pub(super) fn tick(
    service: &Service,
    store: &Store,
    session: &Session,
    process: &Running,
    adapter: &Generation,
    at: i64,
) {
    if adapter.binding.client != AccountClient::OpenCode2 {
        return;
    }
    let mut state = process.mail_wake.state.lock().expect("mail wake poisoned");
    let current = adapter.binding.state;
    if matches!(
        current,
        AdapterState::Running | AdapterState::WaitingApproval
    ) {
        state.before = Some(current);
    }
    if current == AdapterState::WaitingApproval {
        // It ends with the person's answer, so the clock starts there, also after an answer in the
        // client's own window.
        process.mail_wake.person_answered(at);
    }
    if !state.settle(service, at)
        || at < state.not_before
        || !stands(adapter, state.before)
        || !person_is_quiet(process, at)
    {
        return;
    }
    let Ok(letters) = letters(service, store, session, process, adapter) else {
        service.trace("mail_wake.failed");
        return;
    };
    let Some(oldest) = letters.iter().find(|id| !state.told.contains(id)) else {
        return;
    };
    let Some(target) = adapter.binding.session.id.clone() else {
        return;
    };
    let endpoint = {
        let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        monitor.as_ref().map(|monitor| monitor.endpoint.clone())
    };
    let Some(endpoint) = endpoint else {
        return;
    };
    // The next generation can go on with this session, and there the id has to be a new one.
    let id = format!("msg_{}g{}", oldest.replace('-', ""), process.generation);
    let notice = Notice {
        id: id.clone(),
        text: format!("adehq: {}", read_mail(letters.len() as u64)),
        shown: SHOWN,
    };
    let (tell, answer) = mpsc::channel();
    // The server can take seconds, and the caller holds the store. Without the thread the call
    // counts as failed.
    let _ = std::thread::Builder::new()
        .name("opencode-mail-wake".into())
        .spawn(move || {
            let answer =
                runtime().and_then(|runtime| runtime.block_on(endpoint.notify(&target, &notice)));
            let _ = tell.send(answer);
        });
    state.call = Some(Call {
        notice: id,
        letters,
        answer,
    });
}

#[cfg(test)]
impl super::Manager {
    /// The one call that an answer from the page or the phone makes.
    pub(crate) fn test_person_answered(&self, terminal: &str, at: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.mail_wake.person_answered(at);
    }

    pub(crate) fn test_ceiling(&self, terminal: &str, reached: bool) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.gate_pending.store(reached, Ordering::Release);
    }

    /// As if this much time had passed since the person's last action and the last call.
    pub(crate) fn test_mail_wake_later(&self, terminal: &str, by: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.writer.age_typing(by);
        process.mail_wake.answered.fetch_sub(by, Ordering::AcqRel);
        process.mail_wake.state.lock().unwrap().not_before -= by;
    }
}
