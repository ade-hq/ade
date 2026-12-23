//! Which checkout a folder belongs to, read from its `.git` without starting Git.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::accounts::billing_route::project_ancestors;

/// The main checkout of the repository around `cwd`, also from one of its linked worktrees. `None`
/// outside a repository and for one that has no main checkout.
pub(super) fn main_checkout(cwd: &Path) -> Option<PathBuf> {
    let root = project_ancestors(cwd).last()?;
    let marker = root.join(".git");
    if marker.is_dir() {
        return Some(root.into());
    }
    // A linked worktree and a submodule name their Git folder here; only the worktree's leads on to
    // a shared one.
    let named = fs::read_to_string(&marker).ok()?;
    let own = root.join(named.strip_prefix("gitdir:")?.trim());
    let Ok(shared) = fs::read_to_string(own.join("commondir")) else {
        return Some(root.into());
    };
    let shared = own.join(shared.trim()).canonicalize().ok()?;
    (shared.file_name()? == ".git").then(|| shared.parent().map(Path::to_path_buf))?
}
