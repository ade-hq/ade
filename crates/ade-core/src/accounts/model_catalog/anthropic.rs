use std::{collections::HashSet, error::Error, ffi::OsStr, io, time::Duration};

use ade_platform::SecretValue;
use chrono::DateTime;
use reqwest::{Client, StatusCode, header::HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    MAX_MODELS, Why, label, model, model_id, parse_rows,
    vendor_key::{CheckedModels, ensure_no_echo, payer_ref},
};
use crate::{
    store::AccountRecord,
    supervisor::{Service, now},
    wire::accounts::{AccountModelOption, HomeLocation},
};

const KEY: &str = "ANTHROPIC_API_KEY";
pub(super) const ENDPOINT: &str = "https://api.anthropic.com/v1/models";
const DEADLINE: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGES: usize = 32;

pub(super) struct Key(HeaderValue);

impl Key {
    pub(super) fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(self.0.as_bytes()).into()
    }
}

pub(super) fn account_key(service: &Service, row: &AccountRecord) -> Result<Key, Why> {
    service.catalogue_access(row)?;
    let home = row.canonical.as_path();
    let env = service
        .platform
        .shells
        .base_environment(false)
        .map_err(|_| Why::Unsupported)?;
    service.catalogue_access(row)?;
    let settings = super::super::billing_route::claude_api_settings(service, home, &env.env)?;
    let configured = settings["env"][KEY].as_str();
    let inherited = env.env.get(OsStr::new(KEY)).and_then(OsStr::to_str);
    let key = match (configured, inherited, row.account.home.location) {
        (Some(key), None, _) => key,
        (Some(key), Some(shell), _) if key == shell => key,
        (None, Some(key), HomeLocation::ClientDefault) => key,
        (None, None, _) => return Err(Why::AuthRequired),
        _ => return Err(Why::Unsupported),
    };
    if key.is_empty() {
        return Err(Why::AuthRequired);
    }
    let mut key = HeaderValue::from_str(key).map_err(|_| Why::AuthRequired)?;
    key.set_sensitive(true);
    Ok(Key(key))
}

pub(in crate::accounts) struct Failure {
    pub(in crate::accounts) why: Why,
    pub(in crate::accounts) retry_after: Option<Duration>,
}

impl From<Why> for Failure {
    fn from(why: Why) -> Self {
        Self {
            why,
            retry_after: None,
        }
    }
}

pub(super) type FetchResult = Result<Vec<AccountModelOption>, Failure>;

pub(super) fn fetch(service: &Service, key: Key) -> FetchResult {
    let runtime = service.runtime_handle.get().ok_or(Why::SourceFailed)?;
    runtime.block_on(async {
        let url = reqwest::Url::parse(ENDPOINT).expect("valid Models API endpoint");
        tokio::time::timeout(DEADLINE, list(url, key, None))
            .await
            .map_err(|_| Why::Timeout)?
            .map(|checked| checked.models)
    })
}

pub(super) fn check(
    service: &Service,
    url: reqwest::Url,
    key: &SecretValue,
) -> Result<CheckedModels, Failure> {
    let runtime = service.runtime_handle.get().ok_or(Why::SourceFailed)?;
    let mut header = HeaderValue::from_bytes(key.expose()).map_err(|_| Why::AuthRequired)?;
    header.set_sensitive(true);
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, list(url, Key(header), Some(key)))
            .await
            .map_err(|_| Why::Timeout)?
    })
}

pub(super) fn client() -> reqwest::ClientBuilder {
    #[expect(
        deprecated,
        reason = "use the ring provider already in ADE's cross-platform build"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
}

async fn list(
    endpoint: reqwest::Url,
    key: Key,
    submitted: Option<&SecretValue>,
) -> Result<CheckedModels, Failure> {
    let http = if submitted.is_some() {
        client().no_proxy()
    } else {
        client()
    }
    .build()
    .map_err(|_| Why::SourceFailed)?;
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut remaining = MAX_BYTES;
    let mut count = 0;
    let mut payer = None;
    let mut pages = 0;
    loop {
        pages += 1;
        if submitted.is_none() && pages > MAX_PAGES {
            return Err(Why::InvalidCatalog.into());
        }
        let mut url = endpoint.clone();
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("limit", "100");
            if let Some(cursor) = &cursor {
                query.append_pair("after_id", cursor);
            }
        }
        let mut response = http
            .get(url)
            .header("anthropic-version", "2026-10-21")
            .header("x-api-key", key.0.clone())
            .send()
            .await
            .map_err(transport)?;
        if response.status() != StatusCode::OK {
            return Err(response_failure(&response));
        }
        if let Some(secret) = submitted {
            let reported = payer_ref(response.headers(), "anthropic-organization-id", secret)?;
            if let Some(reported) = reported {
                if payer.as_ref().is_some_and(|previous| previous != &reported) {
                    return Err(Why::InvalidCatalog.into());
                }
                payer = Some(reported);
            }
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            remaining = remaining
                .checked_sub(chunk.len())
                .ok_or(Why::InvalidCatalog)?;
            body.extend(chunk);
        }
        let page: Value = serde_json::from_slice(&body).map_err(|_| Why::InvalidCatalog)?;
        let (page_rows, next, len) = parse_vendor_page(&page, submitted.is_some())?;
        if submitted.is_none() {
            count += len;
            if count > MAX_MODELS {
                return Err(Why::InvalidCatalog.into());
            }
        }
        rows.extend(page_rows);
        let Some(next) = next else {
            return match submitted {
                Some(secret) => {
                    CheckedModels::from_response(payer, rows, secret).map_err(Into::into)
                }
                None => Ok(CheckedModels {
                    payer_ref: None,
                    models: rows,
                    models_error: None,
                }),
            };
        };
        if let Some(secret) = submitted {
            ensure_no_echo(&next, secret)?;
        }
        if !seen.insert(next.clone()) {
            return Err(Why::InvalidCatalog.into());
        }
        cursor = Some(next);
    }
}

#[cfg(test)]
fn parse_page(page: &Value) -> Result<(Vec<AccountModelOption>, Option<String>, usize), Why> {
    parse_vendor_page(page, false)
}

fn parse_vendor_page(
    page: &Value,
    owned: bool,
) -> Result<(Vec<AccountModelOption>, Option<String>, usize), Why> {
    let entries = page["data"].as_array().ok_or(Why::InvalidCatalog)?;
    let parse = |entry: &Value| {
        if entry["type"] != "model" {
            return Err(Why::InvalidCatalog);
        }
        let id = entry["id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        match entry["lifecycle"].as_str() {
            Some("active") => {}
            None if owned && entry.get("lifecycle").is_none() => {}
            Some("retired" | "deprecated") => return Ok(None),
            _ => return Err(Why::InvalidCatalog),
        }
        let name = label(&entry["display_name"]).ok_or(Why::InvalidCatalog)?;
        Ok(Some(model(id, Some(name), None)))
    };
    let rows = if owned {
        entries
            .iter()
            .filter_map(|entry| parse(entry).ok().flatten())
            .collect()
    } else {
        parse_rows(&page["data"], parse)?
    };
    let next = if page["has_more"].as_bool().ok_or(Why::InvalidCatalog)? {
        let last = page["last_id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        if !entries.last().is_some_and(|row| row["id"] == last) {
            return Err(Why::InvalidCatalog);
        }
        Some(last)
    } else {
        None
    };
    Ok((rows, next, entries.len()))
}

pub(super) fn response_failure(response: &reqwest::Response) -> Failure {
    let why = match response.status() {
        StatusCode::UNAUTHORIZED => Why::AuthRequired,
        StatusCode::FORBIDDEN => Why::AccessDenied,
        StatusCode::TOO_MANY_REQUESTS => Why::RateLimited,
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => Why::Timeout,
        _ => Why::SourceFailed,
    };
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(retry_delay);
    Failure { why, retry_after }
}

fn retry_delay(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let ms = DateTime::parse_from_rfc2822(value).ok()?.timestamp_millis() - now();
    Some(Duration::from_millis(ms.max(0) as u64))
}

pub(super) fn transport(error: reqwest::Error) -> Why {
    if error.is_timeout() {
        return Why::Timeout;
    }
    if error.is_connect() && error.is_dns() {
        return Why::Offline;
    }
    let mut cause = error.source();
    while let Some(current) = cause {
        if current.downcast_ref::<io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NetworkDown
            )
        }) {
            return Why::Offline;
        }
        cause = current.source();
    }
    Why::SourceFailed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use reqwest::dns::{Name, Resolve, Resolving};
    use serde_json::json;

    use super::*;

    struct FailedDns;

    impl Resolve for FailedDns {
        fn resolve(&self, _: Name) -> Resolving {
            Box::pin(async {
                let error: Box<dyn Error + Send + Sync> =
                    Box::new(io::Error::other("fixture DNS lookup failed"));
                Err(error)
            })
        }
    }

    #[tokio::test]
    async fn resolver_failure_during_connect_is_offline() {
        let error = client()
            .no_proxy()
            .dns_resolver(Arc::new(FailedDns))
            .build()
            .unwrap()
            .get("https://catalogue.invalid/v1/models")
            .send()
            .await
            .unwrap_err();
        assert!(error.is_dns() && error.is_connect());
        assert_eq!(transport(error), Why::Offline);
    }

    #[test]
    fn model_page_keeps_vendor_labels_and_follows_the_cursor_past_deprecated_rows() {
        let mut page: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/model_catalog/anthropic-models.json"
        ))
        .unwrap();
        let (rows, next, count) = parse_page(&page).unwrap();
        assert_eq!(count, 2);
        assert_eq!(next.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "claude-opus-5-5");
        assert_eq!(rows[0].display_name.as_deref(), Some("Claude Opus 5.5"));
        page["last_id"] = json!("wrong-cursor");
        assert_eq!(parse_page(&page).unwrap_err(), Why::InvalidCatalog);
        let (rows, cursor, _) = parse_page(&json!({"data": [], "has_more": false})).unwrap();
        assert!(rows.is_empty());
        assert!(cursor.is_none());
    }

    #[test]
    fn a_large_key_model_page_skips_unknown_rows() {
        let mut entries: Vec<_> = (0..513)
            .map(|number| json!({"type": "model", "id": format!("model-{number}"), "display_name": "Model"}))
            .collect();
        entries.push(json!({"type": "future_entry", "id": "ignored"}));
        let (rows, next, count) =
            parse_vendor_page(&json!({"data": entries, "has_more": false}), true).unwrap();
        assert_eq!(count, 514);
        assert_eq!(rows.len(), 513);
        assert!(next.is_none());
    }
}
