use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    KEY_ALL_ACCESS, KEY_SET_VALUE, REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW, RegSetValueExW,
};

use super::*;

struct OpenKey(HKEY);

impl Drop for OpenKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this handle was opened for the fixture.
            unsafe { RegCloseKey(self.0) };
        }
    }
}

struct ScratchKey(Vec<u16>);

impl Drop for ScratchKey {
    fn drop(&mut self) {
        // SAFETY: this is the NUL-terminated name of the fixture's newly created key.
        let status = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.0.as_ptr()) };
        if !std::thread::panicking() {
            assert_eq!(status, ERROR_SUCCESS, "delete the scratch registry key");
        }
    }
}

#[test]
fn policy_value_checks_existence_and_treats_denied_as_present() {
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!(r"Software\ade-policy-{}-{tick}", std::process::id());
    let name = wide(OsStr::new(&name));
    let value = wide(OsStr::new("Settings"));
    let mut readable = OpenKey(null_mut());
    let mut disposition = 0;

    // SAFETY: input strings and output pointers outlive the call.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            name.as_ptr(),
            0,
            null(),
            REG_OPTION_VOLATILE,
            KEY_ALL_ACCESS,
            null(),
            &mut readable.0,
            &mut disposition,
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "create a scratch registry key");
    assert_eq!(disposition, REG_CREATED_NEW_KEY);
    let scratch = ScratchKey(name);
    assert!(!value_exists_at(
        HKEY_CURRENT_USER,
        Some(&scratch.0),
        &value
    ));

    let fixture: [u16; 3] = [b'{' as u16, b'}' as u16, 0];
    // SAFETY: both strings are NUL-terminated and this handle permits setting the value.
    let status = unsafe {
        RegSetValueExW(
            readable.0,
            value.as_ptr(),
            0,
            REG_SZ,
            fixture.as_ptr().cast(),
            size_of_val(&fixture) as u32,
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "set the fixture value");
    assert!(value_exists_at(HKEY_CURRENT_USER, Some(&scratch.0), &value));

    let mut write_only = OpenKey(null_mut());
    // SAFETY: the fixture path is NUL-terminated and the output handle is writable.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            scratch.0.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut write_only.0,
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "open a handle without query access");
    assert_eq!(
        value_status(write_only.0, None, &value),
        ERROR_ACCESS_DENIED
    );
    assert!(value_exists_at(write_only.0, None, &value));
    drop(write_only);
    drop(readable);
    drop(scratch);
}
