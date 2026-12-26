//! Windows of one model (accounts.md 4.4): which windows of a reading count for a start.
//!
//! A judgement of a start never reads the stored record itself. It reads the record as
//! `Service::for_start` gives it, without the windows of other models, and every gate and verdict
//! then goes by what is left.

use std::{collections::BTreeSet, path::Path};

use crate::{
    accounts::{limits, model_catalog::claude_list},
    pick::Room,
    store::AccountRecord,
    wire::{
        accounts::{AccountLimitReading, AccountLimitWindow, AccountModelOption},
        agents::AdapterRole,
    },
};

/// The vendor's week of the apps that a person connected to the account. No agent runs under it.
pub(crate) const APPS_WEEK: &str = "seven_day_oauth_apps";

pub(crate) fn of_apps(window: &AccountLimitWindow) -> bool {
    is_apps_week(&window.name)
}

pub(crate) fn is_apps_week(window: &str) -> bool {
    window == APPS_WEEK
}

/// Whether the window limits one model alone. The vendor can leave out which one it is.
pub(crate) fn of_one_model(window: &AccountLimitWindow) -> bool {
    names_one_model(&window.name, window.model.as_deref())
}

/// The same by the name of a window and the model that the vendor gives with it.
pub(crate) fn names_one_model(window: &str, model: Option<&str>) -> bool {
    model.is_some() || window.starts_with("seven_day_scoped.")
}

/// Whether the window counts for every start on the account.
pub(crate) fn for_everyone(window: &AccountLimitWindow) -> bool {
    !of_apps(window) && !of_one_model(window)
}

/// The group in which Antigravity reports the limits of the models of other makers.
pub(crate) const HOSTED_MODELS: &str = "Claude and GPT models";

/// Models that Antigravity limits together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelGroup {
    Gemini,
    Hosted,
}

impl ModelGroup {
    /// The group whose limit a window is, named as in `agy usage --json`. `None` holds every model,
    /// as a group that this core does not know does.
    pub(crate) fn of_window(window: &AccountLimitWindow) -> Option<Self> {
        match window.name.split_once('.')? {
            ("Gemini Models", _) => Some(Self::Gemini),
            (HOSTED_MODELS, _) => Some(Self::Hosted),
            _ => None,
        }
    }

    /// The group of a model. `None`: adehq cannot tell, and the windows of both hold it.
    pub(crate) fn of_model(model: &str) -> Option<Self> {
        let name = model.rsplit('/').next().unwrap_or(model);
        let name = name.to_ascii_lowercase();
        if name.starts_with("gemini-") {
            Some(Self::Gemini)
        } else if name.starts_with("claude-") || name.starts_with("gpt-") {
            Some(Self::Hosted)
        } else {
            None
        }
    }

    /// Whether the vendor's limit in this window holds a model of `group`. The one rule, for the
    /// choice of a model and for its start.
    pub(crate) fn holds(window: &AccountLimitWindow, group: Option<Self>) -> bool {
        Self::of_window(window).is_none_or(|own| group.is_none_or(|group| group == own))
    }
}

/// What a window means for a start of which adehq cannot tell whether it runs on that model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unsure {
    /// The core chose the start.
    Counts,
    /// Somebody asked for it, or the agent runs already.
    Passes,
}

/// A start as far as its model goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartOn<'a> {
    /// `None`: the one that the client's own settings give.
    pub(crate) model: Option<&'a str>,
    pub(crate) project: Option<&'a str>,
    /// The agent's tab, whose folder can have settings of its own.
    pub(crate) terminal: Option<&'a str>,
    /// The folder of the start, where it is known already.
    pub(crate) cwd: Option<&'a Path>,
    pub(crate) unsure: Unsure,
}

impl<'a> StartOn<'a> {
    /// A start of which only the project is known.
    pub(crate) fn of_project(project: Option<&'a str>, unsure: Unsure) -> Self {
        Self {
            model: None,
            project,
            terminal: None,
            cwd: None,
            unsure,
        }
    }

    pub(crate) fn role(role: &'a AdapterRole, unsure: Unsure) -> Self {
        Self {
            model: role.model.as_deref(),
            project: Some(&role.project_id),
            terminal: role.terminal_id.as_deref(),
            cwd: None,
            unsure,
        }
    }
}

type Words = BTreeSet<String>;

fn words(name: &str) -> Words {
    name.split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The name without the size of the conversation: `opus[1m]` is the model `opus`.
fn base(model: &str) -> &str {
    model.split('[').next().unwrap_or(model)
}

/// The model of a start, by the names under which the account knows it.
#[derive(Debug)]
pub(crate) struct Model {
    /// What the start asks for and what that stands for. Empty: adehq cannot tell.
    names: Vec<Words>,
    /// The start's model is one of the account's.
    known: bool,
    /// Every name of the account's models.
    listed: Vec<Words>,
    /// The models that Antigravity limits together with this one.
    group: Option<ModelGroup>,
}

impl Model {
    /// `kept`: the models that the account's client has listed, beside those that its documentation
    /// names.
    pub(crate) fn new(model: Option<&str>, kept: &[AccountModelOption]) -> Self {
        let documented = claude_list::documented();
        let listed: Vec<_> = kept.iter().chain(&documented).collect();
        let ids = |row: &AccountModelOption| {
            [
                Some(words(base(&row.id))),
                row.resolved_id.as_deref().map(|id| words(base(id))),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
        };
        let shown = |row: &AccountModelOption| row.display_name.as_deref().map(words);
        let listed_names = (listed.iter())
            .flat_map(|row| ids(row).into_iter().chain(shown(row)))
            .collect();
        // `opusplan` runs on two models, by the mode of the session.
        let Some(asked) = model
            .map(|model| words(base(model)))
            .filter(|asked| !asked.is_empty() && !asked.contains("opusplan"))
        else {
            return Self {
                names: Vec::new(),
                known: false,
                listed: listed_names,
                group: None,
            };
        };
        let same: Vec<_> = (listed.iter())
            .map(|row| ids(row))
            .filter(|names| names.contains(&asked))
            .flatten()
            .collect();
        // A version that the list does not have is still of a family that it has.
        let known = !same.is_empty()
            || listed
                .iter()
                .any(|row| words(base(&row.id)).is_subset(&asked));
        Self {
            names: std::iter::once(asked).chain(same).collect(),
            known,
            listed: listed_names,
            group: None,
        }
    }

    /// A model of Antigravity, which limits its models in groups. Where the reading does not name
    /// the model's own group, every window of it holds the start.
    pub(crate) fn of_antigravity(
        model: Option<&str>,
        reading: Option<&AccountLimitReading>,
    ) -> Self {
        let read = |group: &ModelGroup| {
            let mut windows = reading.into_iter().flat_map(|reading| &reading.windows);
            windows.any(|window| ModelGroup::of_window(window) == Some(*group))
        };
        Self {
            group: model.and_then(ModelGroup::of_model).filter(read),
            ..Self::new(None, &[])
        }
    }

    /// Whether a window of the model that the vendor calls `window` limits this one. `None`:
    /// adehq cannot tell.
    fn limited_by(&self, window: Option<&str>) -> Option<bool> {
        let window = words(window?);
        if window.is_empty() {
            return None;
        }
        if self.names.iter().any(|name| window.is_subset(name)) {
            return Some(true);
        }
        // The window can name the version behind an alias that the account did not explain.
        let narrower = self.names.iter().any(|name| name.is_subset(&window));
        let recognised = self.listed.iter().any(|name| window.is_subset(name));
        (self.known && recognised && !narrower).then_some(false)
    }

    /// Whether adehq can tell which model it is: the account knows it, or a window of its reading
    /// names it.
    pub(crate) fn placed(&self, reading: Option<&AccountLimitReading>) -> bool {
        let mut windows = reading.into_iter().flat_map(|reading| &reading.windows);
        self.known
            || windows.any(|window| {
                of_one_model(window) && self.limited_by(window.model.as_deref()) == Some(true)
            })
    }

    /// The single models whose windows surely limit this one, as the windows name them.
    pub(crate) fn limit_models(&self, reading: Option<&AccountLimitReading>) -> BTreeSet<String> {
        model_names(reading, |window| self.counts(window, Unsure::Passes))
    }

    /// Whether the window counts for a start on this model.
    pub(crate) fn counts(&self, window: &AccountLimitWindow, unsure: Unsure) -> bool {
        for_everyone(window) && ModelGroup::holds(window, self.group)
            || of_one_model(window)
                && self
                    .limited_by(window.model.as_deref())
                    .unwrap_or(unsure == Unsure::Counts)
    }
}

fn model_names(
    reading: Option<&AccountLimitReading>,
    counts: impl Fn(&AccountLimitWindow) -> bool,
) -> BTreeSet<String> {
    let windows = reading.into_iter().flat_map(|reading| &reading.windows);
    windows
        .filter(|window| counts(window))
        .filter_map(|window| window.model.clone())
        .collect()
}

/// Every single model that a window of the reading names.
pub(crate) fn named_models(reading: Option<&AccountLimitReading>) -> BTreeSet<String> {
    model_names(reading, |_| true)
}

/// Whether some window of the record does not count for every start.
pub(crate) fn stands_apart(reading: Option<&AccountLimitReading>) -> bool {
    let mut windows = reading.into_iter().flat_map(|reading| &reading.windows);
    windows.any(|window| !for_everyone(window))
}

/// Whether a start on some model can see less of the reading than the whole.
pub(crate) fn differs_by_model(reading: Option<&AccountLimitReading>) -> bool {
    let mut windows = reading.into_iter().flat_map(|reading| &reading.windows);
    stands_apart(reading) || windows.any(|window| ModelGroup::of_window(window).is_some())
}

/// The windows by which the person's own bounds go: a ceiling, a share and a maximum count both
/// groups of Antigravity, also the one whose limit does not hold the start. `true` beside it.
pub(crate) fn bounded(
    reading: &AccountLimitReading,
) -> impl Iterator<Item = (&AccountLimitWindow, bool)> {
    let other = (reading.set_aside.iter()).filter(|window| ModelGroup::of_window(window).is_some());
    (reading.windows.iter().map(|window| (window, false))).chain(other.map(|window| (window, true)))
}

/// Leaves the windows that count and gives the reading the verdict of those.
pub(crate) fn narrow(
    room: Room,
    reading: &mut AccountLimitReading,
    counts: impl Fn(&AccountLimitWindow) -> bool,
) {
    if reading.windows.iter().all(&counts) {
        return;
    }
    let (kept, others): (_, Vec<_>) = reading.windows.drain(..).partition(counts);
    reading.windows = kept;
    reading.set_aside.extend(others);
    limits::judge(room, reading);
}

/// The record by the windows that count. Never stored.
pub(crate) fn narrowed(
    room: Room,
    row: &AccountRecord,
    counts: impl Fn(&AccountLimitWindow) -> bool,
) -> AccountRecord {
    let mut row = row.clone();
    if let Some(reading) = &mut row.account.limits {
        narrow(room, reading, counts);
    }
    row
}

/// The record by the windows that count for every start, for a view or a choice that knows no model.
pub(crate) fn of_everyone(room: Room, row: &AccountRecord) -> AccountRecord {
    narrowed(room, row, for_everyone)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
