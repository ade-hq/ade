//! Legacy model-options projection and helpers for reading local sources.
use std::{fs::File, io::Read, path::Path};

use serde_json::Value;

use super::Result;
use crate::{
    supervisor::Service,
    wire::accounts::{
        AccountClient, ModelCatalogSource as Source, ModelOptionsResult, ResolveArgs,
    },
};

impl Service {
    pub(crate) fn account_model_options(&self, args: &ResolveArgs) -> Result<ModelOptionsResult> {
        let mut options = self.read_model_catalog(args)?;
        // This client cannot be told whose names these are, so a Claude subscription gives it no
        // list, as before there was one.
        let listed = options.catalog.take().and_then(|catalog| catalog.source);
        if args.client == AccountClient::ClaudeCode
            && matches!(listed, Some(Source::VendorClient | Source::Documented))
        {
            options.models.clear();
        }
        options.refresh_throttled = None;
        for row in &mut options.models {
            row.display_name = None;
            row.resolved_id = None;
        }
        options.codex_hooks_question = None;
        options.default_model_source = None;
        Ok(options)
    }
}

pub(crate) fn valid_effort(value: &str) -> bool {
    value.len() <= 32
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

pub(crate) fn model_id(value: &str) -> Option<String> {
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
