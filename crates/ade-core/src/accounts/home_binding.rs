//! Verify the registered directory before using account-scoped state.

use std::{fs, io::ErrorKind};

use ade_platform::{Paths, PlatformError};

use super::{Result, unusable};
use crate::{store::AccountRecord, supervisor::Service};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HomeBindingError {
    Replaced,
    Missing,
    NotDirectory,
    Unreadable,
}

impl From<ErrorKind> for HomeBindingError {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::NotFound => Self::Missing,
            ErrorKind::NotADirectory => Self::NotDirectory,
            _ => Self::Unreadable,
        }
    }
}

impl From<PlatformError> for HomeBindingError {
    fn from(cause: PlatformError) -> Self {
        match cause {
            PlatformError::NotFound { .. } => Self::Missing,
            PlatformError::Io { source, .. } => source.kind().into(),
            _ => Self::Unreadable,
        }
    }
}

pub(super) fn check(
    paths: &dyn Paths,
    row: &AccountRecord,
) -> std::result::Result<(), HomeBindingError> {
    let path = row.canonical.as_path();
    let metadata = fs::metadata(path).map_err(|cause| HomeBindingError::from(cause.kind()))?;
    if !metadata.is_dir() {
        return Err(HomeBindingError::NotDirectory);
    }
    if paths.canonicalize(path)? != row.canonical || paths.file_id(path)? != row.file_id {
        return Err(HomeBindingError::Replaced);
    }
    // A stat can succeed on a directory whose contents cannot be read.
    drop(fs::read_dir(path).map_err(|cause| HomeBindingError::from(cause.kind()))?);
    Ok(())
}

impl Service {
    pub(super) fn check_account_home(
        &self,
        row: &AccountRecord,
    ) -> std::result::Result<(), HomeBindingError> {
        check(self.platform.paths.as_ref(), row).inspect_err(|_| {
            self.accounts.model_catalogs.unbind_home(row);
        })
    }

    pub(super) fn require_account_home(&self, row: &AccountRecord) -> Result<()> {
        self.check_account_home(row)
            .map_err(|_| unusable(&row.account.id, "home_missing"))
    }
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{FakeConfig, platform};
    use serde_json::json;

    use super::*;
    use crate::{
        accounts::{Home, new_account},
        wire::accounts::{AccountClient, AccountKind, HomeLocation},
    };

    #[test]
    fn check_distinguishes_directory_replacement_from_absence_and_non_directory() {
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(temp.path())).unwrap();
        let paths = platform.paths.as_ref();
        let home = temp.path().join("registered");
        fs::create_dir(&home).unwrap();
        let mut row = new_account(
            AccountClient::Codex,
            "Synthetic account".into(),
            AccountKind::Subscription,
            Home {
                path: home.to_str().unwrap().into(),
                canonical: paths.canonicalize(&home).unwrap(),
                file_id: paths.file_id(&home).unwrap(),
                location: HomeLocation::Elsewhere,
            },
            0,
        );
        assert_eq!(check(paths, &row), Ok(()));
        row.file_id = serde_json::from_value(json!("previous-directory-id")).unwrap();
        assert_eq!(check(paths, &row), Err(HomeBindingError::Replaced));
        fs::remove_dir(&home).unwrap();
        assert_eq!(check(paths, &row), Err(HomeBindingError::Missing));
        fs::write(&home, b"regular file").unwrap();
        assert_eq!(check(paths, &row), Err(HomeBindingError::NotDirectory));
    }

    #[test]
    fn permission_errors_are_unreadable() {
        let error = PlatformError::Io {
            op: "read a file id",
            source: std::io::Error::from(ErrorKind::PermissionDenied),
        };
        assert_eq!(HomeBindingError::from(error), HomeBindingError::Unreadable);
    }
}
