//! The cut-off of `device.revoke` (core IPC §4.7). A request the device sent before the revoke may
//! still wait in a queue when the connection closes, so every effect of a paired device passes
//! the fence as it takes place: a durable admission, terminal input, a signal, a resize, a rename.
//! The revoke adds the device under the same lock, so nothing from it takes effect after the
//! revoke returns, and what passed before settles as usual.

use std::{
    collections::HashSet,
    sync::{Mutex, MutexGuard},
};

use crate::wire::common::{Principal, PrincipalKind, Uuid7};

/// Devices the owner revoked while this core runs. Its lock comes last: a caller may hold the
/// store lock or a terminal's resize lock as it takes the fence, and under the fence it takes
/// only a terminal input queue's own lock.
#[derive(Default)]
pub(crate) struct Fence {
    revoked: Mutex<HashSet<Uuid7>>,
}

/// Held while an effect takes place; the owner holds nothing.
#[must_use]
pub(crate) struct Pass<'a> {
    _held: Option<MutexGuard<'a, HashSet<Uuid7>>>,
}

/// The principal is a device the owner revoked.
#[derive(Debug)]
pub(crate) struct Revoked;

impl Fence {
    pub(crate) fn pass(&self, principal: &Principal) -> Result<Pass<'_>, Revoked> {
        if !matches!(principal.kind, PrincipalKind::Phone) {
            return Ok(Pass { _held: None });
        }
        let revoked = self.revoked.lock().expect("revocation fence poisoned");
        match &principal.device_id {
            Some(device) if !revoked.contains(device) => Ok(Pass {
                _held: Some(revoked),
            }),
            _ => Err(Revoked),
        }
    }

    /// Whether the principal would pass now. Nothing is held afterwards, so this only
    /// chooses among candidates; an effect still takes a `pass`.
    pub(crate) fn allows(&self, principal: &Principal) -> bool {
        self.pass(principal).is_ok()
    }

    /// Call after the device is gone from `lan.json`, before `device.revoke` answers.
    pub(crate) fn revoke(&self, device_id: &str) {
        self.revoked
            .lock()
            .expect("revocation fence poisoned")
            .insert(device_id.to_owned());
    }
}
