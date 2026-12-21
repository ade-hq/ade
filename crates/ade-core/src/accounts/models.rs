//! Read-only launch choices from the account's home and the S4 rate table.
use std::{collections::HashSet, fs::File, io::Read, path::Path};

use serde_json::Value;

use super::Result;
use crate::{
    supervisor::{Service, now},
    wire::accounts::{AccountClient, AccountModelOption, ModelOptionsResult, ResolveArgs},
};

impl Service {
    pub(crate) fn account_model_options(&self, args: &ResolveArgs) -> Result<ModelOptionsResult> {
        if matches!(args.client, AccountClient::Codex | AccountClient::QwenCode) {
            let mut options = self.read_model_catalog(args)?;
            options.catalog = None;
            options.refresh_throttled = None;
            for row in &mut options.models {
                row.display_name = None;
            }
            return Ok(options);
        }
        let account = self.model_catalog_account(args)?;
        let mut models = Vec::new();
        let eligible = account
            .as_ref()
            .filter(|row| self.catalogue_access(row).is_ok());
        let mut default_model = eligible.and_then(|row| {
            let home = row.canonical.as_path();
            match args.client {
                AccountClient::ClaudeCode | AccountClient::Antigravity => {
                    let settings = json(&home.join("settings.json"), false)?;
                    model_id(settings["model"].as_str()?)
                }
                AccountClient::OpenCode2 => {
                    let settings = json(&home.join("config/opencode/opencode.json"), true)?;
                    model_id(settings["model"].as_str()?)
                }
                AccountClient::Codex | AccountClient::QwenCode => None,
            }
        });
        let unavailable = if let Some(row) = eligible {
            !self.catalogue_still_selected(args, row)?
        } else {
            account.is_some()
        };
        if unavailable {
            models.clear();
            default_model = None;
        }
        let at = now();
        let rates = &self.usage.rates;
        if !unavailable {
            for rate in rates.models_for(args.client, at) {
                models.push((rate.model.clone(), None));
            }
            if let Some(id) = &default_model {
                models.push((id.clone(), None));
            }
        }
        let mut seen = HashSet::new();
        models.retain(|(id, _)| seen.insert(id.clone()));
        if args.client != AccountClient::ClaudeCode {
            models.sort_by(|(left, _), (right, _)| left.cmp(right));
        }
        let models = models
            .into_iter()
            .map(|(id, efforts)| AccountModelOption {
                output_micros_per_mtok: rates
                    .lookup(args.client, &id, at)
                    .map(|rate| rate.micros_per_mtok.output),
                id,
                efforts,
                display_name: None,
            })
            .collect();
        let efforts = args.client.definition().capabilities.effort_options;
        Ok(ModelOptionsResult {
            default_model,
            models,
            catalog: None,
            refresh_throttled: None,
            efforts: efforts.iter().map(|level| (*level).to_owned()).collect(),
        })
    }
}

pub(super) fn valid_effort(value: &str) -> bool {
    value.len() <= 32
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

pub(super) fn model_id(value: &str) -> Option<String> {
    (value.len() <= 200
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/@+[]-".contains(&byte)))
    .then(|| value.to_owned())
}

pub(super) fn read(path: &Path) -> Option<String> {
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let bytes = File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (bytes as u64 <= MAX_BYTES).then_some(text)
}

pub(super) fn json(path: &Path, comments: bool) -> Option<Value> {
    let text = read(path)?;
    let text = if comments {
        crate::agents::qwen::strip_comments(&text)
    } else {
        text
    };
    serde_json::from_str(&text).ok()
}
