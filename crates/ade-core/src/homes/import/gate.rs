//! The check before every read (section 5): the path as listed and its resolved target must both
//! be on the allowlist and the target must lie under a root the owner approved; neither may be a
//! credential, token or state file. The credential rules are the guard's, the same ones the
//! snapshot and adoption use.

use std::path::{Path, PathBuf};

use super::{Code, ImportError, SkipWhy};
use crate::homes::{
    HomeFs,
    guard::{Guard, Rule, refused_name},
    source::RefusedWhy,
};

/// What the listed name and the resolved name must look like.
#[derive(Debug, Clone, Copy)]
pub(super) enum Name {
    /// One fixed file name, such as `settings.json`.
    Exact(&'static str),
    /// A Markdown file.
    Markdown,
    /// A folder, or a name the allowlist leaves open (a skill folder). The credential rules still
    /// apply.
    Any,
}

impl Name {
    fn fits(self, name: &str) -> bool {
        match self {
            Name::Exact(expected) => name == expected,
            Name::Markdown => name.ends_with(".md") && name.len() > ".md".len(),
            Name::Any => true,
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

    /// The resolved path when `listed` may be opened as `name`. Resolving opens nothing. The
    /// caller opens the path returned, the one that was checked.
    pub(super) fn admit(&self, listed: &Path, name: Name) -> Result<PathBuf, Refusal> {
        let listed_name = listed
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Refusal::NotAllowlisted)?;
        if let Some(rule) = refused_name(listed_name) {
            return Err(Refusal::Credential(rule));
        }
        if !name.fits(listed_name) {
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
        // wrong name.
        if !self.roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(Refusal::Outside);
        }
        let resolved_name = resolved
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Refusal::NotAllowlisted)?;
        if !name.fits(resolved_name) {
            return Err(Refusal::NotAllowlisted);
        }
        Ok(resolved)
    }
}
