//! The desktop command for the first-run repository scan.

use std::path::Path;

use ade_platform::project_folders::{Repository, scan_configured};
use serde::Serialize;

use crate::bridge::Bridge;

#[derive(Debug, Serialize)]
pub struct ScanError {
    code: &'static str,
    detail: String,
}

#[tauri::command]
pub async fn list_repositories(
    root: String,
    bridge: tauri::State<'_, Bridge>,
) -> Result<Vec<Repository>, ScanError> {
    let root = Path::new(&root).to_path_buf();
    if !root.is_absolute() {
        return Err(ScanError {
            code: "invalid_request",
            detail: "the projects folder must be an absolute path".into(),
        });
    }
    let platform = bridge.platform().map_err(|_| ScanError {
        code: "scan_failed",
        detail: "could not resolve the default projects folder".into(),
    })?;
    tauri::async_runtime::spawn_blocking(move || scan_configured(&root, platform.paths.as_ref()))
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
    use ade_platform::project_folders::scan;
    use std::fs;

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
