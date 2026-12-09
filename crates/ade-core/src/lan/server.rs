//! One listening socket of the LAN listener (core IPC §4.7): `GET /core` upgrades to the
//! protocol's WebSocket; any other `GET` or `HEAD` serves the embedded web UI. Every response
//! closes its connection.

use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tungstenite::http::{HeaderMap, header};

use super::assets;
use crate::{
    ipc::{
        Authentication, connection,
        websocket::{Socket, exact_header, upgrade},
    },
    supervisor::Service,
};

/// Where the interface opens the protocol's WebSocket.
pub(crate) const CORE_PATH: &str = "/core";
const HEAD_LIMIT: usize = 16 * 1024;
const WRITE_BOUND: Duration = Duration::from_secs(30);
const NO_CACHE: &str = "no-cache";

pub(super) async fn serve(service: Weak<Service>, socket: TcpListener) {
    loop {
        let stream = match socket.accept().await {
            Ok((stream, _)) => stream,
            // Out of descriptors and the like: wait a little instead of spinning.
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Some(service) = service.upgrade() else {
            return;
        };
        tokio::spawn(handle(service, stream));
    }
}

async fn handle(service: Arc<Service>, mut stream: TcpStream) {
    let accepted = Instant::now();
    let hello_time = Duration::from_millis(service.limits.hello_timeout_ms);
    let Ok(Some(head)) = timeout(hello_time, read_head(&mut stream)).await else {
        return;
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    let (method, path) = match request.parse(&head) {
        Ok(httparse::Status::Complete(_)) => (
            request.method.unwrap_or_default().to_owned(),
            request
                .path
                .unwrap_or_default()
                .split(['?', '#'])
                .next()
                .unwrap_or_default()
                .to_owned(),
        ),
        _ => {
            respond(
                &mut stream,
                "400 Bad Request",
                "text/plain",
                NO_CACHE,
                b"",
                false,
            )
            .await;
            return;
        }
    };
    if path == CORE_PATH && method == "GET" {
        // The address and port this connection reached, as a browser writes them in `Host`.
        let Ok(bound) = stream.local_addr().map(|address| address.to_string()) else {
            return;
        };
        let Ok(Ok(socket)) = timeout(
            hello_time.saturating_sub(accepted.elapsed()),
            upgrade(stream, head, move |headers| same_origin(headers, &bound)),
        )
        .await
        else {
            return;
        };
        connection(
            service,
            Socket(socket),
            Authentication::Lan,
            hello_time.saturating_sub(accepted.elapsed()),
        )
        .await;
        return;
    }
    let head_only = match method.as_str() {
        "GET" => false,
        "HEAD" => true,
        _ => {
            respond(
                &mut stream,
                "405 Method Not Allowed",
                "text/plain",
                NO_CACHE,
                b"",
                false,
            )
            .await;
            return;
        }
    };
    match assets::find(&path) {
        Some((kind, body)) => {
            // Vite names every file under /assets/ by its content hash, so it never changes under
            // its name; the page and the rest are checked again, and a new core's interface
            // replaces the old one on the next load.
            let cache = if path.starts_with("/assets/") {
                "public, max-age=31536000, immutable"
            } else {
                NO_CACHE
            };
            respond(&mut stream, "200 OK", kind, cache, body, head_only).await;
        }
        None => {
            respond(
                &mut stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                NO_CACHE,
                b"Not found\n",
                head_only,
            )
            .await;
        }
    }
}

/// The page that opens the WebSocket is one this listener served: `Host` is the address and port
/// the connection reached, and `Origin` is `http://` and that `Host`. A page from another site
/// open in the owner's browser cannot reach the protocol (RFC 6455 section 10.2), nor can one
/// under a name that resolves to this address, as DNS rebinding makes.
fn same_origin(headers: &HeaderMap, bound: &str) -> bool {
    match (
        exact_header(headers, header::HOST),
        exact_header(headers, header::ORIGIN),
    ) {
        (Some(host), Some(origin)) => host == bound && origin.strip_prefix("http://") == Some(host),
        _ => false,
    }
}

/// The request line and headers, through the blank line; None when the peer closes first or
/// sends more than `HEAD_LIMIT` bytes without one.
async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::with_capacity(1024);
    let mut buffer = [0; 2048];
    loop {
        let count = stream.read(&mut buffer).await.ok()?;
        if count == 0 {
            return None;
        }
        head.extend_from_slice(&buffer[..count]);
        if head.windows(4).any(|window| window == b"\r\n\r\n") {
            return Some(head);
        }
        if head.len() > HEAD_LIMIT {
            return None;
        }
    }
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    cache: &str,
    body: &[u8],
    head_only: bool,
) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = timeout(WRITE_BOUND, async {
        stream.write_all(header.as_bytes()).await?;
        if !head_only {
            stream.write_all(body).await?;
        }
        stream.shutdown().await
    })
    .await;
}
