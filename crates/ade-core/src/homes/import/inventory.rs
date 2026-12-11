//! The inventory before selection (section 5): names, kinds, modes and link targets, nothing
//! opened. A link is shown with its resolved path and is offered only when its target lies under
//! a root the owner approves; one that leaves them is skipped and listed.

use std::path::{Path, PathBuf};

use super::{
    Home, ImportError, SkipWhy, Skipped,
    gate::{Gate, Want},
};
use crate::homes::{
    Client, HomeFs,
    fs::{Entry, EntryKind},
    guard::refused_name,
    source::RefusedWhy,
};

/// A resolved link: where it leads, and whether anything is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkView {
    pub target: PathBuf,
    pub dangling: bool,
}

/// One entry the owner can select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub kind: EntryKind,
    pub mode: u32,
    pub link: Option<LinkView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub client: Client,
    pub home: PathBuf,
    /// `CLAUDE.md` or `AGENTS.md`.
    pub root_rules: Option<Candidate>,
    /// `rules/*.md` (Claude Code).
    pub rules: Vec<Candidate>,
    /// `skills/<name>` of the home.
    pub skills: Vec<Candidate>,
    /// `~/.agents/skills/<name>` (Codex): offered, selected only on the owner's word.
    pub shared_skills: Vec<Candidate>,
    /// The configuration files that exist, by name.
    pub configs: Vec<Candidate>,
    /// Entries that are listed but not offered: links out of the approved roots, credential
    /// names.
    pub skipped: Vec<Skipped>,
}

/// The file the importer takes the root rules from.
pub(super) fn root_rules_name(client: Client) -> &'static str {
    match client {
        Client::Codex => "AGENTS.md",
        _ => "CLAUDE.md",
    }
}

pub(super) fn config_names(client: Client) -> &'static [&'static str] {
    match client {
        Client::Codex => &["config.toml"],
        _ => &["settings.json", ".claude.json"],
    }
}

/// Where the home's matching `.claude.json` is: inside the home with `CLAUDE_CONFIG_DIR`, else in
/// the user's home.
pub(super) fn claude_json_path(home: &Path, user_home: &Path, in_home: bool) -> PathBuf {
    if in_home {
        home.join(".claude.json")
    } else {
        user_home.join(".claude.json")
    }
}

pub(super) fn shared_skills_dir(user_home: &Path) -> PathBuf {
    user_home.join(".agents").join("skills")
}

/// Looks at one entry without opening it. `None` when it does not exist.
fn candidate(
    fs: &dyn HomeFs,
    gate: &Gate<'_>,
    path: &Path,
    name: &str,
    skipped: &mut Vec<Skipped>,
    skip_prefix: &str,
    want: Want,
) -> Option<Candidate> {
    let meta = fs.metadata(path).ok()?;
    let item = format!("{skip_prefix}{name}");
    let link = if meta.kind == EntryKind::Link {
        let target = fs.canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let dangling = fs.metadata(&target).is_err();
        Some(LinkView { target, dangling })
    } else {
        None
    };
    // A plain entry is under the home already; a link must lead to an approved root and a name
    // the allowlist accepts.
    if let Err(refusal) = gate.admit(path, want) {
        skipped.push(Skipped {
            item,
            why: refusal.skip_why(),
        });
        return None;
    }
    Some(Candidate {
        name: name.to_owned(),
        kind: meta.kind,
        mode: meta.mode,
        link,
    })
}

/// The entries of a folder that may itself be a link. A folder that is refused is listed whole.
fn entries(
    fs: &dyn HomeFs,
    gate: &Gate<'_>,
    dir: &Path,
    item: &str,
    folder: Want,
    skipped: &mut Vec<Skipped>,
) -> Vec<Entry> {
    if fs.metadata(dir).is_err() {
        return Vec::new();
    }
    let resolved = match gate.admit(dir, folder) {
        Ok(resolved) => resolved,
        Err(refusal) => {
            skipped.push(Skipped {
                item: item.to_owned(),
                why: refusal.skip_why(),
            });
            return Vec::new();
        }
    };
    match fs.metadata(&resolved) {
        Ok(meta) if meta.kind == EntryKind::Dir => {}
        _ => return Vec::new(),
    }
    fs.read_dir(&resolved).unwrap_or_default()
}

/// What the home holds that the importer can offer. Fails when the client is not importable or
/// the home has a Rulesync hint (it is read in place instead).
pub fn inventory(request: &Home<'_>) -> Result<Inventory, ImportError> {
    request.check()?;
    let Home {
        fs,
        client,
        home,
        user_home,
        claude_json_in_home,
        approved_roots,
        ..
    } = *request;
    let gate = request.gate();
    let mut skipped = Vec::new();
    let mut found = Inventory {
        client,
        home: home.to_owned(),
        root_rules: None,
        rules: Vec::new(),
        skills: Vec::new(),
        shared_skills: Vec::new(),
        configs: Vec::new(),
        skipped: Vec::new(),
    };

    let root_name = root_rules_name(client);
    found.root_rules = candidate(
        fs,
        &gate,
        &home.join(root_name),
        root_name,
        &mut skipped,
        "",
        Want::RootFile(root_name),
    );
    for &name in config_names(client) {
        let path = if name == ".claude.json" {
            claude_json_path(home, user_home, claude_json_in_home)
        } else {
            home.join(name)
        };
        // The matching `.claude.json` is named by the contract, so its own folder is approved
        // for it alone: a link out of that folder is still refused.
        let own = Gate::new(fs, std::iter::once(path.parent().unwrap_or(home)));
        let gate = if name == ".claude.json" { &own } else { &gate };
        if let Some(entry) = candidate(
            fs,
            gate,
            &path,
            name,
            &mut skipped,
            "",
            Want::RootFile(name),
        ) {
            found.configs.push(entry);
        }
    }

    if client == Client::ClaudeCode {
        let dir = home.join("rules");
        for entry in entries(
            fs,
            &gate,
            &dir,
            "rules",
            Want::Folder("rules"),
            &mut skipped,
        ) {
            let name = entry.text();
            if let Some(rule) = refused_name(&name) {
                skipped.push(Skipped {
                    item: format!("rules/{name}"),
                    why: SkipWhy::Refused(RefusedWhy::Credential(rule)),
                });
                continue;
            }
            if !name.ends_with(".md") || matches!(entry.kind, EntryKind::Dir | EntryKind::Other) {
                continue;
            }
            if let Some(entry) = candidate(
                fs,
                &gate,
                &dir.join(&name),
                &name,
                &mut skipped,
                "rules/",
                Want::Rule,
            ) {
                found.rules.push(entry);
            }
        }
    }

    let mut skill_candidates = |dir: PathBuf, item: &str, gate: &Gate<'_>| {
        let mut out = Vec::new();
        for entry in entries(fs, gate, &dir, item, Want::Folder("skills"), &mut skipped) {
            let name = entry.text();
            if matches!(entry.kind, EntryKind::File | EntryKind::Other) {
                continue;
            }
            if let Some(offered) = candidate(
                fs,
                gate,
                &dir.join(&name),
                &name,
                &mut skipped,
                &format!("{item}/"),
                Want::Skill,
            ) {
                out.push(offered);
            }
        }
        out
    };
    found.skills = skill_candidates(home.join("skills"), "skills", &gate);
    if client == Client::Codex {
        // The folder the owner selects is approved for its own entries; a link out of it is
        // judged against the approved roots as any other.
        let shared = shared_skills_dir(user_home);
        // Its root is `~/.agents`, so the folder is exactly `<root>/skills`.
        let agents = user_home.join(".agents");
        let shared_gate = Gate::new(
            fs,
            std::iter::once(agents.as_path()).chain(approved_roots.iter().map(PathBuf::as_path)),
        );
        found.shared_skills = skill_candidates(shared, ".agents/skills", &shared_gate);
    }
    found.skipped = skipped;
    Ok(found)
}
