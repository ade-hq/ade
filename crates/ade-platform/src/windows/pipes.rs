//! Windows pipes for children (contract 1.4.2, 1.5): anonymous pipes and the null device for piped
//! children, and the two named-pipe pairs of a pseudoconsole, whose ADE ends are overlapped.

use std::io;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
    PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, CreatePipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};

use super::security::{Allow, Descriptor, Sid};
use super::win::{check, is_code, owned, wide};

/// The size of each pipe buffer ADE asks for.
const BUFFER: u32 = 64 * 1024;

/// An anonymous pipe: (read end, write end), neither inheritable.
pub(super) fn anonymous() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read = std::ptr::null_mut();
    let mut write = std::ptr::null_mut();
    // SAFETY: two output handles; no security attributes, so neither end is inheritable.
    check(unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), BUFFER) })?;
    let read = owned(read)?;
    let write = owned(write)?;
    Ok((read, write))
}

/// The null device, readable and writable, not inheritable.
pub(super) fn null_device() -> io::Result<OwnedHandle> {
    let name = wide("NUL".as_ref());
    // SAFETY: a NUL-terminated name; the result is checked.
    owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    })
}

/// The four ends of a pseudoconsole's two pipes.
pub(super) struct ConsolePipes {
    /// ADE writes the terminal's input here (overlapped).
    pub(super) ade_input: OwnedHandle,
    /// ADE reads the terminal's output here (overlapped).
    pub(super) ade_output: OwnedHandle,
    /// The pseudoconsole reads input here (synchronous).
    pub(super) console_input: OwnedHandle,
    /// The pseudoconsole writes output here (synchronous).
    pub(super) console_output: OwnedHandle,
}

pub(super) fn console_pipes(user: &Sid) -> io::Result<ConsolePipes> {
    let descriptor = Descriptor::new(
        user,
        &[Allow {
            sid: user,
            mask: FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            flags: 0,
        }],
    )?;
    let (ade_input, console_input) = pair(true, &descriptor)?;
    let (ade_output, console_output) = pair(false, &descriptor)?;
    Ok(ConsolePipes {
        ade_input,
        ade_output,
        console_input,
        console_output,
    })
}

/// A named pipe with one instance and a name nobody else can have taken: (ADE's overlapped server
/// end, the pseudoconsole's synchronous client end). `outbound`: ADE writes.
fn pair(outbound: bool, descriptor: &Descriptor) -> io::Result<(OwnedHandle, OwnedHandle)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let attributes = descriptor.attributes();
    let mut attempt = 0;
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos())
            .unwrap_or(0);
        let name = format!(
            r"\\.\pipe\ade-pty-{}-{}-{nanos:08x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let name = wide(name.as_ref());
        let access = if outbound {
            PIPE_ACCESS_OUTBOUND
        } else {
            PIPE_ACCESS_INBOUND
        };
        // SAFETY: a NUL-terminated name and security attributes that outlive the call.
        let server = owned(unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                access | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                &attributes,
            )
        });
        let server = match server {
            Ok(server) => server,
            Err(error)
                if attempt < 8
                    && (is_code(&error, ERROR_ACCESS_DENIED)
                        || is_code(&error, ERROR_PIPE_BUSY)) =>
            {
                attempt += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let client_access = if outbound {
            GENERIC_READ
        } else {
            GENERIC_WRITE
        };
        // SAFETY: the pipe just created; no sharing, default security, synchronous I/O.
        let client = owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                client_access,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        })?;
        return Ok((server, client));
    }
}
