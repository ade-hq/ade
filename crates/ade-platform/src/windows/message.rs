//! The system's own message, and the language it is written in (ADE-480).

use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

/// The first of the user's display languages, as a BCP 47 tag.
pub(crate) fn language() -> Option<String> {
    // Names of at most 85 characters each; the call fails, and nothing is read, if they do not fit.
    let mut names = [0u16; 512];
    let (mut count, mut size) = (0, names.len() as u32);
    // SAFETY: the buffer holds the given number of UTF-16 units and both counters are writable.
    let read = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut size)
    };
    if read == 0 || count == 0 {
        return None;
    }
    String::from_utf16(names.split(|unit| *unit == 0).next()?).ok()
}

/// Shows one message with one button and waits for it. The system names the button itself.
/// `false`: the process runs in the services' session, where nobody would ever see or press it,
/// as a start over SSH does, or the system refused.
#[cfg(feature = "window")]
pub fn system_message(title: &str, text: &str, detail: &str, _button: &str) -> bool {
    use std::ffi::OsStr;

    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };

    use super::win::wide;

    let mut session = 0;
    // SAFETY: the output pointer is writable for the duration of the call.
    let known = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    if known == 0 || session == 0 {
        return false;
    }
    let text = wide(OsStr::new(&format!("{text}\n\n{detail}")));
    let title = wide(OsStr::new(title));
    // SAFETY: both strings are NUL-terminated and outlive the call; no owner window is needed.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        ) != 0
    }
}
