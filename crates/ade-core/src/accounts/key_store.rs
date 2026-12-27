//! Entries owned by ADE for Claude Code and Codex API-key accounts.

use ade_platform::{
    Interaction, PlatformError, SecretKey, SecretStore, SecretStoreState, SecretValue,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyStoreError {
    Rejected,
    Locked,
    Unavailable,
}

impl From<PlatformError> for KeyStoreError {
    fn from(error: PlatformError) -> Self {
        match error {
            PlatformError::SecretStore {
                state: SecretStoreState::Locked,
            }
            | PlatformError::UserDenied { .. }
            | PlatformError::Timeout { .. } => Self::Locked,
            _ => Self::Unavailable,
        }
    }
}

pub(super) fn validate(value: &SecretValue) -> Result<(), KeyStoreError> {
    if value.is_empty() || !value.expose().iter().all(u8::is_ascii_graphic) {
        return Err(KeyStoreError::Rejected);
    }
    Ok(())
}

pub(super) struct AccountKeySlot<'a> {
    store: &'a dyn SecretStore,
    name: SecretKey,
}

impl<'a> AccountKeySlot<'a> {
    pub(super) fn name(account_id: &str, slot: uuid::Uuid) -> SecretKey {
        SecretKey {
            account: format!("account-key:{account_id}:{slot}"),
        }
    }

    pub(super) fn new(store: &'a dyn SecretStore, account_id: &str, slot: uuid::Uuid) -> Self {
        Self {
            store,
            name: Self::name(account_id, slot),
        }
    }

    pub(super) fn read(
        &self,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, KeyStoreError> {
        let value = self.store.get(&self.name, interaction)?;
        if let Some(value) = &value {
            validate(value)?;
        }
        Ok(value)
    }

    pub(super) fn write(
        &self,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), KeyStoreError> {
        self.store.set(
            &self.name,
            &format!("adehq, API key of {label}"),
            value,
            interaction,
        )?;
        Ok(())
    }

    pub(super) fn delete(&self, interaction: Interaction) -> Result<(), KeyStoreError> {
        self.store.delete(&self.name, interaction)?;
        Ok(())
    }
}
