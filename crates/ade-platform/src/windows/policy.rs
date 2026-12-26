//! Policies that an administrator keeps in the registry for another program.

use std::ffi::OsStr;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW,
};

use super::win::wide;

pub(crate) fn value_exists(key: &str, value: &str) -> bool {
    let (key, value) = (wide(OsStr::new(key)), wide(OsStr::new(value)));
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .any(|root| value_exists_at(root, Some(&key), &value))
}

fn value_exists_at(root: HKEY, key: Option<&[u16]>, value: &[u16]) -> bool {
    value_status(root, key, value) != ERROR_FILE_NOT_FOUND
}

fn value_status(root: HKEY, key: Option<&[u16]>, value: &[u16]) -> WIN32_ERROR {
    // SAFETY: root is a live handle and the names are NUL-terminated. Without a buffer the call
    // only looks for the value.
    unsafe {
        RegGetValueW(
            root,
            key.map_or(null(), |key| key.as_ptr()),
            value.as_ptr(),
            RRF_RT_ANY,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    }
}

#[cfg(test)]
mod tests;
