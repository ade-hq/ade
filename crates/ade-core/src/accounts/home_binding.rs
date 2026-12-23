//! Verify the registered directory before using account-scoped state.

use std::{fs, io::ErrorKind, path::Path};

use ade_platform::{CanonicalPath, FileId, Paths, PlatformError};

use super::{Result, unusable};
use crate::{
    store::AccountRecord,
    supervisor::Service,
    wire::accounts::{
        AccountClient, HomeLocation, ModelCatalog, ModelCatalogError, ModelCatalogStatus,
        ModelOptionsResult, ResolveArgs, SignInState,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HomeBindingError {
    Retired,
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

impl From<HomeBindingError> for ModelCatalogError {
    fn from(cause: HomeBindingError) -> Self {
        match cause {
            HomeBindingError::Retired => Self::AuthRequired,
            HomeBindingError::Replaced => Self::ProfileChanged,
            HomeBindingError::Missing => Self::ProfileMissing,
            HomeBindingError::NotDirectory => Self::ProfileNotDirectory,
            HomeBindingError::Unreadable => Self::ProfileUnreadable,
        }
    }
}

pub(super) fn inspect(
    paths: &dyn Paths,
    path: &Path,
) -> std::result::Result<(CanonicalPath, FileId), HomeBindingError> {
    let metadata = fs::metadata(path).map_err(|cause| HomeBindingError::from(cause.kind()))?;
    if !metadata.is_dir() {
        return Err(HomeBindingError::NotDirectory);
    }
    let canonical = paths.canonicalize(path)?;
    let file_id = paths.file_id(canonical.as_path())?;
    // A stat can succeed on a directory whose contents cannot be read.
    drop(fs::read_dir(canonical.as_path()).map_err(|cause| HomeBindingError::from(cause.kind()))?);
    if paths.canonicalize(path)? != canonical || paths.file_id(path)? != file_id {
        return Err(HomeBindingError::Unreadable);
    }
    Ok((canonical, file_id))
}

pub(super) fn check(
    paths: &dyn Paths,
    row: &AccountRecord,
) -> std::result::Result<(), HomeBindingError> {
    if row.profile_retired {
        return Err(HomeBindingError::Retired);
    }
    let (canonical, file_id) = inspect(paths, Path::new(&row.account.home.path))?;
    if canonical != row.canonical || file_id != row.file_id {
        return Err(HomeBindingError::Replaced);
    }
    if row.account.client == AccountClient::Codex
        && row.account.home.location == HomeLocation::ClientDefault
        && inspect(paths, &paths.home().join(row.account.client.plain_home()))?
            != (canonical, file_id)
    {
        return Err(HomeBindingError::Replaced);
    }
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

    pub(crate) fn require_account_home(&self, row: &AccountRecord) -> Result<()> {
        self.check_account_home(row)
            .map_err(|_| unusable(&row.account.id, "home_missing"))
    }

    pub(crate) fn model_catalog_with_profile_status(
        &self,
        negotiated: bool,
        selection: &ResolveArgs,
        catalogue: impl FnOnce() -> Result<ModelOptionsResult>,
    ) -> Result<ModelOptionsResult> {
        if !negotiated {
            return catalogue();
        }

        let selected = self.model_catalog_account(selection)?;
        let mut result = catalogue()?;
        let Some(catalog) = &mut result.catalog else {
            return Ok(result);
        };
        let Some(reply_id) = &catalog.account_id else {
            return Ok(result);
        };

        let selected = selected.filter(|row| row.account.id == *reply_id);
        let binding_issue = selected.as_ref().and_then(|row| {
            if matches!(
                row.account.sign_in.state,
                SignInState::SignedOut | SignInState::Expired
            ) {
                return None;
            }
            self.check_account_home(row).err()
        });
        // Re-resolve after the read or refresh and the filesystem check. The store guard
        // from either selection must be released before querying the catalogue.
        let current = self.model_catalog_account(selection)?;
        let same_scope = selected
            .as_ref()
            .zip(current.as_ref())
            .is_some_and(|(before, after)| same_catalogue_binding(before, after));
        if same_scope && binding_issue.is_none() {
            return Ok(result);
        }

        let error = ModelCatalogError::AuthRequired;
        let (account_id, account_kind, error) = if same_scope {
            let error = match catalog.error.unwrap_or(error) {
                ModelCatalogError::AuthRequired => binding_issue.map_or(error, Into::into),
                other => other,
            };
            (catalog.account_id.take(), catalog.account_kind, error)
        } else {
            (None, None, error)
        };
        *catalog = ModelCatalog {
            account_id,
            account_kind,
            source: None,
            fetched_at: None,
            stale_at: None,
            published_on: None,
            refreshable: false,
            status: ModelCatalogStatus::Unavailable,
            error: Some(error),
        };
        result.default_model = None;
        result.models.clear();
        result.refresh_throttled = None;
        result.codex_hooks_question = None;
        Ok(result)
    }
}

fn same_catalogue_binding(before: &AccountRecord, after: &AccountRecord) -> bool {
    let before_sign_in = &before.account.sign_in;
    let after_sign_in = &after.account.sign_in;
    before.account.id == after.account.id
        && before.profile_retired == after.profile_retired
        && before.account.kind == after.account.kind
        && before.canonical == after.canonical
        && before.file_id == after.file_id
        && before_sign_in.state == after_sign_in.state
        && before_sign_in.method == after_sign_in.method
        && before_sign_in.identity == after_sign_in.identity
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
