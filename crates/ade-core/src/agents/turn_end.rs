//! What a client said at the end of its last turn (tasks.md 2.4), in one form for every client.
//! Each adapter reads its own client's fields and codes; nothing here knows a client's words.
//! What no client said stays unknown and is never read as finished.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::wire::{tasks::TaskHolder, terminals::BackgroundKind};

/// How long a command of the agent's own holds a stop back (control.md 7.1). One that never ends,
/// such as a development server, does not count for longer.
const HOLDS_FOR: i64 = 60 * 60_000;

/// When a command that has run since `since` holds nothing back any more; `None` once that is past.
pub(crate) fn holds_until(since: i64, at: i64) -> Option<i64> {
    Some(since.saturating_add(HOLDS_FOR)).filter(|until| *until > at)
}

/// How the last turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnOutcome {
    /// By itself, without an error.
    Done,
    /// The person stopped it.
    Interrupted,
    /// It is over, and the client does not say how.
    Over,
    /// With any error that is none of the next two.
    Failed,
    /// The account's sign-in no longer holds.
    SignedOut,
    /// The model's provider refused the request because of its content.
    Refused,
}

/// Whether work of the agent's own goes on after the end of its turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OwnWork {
    GoesOn,
    Nothing,
    #[default]
    Unknown,
}

/// What the processes of a tab say about the work that its turns started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    /// Something they started still runs.
    Work,
    Nothing,
    /// None of it is seen, and the list is not whole, as always on macOS: a helper whose parent
    /// has ended can be missing in it.
    NoneSeen,
    /// They could not be looked at.
    Unread,
}

impl Left {
    pub(crate) fn own_work(self) -> OwnWork {
        match self {
            Self::Work => OwnWork::GoesOn,
            Self::Nothing => OwnWork::Nothing,
            Self::NoneSeen | Self::Unread => OwnWork::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskKind {
    Command,
    /// ADE's own `event wait`, and nothing beside it in the command.
    EventWait,
    Subagent,
    Monitor,
    Other,
}

/// One piece of background work that the client named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnTask {
    /// The client's id, absent when it gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    pub(crate) kind: TaskKind,
    /// When the client first named it. It may have begun earlier.
    pub(crate) since: i64,
    /// ADE's own wait for the role's mail alone, in a role that keeps one open. The agent only
    /// listens, so it is no work of its own (tasks.md 2.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) listens: bool,
    /// ADE's own wait for more than the mail, such as a task or checks. Only what the tab shows
    /// asks for it: `listens` is cleared for a role that keeps no wait open, and then a plain wait
    /// looks the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) awaits_more: bool,
}

/// A wake-up that the client has set for itself, with its time when it says one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WakeUp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<i64>,
}

/// The work of its own that a client named at the end of a turn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Named {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tasks: Vec<OwnTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) wake_ups: Vec<WakeUp>,
    /// The client names every kind of its work, so an empty list says that there is none.
    #[serde(default)]
    pub(crate) whole: bool,
}

impl Named {
    /// Nothing named goes on but a wait for the role's mail.
    fn no_work(&self) -> bool {
        self.tasks.iter().all(|task| task.listens) && self.wake_ups.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TurnEnd {
    pub(crate) at: i64,
    pub(crate) outcome: TurnOutcome,
    /// The client's own code of the error, never its message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) code: Option<String>,
    /// Only the client's display showed it, after Escape in Antigravity. Such a line can come late,
    /// into the next turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shown: bool,
    /// What the tab's processes say. They are asked only where the client's lists do not answer.
    #[serde(default)]
    pub(crate) processes: OwnWork,
}

/// Kept with the generation. A state that an older core stored has none of it: unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Turn {
    /// The end of the last turn. `None` while one runs, before the first, and as soon as a
    /// prompt, a tool or a request comes after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) end: Option<TurnEnd>,
    /// When the last successful turn ended. Unlike `end` it outlives a later interrupted turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) done_at: Option<i64>,
    /// A final Stop can name background work after the client already reported a cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut: Option<TurnOutcome>,
    /// What the last report of an end named, and nothing of an earlier one.
    #[serde(default)]
    named: Named,
    /// At the last `Stop` a wait that takes the role's mail was open: the client named it, or the
    /// core had it (tasks.md 3.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) kept_wait: bool,
    /// When each task was first named, by the client's id. Only for `since`: a failed or cut turn
    /// brings no list, and the next list can name the same task again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    first_named: BTreeMap<String, i64>,
    /// What was told of the letter that lies unread since (waiting.md 2, `unread`). A
    /// session that is resumed without a turn takes it over, and the next turn ends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) told_unread: Option<ToldUnread>,
    /// The letters that the notice of that wait has told the person of. Unlike the record above
    /// this outlives every turn, since one letter gives one notice (waiting.md 4).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) told_letters: BTreeSet<String>,
    /// Who was told about each letter sent to a dispatcher or PM, even after a later turn.
    /// This mail does not count as telling the person.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) told_roles: BTreeMap<String, TaskHolder>,
}

/// The wait `unread` that has had its notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ToldUnread {
    /// The oldest unread letter. Once it is read, the next one is a new wait.
    pub(crate) letter: String,
    /// With `since`, the wait's id.
    pub(crate) generation: u64,
    pub(crate) since: i64,
    /// Whether the first notice went to another agent's mailbox.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) role_mail: bool,
}

impl Turn {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The agent is at work again.
    pub(crate) fn began(&mut self) {
        self.end = None;
        self.cut = None;
        self.told_unread = None;
    }

    /// A new request to the model, from a client that does not name its work again at every end.
    pub(crate) fn forget_named(&mut self) {
        self.named = Named::default();
        self.kept_wait = false;
        self.first_named.clear();
    }

    /// A hook or stream can close a turn after it already reported what cut it. Only an
    /// uncut completion proves the model went on. Every end still supplies its own work.
    pub(crate) fn ended_by_client(
        &mut self,
        at: i64,
        outcome: TurnOutcome,
        code: Option<&str>,
        named: Named,
        holds_limit: bool,
    ) {
        let is_cut = |outcome| {
            matches!(
                outcome,
                TurnOutcome::Failed
                    | TurnOutcome::SignedOut
                    | TurnOutcome::Interrupted
                    | TurnOutcome::Refused
            )
        };
        // Older saved turns only have the last end, including a cut already reported.
        self.cut = self.cut.or_else(|| {
            self.end
                .as_ref()
                .map(|end| end.outcome)
                .filter(|outcome| is_cut(*outcome))
        });
        match outcome {
            _ if is_cut(outcome) => self.cut = Some(outcome),
            TurnOutcome::Done if !holds_limit && self.cut.is_none() => self.remember_done(at),
            _ => {}
        }
        self.ended(at, outcome, code, named);
    }

    /// The client-specific evidence has proved a completion.
    pub(crate) fn remember_done(&mut self, at: i64) {
        self.done_at = self.done_at.max(Some(at));
    }

    pub(crate) fn ended(
        &mut self,
        at: i64,
        outcome: TurnOutcome,
        code: Option<&str>,
        mut named: Named,
    ) {
        for task in &mut named.tasks {
            if let Some(since) = task.id.as_ref().and_then(|id| self.first_named.get(id)) {
                task.since = *since;
            }
        }
        if named.whole || !named.tasks.is_empty() {
            self.first_named = named
                .tasks
                .iter()
                .filter_map(|task| Some((task.id.clone()?, task.since)))
                .collect();
        }
        self.named = named;
        self.kept_wait = false;
        self.told_unread = None;
        self.end_as(at, outcome, code);
    }

    /// The turn is over, and the client does not say how. What it named before still stands.
    pub(crate) fn over(&mut self, at: i64) {
        if self.end.is_none() {
            self.end_as(at, TurnOutcome::Over, None);
            if let Some(end) = &mut self.end {
                end.shown = true;
            }
        }
    }

    /// When the client itself reported the end of its turn, and not only its display.
    pub(crate) fn reported_end(&self) -> Option<i64> {
        self.end.as_ref().filter(|end| !end.shown).map(|end| end.at)
    }

    fn end_as(&mut self, at: i64, outcome: TurnOutcome, code: Option<&str>) {
        self.end = Some(TurnEnd {
            at,
            outcome,
            code: code.map(str::to_owned),
            shown: false,
            processes: OwnWork::Unknown,
        });
    }

    /// Points 2 and 3 of tasks.md 2.4: the client's own word first, then the tab's processes.
    pub(crate) fn own_work(&self) -> OwnWork {
        match &self.end {
            None => OwnWork::Unknown,
            Some(_) if !self.named.no_work() => OwnWork::GoesOn,
            Some(_) if self.named.whole => OwnWork::Nothing,
            Some(end) => end.processes,
        }
    }

    /// The client itself says that the turn is over and that nothing of its own goes on.
    pub(crate) fn left_nothing(&self) -> bool {
        self.end.is_some() && self.named.whole && self.named.no_work()
    }

    /// The client named a wait for the role's mail alone.
    pub(crate) fn listens(&self) -> bool {
        self.named.tasks.iter().any(|task| task.listens)
    }

    /// The client says that work goes on and names none of it. `listens`: it is the role's wait for
    /// its mail, as far as the client and the core can tell. The tab's processes say the rest.
    pub(crate) fn unnamed_listens(&mut self, listens: bool) {
        for task in &mut self.named.tasks {
            if task.kind == TaskKind::Other {
                task.listens = listens;
            }
        }
    }

    /// The role keeps no wait open, so one that the client named is work like any other.
    pub(crate) fn count_waits(&mut self) {
        for task in &mut self.named.tasks {
            task.listens = false;
        }
    }

    /// Since when the client names a command that goes on after the turn, the oldest of several.
    pub(crate) fn command_since(&self) -> Option<i64> {
        self.end.as_ref()?;
        self.named
            .tasks
            .iter()
            .filter(|task| task.kind == TaskKind::Command)
            .map(|task| task.since)
            .min()
    }

    /// What the tab says instead of «Свободен» after the turn, and since when: the oldest command
    /// that the client names, else its oldest other work. ADE's own wait for the role's mail alone
    /// is neither. Only the person reads this, for as long as it lasts: a server can run for days,
    /// so no rule of the core may ask it. Those have `own_work` and `work_since`.
    pub(crate) fn background(&self) -> Option<(BackgroundKind, i64)> {
        self.end.as_ref()?;
        let oldest = |kind, of: fn(&OwnTask) -> bool| {
            let tasks = self.named.tasks.iter().filter(|task| of(task));
            Some((kind, tasks.map(|task| task.since).min()?))
        };
        oldest(BackgroundKind::Command, |task| {
            task.kind == TaskKind::Command || task.awaits_more
        })
        .or_else(|| {
            oldest(BackgroundKind::Unknown, |task| {
                task.kind != TaskKind::EventWait
            })
        })
    }

    /// Since when a command, a subagent or a monitor of the agent's own goes on after the turn, the
    /// youngest of several: each has its own hour (control.md 7.1). `left` is what the tab's
    /// processes say where the client names none; they count from the end of the turn. A wake-up has
    /// no start and is none.
    pub(crate) fn work_since(&self, left: OwnWork) -> Option<i64> {
        let end = self.end.as_ref()?;
        self.named
            .tasks
            .iter()
            .filter(|task| !task.listens)
            .map(|task| task.since)
            .max()
            .or_else(|| (left == OwnWork::GoesOn).then_some(end.at))
    }

    /// When the client wakes itself up after the turn, the first time that it names.
    pub(crate) fn wakes_at(&self) -> Option<i64> {
        self.end.as_ref()?;
        self.named.wake_ups.iter().filter_map(|wake| wake.at).min()
    }

    /// A client can name a wake-up without naming its next time.
    pub(crate) fn has_wake_up(&self) -> bool {
        self.end.is_some() && !self.named.wake_ups.is_empty()
    }

    /// Whether the tab's processes have to be looked at. Once nothing is left of what the turns
    /// started, nothing can come back before the next turn.
    pub(crate) fn asks_processes(&self) -> bool {
        self.end.is_some()
            && !self.named.whole
            && self.named.no_work()
            && self.own_work() != OwnWork::Nothing
    }
}

/// Whether a command line is one call of `ade event wait` and nothing else. A wrapper, a second
/// command, a redirection or anything quoted makes it a command like any other.
pub(crate) fn only_event_wait(command: &str) -> bool {
    let plain = |char: char| char.is_ascii_alphanumeric() || " _-./:=@,".contains(char);
    if !command.chars().all(plain) {
        return false;
    }
    let mut words = command.split_ascii_whitespace();
    let program = words.next().and_then(|path| path.rsplit('/').next());
    if !matches!(program, Some("ade" | "ade.exe")) {
        return false;
    }
    while let Some(word) = words.next() {
        match word {
            "--json" => {}
            "--session" | "--project" => {
                words.next();
            }
            "event" => return words.next() == Some("wait"),
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
#[path = "turn_end_tests.rs"]
mod tests;
