//! What a Codex session goes on with when its role works as the client (adapters.md 2.1.2). Codex
//! puts the rights saved in the session before the person's settings unless the launch names them,
//! so a session that once had full access would keep it.

use serde_json::Value;

use crate::{
    agents::client_prompts::{Start, answer, codex_untrusted},
    claude::LaunchPlan,
    wire::agents::{AccountClient, ClientPrompts},
};

/// The settings one resume names. None holds a double quote, which a Windows command file cannot
/// take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResumeRights(Vec<String>);

/// `settings`: what Codex's own `config/read` says for the folder of `start`. `None`: they do not
/// say what a new session would get. Codex rust-v0.180.0: `tui/src/resume_permissions.rs` and
/// `core/src/config/mod.rs`.
pub(crate) fn resume_rights(settings: &Value, start: &Start<'_>) -> Option<ResumeRights> {
    let approval = match &settings["approval_policy"] {
        // In such a folder Codex's own default is a policy that it takes from nobody.
        Value::Null if codex_untrusted(start)? => return None,
        // Codex's default everywhere else. The real client's case compares it with a new session.
        Value::Null => "on-request".into(),
        set => value(set)?,
    };
    let reviewer = match &settings["approvals_reviewer"] {
        Value::Null => match answer(AccountClient::Codex, start) {
            // Where adehq cannot tell, the person reviews: that never gives more than a new session
            // has, and the session's own reviewer may be one the person has taken back.
            ClientPrompts::Asks | ClientPrompts::Unknown => Some("user".into()),
            ClientPrompts::Reviews => Some("auto_review".into()),
            // Nothing is reviewed: the reviewer of the session stays.
            ClientPrompts::DoesNotAsk => None,
        },
        set => Some(value(set)?),
    };
    let mut named = vec![format!("approval_policy={approval}")];
    named.extend(reviewer.map(|reviewer| format!("approvals_reviewer={reviewer}")));
    // Any word on the sandbox has Codex take it from the person's settings, but only this one also
    // replaces the folders saved in the session. With the saved ones Codex would not protect
    // `.git` and the like in a folder set since, and one taken back since would stay writable.
    let folders = folders(&settings["sandbox_workspace_write"]["writable_roots"])?;
    named.push(format!("sandbox_workspace_write.writable_roots={folders}"));
    Some(ResumeRights(named))
}

/// A setting as Codex reads it from an argument: a word that is no TOML stands for itself.
fn value(setting: &Value) -> Option<String> {
    match setting {
        Value::String(word) => plain(word).then(|| word.clone()),
        Value::Object(_) => table(setting),
        _ => None,
    }
}

/// Codex's one policy with parts holds switches only.
fn table(setting: &Value) -> Option<String> {
    match setting {
        Value::Bool(on) => Some(on.to_string()),
        Value::Object(parts) => {
            let parts: Option<Vec<_>> = parts
                .iter()
                .map(|(name, part)| Some(format!("{name}={}", table(part)?)))
                .collect();
            Some(format!("{{{}}}", parts?.join(",")))
        }
        _ => None,
    }
}

/// The person's own folders, which Codex says in full. None set is the same as an empty list.
fn folders(setting: &Value) -> Option<String> {
    let folders = match setting {
        Value::Null => &[][..],
        set => set.as_array()?.as_slice(),
    };
    let folders: Option<Vec<_>> = folders
        .iter()
        .map(|folder| literal(folder.as_str()?))
        .collect();
    Some(format!("[{}]", folders?.join(",")))
}

/// TOML that takes a path as it stands, a backslash and an apostrophe included.
fn literal(path: &str) -> Option<String> {
    let whole = !path.contains("'''") && !path.contains(char::is_control);
    whole.then(|| format!("'''{path}'''"))
}

fn plain(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || matches!(byte, b'-' | b'_'))
}

impl LaunchPlan {
    pub(crate) fn resume_with(&mut self, rights: &ResumeRights) {
        for named in rights.0.iter().rev() {
            self.insert_args(0, ["-c".into(), named.into()], ["-c", named]);
        }
    }
}

#[cfg(test)]
#[path = "resume_rights_tests.rs"]
mod tests;
