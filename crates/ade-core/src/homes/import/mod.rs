//! Generic import of an existing client home (docs/contracts/homes.md section 5, card S11-e).
//!
//! The importer is for a Claude Code or Codex home that has no Rulesync source behind it. It runs
//! in three steps, and only the last one writes:
//!
//! 1. [`inventory`]: names, kinds, modes and link targets. Nothing is opened.
//! 2. [`prepare`]: after the owner selects, the files of the allowlist are read, each once and at
//!    most 1 MiB, each after the per-path check of [`gate`]. The result is a [`Preview`]: typed
//!    settings, the list of files that would be copied, and what was refused or skipped, by name.
//! 3. [`Preview::commit`]: the approved rules and skills go byte for byte into ADE's source
//!    repository as one revision, from the bytes the preview holds. The importer never reads a
//!    file twice, so the owner sees exactly what is copied.
//!
//! Every read goes through [`HomeFs`], so a test can prove which paths were opened. Errors carry
//! a code and a file name, never input text. Nothing here writes into a client home.

mod gate;
mod inventory;
mod parse;
mod prepare;
mod shape;

use std::{
    fmt,
    path::{Path, PathBuf},
};

use super::{
    Client, HomeFs,
    detect::Detection,
    fs::EntryKind,
    rows::HOOKS_LOCK,
    source::{RefusedItem, RefusedWhy},
};
use gate::Gate;

pub use inventory::{Candidate, Inventory, LinkView, inventory};
pub use parse::{McpEntry, Settings, Transport};
pub use prepare::{
    Approval, Catalogue, FilePreview, Imported, ItemPreview, Preview, Problem, Selection,
    SkillPreview, prepare,
};
pub use shape::shape_rules;

/// The home the owner selected, and the roots the owner approved for links that lead out of it.
pub struct Home<'a> {
    pub fs: &'a dyn HomeFs,
    pub client: Client,
    pub home: &'a Path,
    /// The OS user's home: `~/.claude.json` and `~/.agents/skills` are there.
    pub user_home: &'a Path,
    /// A Claude Code home used as `CLAUDE_CONFIG_DIR` keeps its `.claude.json` inside.
    pub claude_json_in_home: bool,
    /// Roots the owner approved besides the home itself.
    pub approved_roots: &'a [PathBuf],
    /// The detection of 1.3, run over this home.
    pub detection: &'a Detection,
}

impl Home<'_> {
    /// The checks every step starts with: a client the import covers, no Rulesync hint behind the
    /// home, and a folder.
    fn check(&self) -> Result<(), ImportError> {
        let file = self.home.to_string_lossy().into_owned();
        if !importable(self.client) {
            return Err(ImportError::new(Code::UnsupportedClient, file));
        }
        if has_rulesync_hint(
            self.fs,
            self.detection,
            self.home,
            self.client,
            self.user_home,
        ) {
            return Err(ImportError::new(Code::RulesyncSource, file));
        }
        match self.fs.metadata(self.home) {
            Ok(meta) if meta.kind == EntryKind::Dir => Ok(()),
            _ => Err(ImportError::new(Code::Unreadable, file)),
        }
    }

    /// The gate for the home and the roots the owner approved.
    fn gate(&self) -> Gate<'_> {
        Gate::new(
            self.fs,
            std::iter::once(self.home).chain(self.approved_roots.iter().map(PathBuf::as_path)),
        )
    }
}

/// The bound on every file the importer opens (section 5).
pub const FILE_LIMIT: u64 = 1024 * 1024;

/// Why an import step failed. The name goes to the wire and the logs; there is no free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// Only Claude Code and Codex homes can be imported.
    UnsupportedClient,
    /// The home has a Rulesync hint: it is read in place, never imported.
    RulesyncSource,
    /// The path is not on the allowlist of section 5.
    NotAllowlisted,
    /// The listed path or its target is a credential, token or state file.
    Credential,
    /// A link whose target leaves the approved roots.
    OutsideRoots,
    Unreadable,
    TooLarge,
    /// The file does not parse.
    Invalid,
    /// The source already holds the item, and the owner did not approve replacing it.
    Collision,
    /// The source repository refused the revision.
    Refused,
    Source,
    Io,
}

impl Code {
    pub fn name(self) -> &'static str {
        match self {
            Code::UnsupportedClient => "unsupported_client",
            Code::RulesyncSource => "rulesync_source",
            Code::NotAllowlisted => "not_allowlisted",
            Code::Credential => "credential",
            Code::OutsideRoots => "outside_roots",
            Code::Unreadable => "unreadable",
            Code::TooLarge => "too_large",
            Code::Invalid => "invalid",
            Code::Collision => "collision",
            Code::Refused => "refused",
            Code::Source => "source",
            Code::Io => "io",
        }
    }
}

/// A failed step: the code and the name of the file or item. Never a piece of input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportError {
    pub code: Code,
    pub file: String,
}

impl ImportError {
    pub fn new(code: Code, file: impl Into<String>) -> Self {
        ImportError {
            code,
            file: file.into(),
        }
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "import_failed ({}): {}",
            self.code.name(),
            self.file
        )
    }
}

impl std::error::Error for ImportError {}

/// Why an entry was left out of the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipWhy {
    Refused(RefusedWhy),
    /// A link whose target is not under a root the owner approved.
    OutsideRoots,
    /// Another selected item has the same name in the source.
    Duplicate,
}

impl SkipWhy {
    pub fn describe(&self) -> &'static str {
        match self {
            SkipWhy::Refused(why) => why.describe(),
            SkipWhy::OutsideRoots => "a link that leaves the approved folders",
            SkipWhy::Duplicate => "the same name as another selected item",
        }
    }
}

/// An entry shown by name and never opened or copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub item: String,
    pub why: SkipWhy,
}

impl From<RefusedItem> for Skipped {
    fn from(item: RefusedItem) -> Self {
        Skipped {
            item: item.item,
            why: SkipWhy::Refused(item.why),
        }
    }
}

/// Whether the detection of 1.3 found a Rulesync source behind `home`. Such a home is read in
/// place through the snapshot (1.6) and is not offered for import.
///
/// Three things make a hint. First, a source that names the client's target writes that client's
/// plain home, so the plain home is hinted before any generated file exists: in global mode
/// (which a source without `global: false` may be run in), or in project mode with an output root
/// that resolves to the parent of the plain home. Second, a link of `home` that resolves into
/// such a plain home: a profile of another manager reading the same files. Third, the detector's
/// evidence on a target of the home: a line naming "Rulesync source", the Rulesync fence line in a
/// root rules file, or the hooks lock file beside a hooks file. The tests derive these lines from
/// the real detector, so a change of its wording fails them.
pub fn has_rulesync_hint(
    fs: &dyn HomeFs,
    detection: &Detection,
    home: &Path,
    client: Client,
    user_home: &Path,
) -> bool {
    let resolve = |path: &Path| fs.canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let resolved = resolve(home);
    let evidence = detection
        .homes
        .iter()
        .filter(|report| report.home == home || resolve(&report.home) == resolved)
        .flat_map(|report| &report.targets)
        .flat_map(|target| &target.evidence)
        .any(|line| {
            line.starts_with("Rulesync source ")
                || line.contains("holds the Rulesync fence line")
                || line.starts_with(HOOKS_LOCK)
        });
    if evidence {
        return true;
    }
    let plain = resolve(&user_home.join(client.plain_home()));
    // In project mode a source writes below its output roots, so a root that resolves to the
    // parent of the plain home (the user's home) lands the client's folders in it.
    let plain_parent = user_home.join(client.plain_home()).parent().map(resolve);
    let named = detection.sources.iter().any(|source| {
        source.targets.contains(&client)
            && (source.global != Some(false)
                || (client != Client::OpenCode2
                    && source.output_roots_by_target.iter().any(|(target, root)| {
                        target.is_none_or(|target| target == client)
                            && plain_parent
                                .as_deref()
                                .is_some_and(|parent| resolve(root) == parent)
                    })))
    });
    if !named {
        return false;
    }
    let linked: &[&str] = if client == Client::OpenCode2 {
        &[
            "config/opencode",
            "config/opencode/AGENTS.md",
            "config/opencode/memories",
            "config/opencode/skills",
        ]
    } else {
        &LINKED
    };
    resolved == plain
        || linked.iter().any(|name| {
            let path = home.join(name);
            fs.metadata(&path)
                .is_ok_and(|meta| meta.kind == EntryKind::Link)
                && resolve(&path).starts_with(&plain)
        })
}

/// The entries of a home that another manager's profile links into the plain home.
const LINKED: [&str; 6] = [
    "CLAUDE.md",
    "AGENTS.md",
    "rules",
    "skills",
    "settings.json",
    "config.toml",
];

/// The clients whose homes can be imported (section 5, "Scope").
pub(crate) fn importable(client: Client) -> bool {
    matches!(client, Client::ClaudeCode | Client::Codex)
}
