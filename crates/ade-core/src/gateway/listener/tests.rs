use super::*;
use ade_platform::fake;

fn installation(root: &tempfile::TempDir) -> Arc<dyn Paths> {
    let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
    platform.paths
}

#[tokio::test]
async fn a_failed_accept_does_not_take_the_listener_down() {
    let home = tempfile::tempdir().unwrap();
    let paths = installation(&home);
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let address = gateway.address();
    let server = tokio::spawn(async move {
        let listener = &gateway.listener;
        let mut first = Some(io::Error::from(io::ErrorKind::ConnectionAborted));
        gateway
            .serve_with(|| {
                let fault = first.take();
                async move {
                    match fault {
                        Some(error) => Err(error),
                        None => listener.accept().await,
                    }
                }
            })
            .await
    });
    let response = timeout(Duration::from_secs(5), async {
        let mut stream = TcpStream::connect(address).await?;
        stream
            .write_all(
                b"POST /v1/messages HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n",
            )
            .await?;
        let mut response = [0; 12];
        stream.read_exact(&mut response).await?;
        Ok::<_, io::Error>(response)
    })
    .await
    .expect("one failed accept ended the gateway")
    .expect("the gateway dropped the request after one failed accept");
    assert_eq!(&response, b"HTTP/1.1 401");
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn a_saved_port_is_reused_if_the_system_range_changes() {
    let home = tempfile::tempdir().unwrap();
    let paths = installation(&home);
    let first = Gateway::bind_with_range(paths.as_ref(), LiveGenerations::None, 49152..=65535)
        .await
        .unwrap();
    let address = first.address();
    drop(first);

    let rebound = Gateway::bind_with_range(
        paths.as_ref(),
        LiveGenerations::Present,
        address.port()..=65535,
    )
    .await
    .expect("the changed system range locked out a saved port");
    assert_eq!(rebound.address(), address);
}

#[tokio::test]
async fn a_wide_system_range_still_allows_a_local_port() {
    let home = tempfile::tempdir().unwrap();
    let paths = installation(&home);
    let gateway = Gateway::bind_with_range(paths.as_ref(), LiveGenerations::None, 1024..=65535)
        .await
        .expect("the wide system range locked out an idle gateway");
    assert!(PORTS.contains(&gateway.address().port()));
}
