//! The introduction of a project's one agent (adapters.md 4.6): additional instructions, passed in
//! the client's own way at every launch. It is no prompt, so it starts no turn.

use std::{ffi::OsString, io, path::Path};

use serde_json::Value;

use super::{antigravity, claude::LaunchPlan, opencode};
use crate::wire::agents::{AccountClient, AdapterNote};

/// The longest introduction, in characters. With any letters it stays under Antigravity's 24,000
/// bytes for one rule and leaves a Windows command line room for the first message.
pub(crate) const MAX_CHARS: usize = 4_000;

const REDACTED: &str = "<introduction>";

/// What became of the text at one launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Introduced {
    Passed,
    /// There is no text.
    Empty,
    /// The person's Codex `config.toml` is there and could not be read, so a value of theirs that
    /// ADE's would hide is unknown.
    OwnerConfigUnreadable,
    /// The version is below the adapter's minimum, or the client has no way ADE uses.
    Unsupported,
}

impl LaunchPlan {
    /// Add ADE's instructions to a task prompt while leaving its redacted record alone.
    pub(crate) fn introduce_in_task(
        &mut self,
        platform: &ade_platform::Platform,
        text: &str,
        windows_reserve: usize,
    ) -> bool {
        if let Some(prompt) = &mut self.managed_prompt {
            *prompt = format!("{text}\n\n{prompt}");
            return true;
        }
        if crate::clients::start::through_cmd(platform, &self.spec) {
            return false;
        }
        let Some((index, prefix)) = self.recorded["args"].as_array().and_then(|args| {
            args.iter()
                .enumerate()
                .find_map(|(index, arg)| match arg.as_str()? {
                    "<prompt>" => Some((index, "")),
                    "--prompt-interactive=<prompt>" => Some((index, "--prompt-interactive=")),
                    _ => None,
                })
        }) else {
            return false;
        };
        let Some(prompt) = self
            .spec
            .args
            .get(index)
            .and_then(|arg| arg.to_str())
            .and_then(|arg| arg.strip_prefix(prefix))
        else {
            return false;
        };
        let with_instruction = format!("{text}\n\n{prompt}");
        if with_instruction.len() > 64 * 1024 {
            return false;
        }
        let original = std::mem::replace(
            &mut self.spec.args[index],
            format!("{prefix}{with_instruction}").into(),
        );
        if ade_platform::host_os() == ade_platform::HostOs::Windows
            && !crate::clients::start::fits_windows_line(platform, &self.spec, windows_reserve)
        {
            self.spec.args[index] = original;
            return false;
        }
        true
    }

    /// Add `text` to this launch. `owner_home` is the OS user's home, for Codex's default home.
    pub fn introduce(&mut self, text: &str, owner_home: &Path) -> io::Result<Introduced> {
        if text.trim().is_empty() {
            return Ok(Introduced::Empty);
        }
        if text.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid introduction",
            ));
        }
        let unsupported = self
            .generation
            .binding
            .notes
            .contains(&AdapterNote::UnsupportedVersion);
        match self.generation.binding.client {
            AccountClient::ClaudeCode => {
                // Before the prompt separator, so the prompt stays the last argument.
                let at = self
                    .spec
                    .args
                    .iter()
                    .position(|arg| arg == "--")
                    .unwrap_or(self.spec.args.len());
                let flag = "--append-system-prompt";
                self.insert_args(at, [flag.into(), text.into()], [flag, REDACTED]);
            }
            AccountClient::QwenCode if !unsupported => {
                // One argument, so that a text that starts with a dash is not read as a flag.
                let flag = "--append-system-prompt=";
                self.insert_args(
                    0,
                    [format!("{flag}{text}").into()],
                    [&format!("{flag}{REDACTED}")],
                );
            }
            AccountClient::Codex => {
                if self.add_instructions(text, REDACTED, owner_home).is_err() {
                    return Ok(Introduced::OwnerConfigUnreadable);
                }
            }
            AccountClient::Antigravity if !unsupported => {
                self.texts.push(antigravity::introduction_rule(text));
            }
            AccountClient::OpenCode2 => {
                if !opencode::introduce(self, text) {
                    return Ok(Introduced::Unsupported);
                }
            }
            AccountClient::QwenCode | AccountClient::Antigravity => {
                return Ok(Introduced::Unsupported);
            }
        }
        Ok(Introduced::Passed)
    }

    /// Insert `args` at `at`, and `recorded` at the same place of the launch record.
    pub(super) fn insert_args<const N: usize>(
        &mut self,
        at: usize,
        args: [OsString; N],
        recorded: [&str; N],
    ) {
        self.spec.args.splice(at..at, args);
        if let Some(list) = self.recorded["args"].as_array_mut() {
            let at = at.min(list.len());
            list.splice(at..at, recorded.map(Value::from));
        }
    }
}

#[cfg(test)]
#[path = "introduction_tests.rs"]
pub(in crate::agents) mod tests;
