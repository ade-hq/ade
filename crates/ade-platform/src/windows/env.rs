//! The user's environment from their profile (contract 5.3).

use std::ffi::{OsString, c_void};
use std::io;
use std::os::windows::ffi::OsStringExt;

use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::win::{check, from_wide_ptr, owned, raw};
use crate::Environment;
use crate::portable::env::split_entry;

struct Block(*mut c_void);

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the block `CreateEnvironmentBlock` returned, freed once.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// The machine's and the user's variables as Windows gives them to a new sign-in, read now and
/// without this process's own. An error holds the OS's code and no value.
pub(super) fn from_profile() -> io::Result<Environment> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process and an output slot; the token is owned below.
    check(unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut token,
        )
    })?;
    let token = owned(token)?;
    let mut block = std::ptr::null_mut();
    // SAFETY: a token with the rights the call asks for, an output slot, and nothing inherited.
    check(unsafe { CreateEnvironmentBlock(&mut block, raw(&token), 0) })?;
    let block = Block(block);
    let mut env = Environment::new();
    let mut at = block.0.cast_const().cast::<u16>();
    loop {
        // SAFETY: the block is a row of NUL-terminated strings that ends with an empty one.
        let entry = unsafe { from_wide_ptr(at) };
        if entry.is_empty() {
            return Ok(env);
        }
        if let Some((name, value)) = split_entry(&entry) {
            env.set(OsString::from_wide(name), OsString::from_wide(value));
        }
        // SAFETY: the next string begins after this one's NUL, inside the block.
        at = unsafe { at.add(entry.len() + 1) };
    }
}
