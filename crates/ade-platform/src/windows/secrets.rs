//! Windows Credential Manager (contract section 6).

use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard};

use windows_sys::Win32::Foundation::{ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_GENERIC_TARGET_NAME_LENGTH, CRED_MAX_STRING_LENGTH, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW,
};
use zeroize::Zeroize;

use crate::{
    Interaction, NativeContext, PlatformError, SecretKey, SecretList, SecretStore,
    SecretStoreState, SecretValue,
};

const PREFIX: &str = "ADE/";
const MUTATION_ATTEMPTS: usize = 3;

// Credential Manager instances in this process share a credential set.
static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn secret_store(
    _ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn SecretStore>, PlatformError> {
    Ok(Arc::new(CredentialManager))
}

struct CredentialManager;

impl SecretStore for CredentialManager {
    fn status(&self) -> SecretStoreState {
        let _guard = lock_store();
        // The namespace itself is reserved. A missing entry still proves the
        // session has a credential set, without enumerating stored values.
        match read(&wide(PREFIX)) {
            Ok(_) => SecretStoreState::Available,
            Err(PlatformError::SecretStore { state }) => state,
            Err(error) => SecretStoreState::Unavailable {
                reason: error.to_string(),
            },
        }
    }

    fn get(
        &self,
        key: &SecretKey,
        _interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        let target = target(key)?;
        let _guard = lock_store();
        let Some(buffer) = read(&target)? else {
            return Ok(None);
        };
        SecretValue::new(buffer.read_blob().to_vec()).map(Some)
    }

    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        _interaction: Interaction,
    ) -> Result<(), PlatformError> {
        let mut target = target(key)?;
        let mut comment = wide(label);
        // Keep the NUL-terminated Comment within the native limit.
        if label.contains('\0') || comment.len() > CRED_MAX_STRING_LENGTH as usize {
            return Err(PlatformError::InvalidInput {
                what: "secret label",
                reason: "expected at most 255 UTF-16 code units without NUL".into(),
            });
        }
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            CredentialBlobSize: value.len() as u32,
            CredentialBlob: value.expose().as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        let _guard = lock_store();
        for _ in 0..MUTATION_ATTEMPTS {
            // SAFETY: all input fields are valid for the call. CredWriteW only
            // reads the input blob, which remains owned by the zeroizing value.
            if unsafe { CredWriteW(&credential, 0) } == 0 {
                return Err(last_error("CredWriteW"));
            }
            if read(&target)?.is_some_and(|stored| stored.read_blob() == value.expose()) {
                return Ok(());
            }
        }
        Err(PlatformError::io(
            "verify credential write",
            std::io::Error::other("could not confirm the saved value after three attempts"),
        ))
    }

    fn delete(&self, key: &SecretKey, _interaction: Interaction) -> Result<bool, PlatformError> {
        let target = target(key)?;
        let _guard = lock_store();
        let mut was_present = false;
        for _ in 0..MUTATION_ATTEMPTS {
            // SAFETY: target is NUL-terminated and lives through the call.
            let deleted = if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
                true
            } else {
                missing_or_error("CredDeleteW", false)?
            };
            if read(&target)?.is_none() {
                return Ok(was_present || deleted);
            }
            was_present = true;
        }
        Err(PlatformError::io(
            "verify credential deletion",
            std::io::Error::other("credential still present after three attempts"),
        ))
    }

    fn list(&self, _interaction: Interaction) -> Result<SecretList, PlatformError> {
        let filter = wide(&format!("{PREFIX}*"));
        let _guard = lock_store();
        let mut count = 0;
        let mut entries = ptr::null_mut();
        let mut list = SecretList {
            keys: Vec::new(),
            partial: false,
        };
        // SAFETY: the filter and both out parameters live through the call.
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut entries) } == 0 {
            return missing_or_error("CredEnumerateW", list);
        }
        let buffer = CredentialBuffer::List {
            entries,
            count: count as usize,
        };
        for &entry in buffer.entries() {
            // SAFETY: each pointer names a credential in the live buffer.
            let credential = unsafe { &*entry };
            if credential.Type != CRED_TYPE_GENERIC {
                continue;
            }
            let name = credential.TargetName;
            // SAFETY: the returned target name is a NUL-terminated UTF-16 string.
            let units = unsafe {
                let len = (0..).take_while(|&offset| *name.add(offset) != 0).count();
                std::slice::from_raw_parts(name, len)
            };
            if let Ok(name) = String::from_utf16(units)
                && let Some(account) = name.strip_prefix(PREFIX)
                && !account.is_empty()
            {
                list.keys.push(SecretKey {
                    account: account.to_owned(),
                });
            }
        }
        Ok(list)
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn target(key: &SecretKey) -> Result<Vec<u16>, PlatformError> {
    if key.account.is_empty() || key.account.contains('\0') {
        return Err(PlatformError::InvalidInput {
            what: "secret key",
            reason: "expected a nonempty id without NUL".into(),
        });
    }
    let target = wide(&format!("{PREFIX}{}", key.account));
    if target.len() > CRED_MAX_GENERIC_TARGET_NAME_LENGTH as usize + 1 {
        return Err(PlatformError::InvalidInput {
            what: "secret key",
            reason: "expected an ADE/ target of at most 32767 UTF-16 code units".into(),
        });
    }
    Ok(target)
}

fn read(target: &[u16]) -> Result<Option<CredentialBuffer>, PlatformError> {
    let mut entry = ptr::null_mut();
    // SAFETY: callers pass a NUL-terminated target and the out pointer is valid.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) } == 0 {
        return missing_or_error("CredReadW", None);
    }
    Ok(Some(CredentialBuffer::Read(entry)))
}

fn missing_or_error<T>(operation: &'static str, missing: T) -> Result<T, PlatformError> {
    let code = unsafe { GetLastError() };
    if code == ERROR_NOT_FOUND {
        return Ok(missing);
    }
    Err(credential_error(operation, code))
}

fn last_error(operation: &'static str) -> PlatformError {
    credential_error(operation, unsafe { GetLastError() })
}

fn credential_error(operation: &'static str, code: u32) -> PlatformError {
    if code == ERROR_NO_SUCH_LOGON_SESSION {
        return PlatformError::SecretStore {
            state: SecretStoreState::Unavailable {
                reason: "This Windows logon session has no credential set".into(),
            },
        };
    }
    PlatformError::io(operation, std::io::Error::from_raw_os_error(code as i32))
}

// Each successful call owns one Windows allocation, including every blob
// and (for enumeration) the array of credential pointers.
enum CredentialBuffer {
    Read(*mut CREDENTIALW),
    List {
        entries: *mut *mut CREDENTIALW,
        count: usize,
    },
}

impl CredentialBuffer {
    fn read_blob(&self) -> &[u8] {
        // SAFETY: callers use the buffer from CredReadW, so it owns one live credential.
        let credential = unsafe { &*self.entries()[0] };
        if credential.CredentialBlobSize == 0 {
            return &[];
        }
        // SAFETY: the nonempty blob lives in the allocation owned by self.
        unsafe {
            std::slice::from_raw_parts(
                credential.CredentialBlob,
                credential.CredentialBlobSize as usize,
            )
        }
    }

    fn entries(&self) -> &[*mut CREDENTIALW] {
        match self {
            Self::Read(entry) => std::slice::from_ref(entry),
            Self::List { count: 0, .. } => &[],
            Self::List { entries, count } => {
                // SAFETY: the successful CredEnumerateW call filled this array.
                unsafe { std::slice::from_raw_parts(*entries, *count) }
            }
        }
    }
}

impl Drop for CredentialBuffer {
    fn drop(&mut self) {
        for &entry in self.entries() {
            // SAFETY: this buffer owns every credential and its writable blob.
            unsafe {
                let entry = &*entry;
                if entry.CredentialBlobSize != 0 {
                    std::slice::from_raw_parts_mut(
                        entry.CredentialBlob,
                        entry.CredentialBlobSize as usize,
                    )
                    .zeroize();
                }
            }
        }
        let allocation = match *self {
            Self::Read(entry) => entry.cast(),
            Self::List { entries, .. } => entries.cast(),
        };
        // SAFETY: this is the one allocation returned by the successful call.
        unsafe { CredFree(allocation) };
    }
}
