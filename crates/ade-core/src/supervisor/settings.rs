use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use ade_platform::{CanonicalPath, PlatformError, project_folders};
use serde_json::json;
use uuid::Uuid;

use super::{Config, Service};
use crate::{
    ipc::{error, internal},
    lan::records::write_private,
    wire::{
        common::{Error, ErrorCode},
        events::SubscriptionData,
        session::SetProjectsRootResult,
    },
};

type RootError = Error<ErrorCode>;
const OP: &str = "core.set_projects_root";

impl Service {
    pub(super) fn prepare_default_projects_root(&self) {
        let paths = &self.platform.paths;
        let default = paths.projects_root_default();
        if !paths
            .canonicalize(&default)
            .is_ok_and(|root| root == self.projects_root())
        {
            return;
        }

        // The Projects screen can still open Settings if the default cannot be created.
        if project_folders::create_default(&default).is_err() {
            self.trace("projects_root.create_failed");
        }
    }

    pub(crate) fn set_projects_root(&self, path: &str) -> Result<SetProjectsRootResult, RootError> {
        let _change = self.projects_root_change.lock().map_err(|_| internal())?;
        let path = normalize_projects_root(path, self.platform.paths.home());
        let root = self.validate_projects_root(&path)?;
        if root != self.projects_root() {
            self.save_projects_root(&root)?;
            let mut state = self.state.lock().map_err(|_| internal())?;
            state.projects_root = Some(root.clone());
            self.hub
                .publish(SubscriptionData::CoreUpdated(state.clone()), None);
        }
        Ok(SetProjectsRootResult {
            projects_root: root.to_string(),
        })
    }

    fn validate_projects_root(&self, path: &Path) -> Result<CanonicalPath, RootError> {
        let paths = self.platform.paths.as_ref();
        if !path.is_absolute() {
            return Err(error(
                ErrorCode::InvalidArgument,
                "The projects folder needs an absolute path",
                false,
                json!({"pointer": "/path", "reason": "not_absolute"}),
            ));
        }
        let root = paths
            .canonicalize(path)
            .map_err(|cause| path_error(cause, path))?;
        let directory = root.as_path();
        match fs::metadata(directory) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(missing(path)),
            Err(cause) => return Err(folder_error(cause.kind(), path)),
        }
        let store = self.store_handle().ok_or_else(internal)?;
        let projects = store
            .lock()
            .map_err(|_| internal())?
            .projects(false)
            .map_err(|_| internal())?;
        if let Some(project) = projects
            .iter()
            .find(|project| paths.is_within(&project.canonical_path, &root))
        {
            return Err(inside_project(project.canonical_path.as_path()));
        }
        for ancestor in directory.ancestors() {
            match fs::symlink_metadata(ancestor.join(".git")) {
                Ok(_) => return Err(inside_project(ancestor)),
                Err(cause) if cause.kind() == ErrorKind::NotFound => {}
                Err(cause) => return Err(folder_error(cause.kind(), path)),
            }
        }
        // Try the same create and unlink permissions a scan and later worktree setup need.
        fs::read_dir(directory).map_err(|cause| folder_error(cause.kind(), path))?;
        let probe = directory.join(format!(".ade-write-{}", Uuid::now_v7()));
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&probe)
            .map_err(|cause| folder_error(cause.kind(), path))?;
        drop(file);
        fs::remove_file(probe).map_err(|cause| folder_error(cause.kind(), path))?;
        Ok(root)
    }

    fn save_projects_root(&self, root: &CanonicalPath) -> Result<(), RootError> {
        let paths = self.platform.paths.as_ref();
        let path = paths.dirs().config.join("config.toml");
        let save_error = || {
            error(
                ErrorCode::OsError,
                "Could not save the projects folder",
                false,
                json!({"op": OP, "platform_code": "config_write"}),
            )
        };
        let mut file = Config::read_file(&path).map_err(|_| save_error())?;
        file.insert("projects_root".into(), root.to_string().into());
        Config::read_table(&self.platform, &file, |_| super::StartError::internal())
            .map_err(|_| save_error())?;
        let body = toml::to_string(&file).map_err(|_| save_error())?;
        // The directory flush can fail after the rename. Follow the visible
        // config in that case, so a restart and this process agree.
        if write_private(paths, &path, body.as_bytes()).is_err()
            && !fs::read_to_string(&path).is_ok_and(|written| written == body)
        {
            return Err(save_error());
        }
        Ok(())
    }
}

fn normalize_projects_root(path: &str, home: &Path) -> PathBuf {
    let path = Path::new(path.trim());
    match path.strip_prefix("~") {
        Ok(relative) => home.join(relative),
        Err(_) => path.to_path_buf(),
    }
}

fn missing(path: &Path) -> RootError {
    error(
        ErrorCode::PathNotFound,
        "The projects folder does not exist",
        false,
        json!({"path": path}),
    )
}

fn folder_error(kind: ErrorKind, path: &Path) -> RootError {
    if matches!(kind, ErrorKind::NotFound | ErrorKind::NotADirectory) {
        return missing(path);
    }
    error(
        ErrorCode::ProjectsRootNotWritable,
        "The projects folder could not be read and written",
        false,
        json!({"path": path}),
    )
}

fn inside_project(path: &Path) -> RootError {
    error(
        ErrorCode::ProjectsRootInsideProject,
        "The projects folder is inside a project",
        false,
        json!({"project_path": path}),
    )
}

fn path_error(cause: PlatformError, path: &Path) -> RootError {
    match cause {
        PlatformError::Io { source, .. } => folder_error(source.kind(), path),
        PlatformError::NotFound { .. } => missing(path),
        PlatformError::PathTooLong { len, max } => error(
            ErrorCode::PathTooLong,
            "The projects folder path is too long",
            false,
            json!({"len": len, "max": max}),
        ),
        PlatformError::UnsupportedPath { reason } if reason.wire_reason().is_some() => error(
            ErrorCode::PathUnsupported,
            "This path is unsupported",
            false,
            json!({"reason": reason.wire_reason()}),
        ),
        cause => error(
            ErrorCode::OsError,
            "Could not inspect the projects folder",
            false,
            json!({"op": OP, "platform_code": cause.code()}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_root_input_trims_and_expands_home() {
        let home = std::env::temp_dir();
        let home = home.as_path();
        let folder = home.join("example projects");
        assert_eq!(
            normalize_projects_root(&format!("\t {} \n", folder.display()), home),
            folder
        );
        assert_eq!(
            normalize_projects_root(" \t~/example projects \n", home),
            folder
        );
        assert_eq!(normalize_projects_root("~", home), home);
        assert_eq!(
            normalize_projects_root("~someone/project", home),
            Path::new("~someone/project")
        );
    }
}
