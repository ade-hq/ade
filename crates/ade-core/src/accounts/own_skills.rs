//! A person's own skills and rules in the accounts ADE created (homes.md 1.6, accounts.md 2.8).
//!
//! The person approves one folder for the machine. A pass then brings every created Claude Code and
//! Codex account to the approved copy: it runs after each decision and with the periodic projection
//! pass, so an account created later, or one whose agents were running, gets the copy as well.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
};

use ade_platform::{HostOs, host_os};
use serde_json::json;

use super::{
    Result, Service, invalid,
    projection::{record_home, wire_state},
    store_error,
};
use crate::{
    homes::{
        ProjectionError, StdFs,
        approved::{self, Everywhere, Item, ItemKind, LeftOut, Reading, Refusal, Why, copy_of},
        projector::{Pending, ProjectionState, StateName},
        provision,
        running::{ClientHome, ProcTable, processes_in_home},
        service::{AccountHome, Action},
    },
    ipc::error,
    store::AccountRecord,
    wire::{
        accounts::{
            AccountClient, HomeOrigin, OwnSkills, OwnSkillsAccount, OwnSkillsAccountState,
            OwnSkillsAction, OwnSkillsAgent, OwnSkillsChange, OwnSkillsEverywhere, OwnSkillsFile,
            OwnSkillsFolder, OwnSkillsItem, OwnSkillsKind, OwnSkillsLeftOut, OwnSkillsPreview,
            OwnSkillsPreviewArgs, OwnSkillsSetArgs, OwnSkillsWhy, Projection,
        },
        common::{Error, ErrorCode},
        events::SubscriptionData,
    },
};

/// Lock order: the pass, then what was approved, then an account's lock (`projection.rs`).
#[derive(Default)]
pub(super) struct Locks {
    /// One pass at a time.
    pass: Mutex<()>,
    /// The approved state and the copies: a decision writes a copy before the state names it, so the
    /// removal of old copies must not run in between.
    approved: Mutex<()>,
    /// Failed accounts a decision runs again, until their run ends: they show as being written, not
    /// as failed.
    again: Mutex<BTreeSet<String>>,
}

impl Locks {
    fn approved(&self) -> MutexGuard<'_, ()> {
        self.approved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn again(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.again.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Windows has no pinned Node yet (homes.md 1.11), so Rulesync cannot run there.
fn available() -> bool {
    host_os() != HostOs::Windows
}

/// Where one account stands: its projection state, and the copy its home holds.
struct Standing {
    state: ProjectionState,
    copy: Option<String>,
}

impl Standing {
    /// Whether the pass has to write the wanted copy. `again` also runs what failed, which only a
    /// person's decision does.
    fn behind(&self, wanted: Option<&str>, again: bool) -> bool {
        match self.state.state {
            StateName::Never | StateName::Ok => self.copy.as_deref() != wanted,
            StateName::Failed => again,
            StateName::Waiting => match &self.state.pending {
                Some(Pending::Apply(revision)) => copy_of(revision) != wanted,
                _ => false,
            },
            // Someone changed a copied file: nothing is written until the person decides (1.9).
            StateName::Paused => false,
        }
    }
}

impl Service {
    fn own_store(&self) -> approved::Store {
        let paths = &self.platform.paths;
        approved::Store::new(&paths.dirs().data, Arc::clone(paths))
    }

    /// The accounts that get the copy: the ones ADE created, never an adopted one.
    fn own_accounts(&self) -> Vec<AccountRecord> {
        self.store_handle()
            .and_then(|store| store.lock().expect("store poisoned").accounts().ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|record| {
                record.account.projection == Projection::Ade
                    && record.account.home.origin == HomeOrigin::Created
                    && approved::CLIENTS.contains(&record.account.client)
            })
            .collect()
    }

    fn own_standing(&self, account_id: &str) -> std::result::Result<Standing, ProjectionError> {
        let active = self.generator_manifests().active(account_id)?;
        Ok(Standing {
            state: self.projection_states().read(account_id)?,
            copy: active.and_then(|manifest| copy_of(&manifest.revision).map(str::to_owned)),
        })
    }

    /// Brings the created accounts to the approved copy. An account whose agents run waits, and the
    /// projection pass writes it once they are closed. Nothing happens on a machine where nobody
    /// approved a folder.
    pub(super) fn own_skills_pass(&self, again: bool) {
        if !available() {
            return;
        }
        let locks = &self.accounts.projections.own;
        let _pass = if again {
            locks.pass.lock().unwrap_or_else(PoisonError::into_inner)
        } else {
            match locks.pass.try_lock() {
                Ok(pass) => pass,
                Err(TryLockError::Poisoned(pass)) => pass.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            }
        };
        let own = self.own_store();
        let Ok(Some(approval)) = own.read() else {
            return;
        };
        let wanted = approval.current.as_ref().map(|kept| kept.hash.as_str());
        let mut wrote = false;
        for record in self.own_accounts() {
            let home = record_home(&record);
            if !self
                .own_standing(&home.account_id)
                .is_ok_and(|standing| standing.behind(wanted, again))
            {
                continue;
            }
            wrote = true;
            let ran = self.projection(&home, Action::Apply);
            locks.again().remove(&home.account_id);
            match ran {
                Err(cause) => self.projection_did_not_run(&home, &cause),
                // The event of the run itself came while the account still showed as being written.
                Ok(outcome) if outcome.state().state == StateName::Failed => self.hub.publish(
                    SubscriptionData::AccountProjectionUpdated {
                        account_id: home.account_id.clone(),
                        projection: wire_state(outcome.state(), &home.home),
                    },
                    None,
                ),
                Ok(_) => {}
            }
        }
        if wrote || again {
            let _approved = locks.approved();
            let _ = own.prune();
        }
    }

    /// The folders that are no source of a person's skills: the clients' own homes, every account's,
    /// and ADE's data.
    fn own_refused_homes(&self) -> Result<Vec<PathBuf>> {
        let env = self.platform.shells.base_environment(false).ok();
        let user_home = self.platform.paths.home();
        let mut homes = vec![self.platform.paths.dirs().data.clone()];
        for client in AccountClient::REGISTERED {
            homes.extend(client.owner_paths(env.as_ref().map(|env| &env.env), user_home));
        }
        if let Some(store) = self.store_handle() {
            let accounts = store
                .lock()
                .expect("store poisoned")
                .accounts()
                .map_err(store_error)?;
            homes.extend(
                accounts
                    .iter()
                    .map(|record| record.canonical.as_path().to_owned()),
            );
        }
        Ok(homes)
    }

    fn own_reading(
        &self,
        folder: &str,
        homes: &[PathBuf],
    ) -> std::result::Result<Reading, Refusal> {
        let fs = StdFs::new(Arc::clone(&self.platform.paths));
        approved::read(&fs, Path::new(folder), homes)
    }

    /// `account.own_skills.get`.
    pub(crate) fn own_skills_get(&self) -> Result<OwnSkills> {
        if !available() {
            return Ok(OwnSkills {
                available: false,
                on: false,
                folder: None,
                folder_state: None,
                can_go_back: false,
                skills: 0,
                rules: 0,
                accounts: Vec::new(),
            });
        }
        let own = self.own_store();
        let approval = own.read().map_err(failed)?;
        let decided = approval.is_some();
        let approval = approval.unwrap_or_default();
        let current = approval.current.as_ref();
        let items = match current {
            Some(kept) => own.items(kept).map_err(failed)?,
            None => Vec::new(),
        };
        let count = |kind: ItemKind| items.iter().filter(|item| item.kind == kind).count();
        let folder_state = match current {
            Some(kept) => Some(
                match self.own_reading(&kept.folder, &self.own_refused_homes()?) {
                    Ok(reading) if reading.hash == kept.hash => OwnSkillsFolder::Same,
                    Ok(_) => OwnSkillsFolder::Changed,
                    Err(Refusal::Gone) => OwnSkillsFolder::Gone,
                    Err(_) => OwnSkillsFolder::Unusable,
                },
            ),
            None => None,
        };
        let wanted = current.map(|kept| kept.hash.as_str());
        Ok(OwnSkills {
            available: true,
            on: current.is_some(),
            folder: current
                .or(approval.previous.as_ref())
                .map(|kept| kept.folder.clone()),
            folder_state,
            can_go_back: approval.previous.is_some(),
            skills: count(ItemKind::Skill),
            rules: count(ItemKind::Rule),
            accounts: self
                .own_accounts()
                .iter()
                .map(|record| self.own_account(record, wanted, decided))
                .collect::<Result<_>>()?,
        })
    }

    fn own_account(
        &self,
        record: &AccountRecord,
        wanted: Option<&str>,
        decided: bool,
    ) -> Result<OwnSkillsAccount> {
        let home = record_home(record);
        let standing = self.own_standing(&home.account_id).map_err(failed)?;
        let again = self
            .accounts
            .projections
            .own
            .again()
            .contains(&home.account_id);
        let mut agents = Vec::new();
        let mut outside = false;
        let state = match standing.state.state {
            StateName::Paused => OwnSkillsAccountState::Paused,
            StateName::Failed if !again => OwnSkillsAccountState::Failed,
            StateName::Waiting => {
                agents = self.own_agents(&home.account_id)?;
                outside = agents.is_empty() && self.own_client_runs(&home);
                if agents.is_empty() && !outside {
                    // They are closed; the next pass writes it.
                    OwnSkillsAccountState::Applying
                } else {
                    OwnSkillsAccountState::Waiting
                }
            }
            _ if again || (decided && standing.behind(wanted, false)) => {
                OwnSkillsAccountState::Applying
            }
            _ => OwnSkillsAccountState::Current,
        };
        Ok(OwnSkillsAccount {
            account_id: home.account_id.clone(),
            label: record.account.label.clone(),
            client: record.account.client,
            state,
            agents,
            outside,
            projection: wire_state(&standing.state, &home.home),
        })
    }

    fn own_agents(&self, account_id: &str) -> Result<Vec<OwnSkillsAgent>> {
        match self.store_handle() {
            Some(store) => store
                .lock()
                .expect("store poisoned")
                .account_live_agents(account_id)
                .map_err(store_error),
            None => Ok(Vec::new()),
        }
    }

    /// A client of this home that ADE did not start, as the engine looks for it (homes.md 1.8).
    fn own_client_runs(&self, home: &AccountHome) -> bool {
        !processes_in_home(
            &ProcTable,
            &ClientHome {
                client: home.client,
                home: home.home.clone(),
                plain: self.platform.paths.home().join(home.client.plain_home()),
                programs: Vec::new(),
            },
        )
        .is_empty()
    }

    /// `account.own_skills.preview`: what the folder holds now, against the copy in use. Nothing is
    /// written.
    pub(crate) fn own_skills_preview(
        &self,
        args: &OwnSkillsPreviewArgs,
    ) -> Result<OwnSkillsPreview> {
        if !available() {
            return Err(conflict("own_skills_unavailable"));
        }
        let own = self.own_store();
        let approval = own.read().map_err(failed)?.unwrap_or_default();
        let folder = args
            .folder
            .clone()
            .or_else(|| {
                approval
                    .current
                    .as_ref()
                    .or(approval.previous.as_ref())
                    .map(|kept| kept.folder.clone())
            })
            .ok_or_else(|| invalid("/args/folder", "required"))?;
        absolute(&folder)?;
        let reading = self
            .own_reading(&folder, &self.own_refused_homes()?)
            .map_err(refused)?;
        let before = match &approval.current {
            Some(kept) => own.items(kept).map_err(failed)?,
            None => Vec::new(),
        };
        Ok(OwnSkillsPreview {
            folder,
            items: compared(&before, &reading.items),
            hash: reading.hash,
            left_out: reading.left_out.into_iter().map(left_out).collect(),
            needs_download: provision::find_runtime(&self.platform).is_err(),
        })
    }

    /// `account.own_skills.set`: records the decision and brings the accounts to it in the
    /// background.
    pub(crate) fn own_skills_set(self: &Arc<Self>, args: &OwnSkillsSetArgs) -> Result<OwnSkills> {
        if !available() {
            return Err(conflict("own_skills_unavailable"));
        }
        let own = self.own_store();
        {
            let _approved = self.accounts.projections.own.approved();
            match args.action {
                OwnSkillsAction::Apply => {
                    let folder = args
                        .folder
                        .as_deref()
                        .ok_or_else(|| invalid("/args/folder", "required"))?;
                    let hash = args
                        .hash
                        .as_deref()
                        .ok_or_else(|| invalid("/args/hash", "required"))?;
                    absolute(folder)?;
                    let reading = self
                        .own_reading(folder, &self.own_refused_homes()?)
                        .map_err(refused)?;
                    if reading.items.is_empty() {
                        return Err(refused(Refusal::NothingThere));
                    }
                    // Only what the person was shown is copied.
                    if reading.hash != hash {
                        return Err(conflict("own_skills_changed"));
                    }
                    own.approve(folder, &reading).map_err(failed)?;
                }
                OwnSkillsAction::Back => {
                    if !own.back().map_err(failed)? {
                        return Err(conflict("own_skills_no_previous"));
                    }
                }
                OwnSkillsAction::Off => {
                    own.off().map_err(failed)?;
                }
                OwnSkillsAction::Retry => {}
            }
        }
        for record in self.own_accounts() {
            let id = &record.account.id;
            if self
                .own_standing(id)
                .is_ok_and(|standing| standing.state.state == StateName::Failed)
            {
                self.accounts.projections.own.again().insert(id.clone());
            }
        }
        let service = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            service.own_skills_pass(true);
            service.accounts.projections.own.again().clear();
        });
        self.own_skills_get()
    }
}

fn absolute(folder: &str) -> Result<()> {
    if Path::new(folder).is_absolute() {
        Ok(())
    } else {
        Err(invalid("/args/folder", "not_absolute"))
    }
}

fn conflict(state: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The skills and rules were not changed",
        false,
        json!({"state": state}),
    )
}

fn refused(why: Refusal) -> Error<ErrorCode> {
    let reason = match why {
        Refusal::Gone => "gone",
        Refusal::Unreadable => "unreadable",
        Refusal::ClientHome => "client_home",
        Refusal::NothingThere => "nothing_there",
        Refusal::OtherFolders => "other_folders",
    };
    error(
        ErrorCode::Conflict,
        "The folder cannot be used",
        false,
        json!({"state": "own_skills_refused", "reason": reason}),
    )
}

fn failed(cause: ProjectionError) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The copy of the skills and rules could not be read or written",
        false,
        json!({"state": "own_skills_failed", "reason": cause.reason.name()}),
    )
}

/// The items of the folder against those of the copy in use, the removed ones included.
fn compared(before: &[Item], now: &[Item]) -> Vec<OwnSkillsItem> {
    let key = |item: &Item| (item.kind, item.name.clone());
    let old: BTreeMap<_, _> = before.iter().map(|item| (key(item), item)).collect();
    let new: BTreeMap<_, _> = now.iter().map(|item| (key(item), item)).collect();
    old.keys()
        .chain(new.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|key| {
            let (old, new) = (old.get(key).copied(), new.get(key).copied());
            let files = match (old, new) {
                (Some(old), Some(new)) => changed_files(old, new),
                _ => Vec::new(),
            };
            let change = match (old, new) {
                (None, _) => OwnSkillsChange::Added,
                (_, None) => OwnSkillsChange::Removed,
                _ if files.is_empty() => OwnSkillsChange::Same,
                _ => OwnSkillsChange::Changed,
            };
            new.or(old).map(|item| OwnSkillsItem {
                kind: match item.kind {
                    ItemKind::Skill => OwnSkillsKind::Skill,
                    ItemKind::Rule => OwnSkillsKind::Rule,
                },
                name: item.name.clone(),
                change,
                files,
                everywhere: item.everywhere.map(|everywhere| match everywhere {
                    Everywhere::All => OwnSkillsEverywhere::All,
                    Everywhere::Codex => OwnSkillsEverywhere::Codex,
                }),
                dropped: item.dropped.iter().map(|&key| key.to_owned()).collect(),
                only: item.only,
            })
        })
        .collect()
}

fn changed_files(old: &Item, new: &Item) -> Vec<OwnSkillsFile> {
    let by_path = |item: &Item| -> BTreeMap<String, (u32, String)> {
        item.files
            .iter()
            .map(|file| (file.path.clone(), (file.mode, file.sha256.clone())))
            .collect()
    };
    let (old, new) = (by_path(old), by_path(new));
    old.keys()
        .chain(new.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|path| {
            let change = match (old.get(path), new.get(path)) {
                (None, _) => OwnSkillsChange::Added,
                (_, None) => OwnSkillsChange::Removed,
                (Some(old), Some(new)) if old != new => OwnSkillsChange::Changed,
                _ => return None,
            };
            Some(OwnSkillsFile {
                path: path.clone(),
                change,
            })
        })
        .collect()
}

fn left_out(left: LeftOut) -> OwnSkillsLeftOut {
    OwnSkillsLeftOut {
        item: left.item,
        why: match left.why {
            Why::Credential => OwnSkillsWhy::Credential,
            Why::Hooks => OwnSkillsWhy::Hooks,
            Why::Mcp => OwnSkillsWhy::Mcp,
            Why::Link => OwnSkillsWhy::Link,
            Why::NoSkillFile => OwnSkillsWhy::NoSkillFile,
            Why::NoDescription => OwnSkillsWhy::NoDescription,
            Why::Unreadable => OwnSkillsWhy::Unreadable,
            Why::TooLarge => OwnSkillsWhy::TooLarge,
            Why::Unsupported => OwnSkillsWhy::Unsupported,
            Why::OtherClient => OwnSkillsWhy::OtherClient,
            Why::Other => OwnSkillsWhy::Other,
        },
        detail: left.detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::homes::hashing::FileDigest;

    fn standing(state: StateName, copy: Option<&str>, pending: Option<&str>) -> Standing {
        Standing {
            state: ProjectionState {
                state,
                pending: pending.map(|revision| Pending::Apply(revision.to_owned())),
                ..ProjectionState::default()
            },
            copy: copy.map(str::to_owned),
        }
    }

    #[test]
    fn an_account_is_written_only_when_its_copy_is_not_the_approved_one() {
        let cases = [
            // Nobody approved anything, or it was switched off and nothing is left.
            (standing(StateName::Never, None, None), None, false),
            (standing(StateName::Never, None, None), Some("b"), true),
            (standing(StateName::Ok, Some("a"), None), Some("a"), false),
            (standing(StateName::Ok, Some("a"), None), Some("b"), true),
            (standing(StateName::Ok, Some("a"), None), None, true),
            // Waiting work is left to run, unless the person decided something else since.
            (
                standing(StateName::Waiting, Some("a"), Some("c0+b")),
                Some("b"),
                false,
            ),
            (
                standing(StateName::Waiting, Some("a"), Some("c0+b")),
                None,
                true,
            ),
            (
                standing(StateName::Paused, Some("a"), None),
                Some("b"),
                false,
            ),
            (standing(StateName::Failed, None, None), Some("b"), false),
        ];
        for (index, (standing, wanted, behind)) in cases.into_iter().enumerate() {
            assert_eq!(standing.behind(wanted, false), behind, "case {index}");
        }
        assert!(standing(StateName::Failed, None, None).behind(Some("b"), true));
        assert!(!standing(StateName::Paused, Some("a"), None).behind(Some("b"), true));
    }

    #[test]
    fn a_changed_folder_shows_as_added_changed_and_removed() {
        let item = |kind, name: &str, files: &[(&str, &str)]| Item {
            kind,
            name: name.to_owned(),
            files: files
                .iter()
                .map(|(path, sha256)| FileDigest {
                    path: (*path).to_owned(),
                    mode: 0o644,
                    sha256: (*sha256).to_owned(),
                })
                .collect(),
            everywhere: None,
            dropped: Vec::new(),
            only: None,
        };
        let before = [
            item(
                ItemKind::Skill,
                "marker",
                &[("SKILL.md", "1"), ("old.sh", "1")],
            ),
            item(ItemKind::Skill, "press", &[("SKILL.md", "1")]),
            item(ItemKind::Rule, "fruit.md", &[("rules/fruit.md", "1")]),
        ];
        let now = [
            item(
                ItemKind::Skill,
                "marker",
                &[("SKILL.md", "2"), ("new.sh", "1")],
            ),
            item(ItemKind::Rule, "fruit.md", &[("rules/fruit.md", "1")]),
            item(ItemKind::Rule, "leaf.md", &[("rules/leaf.md", "1")]),
        ];
        let compared = compared(&before, &now);
        let changes: Vec<_> = compared
            .iter()
            .map(|item| (item.name.as_str(), item.change))
            .collect();
        assert_eq!(
            changes,
            [
                ("marker", OwnSkillsChange::Changed),
                ("press", OwnSkillsChange::Removed),
                ("fruit.md", OwnSkillsChange::Same),
                ("leaf.md", OwnSkillsChange::Added),
            ]
        );
        let files: Vec<_> = compared[0]
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.change))
            .collect();
        assert_eq!(
            files,
            [
                ("SKILL.md", OwnSkillsChange::Changed),
                ("new.sh", OwnSkillsChange::Added),
                ("old.sh", OwnSkillsChange::Removed),
            ]
        );
    }
}
