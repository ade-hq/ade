//! The model catalogue visible to an OpenAI key supplied to adehq.

use std::{collections::HashSet, time::Duration};

use ade_platform::SecretValue;
use reqwest::{StatusCode, Url, header::HeaderValue};
use serde_json::Value;

use super::{
    Service, Why,
    anthropic::{client, transport},
    model, model_id, parse_rows,
    vendor_key::{CheckedModels, payer_ref},
};

pub(super) const ENDPOINT: &str = "https://api.openai.com/v1/models";
const DEADLINE: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn check(service: &Service, url: Url, key: &SecretValue) -> Result<CheckedModels, Why> {
    let runtime = service.runtime_handle.get().ok_or(Why::SourceFailed)?;
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, list(url, key))
            .await
            .map_err(|_| Why::Timeout)?
    })
}

async fn list(url: Url, key: &SecretValue) -> Result<CheckedModels, Why> {
    let mut bearer = b"Bearer ".to_vec();
    bearer.extend_from_slice(key.expose());
    let mut authorization =
        HeaderValue::from_maybe_shared(bearer).map_err(|_| Why::AuthRequired)?;
    authorization.set_sensitive(true);
    let client = client().no_proxy().build().map_err(|_| Why::SourceFailed)?;
    let mut response = client
        .get(url)
        .header(reqwest::header::AUTHORIZATION, authorization)
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err(Why::AuthRequired),
        StatusCode::FORBIDDEN => return Err(Why::AccessDenied),
        StatusCode::TOO_MANY_REQUESTS => return Err(Why::RateLimited),
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => return Err(Why::Timeout),
        _ => return Err(Why::SourceFailed),
    }
    let payer = payer_ref(response.headers(), "openai-organization", key)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > MAX_BYTES - body.len() {
            return Err(Why::InvalidCatalog);
        }
        body.extend(chunk);
    }
    let reply: Value = serde_json::from_slice(&body).map_err(|_| Why::InvalidCatalog)?;
    if reply["object"] != "list" {
        return Err(Why::InvalidCatalog);
    }
    let mut ids = HashSet::new();
    let models = parse_rows(&reply["data"], |entry| {
        if entry["object"] != "model" {
            return Err(Why::InvalidCatalog);
        }
        let id = entry["id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        Ok(ids.insert(id.clone()).then(|| model(id, None, None)))
    })?;
    CheckedModels::from_response(payer, models, key)
}
