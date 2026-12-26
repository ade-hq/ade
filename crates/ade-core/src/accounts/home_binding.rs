//! Verify the registered directory before using account-scoped state.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::Path,
    sync::Mutex,
};

use ade_platform::{CanonicalPath, FileId, Paths, PlatformError};

use super::{Result, get, store_error, unusable};
use crate::{
    ipc::internal,
    store::{AccountRecord, Change, Store, StoreError},
    supervisor::{Service, now},
    wire::accounts::{
        AccountClient, AccountResult, HomeLocation, ModelCatalog, ModelCatalogError,
        ModelCatalogStatus, ModelOptionsResult, ResolveArgs, SignInState,
    },
    wire::{common::Principal, usage::UsageHomeRefusal},
};

/// What this run of the core knows about folders whose number differs from the stored one.
#[derive(Default)]
pub(super) struct Homes {
    /// Accounts whose folder was not the stored one when it was last looked at.
    noted: Mutex<HashSet<String>>,
    /// The folder an account's client was last asked about, so a folder that stays refused is
    /// asked once and not at every pass.
    asked: Mutex<HashMap<String, Asked>>,
}

struct Asked {
    folder: FileId,
    /// The person the client named there, when it is not the account's own. It is only shown: the
    /// stored sign-in stays the account's.
    other: Option<String>,
}

impl Homes {
    fn note(&self, id: &str) {
        let mut noted = self.noted.lock().expect("noted homes poisoned");
        if !noted.contains(id) {
            noted.insert(id.to_owned());
        }
    }

    pub(super) fn take_noted(&self) -> HashSet<String> {
        std::mem::take(&mut *self.noted.lock().expect("noted homes poisoned"))
    }

    /// Whether the client may be asked about this folder now; true once for each folder.
    pub(super) fn ask_once(&self, id: &str, file_id: &FileId) -> bool {
        let mut asked = self.asked.lock().expect("asked homes poisoned");
        if asked.get(id).is_some_and(|last| last.folder == *file_id) {
            return false;
        }
        let folder = file_id.clone();
        asked.insert(
            id.to_owned(),
            Asked {
                folder,
                other: None,
            },
        );
        true
    }

    fn name_other(&self, id: &str, other: String) {
        let mut asked = self.asked.lock().expect("asked homes poisoned");
        if let Some(asked) = asked.get_mut(id) {
            asked.other = Some(other);
        }
    }

    fn other(&self, id: &str, file_id: &FileId) -> Option<String> {
        let asked = self.asked.lock().expect("asked homes poisoned");
        let last = asked.get(id).filter(|last| last.folder == *file_id)?;
        last.other.clone()
    }
}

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

/// The number the registered folder has now. The same path with the same object is the same folder
/// whatever number its disk has got since (accounts.md 1.3).
fn current(
    paths: &dyn Paths,
    row: &AccountRecord,
) -> std::result::Result<FileId, HomeBindingError> {
    if row.profile_retired {
        return Err(HomeBindingError::Retired);
    }
    folder(paths, row)
}

/// `current` for a retired registration too.
fn folder(paths: &dyn Paths, row: &AccountRecord) -> std::result::Result<FileId, HomeBindingError> {
    let (canonical, file_id) = inspect(paths, Path::new(&row.account.home.path))?;
    if canonical != row.canonical || !file_id.same_object(&row.file_id) {
        return Err(HomeBindingError::Replaced);
    }
    if row.account.client == AccountClient::Codex
        && row.account.home.location == HomeLocation::ClientDefault
        && inspect(paths, &paths.home().join(row.account.client.plain_home()))?
            != (canonical, file_id.clone())
    {
        return Err(HomeBindingError::Replaced);
    }
    Ok(file_id)
}

pub(super) fn check(
    paths: &dyn Paths,
    row: &AccountRecord,
) -> std::result::Result<(), HomeBindingError> {
    current(paths, row).map(|_| ())
}

impl Service {
    pub(crate) fn plan_home_blocker(&self, row: &AccountRecord) -> Option<&'static str> {
        match self.check_account_home(row) {
            Err(HomeBindingError::Replaced) => Some("home_changed"),
            Err(HomeBindingError::Missing | HomeBindingError::NotDirectory) => Some("home_missing"),
            Ok(()) | Err(HomeBindingError::Retired | HomeBindingError::Unreadable) => None,
        }
    }

    pub(super) fn check_account_home(
        &self,
        row: &AccountRecord,
    ) -> std::result::Result<(), HomeBindingError> {
        let found = current(self.platform.paths.as_ref(), row);
        // Callers often hold the store, so the account is only noted here; `settle_homes` stores
        // the number and asks the client.
        if !matches!(&found, Err(HomeBindingError::Retired))
            && found.as_ref().ok() != Some(&row.file_id)
        {
            self.accounts.homes.note(&row.account.id);
        }
        found.map(|_| ()).inspect_err(|_| {
            self.accounts.model_catalogs.unbind_home(row);
        })
    }

    /// At the start of the core, before anything uses an account: store the numbers that a restart
    /// gave the disks, and note the folders `settle_homes` has to look at. It starts no client.
    /// Removed and retired registrations are renewed too: a removed account is found again, and a
    /// retired folder is recognised, by this number.
    pub(crate) fn renumber_homes(&self, store: &mut Store) -> std::result::Result<(), StoreError> {
        let paths = self.platform.paths.as_ref();
        let mut renewed = Vec::new();
        for mut row in store.history_accounts()? {
            let live = row.removed_at.is_none() && !row.profile_retired;
            match folder(paths, &row) {
                Ok(file_id) if file_id == row.file_id => {}
                Ok(file_id) => {
                    row.file_id = file_id;
                    if live {
                        // What waits on the account looks at it again.
                        row.touch(now());
                    }
                    renewed.push(row);
                }
                Err(_) if live => self.accounts.homes.note(&row.account.id),
                Err(_) => {}
            }
        }
        if renewed.is_empty() {
            return Ok(());
        }
        self.trace("account.home_renumbered");
        store.change_accounts(&renewed.iter().map(Change::PutAccount).collect::<Vec<_>>())
    }

    /// Settle the noted accounts: a folder whose disk alone was renumbered gets the new number, and
    /// one that was replaced is asked about once when the account has an identity to compare. A
    /// folder that is still away stays noted, so it heals when its disk is mounted.
    pub(crate) fn settle_homes(&self) {
        let Some(store) = self.store_handle() else {
            return;
        };
        for id in self.accounts.homes.take_noted() {
            let Ok(row) = get(&store.lock().expect("store poisoned"), &id) else {
                continue;
            };
            match current(self.platform.paths.as_ref(), &row) {
                // It is back as it was: the pages learn that.
                Ok(file_id) if file_id == row.file_id => {
                    self.account_view(row);
                }
                Ok(file_id) => {
                    if self.store_home_number(&store, &row, file_id).is_err() {
                        self.accounts.homes.note(&id);
                        self.trace("account.home_renumber_failed");
                    }
                }
                Err(HomeBindingError::Replaced) => self.settle_replaced_home(row),
                Err(HomeBindingError::Retired) => {}
                Err(_) => {
                    self.accounts.homes.note(&id);
                    // The pages learn that the folder went away.
                    self.account_view(row);
                }
            }
        }
    }

    fn store_home_number(
        &self,
        store: &Mutex<Store>,
        seen: &AccountRecord,
        file_id: FileId,
    ) -> Result<()> {
        let mut store = store.lock().expect("store poisoned");
        let mut row = get(&store, &seen.account.id)?;
        if row.canonical != seen.canonical || row.file_id != seen.file_id {
            return Ok(());
        }
        row.file_id = file_id;
        row.touch(now());
        store
            .change_accounts(&[Change::PutAccount(&row)])
            .map_err(store_error)?;
        self.publish_account(row, false);
        Ok(())
    }

    fn settle_replaced_home(&self, row: AccountRecord) {
        let id = row.account.id.clone();
        let Some(identity) = row.account.sign_in.identity.clone() else {
            self.account_view(row);
            return;
        };
        let Ok((canonical, file_id)) = inspect(
            self.platform.paths.as_ref(),
            Path::new(&row.account.home.path),
        ) else {
            self.accounts.homes.note(&id);
            return;
        };
        // Another path behind the same name is not a restored copy: the person says what it is.
        if canonical == row.canonical && self.accounts.homes.ask_once(&id, &file_id) {
            let mut named = None;
            let same = self.rebind_home(&row, None, |sign_in| {
                if sign_in.state == SignInState::SignedIn {
                    named.clone_from(&sign_in.identity);
                }
                named.as_ref() == Some(&identity)
            });
            match (same, named) {
                (Ok(Some(_)), _) => return self.trace("account.home_rebound"),
                (Ok(None), Some(other)) => self.accounts.homes.name_other(&id, other),
                (Ok(None), None) => {}
                (Err(_), _) => self.trace("account.home_check_failed"),
            }
        }
        self.account_view(row);
    }

    /// Who is signed in in the replaced folder at `path`, once its client named another person.
    pub(super) fn other_person(&self, id: &str, path: &str) -> Option<String> {
        let file_id = self.platform.paths.file_id(Path::new(path)).ok()?;
        self.accounts.homes.other(id, &file_id)
    }

    /// The person says that the folder now at the account's path is this account (accounts.md 1.3).
    pub(crate) fn same_account(
        &self,
        id: &str,
        principal: Option<&Principal>,
    ) -> Result<AccountResult> {
        let store = self.store_handle().ok_or_else(internal)?;
        let row = get(&store.lock().expect("store poisoned"), id)?;
        match self.check_account_home(&row) {
            Err(HomeBindingError::Replaced) => self
                .rebind_home(&row, principal, |_| true)?
                .ok_or_else(internal),
            Err(_) => Err(unusable(id, "home_missing")),
            // It healed between the page and the press.
            Ok(()) => Ok(AccountResult {
                account: self.account_view(row),
            }),
        }
    }

    pub(crate) fn require_account_home(&self, row: &AccountRecord) -> Result<()> {
        self.check_account_home(row).map_err(|cause| {
            let reason = match cause {
                HomeBindingError::Replaced => "home_changed",
                _ => "home_missing",
            };
            unusable(&row.account.id, reason)
        })
    }

    /// What «Лимиты» says of a folder that no launch and no reading can use (usage.md 2.2).
    pub(crate) fn home_refusal(&self, row: &AccountRecord) -> Option<UsageHomeRefusal> {
        Some(match self.check_account_home(row).err()? {
            HomeBindingError::Replaced => UsageHomeRefusal::Changed,
            HomeBindingError::NotDirectory => UsageHomeRefusal::NotADirectory,
            HomeBindingError::Retired
            | HomeBindingError::Missing
            | HomeBindingError::Unreadable => UsageHomeRefusal::Missing,
        })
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
            set_by_organization: false,
        };
        result.default_model = None;
        result.default_model_source = None;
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
