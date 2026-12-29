//! When a role that stands at its limit is known to have room again
//! (docs/contracts/recovery.md, a role that stands at its limit). A reading proves it, never the
//! clock. Nothing here is stored: no standing role outlives the core. Whether adehq went on for
//! room before comes from the recovery history.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use uuid::Uuid;

use crate::{
    claude::CarriedLimit,
    store::HistoryRow,
    wire::{
        accounts::{
            AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict, PaidElsewhere,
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

impl Standings {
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
    /// The same while its client does not say who is signed in: it is asked again (`retry_at`).
    Unanswered,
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
    fn over(&self, reading: &AccountLimitReading, evidence_at: i64, sample: i64) -> bool {
        let newer = |reset: i64| reset > self.resets_at && reset > sample;
        evidence_at >= self.resets_at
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
    fn beside(
        mut self,
        old: &Self,
        reading: &AccountLimitReading,
        evidence_at: i64,
        sample: i64,
    ) -> Self {
        for window in &old.windows {
            let known = self
                .windows
                .iter()
                .any(|new| new.is(&window.name, window.model.as_deref()));
            if !known && !window.over(reading, evidence_at, sample) {
                self.resets_at = self.resets_at.max(window.resets_at);
                self.windows.push(window.clone());
            }
        }
        self
    }

    /// Whether the reading is newer than the reset and shows room. A new time of reading proves
    /// nothing by itself, since a reader can repeat figures it has kept: each awaited window has
    /// to be over.
    fn over(&self, reading: &AccountLimitReading, evidence_at: i64) -> bool {
        let Some(read_at) = parse_limit_timestamp(&reading.read_at) else {
            return false;
        };
        // Without the names of the awaited windows, one whose reset has passed can be any of them.
        let kept = |window: &AccountLimitWindow| {
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            self.windows.is_empty() && reset.is_some_and(|reset| reset <= read_at)
        };
        let can_prove = !self.windows.is_empty() || evidence_at >= self.resets_at;
        can_prove
            && reading.verdict != LimitVerdict::Unknown
            && reading
                .windows
                .iter()
                .all(|window| !window.reached && !kept(window))
            && self
                .windows
                .iter()
                .all(|awaited| awaited.over(reading, evidence_at, read_at))
    }
}

fn used_up(window: &AccountLimitWindow) -> bool {
    let used = window.used_percent.as_ref().and_then(|used| used.as_f64());
    window.reached || used.is_some_and(|used| used >= 100.0)
}

/// The latest reset of the used-up windows; `None` where one of them has no date.
fn used_up_reset(reading: &AccountLimitReading) -> Option<i64> {
    let full = reading.windows.iter().filter(|window| used_up(window));
    let resets = full.map(|window| parse_limit_timestamp(window.resets_at.as_deref()?));
    resets.collect::<Option<Vec<_>>>()?.into_iter().max()
}

/// Whether the reading is whole and no window of it is used up. A window whose own reset has
/// passed makes it a copy that the reader kept, which shows nothing.
pub(crate) fn shows_room(reading: &AccountLimitReading, read_at: i64) -> bool {
    !reading.incomplete
        && !reading.windows.is_empty()
        && reading.windows.iter().all(|window| {
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            window.used_percent.is_some()
                && !used_up(window)
                && reset.is_none_or(|reset| reset > read_at)
        })
}

/// The numbers came from a session of the account and not as the answer to a question.
pub(crate) fn told_by_session(reading: &AccountLimitReading) -> bool {
    matches!(
        reading.source,
        LimitSource::ClaudeStatusline | LimitSource::QwenQuotaError
    )
}

/// An undated stop needs a new answer from the account's reader.
pub(crate) fn room_after_stop(
    reading: &AccountLimitReading,
    evidence_at: Option<i64>,
    since: i64,
) -> bool {
    evidence_at.is_some_and(|at| at > since)
        && reading.verdict != LimitVerdict::Unknown
        && !told_by_session(reading)
        && parse_limit_timestamp(&reading.read_at).is_some_and(|sample| shows_room(reading, sample))
}

/// Whether the reading proves that the reset at `resets_at` has come, where nobody knows any more
/// which windows were used up.
pub(crate) fn proves_reset(
    reading: &AccountLimitReading,
    answer_at: Option<i64>,
    resets_at: i64,
) -> bool {
    let awaited = Awaited {
        windows: Vec::new(),
        resets_at,
    };
    answer_at.is_some_and(|answer_at| awaited.over(reading, answer_at))
}

/// The dated limit from a reading taken since the session reached its limit.
pub(crate) fn read_reset(reading: &AccountLimitReading, since: i64) -> Option<i64> {
    let at = parse_limit_timestamp(&reading.read_at)?;
    (at >= since).then_some(())?;
    // A Codex quota reply can report 100% without naming a reached limit.
    Awaited::of(reading)
        .map(|awaited| awaited.resets_at)
        .or_else(|| used_up_reset(reading))
        .filter(|reset| *reset > at)
}

/// A full Claude window can date a later stop while its reset is still ahead of both.
pub(crate) fn claude_read_reset(reading: &AccountLimitReading, since: i64) -> Option<i64> {
    let at = parse_limit_timestamp(&reading.read_at)?;
    used_up_reset(reading).filter(|reset| *reset > at.max(since))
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
    /// When the account's own answer showed room and that alone ended the limit, with no awaited
    /// reset over.
    room_at: Option<i64>,
    /// When the account's own answer last showed a window used up.
    full_at: Option<i64>,
    /// The reset of the window that showed used up after a refused go: asked about from then on.
    full_until: Option<i64>,
    /// adehq went on for room before, and no turn has ended well since.
    pub spent: bool,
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
    /// What pays there in place of the plan, where that kept the agent from going on.
    pub paid_elsewhere: Option<PaidElsewhere>,
    /// When a refused restart is tried again, or a silent client is asked again.
    pub retry_at: Option<i64>,
    /// The core is restarting it now.
    pub restarting: bool,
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
            room_at: None,
            full_at: None,
            full_until: None,
            spent: false,
            due: since,
            asked: 0,
            asked_since: None,
            stands_at: None,
            outcome: None,
            submissions: 0,
            obstacle: None,
            paid_elsewhere: None,
            retry_at: None,
            restarting: false,
        }
    }

    /// A session that was resumed at the limit it had come to before.
    pub(crate) fn carried(generation: u64, limit: &CarriedLimit) -> Self {
        Self {
            limit_of: Some(limit.generation),
            known_reset: limit.resets_at,
            ..Self::new(generation, limit.since)
        }
    }

    /// As if the proof and the last refusal had come `by` earlier.
    #[cfg(test)]
    pub(crate) fn age_proof(&mut self, by: i64) {
        self.proved_at = self.proved_at.map(|at| at - by);
        self.retry_at = self.retry_at.map(|at| at - by);
    }

    /// As if the account had last been asked `by` earlier.
    #[cfg(test)]
    pub(crate) fn age_asks(&mut self, by: i64) {
        self.due -= by;
        self.asked_since = self.asked_since.map(|at| at - by);
    }

    pub(crate) fn proved(&self) -> bool {
        self.proved_at.is_some()
    }

    /// Takes in the account's stored reading. Says whether the account has to be read now.
    pub(crate) fn observe(
        &mut self,
        reading: Option<&AccountLimitReading>,
        evidence_at: Option<i64>,
        at: i64,
    ) -> bool {
        let known = reading
            .and_then(|reading| {
                let sample = parse_limit_timestamp(&reading.read_at)?;
                Some((reading, sample, evidence_at?))
            })
            .filter(|(_, _, evidence)| *evidence >= self.since);
        // A status line has no windows of single models, and an idle session paints it again with
        // old figures: only the account's own answer says that a window is used up, or none is.
        let own = known.filter(|(reading, _, _)| {
            reading.source != LimitSource::ClaudeStatusline
                && reading.verdict != LimitVerdict::Unknown
        });
        let full = own.filter(|(reading, _, _)| reading.windows.iter().any(used_up));
        let room = own.filter(|(reading, sample, evidence)| {
            if self.known_reset.is_none() {
                room_after_stop(reading, Some(*evidence), self.since)
            } else {
                shows_room(reading, *sample)
            }
        });
        if self.proved_at.is_some() {
            // adehq does not go on for this room. A used-up window and room after it are a new end
            // of the limit.
            if self.refused_again() {
                if let Some((reading, _, read_at)) = full {
                    self.full_at = Some(read_at);
                    // The room after that window is asked for from its reset on.
                    let reset = used_up_reset(reading);
                    // As at the limit, a date that has passed is the old one again: vendors give
                    // the time of one reset with other fractions of a second.
                    let passed =
                        self.full_until.is_some() && reset.is_some_and(|reset| reset <= at);
                    if reset != self.full_until && !passed {
                        self.full_until = reset;
                        self.due = reset.unwrap_or(self.due);
                        self.asked = 0;
                        self.asked_since = None;
                    }
                } else if let Some((_, _, read_at)) = room
                    && self.full_at.is_some_and(|full_at| read_at > full_at)
                {
                    self.room_at = Some(read_at);
                    self.outcome = None;
                }
            }
            return self.refused_again() && self.full_until.is_some() && self.may_ask(at);
        }
        if let Some((_, _, read_at)) = full {
            self.full_at = Some(read_at);
        }
        if self.awaited.is_none()
            && let Some(resets_at) = self.known_reset
        {
            let awaited = known
                .and_then(|(reading, _, _)| Awaited::of(reading))
                .unwrap_or(Awaited {
                    windows: Vec::new(),
                    resets_at,
                });
            self.due = awaited.resets_at;
            self.awaited = Some(awaited);
        }
        if let Some((reading, sample, evidence)) = known {
            if self
                .awaited
                .as_ref()
                .is_some_and(|one| one.over(reading, evidence))
            {
                // The minute of an agent that was resumed since begins now.
                self.proved_at = Some(self.known_reset.map_or(sample, |_| at));
                return false;
            }
            // The vendor can move a reset, or a longer window can be used up as well. A date
            // that has passed is the old one again.
            let next = match (Awaited::of(reading), &self.awaited) {
                (Some(next), Some(old)) => (next.resets_at > at)
                    .then(|| next.beside(old, reading, evidence, sample))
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
        // Room in the account's own answer ends the limit, whatever was awaited: the window just
        // reset, the person reset it, or the refusal was a short one.
        // Where adehq has gone on for room before, a reset that the stop names is awaited still.
        let named = self.spent && self.awaited.is_some() && self.full_at.is_none();
        if let Some((_, sample, evidence)) = room.filter(|_| !named) {
            self.proved_at = Some(self.known_reset.map_or(sample, |_| at));
            self.room_at = Some(evidence);
            return false;
        }
        // Only a used-up window without a date leaves nothing to ask for. An answer that proves
        // nothing in another way, a partial or a kept one, is asked for again.
        self.nothing_awaited |=
            full.is_some_and(|(reading, _, _)| used_up_reset(reading).is_none());
        !(self.awaited.is_none() && self.nothing_awaited) && self.may_ask(at)
    }

    /// Room alone ended this limit, adehq went on for room before, and no used-up window has
    /// shown since: the person keeps the button, and adehq does not go on by itself.
    pub(crate) fn refused_again(&self) -> bool {
        self.spent
            && self
                .room_at
                .is_some_and(|room| self.full_at.is_none_or(|full| full >= room))
    }

    /// Whether room alone ended this limit, with no awaited reset over.
    pub(crate) fn by_room(&self) -> bool {
        self.room_at.is_some()
    }

    /// Whether the account may be read again now.
    pub(crate) fn may_ask(&self, at: i64) -> bool {
        at >= self.due
            && self
                .asked_since
                .is_none_or(|since| at.saturating_sub(since) < GIVE_UP_MS)
    }

    /// The last reading decides without a new one. When it shows no room `until` a reset, the
    /// account is read again only then, with the short delays from the start. Room that came
    /// before that reset leaves nothing to wait for.
    pub(crate) fn answered(&mut self, until: Option<i64>, at: i64) {
        // After a refused go the times of the asking are those that `look` set, with their end.
        if self.refused_again() {
            return;
        }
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
        (at.saturating_sub(proved_at) >= GOES_ON_BOUND).then_some(self.resets_at()?)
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
    pub(crate) fn starts_over(
        &mut self,
        reading: Option<&AccountLimitReading>,
        answer_at: Option<i64>,
        at: i64,
    ) -> bool {
        if self.outcome != Some(Outcome::Held) {
            return false;
        }
        let mut again = Self {
            limit_of: self.limit_of,
            spent: self.spent,
            ..Self::new(self.generation, self.since)
        };
        again.observe(reading, answer_at, at);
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

    /// The reset that ended the limit or that is awaited. Where room alone ended it, the time of
    /// the answer that showed it.
    pub(crate) fn resets_at(&self) -> Option<i64> {
        self.room_at
            .or_else(|| self.awaited.as_ref().map(|awaited| awaited.resets_at))
    }

    /// The reset and the time of the second look, while nothing has come of it yet, once the hold that
    /// kept the line back is over, or when a silent client is asked again. `held` says that the
    /// account is on hold now.
    pub(crate) fn undecided(&self, held: bool, at: i64) -> Option<(i64, i64)> {
        let open = match self.outcome {
            None => true,
            Some(Outcome::Held) => !held,
            Some(Outcome::Unanswered) => self.retry_at.is_none_or(|retry_at| at >= retry_at),
            Some(Outcome::Told | Outcome::Waits) => false,
        };
        if !open {
            return None;
        }
        Some((self.resets_at()?, self.stands_at?))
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

    impl Standing {
        fn look(&mut self, reading: Option<&AccountLimitReading>, at: i64) -> bool {
            let asked_at = reading.and_then(|one| parse_limit_timestamp(&one.read_at));
            self.observe(reading, asked_at, at)
        }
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
    fn a_numeric_full_answer_only_dates_the_stop_with_an_upcoming_reset() {
        let mut full = window("codex.primary", 100, Some(RESET));
        full.reached = false;
        let fresh = reading(CodexAppServer, LIMIT + 1, vec![full.clone()]);
        assert_eq!(read_reset(&fresh, LIMIT), Some(RESET));
        let stale = reading(CodexAppServer, RESET + 1, vec![full]);
        assert_eq!(read_reset(&stale, LIMIT), None);
    }

    #[test]
    fn a_fresh_service_sample_cannot_make_an_older_claude_question_prove_the_reset() {
        let mut standing = standing();
        let at = RESET + 1000;
        let room = five_hour(at, 20, Some(RESET + HOUR));
        assert!(standing.observe(Some(&room), Some(LIMIT - 1), at));
        assert!(!standing.proved());
        assert!(!standing.observe(Some(&room), Some(RESET + 1), at));
        assert!(standing.proved());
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
    fn a_status_line_missing_the_window_before_its_reset_is_no_proof() {
        let mut standing = standing();
        let at = RESET - 1;
        let line = reading(
            ClaudeStatusline,
            at,
            vec![window("seven_day", 20, Some(WEEK))],
        );
        standing.observe(Some(&line), Some(at), at);
        assert!(
            !standing.proved(),
            "the old status line must not end the wait"
        );
    }

    #[test]
    fn a_reading_that_failed_or_came_before_the_reset_is_no_proof() {
        let mut standing = standing();
        let early = reading(
            ClaudeStatusline,
            RESET - 1,
            vec![window("five_hour", 0, None)],
        );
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
        let afters = [five_hour(LIMIT + 1, 100, None)];
        for after in afters {
            let mut standing = Standing::new(1, LIMIT);
            assert!(!standing.look(Some(&after), LIMIT + 1));
            assert!(!standing.look(Some(&after), LIMIT + 30 * HOUR));
            assert_eq!(standing.over(LIMIT + 30 * HOUR), None);
        }
    }

    #[test]
    fn room_in_the_accounts_own_answer_ends_a_limit_that_awaits_nothing() {
        let mut standing = Standing::new(1, LIMIT);
        let after = five_hour(LIMIT + 1, 60, Some(RESET));
        assert!(!standing.look(Some(&after), LIMIT + 1));
        assert_eq!(standing.over(LIMIT + 1 + GOES_ON_BOUND), Some(LIMIT + 1));
    }

    /// Before the announced reset only an answer that is whole and shows room ends the limit.
    #[test]
    fn room_before_the_awaited_reset_ends_the_limit() {
        let at = LIMIT + 2;
        let empty = reading(ClaudeUsageControl, at, vec![]);
        let mut without_a_figure = window("seven_day", 0, Some(WEEK));
        without_a_figure.used_percent = None;
        let partial = vec![window("five_hour", 5, Some(RESET)), without_a_figure];
        let partial = reading(ClaudeUsageControl, at, partial);
        let mut cut_short = five_hour(at, 5, Some(RESET));
        cut_short.incomplete = true;
        for answer in [empty, partial, cut_short] {
            let mut standing = standing();
            standing.look(Some(&answer), at);
            assert_eq!(standing.over(at + GOES_ON_BOUND), None, "{answer:?}");
            assert_eq!(standing.resets_at(), Some(RESET), "{answer:?}");
        }
        let mut standing = standing();
        assert!(!standing.look(Some(&five_hour(at, 5, Some(RESET))), at));
        assert_eq!(standing.over(at + GOES_ON_BOUND), Some(at));
    }

    /// Room, adehq's go, the refusal, and room again with no used-up window between: one go.
    #[test]
    fn room_after_a_go_that_was_refused_is_not_gone_on_for_again() {
        let mut standing = Standing::new(2, LIMIT);
        standing.spent = true;
        for minute in [1, 10] {
            let at = LIMIT + minute * MINUTE;
            standing.look(Some(&five_hour(at, 60, Some(RESET))), at);
            assert!(standing.refused_again(), "after {minute} minutes");
        }
        assert_eq!(standing.over(LIMIT + HOUR), Some(LIMIT + MINUTE));
    }

    #[test]
    fn an_answer_that_proves_nothing_is_asked_for_again_until_the_end() {
        let at = LIMIT + 1;
        // Above the move bound and not used up: one answer is partial, the other one was kept
        // past its reset.
        let mut partial = five_hour(at, 95, Some(RESET));
        partial.incomplete = true;
        let kept = five_hour(at, 95, Some(LIMIT));
        for answer in [partial, kept] {
            let mut standing = Standing::new(1, LIMIT);
            assert!(standing.look(Some(&answer), at), "{answer:?}");
            standing.asked(at, MINUTE);
            assert!(!standing.look(Some(&answer), at + 1), "{answer:?}");
            assert!(standing.look(Some(&answer), at + MINUTE), "{answer:?}");
            assert!(!standing.look(Some(&answer), at + 25 * HOUR), "{answer:?}");
        }
    }

    /// What a restart says at each look after a refused go neither moves the time of the asking
    /// nor keeps it going past its end.
    #[test]
    fn a_window_used_up_after_a_refused_go_is_asked_about_from_its_reset() {
        let mut standing = Standing::new(2, LIMIT);
        standing.spent = true;
        let at = LIMIT + MINUTE;
        assert!(!standing.look(Some(&five_hour(at, 60, Some(RESET))), at));
        assert!(standing.refused_again());
        let full = five_hour(at + 1, 100, Some(RESET));
        assert!(!standing.look(Some(&full), at + 1));
        standing.answered(Some(RESET), at + 1);
        assert!(!standing.look(Some(&full), RESET - 1));
        assert!(standing.look(Some(&full), RESET));
        standing.asked(RESET, MINUTE);
        standing.answered(None, RESET + 1);
        assert!(!standing.look(Some(&full), RESET + 1));
        let repeated = five_hour(at + 3, 100, Some(RESET + 7));
        assert!(!standing.look(Some(&repeated), RESET + 8));
        assert!(!standing.look(Some(&repeated), RESET + 25 * HOUR));
        assert!(standing.look(Some(&full), RESET + MINUTE));
        assert!(!standing.look(Some(&full), RESET + 25 * HOUR));
        // Without a date there is nothing to ask for.
        let undated = five_hour(at + 2, 100, None);
        assert!(!standing.look(Some(&undated), RESET + 25 * HOUR));
    }

    /// The session was resumed at a limit whose reset is known. After such a go, room before that
    /// reset is not gone on for, and the reset is awaited as ever.
    #[test]
    fn an_announced_reset_is_awaited_after_a_go_that_was_refused() {
        let carried = CarriedLimit {
            generation: 1,
            since: LIMIT,
            resets_at: Some(RESET),
            by_person: false,
        };
        let mut standing = Standing::carried(2, &carried);
        standing.spent = true;
        standing.look(Some(&five_hour(LIMIT + 1, 60, Some(RESET))), LIMIT + 1);
        assert_eq!(standing.over(LIMIT + HOUR), None);
        let at = RESET + 1;
        standing.look(Some(&five_hour(at, 2, Some(RESET + 5 * HOUR))), at);
        assert_eq!(standing.over(at + GOES_ON_BOUND), Some(RESET));
        assert!(!standing.by_room());
    }

    /// The same, and the account then shows a window used up before it shows room.
    #[test]
    fn a_used_up_window_and_later_room_allow_one_go_again() {
        for room_first in [false, true] {
            let mut standing = Standing::new(2, LIMIT);
            standing.spent = true;
            let mut at = LIMIT;
            let mut shows = |standing: &mut Standing, used| {
                at += MINUTE;
                standing.look(Some(&five_hour(at, used, Some(RESET))), at);
            };
            if room_first {
                shows(&mut standing, 60);
                assert!(standing.refused_again());
            }
            shows(&mut standing, 100);
            shows(&mut standing, 60);
            assert!(!standing.refused_again(), "room first: {room_first}");
            assert!(standing.by_room());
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
            "asked_at": RESET,
            "windows": [{"name": "five_hour", "used_percent": 0, "resets_at": null,
                         "window_minutes": 300, "reached": false}],
        });
        let asked_at = stored["asked_at"].as_i64();
        let mut standing = standing();
        standing.observe(
            Some(&serde_json::from_value(stored).unwrap()),
            asked_at,
            RESET,
        );
        assert_eq!(standing.over(RESET + GOES_ON_BOUND), Some(RESET));
    }

    #[test]
    fn only_a_question_since_a_named_reset_can_prove_it() {
        let sample = RESET + 1000;
        let reply = five_hour(sample, 0, Some(RESET + HOUR));
        let carried = CarriedLimit {
            generation: 1,
            since: LIMIT,
            resets_at: Some(RESET),
            by_person: false,
        };
        for asked_at in [None, Some(RESET - 1), Some(RESET), Some(RESET + 1)] {
            let mut one = Standing::carried(2, &carried);
            one.spent = true;
            let proved = asked_at.is_some_and(|when| when >= RESET);
            assert_eq!(
                one.observe(Some(&reply), asked_at, sample),
                !proved,
                "{asked_at:?}"
            );
            assert_eq!(one.over(sample + GOES_ON_BOUND), proved.then_some(RESET));
            assert!(!one.by_room());
        }

        // A full reading since the stop establishes a new window. The account's own room
        // can end that limit before the named reset, even after an earlier attempt to go on.
        let mut known_full = standing();
        known_full.spent = true;
        assert!(!known_full.observe(Some(&reply), Some(RESET - 1), sample));
        assert!(known_full.by_room());
        assert_eq!(known_full.over(sample + GOES_ON_BOUND), Some(RESET - 1));
    }
}
