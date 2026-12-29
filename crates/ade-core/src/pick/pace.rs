//! The owner's choice of how much of this subscription's week to use for routed starts.

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use ade_platform::{Paths, open_regular_nofollow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    store::{AccountRecord, Store, StoreError},
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, AccountLimitWindow, LimitSource,
            SignInState, parse_limit_timestamp,
        },
        usage::UsagePaceMode,
    },
};

const FILE: &str = "account-pace.json";
const MAX_BYTES: usize = 256 * 1024;
const RESET_SHIFT: u64 = 12 * 60 * 60 * 1000;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mark {
    pace: UsagePaceMode,
    window: String,
    until: String,
    set_at: String,
}

#[derive(Default)]
pub(crate) struct Marks(BTreeMap<String, Mark>);

pub(crate) fn signed_out(row: &AccountRecord, at: i64) -> bool {
    let sign_in = &row.account.sign_in;
    matches!(sign_in.state, SignInState::SignedOut | SignInState::Expired)
        || sign_in
            .expires_at
            .as_deref()
            .and_then(parse_limit_timestamp)
            .is_some_and(|expires| expires <= at)
}

fn eligible(row: &AccountRecord, at: i64) -> bool {
    row.account.kind == AccountKind::Subscription
        && row.removed_at.is_none()
        && !row.profile_retired
        && !row.account.home.changed
        && !signed_out(row, at)
}

pub(crate) fn weekly_window(
    client: AccountClient,
    reading: &AccountLimitReading,
) -> Option<&AccountLimitWindow> {
    let applies = |window: &&AccountLimitWindow| match (client, reading.source) {
        (
            AccountClient::ClaudeCode,
            LimitSource::ClaudeStatusline
            | LimitSource::ClaudeUsageCommand
            | LimitSource::ClaudeUsageControl,
        ) => window.name == "seven_day" && window.model.is_none(),
        (AccountClient::Codex, LimitSource::CodexAppServer) => {
            matches!(window.name.as_str(), "codex.primary" | "codex.secondary")
                && window.model.is_none()
                && window.window_minutes == Some(10_080)
        }
        (AccountClient::Antigravity, LimitSource::AgyUsage) => {
            window.name == "Gemini Models.weekly"
        }
        _ => false,
    };
    let mut windows = reading.windows.iter().filter(applies);
    let window = windows.next()?;
    windows.next().is_none().then_some(window)
}

pub(crate) fn vendor_reset(
    reading: &AccountLimitReading,
    window: &AccountLimitWindow,
) -> Option<i64> {
    // Older statusline samples had no window length. The refusal fallback also has no
    // length and always marks its guessed window reached.
    let known_week = window.window_minutes == Some(10_080)
        || reading.source == LimitSource::ClaudeStatusline
            && !window.reached
            && window.used_percent.is_some();
    if reading.incomplete || !known_week {
        return None;
    }
    parse_limit_timestamp(window.resets_at.as_deref()?)
}

impl Mark {
    pub(crate) fn new(window: &AccountLimitWindow, until: i64, at: i64) -> Self {
        Self {
            pace: UsagePaceMode::Full,
            window: window.name.clone(),
            until: timestamp(until),
            set_at: timestamp(at),
        }
    }

    fn times(&self) -> Option<(i64, i64)> {
        let set = parse_limit_timestamp(&self.set_at)?;
        let end = parse_limit_timestamp(&self.until)?;
        (self.pace == UsagePaceMode::Full && !self.window.is_empty() && set < end)
            .then_some((set, end))
    }

    fn moved(&self, row: &AccountRecord, reading: &AccountLimitReading, at: i64) -> bool {
        let Some((set, end)) = self.times() else {
            return false;
        };
        let Some(observed) = parse_limit_timestamp(&reading.read_at) else {
            return false;
        };
        if !(set..=at).contains(&observed) {
            return false;
        }
        weekly_window(row.account.client, reading)
            .and_then(|window| vendor_reset(reading, window))
            .is_some_and(|reset| reset.abs_diff(end) > RESET_SHIFT)
    }

    fn until(&self, row: &AccountRecord, at: i64) -> Option<i64> {
        let (set, end) = self.times()?;
        let known_window = match row.account.client {
            AccountClient::ClaudeCode => self.window == "seven_day",
            AccountClient::Codex => {
                matches!(self.window.as_str(), "codex.primary" | "codex.secondary")
            }
            AccountClient::Antigravity => self.window == "Gemini Models.weekly",
            _ => false,
        };
        (eligible(row, at)
            && known_window
            && (set..end).contains(&at)
            && !row
                .account
                .limits
                .as_ref()
                .is_some_and(|read| self.moved(row, read, at)))
        .then_some(end)
    }
}

impl Marks {
    pub(crate) fn read(config: &Path) -> Self {
        Self::read_file(&config.join(FILE)).unwrap_or_default()
    }

    fn read_file(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        open_regular_nofollow(path)
            .ok()?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let entries: BTreeMap<String, Value> = serde_json::from_slice(&bytes).ok()?;
        Some(Self(
            entries
                .into_iter()
                .filter_map(|(id, value)| {
                    Uuid::parse_str(&id)
                        .ok()
                        .filter(|id| id.get_version_num() == 7)?;
                    let mark: Mark = serde_json::from_value(value).ok()?;
                    mark.times()?;
                    Some((id, mark))
                })
                .collect(),
        ))
    }

    pub(crate) fn until(&self, row: &AccountRecord, at: i64) -> Option<i64> {
        self.0.get(&row.account.id)?.until(row, at)
    }

    pub(crate) fn invalidated(&self, row: &AccountRecord, at: i64) -> bool {
        self.0
            .get(&row.account.id)
            .is_some_and(|mark| mark.until(row, at).is_none())
    }

    pub(crate) fn set(
        mut self,
        paths: &dyn Paths,
        store: &Store,
        id: &str,
        mark: Option<Mark>,
        at: i64,
    ) -> Result<bool, StoreError> {
        let before = self.0.clone();
        self.0.remove(id);
        let ids: Vec<_> = self.0.keys().cloned().collect();
        for id in ids {
            if store
                .account(&id)?
                .and_then(|row| self.until(&row, at))
                .is_none()
            {
                self.0.remove(&id);
            }
        }
        if let Some(mark) = mark {
            self.0.insert(id.to_owned(), mark);
        }
        if before == self.0 {
            return Ok(false);
        }
        self.write(paths)?;
        Ok(true)
    }

    pub(crate) fn remove(&mut self, paths: &dyn Paths, id: &str) -> Result<(), StoreError> {
        if self.0.remove(id).is_some() {
            self.write(paths)?;
        }
        Ok(())
    }

    fn write(&self, paths: &dyn Paths) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec(&self.0)?;
        if bytes.len() > MAX_BYTES {
            return Err(StoreError::InvalidData(
                "account pace file exceeds its limit",
            ));
        }
        let dir = &paths.dirs().config;
        paths.ensure_private_dir(dir)?;
        let path = dir.join(format!(".account-pace-{}.tmp", Uuid::now_v7()));
        let mut file = paths.create_private_file(&path)?;
        let temp = Temporary(path);
        let synced = file
            .write_all(&bytes)
            .map_err(StoreError::from)
            .and_then(|()| paths.sync_file(&file).map_err(StoreError::from));
        drop(file);
        synced?;
        // Same replace operation as pick-policy.json. Directory sync follows publication.
        fs::rename(&temp.0, dir.join(FILE))?;
        let _ = paths.sync_dir(dir);
        Ok(())
    }
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_bad_pace_entry_does_not_hide_its_neighbor_but_an_oversized_file_does() {
        let config = tempfile::tempdir().unwrap();
        let file = config.path().join(FILE);
        let valid = Uuid::now_v7().to_string();
        let damaged = Uuid::now_v7().to_string();
        fs::write(
            &file,
            serde_json::to_vec(&json!({
                valid.clone(): {
                    "pace": "full", "window": "codex.secondary",
                    "until": timestamp(2000), "set_at": timestamp(1000),
                },
                damaged: {
                    "pace": "full", "window": "codex.secondary",
                    "until": "invalid", "set_at": timestamp(1000),
                },
            }))
            .unwrap(),
        )
        .unwrap();
        let marks = Marks::read(config.path());
        assert_eq!(marks.0.len(), 1);
        assert_eq!(marks.0[&valid].times(), Some((1000, 2000)));

        let mut too_long = fs::read(&file).unwrap();
        too_long.resize(MAX_BYTES + 1, b' ');
        fs::write(&file, too_long).unwrap();
        assert!(Marks::read(config.path()).0.is_empty());
    }
}
