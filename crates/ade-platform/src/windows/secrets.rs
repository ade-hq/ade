//! Windows secret store (contract section 6). Owned by card W3; this is P0's stub (contract section 10).

use std::sync::Arc;

use crate::{
    Interaction, NativeContext, PlatformError, SecretKey, SecretList, SecretStore,
    SecretStoreState, SecretValue,
};

pub(crate) fn secret_store(
    _ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn SecretStore>, PlatformError> {
    Ok(Arc::new(Stub))
}

struct Stub;

const WHAT: &str = "Windows secret store (card W3)";

impl SecretStore for Stub {
    fn status(&self) -> SecretStoreState {
        SecretStoreState::Unavailable {
            reason: WHAT.into(),
        }
    }

    fn get(
        &self,
        _key: &SecretKey,
        _interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn set(
        &self,
        _key: &SecretKey,
        _label: &str,
        _value: &SecretValue,
        _interaction: Interaction,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn delete(&self, _key: &SecretKey, _interaction: Interaction) -> Result<bool, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn list(&self, _interaction: Interaction) -> Result<SecretList, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }
}
