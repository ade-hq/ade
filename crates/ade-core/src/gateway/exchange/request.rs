use serde_json::{Map, Value};

use super::{Failure, Model};
use crate::gateway::{
    admission::Client,
    stream::{CacheLifetime, Provider},
};

pub(super) struct Prepared {
    pub(super) body: Value,
    pub(super) count: Value,
    pub(super) countable: Option<Vec<u8>>,
    pub(super) output: Option<u64>,
    pub(super) lifetime: CacheLifetime,
}

impl Prepared {
    pub(super) fn new(body: Value, model: &Model<'_>) -> Result<Self, Failure> {
        let fields = body.as_object().ok_or(Failure::TooLarge)?;
        if fields.get("model").and_then(Value::as_str) != Some(model.id)
            || !allowed_options(&body, model.provider)
            || body["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| !local_tool(tool, model.provider)))
        {
            return Err(Failure::TooLarge);
        }
        let mut count = Map::new();
        for (name, value) in fields {
            if modeled_field(name, model.provider) {
                count.insert(name.clone(), value.clone());
            } else if !transport_field(name, model.provider) {
                // Unknown options can change rendered input, billing or execution.
                return Err(Failure::TooLarge);
            }
        }
        let input = &body[model.provider.input_field()];
        let mut exact_count_only = false;
        inspect(input, &mut exact_count_only)?;
        let count = Value::Object(count);
        let countable = if exact_count_only {
            None
        } else {
            Some(serde_json::to_vec(&count).map_err(|_| Failure::TooLarge)?)
        };
        let output = fields
            .get(model.provider.output_field())
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .filter(|&count| count > 0)
                    .ok_or(Failure::TooLarge)
            })
            .transpose()?;
        let lifetime = match model.provider {
            Provider::OpenAi
                if body["prompt_cache_options"]["ttl"] == "30m"
                    && body["prompt_cache_retention"].is_null()
                    && !long_breakpoint(&count) =>
            {
                CacheLifetime::Short
            }
            _ => CacheLifetime::Long,
        };
        Ok(Self {
            body,
            count,
            countable,
            output,
            lifetime,
        })
    }
}

impl Provider {
    pub(super) fn client(self) -> Client {
        match self {
            Self::Anthropic => Client::ClaudeCode,
            Self::OpenAi => Client::Codex,
        }
    }

    pub(super) fn client_name(self) -> &'static str {
        match self {
            Self::Anthropic => "claude_code",
            Self::OpenAi => "codex",
        }
    }

    fn input_field(self) -> &'static str {
        match self {
            Self::Anthropic => "messages",
            Self::OpenAi => "input",
        }
    }

    pub(super) fn output_field(self) -> &'static str {
        match self {
            Self::Anthropic => "max_tokens",
            Self::OpenAi => "max_output_tokens",
        }
    }
}

fn allowed_options(body: &Value, provider: Provider) -> bool {
    match provider {
        Provider::Anthropic => {
            unset_or(&body["service_tier"], "standard_only")
                && unset_or(&body["inference_geo"], "global")
        }
        Provider::OpenAi => {
            unset_or(&body["service_tier"], "default")
                && unset_or(&body["reasoning"]["mode"], "standard")
                && unset_or(&body["truncation"], "disabled")
                && (body["background"].is_null() || body["background"] == false)
        }
    }
}

fn unset_or(value: &Value, allowed: &str) -> bool {
    value.is_null() || value.as_str() == Some(allowed)
}

fn local_tool(tool: &Value, provider: Provider) -> bool {
    let kind = tool["type"].as_str();
    match provider {
        Provider::Anthropic => kind.is_none() || kind == Some("custom"),
        Provider::OpenAi => matches!(kind, Some("function" | "custom")),
    }
}

fn modeled_field(name: &str, provider: Provider) -> bool {
    match provider {
        Provider::Anthropic => matches!(
            name,
            "model"
                | "messages"
                | "system"
                | "tools"
                | "tool_choice"
                | "thinking"
                | "output_config"
        ),
        Provider::OpenAi => matches!(
            name,
            "model"
                | "input"
                | "instructions"
                | "tools"
                | "tool_choice"
                | "parallel_tool_calls"
                | "reasoning"
                | "text"
                | "truncation"
                | "personality"
        ),
    }
}

fn transport_field(name: &str, provider: Provider) -> bool {
    if matches!(name, "stream" | "metadata" | "service_tier") {
        return true;
    }
    match provider {
        Provider::Anthropic => matches!(
            name,
            "max_tokens"
                | "stop_sequences"
                | "temperature"
                | "top_p"
                | "top_k"
                | "inference_geo"
                | "cache_control"
        ),
        Provider::OpenAi => matches!(
            name,
            "max_output_tokens"
                | "include"
                | "store"
                | "background"
                | "temperature"
                | "top_p"
                | "prompt_cache_key"
                | "prompt_cache_options"
                | "prompt_cache_retention"
                | "safety_identifier"
        ),
    }
}

fn inspect(value: &Value, exact_count_only: &mut bool) -> Result<(), Failure> {
    match value {
        Value::Array(items) => {
            for item in items {
                inspect(item, exact_count_only)?;
            }
        }
        Value::Object(fields) => {
            if ["file_id", "file_url"]
                .iter()
                .any(|name| !value[*name].is_null())
                || value["type"] == "item_reference"
                || value["type"] == "url"
                || value["image_url"]
                    .as_str()
                    .is_some_and(|url| !url.starts_with("data:"))
            {
                return Err(Failure::TooLarge);
            }
            if matches!(
                value["type"].as_str(),
                Some(
                    "reasoning"
                        | "compaction"
                        | "input_image"
                        | "input_file"
                        | "input_audio"
                        | "image"
                        | "document"
                )
            ) {
                *exact_count_only = true;
            }
            for item in fields.values() {
                inspect(item, exact_count_only)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn long_breakpoint(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(long_breakpoint),
        Value::Object(fields) => {
            !unset_or(&value["prompt_cache_breakpoint"]["ttl"], "30m")
                || fields.values().any(long_breakpoint)
        }
        _ => false,
    }
}
