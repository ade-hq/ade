//! Small Win32 helpers the Windows modules share: UTF-16 strings, owned handles, events and the
//! mapping of Win32 errors to `PlatformError`.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, ResetEvent, SYNCHRONIZATION_ACCESS_RIGHTS, SetEvent,
    WaitForSingleObject,
};
use windows_sys::core::BOOL;

use crate::PlatformError;

/// `text` as UTF-16 with a terminating NUL.
pub(super) fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

/// `text` as UTF-16 without a terminating NUL.
pub(super) fn units(text: &OsStr) -> Vec<u16> {
    text.encode_wide().collect()
}

pub(super) fn wide_path(path: &Path) -> Vec<u16> {
    wide(path.as_os_str())
}

/// A NUL-terminated UTF-16 string the OS returned, without the NUL.
///
/// # Safety
/// `text` is null or points to a NUL-terminated UTF-16 string.
pub(super) unsafe fn from_wide_ptr(text: *const u16) -> Vec<u16> {
    if text.is_null() {
        return Vec::new();
    }
    let mut len = 0;
    // SAFETY: the caller promises a NUL-terminated string.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: the `len` units before the NUL are readable.
    unsafe { std::slice::from_raw_parts(text, len) }.to_vec()
}

pub(super) fn last_error() -> io::Error {
    io::Error::last_os_error()
}

/// Ok for a nonzero BOOL, otherwise the thread's last error.
pub(super) fn check(ok: BOOL) -> io::Result<()> {
    if ok != 0 { Ok(()) } else { Err(last_error()) }
}

/// The error of a call that returns a Win32 error code instead of setting the last error.
pub(super) fn win32(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

pub(super) fn is_code(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

/// Takes ownership of a handle a Win32 call returned; null and `INVALID_HANDLE_VALUE` are the
/// call's failure, reported with the thread's last error.
pub(super) fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    // SAFETY: a valid handle the caller has just received and owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub(super) fn raw(handle: &impl AsRawHandle) -> HANDLE {
    handle.as_raw_handle()
}

/// Maps the errors a launch can meet to the contract's codes (1.2).
pub(super) fn spawn_error(op: &'static str, error: io::Error) -> PlatformError {
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_DIRECTORY) => {
            PlatformError::NotFound {
                what: "program or working directory",
                detail: error.to_string(),
            }
        }
        Some(ERROR_ACCESS_DENIED) => PlatformError::PermissionDenied {
            what: "start process",
            detail: error.to_string(),
        },
        _ => PlatformError::io(op, error),
    }
}

/// Milliseconds for a Win32 wait, rounded up so a short positive wait is never 0.
pub(super) fn millis(wait: Duration) -> u32 {
    let ms = wait.as_millis();
    let ms = if Duration::from_millis(ms as u64) < wait {
        ms + 1
    } else {
        ms
    };
    u32::try_from(ms).unwrap_or(u32::MAX - 1).min(u32::MAX - 1)
}

/// A Win32 event, not inheritable.
pub(super) struct Event(OwnedHandle);

impl Event {
    pub(super) fn new(manual_reset: bool) -> io::Result<Self> {
        // SAFETY: an unnamed event with default security; the result is checked.
        let handle = unsafe {
            CreateEventW(
                std::ptr::null(),
                BOOL::from(manual_reset),
                0,
                std::ptr::null(),
            )
        };
        owned(handle).map(Event)
    }

    /// The manual-reset event `name`: a new one with `attributes`, or the one that already has the
    /// name, whoever made it.
    pub(super) fn named(name: &str, attributes: &SECURITY_ATTRIBUTES) -> io::Result<Self> {
        let name = wide(name.as_ref());
        // SAFETY: a NUL-terminated name and attributes that outlive the call; checked below.
        owned(unsafe { CreateEventW(attributes, 1, 0, name.as_ptr()) }).map(Event)
    }

    /// The existing event `name`.
    pub(super) fn open(name: &str, access: SYNCHRONIZATION_ACCESS_RIGHTS) -> io::Result<Self> {
        let name = wide(name.as_ref());
        // SAFETY: a NUL-terminated name; the result is checked.
        owned(unsafe { OpenEventW(access, 0, name.as_ptr()) }).map(Event)
    }

    pub(super) fn reset(&self) {
        // SAFETY: a valid event handle.
        unsafe { ResetEvent(self.raw()) };
    }

    pub(super) fn raw(&self) -> HANDLE {
        raw(&self.0)
    }

    pub(super) fn set(&self) {
        // SAFETY: a valid event handle.
        unsafe { SetEvent(self.raw()) };
    }

    pub(super) fn is_set(&self) -> bool {
        // SAFETY: a zero-timeout wait on a valid event handle.
        unsafe { WaitForSingleObject(self.raw(), 0) == WAIT_OBJECT_0 }
    }

    /// True when the event was set within `wait`.
    pub(super) fn wait(&self, wait: Duration) -> bool {
        // SAFETY: a bounded wait on a valid event handle.
        unsafe { WaitForSingleObject(self.raw(), millis(wait)) == WAIT_OBJECT_0 }
    }
}

/// Whether the process or thread behind `handle` has ended.
pub(super) fn signaled(handle: HANDLE) -> bool {
    // SAFETY: a zero-timeout wait on a handle the caller keeps open.
    unsafe { WaitForSingleObject(handle, 0) != WAIT_TIMEOUT }
}
