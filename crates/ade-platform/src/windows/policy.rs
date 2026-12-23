//! Policies that an administrator keeps in the registry for another program.

use std::ffi::OsStr;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW,
};

use super::win::wide;

pub(crate) fn value_exists(key: &str, value: &str) -> bool {
    let (key, value) = (wide(OsStr::new(key)), wide(OsStr::new(value)));
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].iter().any(|root| {
        // SAFETY: NUL-terminated names; without a buffer the call only looks for the value.
        let status = unsafe {
            RegGetValueW(
                *root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_ANY,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        status != ERROR_FILE_NOT_FOUND
    })
}
