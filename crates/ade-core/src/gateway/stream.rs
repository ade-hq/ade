//! Usage observations for one upstream request. Only a final usage record can
//! settle its reservation.

use serde_json::Value;

use crate::wire::agents::AdapterTokens;

// A single output event can contain the complete response. If its accounting
// cannot be read within this bound, the attempt retains its reservation.
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

pub(super) enum Provider {
    Anthropic,
    OpenAi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CacheLifetime {
    Short,
    Long,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UsageIssue {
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
    line: Vec<u8>,
    event: Vec<u8>,
    state: State,
}

enum State {
    Open,
    AnthropicStarted {
        tokens: AdapterTokens,
        final_output_seen: bool,
    },
    Final(AdapterTokens),
    Unresolved,
}

impl Usage {
    pub(super) fn new(
        provider: Provider,
        _model: &str,
        _dated_model: Option<&str>,
        _cache_lifetime: CacheLifetime,
    ) -> Self {
        Self {
            provider,
            line: Vec::new(),
            event: Vec::new(),
            state: State::Open,
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        for line in bytes.split_inclusive(|&byte| byte == b'\n') {
            if matches!(self.state, State::Final(_) | State::Unresolved) {
                break;
            }
            if line.len() > MAX_EVENT_BYTES.saturating_sub(self.line.len() + self.event.len()) {
                self.state = State::Unresolved;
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
                self.state = serde_json::from_slice(&self.event)
                    .ok()
                    .map(|event| observe(&self.provider, &self.state, &event))
                    .unwrap_or(State::Unresolved);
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

    pub(super) fn cache_writes(&self) -> Option<(u64, u64)> {
        self.final_tokens()
            .map(|tokens| (0, tokens.cache_write_tokens))
    }

    pub(super) fn charge_cents(
        &self,
        rates: &crate::wire::usage::UsageMicros,
        _short_write_rate: u64,
    ) -> Option<Result<u64, crate::store::StoreError>> {
        self.final_tokens()
            .map(|tokens| crate::store::spending::response_cents(tokens, rates))
    }

    pub(super) fn issue(&self) -> Option<UsageIssue> {
        None
    }

    pub(super) fn final_tokens(&self) -> Option<&AdapterTokens> {
        match &self.state {
            State::Final(tokens) => Some(tokens),
            _ => None,
        }
    }
}

fn observe(provider: &Provider, state: &State, event: &Value) -> State {
    let kind = event["type"].as_str();
    let next = match (provider, kind, state) {
        (Provider::Anthropic, Some("message_start"), State::Open) => {
            anthropic_start(&event["message"]["usage"])
        }
        (Provider::Anthropic, Some("message_delta"), State::AnthropicStarted { tokens, .. }) => {
            anthropic_delta(tokens, &event["usage"])
        }
        (
            Provider::Anthropic,
            Some("message_stop"),
            State::AnthropicStarted {
                tokens,
                final_output_seen: true,
            },
        ) => Some(State::Final(tokens.clone())),
        (
            Provider::Anthropic,
            Some("message_start" | "message_delta" | "message_stop" | "error"),
            _,
        ) => None,
        (
            Provider::OpenAi,
            Some("response.completed" | "response.incomplete" | "response.failed"),
            _,
        ) => openai_usage(&event["response"]["usage"]).map(State::Final),
        (Provider::OpenAi, Some("error"), _) | (_, None, _) => None,
        (
            _,
            _,
            State::AnthropicStarted {
                tokens,
                final_output_seen,
            },
        ) => Some(State::AnthropicStarted {
            tokens: tokens.clone(),
            final_output_seen: *final_output_seen,
        }),
        _ => Some(State::Open),
    };
    next.unwrap_or(State::Unresolved)
}

fn anthropic_start(usage: &Value) -> Option<State> {
    Some(State::AnthropicStarted {
        tokens: AdapterTokens {
            input_tokens: usage["input_tokens"].as_u64()?,
            cache_read_tokens: field_or(usage, "cache_read_input_tokens", 0)?,
            cache_write_tokens: field_or(usage, "cache_creation_input_tokens", 0)?,
            output_tokens: field_or(usage, "output_tokens", 0)?,
            reasoning_tokens: None,
        },
        final_output_seen: false,
    })
}

fn anthropic_delta(previous: &AdapterTokens, usage: &Value) -> Option<State> {
    let tokens = AdapterTokens {
        input_tokens: field_or(usage, "input_tokens", previous.input_tokens)?,
        cache_read_tokens: field_or(usage, "cache_read_input_tokens", previous.cache_read_tokens)?,
        cache_write_tokens: field_or(
            usage,
            "cache_creation_input_tokens",
            previous.cache_write_tokens,
        )?,
        output_tokens: usage["output_tokens"].as_u64()?,
        reasoning_tokens: None,
    };
    // A lower cumulative count is not a bill for this attempt.
    if tokens.output_tokens < previous.output_tokens {
        return None;
    }
    Some(State::AnthropicStarted {
        tokens,
        final_output_seen: true,
    })
}

fn openai_usage(usage: &Value) -> Option<AdapterTokens> {
    let details = &usage["input_tokens_details"];
    let cache_read_tokens = field_or(details, "cached_tokens", 0)?;
    let cache_write_tokens = field_or(details, "cache_write_tokens", 0)?;
    let output_tokens = usage["output_tokens"].as_u64()?;
    let reasoning_tokens = usage["output_tokens_details"]["reasoning_tokens"].as_u64();
    if reasoning_tokens.is_some_and(|count| count > output_tokens) {
        return None;
    }
    Some(AdapterTokens {
        input_tokens: usage["input_tokens"]
            .as_u64()?
            .checked_sub(cache_read_tokens)?
            .checked_sub(cache_write_tokens)?,
        cache_read_tokens,
        cache_write_tokens,
        output_tokens,
        reasoning_tokens,
    })
}

fn field_or(usage: &Value, field: &str, fallback: u64) -> Option<u64> {
    match usage.get(field) {
        Some(value) => value.as_u64(),
        None => Some(fallback),
    }
}

#[cfg(test)]
mod tests;
