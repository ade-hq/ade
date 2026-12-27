//! Preferences and the one-shot restore list for an explicit desktop stop.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::wire::{
    agents::{AccountClient, AdapterLimit, AdapterSession},
    common::Uuid7,
    session::{CloseBehavior, RestoreEntry, RestoreOutcome, UnavailableReason},
};

use super::{Store, StoreError, entities::sqlite_integer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopState {
    AtRest,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreRole {
    pub role_id: Uuid7,
    pub project_id: Uuid7,
    pub title: String,
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub client: AccountClient,
    pub session: AdapterSession,
    pub can_resume: bool,
    pub account_id: Option<Uuid7>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub worktree_id: Option<Uuid7>,
    pub cwd: String,
    pub limit: Option<AdapterLimit>,
    pub stopped: Option<StopState>,
    #[serde(default)]
    pub escape_sent: bool,
    pub problem: Option<String>,
    /// Left over from an earlier opening: its client has not said yet who pays.
    #[serde(default)]
    pub waits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreList {
    /// The core already stores each tab's position. This list preserves the stop-time order.
    pub tabs: Vec<Uuid7>,
    pub roles: Vec<RestoreRole>,
    /// A crash during preparation does not opt in to automatic restore.
    pub committed: bool,
    /// The opening whose agents wait here for their client. `None`: the list of a close.
    #[serde(default)]
    pub opening: Option<Uuid7>,
}

/// One line of the summary as it is stored. The tab of an agent that stands goes on saying why after
/// the person has dismissed the summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptLine {
    #[serde(flatten)]
    entry: RestoreEntry,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    dismissed: bool,
}

impl KeptLine {
    fn new(entry: RestoreEntry) -> Self {
        Self {
            entry,
            dismissed: false,
        }
    }
}

/// Whether adehq holds this agent back, or waits with it.
fn is_held(outcome: &RestoreOutcome) -> bool {
    matches!(
        outcome,
        RestoreOutcome::CheckingPayer
            | RestoreOutcome::PayerSilent
            | RestoreOutcome::PayerHidden { .. }
            | RestoreOutcome::Unavailable { reason: Some(_) }
    )
}

/// Whether adehq has given this agent up to the person, who starts it. One that adehq still waits with
/// keeps its line until that is settled, also while adehq itself is starting it.
fn is_left_to_the_person(outcome: &RestoreOutcome) -> bool {
    match outcome {
        RestoreOutcome::PayerHidden { .. } => true,
        RestoreOutcome::Unavailable { reason } => {
            reason.is_some_and(|reason| reason != UnavailableReason::SignedOut)
        }
        _ => false,
    }
}

/// The order in which every place shows the lines: the agents that need the person, those that are
/// checked, the rest. Within each the order of the tabs stays.
pub(crate) fn sort_restored(summary: &mut [RestoreEntry]) {
    summary.sort_by_key(|line| match line.outcome {
        RestoreOutcome::PayerSilent
        | RestoreOutcome::PayerHidden { .. }
        | RestoreOutcome::Unavailable { .. }
        | RestoreOutcome::Interrupted => 0,
        RestoreOutcome::CheckingPayer => 1,
        _ => 2,
    });
}

/// The list as it is stored while agents wait, and nothing once none does.
fn still_waiting(list: &RestoreList) -> Result<Option<String>, StoreError> {
    let stored = (!list.roles.is_empty()).then(|| serde_json::to_string(list));
    Ok(stored.transpose()?)
}

/// A line that comes to a dismissed summary shows the agents again that are still checked.
fn show_checked(summary: &mut [KeptLine]) {
    for line in summary {
        line.dismissed &= line.entry.outcome != RestoreOutcome::CheckingPayer;
    }
}

impl Store {
    pub(crate) fn close_behavior(&self) -> Result<CloseBehavior, StoreError> {
        let behavior = self.connection.query_row(
            "SELECT behavior FROM window_close WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )?;
        match behavior.as_str() {
            "keep" => Ok(CloseBehavior::Keep),
            "stop" => Ok(CloseBehavior::Stop),
            "ask" => Ok(CloseBehavior::Ask),
            _ => Err(StoreError::InvalidData("unknown window close behavior")),
        }
    }

    pub(crate) fn set_close_behavior(&self, behavior: CloseBehavior) -> Result<(), StoreError> {
        let value = match behavior {
            CloseBehavior::Keep => "keep",
            CloseBehavior::Stop => "stop",
            CloseBehavior::Ask => "ask",
        };
        self.connection.execute(
            "UPDATE window_close SET behavior = ?1 WHERE singleton = 1",
            [value],
        )?;
        Ok(())
    }

    pub(crate) fn save_restore_list(&self, list: &RestoreList) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE window_close SET restore_list = ?1 WHERE singleton = 1",
            [serde_json::to_string(list)?],
        )?;
        Ok(())
    }

    pub(crate) fn restore_list(&self) -> Result<Option<RestoreList>, StoreError> {
        let list = self.connection.query_row(
            "SELECT restore_list FROM window_close WHERE singleton = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )?;
        list.as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Into::into)
    }

    /// `waiting`: the agents whose client has to say first who pays. They stay on the list.
    pub(crate) fn finish_restore(
        &self,
        summary: &[RestoreEntry],
        waiting: Vec<RestoreRole>,
    ) -> Result<(), StoreError> {
        let list = RestoreList {
            tabs: Vec::new(),
            roles: waiting,
            committed: true,
            opening: Some(uuid::Uuid::now_v7().to_string()),
        };
        let transaction = self.connection.unchecked_transaction()?;
        for entry in summary {
            self.keep_restore_limit(entry)?;
        }
        transaction.execute(
            "UPDATE window_close SET restore_list = ?1, restore_summary = ?2, summary_dismissed = 0 WHERE singleton = 1",
            params![
                still_waiting(&list)?,
                (!summary.is_empty()).then(|| serde_json::to_string(summary)).transpose()?,
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Takes one agent off the list of those that wait, and puts its line in the place of the one that
    /// said so. Its outcome shows a summary again that the person has dismissed.
    ///
    /// The client's answer can come late. Then the list is another one, of a close that began since, or
    /// the agent is no longer on it, and nothing changes: `false`.
    pub(crate) fn settle_restore(
        &self,
        opening: &str,
        settled: &RestoreRole,
        line: Option<&RestoreEntry>,
    ) -> Result<bool, StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        let of_this =
            |list: &RestoreList| list.committed && list.opening.as_deref() == Some(opening);
        let Some(mut list) = self.restore_list()?.filter(of_this) else {
            return Ok(false);
        };
        let waited = list.roles.len();
        list.roles.retain(|role| {
            role.terminal_id != settled.terminal_id || role.generation != settled.generation
        });
        if list.roles.len() == waited {
            return Ok(false);
        }
        transaction.execute(
            "UPDATE window_close SET restore_list = ?1 WHERE singleton = 1",
            [still_waiting(&list)?],
        )?;
        // The person can have started the agent after its line was made that says why it stands.
        let stands = self
            .terminal(&settled.terminal_id)?
            .is_some_and(|row| row.generation == settled.generation);
        let line = line.filter(|line| {
            stands
                || !matches!(
                    line.outcome,
                    RestoreOutcome::WaitingLimit { .. }
                        | RestoreOutcome::PayerHidden { .. }
                        | RestoreOutcome::Unavailable { reason: Some(_) }
                )
        });
        if let Some(line) = line {
            self.keep_restore_limit(line)?;
        }
        let mut summary = self.running_summary()?;
        let place = summary
            .iter()
            .position(|one| one.entry.terminal_id == settled.terminal_id);
        match (place, line) {
            (Some(place), Some(line)) => summary[place] = KeptLine::new(line.clone()),
            (Some(place), None) => {
                summary.remove(place);
            }
            (None, Some(line)) => summary.push(KeptLine::new(line.clone())),
            (None, None) => {}
        }
        if line.is_some() {
            show_checked(&mut summary);
        }
        self.save_restore_summary(&summary)?;
        transaction.commit()?;
        Ok(true)
    }

    /// Says of one agent that still waits why it stands. It stays on the list. `false`: as
    /// `settle_restore`, or the person has started it.
    pub(crate) fn tell_waiting(
        &self,
        opening: &str,
        waiting: &RestoreRole,
        line: &RestoreEntry,
    ) -> Result<bool, StoreError> {
        let own = |role: &RestoreRole| {
            role.terminal_id == waiting.terminal_id && role.generation == waiting.generation
        };
        let waits = self.restore_list()?.is_some_and(|list| {
            list.committed && list.opening.as_deref() == Some(opening) && list.roles.iter().any(own)
        });
        let stands = self
            .terminal(&waiting.terminal_id)?
            .is_some_and(|row| row.generation == waiting.generation);
        if !waits || !stands {
            return Ok(false);
        }
        let mut summary = self.running_summary()?;
        let place = summary
            .iter()
            .position(|one| one.entry.terminal_id == waiting.terminal_id);
        match place {
            // Also a line that the person has read and dismissed.
            Some(place) if summary[place].entry == *line => return Ok(false),
            Some(place) => summary[place] = KeptLine::new(line.clone()),
            None => summary.push(KeptLine::new(line.clone())),
        }
        show_checked(&mut summary);
        self.save_restore_summary(&summary)?;
        Ok(true)
    }

    /// Says of the agents that still wait that their clients are silent. Whether a line has changed.
    /// The person reads it once, also after they have dismissed the summary that said "checking".
    /// `only`: the tabs whose client is known to be silent. `None`: all that are still checked.
    pub(crate) fn tell_silent_payers(&self, only: Option<&[&str]>) -> Result<bool, StoreError> {
        let mut summary = self.running_summary()?;
        let mut told = false;
        for line in &mut summary {
            let meant = only.is_none_or(|tabs| tabs.contains(&line.entry.terminal_id.as_str()));
            if meant && line.entry.outcome == RestoreOutcome::CheckingPayer {
                line.entry.outcome = RestoreOutcome::PayerSilent;
                line.dismissed = false;
                told = true;
            }
        }
        if told {
            self.save_restore_summary(&summary)?;
        }
        Ok(told)
    }

    fn kept_lines(&self) -> Result<Vec<KeptLine>, StoreError> {
        let (summary, dismissed) = self.connection.query_row(
            "SELECT restore_summary, summary_dismissed FROM window_close WHERE singleton = 1",
            [],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?)),
        )?;
        let mut lines: Vec<KeptLine> = match summary {
            Some(summary) => serde_json::from_str(&summary)?,
            None => Vec::new(),
        };
        for line in &mut lines {
            line.dismissed |= dismissed;
        }
        Ok(lines)
    }

    /// The summary to go on with. Of what the person has dismissed only the agents remain that adehq
    /// still holds back.
    fn running_summary(&self) -> Result<Vec<KeptLine>, StoreError> {
        let mut lines = self.kept_lines()?;
        lines.retain(|line| !line.dismissed || is_held(&line.entry.outcome));
        Ok(lines)
    }

    fn save_restore_summary(&self, summary: &[KeptLine]) -> Result<(), StoreError> {
        let stored = (!summary.is_empty()).then(|| serde_json::to_string(summary));
        let dismissed = !summary.is_empty() && summary.iter().all(|line| line.dismissed);
        self.connection.execute(
            "UPDATE window_close SET restore_summary = ?1, summary_dismissed = ?2 WHERE singleton = 1",
            params![stored.transpose()?, dismissed],
        )?;
        Ok(())
    }

    /// Whether the agent is still the one that the line speaks of: nobody has started it since.
    fn stands_as_told(&self, entry: &RestoreEntry) -> Result<bool, StoreError> {
        let row = self.terminal(&entry.terminal_id)?;
        Ok(row.is_some_and(|row| row.generation == entry.generation))
    }

    /// The agents that adehq holds back and nobody has started since, dismissed or not.
    pub(crate) fn held_agents(&self) -> Result<Vec<RestoreEntry>, StoreError> {
        let mut held = Vec::new();
        for line in self.kept_lines()? {
            if is_held(&line.entry.outcome) && self.stands_as_told(&line.entry)? {
                held.push(line.entry);
            }
        }
        Ok(held)
    }

    /// Whether this start is the one that a line of the summary left to the person.
    pub(crate) fn ends_a_line(&self, terminal: &str, generation: u64) -> Result<bool, StoreError> {
        Ok(self.kept_lines()?.iter().any(|KeptLine { entry, .. }| {
            entry.terminal_id == terminal
                && entry.generation + 1 == generation
                && is_left_to_the_person(&entry.outcome)
        }))
    }

    fn keep_restore_limit(&self, entry: &RestoreEntry) -> Result<(), StoreError> {
        if let RestoreOutcome::WaitingLimit { resets_at } = &entry.outcome {
            self.connection.execute(
                "INSERT INTO window_restore_limits (terminal_id, generation, resets_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (terminal_id) DO UPDATE SET generation = excluded.generation, resets_at = excluded.resets_at",
                params![entry.terminal_id, sqlite_integer(entry.generation)?, resets_at],
            )?;
        }
        Ok(())
    }

    pub(crate) fn restore_summary(&self) -> Result<Option<Vec<RestoreEntry>>, StoreError> {
        let mut summary = Vec::new();
        for KeptLine { entry, dismissed } in self.kept_lines()? {
            let over = is_left_to_the_person(&entry.outcome) && !self.stands_as_told(&entry)?;
            if !dismissed && !over {
                summary.push(entry);
            }
        }
        sort_restored(&mut summary);
        Ok((!summary.is_empty()).then_some(summary))
    }

    pub(crate) fn restore_limit(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<Option<String>>, StoreError> {
        Ok(self.connection.query_row(
            "SELECT resets_at FROM window_restore_limits WHERE terminal_id = ?1 AND generation = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn dismiss_restore_summary(&self) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE window_close SET summary_dismissed = 1 WHERE singleton = 1",
            [],
        )?;
        Ok(())
    }
}
