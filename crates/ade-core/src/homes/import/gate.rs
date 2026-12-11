//! The check before every read (section 5): the path as listed and its resolved target must both
//! be on the allowlist and the target must lie under a root the owner approved; neither may be a
//! credential, token or state file. The credential rules are the guard's, the same ones the
//! snapshot and adoption use.

use std::path::{Path, PathBuf};

use super::{Code, ImportError, SkipWhy};
use crate::homes::{
    HomeFs,
    fs::EntryKind,
    guard::{Guard, Rule, refused_name},
    source::RefusedWhy,
};

/// What an entry must be, and where it must lie in a client's layout. Both the listed path and
/// the resolved target are held to it, so approving a root lets a link resolve there; it does not
/// make every matching name or folder of that root eligible.
#[derive(Debug, Clone, Copy)]
pub(super) enum Want {
    /// A regular file with this name directly in an approved root (`settings.json`, `CLAUDE.md`,
    /// `config.toml`, `.claude.json`, `.mcp.json`).
    RootFile(&'static str),
    /// A regular Markdown file directly in `<approved root>/rules`.
    Rule,
    /// The folder `<approved root>/<name>` (`rules`, `skills`).
    Folder(&'static str),
    /// A folder directly in `<approved root>/skills`, whatever it holds.
    SkillFolder,
    /// A `SkillFolder` that holds a regular `SKILL.md`.
    Skill,
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

impl Want {
    fn fits_name(self, name: &str) -> bool {
        match self {
            Want::RootFile(expected) => name == expected,
            Want::Rule => name.ends_with(".md") && name.len() > ".md".len(),
            Want::Folder(expected) => name == expected,
            Want::SkillFolder | Want::Skill => true,
        }
    }

    fn kind(self) -> EntryKind {
        match self {
            Want::RootFile(_) | Want::Rule => EntryKind::File,
            Want::Folder(_) | Want::SkillFolder | Want::Skill => EntryKind::Dir,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    Credential(Rule),
    /// The listed or resolved name is not one the allowlist names.
    NotAllowlisted,
    /// The target is not under an approved root.
    Outside,
    /// The path does not resolve.
    Unresolved,
}

impl Refusal {
    pub(super) fn code(self) -> Code {
        match self {
            Refusal::Credential(_) => Code::Credential,
            Refusal::NotAllowlisted => Code::NotAllowlisted,
            Refusal::Outside => Code::OutsideRoots,
            Refusal::Unresolved => Code::Unreadable,
        }
    }

    pub(super) fn skip_why(self) -> SkipWhy {
        match self {
            Refusal::Credential(rule) => SkipWhy::Refused(RefusedWhy::Credential(rule)),
            Refusal::NotAllowlisted => SkipWhy::Refused(RefusedWhy::OutsideSource),
            Refusal::Outside => SkipWhy::OutsideRoots,
            Refusal::Unresolved => SkipWhy::Refused(RefusedWhy::Invalid),
        }
    }

    pub(super) fn error(self, file: impl Into<String>) -> ImportError {
        ImportError::new(self.code(), file)
    }
}

pub(super) struct Gate<'a> {
    fs: &'a dyn HomeFs,
    /// The approved roots, resolved.
    roots: Vec<PathBuf>,
}

impl<'a> Gate<'a> {
    pub(super) fn new<'p>(fs: &'a dyn HomeFs, roots: impl IntoIterator<Item = &'p Path>) -> Self {
        let roots = roots
            .into_iter()
            .map(|root| fs.canonicalize(root).unwrap_or_else(|_| root.to_owned()))
            .collect();
        Gate { fs, roots }
    }

    /// The resolved path when `listed` may be opened as `want`. Resolving opens nothing. The
    /// caller opens the path returned, the one that was checked.
    pub(super) fn admit(&self, listed: &Path, want: Want) -> Result<PathBuf, Refusal> {
        let listed_name = file_name(listed).ok_or(Refusal::NotAllowlisted)?;
        if let Some(rule) = refused_name(listed_name) {
            return Err(Refusal::Credential(rule));
        }
        if !want.fits_name(listed_name) {
            return Err(Refusal::NotAllowlisted);
        }
        let resolved = self
            .fs
            .canonicalize(listed)
            .map_err(|_| Refusal::Unresolved)?;
        // The guard names the credential rules; the roots are checked here, against the owner's
        // list, so a target outside them is told from a credential.
        let anchor = resolved.ancestors().last().unwrap_or(&resolved).to_owned();
        Guard::new(self.fs, &anchor)
            .admit(listed)
            .map_err(Refusal::Credential)?;
        // The roots come first, so a link that leaves them is told from one whose target has the
        // wrong name or place.
        if !self.roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(Refusal::Outside);
        }
        let resolved_name = file_name(&resolved).ok_or(Refusal::NotAllowlisted)?;
        if !want.fits_name(resolved_name) {
            return Err(Refusal::NotAllowlisted);
        }
        let parent = resolved.parent().ok_or(Refusal::NotAllowlisted)?;
        // Compared as resolved paths, never by a folder's basename: the parent must be exactly
        // `<approved root>/rules` or `<approved root>/skills`.
        let placed = match want {
            Want::RootFile(_) => self.roots.iter().any(|root| root == parent),
            Want::Rule => self.roots.iter().any(|root| parent == root.join("rules")),
            Want::SkillFolder | Want::Skill => {
                self.roots.iter().any(|root| parent == root.join("skills"))
            }
            Want::Folder(folder) => self.roots.iter().any(|root| resolved == root.join(folder)),
        };
        if !placed {
            return Err(Refusal::NotAllowlisted);
        }
        // The kind of the target itself: an allowlisted name can still be a folder, a device or a
        // socket.
        let meta = self
            .fs
            .metadata(&resolved)
            .map_err(|_| Refusal::Unresolved)?;
        if meta.kind != want.kind() {
            return Err(Refusal::NotAllowlisted);
        }
        if matches!(want, Want::Skill)
            && self
                .fs
                .metadata(&resolved.join("SKILL.md"))
                .map(|meta| meta.kind)
                .ok()
                != Some(EntryKind::File)
        {
            return Err(Refusal::NotAllowlisted);
        }
        Ok(resolved)
    }
}
