//! The turns of one connection's requests.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use tokio::{sync::mpsc, task::JoinSet, time::Instant};

use super::{control::callers::Binding, dispatch::Call, service_failure};
use crate::{events::ConnectionId, supervisor::Service, wire::common::Principal};

/// The pause between two tries of a request that another program's lock on the store refused.
const HELD_STORE_PAUSE: Duration = Duration::from_millis(150);
/// How long a press waits for the end of the try before it. The store mostly refuses well within
/// this time, so a try that takes longer has got past it. The end of an agent is waited for whole.
const HEAD_START: Duration = Duration::from_secs(1);
/// How long a word to an agent waits for the end of a press that is waited for whole. A stop ends
/// within the default grace and the bounds of the platform, about twelve seconds with a private
/// server, once it has its turn. That turn can be minutes away, behind a restart that waits for its
/// agent to rest.
pub(super) const WORD_WAIT: Duration = Duration::from_secs(15);

/// Whom a request waits for before it begins.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    /// The requests of this kind that the connection sent before it.
    InOrder,
    /// The switches of the same object that were sent before it.
    Switch,
    /// Nobody: it can wait for a repository or a program.
    Beside,
}

/// A press that has not ended.
struct Open {
    request: u32,
    object: String,
    received_at: Instant,
    ends_an_agent: bool,
}

/// What waits for its turn in the order the connection sent it.
enum Waiting {
    Request(Call),
    /// Which agent it is for has not been looked up.
    Word(Call),
}

/// The presses on one object that keep their order: its switches always, a word to an agent behind
/// a press on it, and all of them behind one that a held store refused.
struct Row {
    /// How requests name the object: an agent by its role or by its terminal.
    names: Vec<String>,
    refused: bool,
    /// The request that runs now.
    first: Option<u32>,
    behind: VecDeque<Call>,
    /// When the next one begins, unless `first` ends before.
    next: Option<Instant>,
}

/// What a thread of the connection brings back.
enum Ended {
    /// The request ran. The store refused it, if it is here, and `names` are its object's.
    Ran {
        turn: Turn,
        request: u32,
        left: Option<(Call, Vec<String>)>,
    },
    /// The agent that the word is for.
    Named(Call, Vec<String>),
}

/// Runs the requests of one connection, each in its turn. The core runs a request again that the
/// store, held by another program, refused before anything of it took place. A later press on the
/// same object stays behind that one, so a switch pressed on and off ends off. What a person types
/// and reads, and every press on another object, goes ahead. A word to an agent does too, unless a
/// press on this agent was made before it: who stops an agent and then answers it has it stopped.
pub(super) async fn take(
    service: Arc<Service>,
    id: ConnectionId,
    principal: Principal,
    binding: Binding,
    mut pending: mpsc::Receiver<Call>,
) {
    let mut in_order = VecDeque::<Waiting>::new();
    let mut in_order_busy = false;
    let mut running = JoinSet::new();
    let mut rows = Vec::<Row>::new();
    let mut open = Vec::<Open>::new();
    loop {
        let start = |running: &mut JoinSet<_>, call: Call| {
            let (service, principal, binding) =
                (service.clone(), principal.clone(), binding.clone());
            running.spawn_blocking(move || {
                let (turn, request) = (call.turn(), call.id);
                let left = service.dispatch(id, &principal, &binding, call);
                let left = left.map(|call| {
                    let names = service.names_of(&call);
                    (call, names)
                });
                Ended::Ran {
                    turn,
                    request,
                    left,
                }
            });
        };
        if !in_order_busy && let Some(next) = in_order.pop_front() {
            in_order_busy = true;
            match next {
                Waiting::Word(word) if !(rows.is_empty() && open.is_empty()) => {
                    let service = service.clone();
                    running.spawn_blocking(move || {
                        let names = service.names_of(&word);
                        Ended::Named(word, names)
                    });
                }
                Waiting::Request(call) | Waiting::Word(call) => start(&mut running, call),
            }
        }
        let next = rows.iter().filter_map(wakes_at).min();
        let begins = tokio::select! {
            biased;
            Some(ended) = running.join_next() => {
                match ended {
                    Err(_) => {
                        service_failure(&service, id);
                        return;
                    }
                    Ok(Ended::Named(word, names)) => {
                        match speak(&mut rows, &open, word, names) {
                            Some(word) => start(&mut running, word),
                            None => in_order_busy = false,
                        }
                        None
                    }
                    Ok(Ended::Ran { turn, request, left }) => {
                        in_order_busy &= turn != Turn::InOrder;
                        open.retain(|press| press.request != request);
                        if let Some(row) = rows.iter_mut().find(|row| row.first == Some(request)) {
                            row.first = None;
                            row.next = Some(Instant::now());
                        }
                        if let Some((call, names)) = left {
                            stand_back(&mut rows, &mut in_order, call, names);
                        }
                        None
                    }
                }
            }
            () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                for word in unheard(&mut rows) {
                    service.refuse_unheard(id, &principal, word);
                }
                step_up(&mut rows)
            }
            call = pending.recv() => {
                let Some(call) = call else {
                    return;
                };
                if call.is_a_word_to_an_agent() {
                    in_order.push_back(Waiting::Word(call));
                    None
                } else {
                    line_up(&mut rows, call)
                }
            }
        };
        if let Some(press) = begins.as_ref().filter(|call| !call.passes_a_held_press()) {
            open.push(Open {
                request: press.id,
                object: press.object(),
                received_at: press.received_at().into(),
                ends_an_agent: press.ends_an_agent(),
            });
        }
        match begins {
            Some(call) if call.turn() == Turn::InOrder => {
                in_order.push_back(Waiting::Request(call));
            }
            Some(call) => start(&mut running, call),
            None => {}
        }
    }
}

/// The request again, if it may begin at once.
fn line_up(rows: &mut Vec<Row>, call: Call) -> Option<Call> {
    if call.passes_a_held_press() {
        return Some(call);
    }
    let switch = call.turn() == Turn::Switch;
    let object = call.object();
    let row = rows
        .iter_mut()
        .find(|row| row.names.contains(&object) && (row.refused || switch));
    if let Some(row) = row {
        row.behind.push_back(call);
        return None;
    }
    if switch {
        rows.push(Row {
            names: vec![object],
            refused: false,
            first: Some(call.id),
            behind: VecDeque::new(),
            next: None,
        });
    }
    Some(call)
}

/// The word to an agent again, if no earlier press on this agent is open or waits.
fn speak(rows: &mut Vec<Row>, open: &[Open], word: Call, names: Vec<String>) -> Option<Call> {
    if let Some(row) = row_of(rows, &names) {
        row.behind.push_back(word);
        return None;
    }
    let said_at = Instant::from(word.received_at());
    let Some(press) = open
        .iter()
        .rfind(|press| press.received_at < said_at && names.contains(&press.object))
    else {
        return Some(word);
    };
    rows.push(Row {
        names,
        refused: false,
        first: Some(press.request),
        behind: VecDeque::from([word]),
        next: (!press.ends_an_agent).then(|| press.received_at + HEAD_START),
    });
    None
}

fn row_of<'a>(rows: &'a mut [Row], names: &[String]) -> Option<&'a mut Row> {
    rows.iter_mut()
        .find(|row| row.names.iter().any(|name| names.contains(name)))
}

/// A held store refused `call`: it goes before the presses on the same object that came after it.
fn stand_back(
    rows: &mut Vec<Row>,
    in_order: &mut VecDeque<Waiting>,
    call: Call,
    names: Vec<String>,
) {
    if row_of(rows, &names).is_none() {
        rows.push(Row {
            names: names.clone(),
            refused: true,
            first: None,
            behind: VecDeque::new(),
            next: None,
        });
    }
    let row = row_of(rows, &names).expect("the row was just made");
    row.refused = true;
    row.names = names;
    row.behind.push_back(call);
    for next in std::mem::take(in_order) {
        match next {
            Waiting::Request(later)
                if !later.passes_a_held_press() && row.names.contains(&later.object()) =>
            {
                row.behind.push_back(later);
            }
            next => in_order.push_back(next),
        }
    }
    row.behind.make_contiguous().sort_by_key(Call::received_at);
    if row.first.is_none() {
        row.next = Some(Instant::now() + HELD_STORE_PAUSE);
    }
}

fn gives_up_at(word: &Call) -> Instant {
    Instant::from(word.received_at()) + WORD_WAIT
}

/// When the row has something to do, unless its first press ends before.
fn wakes_at(row: &Row) -> Option<Instant> {
    let words = row
        .behind
        .iter()
        .filter(|call| call.is_a_word_to_an_agent());
    row.next.or_else(|| words.map(gives_up_at).min())
}

/// Takes out the words that have waited their whole time behind a press that has not ended. They do
/// not go ahead of it: the person is told that the agent has not heard them.
fn unheard(rows: &mut [Row]) -> Vec<Call> {
    let now = Instant::now();
    let mut words = Vec::new();
    for row in rows.iter_mut().filter(|row| row.next.is_none()) {
        let late = |call: &Call| call.is_a_word_to_an_agent() && gives_up_at(call) <= now;
        let (gone, kept): (VecDeque<_>, _) =
            std::mem::take(&mut row.behind).into_iter().partition(late);
        row.behind = kept;
        words.extend(gone);
    }
    words
}

/// The next press of a row whose time has come. A row with nobody left is over.
fn step_up(rows: &mut Vec<Row>) -> Option<Call> {
    let now = Instant::now();
    let at = rows
        .iter()
        .position(|row| row.next.is_some_and(|next| next <= now))?;
    let row = &mut rows[at];
    let Some(call) = row.behind.pop_front() else {
        rows.swap_remove(at);
        return None;
    };
    row.first = Some(call.id);
    // The last switch counts, so the ones behind a switch wait for its end.
    let whole = call.turn() == Turn::Switch || call.ends_an_agent();
    row.next = (!whole).then(|| now + HEAD_START);
    Some(if row.refused {
        call.behind_a_held_press()
    } else {
        call
    })
}
