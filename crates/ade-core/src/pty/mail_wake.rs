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

use uuid::Uuid;

use super::{Running, Session, brought_back::keeps_letters, open_wait::still_hears};
use crate::{
    agents::{
        continuation::Choice,
        open_wait::{hears_mail, read_mail},
        opencode::{
            monitor::Monitor,
            server::{Notice, runtime},
        },
        turn_end::TurnOutcome,
    },
    claude::Generation,
    store::{Store, StoreError},
    supervisor::Service,
    wire::{
        agents::{AccountClient, AdapterSessionMode, AdapterState},
        tasks::TaskMail,
    },
};

/// How long the person has done nothing here before a letter wakes the agent. After a "no" they
/// often type at once what to do instead, and that goes first.
const QUIET_MS: i64 = 10_000;
/// Until the next try at a server that had work or a question open.
pub(super) const LOOK_AGAIN_MS: i64 = 5_000;
/// Until the one repeat of a call that failed or got no answer.
const REPEAT_MS: i64 = 60_000;
/// What the person sees in the client.
const SHOWN: &str = "adehq: unread mail";

#[derive(Default)]
pub(super) struct MailWake {
    /// When the person last answered a request of the agent on ADE's page, or refused one.
    answered: AtomicI64,
    /// When the core last found the tab waiting for the person. That can be after their answer,
    /// since the state follows the server's word of it.
    waited: AtomicI64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The agent has worked in this generation, or asked something.
    worked: bool,
    /// When the person's "no" ended the last turn, if that is how it ended.
    refused: Option<i64>,
    /// When the server last took an answer of the person's.
    replied: Option<i64>,
    /// The letters that need no other line in this generation.
    told: Vec<String>,
    /// The line whose first call failed. It may have arrived, so it goes again as it was.
    failed: Option<Line>,
    not_before: i64,
    call: Option<Call>,
}

/// One line to the agent, and the letters that it told of.
struct Line {
    notice: Notice,
    letters: Vec<String>,
}

struct Call {
    line: Line,
    repeated: bool,
    answer: mpsc::Receiver<io::Result<bool>>,
}

impl MailWake {
    /// The person did something for this agent that is no key in its tab: they answered a request,
    /// from whatever place.
    pub(super) fn person_answered(&self, at: i64) {
        self.answered.fetch_max(at, Ordering::AcqRel);
    }
}

/// What the person did for this agent, each at the time it happened: a key in the tab, an answer on
/// ADE's page, a refusal.
pub(super) fn person_did(process: &Running) -> i64 {
    let answered = process.mail_wake.answered.load(Ordering::Acquire);
    answered.max(process.writer.typed().unwrap_or_default())
}

/// The one clock of the person's last action: what they did, or a request that still waited for
/// them, so that an answer by a click in the client's window starts it too.
pub(super) fn person_acted(process: &Running) -> i64 {
    person_did(process).max(process.mail_wake.waited.load(Ordering::Acquire))
}

/// Whether the person leaves the agent alone now. An unsent line in the tab does not count: the
/// notice leaves it as it is.
pub(super) fn person_is_quiet(process: &Running, at: i64) -> bool {
    at.saturating_sub(person_acted(process)) >= QUIET_MS
}

/// Whether a letter may go to an agent whose turn was cut off. A "no" answers one request, so it
/// may; Escape in a running turn stops the agent.
fn cut_by_a_refusal(state: &State) -> bool {
    state.refused.is_some()
}

/// An id as OpenCode makes its own. They rise with the time, and 2.4.1 goes by that where the
/// person takes a message back.
fn message_id(at: i64) -> String {
    let time = ((at << 12) | 1) & 0xffff_ffff_ffff;
    let random = Uuid::now_v7().simple().to_string();
    format!("msg_{time:012x}{}", &random[18..])
}

/// Whether the agent only waits for its next message. After an error it does not: a turn that ran
/// into the account's limit ends in one too, and OpenCode does not tell them apart.
fn stands(adapter: &Generation, state: &State) -> bool {
    if adapter.binding.state != AdapterState::WaitingInput {
        return false;
    }
    match &adapter.turn.end {
        Some(end) => match end.outcome {
            TurnOutcome::Done => true,
            TurnOutcome::Interrupted => cut_by_a_refusal(state),
            _ => false,
        },
        // Taken up again without a message, as after a restart of the core. The launch has
        // checked the session.
        None => {
            !state.worked
                && !adapter.prompt_passed()
                && adapter.binding.session_mode == AdapterSessionMode::Resume
        }
    }
}

/// When the last turn ended, if the agent stands after it, for the stop after its hand-in. That
/// goes by what the wake goes by (`stands`), and takes a failed turn too: the wake leaves one out
/// because it would start a turn, maybe at a limit, and a stop starts none.
pub(super) fn stood_since(process: &Running, adapter: &Generation) -> Option<i64> {
    let end = adapter.turn.end.as_ref()?;
    let state = process.mail_wake.state.lock().expect("mail wake poisoned");
    let failed =
        adapter.binding.state == AdapterState::WaitingInput && end.outcome == TurnOutcome::Failed;
    (failed || stands(adapter, &state)).then_some(end.at)
}

/// Whether a request of the agent went without its answer at `since` or later: the person may have
/// given it then.
pub(super) fn answer_lost(process: &Running, since: i64) -> bool {
    let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
    let lost = monitor.as_ref().and_then(Monitor::lost_answer);
    lost.is_some_and(|at| at >= since)
}

/// Asks the tab's server whether the agent's session only waits, as a line asks right before it
/// goes. The answer comes later, since the server can take seconds and the caller holds the store.
/// Without the thread the asking fails.
pub(super) fn ask_stands(
    process: &Running,
    adapter: &Generation,
) -> Option<mpsc::Receiver<io::Result<bool>>> {
    let target = adapter.binding.session.id.clone()?;
    let endpoint = {
        let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        monitor.as_ref()?.endpoint.clone()
    };
    let (tell, answer) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("opencode-stands".into())
        .spawn(move || {
            let answer = runtime().and_then(|runtime| runtime.block_on(endpoint.stands(&target)));
            let _ = tell.send(answer);
        });
    Some(answer)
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
            Ok(true) => self.told.extend(call.line.letters),
            Ok(false) => {
                self.not_before = at + LOOK_AGAIN_MS;
                self.failed = call.repeated.then_some(call.line);
            }
            Err(_) => {
                service.trace("mail_wake.failed");
                if call.repeated {
                    self.told.extend(call.line.letters);
                } else {
                    self.failed = Some(call.line);
                    self.not_before = at + REPEAT_MS;
                }
            }
        }
        true
    }
}

/// Whether the core's line reaches this agent: it runs a turn, or it only waits for its next
/// message.
pub(super) fn wakes_now(process: &Running, adapter: &Generation) -> bool {
    let state = process.mail_wake.state.lock().expect("mail wake poisoned");
    adapter.binding.state == AdapterState::Running || stands(adapter, &state)
}

/// The role's unread letters, when the agent was not told of all of them and nothing else is about
/// to bring them.
pub(super) fn letters(
    service: &Service,
    store: &Store,
    session: &Session,
    process: &Running,
    adapter: &Generation,
    told: &[String],
) -> Result<Vec<TaskMail>, StoreError> {
    let role = &adapter.binding.role_id;
    let queued = store.role_queued_mail(role)?;
    // First, since an agent can leave a letter unread for hours.
    if queued.iter().all(|letter| told.contains(&letter.id))
        || store.person_stop(role)?.is_some()
        || service.pty.about_to_end(service, session, process)
        || process.keeps_stop()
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
    Ok(queued)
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
    state.worked |= matches!(
        current,
        AdapterState::Running | AdapterState::WaitingApproval
    );
    let (refused, replied) = {
        let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        let monitor = monitor.as_ref();
        (
            monitor.and_then(Monitor::cut_by_a_refusal),
            monitor.and_then(Monitor::replied),
        )
    };
    if state.replied != replied {
        state.replied = replied;
        if let Some(at) = replied {
            process.mail_wake.person_answered(at);
        }
    }
    if state.refused != refused {
        state.refused = refused;
        if let Some(at) = refused {
            process.mail_wake.person_answered(at);
        }
    }
    if current == AdapterState::WaitingApproval {
        // It ends with the person's answer, so the clock starts there, also after an answer in the
        // client's own window.
        process.mail_wake.waited.fetch_max(at, Ordering::AcqRel);
    }
    if !state.settle(service, at)
        || at < state.not_before
        || !stands(adapter, &state)
        || !person_is_quiet(process, at)
    {
        return;
    }
    let Ok(letters) = letters(service, store, session, process, adapter, &state.told) else {
        service.trace("mail_wake.failed");
        return;
    };
    if letters.is_empty() {
        return;
    }
    if keeps_letters(service, store, &session.id, process, adapter).is_some() {
        state.not_before = at + LOOK_AGAIN_MS;
        return;
    }
    let letters: Vec<_> = letters.into_iter().map(|letter| letter.id).collect();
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
    // A letter that came since the failed call gets a line of its own after this one.
    let failed = state.failed.take();
    let failed = failed.filter(|line| line.letters.iter().any(|id| letters.contains(id)));
    let repeated = failed.is_some();
    let line = failed.unwrap_or_else(|| Line {
        notice: Notice {
            id: message_id(at),
            text: format!("adehq: {}", read_mail(letters.len() as u64)),
            shown: SHOWN,
        },
        letters,
    });
    let notice = line.notice.clone();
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
        line,
        repeated,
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
        process.mail_wake.waited.fetch_sub(by, Ordering::AcqRel);
        process.mail_wake.state.lock().unwrap().not_before -= by;
    }
}
