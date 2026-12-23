//! The system's own message (ADE-480): `CFUserNotificationDisplayAlert`, which another process
//! draws, so it needs no `NSApplication`, no event loop and no main thread.

use std::ffi::c_ulong;
use std::ptr;

use core_foundation::base::{CFTypeRef, TCFType};
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUserNotificationDisplayAlert(
        timeout: f64,
        flags: c_ulong,
        icon: CFTypeRef,
        sound: CFTypeRef,
        localization: CFTypeRef,
        header: CFStringRef,
        message: CFStringRef,
        default_button: CFStringRef,
        alternate_button: CFStringRef,
        other_button: CFStringRef,
        response: *mut c_ulong,
    ) -> i32;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SessionGetInfo(session: u32, id: *mut u32, attributes: *mut u32) -> i32;
}

/// `callerSecuritySession` and `sessionHasGraphicAccess` (Security/AuthSession.h).
const CALLER_SESSION: u32 = u32::MAX;
const HAS_GRAPHIC_ACCESS: u32 = 0x10;
/// `kCFUserNotificationStopAlertLevel`.
const STOP_LEVEL: c_ulong = 0;

/// Shows one message with one button and waits for it. `false`: this session has no screen, as
/// one over SSH, or the system refused.
pub fn system_message(_title: &str, text: &str, detail: &str, button: &str) -> bool {
    let (mut id, mut attributes) = (0, 0);
    // SAFETY: both output pointers are writable for the duration of the call.
    let status = unsafe { SessionGetInfo(CALLER_SESSION, &mut id, &mut attributes) };
    if status != 0 || attributes & HAS_GRAPHIC_ACCESS == 0 {
        return false;
    }
    let (text, detail, button) = (
        CFString::new(text),
        CFString::new(detail),
        CFString::new(button),
    );
    let mut response = 0;
    // SAFETY: the strings outlive the call, every other reference may be null, and the response
    // is writable. No timeout: a person reads this.
    unsafe {
        CFUserNotificationDisplayAlert(
            0.0,
            STOP_LEVEL,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            text.as_concrete_TypeRef(),
            detail.as_concrete_TypeRef(),
            button.as_concrete_TypeRef(),
            ptr::null(),
            ptr::null(),
            &mut response,
        ) == 0
    }
}
