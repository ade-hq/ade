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

/// Whether `evidence` quotes `day`, as `2026-12-01` or in English words (`December 1, 2026`,
/// `1 Dec 2026`). The check cannot read the page; S4-L2's review compares the quote with it.
fn evidence_states(evidence: &str, day: NaiveDate) -> bool {
    let text = evidence.to_ascii_lowercase();
    [
        "%Y-%m-%d",
        "%B %-d, %Y",
        "%B %-d %Y",
        "%b %-d, %Y",
        "%b %-d %Y",
        "%-d %B %Y",
        "%-d %b %Y",
    ]
    .iter()
    .any(|pattern| text.contains(&day.format(pattern).to_string().to_ascii_lowercase()))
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
        // `from` is the effective date the page states (quoted in `evidence`), else the archive
        // capture's date, else `read_on` (5.11 rule 3). A later date than `read_on` is allowed
        // only as a stated effective date; an earlier one only with its evidence or archive.
        if let (Some(from), Some(read_on)) = (from, read_on) {
            let archived = rate
                .archive
                .is_some()
                .then_some(archived_on)
                .flatten()
                .flatten();
            let supported =
                from == read_on || archived == Some(from) || evidence_states(&rate.evidence, from);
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
