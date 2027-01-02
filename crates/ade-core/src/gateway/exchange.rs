//! Count, reserve and settle a single vendor request. A verified generation
//! supplies the binding and prices. The loopback listener still refuses paid
//! work until the launch adapters wire this exchange to the linked key.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::SecretValue;

use reqwest::{
    Client, RequestBuilder, Response,
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, HeaderValue, RETRY_AFTER},
};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use super::{
    Binding, PriorUsage,
    admission::{Admission, RequestInput, VendorCount},
    stream::{CacheLifetime, Provider, RegionalPrice, Usage, UsageIssue},
};
use crate::{
    store::{
        Store,
        spending::{Hold, Line, gateway::Rejected},
    },
    supervisor::now,
    wire::usage::UsageMicros,
};

mod request;
#[cfg(test)]
mod tests;

use request::Prepared;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const COUNTER_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_IDLE: Duration = Duration::from_secs(300);
// A local client can pause while painting or draining its own output.
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(2);
const RESPONSE_BUFFER: usize = 32 * 1024;
const MAX_COUNT_BYTES: usize = 4 * 1024;
const MAX_RESPONSE_JSON_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Upstream {
    http: Client,
    #[cfg(test)]
    loopback: Option<std::net::SocketAddr>,
}

/// Price terms from the core catalogue for one allowed request model.
pub struct Model<'a> {
    pub provider: Provider,
    pub id: &'a str,
    pub dated_id: Option<&'a str>,
    pub input_window: u64,
    pub rates: UsageMicros,
    pub short_write_rate: u64,
    /// Actual reconciliation if a vendor reports input above its short tier.
    /// Inference admission never uses this tariff.
    pub long: Option<LongPrice>,
    pub regional_price: RegionalPrice,
}

#[derive(Clone)]
pub struct LongPrice {
    pub above_input_tokens: u64,
    pub rates: UsageMicros,
}

struct Attempt {
    terminal_id: String,
    generation: i64,
    id: String,
    account_id: String,
    key_slot: String,
    project_id: Option<String>,
    task_id: Option<String>,
    model: String,
    amount_minor: u64,
    created_at: i64,
}

impl Attempt {
    fn hold(&self) -> Hold<'_> {
        Hold {
            line: Line {
                terminal_id: &self.terminal_id,
                generation: self.generation,
                id: &self.id,
            },
            account_id: &self.account_id,
            key_slot: Some(&self.key_slot),
            project_id: self.project_id.as_deref(),
            task_id: self.task_id.as_deref(),
            model: &self.model,
            amount_minor: self.amount_minor,
            created_at: self.created_at,
        }
    }
}

struct Settlement {
    provider: Provider,
    dated_id: Option<String>,
    rates: UsageMicros,
    short_write_rate: u64,
    long: Option<LongPrice>,
    regional_price: RegionalPrice,
    lifetime: CacheLifetime,
}

pub struct Request<'a> {
    pub binding: Binding,
    pub key_slot: Uuid,
    pub project_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    pub model: &'a Model<'a>,
    pub body: Value,
    pub prior: Option<PriorUsage<'a>>,
    pub after_compaction: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    TooLarge,
    UnsupportedOption,
    UnsupportedInput,
    ClaudeContextManagement,
    VendorSummary,
    PaidTool,
    UnknownPrice,
    CountUnavailable,
    SpendingOff,
    Replaced,
    Restored,
    Limit,
    Held,
    TooSmall,
    ModelStopped,
    Storage,
}

impl Failure {
    pub fn explanation(self) -> Option<&'static str> {
        match self {
            Self::ClaudeContextManagement => Some(
                "The Claude settings on this computer enable context management. Linked-key sessions cannot use it.",
            ),
            Self::VendorSummary => {
                Some("Vendor-written summaries are disabled for linked-key starts.")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Settled,
    NotSent,
    /// The vendor refused before any answer and does not bill such a refusal.
    NotBilled,
    Unresolved(UsageIssue),
    ModelStopped,
}

impl From<Rejected> for Failure {
    fn from(value: Rejected) -> Self {
        match value {
            Rejected::Off => Self::SpendingOff,
            Rejected::Replaced => Self::Replaced,
            Rejected::Restored => Self::Restored,
            Rejected::Stopped => Self::ModelStopped,
            Rejected::Limit => Self::Limit,
            Rejected::Held => Self::Held,
            Rejected::TooSmall => Self::TooSmall,
        }
    }
}

impl Upstream {
    pub fn new() -> Result<Self, Failure> {
        Ok(Self {
            http: Self::client(true)?,
            #[cfg(test)]
            loopback: None,
        })
    }

    #[cfg(test)]
    fn loopback(address: std::net::SocketAddr) -> Result<Self, Failure> {
        assert!(address.ip().is_loopback());
        Ok(Self {
            http: Self::client(false)?,
            loopback: Some(address),
        })
    }

    fn client(https_only: bool) -> Result<Client, Failure> {
        #[expect(
            deprecated,
            reason = "use the ring provider already in ADE's cross-platform build"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        Client::builder()
            .https_only(https_only)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(STREAM_IDLE)
            .build()
            .map_err(|_| Failure::Unavailable)
    }

    /// The binding comes from pass authentication and the key from the live
    /// core's verified slot. No request value chooses either one. The caller
    /// owns the downstream connection and closes it after this HTTP response.
    pub async fn forward<W: AsyncWrite + Unpin>(
        &self,
        store: &Arc<Mutex<Store>>,
        request: Request<'_>,
        key: &str,
        writer: &mut W,
    ) -> Result<Outcome, Failure> {
        let model = request.model;
        let provider = model.provider;
        let client = provider.client();
        let client_name = provider.client_name();
        if model
            .long
            .as_ref()
            .is_some_and(|long| long.above_input_tokens < client.input_ceiling())
        {
            return Err(Failure::TooLarge);
        }
        let mut prepared = Prepared::new(request.body, model)?;
        let reserve_rates = match prepared.lifetime {
            CacheLifetime::Short => UsageMicros {
                cache_write: model.short_write_rate,
                ..model.rates.clone()
            },
            CacheLifetime::Long => model.rates.clone(),
        };
        let replayed = request
            .prior
            .as_ref()
            .filter(|prior| !request.after_compaction && prior.model == model.id)
            .map(|prior| prior.replayed_prefix);
        let input_terms = RequestInput {
            model: model.id,
            after_compaction: request.after_compaction,
            countable: prepared.countable(replayed),
            prior: request.prior,
        };
        let mut attempt = Attempt {
            terminal_id: request.binding.terminal_id.to_string(),
            generation: i64::try_from(request.binding.generation).map_err(|_| Failure::Storage)?,
            id: Uuid::now_v7().to_string(),
            account_id: request.binding.account_id.to_string(),
            key_slot: request.key_slot.to_string(),
            project_id: request.project_id.map(str::to_owned),
            task_id: request.task_id.map(str::to_owned),
            model: model.id.to_owned(),
            amount_minor: 0,
            created_at: now(),
        };
        let quote = |count| {
            client
                .admission(
                    &input_terms,
                    model.input_window,
                    prepared.output,
                    count,
                    &reserve_rates,
                )
                .map_err(|_| Failure::UnknownPrice)
        };
        let mut admission = quote(VendorCount::NotAsked)?;
        if admission == Admission::CountAtVendor {
            let rejected = store
                .lock()
                .map_err(|_| Failure::Storage)?
                .gateway_may_count(&attempt.hold(), client_name)
                .map_err(|_| Failure::Storage)?;
            if let Some(rejected) = rejected {
                return Err(rejected.into());
            }
            let count = self
                .count(provider, key, &prepared.count)
                .await
                .ok_or(Failure::CountUnavailable)?;
            admission = quote(VendorCount::Available(count))?;
        }
        let Admission::Reserve { output, cents, .. } = admission else {
            return Err(Failure::TooLarge);
        };
        prepared.body[provider.output_field()] = Value::from(output);
        let key = SecretValue::new(key.as_bytes().to_vec()).map_err(|_| Failure::Unavailable)?;
        attempt.amount_minor = cents;
        attempt.created_at = now();
        if let Some(rejected) = store
            .lock()
            .map_err(|_| Failure::Storage)?
            .reserve_gateway(&attempt.hold(), client_name)
            .map_err(|_| Failure::Storage)?
        {
            return Err(rejected.into());
        }

        let settlement = Settlement {
            provider,
            dated_id: model.dated_id.map(str::to_owned),
            rates: model.rates.clone(),
            short_write_rate: model.short_write_rate,
            long: model.long.clone(),
            regional_price: model.regional_price,
            lifetime: prepared.lifetime,
        };
        let upstream = self.clone();
        let store = Arc::clone(store);
        let body = prepared.body;
        let (mut downstream, mut response) = tokio::io::duplex(RESPONSE_BUFFER);
        // Once the hold is committed, any downstream cancellation drops only
        // the reader and the join handle. The paid exchange owns settlement.
        let task = tokio::spawn(async move {
            upstream
                .send_booked(&store, &attempt, settlement, body, key, &mut response)
                .await
        });
        let mut chunk = vec![0; RESPONSE_BUFFER];
        while let Ok(length) = downstream.read(&mut chunk).await {
            if length == 0 || !write(writer, &chunk[..length]).await {
                break;
            }
        }
        drop(downstream);
        task.await.map_err(|_| Failure::Unavailable)?
    }

    async fn send_booked<W: AsyncWrite + Unpin>(
        &self,
        store: &Mutex<Store>,
        attempt: &Attempt,
        model: Settlement,
        body: Value,
        key: SecretValue,
        writer: &mut W,
    ) -> Result<Outcome, Failure> {
        let provider = model.provider;
        let client = provider.client();
        let client_name = provider.client_name();
        let hold = attempt.hold();
        let key = std::str::from_utf8(key.expose()).map_err(|_| Failure::Unavailable)?;
        let mut usage = Usage::new(
            provider,
            &attempt.model,
            model.dated_id.as_deref(),
            model.lifetime,
            model.regional_price,
        );
        let relay_issue = match self.post(provider, false, key).json(&body).send().await {
            Ok(response) => {
                let unbilled = unbilled_refusal(provider, response.status());
                let issue = relay(provider, response, &mut usage, writer).await;
                if unbilled {
                    store
                        .lock()
                        .map_err(|_| Failure::Storage)?
                        .release_unbilled_gateway(hold.line)
                        .map_err(|_| Failure::Storage)?;
                    return Ok(Outcome::NotBilled);
                }
                issue
            }
            Err(error) => {
                // With redirects, proxies and retries disabled, this is the
                // original connection attempt. No HTTP bytes can precede it.
                let not_sent = error.is_connect() || error.is_builder();
                if not_sent {
                    store
                        .lock()
                        .map_err(|_| Failure::Storage)?
                        .release_unbilled_gateway(hold.line)
                        .map_err(|_| Failure::Storage)?;
                }
                write(
                    writer,
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
                if not_sent {
                    return Ok(Outcome::NotSent);
                }
                Some(UsageIssue::Transport)
            }
        };

        let mut amount = None;
        let mut outside_bound = false;
        if let Some(tokens) = usage.final_tokens() {
            let actual_input = tokens
                .input_tokens
                .saturating_add(tokens.cache_read_tokens)
                .saturating_add(tokens.cache_write_tokens);
            outside_bound =
                matches!(provider, Provider::OpenAi) && actual_input > client.input_ceiling();
            let long = model
                .long
                .as_ref()
                .filter(|long| actual_input > long.above_input_tokens);
            let rate = long
                .map(|long| &long.rates)
                .or_else(|| (!outside_bound || model.long.is_some()).then_some(&model.rates));
            if let Some(rate) = rate {
                let short_write_rate =
                    long.map_or(model.short_write_rate, |long| long.rates.cache_write);
                amount = usage
                    .charge_cents(rate, short_write_rate)
                    .and_then(Result::ok);
            }
        }
        let stopped = store
            .lock()
            .map_err(|_| Failure::Storage)?
            .finish_gateway(&hold, client_name, amount, outside_bound, now())
            .map_err(|_| Failure::Storage)?;
        Ok(if stopped {
            Outcome::ModelStopped
        } else if amount.is_some() {
            Outcome::Settled
        } else {
            Outcome::Unresolved(relay_issue.or_else(|| usage.issue()).unwrap_or_else(|| {
                if usage.final_tokens().is_some() {
                    UsageIssue::Price
                } else {
                    UsageIssue::MissingUsage
                }
            }))
        })
    }

    async fn count(&self, provider: Provider, key: &str, body: &Value) -> Option<u64> {
        let mut response = self
            .post(provider, true, key)
            .timeout(COUNTER_TIMEOUT)
            .json(body)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() || !identity_encoded(&response) {
            return None;
        }
        let count = small_json(&mut response).await?;
        if matches!(provider, Provider::OpenAi) && count["object"] != "response.input_tokens" {
            return None;
        }
        count["input_tokens"].as_u64()
    }

    fn post(&self, provider: Provider, counter: bool, key: &str) -> RequestBuilder {
        let (origin, path) = match (provider, counter) {
            (Provider::Anthropic, true) => {
                ("https://api.anthropic.com", "/v1/messages/count_tokens")
            }
            (Provider::Anthropic, false) => ("https://api.anthropic.com", "/v1/messages"),
            (Provider::OpenAi, true) => ("https://api.openai.com", "/v1/responses/input_tokens"),
            (Provider::OpenAi, false) => ("https://api.openai.com", "/v1/responses"),
        };
        #[cfg(test)]
        let origin = self
            .loopback
            .map_or_else(|| origin.to_owned(), |addr| format!("http://{addr}"));
        let request = self
            .http
            .post(format!("{origin}{path}"))
            .header(ACCEPT_ENCODING, "identity");
        match provider {
            Provider::OpenAi => request.bearer_auth(key),
            Provider::Anthropic => {
                let Ok(mut header) = HeaderValue::from_str(key) else {
                    // Let reqwest retain its builder error. It cannot send it.
                    return request.header("x-api-key", key);
                };
                header.set_sensitive(true);
                request
                    .header("x-api-key", header)
                    .header("anthropic-version", "2023-06-01")
            }
        }
    }
}

fn identity_encoded(response: &Response) -> bool {
    response
        .headers()
        .get_all(CONTENT_ENCODING)
        .iter()
        .all(|value| value.as_bytes().eq_ignore_ascii_case(b"identity"))
}

async fn relay<W: AsyncWrite + Unpin>(
    provider: Provider,
    mut response: Response,
    usage: &mut Usage,
    writer: &mut W,
) -> Option<UsageIssue> {
    if !response.status().is_success() {
        relay_error(provider, response, writer).await;
        return Some(UsageIssue::MissingUsage);
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .unwrap_or("application/octet-stream");
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    let mut issue = (!identity_encoded(&response)).then_some(UsageIssue::Encoding);
    let mut json =
        (issue.is_none() && mime.eq_ignore_ascii_case("application/json")).then(Vec::new);
    let sse = issue.is_none() && mime.eq_ignore_ascii_case("text/event-stream");
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {content_type}\r\nConnection: close\r\n",
        response.status()
    );
    for encoding in response.headers().get_all(CONTENT_ENCODING) {
        if let Ok(encoding) = encoding.to_str() {
            head.push_str(&format!("Content-Encoding: {encoding}\r\n"));
        }
    }
    head.push_str("\r\n");
    let mut writing = write(writer, head.as_bytes()).await;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if sse {
                    usage.push(&chunk);
                }
                if let Some(body) = &mut json {
                    if chunk.len() <= MAX_RESPONSE_JSON_BYTES.saturating_sub(body.len()) {
                        body.extend_from_slice(&chunk);
                    } else {
                        json = None;
                        issue = Some(UsageIssue::EventTooLarge);
                    }
                }
                writing = writing && write(writer, &chunk).await;
            }
            Ok(None) => {
                if let Some(body) = json {
                    usage.finish_json(&body);
                }
                break;
            }
            Err(_) => {
                issue.get_or_insert(UsageIssue::Transport);
                break;
            }
        }
    }
    issue
}

/// Anthropic bills only successful calls, so its rate limit, answered before any reply began, has
/// spent nothing. Whether other refusals of its are as clear is not decided; they keep the hold,
/// as every refusal of OpenAI does.
fn unbilled_refusal(provider: Provider, status: reqwest::StatusCode) -> bool {
    matches!(provider, Provider::Anthropic) && status.as_u16() == 429
}

async fn small_json(response: &mut Response) -> Option<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_COUNT_BYTES.saturating_sub(bytes.len()) {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

async fn relay_error<W: AsyncWrite + Unpin>(
    provider: Provider,
    mut response: Response,
    writer: &mut W,
) {
    let status = if response.status().is_redirection() {
        reqwest::StatusCode::BAD_GATEWAY
    } else {
        response.status()
    };
    let retry_after = valid_retry_after(response.headers()).map(str::to_owned);
    // Some vendor authentication messages include part of the supplied key.
    // Keep only known machine-readable classifications and the HTTP status.
    let body = match provider {
        Provider::OpenAi => {
            let error = if status.as_u16() == 429 && identity_encoded(&response) {
                tokio::time::timeout(ERROR_BODY_TIMEOUT, small_json(&mut response))
                    .await.ok().flatten()
            } else {
                None
            };
            let code = match error.as_ref().and_then(|doc| doc["error"]["code"].as_str()) {
                Some("insufficient_quota") => "insufficient_quota",
                Some("billing_hard_limit_reached") => "billing_hard_limit_reached",
                Some("enforced_spend_limit_reached") => "enforced_spend_limit_reached",
                _ if status.as_u16() == 401 => "invalid_api_key",
                _ if status.as_u16() == 429 => "rate_limit_exceeded",
                _ => "upstream_error",
            };
            serde_json::json!({"error": {"code": code, "type": code, "message": "Vendor request failed"}})
        }
        Provider::Anthropic => {
            let code = match status.as_u16() {
                401 => "authentication_error",
                403 => "permission_error",
                429 => "rate_limit_error",
                529 => "overloaded_error",
                _ => "api_error",
            };
            serde_json::json!({"type": "error", "error": {"type": code, "message": "Vendor request failed"}})
        }
    }.to_string();
    let retry_after =
        retry_after.map_or_else(String::new, |value| format!("Retry-After: {value}\r\n"));
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{retry_after}Connection: close\r\n\r\n{body}",
        body.len()
    );
    write(writer, reply.as_bytes()).await;
}

fn valid_retry_after(headers: &reqwest::header::HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(RETRY_AFTER).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    (value.bytes().all(|byte| byte.is_ascii_digit()) && value.parse::<u64>().is_ok()
        || httpdate::parse_http_date(value).is_ok())
    .then_some(value)
}

async fn write<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> bool {
    matches!(
        tokio::time::timeout(CLIENT_WRITE_TIMEOUT, writer.write_all(bytes)).await,
        Ok(Ok(()))
    )
}
