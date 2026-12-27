//! The secret store (contract section 6).

use std::fmt;
use std::time::Duration;

use crate::error::PlatformError;

/// How long an `Interaction::Allowed` call waits for the user (6.1).
pub const PROMPT_BOUND: Duration = Duration::from_secs(120);

pub trait SecretStore: Send + Sync {
    /// Never prompts and never blocks on the user.
    fn status(&self) -> SecretStoreState;
    /// Blocking. With Interaction::Allowed the OS may show an unlock or access prompt and the call waits
    /// for the user up to 120 s, so only owner-initiated actions pass Allowed. Background work passes
    /// NotAllowed and gets SecretStore { state: Locked } instead of a prompt.
    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError>;
    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError>;
    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError>;
    /// ADE's own entries only (service "ADE"). `partial` is true when locked entries were skipped
    /// because interaction was not allowed.
    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError>;
}

/// A stable ADE id such as "endpoint:<uuid>". The service name is always "ADE".
/// Must not contain anything secret: stores keep it unencrypted.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct SecretKey {
    pub account: String,
}

/// Zeroized on drop. Debug and Display print "<secret, N bytes>".
pub struct SecretValue(zeroize::Zeroizing<Vec<u8>>);

impl SecretValue {
    pub const MAX_LEN: usize = 2048;

    /// InvalidInput above MAX_LEN.
    pub fn new(bytes: Vec<u8>) -> Result<Self, PlatformError> {
        let bytes = zeroize::Zeroizing::new(bytes);
        if bytes.len() > Self::MAX_LEN {
            return Err(PlatformError::InvalidInput {
                what: "secret",
                reason: format!(
                    "{} bytes is above the limit of {}",
                    bytes.len(),
                    Self::MAX_LEN
                ),
            });
        }
        Ok(SecretValue(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn expose_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<secret, {} bytes>", self.len())
    }
}

impl fmt::Display for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<secret, {} bytes>", self.len())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SecretList {
    pub keys: Vec<SecretKey>,
    pub partial: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interaction {
    Allowed,
    NotAllowed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SecretStoreState {
    Available,
    Locked,
    Unavailable { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_limits_and_printing() {
        let value = SecretValue::new(b"canary-7f3e".to_vec()).unwrap();
        assert_eq!(value.expose(), b"canary-7f3e");
        assert_eq!(value.len(), 11);
        assert!(!value.is_empty());
        assert_eq!(format!("{value:?}"), "<secret, 11 bytes>");
        assert_eq!(format!("{value}"), "<secret, 11 bytes>");
        assert!(SecretValue::new(vec![1; SecretValue::MAX_LEN]).is_ok());
        let error = SecretValue::new(vec![1; SecretValue::MAX_LEN + 1]).unwrap_err();
        assert_eq!(error.code(), "invalid_input");
        assert!(SecretValue::new(Vec::new()).unwrap().is_empty());
    }
}
