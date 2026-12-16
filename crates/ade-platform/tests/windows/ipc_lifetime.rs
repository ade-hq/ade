//! Native Windows IPC and instance rows (card W2's IPC half; contract 2, 3.1, 9.3, 10).
//!
//! The lifetime rows that need W2's per-user service (install, start, stop, stop-and-hold and
//! autostart) are left out: those calls return `Unsupported` on Windows until W2 lands (contract
//! 3, "Windows"). The instance lock, the record and the named pipe are here.
#![cfg(target_os = "windows")]

#[path = "../contract/mod.rs"]
mod suite;

#[path = "acl.rs"]
mod acl;

use std::os::windows::io::AsRawHandle;
use std::ptr::null;
use std::time::Instant;

use ade_platform::{EndpointAddress, HANDSHAKE_BOUND, PREAMBLE, PeerRejection, PlatformError};
use suite::harness::{SLACK, WAIT, bounded, native, runtime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::SE_KERNEL_OBJECT;
use windows_sys::Win32::Security::{
    GetTokenInformation, RevertToSelf, SECURITY_IMPERSONATION_LEVEL, SecurityIdentification,
    TOKEN_QUERY, TokenImpersonationLevel,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, READ_CONTROL,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

crate::ipc_tests!(crate::suite::harness::native);
crate::contract_group!(lifetime, crate::suite::harness::native, lifetime:
    instance_second_refused, instance_released_on_kill, instance_record);

fn pipe_name(endpoint: &EndpointAddress) -> String {
    match endpoint {
        EndpointAddress::NamedPipe(name) => name.clone(),
        other => panic!("Windows serves a named pipe, not {other:?}"),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The other half of `ipc_bind_private` (2.3): the pipe's descriptor read back from the OS has
/// the user as owner and one entry, the user's, with read and write; no Everyone, no anonymous
/// logon, which the default descriptor would add.
#[test]
fn windows_pipe_descriptor() {
    bounded("windows_pipe_descriptor", || {
        let env = native("windows_pipe_descriptor");
        let guard = env.platform.lifetime.acquire_instance().expect("lock");
        let _listener = env.platform.ipc.bind(&guard).expect("bind");
        let name = wide(&pipe_name(&env.platform.ipc.address().expect("address")));
        // Opening the pipe connects to the listening instance; READ_CONTROL is enough to read its
        // descriptor. The listener drops this client once its handshake time runs out.
        // SAFETY: a NUL-terminated name; the handle is closed below.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                READ_CONTROL,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(
            handle,
            INVALID_HANDLE_VALUE,
            "{}",
            std::io::Error::last_os_error()
        );
        let read = acl::read(handle, SE_KERNEL_OBJECT);
        // SAFETY: the handle opened above.
        unsafe { CloseHandle(handle) };
        let ade_platform::UserId::Sid(user) = env.platform.processes.current_user() else {
            panic!("Windows names users by SID");
        };
        assert_eq!(read.owner, user, "{read:?}");
        assert_eq!(
            read.entries,
            [acl::Entry {
                kind: acl::ALLOWED,
                flags: 0,
                mask: FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                sid: user,
            }]
        );
    });
}

/// A client that connects and says nothing does not hold the listener: another client is
/// accepted at once, and the silent one is dropped with `HandshakeTimeout` after 2 s (2.4).
#[test]
fn windows_silent_client_does_not_block() {
    bounded("windows_silent_client_does_not_block", || {
        let env = native("windows_silent_client_does_not_block");
        let guard = env.platform.lifetime.acquire_instance().expect("lock");
        let mut listener = env.platform.ipc.bind(&guard).expect("bind");
        let name = pipe_name(&env.platform.ipc.address().expect("address"));
        runtime().block_on(async {
            let mut silent = ClientOptions::new().open(&name).expect("a silent client");
            let started = Instant::now();
            let (accepted, client) =
                tokio::join!(listener.accept(), env.platform.ipc.connect(WAIT));
            let mut accepted = accepted.expect("the second client is accepted");
            let mut client = client.expect("the second client connects");
            assert!(
                started.elapsed() < HANDSHAKE_BOUND,
                "accepted after {:?}",
                started.elapsed()
            );
            client.stream.write_all(b"ping").await.expect("write");
            let mut ping = [0u8; 4];
            accepted.stream.read_exact(&mut ping).await.expect("read");
            assert_eq!(&ping, b"ping");

            let rejected = tokio::time::timeout(HANDSHAKE_BOUND + SLACK, listener.accept())
                .await
                .expect("the silent client's handshake ends in time");
            assert!(
                matches!(
                    rejected,
                    Err(PlatformError::PeerRejected {
                        reason: PeerRejection::HandshakeTimeout
                    })
                ),
                "{:?}",
                rejected.err()
            );
            let mut byte = [0u8; 1];
            let gone = tokio::time::timeout(SLACK, silent.read(&mut byte))
                .await
                .expect("the silent client sees the pipe close");
            assert!(matches!(gone, Ok(0) | Err(_)), "{gone:?}");
        });
    });
}

/// The client opens the pipe at identification level (2.4 step 1): a server sees who the client
/// is but cannot act as the client. A test server of the same user reads the level from the
/// token it gets by impersonating.
#[test]
fn windows_client_identification_only() {
    bounded("windows_client_identification_only", || {
        let env = native("windows_client_identification_only");
        let name = pipe_name(&env.platform.ipc.address().expect("address"));
        runtime().block_on(async {
            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
                .expect("a test server");
            let serve = async {
                server.connect().await.expect("a client");
                let mut server = server;
                let mut preamble = [0u8; 4];
                server
                    .read_exact(&mut preamble)
                    .await
                    .expect("the preamble");
                assert_eq!(preamble, PREAMBLE);
                // Impersonation is per thread: no await between it and the revert.
                // SAFETY: a connected server end that has read data; the token is closed and the
                // thread reverted before the block ends.
                unsafe {
                    assert_ne!(
                        ImpersonateNamedPipeClient(server.as_raw_handle()),
                        0,
                        "{}",
                        GetLastError()
                    );
                    let mut token = std::ptr::null_mut();
                    let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
                    let open_error = GetLastError();
                    assert_ne!(RevertToSelf(), 0, "revert");
                    assert_ne!(opened, 0, "OpenThreadToken: {open_error}");
                    let mut level: SECURITY_IMPERSONATION_LEVEL = -1;
                    let mut len = 0u32;
                    let ok = GetTokenInformation(
                        token,
                        TokenImpersonationLevel,
                        (&mut level as *mut SECURITY_IMPERSONATION_LEVEL).cast(),
                        std::mem::size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
                        &mut len,
                    );
                    let info_error = GetLastError();
                    CloseHandle(token);
                    assert_ne!(ok, 0, "GetTokenInformation: {info_error}");
                    level
                }
            };
            let (level, client) = tokio::join!(serve, env.platform.ipc.connect(WAIT));
            client.expect("the client accepts a server of its own user");
            assert_eq!(level, SecurityIdentification);
        });
    });
}
