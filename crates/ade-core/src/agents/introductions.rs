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

pub(crate) fn lead() -> String {
    ENGLISH["lead"].join("\n")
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

#[cfg(test)]
#[path = "introductions_tests.rs"]
mod tests;
