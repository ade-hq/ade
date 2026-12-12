//! Read-only discovery of Git repositories directly under the projects folder.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

use crate::Paths;

/// The hint lists at most this many folders.
const LIMIT: usize = 200;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Repository {
    pub name: String,
    pub path: String,
}

/// A missing default folder is an empty scan. Creating the first project will create the folder.
pub fn scan_configured(root: &Path, paths: &dyn Paths) -> io::Result<Vec<Repository>> {
    match scan(root) {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && paths
                    .canonicalize(&paths.projects_root_default())
                    .is_ok_and(|default| default.as_path() == root) =>
        {
            Ok(Vec::new())
        }
        result => result,
    }
}

/// Folders under `root` whose `.git` is a directory: main worktrees. A `.git` file marks a linked
/// worktree or a submodule, which the owner does not register. Hidden folders and names that are
/// not UTF-8 are skipped.
pub fn scan(root: &Path) -> io::Result<Vec<Repository>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let is_repository = fs::metadata(&path).is_ok_and(|meta| meta.is_dir())
            && fs::symlink_metadata(path.join(".git")).is_ok_and(|meta| meta.is_dir());
        if !is_repository {
            continue;
        }
        let Some(path) = path.to_str().map(str::to_owned) else {
            continue;
        };
        found.push(Repository { name, path });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.truncate(LIMIT);
    Ok(found)
}
