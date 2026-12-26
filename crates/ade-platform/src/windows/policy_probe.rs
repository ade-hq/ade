//! Isolate each hosted ADE-863 catalogue case in its own registry mapping.

use std::{ffi::OsStr, ptr::null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_ANY, RegCloseKey,
    RegGetValueW, RegOpenKeyExW, RegOverridePredefKey,
};

use super::win::wide;

pub fn with_claude_policy_probe(expected: &str, check: impl FnOnce()) {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let root = std::env::var("ADE_863_REGISTRY_ROOT").expect("hosted scratch key");
    assert!(root.starts_with(r"Software\ADE-863-"));
    let root = wide(OsStr::new(&root));
    let key = wide(OsStr::new(r"SOFTWARE\Policies\ClaudeCode"));
    let value = wide(OsStr::new("Settings"));

    let status = |root| unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_ANY,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    assert_eq!(status(HKEY_LOCAL_MACHINE), ERROR_FILE_NOT_FOUND);
    let mut scratch = null_mut();
    // SAFETY: root is NUL terminated and the output handle is writable.
    assert_eq!(
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, root.as_ptr(), 0, KEY_READ, &mut scratch) },
        ERROR_SUCCESS
    );
    struct Mapping(HKEY);
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: restore this test process's mapping before releasing the scratch handle.
            unsafe {
                RegOverridePredefKey(HKEY_CURRENT_USER, null_mut());
                RegCloseKey(self.0);
            }
        }
    }
    let mapping = Mapping(scratch);
    // SAFETY: the scratch key remains open until the mapping is restored.
    assert_eq!(
        unsafe { RegOverridePredefKey(HKEY_CURRENT_USER, mapping.0) },
        ERROR_SUCCESS
    );
    let observed = status(HKEY_CURRENT_USER);
    assert_eq!(
        observed,
        match expected {
            "set" => ERROR_SUCCESS,
            "absent" => ERROR_FILE_NOT_FOUND,
            "unreadable" => ERROR_ACCESS_DENIED,
            _ => panic!("unknown fixture"),
        },
        "registry fixture for {expected}"
    );
    println!("ADE-863 registry case {expected}, Win32 status {observed}");
    check();
}
