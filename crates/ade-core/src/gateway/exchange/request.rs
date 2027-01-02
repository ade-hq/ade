use serde_json::{Map, Value};

use super::{Failure, Model};
use crate::gateway::{
    admission::Client,
    stream::{CacheLifetime, Provider},
};

const MAX_CLIENT_METADATA_BYTES: usize = 16 * 1024;

pub(super) struct Prepared {
    pub(super) body: Value,
    pub(super) count: Value,
    canonical: Vec<u8>,
    last_opaque_end: Option<usize>,
    pub(super) output: Option<u64>,
    pub(super) lifetime: CacheLifetime,
}

impl Prepared {
    pub(super) fn new(mut body: Value, model: &Model<'_>) -> Result<Self, Failure> {
        let fields = body.as_object_mut().ok_or(Failure::UnsupportedInput)?;
        if fields.get("model").and_then(Value::as_str) != Some(model.id) {
            return Err(Failure::UnknownPrice);
        }
        if matches!(model.provider, Provider::Anthropic)
            && fields.contains_key("context_management")
        {
            return Err(Failure::ClaudeContextManagement);
        }
        if fields.contains_key("compaction")
            || fields
                .get("context_management")
                .and_then(Value::as_array)
                .is_some_and(|items| items.iter().any(|item| item["type"] == "compaction"))
        {
            return Err(Failure::VendorSummary);
        }
        if matches!(model.provider, Provider::OpenAi)
            && let Some(metadata) = fields.remove("client_metadata")
            && !valid_client_metadata(&metadata)
        {
            return Err(Failure::UnsupportedOption);
        }
        let fields = body.as_object().ok_or(Failure::UnsupportedInput)?;
        if !allowed_options(&body, model.provider) {
            return Err(Failure::UnsupportedOption);
        }
        if let Some(tools) = fields.get("tools").filter(|tools| !tools.is_null()) {
            let tools = tools.as_array().ok_or(Failure::UnsupportedInput)?;
            if tools.iter().any(|tool| !local_tool(tool, model.provider)) {
                return Err(Failure::PaidTool);
            }
        }
        let mut count = Map::new();
        for (name, value) in fields {
            if modeled_field(name, model.provider) {
                count.insert(name.clone(), value.clone());
            } else if !transport_field(name, model.provider) {
                // Unknown options can change rendered input, billing or execution.
                return Err(Failure::UnsupportedOption);
            }
        }
        let (canonical, last_opaque_end) = canonical_input(&count, model.provider.input_field())?;
        let count = Value::Object(count);
        let output = fields
            .get(model.provider.output_field())
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .filter(|&count| count > 0)
                    .ok_or(Failure::UnsupportedOption)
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
            canonical,
            last_opaque_end,
            output,
            lifetime,
        })
    }

    pub(super) fn countable(&self, replayed: Option<&[u8]>) -> Option<&[u8]> {
        if let Some(last_opaque_end) = self.last_opaque_end {
            let replayed = replayed?;
            if replayed.len() < last_opaque_end
                || !replayed.ends_with(b"\n")
                || !self.canonical.starts_with(replayed)
            {
                return None;
            }
        }
        Some(&self.canonical)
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

fn valid_client_metadata(metadata: &Value) -> bool {
    let Some(fields) = metadata.as_object() else {
        return false;
    };
    // Bound the strings first so a large value doesn't allocate a second large buffer.
    let fits = fields
        .iter()
        .try_fold(MAX_CLIENT_METADATA_BYTES, |left, (name, value)| {
            left.checked_sub(name.len())?
                .checked_sub(value.as_str()?.len())
        });
    fits.is_some()
        && serde_json::to_vec(metadata).is_ok_and(|json| json.len() <= MAX_CLIENT_METADATA_BYTES)
}

fn local_tool(tool: &Value, provider: Provider) -> bool {
    let kind = tool["type"].as_str();
    match provider {
        Provider::Anthropic => kind.is_none() || kind == Some("custom"),
        Provider::OpenAi => match kind {
            Some("function" | "custom") => true,
            Some("namespace") => local_namespace(tool),
            _ => false,
        },
    }
}

fn local_namespace(tool: &Value) -> bool {
    let Some(fields) = tool.as_object() else {
        return false;
    };
    fields
        .keys()
        .all(|name| matches!(name.as_str(), "type" | "name" | "description" | "tools"))
        && nonempty_name(tool)
        && tool["description"].is_string()
        && tool["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty() && tools.iter().all(local_namespace_member))
}

fn local_namespace_member(tool: &Value) -> bool {
    let Some(fields) = tool.as_object() else {
        return false;
    };
    let options: &[&str] = match tool["type"].as_str() {
        Some("function") => &["parameters", "strict"],
        Some("custom") => &["format"],
        _ => return false,
    };
    nonempty_name(tool)
        && (tool["defer_loading"].is_null() || tool["defer_loading"] == false)
        && fields.keys().all(|name| {
            matches!(
                name.as_str(),
                "type" | "name" | "description" | "defer_loading"
            ) || options.contains(&name.as_str())
        })
}

fn nonempty_name(tool: &Value) -> bool {
    tool["name"].as_str().is_some_and(|name| !name.is_empty())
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

impl Model<'_> {
    /// The adapter reconstructs the effective input and exact answer replay
    /// of the previous billed request. Keep this framing in memory only.
    pub fn replay_prefix(&self, replayed: Value) -> Result<Vec<u8>, Failure> {
        Ok(Prepared::new(replayed, self)?.canonical)
    }
}

fn canonical_input(
    count: &Map<String, Value>,
    field: &str,
) -> Result<(Vec<u8>, Option<usize>), Failure> {
    let Some(items) = count.get(field).and_then(Value::as_array) else {
        let bytes = serde_json::to_vec(count).map_err(|_| Failure::TooLarge)?;
        return Ok((bytes, None));
    };
    let header: Map<_, _> = count
        .iter()
        .filter(|(key, _)| key.as_str() != field)
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut bytes = serde_json::to_vec(&header).map_err(|_| Failure::TooLarge)?;
    bytes.push(b'\n');
    let mut last_opaque_end = None;
    for item in items {
        serde_json::to_writer(&mut bytes, item).map_err(|_| Failure::TooLarge)?;
        bytes.push(b'\n');
        if opaque_content(item)? {
            last_opaque_end = Some(bytes.len());
        }
    }
    Ok((bytes, last_opaque_end))
}

fn opaque_content(value: &Value) -> Result<bool, Failure> {
    if let Some(items) = value.as_array() {
        let mut opaque = false;
        for item in items {
            opaque |= opaque_content(item)?;
        }
        return Ok(opaque);
    }
    match value["type"].as_str() {
        Some("reasoning" | "compaction" | "thinking" | "redacted_thinking") => Ok(true),
        Some("image" | "document") => {
            let source = &value["source"];
            if matches!(source["type"].as_str(), Some("url" | "file")) {
                Err(Failure::UnsupportedInput)
            } else {
                Ok(true)
            }
        }
        Some("input_image" | "input_file" | "input_audio") => {
            if !value["file_id"].is_null()
                || !value["file_url"].is_null()
                || value["image_url"]
                    .as_str()
                    .is_some_and(|url| !url.starts_with("data:"))
            {
                return Err(Failure::UnsupportedInput);
            }
            Ok(true)
        }
        Some("item_reference") => Err(Failure::UnsupportedInput),
        Some("tool_result" | "message") => opaque_content(&value["content"]),
        Some("function_call_output" | "custom_tool_call_output") => {
            opaque_content(&value["output"])
        }
        None if value.get("role").is_some() => opaque_content(&value["content"]),
        // An ordinary client tool call's arguments or input are tool data.
        _ => Ok(false),
    }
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
