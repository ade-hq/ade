//! The first-run hint's read-only scan: Git repositories directly under the projects folder
//! (`<root>/<name>`, never `<root>/.worktrees`). It reads directory entries and nothing else.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

/// The hint lists at most this many folders.
const LIMIT: usize = 200;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Repository {
    pub name: String,
    pub path: String,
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

#[derive(Debug, Serialize)]
pub struct ScanError {
    code: &'static str,
    detail: String,
}

#[tauri::command]
pub async fn list_repositories(root: String) -> Result<Vec<Repository>, ScanError> {
    let root = Path::new(&root).to_path_buf();
    if !root.is_absolute() {
        return Err(ScanError {
            code: "invalid_request",
            detail: "the projects folder must be an absolute path".into(),
        });
    }
    tauri::async_runtime::spawn_blocking(move || scan(&root))
        .await
        .map_err(|error| ScanError {
            code: "scan_failed",
            detail: error.to_string(),
        })?
        .map_err(|error| ScanError {
            code: "scan_failed",
            detail: error.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ade-desktop-scan-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_main_worktrees_directly_under_the_root() {
        let root = scratch("main");
        for repository in ["beta", "alpha"] {
            fs::create_dir_all(root.join(repository).join(".git")).unwrap();
        }
        fs::create_dir_all(root.join(".worktrees/alpha/task/sub")).unwrap();
        fs::write(root.join(".worktrees/alpha/task/.git"), "gitdir: x").unwrap();
        fs::create_dir_all(root.join("linked")).unwrap();
        fs::write(root.join("linked/.git"), "gitdir: x").unwrap();
        fs::create_dir_all(root.join("plain")).unwrap();
        fs::create_dir_all(root.join("deep/inner/.git")).unwrap();
        fs::write(root.join("file"), "").unwrap();

        let names: Vec<String> = scan(&root)
            .unwrap()
            .into_iter()
            .map(|repository| repository.name)
            .collect();
        assert_eq!(names, ["alpha", "beta"]);
        let first = &scan(&root).unwrap()[0];
        assert_eq!(first.path, root.join("alpha").to_str().unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_root_is_an_error() {
        let root = scratch("missing").join("absent");
        assert!(scan(&root).is_err());
    }
}
