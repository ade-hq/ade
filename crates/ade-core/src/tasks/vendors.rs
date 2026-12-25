use std::{collections::BTreeMap, sync::LazyLock};

use serde::Deserialize;

use crate::wire::{agents::AccountClient, tasks::TaskVendor};

#[derive(Deserialize)]
struct Vendors {
    prefixes: BTreeMap<String, TaskVendor>,
    claude_aliases: Vec<String>,
}

static VENDORS: LazyLock<Vendors> = LazyLock::new(|| {
    serde_json::from_str(include_str!("vendors.json")).expect("task vendor table")
});

pub(crate) fn vendor(client: AccountClient, model: Option<&str>) -> TaskVendor {
    let Some(model) = model else {
        return match client {
            AccountClient::ClaudeCode => TaskVendor::Anthropic,
            AccountClient::Codex => TaskVendor::Openai,
            AccountClient::Antigravity => TaskVendor::Google,
            AccountClient::QwenCode | AccountClient::OpenCode2 => TaskVendor::Unknown,
        };
    };
    if client == AccountClient::OpenCode2 && model.starts_with("ade-local/") {
        return TaskVendor::Unknown;
    }
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    if client == AccountClient::ClaudeCode && VENDORS.claude_aliases.contains(&name) {
        return TaskVendor::Anthropic;
    }
    VENDORS
        .prefixes
        .iter()
        .filter(|(prefix, _)| name.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())
        .map_or(TaskVendor::Unknown, |(_, vendor)| *vendor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_name_does_not_identify_a_review_provider() {
        assert_eq!(
            vendor(AccountClient::OpenCode2, Some("ade-local/claude-opus")),
            TaskVendor::Unknown
        );
    }

    #[test]
    fn model_maker_takes_precedence_over_client() {
        use AccountClient::*;
        use TaskVendor::*;
        for (client, name, expected) in [
            (Antigravity, Some("provider/claude-sonnet-4-6"), Anthropic),
            (ClaudeCode, Some("opus"), Anthropic),
            (Antigravity, Some("gpt-5"), Openai),
            (Codex, Some("codex-mini"), Openai),
            (ClaudeCode, Some("gemini-3"), Google),
            (QwenCode, Some("qwen3"), Alibaba),
            (QwenCode, Some("deepseek-v3"), Deepseek),
            (QwenCode, Some("glm-5"), Zhipu),
            (ClaudeCode, None, Anthropic),
            (Antigravity, None, Google),
            (Codex, None, Openai),
            (QwenCode, None, Unknown),
            (Codex, Some("other"), Unknown),
        ] {
            assert_eq!(vendor(client, name), expected);
        }
    }
}
