//! The model catalogue visible to an OpenAI key supplied to adehq.

use std::{collections::HashSet, time::Duration};

use ade_platform::SecretValue;
use reqwest::{StatusCode, Url, header::HeaderValue};
use serde_json::Value;

use super::{
    Service, Why,
    anthropic::{Failure, client, response_failure, transport},
    model, model_id,
    vendor_key::{CheckedModels, payer_ref},
};

pub(super) const ENDPOINT: &str = "https://api.openai.com/v1/models";
const DEADLINE: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn check(
    service: &Service,
    url: Url,
    key: &SecretValue,
) -> Result<CheckedModels, Failure> {
    let runtime = service.runtime_handle.get().ok_or(Why::SourceFailed)?;
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, list(url, key))
            .await
            .map_err(|_| Why::Timeout)?
    })
}

pub(super) fn key_is_unauthorized(service: &Service, url: Url, key: &SecretValue) -> bool {
    service.runtime_handle.get().is_some_and(|runtime| {
        runtime.block_on(async {
            tokio::time::timeout(DEADLINE, request(url, key))
                .await
                .is_ok_and(|result| {
                    result.is_ok_and(|answer| answer.status() == StatusCode::UNAUTHORIZED)
                })
        })
    })
}

async fn request(url: Url, key: &SecretValue) -> Result<reqwest::Response, Failure> {
    let mut bearer = b"Bearer ".to_vec();
    bearer.extend_from_slice(key.expose());
    let mut authorization =
        HeaderValue::from_maybe_shared(bearer).map_err(|_| Why::AuthRequired)?;
    authorization.set_sensitive(true);
    let client = client().no_proxy().build().map_err(|_| Why::SourceFailed)?;
    Ok(client
        .get(url)
        .header(reqwest::header::AUTHORIZATION, authorization)
        .send()
        .await
        .map_err(transport)?)
}

async fn list(url: Url, key: &SecretValue) -> Result<CheckedModels, Failure> {
    let mut response = request(url, key).await?;
    if response.status() != StatusCode::OK {
        return Err(response_failure(&response));
    }
    let payer = payer_ref(response.headers(), "openai-organization", key)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > MAX_BYTES - body.len() {
            return Err(Why::InvalidCatalog.into());
        }
        body.extend(chunk);
    }
    let reply: Value = serde_json::from_slice(&body).map_err(|_| Why::InvalidCatalog)?;
    if reply["object"] != "list" {
        return Err(Why::InvalidCatalog.into());
    }
    let mut ids = HashSet::new();
    let models = reply["data"]
        .as_array()
        .ok_or(Why::InvalidCatalog)?
        .iter()
        .filter(|entry| entry["object"] == "model")
        .filter_map(|entry| model_id(entry["id"].as_str()?))
        .filter(|id| ids.insert(id.clone()))
        .map(|id| model(id, None, None))
        .collect();
    CheckedModels::from_response(payer, models, key).map_err(Into::into)
}
