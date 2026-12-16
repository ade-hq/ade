//! Windows named-pipe endpoint and its preamble handshake (contract 2.3, 2.4): the owner-only
//! descriptor, the first instance, and the identity checks on both sides.

use std::io;
use std::os::windows::io::OwnedHandle;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows_sys::Win32::Security::{RevertToSelf, TOKEN_QUERY, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, OpenThreadToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

use super::process::open_process;
use super::security::{self, Allow, Descriptor, Sid};
use super::win::{check, is_code, owned, raw, signaled, wide};
use crate::{PeerRejection, PlatformError};

/// The buffer sizes tokio's `ServerOptions` uses, so every instance matches the first.
const BUFFER: u32 = 65_536;

/// Owner the user, one allowed entry for the user with read and write, nothing else (2.3).
pub(super) fn descriptor(user: &Sid) -> io::Result<Descriptor> {
    Descriptor::new(
        user,
        &[Allow {
            sid: user,
            mask: FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            flags: 0,
        }],
    )
}

/// The first instance, made without a runtime (the core binds before it starts one). With
/// `FILE_FLAG_FIRST_PIPE_INSTANCE`, a pipe of that name held by anyone gives `Conflict`. The
/// modes match tokio's `ServerOptions` defaults, which make the later instances.
pub(super) fn first_instance(
    name: &str,
    descriptor: &Descriptor,
) -> Result<OwnedHandle, PlatformError> {
    let wide_name = wide(name.as_ref());
    let attributes = descriptor.attributes();
    // SAFETY: a NUL-terminated name and security attributes that outlive the call.
    owned(unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    })
    .map_err(|error| {
        if is_code(&error, ERROR_ACCESS_DENIED) {
            PlatformError::Conflict {
                what: "local pipe",
                reason: "another process holds the endpoint's name".into(),
            }
        } else {
            PlatformError::io("create the named pipe", error)
        }
    })
}

/// The client's user and pid, read on a blocking thread once the preamble has arrived (2.4 step 4):
/// impersonate, open the thread token as self, read its user, revert.
pub(super) fn client_identity(pipe: HANDLE) -> io::Result<(Sid, Option<u32>)> {
    // SAFETY: a connected server end from which data has been read.
    check(unsafe { ImpersonateNamedPipeClient(pipe) })?;
    let mut token = std::ptr::null_mut();
    // SAFETY: this thread's own token, opened as self at identification level.
    let user = check(unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) })
        .and_then(|()| owned(token))
        .and_then(|token| security::token_sid(raw(&token), TokenUser));
    // SAFETY: ends the impersonation this thread started above.
    if unsafe { RevertToSelf() } == 0 {
        // Microsoft: if RevertToSelf fails, shut the process down; this thread would go on as the
        // client (2.4).
        std::process::abort();
    }
    let user = user?;
    let mut pid = 0u32;
    // SAFETY: a connected server end and an output slot.
    let pid = (unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } != 0).then_some(pid);
    Ok((user, pid))
}

fn rejected(reason: PeerRejection) -> PlatformError {
    PlatformError::PeerRejected { reason }
}

/// The client's check of the server (2.4 step 2): the process behind the pipe runs as `user`, is
/// alive, and is still the pipe's server. Returns its pid.
pub(super) fn check_server(pipe: HANDLE, user: &Sid) -> Result<u32, PlatformError> {
    let mut pid = 0u32;
    // SAFETY: a connected client end and an output slot.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        return Err(rejected(PeerRejection::NoCredentials));
    }
    let process = match open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
        Ok(Some(process)) => process,
        Ok(None) => return Err(rejected(PeerRejection::NoCredentials)),
        Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => {
            return Err(rejected(PeerRejection::OtherUser));
        }
        Err(_) => return Err(rejected(PeerRejection::NoCredentials)),
    };
    match security::process_sid(raw(&process), TokenUser) {
        Ok(found) if found == *user => {}
        Ok(_) => return Err(rejected(PeerRejection::OtherUser)),
        Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => {
            return Err(rejected(PeerRejection::OtherUser));
        }
        Err(_) => return Err(rejected(PeerRejection::NoCredentials)),
    }
    if signaled(raw(&process)) {
        return Err(rejected(PeerRejection::NoCredentials));
    }
    let mut again = 0u32;
    // SAFETY: as above.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut again) } == 0 || again != pid {
        return Err(rejected(PeerRejection::NoCredentials));
    }
    Ok(pid)
}
