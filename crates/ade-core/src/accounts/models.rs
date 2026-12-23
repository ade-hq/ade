//! Read-only launch choices from the account's home and the S4 rate table.
use std::{collections::HashSet, fs::File, io::Read, path::Path};

use serde_json::Value;

use super::{Result, get, internal, invalid, select};
use crate::{
    supervisor::{Service, now},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountModelOption, ModelOptionsResult, ResolveArgs,
        },
        common::ErrorCode,
    },
};

impl Service {
    pub(crate) fn account_model_options(&self, args: &ResolveArgs) -> Result<ModelOptionsResult> {
        let store = self.store_handle().ok_or_else(internal)?;
        let account = {
            let store = store.lock().expect("store poisoned");
            match select(&store, args) {
                Ok((id, _)) => {
                    let row = get(&store, &id)?;
                    if row.account.client != args.client {
                        return Err(invalid("/args/account_id", "client_mismatch"));
                    }
                    Some(row)
                }
                Err(error) if error.code == ErrorCode::NoAccount => None,
                Err(error) => return Err(error),
            }
        };
        let mut models = Vec::new();
        let default_model = account.as_ref().and_then(|row| {
            let home = row.canonical.as_path();
            match args.client {
                AccountClient::ClaudeCode | AccountClient::Antigravity => {
                    let settings = json(&home.join("settings.json"), false)?;
                    model_id(settings["model"].as_str()?)
                }
                AccountClient::Codex => {
                    let config = read(&home.join("config.toml"))
                        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
                        .unwrap_or_default();
                    let catalogue = config
                        .get("model_catalog_json")
                        .and_then(toml::Value::as_str)
                        .unwrap_or("models_cache.json");
                    models.extend(codex_models(&home.join(catalogue), row.account.kind));
                    config.get("model")?.as_str().and_then(model_id)
                }
                AccountClient::OpenCode2 => {
                    let settings = json(&home.join("config/opencode/opencode.json"), true)?;
                    model_id(settings["model"].as_str()?)
                }
                AccountClient::QwenCode => {
                    let settings = json(&home.join("settings.json"), true)?;
                    let auth = if row.account.kind == AccountKind::Subscription {
                        Some("qwen-subscription")
                    } else {
                        settings["security"]["auth"]["selectedType"].as_str()
                    };
                    if let Some(auth) = auth
                        && let Some(entries) = settings["modelProviders"][auth].as_array()
                    {
                        for id in entries
                            .iter()
                            .filter_map(|entry| entry["id"].as_str().and_then(model_id))
                        {
                            models.push((id, None));
                        }
                    }
                    model_id(settings["model"]["name"].as_str()?)
                }
            }
        });
        let at = now();
        let rates = &self.usage.rates;
        // Codex access comes from the selected account's catalogue. Prices annotate
        // those entries; neither a price nor a configured default proves access.
        if args.client != AccountClient::Codex {
            for rate in rates.models_for(args.client, at) {
                models.push((rate.model.clone(), None));
            }
            if let Some(id) = &default_model {
                models.push((id.clone(), None));
            }
        }
        let mut seen = HashSet::new();
        models.retain(|(id, _)| seen.insert(id.clone()));
        if !matches!(
            args.client,
            AccountClient::Codex | AccountClient::ClaudeCode
        ) {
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
            codex_hooks_question: None,
            efforts: efforts.iter().map(|level| (*level).to_owned()).collect(),
        })
    }
}

fn codex_models(path: &Path, kind: AccountKind) -> Vec<(String, Option<Vec<String>>)> {
    let Some(catalogue) = json(path, false) else {
        return Vec::new();
    };
    let Some(entries) = catalogue["models"].as_array() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|entry| {
            entry["visibility"] == "list"
                && (kind != AccountKind::ApiKey || entry["supported_in_api"] == true)
        })
        .filter_map(|entry| {
            let id = entry["slug"].as_str().and_then(model_id)?;
            let efforts = entry["supported_reasoning_levels"]
                .as_array()
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(|level| {
                            level["effort"]
                                .as_str()
                                .filter(|value| valid_effort(value))
                                .map(str::to_owned)
                        })
                        .collect()
                });
            Some((id, efforts))
        })
        .collect()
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
