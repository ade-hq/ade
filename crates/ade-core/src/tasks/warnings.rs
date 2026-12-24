//! What looks wrong about an agent that runs (tasks.md 2.4): the signs that the core counts, and
//! what it has told of them. In memory only. A generation ends with its core, so nothing here has
//! to outlive one. `ended/warn.rs` tells the notices.
//!
//! One leaf lock: nothing else is locked while it is held.

use std::{collections::HashMap, sync::Mutex};

use serde_json::Value;

use crate::{
    agents::turn_end::Left,
    dialogue::calls::{self, Call, Digest, Step},
    store::Millis,
    wire::{
        agents::{AdapterReportSource, ReportArgs},
        tasks::{TaskWorkerWarning, TaskWorkerWarningKind},
    },
};

/// `silent`: so long without a sign of life.
pub(crate) const SILENT: Millis = 30 * 60_000;
/// `repeating`: one call of a tool with the same input so often in one turn.
pub(crate) const REPEATED: u64 = 20;
/// `refusals`: the same request refused so often, with none accepted between.
pub(crate) const REFUSED_IN_A_ROW: u64 = 3;
/// `refusals`: and so often in the whole generation.
pub(crate) const REFUSED_IN_ALL: u64 = 20;

/// By terminal: what is known of its newest generation.
#[derive(Default)]
pub(crate) struct Registry(Mutex<HashMap<String, Tab>>);

#[derive(Default)]
struct Tab {
    generation: u64,
    /// The last sign that the client itself gave.
    life: Option<Millis>,
    status: Option<Status>,
    left: Option<Left>,
    calls: Calls,
    refused: Vec<Refused>,
    told: Vec<Told>,
}

/// What a status line says about work. A client draws the same one again while it stands idle.
#[derive(PartialEq, Eq)]
struct Status {
    prompt: Option<String>,
    api_ms: Option<u64>,
    state: Option<String>,
}

impl Status {
    /// `None` for a report that is no status line.
    fn read(report: &ReportArgs) -> Option<Self> {
        let status = match report.source {
            AdapterReportSource::ClaudeStatusline => true,
            AdapterReportSource::AntigravityHook => report.event.as_deref() == Some("statusline"),
            _ => false,
        };
        let text = |name: &str| {
            let value = report.payload.get(name).and_then(Value::as_str);
            value.map(str::to_owned)
        };
        status.then(|| Self {
            prompt: text("prompt_id"),
            api_ms: report
                .payload
                .get("cost")
                .and_then(|cost| cost["total_api_duration_ms"].as_u64()),
            state: text("agent_state"),
        })
    }
}

/// The calls of the turn that runs.
#[derive(Default)]
struct Calls {
    /// Which turn of the generation it is.
    turn: u64,
    /// How often each call was made, and first when.
    made: HashMap<Digest, (u64, Millis)>,
    /// The commands without a result, by the ids of their calls.
    running: HashMap<String, Millis>,
    reached: Option<Repeats>,
}

/// One case of `repeating`, as it was at the last call over its bound before somebody was told. A
/// turn has one at most, whatever else it repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Repeats {
    turn: u64,
    pub(crate) count: u64,
    pub(crate) since: Millis,
    at: Millis,
}

impl Repeats {
    pub(crate) fn case(&self) -> Case {
        Case::Repeating(self.turn)
    }
}

impl Calls {
    /// The next turn begins with nothing.
    fn turn_over(&mut self) {
        if !self.made.is_empty() || !self.running.is_empty() {
            *self = Self {
                turn: self.turn + 1,
                ..Self::default()
            };
        }
    }

    fn step(&mut self, step: Step, untold: bool) {
        match step {
            Step::Turn => self.turn_over(),
            Step::Result(id) => {
                self.running.remove(&id);
            }
            Step::Call(call) => self.made(call, untold),
        }
    }

    fn made(&mut self, call: Call, untold: bool) {
        if let Some(id) = call.id.filter(|_| call.command) {
            self.running.insert(id, call.at);
        }
        let Some(digest) = call.digest else {
            return;
        };
        let (count, since) = self.made.entry(digest).or_insert((0, call.at));
        *count += 1;
        if *count >= REPEATED && untold {
            self.reached = Some(Repeats {
                turn: self.turn,
                count: *count,
                since: *since,
                at: call.at,
            });
        }
    }
}

/// The refusals of one operation with one reason in this generation.
struct Refused {
    op: String,
    reason: String,
    since: Millis,
    all: u64,
    /// Since the last request that was accepted.
    row: u64,
    row_since: Millis,
    reached: Option<Refusals>,
}

/// One case of `refusals`, as it was at the last refusal over its bound before somebody was told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusals {
    pub(crate) op: String,
    pub(crate) reason: String,
    pub(crate) count: u64,
    pub(crate) in_a_row: bool,
    pub(crate) since: Millis,
    at: Millis,
}

/// What one case was, so that it is told once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Case {
    /// By the last sign of life.
    Silent(Millis),
    /// By the turn.
    Repeating(u64),
    /// By operation and reason.
    Refusals(String, String),
}

impl Refusals {
    pub(crate) fn case(&self) -> Case {
        Case::Refusals(self.op.clone(), self.reason.clone())
    }
}

struct Told {
    task: String,
    assignment: String,
    case: Case,
    warning: TaskWorkerWarning,
    stands: bool,
}

impl Registry {
    /// Works on the tab's entry. A newer generation begins a new one, and an older one has none.
    fn tab<T>(
        &self,
        terminal: &str,
        generation: u64,
        work: impl FnOnce(&mut Tab) -> T,
    ) -> Option<T> {
        let mut tabs = self.0.lock().expect("warnings poisoned");
        let tab = tabs.entry(terminal.to_owned()).or_default();
        if tab.generation < generation {
            *tab = Tab {
                generation,
                ..Tab::default()
            };
        }
        (tab.generation == generation).then(|| work(tab))
    }

    pub(crate) fn alive(&self, terminal: &str, generation: u64, at: Millis) {
        self.tab(terminal, generation, |tab| {
            tab.life = tab.life.max(Some(at))
        });
    }

    /// A report of the client. A status line is a sign only when it says something new.
    pub(crate) fn report(&self, report: &ReportArgs, at: Millis) {
        self.tab(&report.terminal_id, report.generation, |tab| {
            if let Some(status) = Status::read(report) {
                if tab.status.as_ref() == Some(&status) {
                    return;
                }
                tab.status = Some(status);
            }
            tab.life = tab.life.max(Some(at));
            if let Some(step) = calls::reported(report, at) {
                tab.step(step);
            }
        });
    }

    /// What the record of the tab's session has got.
    pub(crate) fn recorded(&self, (terminal, generation): (&str, u64), steps: Vec<Step>) {
        self.tab(terminal, generation, |tab| {
            for step in steps {
                tab.step(step);
            }
        });
    }

    /// The client reported the end of its turn. Whether a warning about one that is over stood.
    pub(crate) fn turn(&self, tab: (&str, u64), assignment: &str, over: bool) -> bool {
        self.tab(tab.0, tab.1, |tab| {
            if over {
                tab.calls.turn_over();
            }
            let now = Case::Repeating(tab.calls.turn);
            tab.hide(assignment, |case| {
                matches!(case, Case::Repeating(_)) && *case != now
            })
        })
        .unwrap_or_default()
    }

    /// Since when a command of the running turn has no result, the oldest of several.
    pub(crate) fn command_since(&self, tab: (&str, u64)) -> Option<Millis> {
        self.tab(tab.0, tab.1, |tab| {
            tab.calls.running.values().min().copied()
        })?
    }

    /// The call that the running turn repeats, when nobody was told under this assignment.
    pub(crate) fn repeats(
        &self,
        tab: (&str, u64),
        assignment: &str,
        started: Millis,
    ) -> Option<Repeats> {
        self.tab(tab.0, tab.1, |tab| {
            tab.calls
                .reached
                .filter(|case| case.at >= started)
                .filter(|case| tab.said(assignment, &case.case()).is_none())
        })?
    }

    /// What the last look at the tab's processes found. `None`: nobody has to ask them now.
    pub(crate) fn looked(&self, terminal: &str, generation: u64, left: Option<Left>) {
        self.tab(terminal, generation, |tab| tab.left = left);
    }

    /// A request that the role made to ADE.
    pub(crate) fn request(
        &self,
        tab: (&str, u64),
        op: &str,
        order: bool,
        refused: Result<(), Option<&str>>,
        at: Millis,
    ) {
        self.alive(tab.0, tab.1, at);
        self.answered(tab, op, order, refused, at);
    }

    /// The answer to a request, which is no sign of life by itself: `ade event wait` renews its
    /// wait every minute, also beside an agent that hangs. `refused` is the reason, and `None`
    /// when ADE took it. An accepted look-up ends only the row of its own operation: the `ade`
    /// command looks a name up before each order, so another one between two refusals says nothing.
    pub(crate) fn answered(
        &self,
        (terminal, generation): (&str, u64),
        op: &str,
        order: bool,
        refused: Result<(), Option<&str>>,
        at: Millis,
    ) {
        self.tab(terminal, generation, |tab| match refused {
            Ok(()) => {
                for one in &mut tab.refused {
                    if order || one.op == op {
                        one.row = 0;
                    }
                }
            }
            Err(Some(reason)) => tab.refuse(op, reason, at),
            Err(None) => {}
        });
    }

    /// The last sign of life and the last look at the processes.
    pub(crate) fn seen(&self, tab: (&str, u64)) -> (Option<Millis>, Option<Left>) {
        self.tab(tab.0, tab.1, |tab| (tab.life, tab.left))
            .unwrap_or_default()
    }

    /// The refusals that reached their bound under this assignment and were not told yet.
    pub(crate) fn refusals(
        &self,
        tab: (&str, u64),
        assignment: &str,
        started: Millis,
    ) -> Option<Refusals> {
        self.tab(tab.0, tab.1, |tab| {
            let reached = tab.refused.iter().filter_map(|one| one.reached.as_ref());
            reached
                .filter(|case| case.at >= started)
                .find(|case| tab.said(assignment, &case.case()).is_none())
                .cloned()
        })?
    }

    /// A case that holds and was told under this assignment stands, and nobody hears of it twice:
    /// whether it was hidden until now. `None`: it was never told.
    pub(crate) fn stands_again(
        &self,
        tab: (&str, u64),
        assignment: &str,
        case: &Case,
    ) -> Option<bool> {
        self.tab(tab.0, tab.1, |tab| {
            let told = tab.said(assignment, case)?;
            Some(!std::mem::replace(&mut tab.told[told].stands, true))
        })?
    }

    pub(crate) fn told(
        &self,
        (terminal, generation): (&str, u64),
        (task, assignment): (&str, &str),
        case: Case,
        warning: TaskWorkerWarning,
    ) {
        self.tab(terminal, generation, |tab| {
            // One silence stands at a time, and an earlier one never comes back.
            if matches!(case, Case::Silent(_)) {
                tab.told.retain(|told| {
                    told.assignment != assignment || !matches!(told.case, Case::Silent(_))
                });
            }
            tab.told.push(Told {
                task: task.into(),
                assignment: assignment.into(),
                case,
                warning,
                stands: true,
            });
        });
    }

    /// The silence is over, or something else explains it. Whether one stood.
    pub(crate) fn heard(&self, tab: (&str, u64), assignment: &str) -> bool {
        self.tab(tab.0, tab.1, |tab| {
            tab.hide(assignment, |case| matches!(case, Case::Silent(_)))
        })
        .unwrap_or_default()
    }

    /// The warning to show for an assignment, the first kind of the table.
    pub(crate) fn standing(&self, assignment: &str) -> Option<TaskWorkerWarning> {
        let tabs = self.0.lock().expect("warnings poisoned");
        tabs.values()
            .flat_map(|tab| &tab.told)
            .filter(|told| told.stands && told.assignment == assignment)
            .map(|told| &told.warning)
            .min_by_key(|warning| warning.kind)
            .cloned()
    }

    /// The generation has ended, and every case with it. The tasks that showed a warning.
    pub(crate) fn ended(&self, terminal: &str, generation: u64) -> Vec<String> {
        let mut tabs = self.0.lock().expect("warnings poisoned");
        if tabs
            .get(terminal)
            .is_none_or(|tab| tab.generation != generation)
        {
            return Vec::new();
        }
        let told = tabs.remove(terminal).map(|tab| tab.told);
        let mut tasks: Vec<_> = told
            .into_iter()
            .flatten()
            .filter(|told| told.stands)
            .map(|told| told.task)
            .collect();
        tasks.sort();
        tasks.dedup();
        tasks
    }
}

impl Tab {
    /// Nobody was told of the case in this generation. Until then each further one over the bound
    /// renews it: it can have reached its bound before the task was given out.
    fn untold(&self, case: &Case) -> bool {
        self.told.iter().all(|told| told.case != *case)
    }

    fn step(&mut self, step: Step) {
        let untold = self.untold(&Case::Repeating(self.calls.turn));
        self.calls.step(step, untold);
    }

    fn said(&self, assignment: &str, case: &Case) -> Option<usize> {
        self.told
            .iter()
            .position(|told| told.assignment == assignment && told.case == *case)
    }

    /// The cases that `over` names do not stand any more. Whether one did.
    fn hide(&mut self, assignment: &str, over: impl Fn(&Case) -> bool) -> bool {
        let mut stood = false;
        for told in &mut self.told {
            if told.assignment == assignment && over(&told.case) {
                stood |= std::mem::take(&mut told.stands);
            }
        }
        stood
    }

    fn refuse(&mut self, op: &str, reason: &str, at: Millis) {
        let untold = self.untold(&Case::Refusals(op.into(), reason.into()));
        let known = self
            .refused
            .iter()
            .position(|one| one.op == op && one.reason == reason);
        let known = known.unwrap_or_else(|| {
            self.refused.push(Refused {
                op: op.into(),
                reason: reason.into(),
                since: at,
                all: 0,
                row: 0,
                row_since: at,
                reached: None,
            });
            self.refused.len() - 1
        });
        let one = &mut self.refused[known];
        if one.row == 0 {
            one.row_since = at;
        }
        one.row += 1;
        one.all += 1;
        let in_a_row = one.row >= REFUSED_IN_A_ROW;
        if untold && (in_a_row || one.all >= REFUSED_IN_ALL) {
            one.reached = Some(Refusals {
                op: op.into(),
                reason: reason.into(),
                count: if in_a_row { one.row } else { one.all },
                in_a_row,
                since: if in_a_row { one.row_since } else { one.since },
                at,
            });
        }
    }
}

/// The record of one case (tasks.md 7.6).
pub(crate) fn record(
    kind: TaskWorkerWarningKind,
    since: Millis,
    at: Millis,
    count: Option<u64>,
    command_since: Option<Millis>,
) -> TaskWorkerWarning {
    let time = crate::supervisor::timestamp;
    TaskWorkerWarning {
        kind,
        since: time(since),
        at: time(at),
        count,
        command_since: command_since.map(time),
    }
}

#[cfg(test)]
#[path = "warnings_tests.rs"]
mod tests;
