//! Windows command-line quoting by the Microsoft C runtime rules, and the `cmd.exe` rule for
//! `.cmd` and `.bat` programs (contract 1.5). Owned by card W1; this is P0's stub.

use std::ffi::OsStr;

use crate::error::PlatformError;

/// The command line for `program` and `args`. Stub until W1: `Unsupported`.
pub fn command_line(program: &OsStr, args: &[&OsStr]) -> Result<Vec<u16>, PlatformError> {
    let _ = (program, args);
    Err(PlatformError::unsupported("Windows command-line quoting"))
}
