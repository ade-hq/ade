use std::{
    io,
    net::SocketAddrV4,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::Instant,
};

use http_body_util::Full;
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    client::conn::http1,
    header,
};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    task::JoinHandle,
};

/// Writes exactly one fixed-length request over HTTP/1.1. The timestamp belongs to the successful
/// socket write that accepted the last byte of the body. Returning headers or polling the body does
/// not establish that boundary.
pub(super) async fn post_with_driver(
    origin: &str,
    key: &str,
    body: Vec<u8>,
    driver_slot: &mut Option<Connection>,
) -> Option<(Response<Incoming>, Arc<OnceLock<Instant>>)> {
    let address: SocketAddrV4 = origin.strip_prefix("http://")?.parse().ok()?;
    if !address.ip().is_loopback() {
        return None;
    }
    let stream = TcpStream::connect(address).await.ok()?;
    let sent = Arc::new(OnceLock::new());
    let socket = SentSocket {
        stream,
        sent: sent.clone(),
        delimiter: 0,
        remaining: body.len(),
    };
    let (mut sender, driver) = http1::handshake(TokioIo::new(socket)).await.ok()?;
    *driver_slot = Some(Connection(Some(tokio::spawn(async move {
        let _ = driver.await;
    }))));
    let request = Request::post("/v1/chat/completions")
        .header(header::HOST, address.to_string())
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, body.len().to_string())
        .header(header::CONNECTION, "close")
        .body(Full::new(Bytes::from(body)))
        .ok()?;
    let response = sender.send_request(request).await.ok()?;
    Some((response, sent))
}

#[cfg(test)]
async fn post(
    origin: &str,
    key: &str,
    body: Vec<u8>,
) -> Option<(Response<Incoming>, Arc<OnceLock<Instant>>, Connection)> {
    let mut driver = None;
    let (response, sent) = post_with_driver(origin, key, body, &mut driver).await?;
    Some((response, sent, driver?))
}

pub(super) struct Connection(Option<JoinHandle<()>>);

impl Connection {
    pub(super) async fn close(mut self, bound: std::time::Duration) {
        if let Some(handle) = self.0.take() {
            handle.abort();
            let _ = tokio::time::timeout(bound, handle).await;
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

struct SentSocket {
    stream: TcpStream,
    sent: Arc<OnceLock<Instant>>,
    delimiter: usize,
    remaining: usize,
}

impl AsyncRead for SentSocket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for SentSocket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = result
            && self.sent.get().is_none()
        {
            let accepted = &buf[..written];
            const END_OF_HEAD: &[u8] = b"\r\n\r\n";
            let mut body = accepted;
            if self.delimiter < END_OF_HEAD.len() {
                body = &[];
                for (index, &byte) in accepted.iter().enumerate() {
                    self.delimiter = if byte == END_OF_HEAD[self.delimiter] {
                        self.delimiter + 1
                    } else {
                        usize::from(byte == b'\r')
                    };
                    if self.delimiter == END_OF_HEAD.len() {
                        body = &accepted[index + 1..];
                        break;
                    }
                }
            }
            self.remaining = self.remaining.saturating_sub(body.len());
            if self.remaining == 0 {
                let _ = self.sent.set(Instant::now());
            }
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    #[tokio::test]
    async fn ade_789_send_marker_precedes_the_first_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let body = br#"{"stream":true}"#;
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(stream.read_u8().await.unwrap());
            }
            let mut received = [0; b"{\"stream\":true}".len()];
            stream.read_exact(&mut received).await.unwrap();
            assert_eq!(&received, body);
            let before_reply = Instant::now();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            before_reply
        });
        let start = Instant::now();
        let (response, sent, _connection) =
            timeout(Duration::from_secs(5), post(&origin, "test", body.to_vec()))
                .await
                .unwrap()
                .unwrap();
        let before_reply = server.await.unwrap();
        let sent = *sent.get().expect("the whole request was sent");
        assert_eq!(response.status(), hyper::StatusCode::OK);
        assert!(start <= sent && sent <= before_reply);
    }
}
