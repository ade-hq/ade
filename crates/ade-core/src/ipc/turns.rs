//! The turns of one connection's requests.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use tokio::{sync::mpsc, task::JoinSet, time::Instant};

use super::{
    control::callers::Binding,
    dispatch::{Call, project_stop_key},
    service_failure,
};
use crate::{
    events::ConnectionId, store::WRITE_RETRY_DELAY, supervisor::Service, wire::common::Principal,
};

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
    /// Which agent it is for has not been looked up. With it are the objects of the presses that had
    /// not ended when it came.
    Word(Call, Vec<String>),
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

impl Row {
    fn is_also(&mut self, names: Vec<String>) {
        for name in names {
            if !self.names.contains(&name) {
                self.names.push(name);
            }
        }
    }
}

/// What a thread of the connection brings back.
enum Ended {
    /// The request ran. The store refused it, if it is here, and `names` are its object's.
    Ran {
        turn: Turn,
        request: u32,
        left: Option<(Call, Vec<String>)>,
    },
    /// The names of the agent that the word is for, and the objects of the presses before it.
    Named {
        word: Call,
        names: Vec<String>,
        before: Vec<String>,
    },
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
                // Its time can have ended since it left its row: in the lane, or while the core
                // looked up its agent.
                let left = if call.stood_behind() && is_late(&call) {
                    service.refuse_unheard(id, &principal, call);
                    None
                } else {
                    service.dispatch(id, &principal, &binding, call)
                };
                let left = left.map(|mut call| {
                    let names = service.names_of(&mut call);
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
                Waiting::Word(mut word, before)
                    if !(rows.is_empty() && open.is_empty() && before.is_empty()) =>
                {
                    let service = service.clone();
                    running.spawn_blocking(move || {
                        let names = service.names_of(&mut word);
                        Ended::Named {
                            word,
                            names,
                            before,
                        }
                    });
                }
                Waiting::Request(call) | Waiting::Word(call, _) => start(&mut running, call),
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
                    Ok(Ended::Named { word, names, before }) => {
                        let word = if before.iter().any(|object| word.word_targets_press(&names, object)) {
                            word.behind_a_press()
                        } else {
                            word
                        };
                        match speak(&mut rows, &open, word, names) {
                            Some(word) => start(&mut running, word),
                            None => in_order_busy = false,
                        }
                        None
                    }
                    Ok(Ended::Ran { turn, request, left }) => {
                        in_order_busy &= turn != Turn::InOrder;
                        // Stop all stays in the word's way between retries, including while a
                        // project mutation has the project's usual turn.
                        if !left.as_ref().is_some_and(|(call, _)| call.project_of_stop_all().is_some()) {
                            open.retain(|press| press.request != request);
                        }
                        for row in rows.iter_mut().filter(|row| row.first == Some(request)) {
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
                step_up(&mut rows, &open)
            }
            call = pending.recv() => {
                let Some(call) = call else {
                    return;
                };
                if let Some(project) = call.project_of_stop_all() {
                    open.push(Open {
                        request: call.id,
                        object: project_stop_key(project),
                        received_at: call.received_at().into(),
                        ends_an_agent: true,
                    });
                }
                if call.is_a_word_to_an_agent() {
                    let before = open.iter().map(|press| &press.object);
                    let before = before.chain(rows.iter().flat_map(|row| &row.names));
                    let before = before.cloned().collect();
                    in_order.push_back(Waiting::Word(call, before));
                    None
                } else {
                    line_up(&mut rows, call)
                }
            }
        };
        if let Some(press) = begins
            .as_ref()
            .filter(|call| !call.passes_a_held_press() && call.project_of_stop_all().is_none())
        {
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

/// An earlier press on the agent of these names that a word to it stays behind: one that ends the
/// agent until its own end, and any other for its head start.
fn in_the_way<'a>(open: &'a [Open], names: &[String], word: &Call) -> Option<&'a Open> {
    let said_at = Instant::from(word.received_at());
    open.iter().find(|press| {
        press.received_at < said_at
            && word.word_targets_press(names, &press.object)
            && stands_until(press).is_none_or(|until| until > Instant::now())
    })
}

/// How long a word waits for the end of the press, unless it waits for it whole.
fn stands_until(press: &Open) -> Option<Instant> {
    (!press.ends_an_agent).then(|| press.received_at + HEAD_START)
}

/// The word to an agent again, if no earlier press on this agent is open or waits.
fn speak(rows: &mut Vec<Row>, open: &[Open], word: Call, names: Vec<String>) -> Option<Call> {
    if let Some(row) = row_of(rows, &names) {
        // A press made since the row began may name the agent otherwise.
        row.is_also(names);
        row.behind.push_back(word.behind_a_press());
        return None;
    }
    let Some(press) = in_the_way(open, &names, &word) else {
        return Some(word);
    };
    rows.push(Row {
        names,
        refused: false,
        first: Some(press.request),
        behind: VecDeque::from([word.behind_a_press()]),
        next: stands_until(press),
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
    row.is_also(names);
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
        row.next = Some(Instant::now() + WRITE_RETRY_DELAY);
    }
}

/// When a word to an agent has waited its whole time for a press. One that the held store has
/// refused is past the press, and has its tries.
fn gives_up_at(call: &Call) -> Option<Instant> {
    let waits = call.is_a_word_to_an_agent() && !call.was_tried();
    waits.then(|| Instant::from(call.received_at()) + WORD_WAIT)
}

fn is_late(call: &Call) -> bool {
    gives_up_at(call).is_some_and(|at| at <= Instant::now())
}

/// When the row has something to do, unless its first press ends before.
fn wakes_at(row: &Row) -> Option<Instant> {
    let words = row.behind.iter().filter_map(gives_up_at);
    words.chain(row.next).min()
}

/// Takes out the words that have waited their whole time behind a press, also when that press ends
/// just now: the person is told that the agent has not heard them, and then it must not.
fn unheard(rows: &mut [Row]) -> Vec<Call> {
    let mut words = Vec::new();
    for row in rows.iter_mut() {
        let behind = std::mem::take(&mut row.behind);
        let (gone, kept): (VecDeque<_>, _) = behind.into_iter().partition(is_late);
        row.behind = kept;
        words.extend(gone);
    }
    words
}

/// The next press of a row whose time has come. A row with nobody left is over. A word looks once
/// more for a press on its agent that stands before it: one may have come since the row began.
fn step_up(rows: &mut Vec<Row>, open: &[Open]) -> Option<Call> {
    let now = Instant::now();
    let at = rows
        .iter()
        .position(|row| row.next.is_some_and(|next| next <= now))?;
    let row = &mut rows[at];
    let Some(call) = row.behind.pop_front() else {
        rows.swap_remove(at);
        return None;
    };
    if call.is_a_word_to_an_agent()
        && let Some(press) = in_the_way(open, &row.names, &call)
    {
        row.first = Some(press.request);
        row.next = stands_until(press);
        row.behind.push_front(call);
        return None;
    }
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

#[cfg(test)]
mod tests {
    use ade_platform::fake::{FakeConfig, platform};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{
        ipc::{self, Features},
        pty::Manager,
    };

    /// Event: a stop fails, and the answer behind it has waited its whole time in that moment. A
    /// busy core sees both at once, and the page may have told the person already.
    #[test]
    fn a_word_that_is_late_when_its_stop_ends_does_not_reach_the_agent() {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let root = platform.paths.canonicalize(scratch.path()).unwrap();
        let manager = Manager::new(2_097_152, 1000, Duration::from_secs(3));
        let service = Service::new(platform, guard, root, ipc::default_limits(), manager).unwrap();
        let features = Features {
            agents: true,
            accounts: true,
            control: true,
            ..Features::default()
        };
        let word = |id: u32, ago: u64| {
            let frame = json!({"t": "req", "id": id, "op": "control.approval.decide",
                "args": {"approval_id": Uuid::now_v7(), "decision": "deny"}});
            let word = service.decode_call(frame, features, false).unwrap();
            assert!(word.is_a_word_to_an_agent());
            word.came(Duration::from_secs(ago))
        };
        let row = |behind: Vec<Call>, next: Instant| Row {
            names: vec!["agent".into()],
            refused: false,
            first: None,
            behind: behind.into(),
            next: Some(next),
        };
        let ids = |calls: Vec<Call>| calls.iter().map(|call| call.id).collect::<Vec<_>>();

        // The stop has just ended: the row goes on at once.
        let tried = word(3, 16).refused();
        let mut rows = vec![row(vec![word(1, 16), word(2, 1), tried], Instant::now())];
        assert_eq!(ids(unheard(&mut rows)), [1]);
        assert_eq!(step_up(&mut rows, &[]).unwrap().id, 2);
        // The held store has refused this one since, so it did not wait for the stop alone.
        assert_eq!(ids(rows.remove(0).behind.into()), [3]);

        // Behind a press that the store refused, a word moves up before its time ends, and the lane
        // is busy until after it. The store has not refused the word itself.
        let mut rows = vec![];
        let stop = Open {
            request: 9,
            object: "agent".into(),
            received_at: Instant::now() - Duration::from_secs(20),
            ends_an_agent: true,
        };
        assert!(speak(&mut rows, &[stop], word(5, 14), vec!["agent".into()]).is_none());
        rows[0].refused = true;
        rows[0].next = Some(Instant::now());
        assert!(unheard(&mut rows).is_empty());
        let moved_up = step_up(&mut rows, &[]).unwrap();
        assert!(moved_up.stood_behind() && !is_late(&moved_up));
        assert!(is_late(&moved_up.came(Duration::from_secs(2))));

        // A row that goes on later wakes for the end of a word's time.
        let later = Instant::now() + Duration::from_secs(60);
        let wakes = wakes_at(&row(vec![word(4, 14)], later)).unwrap();
        assert!(wakes < Instant::now() + Duration::from_secs(2));
    }
}
