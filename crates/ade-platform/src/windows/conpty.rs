//! The Windows pseudoconsole (contract 1.4.2): created with flags 0, never
//! `PSEUDOCONSOLE_INHERIT_CURSOR`, so it never asks ADE for the cursor position.

use std::io;
use std::os::windows::io::OwnedHandle;

use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};

use super::win::raw;
use crate::PtySize;

/// One pseudoconsole. Not closed on drop: `close` runs on a thread of its own (1.4.3).
pub(super) struct ConPty(HPCON);

fn coord(size: PtySize) -> COORD {
    // PtySize keeps both within 2..=500, which fits COORD's i16 fields.
    COORD {
        X: size.cols() as i16,
        Y: size.rows() as i16,
    }
}

fn hresult(result: i32) -> io::Result<()> {
    if result >= 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result))
    }
}

impl ConPty {
    /// `input` is the end the pseudoconsole reads, `output` the end it writes; both synchronous.
    /// It duplicates them, so the caller closes its copies once the child has started.
    pub(super) fn create(
        size: PtySize,
        input: &OwnedHandle,
        output: &OwnedHandle,
    ) -> io::Result<ConPty> {
        let mut console: HPCON = 0;
        // SAFETY: two valid pipe handles and an output slot for the new pseudoconsole.
        hresult(unsafe {
            CreatePseudoConsole(coord(size), raw(input), raw(output), 0, &mut console)
        })?;
        Ok(ConPty(console))
    }

    pub(super) fn handle(&self) -> HPCON {
        self.0
    }

    pub(super) fn resize(&self, size: PtySize) -> io::Result<()> {
        // SAFETY: a pseudoconsole this value owns and has not closed.
        hresult(unsafe { ResizePseudoConsole(self.0, coord(size)) })
    }

    /// May wait until the output pipe is drained or closed on builds before Windows 11 24H2.
    pub(super) fn close(self) {
        // SAFETY: closes the pseudoconsole once; `self` is consumed.
        unsafe { ClosePseudoConsole(self.0) };
    }
}
