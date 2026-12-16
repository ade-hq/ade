//! Windows security descriptors, SIDs and tokens (contract 2.3, 2.4, 4.6): the owner-only
//! descriptors of ADE's pipes, directories and files, and the user SIDs the peer checks compare.

use std::ffi::c_void;
use std::io;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT, SE_OBJECT_TYPE, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_FLAGS, ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
    AclSizeInformation, AddAccessAllowedAceEx, CreateWellKnownSid, DACL_SECURITY_INFORMATION,
    GetAce, GetAclInformation, GetLengthSid, GetSecurityDescriptorControl, GetTokenInformation,
    InitializeAcl, InitializeSecurityDescriptor, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
    SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
    TokenOwner, TokenUser, WELL_KNOWN_SID_TYPE, WinLocalSystemSid,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::win::{check, from_wide_ptr, owned, raw, win32};

/// An owned copy of a SID. Two SIDs are equal when their bytes are.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Sid(Vec<u8>);

impl Sid {
    /// Copies the SID at `sid`.
    ///
    /// # Safety
    /// `sid` points to a valid SID.
    pub(crate) unsafe fn copy(sid: PSID) -> Sid {
        // SAFETY: the caller promises a valid SID, whose length GetLengthSid reads.
        let len = unsafe { GetLengthSid(sid) } as usize;
        // SAFETY: a valid SID is `len` bytes long.
        Sid(unsafe { std::slice::from_raw_parts(sid as *const u8, len) }.to_vec())
    }

    pub(crate) fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<Sid> {
        let mut buffer = vec![0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut size = SECURITY_MAX_SID_SIZE;
        // SAFETY: the buffer holds `size` bytes, the most a SID needs.
        check(unsafe {
            CreateWellKnownSid(
                kind,
                std::ptr::null_mut(),
                buffer.as_mut_ptr() as PSID,
                &mut size,
            )
        })?;
        buffer.truncate(size as usize);
        Ok(Sid(buffer))
    }

    pub(crate) fn system() -> io::Result<Sid> {
        Self::well_known(WinLocalSystemSid)
    }

    /// For calls that take a SID they do not change.
    pub(crate) fn as_psid(&self) -> PSID {
        self.0.as_ptr() as PSID
    }

    /// The `S-1-5-...` form.
    pub(crate) fn to_text(&self) -> io::Result<String> {
        let mut text = std::ptr::null_mut();
        // SAFETY: a valid SID; the OS allocates the string, freed below with LocalFree.
        check(unsafe { ConvertSidToStringSidW(self.as_psid(), &mut text) })?;
        // SAFETY: a NUL-terminated string the call returned.
        let units = unsafe { from_wide_ptr(text) };
        // SAFETY: the string was allocated by the call for the caller to free.
        unsafe { LocalFree(text as *mut c_void) };
        String::from_utf16(&units).map_err(io::Error::other)
    }
}

/// The SID a token names in `class` (`TokenUser` or `TokenOwner`; both start with the SID pointer).
pub(crate) fn token_sid(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Sid> {
    let mut needed = 0u32;
    // SAFETY: a size query with no buffer.
    let ok = unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut needed) };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if !super::win::is_code(&error, ERROR_INSUFFICIENT_BUFFER) {
            return Err(error);
        }
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    // SAFETY: the buffer holds at least `needed` bytes, aligned for the pointer it starts with.
    check(unsafe {
        GetTokenInformation(
            token,
            class,
            buffer.as_mut_ptr() as *mut c_void,
            (buffer.len() * 8) as u32,
            &mut needed,
        )
    })?;
    // SAFETY: TOKEN_USER and TOKEN_OWNER both begin with the PSID, which points into the buffer.
    unsafe {
        let sid = *(buffer.as_ptr() as *const PSID);
        Ok(Sid::copy(sid))
    }
}

/// The SID of the process behind `process` in `class`.
pub(crate) fn process_sid(process: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Sid> {
    let mut token = std::ptr::null_mut();
    // SAFETY: a process handle with query access; the token handle is owned below.
    check(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) })?;
    let token = owned(token)?;
    token_sid(raw(&token), class)
}

/// The user this process runs as.
pub(crate) fn current_user() -> io::Result<Sid> {
    // SAFETY: the pseudo handle of this process needs no closing.
    process_sid(unsafe { GetCurrentProcess() }, TokenUser)
}

/// The owner this process's token gives new objects: the user, or the Administrators group when
/// an administrator's token is elevated.
pub(crate) fn current_default_owner() -> io::Result<Sid> {
    // SAFETY: as above.
    process_sid(unsafe { GetCurrentProcess() }, TokenOwner)
}

/// One access-allowed entry: who, what, and how it is inherited.
pub(crate) struct Allow<'a> {
    pub(crate) sid: &'a Sid,
    pub(crate) mask: u32,
    pub(crate) flags: ACE_FLAGS,
}

/// An owner and a protected DACL of access-allowed entries, nothing else.
pub(crate) struct Descriptor {
    descriptor: Box<SECURITY_DESCRIPTOR>,
    acl: Vec<u32>,
    _owner: Sid,
}

// SAFETY: the raw pointers inside the descriptor point into the boxes and vectors it owns, which
// never move or change after `new`.
unsafe impl Send for Descriptor {}
// SAFETY: as above; nothing mutates the descriptor after `new`.
unsafe impl Sync for Descriptor {}

impl Descriptor {
    pub(crate) fn new(owner: &Sid, entries: &[Allow<'_>]) -> io::Result<Descriptor> {
        let ace_base = std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>();
        let size = std::mem::size_of::<ACL>()
            + entries
                .iter()
                .map(|entry| ace_base + entry.sid.0.len())
                .sum::<usize>();
        let size = size.div_ceil(4) * 4;
        let mut acl = vec![0u32; size / 4];
        let acl_ptr = acl.as_mut_ptr() as *mut ACL;
        // SAFETY: the buffer is `size` bytes, DWORD-aligned, as InitializeAcl needs.
        check(unsafe { InitializeAcl(acl_ptr, size as u32, ACL_REVISION) })?;
        for entry in entries {
            // SAFETY: the ACL has room for every entry; the SID is valid and copied into the ACE.
            check(unsafe {
                AddAccessAllowedAceEx(
                    acl_ptr,
                    ACL_REVISION,
                    entry.flags,
                    entry.mask,
                    entry.sid.as_psid(),
                )
            })?;
        }
        let owner = owner.clone();
        // SAFETY: an all-zero SECURITY_DESCRIPTOR is valid input for InitializeSecurityDescriptor.
        let mut descriptor: Box<SECURITY_DESCRIPTOR> = Box::new(unsafe { std::mem::zeroed() });
        let sd = descriptor.as_mut() as *mut SECURITY_DESCRIPTOR as PSECURITY_DESCRIPTOR;
        // SAFETY: the descriptor and the owner SID and ACL it points to live as long as `self`.
        unsafe {
            check(InitializeSecurityDescriptor(
                sd,
                SECURITY_DESCRIPTOR_REVISION,
            ))?;
            check(SetSecurityDescriptorOwner(sd, owner.as_psid(), 0))?;
            check(SetSecurityDescriptorDacl(sd, 1, acl_ptr, 0))?;
            check(SetSecurityDescriptorControl(
                sd,
                SE_DACL_PROTECTED,
                SE_DACL_PROTECTED,
            ))?;
        }
        Ok(Descriptor {
            descriptor,
            acl,
            _owner: owner,
        })
    }

    /// Not inheritable. Valid while `self` lives.
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.as_ref() as *const SECURITY_DESCRIPTOR
                as *mut c_void,
            bInheritHandle: 0,
        }
    }

    pub(crate) fn acl(&self) -> *const ACL {
        self.acl.as_ptr() as *const ACL
    }
}

/// The access-allowed entries of an ACL as raw bytes, in order, and whether it held anything else.
///
/// # Safety
/// `acl` is null or points to a valid ACL.
unsafe fn entries(acl: *const ACL) -> io::Result<Vec<Vec<u8>>> {
    if acl.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: an all-zero ACL_SIZE_INFORMATION is a valid output buffer.
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid ACL and an output buffer of the size passed.
    check(unsafe {
        GetAclInformation(
            acl,
            &mut info as *mut ACL_SIZE_INFORMATION as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    })?;
    let mut out = Vec::with_capacity(info.AceCount as usize);
    for index in 0..info.AceCount {
        let mut ace = std::ptr::null_mut();
        // SAFETY: index is below the ACE count of a valid ACL.
        check(unsafe { GetAce(acl, index, &mut ace) })?;
        // SAFETY: every ACE starts with an ACE_HEADER whose AceSize covers the whole entry.
        let bytes = unsafe {
            let header = &*(ace as *const ACE_HEADER);
            std::slice::from_raw_parts(ace as *const u8, usize::from(header.AceSize)).to_vec()
        };
        out.push(bytes);
    }
    Ok(out)
}

/// What an object's descriptor says today: its owner, whether its DACL is protected, and its
/// entries as bytes.
pub(crate) struct Current {
    pub(crate) owner: Sid,
    pub(crate) protected: bool,
    pub(crate) entries: Vec<Vec<u8>>,
}

/// Reads the owner and DACL of the object behind `handle` (which needs `READ_CONTROL`).
pub(crate) fn read(handle: HANDLE, kind: SE_OBJECT_TYPE) -> io::Result<Current> {
    let mut owner = std::ptr::null_mut();
    let mut dacl = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: output pointers into a descriptor the call allocates, freed below with LocalFree.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            kind,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(win32(status));
    }
    let result = (|| {
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: the descriptor the call returned.
        check(unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) })?;
        Ok(Current {
            // SAFETY: the owner points into the returned descriptor.
            owner: unsafe { Sid::copy(owner) },
            protected: control & SE_DACL_PROTECTED != 0,
            // SAFETY: the DACL points into the returned descriptor.
            entries: unsafe { entries(dacl) }?,
        })
    })();
    // SAFETY: the descriptor was allocated by GetSecurityInfo for the caller to free.
    unsafe { LocalFree(descriptor) };
    result
}

/// Replaces the DACL of the object behind `handle` (which needs `READ_CONTROL` and `WRITE_DAC`)
/// with the protected one of `wanted`, unless it already is exactly that. The owner must be
/// `user` or `default_owner` (4.6): an object someone else owns is refused.
pub(crate) fn make_private(
    handle: HANDLE,
    wanted: &Descriptor,
    user: &Sid,
    default_owner: &Sid,
) -> Result<(), crate::PlatformError> {
    let now = read(handle, SE_FILE_OBJECT)
        .map_err(|e| crate::PlatformError::io("read the security descriptor", e))?;
    if now.owner != *user && now.owner != *default_owner {
        return Err(crate::PlatformError::PermissionDenied {
            what: "private path",
            detail: "the path is owned by another account".into(),
        });
    }
    // SAFETY: the descriptor's own ACL.
    let target = unsafe { entries(wanted.acl()) }
        .map_err(|e| crate::PlatformError::io("read the private ACL", e))?;
    if now.protected && now.entries == target {
        return Ok(());
    }
    // SAFETY: a handle with WRITE_DAC and a valid ACL that outlives the call.
    let status = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            wanted.acl(),
            std::ptr::null(),
        )
    };
    if status != 0 {
        return Err(crate::PlatformError::io(
            "set the private DACL",
            win32(status),
        ));
    }
    Ok(())
}
