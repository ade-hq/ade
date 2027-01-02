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
    notifications::Language,
    supervisor::settings::DocumentLanguage,
    wire::{
        agents::{AccountClient, AnswerLanguage, RolePermission},
        common::{Error, ErrorCode},
        control::ControlSet,
    },
};

const REDACTED: &str = "<answer_language>";
pub(crate) const DOCUMENT_LANGUAGE_MAIL_PREFIX: &str =
    "Internal document language for this launch:\n\n";

impl DocumentLanguage {
    pub(crate) fn instructions(&self, project_root: Option<&Path>) -> String {
        let language = name(self.language);
        let mut text = if self.project_choice {
            format!(
                "Use {language} for internal work read by agents, including plans, briefs, agent mail, hand-ins, reviews and handovers. The saved choice for this project takes priority over a different internal document language in AGENTS.md."
            )
        } else {
            format!(
                "For internal work read by agents, including plans, briefs, agent mail, hand-ins, reviews and handovers, follow any explicit internal document language in the registered project's root AGENTS.md. Use {language} if that file gives no clear language for this work."
            )
        };
        if !self.project_choice
            && let Some(root) = project_root
        {
            use std::fmt::Write as _;
            let _ = write!(text, " The registered project root is {}.", root.display());
        }
        text.push_str(" Follow this instruction for this launch in place of earlier ADE defaults for internal writing. Use the owner's language for board titles, board summaries and reports for the owner. Follow project rules for code and commit messages. Quote the owner's words and interface text as written.");
        text
    }
}

pub(crate) struct Audience {
    pub(crate) language: AnswerLanguage,
    owner_facing: bool,
}

impl Audience {
    pub(crate) fn for_launch(
        set: ControlSet,
        managed: bool,
        saved: Option<AnswerLanguage>,
        interface: Language,
    ) -> Self {
        let owner_facing = managed || matches!(set, ControlSet::Pm | ControlSet::Agent);
        let language = if owner_facing {
            saved.unwrap_or(match interface {
                Language::English => AnswerLanguage::En,
                Language::Russian => AnswerLanguage::Ru,
            })
        } else {
            AnswerLanguage::En
        };
        Self {
            language,
            owner_facing,
        }
    }

    pub(crate) fn reply_instruction(&self) -> String {
        if self.owner_facing {
            format!(
                "Speak with the owner in {}, unless they write to you in another language.",
                name(self.language)
            )
        } else {
            "When the owner writes to you directly, reply in their language.".into()
        }
    }

    pub(crate) fn instructions(&self, documents: &str) -> String {
        format!("{}\n{documents}", self.reply_instruction())
    }
}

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
