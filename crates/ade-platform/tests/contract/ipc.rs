//! IPC rows of 9.3 (contract 2).

use std::time::{Duration, Instant};

use ade_platform::{EndpointAddress, PeerRejection, PlatformConfig, PlatformError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::harness::{Env, SLACK, WAIT, runtime};

pub fn rendezvous_one_answer(env: &Env) {
    let paths = &env.platform.paths;
    let first = paths.rendezvous().expect("rendezvous");
    assert_eq!(paths.rendezvous().expect("rendezvous"), first);
    assert_eq!(env.platform.ipc.address().expect("address"), first.endpoint);
    assert!(first.lock.starts_with(&first.runtime_dir));
    if let EndpointAddress::UnixSocket(socket) = &first.endpoint {
        assert!(socket.starts_with(&first.runtime_dir));
    }
    let refused = ade_platform::native(PlatformConfig {
        root_override: Some(env.dir.join("root")),
        ..PlatformConfig::default()
    });
    assert_eq!(refused.err().map(|e| e.code()), Some("invalid_input"));
    if env.windows {
        return; // A pipe name does not grow with the root.
    }
    let long = env.dir.join("r".repeat(120));
    let platform = env.platform_at(&long).expect("platform");
    assert_eq!(
        platform.paths.rendezvous().err().map(|e| e.code()),
        Some("path_too_long")
    );
    assert_eq!(
        platform.ipc.address().err().map(|e| e.code()),
        Some("path_too_long")
    );
    let rt = runtime();
    let connect = rt.block_on(platform.ipc.connect(Duration::from_millis(100)));
    assert_eq!(connect.err().map(|e| e.code()), Some("path_too_long"));
    match platform.lifetime.acquire_instance() {
        Ok(guard) => {
            assert_eq!(
                platform.ipc.bind(&guard).err().map(|e| e.code()),
                Some("path_too_long")
            );
        }
        Err(e) => assert_eq!(e.code(), "path_too_long"),
    }
}

pub fn ipc_bind_private(env: &Env) {
    let guard = env.platform.lifetime.acquire_instance().expect("lock");
    let _listener = env.platform.ipc.bind(&guard).expect("bind");
    let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
    // A socket's directory and the socket itself. A named pipe (Windows, or the fakes' Windows
    // model) has neither; reading its security descriptor back (2.4) needs W2's Windows code, so
    // W2's `tests/windows/ipc_lifetime.rs` carries that half of this row.
    #[cfg(unix)]
    if let EndpointAddress::UnixSocket(socket) = &rendezvous.endpoint {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| {
            std::fs::symlink_metadata(p).map(|m| m.permissions().mode() & 0o777)
        };
        assert_eq!(mode(&rendezvous.runtime_dir).expect("runtime dir"), 0o700);
        if let Ok(socket_mode) = mode(socket) {
            assert_eq!(socket_mode, 0o600);
        }
    }
    let _ = rendezvous;
}

pub fn ipc_stale_socket_replaced(env: &Env) {
    #[cfg(unix)]
    {
        let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
        let EndpointAddress::UnixSocket(socket) = &rendezvous.endpoint else {
            ade_platform::fixture_fs::left_out("the endpoint has no Unix socket file");
            return;
        };
        env.platform
            .paths
            .ensure_private_dir(&rendezvous.runtime_dir)
            .expect("dir");
        drop(std::os::unix::net::UnixListener::bind(socket).expect("leave a stale socket"));
        assert!(socket.exists());
        let guard = env.platform.lifetime.acquire_instance().expect("lock");
        let _listener = env
            .platform
            .ipc
            .bind(&guard)
            .expect("a stale socket of ours is replaced");
    }
    #[cfg(not(unix))]
    {
        let _ = env;
        ade_platform::fixture_fs::left_out("the fixture needs a native Unix socket");
    }
}

pub fn ipc_foreign_file_refused(env: &Env) {
    let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
    let EndpointAddress::UnixSocket(socket) = &rendezvous.endpoint else {
        ade_platform::fixture_fs::left_out("the endpoint has no Unix socket file");
        return;
    };
    env.platform
        .paths
        .ensure_private_dir(&rendezvous.runtime_dir)
        .expect("dir");
    std::fs::write(socket, b"not a socket").expect("foreign file");
    let guard = env.platform.lifetime.acquire_instance().expect("lock");
    let err = env.platform.ipc.bind(&guard).err().expect("refused");
    assert_eq!(err.code(), "conflict", "{err}");
    assert_eq!(std::fs::read(socket).expect("kept"), b"not a socket");
}

pub fn ipc_same_user_accepted(env: &Env) {
    let guard = env.platform.lifetime.acquire_instance().expect("lock");
    let mut listener = env.platform.ipc.bind(&guard).expect("bind");
    let client = env.restart();
    let rt = runtime();
    rt.block_on(async {
        let (server, connected) = tokio::join!(listener.accept(), client.ipc.connect(WAIT));
        let mut server = server.expect("accept");
        let mut connected = connected.expect("connect");
        assert_eq!(server.peer.user, env.platform.processes.current_user());
        assert_eq!(connected.peer.user, env.platform.processes.current_user());
        if !cfg!(target_os = "macos") || env.is_fake() {
            assert!(server.peer.pid.is_some());
        }
        connected.stream.write_all(b"ping").await.expect("write");
        let mut buf = [0u8; 4];
        server.stream.read_exact(&mut buf).await.expect("read");
        assert_eq!(
            &buf, b"ping",
            "the first byte the core reads is the client's"
        );
        server.stream.write_all(b"pong").await.expect("write");
        connected.stream.read_exact(&mut buf).await.expect("read");
        assert_eq!(&buf, b"pong");
    });
}

pub fn current_user_matches_peer(env: &Env) {
    ipc_same_user_accepted(env);
}

pub fn ipc_other_user_rejected(env: &Env) {
    let guard = env.platform.lifetime.acquire_instance().expect("lock");
    let mut listener = env.platform.ipc.bind(&guard).expect("bind");
    let Some(sent) = env.connect_as_other_user() else {
        ade_platform::fixture_fs::left_out("the native fixture needs a second user account");
        return; // Needs a second account (9.3).
    };
    assert!(sent);
    let rt = runtime();
    rt.block_on(async {
        let rejected = listener.accept().await.err().expect("rejected");
        assert!(matches!(
            rejected,
            PlatformError::PeerRejected {
                reason: PeerRejection::OtherUser
            }
        ));
        let client = env.restart();
        let (server, connected) = tokio::join!(listener.accept(), client.ipc.connect(WAIT));
        assert!(
            server.is_ok() && connected.is_ok(),
            "the listener stays usable"
        );
    });
}

pub fn ipc_connect_waits_for_server(env: &Env) {
    let client = env.restart();
    let rt = runtime();
    rt.block_on(async {
        let server = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let guard = env.platform.lifetime.acquire_instance().expect("lock");
            let mut listener = env.platform.ipc.bind(&guard).expect("bind");
            let accepted = listener.accept().await;
            (accepted.is_ok(), guard, listener)
        };
        let (connected, (accepted, _guard, _listener)) =
            tokio::join!(client.ipc.connect(Duration::from_secs(5)), server);
        assert!(connected.is_ok(), "{:?}", connected.err());
        assert!(accepted);
    });
}

pub fn ipc_connect_timeout(env: &Env) {
    let rt = runtime();
    let timeout = Duration::from_millis(300);
    let started = Instant::now();
    let result = rt.block_on(env.platform.ipc.connect(timeout));
    assert!(result.is_err());
    let took = started.elapsed();
    assert!(
        took >= timeout && took <= timeout + Duration::from_secs(2) + SLACK,
        "{took:?}"
    );
}

pub fn ipc_server_identity_checked(env: &Env) {
    // A same-user server passing the check is `ipc_same_user_accepted`. Here a server of another
    // user holds the endpoint, which natively needs a second account (9.3): the fakes model it.
    let Some(_server) = env.serve_as_other_user() else {
        ade_platform::fixture_fs::left_out("the native fixture needs a second user account");
        return;
    };
    let rt = runtime();
    let started = Instant::now();
    let refused = rt.block_on(env.platform.ipc.connect(WAIT));
    assert!(
        matches!(
            refused,
            Err(PlatformError::PeerRejected {
                reason: PeerRejection::OtherUser
            })
        ),
        "{:?}",
        refused.err()
    );
    assert!(
        started.elapsed() < WAIT,
        "refused at once, not after the timeout"
    );
}
