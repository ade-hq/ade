//! Reads an object's owner and DACL back from the OS, for the Windows rows that check what the
//! platform set (contract 2.3, 4.6). Test code: it asserts instead of returning errors.

// Each test binary that mounts this module uses its own part of it.
#![allow(dead_code)]

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_OBJECT_TYPE,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
    GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, TOKEN_OWNER,
    TOKEN_QUERY, TokenOwner,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The SID of LocalSystem.
pub const SYSTEM: &str = "S-1-5-18";
/// `ACCESS_ALLOWED_ACE_TYPE`.
pub const ALLOWED: u8 = 0;

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: u8,
    pub flags: u8,
    pub mask: u32,
    pub sid: String,
}

#[derive(Debug)]
pub struct Security {
    pub owner: String,
    pub protected: bool,
    pub entries: Vec<Entry>,
}

fn os_error() -> std::io::Error {
    std::io::Error::last_os_error()
}

/// The text form ("S-1-5-...") of the SID at `sid`.
///
/// # Safety
/// `sid` points to a valid SID.
unsafe fn sid_text(sid: PSID) -> String {
    let mut text = null_mut();
    // SAFETY: a valid SID; the string the call allocates is freed below.
    assert_ne!(
        unsafe { ConvertSidToStringSidW(sid, &mut text) },
        0,
        "{}",
        os_error()
    );
    // SAFETY: a NUL-terminated string from the call.
    let out = unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    // SAFETY: allocated by ConvertSidToStringSidW for the caller to free.
    unsafe { LocalFree(text.cast()) };
    out
}

/// The owner, protection and entries of the object behind `handle`, which needs `READ_CONTROL`.
pub fn read(handle: HANDLE, kind: SE_OBJECT_TYPE) -> Security {
    let mut owner: PSID = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: output pointers into a descriptor the call allocates, freed below.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            kind,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    assert_eq!(
        status,
        0,
        "GetSecurityInfo: {}",
        std::io::Error::from_raw_os_error(status as i32)
    );
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: the descriptor the call returned.
    assert_ne!(
        unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) },
        0,
        "{}",
        os_error()
    );
    assert!(!dacl.is_null(), "a NULL DACL lets everyone in");
    // SAFETY: an all-zero ACL_SIZE_INFORMATION is a valid output buffer.
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptor's DACL and an output buffer of the size passed.
    assert_ne!(
        unsafe {
            GetAclInformation(
                dacl,
                &mut info as *mut ACL_SIZE_INFORMATION as *mut c_void,
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        },
        0,
        "{}",
        os_error()
    );
    let mut entries = Vec::new();
    for index in 0..info.AceCount {
        let mut ace = null_mut();
        // SAFETY: an index below the ACE count.
        assert_ne!(
            unsafe { GetAce(dacl, index, &mut ace) },
            0,
            "{}",
            os_error()
        );
        // SAFETY: every ACE starts with its header; an allowed ACE's SID starts at SidStart.
        let entry = unsafe {
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            Entry {
                kind: allowed.Header.AceType,
                flags: allowed.Header.AceFlags,
                mask: allowed.Mask,
                sid: if allowed.Header.AceType == ALLOWED {
                    sid_text(&allowed.SidStart as *const u32 as PSID)
                } else {
                    String::new()
                },
            }
        };
        entries.push(entry);
    }
    // SAFETY: the owner points into the returned descriptor.
    let owner = unsafe { sid_text(owner) };
    // SAFETY: allocated by GetSecurityInfo for the caller to free.
    unsafe { LocalFree(descriptor) };
    Security {
        owner,
        protected: control & SE_DACL_PROTECTED != 0,
        entries,
    }
}

/// The owner this process's token gives new objects: the user, or Administrators when elevated.
pub fn default_owner() -> String {
    let mut token: HANDLE = null_mut();
    // SAFETY: the current process pseudo-handle and an output handle closed below.
    assert_ne!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
        0,
        "{}",
        os_error()
    );
    let mut buffer = vec![0u64; 64];
    let mut len = 0u32;
    // SAFETY: an aligned buffer of the size passed.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenOwner,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut len,
        )
    };
    let error = os_error();
    // SAFETY: the token opened above.
    unsafe { CloseHandle(token) };
    assert_ne!(ok, 0, "{error}");
    // SAFETY: the call filled a TOKEN_OWNER whose SID lies in the buffer.
    unsafe { sid_text((*(buffer.as_ptr() as *const TOKEN_OWNER)).Owner) }
}
