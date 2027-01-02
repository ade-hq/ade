use std::{collections::HashMap, sync::Mutex};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub terminal_id: Uuid,
    pub generation: u64,
    pub account_id: Uuid,
}

/// Delivered to the client. It stays out of diagnostics and serialized records.
pub struct Pass(String);

impl Pass {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Retained with the generation for reattachment. It cannot be used as a pass.
#[derive(Serialize, Deserialize)]
pub struct PassRecord {
    binding: Binding,
    digest: [u8; 32],
}

#[derive(Debug, PartialEq, Eq)]
pub enum PassError {
    AlreadyIssued,
    WrongBinding,
    Randomness,
    Unavailable,
}

#[derive(Default)]
pub struct Passes(Mutex<HashMap<Uuid, PassRecord>>);

impl Passes {
    /// The caller has admitted this generation and retired its predecessor.
    pub fn issue(&self, binding: Binding) -> Result<(Pass, PassRecord), PassError> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| PassError::Randomness)?;
        let pass = Pass(URL_SAFE_NO_PAD.encode(bytes));
        let record = PassRecord {
            binding,
            digest: digest(pass.as_str().as_bytes()),
        };
        self.restore(binding, &record)?;
        Ok((pass, record))
    }

    /// The caller supplies the binding of the verified live generation, from
    /// the core's session state. A client cannot register or restore a pass.
    pub fn restore(&self, live: Binding, record: &PassRecord) -> Result<(), PassError> {
        if live != record.binding {
            return Err(PassError::WrongBinding);
        }
        let mut passes = self.0.lock().map_err(|_| PassError::Unavailable)?;
        let std::collections::hash_map::Entry::Vacant(entry) = passes.entry(live.terminal_id)
        else {
            return Err(PassError::AlreadyIssued);
        };
        entry.insert(PassRecord {
            binding: live,
            digest: record.digest,
        });
        Ok(())
    }

    pub fn retire(&self, binding: Binding) {
        if let Ok(mut passes) = self.0.lock()
            && passes
                .get(&binding.terminal_id)
                .is_some_and(|record| record.binding == binding)
        {
            passes.remove(&binding.terminal_id);
        }
    }

    pub(super) fn authenticate(&self, pass: &[u8]) -> Option<Binding> {
        let digest = digest(pass);
        let passes = self.0.lock().ok()?;
        passes
            .values()
            .find(|record| bool::from(record.digest.ct_eq(&digest)))
            .map(|record| record.binding)
    }
}

fn digest(pass: &[u8]) -> [u8; 32] {
    Sha256::digest(pass).into()
}
