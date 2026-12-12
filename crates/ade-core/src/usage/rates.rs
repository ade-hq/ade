//! The rate table of price equivalents (usage.md 3.4, 5.11).
//!
//! `rates.json` is product data compiled into the core. The loader and the
//! unit test over the shipped file both run `check`; a build that skipped the
//! test and ships an invalid file prices nothing (every equivalent is `none`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;

use crate::wire::{accounts::AccountClient, usage::UsageRate};

const SHIPPED: &str = include_str!("rates.json");
const VERSION: u32 = 1;

/// Names a client resolves itself: what they stand for changes over time (usage.md 3.4 rule 1).
const ALIASES: &[&str] = &[
    "default", "best", "opus", "sonnet", "haiku", "opusplan", "auto", "latest", "inherit",
];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RateFile {
    pub(crate) version: u32,
    pub(crate) rates: Vec<UsageRate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RateError {
    /// The text is not a rate file: wrong shape, a field the entries do not have (such as
    /// `model_prefix`), or a price that is not a whole number.
    Parse(String),
    Version(u32),
    DuplicateId(String),
    DuplicateModelAndFrom {
        id: String,
    },
    BadId(String),
    BadModel {
        id: String,
    },
    AliasModel {
        id: String,
    },
    QwenCode {
        id: String,
    },
    BadDate {
        id: String,
        field: &'static str,
    },
    ReadOnInFuture {
        id: String,
    },
    /// `from` is none of the three dates 5.11 rule 3 allows: the effective date the evidence
    /// states, `archived_on` of the archive, or `read_on`.
    FromUnsupported {
        id: String,
    },
    NotHttps {
        id: String,
        field: &'static str,
    },
    EmptyEvidence {
        id: String,
    },
    LongText {
        id: String,
        field: &'static str,
    },
    ArchivePair {
        id: String,
    },
    LowerBoundWithoutNote {
        id: String,
    },
}

fn date(value: &str) -> Option<NaiveDate> {
    // The wire pattern is exactly YYYY-MM-DD.
    (value.len() == 10).then_some(())?;
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

const MONTHS: [(&str, u32); 23] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("sept", 9),
    ("oct", 10),
    ("nov", 11),
];

fn month(word: &str) -> Option<u32> {
    if word == "dec" {
        return Some(12);
    }
    MONTHS
        .iter()
        .find_map(|(name, number)| (*name == word).then_some(*number))
}

/// A day number as written in prose: `1`, `20`, `1st`, `22nd`.
fn day_number(word: &str) -> Option<u32> {
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &word[digits.len()..];
    ((1..=2).contains(&digits.len())
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(suffix, "" | "st" | "nd" | "rd" | "th"))
    .then(|| digits.parse().ok())
    .flatten()
}

fn year_number(word: &str) -> Option<i32> {
    (word.len() == 4 && word.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

fn end_date_marker(word: &str) -> bool {
    ["through", "until", "ending"]
        .iter()
        .any(|marker| word.eq_ignore_ascii_case(marker))
}

/// The whole dates `evidence` states, excluding dates introduced by an end marker such as
/// Google's "through December 31, 2026". This accepts ISO and prose dates, never a part of
/// a longer number (`11 December 2026` is not the 1st).
/// The check cannot read the page; S4-L2's review compares the quote with it.
fn effective_dates(evidence: &str) -> BTreeSet<NaiveDate> {
    let mut found = BTreeSet::new();
    let bytes = evidence.as_bytes();
    for start in 0..bytes.len().saturating_sub(9) {
        let Some(window) = evidence.get(start..start + 10) else {
            continue;
        };
        let bounded = (start == 0 || !bytes[start - 1].is_ascii_digit())
            && bytes
                .get(start + 10)
                .is_none_or(|byte| !byte.is_ascii_digit());
        if bounded
            && let Some(day) = date(window)
            && !evidence[..start]
                .rsplit(|c: char| !c.is_ascii_alphanumeric())
                .find(|word| !word.is_empty())
                .is_some_and(end_date_marker)
        {
            found.insert(day);
        }
    }
    let words: Vec<String> = evidence
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    for (index, triple) in words.windows(3).enumerate() {
        let parsed = match (
            month(&triple[0]),
            day_number(&triple[1]),
            day_number(&triple[0]),
            month(&triple[1]),
            year_number(&triple[2]),
        ) {
            (Some(month), Some(day), _, _, Some(year))
            | (_, _, Some(day), Some(month), Some(year)) => {
                NaiveDate::from_ymd_opt(year, month, day)
            }
            _ => None,
        };
        if let Some(day) = parsed
            && !(index > 0 && end_date_marker(&words[index - 1]))
        {
            found.insert(day);
        }
    }
    found
}

fn id_pattern(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 100
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

impl RateFile {
    /// Parse `text` and check it. Parse failures are errors of the check too.
    pub(crate) fn parse(text: &str) -> Result<Self, Vec<RateError>> {
        let file: Self = serde_json::from_str(text)
            .map_err(|error| vec![RateError::Parse(error.to_string())])?;
        check(&file)?;
        Ok(file)
    }
}

/// The check of usage.md 5.11 against today's date.
pub(crate) fn check(file: &RateFile) -> Result<(), Vec<RateError>> {
    check_on(file, Utc::now().date_naive())
}

/// The check of usage.md 5.11; `today` bounds `read_on` ("not after the card's date").
pub(crate) fn check_on(file: &RateFile, today: NaiveDate) -> Result<(), Vec<RateError>> {
    let mut errors = Vec::new();
    if file.version != VERSION {
        errors.push(RateError::Version(file.version));
    }
    let mut ids = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for rate in &file.rates {
        let id = rate.id.clone();
        if !ids.insert(rate.id.clone()) {
            errors.push(RateError::DuplicateId(id.clone()));
        }
        if !keys.insert((rate.client, rate.model.clone(), rate.from.clone())) {
            errors.push(RateError::DuplicateModelAndFrom { id: id.clone() });
        }
        if !id_pattern(&rate.id) {
            errors.push(RateError::BadId(id.clone()));
        }
        let model_chars = rate.model.chars().count();
        if !(1..=200).contains(&model_chars)
            || rate.model.chars().any(|c| c.is_whitespace() || c == '*')
            || rate.model.ends_with('-')
        {
            errors.push(RateError::BadModel { id: id.clone() });
        }
        if ALIASES.contains(&rate.model.to_ascii_lowercase().as_str()) {
            errors.push(RateError::AliasModel { id: id.clone() });
        }
        if rate.client == AccountClient::QwenCode {
            errors.push(RateError::QwenCode { id: id.clone() });
        }
        let from = date(&rate.from);
        let read_on = date(&rate.read_on);
        let archived_on = rate.archived_on.as_deref().map(date);
        if from.is_none() {
            errors.push(RateError::BadDate {
                id: id.clone(),
                field: "from",
            });
        }
        if read_on.is_none() {
            errors.push(RateError::BadDate {
                id: id.clone(),
                field: "read_on",
            });
        }
        if archived_on == Some(None) {
            errors.push(RateError::BadDate {
                id: id.clone(),
                field: "archived_on",
            });
        }
        if read_on.is_some_and(|read_on| read_on > today) {
            errors.push(RateError::ReadOnInFuture { id: id.clone() });
        }
        // `from` is, first that applies (5.11 rule 3): the effective date the evidence states,
        // else the date of the archive capture, else `read_on`. The first that applies is the
        // only one `from` may equal, so a later or an earlier date than it is refused.
        if let (Some(from), Some(read_on)) = (from, read_on) {
            let stated = effective_dates(&rate.evidence);
            let supported = if !stated.is_empty() {
                stated.contains(&from)
            } else if rate.archive.is_some() && archived_on.flatten().is_some() {
                archived_on.flatten() == Some(from)
            } else {
                from == read_on
            };
            if !supported {
                errors.push(RateError::FromUnsupported { id: id.clone() });
            }
        }
        for (field, value) in [
            ("source", Some(&rate.source)),
            ("id_source", rate.id_source.as_ref()),
            ("archive", rate.archive.as_ref()),
        ] {
            if let Some(value) = value {
                if !value.starts_with("https://") || value.len() <= "https://".len() {
                    errors.push(RateError::NotHttps {
                        id: id.clone(),
                        field,
                    });
                }
                if value.chars().count() > 500 {
                    errors.push(RateError::LongText {
                        id: id.clone(),
                        field,
                    });
                }
            }
        }
        if rate.evidence.trim().is_empty() {
            errors.push(RateError::EmptyEvidence { id: id.clone() });
        }
        if rate.evidence.chars().count() > 500 {
            errors.push(RateError::LongText {
                id: id.clone(),
                field: "evidence",
            });
        }
        if rate
            .note
            .as_ref()
            .is_some_and(|note| note.chars().count() > 300)
        {
            errors.push(RateError::LongText {
                id: id.clone(),
                field: "note",
            });
        }
        if rate.archive.is_some() != rate.archived_on.is_some() {
            errors.push(RateError::ArchivePair { id: id.clone() });
        }
        if rate.lower_bound && rate.note.as_ref().is_none_or(|note| note.trim().is_empty()) {
            errors.push(RateError::LowerBoundWithoutNote { id });
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// The table the views price with: entries by exact client and model id.
#[derive(Debug, Default, Clone)]
pub(crate) struct RateTable {
    entries: Vec<UsageRate>,
    /// Indexes into `entries`, oldest `from` first.
    index: HashMap<(AccountClient, String), Vec<usize>>,
}

impl RateTable {
    pub(crate) fn new(file: RateFile) -> Self {
        let mut index: HashMap<(AccountClient, String), Vec<usize>> = HashMap::new();
        for (position, rate) in file.rates.iter().enumerate() {
            index
                .entry((rate.client, rate.model.clone()))
                .or_default()
                .push(position);
        }
        for positions in index.values_mut() {
            positions.sort_by(|a, b| file.rates[*a].from.cmp(&file.rates[*b].from));
        }
        Self {
            entries: file.rates,
            index,
        }
    }

    /// The shipped table, or an empty one and `true` when the file is invalid
    /// (the caller traces `usage.rates_invalid`).
    pub(crate) fn shipped() -> (Self, bool) {
        match RateFile::parse(SHIPPED) {
            Ok(file) => (Self::new(file), false),
            Err(_) => (Self::default(), true),
        }
    }

    /// The entry of the bucket's client whose `model` equals the bucket's exactly and whose
    /// `from` is the latest on or before the bucket hour's UTC date (usage.md 3.4).
    pub(crate) fn lookup(
        &self,
        client: AccountClient,
        model: &str,
        hour: i64,
    ) -> Option<&UsageRate> {
        if model.is_empty() {
            return None;
        }
        let day = DateTime::from_timestamp_millis(hour)?
            .format("%Y-%m-%d")
            .to_string();
        let positions = self.index.get(&(client, model.to_owned()))?;
        positions
            .iter()
            .rev()
            .map(|position| &self.entries[*position])
            .find(|rate| rate.from <= day)
    }

    pub(crate) fn models_for(
        &self,
        client: AccountClient,
        at: i64,
    ) -> impl Iterator<Item = &UsageRate> {
        let mut models: Vec<_> = self
            .index
            .iter()
            .filter(|((owner, _), _)| *owner == client)
            .filter_map(|((_, model), positions)| {
                self.lookup(client, model, at)
                    .map(|rate| (&self.entries[positions[0]].from, rate))
            })
            .collect();
        // The first effective S4 rate dates the model; later price changes keep its place.
        models.sort_by(|(left_date, left), (right_date, right)| {
            right_date
                .cmp(left_date)
                .then_with(|| left.model.cmp(&right.model))
        });
        models.into_iter().map(|(_, rate)| rate)
    }

    /// The entries named by `ids`, in id order.
    pub(crate) fn entries_for(&self, ids: &BTreeSet<String>) -> Vec<UsageRate> {
        let by_id: BTreeMap<&str, &UsageRate> = self
            .entries
            .iter()
            .map(|rate| (rate.id.as_str(), rate))
            .collect();
        ids.iter()
            .filter_map(|id| by_id.get(id.as_str()).map(|rate| (*rate).clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests;
