//! When a role that stands at its limit is known to have room again
//! (docs/contracts/recovery.md, a role that stands at its limit). A reading proves it, never the
//! clock. Nothing here is stored: no standing role outlives the core.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use uuid::Uuid;

use crate::{
    claude::CarriedLimit,
    store::HistoryRow,
    wire::{
        accounts::{
            AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict,
            parse_limit_timestamp,
        },
        terminals::RestartObstacle,
    },
};

/// Claude Code goes on by itself just after the reset, so the role is looked at again this long
/// after the proof.
pub(crate) const GOES_ON_BOUND: i64 = 60_000;
/// Between two readings that did not decide.
const PROBE_DELAYS_MS: [i64; 3] = [60_000, 300_000, 900_000];
/// A reader that gives nothing for this long is not asked again: a client that was signed out or
/// removed stays so until the person acts.
const GIVE_UP_MS: i64 = 24 * 60 * 60 * 1000;

/// The standing roles by terminal, the lines on their way, and the one runner that looks at both.
#[derive(Default)]
pub(crate) struct Standings {
    pub roles: Mutex<HashMap<String, Standing>>,
    pub lines: Mutex<Vec<Line>>,
    /// The accounts of which the client never said who pays, and when it is asked again.
    pub payers: Mutex<HashMap<String, PayerQuestion>>,
    /// No ended agent waits for the reset of its limit. Unknown at the start and after each end.
    pub none_ended: std::sync::atomic::AtomicBool,
    /// The finished passes, so that a test knows when what it wrote has been looked at.
    #[cfg(test)]
    pub looks: std::sync::atomic::AtomicU64,
    /// Where a test holds the restart of a terminal, right before its stop, or a recovery attempt
    /// of a role, once it has judged and nothing of that is written.
    #[cfg(test)]
    pub parked: Mutex<HashMap<String, std::sync::Arc<crate::pty::tests_hook::Gate>>>,
}

/// The question of one account, for all the agents that wait on it.
pub(crate) struct PayerQuestion {
    since: i64,
    due: i64,
    asked: usize,
}

impl Standings {
    /// Whether the client of this account is asked now who pays there. All agents of the account
    /// share the question, which is repeated as a reading that did not decide. `begins`: this agent
    /// has only begun to wait, so an account that was given up is asked anew.
    pub(crate) fn asks_who_pays(&self, account: &str, begins: bool, at: i64) -> bool {
        let given_up = |one: &PayerQuestion| at.saturating_sub(one.since) >= GIVE_UP_MS;
        let mut payers = self.payers.lock().expect("payer questions poisoned");
        if begins && payers.get(account).is_some_and(given_up) {
            payers.remove(account);
        }
        let one = payers.entry(account.into()).or_insert(PayerQuestion {
            since: at,
            due: at,
            asked: 0,
        });
        if at < one.due || given_up(one) {
            return false;
        }
        let delay = PROBE_DELAYS_MS[one.asked.min(PROBE_DELAYS_MS.len() - 1)];
        one.due = at.saturating_add(delay);
        one.asked += 1;
        true
    }

    pub(crate) fn payer_told(&self, account: &str) {
        let mut payers = self.payers.lock().expect("payer questions poisoned");
        payers.remove(account);
    }

    /// As if the questions had been asked `by` earlier.
    #[cfg(test)]
    pub(crate) fn age_payer_questions(&self, by: i64) {
        let mut payers = self.payers.lock().expect("payer questions poisoned");
        for one in payers.values_mut() {
            one.since -= by;
            one.due -= by;
        }
    }

    pub(crate) fn follow(&self, line: Line) {
        self.lines
            .lock()
            .expect("standing lines poisoned")
            .push(line);
    }
}

/// A line that was written to a dialogue, or that a restart carried as its first message. The
/// role stands no more once its turn begins, so this is kept beside the standing roles.
pub(crate) struct Line {
    pub terminal: String,
    /// The turn of a dialogue; a restart has none.
    pub turn: Option<Uuid>,
    /// The client's own record of a restarted session, once it is found.
    pub record: Option<PathBuf>,
    /// The row `sent`; the second row repeats it with what became of the line.
    pub sent: HistoryRow,
    /// When the wait for Claude's own word on it ends.
    pub until: i64,
}

/// What came of a role that was found standing after its reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// adehq's line was written to it.
    Told,
    /// The person has to write to it.
    Waits,
    /// The same while its account is on hold: the line is decided on again once that is over.
    Held,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    name: String,
    model: Option<String>,
    resets_at: i64,
}

impl Window {
    fn is(&self, name: &str, model: Option<&str>) -> bool {
        // The number in the name of a model's window is only its place in the reading.
        if self.model.is_some() || model.is_some() {
            self.model.as_deref() == model
        } else {
            self.name == name
        }
    }

    /// Whether a reading from `source` would have shown this window. The status line has no
    /// windows of single models, so their absence there says nothing.
    fn shown_by(&self, source: LimitSource) -> bool {
        source != LimitSource::ClaudeStatusline
            || matches!(self.name.as_str(), "five_hour" | "seven_day")
    }

    /// Whether the reading shows that this window has reset: it is gone where the source would
    /// have shown it, or it has a reset of its own that is later than the awaited one. It is
    /// later than the reading as well: vendors give the time of one reset with other fractions
    /// of a second. A window that nobody has used since its reset has no date, so it is gone too.
    fn over(&self, reading: &AccountLimitReading, read_at: i64) -> bool {
        let newer = |reset: i64| reset > self.resets_at && reset > read_at;
        read_at >= self.resets_at
            && match reading
                .windows
                .iter()
                .find(|window| self.is(&window.name, window.model.as_deref()))
            {
                None => self.shown_by(reading.source),
                Some(window) => window
                    .resets_at
                    .as_deref()
                    .is_none_or(|reset| parse_limit_timestamp(reset).is_some_and(newer)),
            }
    }
}

/// The used-up windows and the latest of their resets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Awaited {
    windows: Vec<Window>,
    resets_at: i64,
}

impl Awaited {
    /// `None` without a used-up window, as after a short 429, or when one has no date.
    fn of(reading: &AccountLimitReading) -> Option<Self> {
        let used_up = |window: &&AccountLimitWindow| {
            let used = window.used_percent.as_ref().and_then(|used| used.as_f64());
            window.reached && used.is_none_or(|used| used >= 100.0)
        };
        let mut full: Vec<_> = reading.windows.iter().filter(used_up).collect();
        if full.is_empty() {
            // Codex marks both windows of a limit as reached, whichever of them is.
            full = reading.windows.iter().filter(|one| one.reached).collect();
        }
        let windows = full
            .into_iter()
            .map(|window| {
                Some(Window {
                    name: window.name.clone(),
                    model: window.model.clone(),
                    resets_at: parse_limit_timestamp(window.resets_at.as_deref()?)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let resets_at = windows.iter().map(|window| window.resets_at).max()?;
        Some(Self { windows, resets_at })
    }

    /// These used-up windows of a newer reading, with those of `old` that it does not prove over.
    /// The status line of another session on the account knows nothing of one model's window.
    fn beside(mut self, old: &Self, reading: &AccountLimitReading, read_at: i64) -> Self {
        for window in &old.windows {
            let known = self
                .windows
                .iter()
                .any(|new| new.is(&window.name, window.model.as_deref()));
            if !known && !window.over(reading, read_at) {
                self.resets_at = self.resets_at.max(window.resets_at);
                self.windows.push(window.clone());
            }
        }
        self
    }

    /// Whether the reading is newer than the reset and shows room. A new time of reading proves
    /// nothing by itself, since a reader can repeat figures it has kept: each awaited window has
    /// to be over.
    fn over(&self, reading: &AccountLimitReading) -> bool {
        let Some(read_at) = parse_limit_timestamp(&reading.read_at) else {
            return false;
        };
        // Without the names of the awaited windows, one whose reset has passed can be any of them.
        let kept = |window: &AccountLimitWindow| {
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            self.windows.is_empty() && reset.is_some_and(|reset| reset <= read_at)
        };
        read_at >= self.resets_at
            && reading.verdict != LimitVerdict::Unknown
            && reading
                .windows
                .iter()
                .all(|window| !window.reached && !kept(window))
            && self
                .windows
                .iter()
                .all(|awaited| awaited.over(reading, read_at))
    }
}

/// Whether the reading proves that the reset at `resets_at` has come, where nobody knows any more
/// which windows were used up.
pub(crate) fn proves_reset(reading: &AccountLimitReading, resets_at: i64) -> bool {
    let awaited = Awaited {
        windows: Vec::new(),
        resets_at,
    };
    awaited.over(reading)
}

/// One role at one limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    pub generation: u64,
    /// When the client came to this limit: another turn gives another time.
    pub since: i64,
    /// The generation that came to it, when the session was resumed at it since.
    pub limit_of: Option<u64>,
    /// The reset that generation knew. The reading of that time can be gone.
    known_reset: Option<i64>,
    awaited: Option<Awaited>,
    /// The account was read since, by a reader that shows every window, and none of them is used
    /// up and has a date.
    nothing_awaited: bool,
    /// When the reading that shows room was taken.
    proved_at: Option<i64>,
    due: i64,
    asked: usize,
    asked_since: Option<i64>,
    /// When the second look found it still standing.
    stands_at: Option<i64>,
    pub outcome: Option<Outcome>,
    /// How many lines the person had sent to the terminal by then.
    pub submissions: u64,
    /// Why the core does not restart it, asked again at every look.
    pub obstacle: Option<RestartObstacle>,
    /// When a refused restart is tried again.
    pub retry_at: Option<i64>,
    /// The core is restarting it now.
    pub restarting: bool,
    /// How often its client was asked in vain whether the plan pays, and since when.
    payer_asked: usize,
    payer_since: Option<i64>,
    /// The account whose client is asked again.
    payer_of: Option<String>,
}

impl Standing {
    pub(crate) fn new(generation: u64, since: i64) -> Self {
        Self {
            generation,
            since,
            limit_of: None,
            known_reset: None,
            awaited: None,
            nothing_awaited: false,
            proved_at: None,
            due: since,
            asked: 0,
            asked_since: None,
            stands_at: None,
            outcome: None,
            submissions: 0,
            obstacle: None,
            retry_at: None,
            payer_asked: 0,
            payer_since: None,
            payer_of: None,
            restarting: false,
        }
    }

    /// A session that was resumed at the limit it had come to before.
    pub(crate) fn carried(generation: u64, limit: &CarriedLimit) -> Self {
        Self {
            limit_of: Some(limit.generation),
            known_reset: Some(limit.resets_at),
            ..Self::new(generation, limit.since)
        }
    }

    /// As if the proof and the last refusal had come `by` earlier.
    #[cfg(test)]
    pub(crate) fn age_proof(&mut self, by: i64) {
        self.proved_at = self.proved_at.map(|at| at - by);
        self.retry_at = self.retry_at.map(|at| at - by);
    }

    pub(crate) fn proved(&self) -> bool {
        self.proved_at.is_some()
    }

    /// Takes in the account's stored reading. Says whether the account has to be read now.
    pub(crate) fn look(&mut self, reading: Option<&AccountLimitReading>, at: i64) -> bool {
        if self.proved_at.is_some() {
            return false;
        }
        // An older reading knows nothing of this limit.
        let known = reading
            .and_then(|reading| Some((reading, parse_limit_timestamp(&reading.read_at)?)))
            .filter(|(_, read_at)| *read_at >= self.since);
        if self.awaited.is_none()
            && let Some(resets_at) = self.known_reset
        {
            let awaited = known
                .and_then(|(reading, _)| Awaited::of(reading))
                .unwrap_or(Awaited {
                    windows: Vec::new(),
                    resets_at,
                });
            self.due = awaited.resets_at;
            self.awaited = Some(awaited);
        }
        if let Some((reading, read_at)) = known {
            if self.awaited.as_ref().is_some_and(|one| one.over(reading)) {
                // The minute of an agent that was resumed since begins now.
                self.proved_at = Some(self.known_reset.map_or(read_at, |_| at));
                return false;
            }
            // The vendor can move a reset, or a longer window can be used up as well. A date
            // that has passed is the old one again.
            let next = match (Awaited::of(reading), &self.awaited) {
                (Some(next), Some(old)) => (next.resets_at > at)
                    .then(|| next.beside(old, reading, read_at))
                    .filter(|next| next != old),
                (next, _) => next,
            };
            if let Some(next) = next {
                self.due = next.resets_at;
                self.asked = 0;
                self.asked_since = None;
                self.awaited = Some(next);
            }
        }
        // A status line answers nothing here: it has no windows of single models, and an idle
        // session paints it again with the figures from before the reset.
        self.nothing_awaited |= known.is_some_and(|(reading, _)| {
            reading.source != LimitSource::ClaudeStatusline
                && reading.verdict != LimitVerdict::Unknown
        });
        !(self.awaited.is_none() && self.nothing_awaited) && self.may_ask(at)
    }

    /// Whether the account may be read again now.
    pub(crate) fn may_ask(&self, at: i64) -> bool {
        at >= self.due
            && self
                .asked_since
                .is_none_or(|since| at.saturating_sub(since) < GIVE_UP_MS)
    }

    /// Whether the role waits after its reset for the client to say who pays for the next turn.
    pub(crate) fn awaits_payer(&self) -> bool {
        self.stands_at.is_some()
            && (self.outcome == Some(Outcome::Held)
                || self.obstacle == Some(RestartObstacle::NoReading))
    }

    /// The client did not say that the plan pays for the next turn. It is asked again as a reading
    /// that did not decide, and after a day no more.
    /// Only one whose client was `silent` waits for the answer to another agent: whoever has heard
    /// that the plan does not pay has had its own.
    pub(crate) fn asks_payer_again(&mut self, account: &str, silent: bool, at: i64) {
        self.payer_of = silent.then(|| account.to_owned());
        let since = *self.payer_since.get_or_insert(at);
        let delay = PROBE_DELAYS_MS[self.payer_asked.min(PROBE_DELAYS_MS.len() - 1)];
        self.payer_asked += 1;
        let given_up = at.saturating_sub(since) >= GIVE_UP_MS;
        self.retry_at = Some(if given_up { i64::MAX } else { at + delay });
    }

    /// The client has answered another agent of this account: this one looks at once.
    pub(crate) fn payer_answers(&mut self, account: &str) {
        if self.payer_of.as_deref() == Some(account) {
            self.payer_of = None;
            self.retry_at = None;
        }
    }

    /// Whether the client was asked in vain and is not asked again yet.
    pub(crate) fn payer_waits(&self, at: i64) -> bool {
        self.payer_asked > 0 && self.retry_at.is_some_and(|retry_at| at < retry_at)
    }

    /// The last reading decides without a new one. When it shows no room `until` a reset, the
    /// account is read again only then, with the short delays from the start. Room that came
    /// before that reset leaves nothing to wait for.
    pub(crate) fn answered(&mut self, until: Option<i64>, at: i64) {
        self.asked_since = None;
        if let Some(until) = until {
            self.asked = 0;
            self.due = until;
        } else {
            self.due = self.due.min(at.saturating_add(PROBE_DELAYS_MS[0]));
        }
    }

    /// The account was asked at `at`, whatever came of it.
    pub(crate) fn asked(&mut self, at: i64, min_interval: i64) {
        let delay = PROBE_DELAYS_MS[self.asked.min(PROBE_DELAYS_MS.len() - 1)];
        self.asked_since.get_or_insert(at);
        self.asked += 1;
        self.due = at.saturating_add(delay.max(min_interval));
    }

    /// The reset, once the client has had its time to go on by itself.
    pub(crate) fn over(&self, at: i64) -> Option<i64> {
        let proved_at = self.proved_at?;
        (at.saturating_sub(proved_at) >= GOES_ON_BOUND).then_some(self.awaited.as_ref()?.resets_at)
    }

    /// The second look: whether the role is found standing for the first time. `busy` says that a
    /// move or a handover has it now.
    pub(crate) fn still_stands(&mut self, busy: bool, at: i64) -> bool {
        if self.stands_at.is_some() || busy || self.over(at).is_none() {
            return false;
        }
        self.stands_at = Some(at);
        true
    }

    /// The hold is over, and the account has no room all the same: a session that went on there
    /// used up the new window. Then the wait begins again with the reset of the newest reading.
    /// Without such a reset there is nothing to await, and the person keeps the wait.
    pub(crate) fn starts_over(&mut self, reading: Option<&AccountLimitReading>, at: i64) -> bool {
        if self.outcome != Some(Outcome::Held) {
            return false;
        }
        let mut again = Self {
            limit_of: self.limit_of,
            ..Self::new(self.generation, self.since)
        };
        again.look(reading, at);
        let awaits = again.awaited.is_some();
        if awaits {
            *self = again;
        }
        awaits
    }

    /// The reset, once the second look found the role standing after it.
    pub(crate) fn stood(&self) -> Option<i64> {
        self.stands_at.and_then(|_| self.resets_at())
    }

    pub(crate) fn resets_at(&self) -> Option<i64> {
        self.awaited.as_ref().map(|awaited| awaited.resets_at)
    }

    /// The reset and the time of the second look, while nothing has come of it yet or once the
    /// hold that kept the line back is over. `held` says that the account is on hold now, or that
    /// nobody has said who pays there.
    pub(crate) fn undecided(&self, held: bool) -> Option<(i64, i64)> {
        let open = match self.outcome {
            None => true,
            Some(Outcome::Held) => !held,
            Some(Outcome::Told | Outcome::Waits) => false,
        };
        if !open {
            return None;
        }
        Some((self.awaited.as_ref()?.resets_at, self.stands_at?))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Number, json};

    use super::*;
    use crate::supervisor::timestamp;
    use LimitSource::{ClaudeStatusline, ClaudeUsageControl, CodexAppServer};

    const LIMIT: i64 = 1_797_000_000_000;
    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;
    const RESET: i64 = LIMIT + HOUR;
    const WEEK: i64 = LIMIT + 72 * HOUR;

    fn window(name: &str, used: u32, resets_at: Option<i64>) -> AccountLimitWindow {
        AccountLimitWindow {
            name: name.into(),
            model: None,
            used_percent: Some(Number::from(used)),
            resets_at: resets_at.map(timestamp),
            window_minutes: None,
            reached: used == 100,
        }
    }

    fn reading(
        source: LimitSource,
        read_at: i64,
        windows: Vec<AccountLimitWindow>,
    ) -> AccountLimitReading {
        crate::accounts::limits::Policy::default().reading(source, windows, true, read_at)
    }

    /// The five-hour window as Claude Code's own report has it.
    fn five_hour(read_at: i64, used: u32, resets_at: Option<i64>) -> AccountLimitReading {
        let window = window("five_hour", used, resets_at);
        reading(ClaudeUsageControl, read_at, vec![window])
    }

    /// Stands at a five-hour limit that ends at `RESET`.
    fn standing() -> Standing {
        let mut standing = Standing::new(1, LIMIT);
        assert!(standing.look(None, LIMIT), "the limit is read at once");
        standing.asked(LIMIT, MINUTE);
        assert!(!standing.look(Some(&five_hour(LIMIT + 1, 100, Some(RESET))), LIMIT + 1));
        standing
    }

    #[test]
    fn a_later_window_after_the_reset_is_proof_and_the_agent_has_a_minute() {
        let mut standing = standing();
        let stored = five_hour(LIMIT + 1, 100, Some(RESET));
        assert!(!standing.look(Some(&stored), RESET - 1));
        assert!(
            standing.look(Some(&stored), RESET),
            "read from the reset on"
        );
        let read_at = RESET + 1000;
        assert!(!standing.look(
            Some(&five_hour(read_at, 2, Some(RESET + 5 * HOUR))),
            read_at
        ));
        assert_eq!(standing.over(read_at + GOES_ON_BOUND - 1), None);
        assert_eq!(standing.over(read_at + GOES_ON_BOUND), Some(RESET));
        // A move has it at the second look, and then it is told of once.
        assert!(!standing.still_stands(false, read_at + GOES_ON_BOUND - 1));
        assert!(!standing.still_stands(true, read_at + GOES_ON_BOUND));
        assert!(standing.still_stands(false, read_at + GOES_ON_BOUND + 1));
        assert!(!standing.still_stands(false, read_at + GOES_ON_BOUND + 2));
    }

    #[test]
    fn room_that_comes_before_the_awaited_reset_is_read_again_within_a_minute() {
        let mut standing = standing();
        standing.answered(Some(WEEK), RESET);
        assert!(!standing.may_ask(WEEK - 1));
        assert!(standing.may_ask(WEEK));
        standing.answered(None, RESET);
        assert!(!standing.may_ask(RESET + MINUTE - 1));
        assert!(standing.may_ask(RESET + MINUTE));
    }

    #[test]
    fn the_same_figures_with_a_newer_time_of_reading_prove_nothing() {
        for used in [100, 40] {
            let mut standing = standing();
            for minute in 0..5 {
                let at = RESET + minute * MINUTE;
                standing.look(Some(&five_hour(at, used, Some(RESET))), at);
            }
            assert_eq!(standing.over(RESET + 2 * HOUR), None, "{used}%");
        }
    }

    #[test]
    fn the_old_reset_with_other_fractions_of_a_second_is_no_proof() {
        let mut standing = standing();
        for (read_at, reset) in [(RESET, RESET), (RESET + 900, RESET + 400)] {
            standing.look(Some(&five_hour(read_at, 40, Some(reset))), read_at);
        }
        assert_eq!(standing.over(RESET + HOUR), None);
    }

    #[test]
    fn a_window_that_is_gone_is_proof() {
        let week = window("seven_day", 40, Some(WEEK));
        let at = RESET + 1;
        for after in [
            reading(ClaudeUsageControl, at, vec![week.clone()]),
            reading(ClaudeStatusline, at, vec![week.clone()]),
            // Nobody has used it since: Claude reports it empty and without a date.
            reading(
                ClaudeUsageControl,
                at,
                vec![window("five_hour", 0, None), week],
            ),
        ] {
            let mut standing = standing();
            assert!(!standing.look(Some(&after), at));
            assert_eq!(standing.over(at + GOES_ON_BOUND), Some(RESET));
        }
    }

    #[test]
    fn a_reading_that_failed_or_came_before_the_reset_is_no_proof() {
        let mut standing = standing();
        let early = five_hour(RESET - 1, 0, None);
        assert!(!standing.look(Some(&early), RESET - 1));
        // Codex gives an empty reading when it could not answer.
        let empty = reading(CodexAppServer, RESET + 1, vec![]);
        assert!(standing.look(Some(&empty), RESET + 1));
        assert_eq!(standing.over(RESET + HOUR), None);
    }

    #[test]
    fn a_second_window_that_is_still_full_moves_the_wait() {
        let mut standing = standing();
        let at = RESET + 1;
        let both = |used, at, week_used, week| {
            let windows = vec![
                window("five_hour", used, Some(at + 5 * HOUR)),
                window("seven_day", week_used, Some(week)),
            ];
            reading(ClaudeUsageControl, at, windows)
        };
        assert!(!standing.look(Some(&both(1, at, 100, WEEK)), at));
        assert!(!standing.look(Some(&both(1, at, 100, WEEK)), WEEK - 1));
        // The vendor moves that one too.
        let later = WEEK + HOUR;
        assert!(!standing.look(Some(&both(1, WEEK, 100, later)), WEEK));
        assert!(standing.look(Some(&both(1, WEEK, 100, later)), later));
        assert!(!standing.look(Some(&both(1, later, 0, later + WEEK)), later));
        assert_eq!(standing.over(later + GOES_ON_BOUND), Some(later));
    }

    #[test]
    fn a_limit_without_a_used_up_window_or_a_date_has_nothing_to_prove() {
        for after in [
            five_hour(LIMIT + 1, 60, Some(RESET)),
            five_hour(LIMIT + 1, 100, None),
        ] {
            let mut standing = Standing::new(1, LIMIT);
            assert!(!standing.look(Some(&after), LIMIT + 1));
            assert!(!standing.look(Some(&after), LIMIT + 30 * HOUR));
            assert_eq!(standing.over(LIMIT + 30 * HOUR), None);
        }
    }

    #[test]
    fn a_reading_from_before_the_limit_is_not_taken() {
        let mut standing = Standing::new(1, LIMIT);
        assert!(standing.look(Some(&five_hour(LIMIT - 1, 99, Some(RESET))), LIMIT));
    }

    #[test]
    fn readings_that_do_not_decide_are_repeated_ever_less_and_for_a_day() {
        let mut standing = standing();
        let old = five_hour(LIMIT + 1, 100, Some(RESET));
        let mut at = RESET;
        for delay in [1, 5, 15, 15] {
            assert!(standing.look(Some(&old), at));
            standing.asked(at, 1000);
            at += delay * MINUTE;
            assert!(!standing.look(Some(&old), at - 1));
        }
        assert!(standing.look(Some(&old), RESET + GIVE_UP_MS - 1));
        assert!(!standing.look(Some(&old), RESET + GIVE_UP_MS));
        // Somebody else's session can still bring the proof.
        let late = RESET + GIVE_UP_MS + 1;
        standing.look(Some(&five_hour(late, 5, Some(late + HOUR))), late);
        assert_eq!(standing.over(late + GOES_ON_BOUND), Some(RESET));
    }

    #[test]
    fn who_pays_is_asked_once_for_all_agents_of_an_account_ever_less_and_for_a_day() {
        let standings = Standings::default();
        let asks = |account: &str, begins, at| standings.asks_who_pays(account, begins, at);
        let mut at = RESET;
        for delay in [1, 5, 15, 15] {
            assert!(asks("one", true, at));
            // Another agent of the account has begun to wait meanwhile.
            assert!(!asks("one", true, at));
            at += delay * MINUTE;
            assert!(!asks("one", false, at - 1));
        }
        assert!(
            asks("two", true, at),
            "another account has its own question"
        );
        assert!(asks("one", false, RESET + GIVE_UP_MS - 1));
        let late = RESET + GIVE_UP_MS + HOUR;
        assert!(!asks("one", false, late));
        // An agent that begins to wait after that day is a new reason to ask.
        assert!(asks("one", true, late));
        // Once the client has said it, the next time begins anew.
        standings.payer_told("one");
        assert!(asks("one", false, late + 1));
    }

    #[test]
    fn a_status_line_is_no_word_on_the_window_of_one_model() {
        let mut opus = window("seven_day_scoped.1", 100, Some(RESET));
        opus.model = Some("Opus".into());
        let mut standing = Standing::new(1, LIMIT);
        let limited = reading(
            ClaudeUsageControl,
            LIMIT + 1,
            vec![window("five_hour", 10, Some(RESET + HOUR)), opus.clone()],
        );
        assert!(!standing.look(Some(&limited), LIMIT + 1));
        let at = RESET + 1;
        let line = reading(
            ClaudeStatusline,
            at,
            vec![window("five_hour", 10, Some(RESET + HOUR))],
        );
        assert!(
            standing.look(Some(&line), at),
            "the account is read beside it"
        );
        assert_eq!(standing.over(at + HOUR), None);
        // Another model's window took its place in the reading.
        let mut sonnet = window("seven_day_scoped.1", 5, Some(WEEK));
        sonnet.model = Some("Sonnet".into());
        opus.name = "seven_day_scoped.2".into();
        opus.used_percent = Some(Number::from(0));
        opus.reached = false;
        opus.resets_at = Some(timestamp(WEEK));
        let after = reading(ClaudeUsageControl, at, vec![sonnet, opus]);
        assert!(!standing.look(Some(&after), at));
        assert_eq!(standing.over(at + GOES_ON_BOUND), Some(RESET));
    }

    fn opus(used: u32, resets_at: i64) -> AccountLimitWindow {
        let mut opus = window("seven_day_scoped.1", used, Some(resets_at));
        opus.model = Some("Opus".into());
        opus
    }

    /// Another session on the account uses up its five hours while the role stands at the limit
    /// of its model.
    #[test]
    fn a_status_line_adds_its_window_and_drops_none_that_it_cannot_show() {
        let mut standing = Standing::new(1, LIMIT);
        let limited = vec![window("five_hour", 10, Some(RESET)), opus(100, WEEK)];
        let limited = reading(ClaudeUsageControl, LIMIT + 1, limited);
        assert!(!standing.look(Some(&limited), LIMIT + 1));
        let line = |at, used, reset| {
            let windows = vec![window("five_hour", used, Some(reset))];
            reading(ClaudeStatusline, at, windows)
        };
        let full = line(LIMIT + 2, 100, RESET);
        assert!(!standing.look(Some(&full), LIMIT + 2));
        assert_eq!(standing.resets_at(), Some(WEEK));
        for at in [RESET + 1, WEEK - 1] {
            let after = line(at, 2, at + 5 * HOUR);
            assert!(!standing.look(Some(&after), at));
            assert_eq!(standing.over(at + GOES_ON_BOUND), None);
        }
        let at = WEEK + 1;
        assert!(standing.look(Some(&line(at, 2, at + 5 * HOUR)), at));
        assert_eq!(standing.over(at + HOUR), None);
        let both = vec![
            window("five_hour", 2, Some(at + 5 * HOUR)),
            opus(0, at + WEEK),
        ];
        assert!(!standing.look(Some(&reading(ClaudeUsageControl, at, both)), at));
        assert_eq!(standing.over(at + GOES_ON_BOUND), Some(WEEK));
    }

    #[test]
    fn a_status_line_painted_again_with_the_old_figures_does_not_end_the_readings() {
        let mut standing = standing();
        let old = |at| {
            let windows = vec![window("five_hour", 100, Some(RESET))];
            reading(ClaudeStatusline, at, windows)
        };
        let mut at = RESET + 1;
        for delay in [1, 5, 15, 15] {
            assert!(standing.look(Some(&old(at)), at), "asked although it spoke");
            standing.asked(at, MINUTE);
            at += delay * MINUTE;
            assert!(!standing.look(Some(&old(at - 1)), at - 1));
        }
        assert_eq!(standing.over(at + HOUR), None);
        let after = five_hour(at, 2, Some(at + 5 * HOUR));
        assert!(!standing.look(Some(&after), at));
        assert_eq!(standing.over(at + GOES_ON_BOUND), Some(RESET));
    }

    /// The role's own status line can come before the first look, and does not show the window
    /// of its model.
    #[test]
    fn a_status_line_with_room_does_not_say_that_there_is_nothing_to_await() {
        let line = |at| {
            let windows = vec![window("five_hour", 10, Some(RESET))];
            reading(ClaudeStatusline, at, windows)
        };
        let read = |windows| {
            let mut standing = Standing::new(1, LIMIT);
            assert!(standing.look(Some(&line(LIMIT + 1)), LIMIT + 1));
            standing.asked(LIMIT + 1, MINUTE);
            let read = reading(ClaudeUsageControl, LIMIT + 2, windows);
            assert!(!standing.look(Some(&read), LIMIT + 2));
            standing
        };
        let mut limited = read(vec![window("five_hour", 10, Some(RESET)), opus(100, WEEK)]);
        assert_eq!(limited.resets_at(), Some(WEEK));
        assert!(limited.look(Some(&line(WEEK)), WEEK));
        // A short 429: the account was read, and the next status line does not ask again.
        let mut short = read(vec![window("five_hour", 10, Some(RESET))]);
        assert!(!short.look(Some(&line(LIMIT + HOUR)), LIMIT + HOUR));
    }

    /// Codex marks both windows as reached when one of them is.
    #[test]
    fn codex_waits_for_the_window_that_is_used_up() {
        let pair = |first: u32, first_reset, second_reset, reached| {
            let mut windows = vec![
                window("codex.primary", first, Some(first_reset)),
                window("codex.secondary", 40, Some(second_reset)),
            ];
            windows.iter_mut().for_each(|one| one.reached = reached);
            windows
        };
        let mut standing = Standing::new(1, LIMIT);
        let limited = reading(CodexAppServer, LIMIT + 1, pair(100, RESET, WEEK, true));
        assert!(!standing.look(Some(&limited), LIMIT + 1));
        assert!(standing.look(Some(&limited), RESET));
        let after = reading(
            CodexAppServer,
            RESET,
            pair(0, RESET + 5 * HOUR, WEEK, false),
        );
        assert!(!standing.look(Some(&after), RESET));
        assert_eq!(standing.over(RESET + GOES_ON_BOUND), Some(RESET));
    }

    #[test]
    fn readings_come_from_the_stored_form() {
        let stored = json!({
            "source": "claude_usage_control", "read_at": timestamp(RESET), "verdict": "room",
            "windows": [{"name": "five_hour", "used_percent": 0, "resets_at": null,
                         "window_minutes": 300, "reached": false}],
        });
        let mut standing = standing();
        standing.look(Some(&serde_json::from_value(stored).unwrap()), RESET);
        assert_eq!(standing.over(RESET + GOES_ON_BOUND), Some(RESET));
    }
}
