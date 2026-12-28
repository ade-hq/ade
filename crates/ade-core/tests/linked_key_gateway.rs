//! The dormant linked-key gateway over HTTP and loopback, without a vendor.
use std::{fs, io, net::Ipv4Addr, sync::Arc, time::Duration};

use ade_core::gateway::{BindError, Binding, Gateway, LiveGenerations};
use ade_platform::{Paths, fake};
use reqwest::{Client, StatusCode};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use uuid::Uuid;

const DEADLINE: Duration = Duration::from_secs(5);
const REQUEST: &str = "/v1/messages";

fn installation() -> (TempDir, Arc<dyn Paths>, fake::FakeHandle) {
    let home = tempfile::tempdir().unwrap();
    let (platform, handle) = fake::platform(fake::FakeConfig::new(home.path())).unwrap();
    (home, platform.paths, handle)
}

fn binding(generation: u64) -> Binding {
    Binding {
        terminal_id: Uuid::now_v7(),
        generation,
        account_id: Uuid::now_v7(),
    }
}

fn client() -> Client {
    Client::builder()
        .no_proxy()
        .timeout(DEADLINE)
        .build()
        .unwrap()
}

fn serve(gateway: Arc<Gateway>) -> JoinHandle<io::Result<()>> {
    tokio::spawn(async move { gateway.serve().await })
}

async fn stop(server: JoinHandle<io::Result<()>>) {
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn only_the_current_generation_can_use_its_pass() {
    let (_home, paths, _) = installation();
    let gateway = Arc::new(
        Gateway::bind(paths.as_ref(), LiveGenerations::None)
            .await
            .unwrap(),
    );
    let client = client();
    let uri = format!("{}{REQUEST}", gateway.origin());
    let original = binding(1);
    let (pass, _) = gateway.passes().issue(original).unwrap();
    let other_account = Binding {
        account_id: Uuid::now_v7(),
        ..original
    };
    assert!(gateway.passes().issue(other_account).is_err());
    let server = serve(Arc::clone(&gateway));

    let missing = client.post(&uri).send().await.unwrap();
    assert_eq!(
        missing.status(),
        StatusCode::UNAUTHORIZED,
        "a missing pass was accepted"
    );
    let wrong = client
        .post(&uri)
        .bearer_auth("not-a-generation-pass")
        .send()
        .await
        .unwrap();
    assert_eq!(
        wrong.status(),
        StatusCode::UNAUTHORIZED,
        "an unknown pass was accepted"
    );
    let admitted = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(admitted.status(), StatusCode::SERVICE_UNAVAILABLE);
    let matching = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .header("x-api-key", pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(matching.status(), StatusCode::SERVICE_UNAVAILABLE);
    let conflicting = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .header("x-api-key", "different-credential")
        .send()
        .await
        .unwrap();
    assert_eq!(conflicting.status(), StatusCode::BAD_REQUEST);

    let next = Binding {
        generation: 2,
        ..original
    };
    gateway.passes().retire(original);
    let ended = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(
        ended.status(),
        StatusCode::UNAUTHORIZED,
        "a retired pass was accepted"
    );
    let (replacement, _) = gateway.passes().issue(next).unwrap();
    gateway.passes().retire(original);
    let active = client
        .post(&uri)
        .header("x-api-key", replacement.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(active.status(), StatusCode::SERVICE_UNAVAILABLE);
    stop(server).await;
}

#[tokio::test]
async fn rejects_a_missing_pass_without_waiting_for_the_body() {
    let (_home, paths, _) = installation();
    let gateway = Arc::new(
        Gateway::bind(paths.as_ref(), LiveGenerations::None)
            .await
            .unwrap(),
    );
    let server = serve(Arc::clone(&gateway));
    let mut connection = TcpStream::connect(gateway.address()).await.unwrap();
    connection
        .write_all(b"POST /v1/messages HTTP/1.1\r\nHost: localhost\r\nContent-Length: 128\r\n\r\n")
        .await
        .unwrap();

    let mut response = [0; 12];
    timeout(DEADLINE, connection.read_exact(&mut response))
        .await
        .expect("the listener waited for an unauthenticated body")
        .unwrap();
    assert_eq!(&response, b"HTTP/1.1 401");
    stop(server).await;
}

#[tokio::test]
async fn the_refusal_survives_a_body_still_being_sent() {
    let (_home, paths, _) = installation();
    let gateway = Arc::new(
        Gateway::bind(paths.as_ref(), LiveGenerations::None)
            .await
            .unwrap(),
    );
    let server = serve(Arc::clone(&gateway));
    let mut connection = TcpStream::connect(gateway.address()).await.unwrap();
    let body = vec![b'x'; 300 * 1024];
    let header = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        body.len(),
    );
    connection.write_all(header.as_bytes()).await.unwrap();
    let mut response = [0; 12];
    timeout(DEADLINE, connection.read_exact(&mut response))
        .await
        .expect("the refusal waited for the body")
        .unwrap();
    assert_eq!(&response, b"HTTP/1.1 401");

    let mut tail = [0; b" Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".len()];
    timeout(DEADLINE, connection.read_exact(&mut tail))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        &tail,
        b" Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    assert!(
        timeout(Duration::from_millis(100), connection.read_u8())
            .await
            .is_err(),
        "the refused connection closed before the client could finish sending",
    );
    timeout(DEADLINE, async {
        connection.write_all(&body).await?;
        connection.shutdown().await?;
        let mut end = Vec::new();
        connection.read_to_end(&mut end).await?;
        Ok::<_, io::Error>(())
    })
    .await
    .expect("the refused connection never closed")
    .expect("the refused connection reset while the client was still sending");
    stop(server).await;
}

#[tokio::test]
async fn saves_the_port_when_directory_sync_is_unsupported() {
    let (_home, paths, handle) = installation();
    handle.set_faults(|faults| faults.paths.sync_dir = fake::Durability::Unsupported);
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .expect("unsupported directory sync prevented the first bind");
    let address = gateway.address();
    drop(gateway);
    let rebound = Gateway::bind(paths.as_ref(), LiveGenerations::Present)
        .await
        .unwrap();
    assert_eq!(rebound.address(), address);
}

#[cfg(feature = "test-loopback")]
#[tokio::test]
async fn a_failed_accept_does_not_take_the_listener_down() {
    let (_home, paths, _) = installation();
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let uri = format!("{}{REQUEST}", gateway.origin());
    let server = tokio::spawn(async move {
        gateway
            .serve_after_accept_error(io::ErrorKind::ConnectionAborted)
            .await
    });
    let response = client()
        .post(uri)
        .send()
        .await
        .expect("one failed accept ended the gateway");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    stop(server).await;
}

#[tokio::test]
async fn same_installation_reattaches_only_the_original_live_binding() {
    let (_home, paths, _) = installation();
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let address = gateway.address();
    let origin = gateway.origin();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    let original = binding(1);
    let (pass, record) = gateway.passes().issue(original).unwrap();
    let saved = serde_json::to_vec(&record).unwrap();
    assert!(
        !saved
            .windows(pass.as_str().len())
            .any(|part| part == pass.as_str().as_bytes())
    );
    drop(gateway);

    let restored = Arc::new(
        Gateway::bind(paths.as_ref(), LiveGenerations::Present)
            .await
            .unwrap(),
    );
    assert_eq!(restored.address(), address);
    let record = serde_json::from_slice(&saved).unwrap();
    for wrong in [
        Binding {
            account_id: Uuid::now_v7(),
            ..original
        },
        Binding {
            terminal_id: Uuid::now_v7(),
            ..original
        },
        Binding {
            generation: 2,
            ..original
        },
    ] {
        assert!(
            restored.passes().restore(wrong, &record).is_err(),
            "a different live binding restored the pass"
        );
    }
    let client = client();
    let server = serve(Arc::clone(&restored));
    let uri = format!("{origin}{REQUEST}");
    let before_restore = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(before_restore.status(), StatusCode::UNAUTHORIZED);
    restored.passes().restore(original, &record).unwrap();
    let after_restore = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(after_restore.status(), StatusCode::SERVICE_UNAVAILABLE);
    stop(server).await;
}

#[tokio::test]
async fn a_taken_port_refuses_a_live_generation_and_moves_only_when_idle() {
    let (_home, paths, _) = installation();
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let address = gateway.address();
    drop(gateway);
    let occupying_listener = TcpListener::bind(address).await.unwrap();
    assert!(
        matches!(
            Gateway::bind(paths.as_ref(), LiveGenerations::Present).await,
            Err(BindError::AddressInUse(occupied)) if occupied == address
        ),
        "a taken live port must be reported without moving the gateway",
    );
    let moved = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .expect("an idle gateway did not replace its taken port");
    assert_ne!(
        moved.address(),
        address,
        "the reported gateway port is occupied"
    );
    let moved_address = moved.address();
    drop(moved);
    drop(occupying_listener);
    let rebound = Gateway::bind(paths.as_ref(), LiveGenerations::Present)
        .await
        .unwrap();
    assert_eq!(rebound.address(), moved_address);
}

#[tokio::test]
async fn a_broken_port_record_is_replaced_only_when_idle() {
    let (_home, paths, _) = installation();
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let record = paths.dirs().state.join("linked-key-gateway/port");
    drop(gateway);
    fs::write(&record, "not a port").unwrap();
    assert!(
        matches!(
            Gateway::bind(paths.as_ref(), LiveGenerations::Present).await,
            Err(BindError::PortRecord)
        ),
        "a live gateway accepted a broken port record",
    );
    assert_eq!(fs::read_to_string(&record).unwrap(), "not a port");

    let repaired = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .expect("an idle gateway did not replace its broken port record");
    let address = repaired.address();
    drop(repaired);
    let rebound = Gateway::bind(paths.as_ref(), LiveGenerations::Present)
        .await
        .unwrap();
    assert_eq!(rebound.address(), address);
}

#[tokio::test]
async fn installations_choose_distinct_ports_outside_the_ephemeral_range() {
    let (_first, first_paths, _) = installation();
    let (_second, second_paths, _) = installation();
    let first = Gateway::bind(first_paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let second = Gateway::bind(second_paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    assert_ne!(first.address(), second.address());
    for address in [first.address(), second.address()] {
        assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
        assert!(
            address.port() < 32768,
            "the saved port must be below the default ephemeral ranges"
        );
        #[cfg(target_os = "linux")]
        {
            let range = fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap();
            let range: Vec<u16> = range
                .split_whitespace()
                .map(|part| part.parse().unwrap())
                .collect();
            assert!(
                !(range[0]..=range[1]).contains(&address.port()),
                "the port is in Linux's configured ephemeral range"
            );
        }
    }
}
