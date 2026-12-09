//! The fake secret store (contract section 6): in memory, shared by the platform instances of one
//! fake machine, with a lock state and an unlock prompt whose answer `SecretsFaults` picks.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use zeroize::Zeroizing;

use super::{Instance, PromptAnswer};
use crate::api::secrets::{
    Interaction, SecretKey, SecretList, SecretStore, SecretStoreState, SecretValue,
};
use crate::error::PlatformError;

#[derive(Default)]
pub(crate) struct Store {
    entries: BTreeMap<String, Zeroizing<Vec<u8>>>,
    locked: bool,
    prompts: usize,
}

pub(crate) fn set_locked(store: &Mutex<Store>, locked: bool) {
    lock(store).locked = locked;
}

pub(crate) fn prompts_shown(store: &Mutex<Store>) -> usize {
    lock(store).prompts
}

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) struct FakeSecrets {
    inst: Arc<Instance>,
}

impl FakeSecrets {
    pub(crate) fn new(inst: Arc<Instance>) -> Self {
        FakeSecrets { inst }
    }

    /// The store, unlocked; or why not.
    fn open(&self, interaction: Interaction) -> Result<MutexGuard<'_, Store>, PlatformError> {
        let faults = self.inst.faults().secrets;
        if faults.unavailable {
            return Err(PlatformError::SecretStore {
                state: self.status(),
            });
        }
        let mut store = lock(&self.inst.secrets);
        if store.locked {
            if interaction == Interaction::NotAllowed {
                return Err(PlatformError::SecretStore {
                    state: SecretStoreState::Locked,
                });
            }
            store.prompts += 1;
            match faults.prompt {
                PromptAnswer::Accept => store.locked = false,
                PromptAnswer::Dismiss => {
                    return Err(PlatformError::UserDenied {
                        what: "secret store unlock",
                    });
                }
            }
        }
        Ok(store)
    }
}

fn check_key(key: &SecretKey) -> Result<(), PlatformError> {
    if key.account.is_empty() {
        return Err(PlatformError::InvalidInput {
            what: "secret key",
            reason: "the account must not be empty".into(),
        });
    }
    Ok(())
}

impl SecretStore for FakeSecrets {
    fn status(&self) -> SecretStoreState {
        if self.inst.faults().secrets.unavailable {
            return SecretStoreState::Unavailable {
                reason: "the fake has no secret service".into(),
            };
        }
        if lock(&self.inst.secrets).locked {
            SecretStoreState::Locked
        } else {
            SecretStoreState::Available
        }
    }

    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        check_key(key)?;
        let store = self.open(interaction)?;
        store
            .entries
            .get(&key.account)
            .map(|bytes| SecretValue::new(bytes.to_vec()))
            .transpose()
    }

    fn set(
        &self,
        key: &SecretKey,
        _label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError> {
        check_key(key)?;
        let mut store = self.open(interaction)?;
        store
            .entries
            .insert(key.account.clone(), Zeroizing::new(value.expose().to_vec()));
        Ok(())
    }

    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError> {
        check_key(key)?;
        let mut store = self.open(interaction)?;
        Ok(store.entries.remove(&key.account).is_some())
    }

    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError> {
        if self.inst.faults().secrets.unavailable {
            return Err(PlatformError::SecretStore {
                state: self.status(),
            });
        }
        {
            let store = lock(&self.inst.secrets);
            if store.locked && interaction == Interaction::NotAllowed {
                return Ok(SecretList {
                    keys: Vec::new(),
                    partial: !store.entries.is_empty(),
                });
            }
        }
        let store = self.open(interaction)?;
        Ok(SecretList {
            keys: store
                .entries
                .keys()
                .map(|account| SecretKey {
                    account: account.clone(),
                })
                .collect(),
            partial: false,
        })
    }
}
