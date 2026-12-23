//! What a role's saved profile gives one launch (adapters.md 2.1.2). Each client takes the answer
//! language its own way: ADE sends the client's wording for one of two codes and no free text.

use std::path::Path;

use serde_json::Value;

use super::{antigravity, claude::LaunchPlan, qwen};
use crate::wire::agents::{AccountClient, AnswerLanguage};

const REDACTED: &str = "<answer_language>";

fn name(language: AnswerLanguage) -> &'static str {
    match language {
        AnswerLanguage::Ru => "Russian",
        AnswerLanguage::En => "English",
    }
}

impl LaunchPlan {
    /// Ask the client to answer in `language`. `false`: this launch has no way to ask, or the
    /// person's own setting stands, and nothing was changed. `owner_home` is the OS user's home.
    pub fn answer_in(&mut self, language: AnswerLanguage, owner_home: &Path) -> bool {
        let name = name(language);
        match self.generation.binding.client {
            AccountClient::ClaudeCode => {
                let Some(settings) = self.settings.as_mut().and_then(Value::as_object_mut) else {
                    return false;
                };
                settings.insert("language".into(), name.into());
                true
            }
            AccountClient::Codex => self
                .add_instructions(&format!("Answer the user in {name}."), REDACTED, owner_home)
                .is_ok(),
            AccountClient::QwenCode => {
                if qwen::sets_output_language(self, owner_home) {
                    return false;
                }
                let Some(settings) = self.settings.as_mut().and_then(Value::as_object_mut) else {
                    return false;
                };
                qwen::set_output_language(settings, name);
                true
            }
            AccountClient::Antigravity => {
                // Without ADE's settings file the launch has no plugin folder either.
                if self.settings.is_none() {
                    return false;
                }
                self.texts.push(antigravity::language_rule(name));
                true
            }
            AccountClient::OpenCode2 => false,
        }
    }
}

#[cfg(test)]
#[path = "role_profile_tests.rs"]
mod tests;
