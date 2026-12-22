//! A person's own skills and rules in the accounts ADE created (homes.md 1.6, accounts.md 2.8).
//!
//! The person approves one folder for the machine. A pass then brings every created Claude Code and
//! Codex account to the approved copy: it runs after each decision and with the periodic projection
//! pass, so an account created later, or one whose agents were running, gets the copy as well.

use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use ade_platform::{HostOs, host_os};

use super::{Service, projection::record_home};
use crate::{
    homes::{
        ProjectionError,
        approved::{self, copy_of},
        projector::{Pending, ProjectionState, StateName},
        service::Action,
    },
    store::AccountRecord,
    wire::accounts::{HomeOrigin, Projection},
};

/// Lock order: the pass, then what was approved, then an account's lock (`projection.rs`).
#[derive(Default)]
pub(super) struct Locks {
    /// One pass at a time.
    pass: Mutex<()>,
    /// The approved state and the copies: a decision writes a copy before the state names it, so the
    /// removal of old copies must not run in between.
    approved: Mutex<()>,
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

    fn own_standing(&self, account_id: &str) -> Result<Standing, ProjectionError> {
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
            if let Err(cause) = self.projection(&home, Action::Apply) {
                self.projection_did_not_run(&home, &cause);
            }
        }
        if wrote || again {
            let _approved = locks
                .approved
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let _ = own.prune();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
