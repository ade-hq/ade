//! The user's `Run` key: start at login when the task cannot be registered (contract 3.3).

use std::ffi::OsStr;
use std::io;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

use super::win::{wide, win32};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command line under `name`; None when there is no such value.
pub(super) fn read(name: &str) -> io::Result<Option<String>> {
    let (key, name) = (wide(OsStr::new(KEY)), wide(OsStr::new(name)));
    let mut buffer = vec![0u16; 1024];
    loop {
        let mut bytes = (buffer.len() * 2) as u32;
        // SAFETY: NUL-terminated names and a buffer of the length passed.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match status {
            ERROR_SUCCESS => {
                let text = &buffer[..bytes as usize / 2];
                let end = text.iter().position(|&unit| unit == 0);
                return Ok(Some(String::from_utf16_lossy(
                    &text[..end.unwrap_or(text.len())],
                )));
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA if buffer.len() < 1 << 20 => buffer.resize(buffer.len() * 4, 0),
            code => return Err(win32(code)),
        }
    }
}

pub(super) fn write(name: &str, command_line: &str) -> io::Result<()> {
    let (key, name) = (wide(OsStr::new(KEY)), wide(OsStr::new(name)));
    let data = wide(OsStr::new(command_line));
    // SAFETY: NUL-terminated names and a NUL-terminated string of the length passed.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    done(status)
}

/// Ok also when there was no such value.
pub(super) fn delete(name: &str) -> io::Result<()> {
    let (key, name) = (wide(OsStr::new(KEY)), wide(OsStr::new(name)));
    // SAFETY: NUL-terminated names.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    done(status)
}

fn done(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(win32(status))
    }
}
