//! The format step of generation for imported rules. ADE's source keeps an imported rule's bytes
//! exactly as the home had them, but the pinned Rulesync refuses a rule file with no front matter
//! ("Missing frontmatter"), and a client's own rule files often have none. So when the engine builds
//! Rulesync's input from a checkout of the source, a rule without a front matter block gets one in
//! front there. The two root files the importer stores, `CLAUDE.md` and `AGENTS.md`, get
//! `root: true` and only their own client as the target, so each stays the root file of its
//! client's home. A rule that has a block is left as it is. Only the scratch checkout changes.

use std::path::Path;

use crate::homes::{Client, ProjectionError, Reason};

/// Where the importer stores a client's root rules file, below `.rulesync/`.
pub(super) fn root_item(client: Client) -> &'static str {
    match client {
        Client::Codex => "rules/agents-md.md",
        _ => "rules/claude-md.md",
    }
}

/// The client whose root file this rule is, by the name the importer gives it.
fn root_of(name: &str) -> Option<Client> {
    [Client::ClaudeCode, Client::Codex]
        .into_iter()
        .find(|client| root_item(*client) == format!("rules/{name}"))
}

pub(super) fn has_front_matter(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    bytes
        .split(|&byte| byte == b'\n')
        .next()
        .is_some_and(|line| line.strip_suffix(b"\r").unwrap_or(line) == b"---")
}

fn block(root: Option<Client>) -> String {
    match root {
        Some(client) => format!(
            "---\nroot: true\ntargets: [\"{}\"]\ndescription: Imported root rules\nglobs: [\"**/*\"]\n---\n",
            client.rulesync_target()
        ),
        None => "---\nroot: false\ntargets: [\"*\"]\ndescription: Imported rule\nglobs: [\"**/*\"]\n---\n"
            .to_owned(),
    }
}

/// Puts the block in front of every rule of `<input>/rules/` that has none. `input` is the
/// `.rulesync` folder of the scratch checkout.
pub fn shape_rules(input: &Path) -> Result<(), ProjectionError> {
    let dir = input.join("rules");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    for entry in entries {
        let fail = || ProjectionError::new(Reason::Io, "rules");
        let entry = entry.map_err(|_| fail())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let regular = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
        if !name.ends_with(".md") || !regular {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|_| fail())?;
        if has_front_matter(&bytes) {
            continue;
        }
        let shaped = [block(root_of(&name)).as_bytes(), &bytes].concat();
        std::fs::write(&path, shaped).map_err(|_| fail())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_without_front_matter_gets_a_block_and_a_root_file_keeps_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let rules = dir.path().join("rules");
        std::fs::create_dir_all(&rules).unwrap();
        for (name, text) in [
            ("claude-md.md", "claude root\n"),
            ("agents-md.md", "codex root\n"),
            ("plain.md", "plain\n"),
            ("owned.md", "---\nroot: false\n---\nowned\n"),
            ("notes.txt", "not a rule\n"),
        ] {
            std::fs::write(rules.join(name), text).unwrap();
        }
        shape_rules(dir.path()).unwrap();
        let read = |name: &str| std::fs::read_to_string(rules.join(name)).unwrap();
        assert!(read("claude-md.md").starts_with("---\nroot: true\ntargets: [\"claudecode\"]"));
        assert!(read("claude-md.md").ends_with("---\nclaude root\n"));
        assert!(read("agents-md.md").starts_with("---\nroot: true\ntargets: [\"codexcli\"]"));
        assert!(read("plain.md").starts_with("---\nroot: false\ntargets: [\"*\"]"));
        assert!(read("plain.md").ends_with("---\nplain\n"));
        assert_eq!(read("owned.md"), "---\nroot: false\n---\nowned\n");
        assert_eq!(read("notes.txt"), "not a rule\n");
        // A second run changes nothing.
        let before = read("plain.md");
        shape_rules(dir.path()).unwrap();
        assert_eq!(read("plain.md"), before);
    }
}
