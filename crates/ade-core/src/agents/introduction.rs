//! The introduction of a project's one agent (adapters.md 4.6): additional instructions, passed in
//! the client's own way at every launch. It is no prompt, so it starts no turn.

use std::{ffi::OsString, io, path::Path};

use serde_json::Value;

use super::{antigravity, claude::LaunchPlan, codex};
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
                let Ok(own) = codex::owner_instructions(&self.spec, owner_home) else {
                    return Ok(Introduced::OwnerConfigUnreadable);
                };
                let joined = match own.filter(|own| !own.trim().is_empty()) {
                    Some(own) => format!("{own}\n\n{text}"),
                    None => text.to_owned(),
                };
                let value = toml::Value::String(joined);
                self.insert_args(
                    0,
                    [
                        "-c".into(),
                        format!("developer_instructions={value}").into(),
                    ],
                    ["-c", &format!("developer_instructions={REDACTED}")],
                );
            }
            AccountClient::Antigravity if !unsupported => {
                self.texts.push(antigravity::introduction_rule(text));
            }
            AccountClient::QwenCode | AccountClient::Antigravity | AccountClient::OpenCode2 => {
                return Ok(Introduced::Unsupported);
            }
        }
        Ok(Introduced::Passed)
    }

    /// Insert `args` at `at`, and `recorded` at the same place of the launch record.
    fn insert_args<const N: usize>(&mut self, at: usize, args: [OsString; N], recorded: [&str; N]) {
        self.spec.args.splice(at..at, args);
        if let Some(list) = self.recorded["args"].as_array_mut() {
            let at = at.min(list.len());
            list.splice(at..at, recorded.map(Value::from));
        }
    }
}

#[cfg(test)]
#[path = "introduction_tests.rs"]
mod tests;
