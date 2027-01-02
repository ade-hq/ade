//! Usage observations for one upstream request. Only a final usage record can
//! settle its reservation.

use serde_json::Value;

use crate::{
    store::{StoreError, spending::response_cents_with_cache_writes},
    wire::{agents::AdapterTokens, usage::UsageMicros},
};

// A single output event can contain the complete response. If its accounting
// cannot be read within this bound, the attempt retains its reservation.
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
pub enum Provider {
    Anthropic,
    OpenAi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CacheLifetime {
    Short,
    Long,
}

#[derive(Clone, Copy)]
pub enum RegionalPrice {
    None,
    Available,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageIssue {
    Transport,
    Encoding,
    Price,
    MissingUsage,
    EventTooLarge,
    Model,
    ServiceTier,
    Speed,
    Region,
    ServerTool,
    Iterations,
    CacheBreakdown,
}

pub(super) struct Usage {
    provider: Provider,
    model: String,
    dated_model: Option<String>,
    cache_lifetime: CacheLifetime,
    regional_price: RegionalPrice,
    line: Vec<u8>,
    event: Vec<u8>,
    state: State,
}

enum State {
    Open,
    AnthropicStarted {
        tokens: AdapterTokens,
        cache: CacheWrites,
        final_output_seen: bool,
    },
    Final {
        tokens: AdapterTokens,
        short_cache_writes: u64,
    },
    Unresolved(UsageIssue),
}

#[derive(Default)]
struct CacheWrites {
    short: u64,
    long: u64,
}

impl Usage {
    pub(super) fn new(
        provider: Provider,
        model: &str,
        dated_model: Option<&str>,
        cache_lifetime: CacheLifetime,
        regional_price: RegionalPrice,
    ) -> Self {
        Self {
            provider,
            model: model.to_owned(),
            dated_model: dated_model.map(str::to_owned),
            cache_lifetime,
            regional_price,
            line: Vec::new(),
            event: Vec::new(),
            state: State::Open,
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        for line in bytes.split_inclusive(|&byte| byte == b'\n') {
            if matches!(self.state, State::Final { .. } | State::Unresolved(_)) {
                break;
            }
            if line.len() > MAX_EVENT_BYTES.saturating_sub(self.line.len() + self.event.len()) {
                self.state = State::Unresolved(UsageIssue::EventTooLarge);
                self.line.clear();
                self.event.clear();
                break;
            }
            let Some(line) = line.strip_suffix(b"\n") else {
                self.line.extend_from_slice(line);
                break;
            };
            self.line.extend_from_slice(line);
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            if line.is_empty() && !self.event.is_empty() {
                let previous = std::mem::replace(&mut self.state, State::Open);
                self.state = serde_json::from_slice(&self.event)
                    .map_err(|_| UsageIssue::MissingUsage)
                    .and_then(|event| self.observe(previous, &event))
                    .unwrap_or_else(State::Unresolved);
                self.event.clear();
            } else if let Some(data) = line.strip_prefix(b"data:") {
                if !self.event.is_empty() {
                    self.event.push(b'\n');
                }
                self.event
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            }
            self.line.clear();
        }
    }

    pub(super) fn final_tokens(&self) -> Option<&AdapterTokens> {
        match &self.state {
            State::Final { tokens, .. } => Some(tokens),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn cache_writes(&self) -> Option<(u64, u64)> {
        match &self.state {
            State::Final {
                tokens,
                short_cache_writes,
            } => Some((
                *short_cache_writes,
                tokens.cache_write_tokens - *short_cache_writes,
            )),
            _ => None,
        }
    }

    pub(super) fn charge_cents(
        &self,
        rates: &UsageMicros,
        short_write_rate: u64,
    ) -> Option<Result<u64, StoreError>> {
        match &self.state {
            State::Final {
                tokens,
                short_cache_writes,
            } => Some(response_cents_with_cache_writes(
                tokens,
                rates,
                *short_cache_writes,
                short_write_rate,
            )),
            _ => None,
        }
    }

    pub(super) fn issue(&self) -> Option<UsageIssue> {
        match self.state {
            State::Unresolved(issue) => Some(issue),
            _ => None,
        }
    }

    pub(super) fn finish_json(&mut self, body: &[u8]) {
        self.state = serde_json::from_slice::<Value>(body)
            .map_err(|_| UsageIssue::MissingUsage)
            .and_then(|response| self.observe_json(&response))
            .unwrap_or_else(State::Unresolved);
    }

    fn observe_json(&self, response: &Value) -> Result<State, UsageIssue> {
        self.require_model(&response["model"])?;
        match self.provider {
            Provider::OpenAi
                if response["object"] == "response"
                    && matches!(
                        response["status"].as_str(),
                        Some("completed" | "incomplete" | "failed")
                    ) =>
            {
                openai_usage(response, self.cache_lifetime)
            }
            Provider::Anthropic if response["type"] == "message" => {
                let content = response["content"]
                    .as_array()
                    .ok_or(UsageIssue::MissingUsage)?;
                for block in content {
                    match block["type"].as_str() {
                        Some("fallback") => return Err(UsageIssue::Model),
                        Some("server_tool_use") => return Err(UsageIssue::ServerTool),
                        _ => {}
                    }
                }
                let usage = &response["usage"];
                required_tokens(&usage["output_tokens"])?;
                let State::AnthropicStarted { tokens, cache, .. } =
                    self.anthropic_usage(usage, None)?
                else {
                    return Err(UsageIssue::MissingUsage);
                };
                Ok(State::Final {
                    short_cache_writes: cache.short,
                    tokens,
                })
            }
            _ => Err(UsageIssue::MissingUsage),
        }
    }

    fn require_model(&self, value: &Value) -> Result<(), UsageIssue> {
        let model = value.as_str().ok_or(UsageIssue::Model)?;
        if model == self.model || self.dated_model.as_deref() == Some(model) {
            Ok(())
        } else {
            Err(UsageIssue::Model)
        }
    }

    fn observe(&self, state: State, event: &Value) -> Result<State, UsageIssue> {
        match (&self.provider, event["type"].as_str(), state) {
            (Provider::Anthropic, Some("message_start"), State::Open) => {
                let message = &event["message"];
                self.require_model(&message["model"])?;
                self.anthropic_usage(&message["usage"], None)
            }
            (
                Provider::Anthropic,
                Some("message_delta"),
                State::AnthropicStarted { tokens, cache, .. },
            ) => self.anthropic_usage(&event["usage"], Some((tokens, cache))),
            (
                Provider::Anthropic,
                Some("message_stop"),
                State::AnthropicStarted {
                    tokens,
                    cache,
                    final_output_seen: true,
                },
            ) => Ok(State::Final {
                // The total may grow without a corresponding split. An
                // unclassified write takes the longer lifetime's rate.
                short_cache_writes: cache.short.min(tokens.cache_write_tokens - cache.long),
                tokens,
            }),
            (Provider::Anthropic, Some("content_block_start"), state) => {
                match event["content_block"]["type"].as_str() {
                    Some("fallback") => Err(UsageIssue::Model),
                    Some("server_tool_use") => Err(UsageIssue::ServerTool),
                    _ => Ok(state),
                }
            }
            (Provider::Anthropic, Some("message_start" | "message_delta" | "message_stop"), _) => {
                Err(UsageIssue::MissingUsage)
            }
            (
                Provider::OpenAi,
                Some("response.completed" | "response.incomplete" | "response.failed"),
                _,
            ) => {
                let response = &event["response"];
                self.require_model(&response["model"])?;
                openai_usage(response, self.cache_lifetime)
            }
            (_, Some("error") | None, _) => Err(UsageIssue::MissingUsage),
            (_, _, state) => Ok(state),
        }
    }

    fn anthropic_usage(
        &self,
        usage: &Value,
        previous: Option<(AdapterTokens, CacheWrites)>,
    ) -> Result<State, UsageIssue> {
        check_value(usage, "service_tier", "standard", UsageIssue::ServiceTier)?;
        check_value(usage, "speed", "standard", UsageIssue::Speed)?;
        // Anthropic uses this sentinel when a model does not report a region.
        // It is enough to settle only when the admitted model has no regional rate.
        if !(usage["inference_geo"] == "not_available"
            && matches!(self.regional_price, RegionalPrice::None))
        {
            check_value(usage, "inference_geo", "global", UsageIssue::Region)?;
        }
        if let Some(tools) = usage
            .get("server_tool_use")
            .filter(|value| !value.is_null())
        {
            let tools = tools.as_object().ok_or(UsageIssue::ServerTool)?;
            if tools
                .values()
                .any(|value| !value.is_null() && value.as_u64() != Some(0))
            {
                return Err(UsageIssue::ServerTool);
            }
        }
        if let Some(iterations) = usage.get("iterations").filter(|value| !value.is_null()) {
            let iterations = iterations.as_array().ok_or(UsageIssue::Iterations)?;
            if iterations.len() > 1 {
                return Err(UsageIssue::Iterations);
            }
            if let Some(iteration) = iterations.first() {
                if iteration["type"] == "fallback_message" {
                    return Err(UsageIssue::Iterations);
                }
                if let Some(model) = iteration.get("model") {
                    self.require_model(model)?;
                }
            }
        }

        let (write_total, write_split) = cache_counts(
            &usage["cache_creation_input_tokens"],
            &usage["cache_creation"],
            "ephemeral_5m_input_tokens",
            "ephemeral_1h_input_tokens",
        )?;
        let final_output_seen = previous.is_some();
        let input = if let Some((tokens, _)) = &previous {
            token_field(&usage["input_tokens"], tokens.input_tokens)?.max(tokens.input_tokens)
        } else {
            required_tokens(&usage["input_tokens"])?
        };
        let (mut tokens, mut cache) = previous.unwrap_or((
            AdapterTokens {
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: None,
            },
            CacheWrites::default(),
        ));
        tokens.input_tokens = input;
        tokens.cache_write_tokens = tokens.cache_write_tokens.max(write_total);
        tokens.cache_read_tokens =
            token_field(&usage["cache_read_input_tokens"], tokens.cache_read_tokens)?
                .max(tokens.cache_read_tokens);
        let output = if final_output_seen {
            required_tokens(&usage["output_tokens"])?
        } else {
            token_field(&usage["output_tokens"], 0)?
        };
        tokens.output_tokens = tokens.output_tokens.max(output);
        if let Some(split) = write_split {
            cache.short = cache.short.max(split.short);
            cache.long = cache.long.max(split.long);
        }
        Ok(State::AnthropicStarted {
            tokens,
            cache,
            final_output_seen,
        })
    }
}

fn openai_usage(response: &Value, cache_lifetime: CacheLifetime) -> Result<State, UsageIssue> {
    check_value(response, "service_tier", "default", UsageIssue::ServiceTier)?;
    if response["output"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            matches!(
                item["type"].as_str(),
                Some(
                    "web_search_call"
                        | "file_search_call"
                        | "code_interpreter_call"
                        | "image_generation_call"
                )
            )
        })
    }) {
        return Err(UsageIssue::ServerTool);
    }
    let usage = &response["usage"];
    let details = &usage["input_tokens_details"];
    let cache_read_tokens = token_field(&details["cached_tokens"], 0)?;
    let (cache_write_tokens, split) = cache_counts(
        &details["cache_write_tokens"],
        &details["cache_write_tokens_details"],
        "ttl_30m_tokens",
        "ttl_12h_tokens",
    )?;
    let short_cache_writes = split.map_or_else(
        || match cache_lifetime {
            CacheLifetime::Short => cache_write_tokens,
            CacheLifetime::Long => 0,
        },
        |split| split.short,
    );
    let output_tokens = required_tokens(&usage["output_tokens"])?;
    let reasoning = &usage["output_tokens_details"]["reasoning_tokens"];
    let reasoning_tokens = if reasoning.is_null() {
        None
    } else {
        Some(required_tokens(reasoning)?)
    };
    if reasoning_tokens.is_some_and(|count| count > output_tokens) {
        return Err(UsageIssue::MissingUsage);
    }
    let input_tokens = required_tokens(&usage["input_tokens"])?
        .checked_sub(cache_read_tokens)
        .and_then(|count| count.checked_sub(cache_write_tokens))
        .ok_or(UsageIssue::CacheBreakdown)?;
    Ok(State::Final {
        tokens: AdapterTokens {
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            reasoning_tokens,
        },
        short_cache_writes,
    })
}

fn cache_counts(
    total: &Value,
    breakdown: &Value,
    short_field: &str,
    long_field: &str,
) -> Result<(u64, Option<CacheWrites>), UsageIssue> {
    let split = if breakdown.is_null() {
        None
    } else {
        let fields = breakdown.as_object().ok_or(UsageIssue::CacheBreakdown)?;
        let has_class = [short_field, long_field]
            .into_iter()
            .any(|name| fields.get(name).is_some_and(|value| !value.is_null()));
        if has_class {
            Some(CacheWrites {
                short: token_field(&breakdown[short_field], 0)
                    .map_err(|_| UsageIssue::CacheBreakdown)?,
                long: token_field(&breakdown[long_field], 0)
                    .map_err(|_| UsageIssue::CacheBreakdown)?,
            })
        } else {
            None
        }
    };
    let classified = match &split {
        Some(counts) => counts
            .short
            .checked_add(counts.long)
            .ok_or(UsageIssue::CacheBreakdown)?,
        None => 0,
    };
    let total = token_field(total, classified).map_err(|_| UsageIssue::CacheBreakdown)?;
    if classified > total {
        return Err(UsageIssue::CacheBreakdown);
    }
    Ok((total, split))
}

fn check_value(
    object: &Value,
    field: &str,
    supported: &str,
    issue: UsageIssue,
) -> Result<(), UsageIssue> {
    let value = &object[field];
    if value.is_null() || value.as_str() == Some(supported) {
        Ok(())
    } else {
        Err(issue)
    }
}

fn required_tokens(value: &Value) -> Result<u64, UsageIssue> {
    value.as_u64().ok_or(UsageIssue::MissingUsage)
}

fn token_field(value: &Value, fallback: u64) -> Result<u64, UsageIssue> {
    if value.is_null() {
        Ok(fallback)
    } else {
        required_tokens(value)
    }
}

#[cfg(test)]
mod tests;
