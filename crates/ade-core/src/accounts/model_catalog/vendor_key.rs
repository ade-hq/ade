//! Responses safe to display or store after checking a pasted key.

use ade_platform::SecretValue;
use reqwest::header::HeaderMap;

use super::{AccountModelOption, Why};

pub(in crate::accounts) struct CheckedModels {
    pub(crate) payer_ref: Option<String>,
    pub(crate) models: Vec<AccountModelOption>,
    pub(crate) models_error: Option<Why>,
}

impl CheckedModels {
    pub(super) fn from_response(
        payer_ref: Option<String>,
        models: Vec<AccountModelOption>,
        key: &SecretValue,
    ) -> Result<Self, Why> {
        for model in &models {
            ensure_no_echo(&model.id, key)?;
            if let Some(name) = &model.display_name {
                ensure_no_echo(name, key)?;
            }
        }
        Ok(Self {
            payer_ref,
            models,
            models_error: None,
        })
    }
}

pub(super) fn payer_ref(
    headers: &HeaderMap,
    name: &'static str,
    key: &SecretValue,
) -> Result<Option<String>, Why> {
    let Some(header) = headers.get(name).and_then(|value| value.to_str().ok()) else {
        return Ok(None);
    };
    ensure_no_echo(header, key)?;
    let Some(last_four) = header.get(header.len().saturating_sub(4)..) else {
        return Ok(None);
    };
    Ok(
        (last_four.len() == 4 && last_four.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .then(|| last_four.to_owned()),
    )
}

pub(super) fn ensure_no_echo(text: &str, key: &SecretValue) -> Result<(), Why> {
    if key.is_empty()
        || text
            .as_bytes()
            .windows(key.len())
            .any(|window| window == key.expose())
    {
        return Err(Why::InvalidCatalog);
    }
    Ok(())
}
