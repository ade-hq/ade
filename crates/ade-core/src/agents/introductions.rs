//! Recognize shipped defaults when a saved introduction reaches a launch.

use std::{borrow::Cow, collections::BTreeMap, sync::LazyLock};

use crate::homes::hashing::sha256_hex;

type Texts = BTreeMap<String, Vec<String>>;

// From the history of ui/src/i18n/introductions/ru.ts through ADE-843.
// Hash the stored text as-is. A manual edit, even whitespace, must not match.
static RUSSIAN: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("legacy-introductions.json"))
        .expect("legacy introduction hashes are valid")
});
// PM and lead defaults from the history of ui/src/i18n/introductions/en.{ts,json}
// through ADE-925, including the defaults of the earlier English interface.
static PREVIOUS_ENGLISH: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("previous-english-introductions.json"))
        .expect("previous English introduction hashes are valid")
});
static ENGLISH: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../ui/src/i18n/introductions/en.json"
    ))
    .expect("the built-in introductions are valid")
});

pub(crate) fn team(text: &str) -> Cow<'_, str> {
    english(text, false)
}

pub(crate) fn single(text: &str) -> Cow<'_, str> {
    english(text, true)
}

pub(crate) fn lead_assignment() -> &'static str {
    ENGLISH["lead"].last().expect("lead closing paragraph")
}

fn english(text: &str, single: bool) -> Cow<'_, str> {
    let hash = sha256_hex(text.as_bytes());
    for (kind, hashes) in RUSSIAN.iter().chain(PREVIOUS_ENGLISH.iter()) {
        if single == matches!(kind.as_str(), "agent" | "agentPlain") && hashes.contains(&hash) {
            return Cow::Owned(ENGLISH[kind].join("\n"));
        }
    }
    Cow::Borrowed(text)
}

/// Default openings and final assignments shipped before the current texts. Match
/// whole paragraphs so a task mentioning a role never becomes standing instructions.
#[derive(serde::Deserialize)]
struct Paragraphs {
    opening: BTreeMap<String, String>,
    closing: Vec<String>,
}

static FORMER: LazyLock<Paragraphs> = LazyLock::new(|| {
    serde_json::from_str(include_str!("team-paragraphs.json")).expect("team paragraph hashes")
});

const KINDS: [&str; 4] = ["pm", "lead", "worker", "reviewer"];

fn chosen_kind(first: &str) -> Option<&'static str> {
    KINDS
        .into_iter()
        .find(|kind| ENGLISH[*kind][0] == first)
        .or_else(|| {
            FORMER
                .opening
                .get(&sha256_hex(first.as_bytes()))
                .map(String::as_str)
        })
}

pub(crate) fn is_role_text(text: &str) -> bool {
    chosen_kind(text.split("\n\n").next().unwrap_or_default()).is_some()
}

fn closing(line: &str) -> bool {
    KINDS
        .iter()
        .any(|kind| ENGLISH[*kind].last().is_some_and(|end| end == line))
        || FORMER.closing.contains(&sha256_hex(line.as_bytes()))
}

/// A saved edit can put new text after the original closing paragraph.
/// Remove the assignment with its preceding separator, retaining the rest.
fn assignment(text: &str) -> Option<(&str, &str, &str)> {
    let mut at = 0;
    for line in text.split('\n') {
        if closing(line) {
            let before = &text[..at];
            let body = before
                .strip_suffix("\n\n")
                .or_else(|| before.strip_suffix('\n'))
                .unwrap_or(before);
            return Some((body, line, &text[at + line.len()..]));
        }
        at += line.len() + 1;
    }
    None
}

pub(crate) fn handover(text: &str) -> String {
    let text = team(text);
    if chosen_kind(text.split("\n\n").next().unwrap_or_default()) == Some("pm")
        && let Some((body, _, after)) = assignment(&text)
    {
        return format!("{body}{after}");
    }
    text.into_owned()
}

/// Only an owner's role text belongs here. A launch's task and its mail
/// never supply instructions. A promoted worker takes the lead's rules.
pub(crate) fn rules(set: crate::wire::control::ControlSet, saved: Option<&str>) -> Option<String> {
    use crate::wire::control::ControlSet;
    let kind = match set {
        ControlSet::Pm => "pm",
        ControlSet::Lead => "lead",
        ControlSet::Worker => "worker",
        ControlSet::Reviewer => "reviewer",
        ControlSet::Agent | ControlSet::Duty => return None,
    };
    if let Some(saved) = saved
        && let Some(chosen) = chosen_kind(saved.split("\n\n").next().unwrap_or_default())
        && !(set == ControlSet::Lead && matches!(chosen, "worker" | "reviewer"))
    {
        let text = team(saved);
        return Some(assignment(&text).map_or_else(
            || text.to_string(),
            |(body, _, after)| format!("{body}{after}"),
        ));
    }
    let lines = &ENGLISH[kind];
    Some(lines[..lines.len() - 2].join("\n"))
}

/// The text here has already been updated by team() if it was a former default.
pub(crate) fn first_assignment(text: &str) -> Option<&str> {
    if is_role_text(text) {
        assignment(text).map(|(_, first, _)| first)
    } else {
        Some(text)
    }
}

#[cfg(test)]
#[path = "introductions_tests.rs"]
mod tests;
