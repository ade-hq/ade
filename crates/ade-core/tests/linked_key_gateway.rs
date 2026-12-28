//! The dormant linked-key gateway, over TLS and loopback, without a vendor.
use std::{net::Ipv4Addr, sync::Arc, time::Duration};

use ade_core::gateway::{BindError, Binding, Gateway};
use ade_platform::{Paths, fake};
use reqwest::{Client, StatusCode};
use rustls::pki_types::ServerName;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::TlsConnector;
use uuid::Uuid;

const DEADLINE: Duration = Duration::from_secs(5);
const REQUEST: &str = "/v1/messages";

fn installation() -> (TempDir, Arc<dyn Paths>) {
    let home = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(fake::FakeConfig::new(home.path())).unwrap();
    (home, platform.paths)
}

fn binding(generation: u64) -> Binding {
    Binding {
        terminal_id: Uuid::new_v4(),
        generation,
        account_id: Uuid::new_v4(),
    }
}

fn client(gateway: &Gateway) -> Client {
    Client::builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_der(gateway.certificate()).unwrap()])
        .timeout(DEADLINE)
        .build()
        .unwrap()
}

fn serve(gateway: Arc<Gateway>) -> JoinHandle<std::io::Result<()>> {
    tokio::spawn(async move { gateway.serve().await })
}

async fn stop(server: JoinHandle<std::io::Result<()>>) {
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn only_the_current_generation_can_use_its_pass() {
    let (_home, paths) = installation();
    let gateway = Arc::new(Gateway::bind(paths.as_ref()).await.unwrap());
    let client = client(&gateway);
    let uri = format!("{}{REQUEST}", gateway.origin());
    let original = binding(1);
    let (pass, _) = gateway.passes().issue(original).unwrap();
    let other_account = Binding {
        account_id: Uuid::new_v4(),
        ..original
    };
    assert!(gateway.passes().issue(other_account).is_err());
    let server = serve(Arc::clone(&gateway));

    let missing = client.post(&uri).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let wrong = client
        .post(&uri)
        .bearer_auth("not-a-generation-pass")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let admitted = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(admitted.status(), StatusCode::SERVICE_UNAVAILABLE);

    let next = Binding {
        generation: 2,
        ..original
    };
    gateway.passes().retire(original);
    let (replacement, _) = gateway.passes().issue(next).unwrap();
    gateway.passes().retire(original);
    let ended = client
        .post(&uri)
        .bearer_auth(pass.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(ended.status(), StatusCode::UNAUTHORIZED);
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
    let (_home, paths) = installation();
    let gateway = Arc::new(Gateway::bind(paths.as_ref()).await.unwrap());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(gateway.certificate().to_vec().into()).unwrap();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let server = serve(Arc::clone(&gateway));
    let mut connection = TlsConnector::from(Arc::new(tls))
        .connect(
            ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()),
            TcpStream::connect(gateway.address()).await.unwrap(),
        )
        .await
        .unwrap();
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
async fn same_installation_reattaches_only_the_original_live_binding() {
    let (_home, paths) = installation();
    let gateway = Gateway::bind(paths.as_ref()).await.unwrap();
    let address = gateway.address();
    let origin = gateway.origin();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    let client = client(&gateway);
    let original = binding(1);
    let (pass, record) = gateway.passes().issue(original).unwrap();
    let saved = serde_json::to_vec(&record).unwrap();
    assert!(
        !saved
            .windows(pass.as_str().len())
            .any(|part| part == pass.as_str().as_bytes())
    );
    drop(gateway);

    let restored = Arc::new(Gateway::bind(paths.as_ref()).await.unwrap());
    assert_eq!(restored.address(), address);
    let record = serde_json::from_slice(&saved).unwrap();
    for wrong in [
        Binding {
            account_id: Uuid::new_v4(),
            ..original
        },
        Binding {
            terminal_id: Uuid::new_v4(),
            ..original
        },
        Binding {
            generation: 2,
            ..original
        },
    ] {
        assert!(restored.passes().restore(wrong, &record).is_err());
    }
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
async fn an_occupied_address_cannot_read_the_request_or_move_the_gateway() {
    let (_home, paths) = installation();
    let gateway = Gateway::bind(paths.as_ref()).await.unwrap();
    let address = gateway.address();
    let original_client = client(&gateway);
    let uri = format!("{}{REQUEST}", gateway.origin());
    drop(gateway);
    let occupying_listener = TcpListener::bind(address).await.unwrap();
    assert!(matches!(
        Gateway::bind(paths.as_ref()).await,
        Err(BindError::AddressInUse(occupied)) if occupied == address
    ));

    let occupied = tokio::spawn(async move {
        let (mut connection, _) = occupying_listener.accept().await.unwrap();
        let first = connection.read_u8().await.unwrap();
        // A TLS handshake record, before any HTTP request data can be sent.
        assert_eq!(first, 22);
    });
    let response = original_client
        .post(&uri)
        .body("synthetic request body")
        .send()
        .await;
    assert!(response.is_err());
    occupied.await.unwrap();
    let rebound = Gateway::bind(paths.as_ref()).await.unwrap();
    assert_eq!(rebound.address(), address);
}

#[tokio::test]
async fn another_installation_has_its_own_address_and_tls_identity() {
    let (_first, first_paths) = installation();
    let (_second, second_paths) = installation();
    let first = Gateway::bind(first_paths.as_ref()).await.unwrap();
    let second = Arc::new(Gateway::bind(second_paths.as_ref()).await.unwrap());
    assert_ne!(first.address(), second.address());
    assert_ne!(first.certificate(), second.certificate());

    let client = client(&first);
    let uri = format!("{}{REQUEST}", second.origin());
    let server = serve(second);
    assert!(client.post(uri).send().await.is_err());
    stop(server).await;
}
