//! The credential guard of section 5. It runs before every read or hash of a path in a home, a
//! skill directory or a source tree: the listed path and its resolved target must both pass, and
//! a refused entry is named and never opened.

use std::path::{Component, Path, PathBuf};

use super::HomeFs;

/// Why a name is refused. The label never carries file content.
pub type Rule = &'static str;

const ENV_FILE: Rule = "environment file";
const DIRECTORY_NAMES: [&str; 7] = [
    ".gnupg",
    "gnupg",
    "keyring",
    "keyrings",
    ".keyring",
    ".keyrings",
    "gnome-keyring",
];

/// The name rules of section 5, "the check before every read", step 2.
pub fn refused_name(name: &str) -> Option<Rule> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        ".credentials.json" => return Some("Claude Code credentials"),
        "auth.json" | "auth.json.lock" => return Some("Codex credentials"),
        "oauth_creds.json" => return Some("Qwen credentials"),
        "mcp-oauth-tokens.json" => return Some("MCP OAuth tokens"),
        ".netrc" | ".npmrc" | ".pypirc" => return Some("package or network credentials"),
        ".env" => return Some(ENV_FILE),
        _ => {}
    }
    if lower.starts_with(".env.") {
        return Some(ENV_FILE);
    }
    if lower.ends_with(".sqlite") {
        return Some("state database");
    }
    if (lower.starts_with("id_") && !lower.ends_with(".pub"))
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
    {
        return Some("private key");
    }
    if DIRECTORY_NAMES.contains(&lower.as_str()) {
        return Some("keyring or key folder");
    }
    None
}

pub struct Guard<'a> {
    fs: &'a dyn HomeFs,
    /// The approved folder, resolved: the account's home, the user's home, the scratch directory
    /// or the owner's tree, whichever the read belongs to.
    root: PathBuf,
}

impl<'a> Guard<'a> {
    pub fn new(fs: &'a dyn HomeFs, root: &Path) -> Self {
        let root = fs.canonicalize(root).unwrap_or_else(|_| root.to_owned());
        Guard { fs, root }
    }

    /// The resolved path when the listed path and its resolved target both pass and the target
    /// stays under the approved root, so a link in a parent directory cannot lead out. The caller
    /// opens the path returned, the one that was checked. Resolving opens nothing.
    pub fn admit(&self, path: &Path) -> Result<PathBuf, Rule> {
        if let Some(rule) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(refused_name)
        {
            return Err(rule);
        }
        let resolved = self
            .fs
            .canonicalize(path)
            .map_err(|_| "a path that cannot be resolved")?;
        if let Some(rule) = resolved
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(refused_name)
        {
            return Err(rule);
        }
        for component in resolved.components() {
            if let Component::Normal(name) = component
                && let Some(name) = name.to_str()
                && DIRECTORY_NAMES.contains(&name.to_ascii_lowercase().as_str())
            {
                return Err("keyring or key folder");
            }
        }
        if !resolved.starts_with(&self.root) {
            return Err("leaves the approved folder");
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::refused_name;

    #[test]
    fn refuses_every_credential_name_of_section_5() {
        for name in [
            ".credentials.json",
            "auth.json",
            "auth.json.lock",
            "state.sqlite",
            "oauth_creds.json",
            "mcp-oauth-tokens.json",
            ".env",
            ".env.local",
            ".ENV.production",
            ".netrc",
            ".npmrc",
            ".pypirc",
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "server.pem",
            "tls.key",
            ".gnupg",
            "keyring",
        ] {
            assert!(refused_name(name).is_some(), "{name}");
        }
    }

    #[test]
    fn lets_ordinary_names_through() {
        for name in [
            "SKILL.md",
            "settings.json",
            ".claude.json",
            "config.toml",
            "id_rsa.pub",
            "environment.md",
            ".envrc.md",
            "monkey.keyboard",
            "helper.sh",
        ] {
            assert!(refused_name(name).is_none(), "{name}");
        }
    }
}
