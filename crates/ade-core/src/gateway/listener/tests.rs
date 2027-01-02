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
async fn vendor_compaction_is_named_only_after_authentication_and_ordinary_routes_stay_closed() {
    let home = tempfile::tempdir().unwrap();
    let paths = installation(&home);
    let gateway = Gateway::bind(paths.as_ref(), LiveGenerations::None)
        .await
        .unwrap();
    let address = gateway.address();
    let (pass, _) = gateway
        .passes()
        .issue(crate::gateway::Binding {
            terminal_id: uuid::Uuid::now_v7(),
            generation: 1,
            account_id: uuid::Uuid::now_v7(),
        })
        .unwrap();
    let serve = tokio::spawn(async move { gateway.serve().await });
    let auth = format!("Authorization: Bearer {}\r\n", pass.as_str());
    let summary = "Vendor-written summaries are disabled for linked-key starts.";
    let context = "The Claude settings on this computer enable context management. Linked-key sessions cannot use it.";
    for (route, headers, explanation) in [
        ("/v1/responses/compact", "", Some(summary)),
        (
            "/v1/messages",
            "anthropic-beta: compact-2026-01-12\r\n",
            Some(summary),
        ),
        (
            "/v1/messages",
            "anthropic-beta: compact-2026-09-04\r\n",
            Some(summary),
        ),
        (
            "/v1/messages",
            "anthropic-beta: other-beta, context-management-2025-06-27\r\n",
            Some(context),
        ),
        (
            "/v1/responses",
            "x-codex-turn-metadata: {\"request_kind\":\"compaction\"}\r\n",
            None,
        ),
        ("/v1/messages", "", None),
    ] {
        for signed in [false, true] {
            let credentials = if signed { auth.as_str() } else { "" };
            let request = format!(
                "POST {route} HTTP/1.1\r\nHost: localhost\r\n{headers}{credentials}Content-Length: 0\r\n\r\n"
            );
            let response = timeout(Duration::from_secs(5), async {
                let mut socket = TcpStream::connect(address).await?;
                socket.write_all(request.as_bytes()).await?;
                socket.shutdown().await?;
                let mut response = String::new();
                socket.read_to_string(&mut response).await?;
                Ok::<_, io::Error>(response)
            })
            .await
            .expect("gateway did not finish the local refusal")
            .unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            if let Some(expected) = explanation.filter(|_| signed) {
                assert!(head.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{route}");
                assert!(
                    head.contains("Content-Type: application/json\r\n"),
                    "{route}"
                );
                let refusal: serde_json::Value = serde_json::from_str(body).unwrap();
                assert_eq!(refusal["error"]["message"], expected, "{route}");
            } else {
                let status = if signed {
                    "503 Service Unavailable"
                } else {
                    "401 Unauthorized"
                };
                assert!(
                    head.starts_with(&format!("HTTP/1.1 {status}\r\n")),
                    "{route}"
                );
                assert!(body.is_empty(), "{route}");
            }
        }
    }
    serve.abort();
    assert!(serve.await.unwrap_err().is_cancelled());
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
