use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;

use ade_platform::{CanonicalPath, ExitStatus, FileId, Paths, PlatformError};
use serde_json::json;

use crate::git::{self, GitContext, GitOutput, GitRunner, RegistrationProbe};
use crate::wire::common::Error;

use super::{error, invalid};

#[derive(PartialEq, Eq)]
pub(super) struct Repository {
    pub canonical_path: CanonicalPath,
    pub file_id: FileId,
    pub common_dir: CanonicalPath,
    pub common_dir_file_id: FileId,
}

impl Repository {
    pub fn discover(
        context: &GitContext<'_>,
        paths: &dyn Paths,
        display: &str,
    ) -> Result<Self, Error> {
        let path = Path::new(display);
        let canonical_path = paths
            .canonicalize(path)
            .map_err(|cause| path_error(cause, path))?;
        let cwd = canonical_path.as_path();
        let file_id = paths.file_id(cwd).map_err(|cause| path_error(cause, cwd))?;
        if !cwd.is_dir() {
            return Err(path_not_found(cwd));
        }
        let root = context.projects_root;
        let sibling_path = root.as_path().join(".worktrees");
        let siblings = paths
            .canonicalize(&sibling_path)
            .map_err(|cause| path_error(cause, &sibling_path))?;
        if !paths.is_within(root, &canonical_path) || paths.is_within(&siblings, &canonical_path) {
            return Err(error(
                "path_outside_root",
                "Choose a project inside the projects root and outside its worktrees folder",
                json!({"root": root.as_str()}),
            ));
        }
        let common_dir = match git::probe_registration(context.runner, cwd)? {
            RegistrationProbe::NoRepository => return Err(not_a_repository("no_git")),
            RegistrationProbe::Bare => return Err(not_a_repository("bare")),
            RegistrationProbe::LinkedWorktree { toplevel } => {
                return Err(not_main_worktree(&toplevel));
            }
            RegistrationProbe::Ok {
                toplevel,
                git_dir,
                common_dir,
            } => {
                if toplevel != canonical_path || git_dir != common_dir {
                    return Err(not_main_worktree(&toplevel));
                }
                common_dir
            }
        };
        let common_dir_file_id = paths
            .file_id(common_dir.as_path())
            .map_err(|cause| path_error(cause, common_dir.as_path()))?;
        Ok(Self {
            canonical_path,
            file_id,
            common_dir,
            common_dir_file_id,
        })
    }

    /// Recheck the candidate inside the common-directory turn. Git's
    /// committed-project verifier can write state during reconciliation.
    pub fn recheck(
        &self,
        context: &GitContext<'_>,
        paths: &dyn Paths,
        display: &str,
    ) -> Result<(), Error> {
        let current = Self::discover(context, paths, display)?;
        if self != &current {
            return Err(error(
                "repository_identity_mismatch",
                "Repository identity changed during registration",
                json!({"expected": self.identity_details(), "actual": current.identity_details()}),
            ));
        }
        Ok(())
    }

    fn identity_details(&self) -> serde_json::Value {
        json!({
            "path": self.canonical_path.as_str(),
            "file_id": self.file_id.as_str(),
            "common_dir": self.common_dir.as_str(),
            "common_dir_file_id": self.common_dir_file_id.as_str(),
        })
    }
}

pub(super) fn default_branch(runner: &GitRunner, cwd: &Path) -> Result<Option<String>, Error> {
    if let Some(target) = symbolic_ref(runner, cwd, "refs/remotes/origin/HEAD")? {
        let name = target
            .strip_prefix("refs/remotes/origin/")
            .unwrap_or(&target);
        return Ok(Some(name.to_owned()));
    }
    let output = read(
        runner,
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads/main",
            "refs/heads/master",
        ],
    )?;
    let output = checked_stdout(&output)?;
    let mut conventional = output
        .lines()
        .filter(|name| matches!(*name, "refs/heads/main" | "refs/heads/master"));
    if let Some(name) = conventional
        .next()
        .filter(|_| conventional.next().is_none())
    {
        return Ok(Some(name["refs/heads/".len()..].to_owned()));
    }
    Ok(symbolic_ref(runner, cwd, "HEAD")?
        .and_then(|target| target.strip_prefix("refs/heads/").map(str::to_owned)))
}

pub(super) fn symbolic_ref(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
) -> Result<Option<String>, Error> {
    let output = read(runner, cwd, &["symbolic-ref", "--quiet", name])?;
    match exit_code(&output.status) {
        0 => stdout(&output).map(|value| Some(value.to_owned())),
        1 => Ok(None),
        _ => Err(git_failed(&output)),
    }
}

pub(super) fn read(runner: &GitRunner, cwd: &Path, arguments: &[&str]) -> Result<GitOutput, Error> {
    let arguments: Vec<_> = arguments.iter().map(OsString::from).collect();
    git::run_git_read(runner, cwd, &arguments)
}

pub(super) fn checked_stdout(output: &GitOutput) -> Result<&str, Error> {
    if exit_code(&output.status) != 0 {
        return Err(git_failed(output));
    }
    stdout(output)
}

pub(super) fn stdout(output: &GitOutput) -> Result<&str, Error> {
    let text = std::str::from_utf8(&output.stdout).map_err(|_| {
        error(
            "path_unsupported",
            "Git returned a non-UTF-8 value",
            json!({"reason": "non_utf8"}),
        )
    })?;
    Ok(text.strip_suffix('\n').unwrap_or(text))
}

pub(super) fn exit_code(status: &ExitStatus) -> i64 {
    match *status {
        ExitStatus::UnixCode { code } => i64::from(code),
        ExitStatus::WindowsCode { code } => i64::from(code),
        ExitStatus::UnixSignal { signal, .. } => -i64::from(signal),
        ExitStatus::Unknown => -1,
    }
}

pub(super) fn git_failed(output: &GitOutput) -> Error {
    error(
        "git_failed",
        "Git could not inspect the repository",
        json!({"exit_code": exit_code(&output.status), "stderr_tail": output.stderr_tail}),
    )
}

pub(super) fn not_a_repository(reason: &str) -> Error {
    error(
        "not_a_repository",
        "Choose a non-bare Git repository",
        json!({"reason": reason}),
    )
}

pub(super) fn not_main_worktree(toplevel: &CanonicalPath) -> Error {
    error(
        "not_main_worktree",
        "Choose the repository's main worktree",
        json!({"toplevel": toplevel.as_str()}),
    )
}

pub(super) fn path_not_found(path: &Path) -> Error {
    error(
        "path_not_found",
        "The project directory does not exist",
        json!({"path": path}),
    )
}

pub(super) fn path_error(cause: PlatformError, path: &Path) -> Error {
    match cause {
        PlatformError::UnsupportedPath { reason } => {
            if let Some(reason) = reason.wire_reason() {
                error(
                    "path_unsupported",
                    "This path is unsupported",
                    json!({"reason": reason}),
                )
            } else {
                invalid("/path", "not_absolute")
            }
        }
        PlatformError::PathTooLong { len, max } => error(
            "path_too_long",
            "The project path is too long",
            json!({"len": len, "max": max}),
        ),
        PlatformError::NotFound { .. } => path_not_found(path),
        PlatformError::Io { ref source, .. } if source.kind() == ErrorKind::NotFound => {
            path_not_found(path)
        }
        PlatformError::Unsupported { what } => error(
            "unsupported",
            "Project path lookup is unsupported on this platform",
            json!({"what": what}),
        ),
        _ => error(
            "os_error",
            "Could not inspect the project path",
            json!({"op": "project.register", "platform_code": cause.code()}),
        ),
    }
}
