//! What a role's saved profile gives one launch (adapters.md 2.1.2). Each client takes the answer
//! language and the permission its own way: for the language ADE sends the client's wording for one
//! of two codes and no free text.

use std::path::Path;

use ade_platform::Environment;
use serde_json::{Value, json};

use super::{
    antigravity,
    claude::{self, LaunchPlan},
    opencode, qwen,
};
use crate::{
    ipc::error,
    wire::{
        agents::{AccountClient, AnswerLanguage, RolePermission},
        common::{Error, ErrorCode},
    },
};

const REDACTED: &str = "<answer_language>";

fn name(language: AnswerLanguage) -> &'static str {
    match language {
        AnswerLanguage::Ru => "Russian",
        AnswerLanguage::En => "English",
    }
}

/// Refuse full access where Claude Code's own settings forbid it. The client would start with
/// prompts instead, which nobody may be there to answer, while the role says otherwise
/// (control.md 6.4). `home` is the settings folder of the account that launches.
pub(crate) fn check_permission(
    client: AccountClient,
    permission: RolePermission,
    home: &Path,
    cwd: &Path,
    env: &Environment,
) -> Result<(), Error<ErrorCode>> {
    if client != AccountClient::ClaudeCode
        || permission != RolePermission::Full
        || !claude::forbids_full_access(home, cwd, env)
    {
        return Ok(());
    }
    Err(error(
        ErrorCode::Unsupported,
        "Claude Code settings on this computer forbid the no-prompt mode",
        false,
        json!({"what": "permission_profile_blocked", "client": client}),
    ))
}

impl LaunchPlan {
    /// Let the client work without asking. A client that is switched off gets nothing.
    pub fn allow_everything(&mut self) {
        let client = self.generation.binding.client;
        if !client.definition().launch_available {
            return;
        }
        match client {
            AccountClient::ClaudeCode => {
                // Before the prompt separator, so the prompt stays the last argument.
                let at = self
                    .spec
                    .args
                    .iter()
                    .position(|arg| arg == "--")
                    .unwrap_or(self.spec.args.len());
                let args = ["--permission-mode", "bypassPermissions"];
                self.insert_args(at, args.map(Into::into), args);
                // The first such launch asks the person to confirm the mode, in a tab that may
                // have nobody in front of it.
                if let Some(settings) = self.settings.as_mut().and_then(Value::as_object_mut) {
                    settings.insert("skipDangerousModePermissionPrompt".into(), true.into());
                }
            }
            AccountClient::Codex => {
                let args = [
                    "-c",
                    "approval_policy=\"never\"",
                    "-c",
                    "sandbox_mode=\"danger-full-access\"",
                ];
                self.insert_args(0, args.map(Into::into), args);
            }
            AccountClient::QwenCode => {
                let args = ["--approval-mode", "yolo"];
                self.insert_args(0, args.map(Into::into), args);
            }
            AccountClient::Antigravity => {
                // Wrong on purpose: a resume does not get full access.
                let mode = self.generation.binding.session_mode;
                if mode == crate::wire::agents::AdapterSessionMode::Resume {
                    return;
                }
                let args = ["--dangerously-skip-permissions"];
                self.insert_args(0, args.map(Into::into), args);
                if let Some(settings) = self.settings.as_mut().and_then(Value::as_object_mut) {
                    settings.insert("allowNonWorkspaceAccess".into(), true.into());
                }
            }
            AccountClient::OpenCode2 => {
                // Its terminal client answers the requests, so a resumed session asks again
                // unless that launch has the flag too.
                let args = ["--auto"];
                self.insert_args(0, args.map(Into::into), args);
            }
        }
    }

    /// Ask the client to answer in `language`. `false`: this launch has no way to ask, or the
    /// person's own setting stands, and nothing was changed. `owner_home` is the OS user's home.
    pub fn answer_in(&mut self, language: AnswerLanguage, owner_home: &Path) -> bool {
        let name = name(language);
        let client = self.generation.binding.client;
        if !client.definition().launch_available {
            return false;
        }
        match client {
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
            AccountClient::OpenCode2 => opencode::answer_in(self, name),
        }
    }
}

#[cfg(test)]
#[path = "role_profile_tests.rs"]
mod tests;
