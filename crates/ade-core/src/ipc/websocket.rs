//! The WebSocket carrier (core IPC §2.3): connections of the LAN listener (§4.7) and, in test
//! builds, the authenticated test WebSocket, whose listener can bind only IPv4 loopback.

use std::{
    future::poll_fn,
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll, Waker},
};
#[cfg(feature = "test-loopback")]
use std::{
    net::{Ipv4Addr, SocketAddrV4, TcpListener as StdListener},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(feature = "test-loopback")]
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::TcpStream,
};
#[cfg(feature = "test-loopback")]
use tokio::{net::TcpListener, time::timeout};
use tungstenite::{
    Error as WsError, HandshakeError, Message, WebSocket, accept_hdr_with_config,
    handshake::server::{Request, Response},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
};

#[cfg(feature = "test-loopback")]
use super::{Authentication, connection};
use super::{Carrier, Fault, HELLO_BYTES, Receive};
#[cfg(feature = "test-loopback")]
use crate::supervisor::Service;

#[cfg(feature = "test-loopback")]
pub(crate) struct Listener {
    socket: std::sync::Mutex<Option<StdListener>>,
    authority: String,
    origin: String,
    token: Arc<str>,
    port_file: PathBuf,
}

#[cfg(feature = "test-loopback")]
impl Listener {
    pub(crate) fn bind(
        options: &crate::supervisor::LoopbackOptions,
        paths: &dyn ade_platform::Paths,
    ) -> io::Result<Self> {
        let directory = options
            .port_file
            .parent()
            .filter(|parent| parent.is_absolute())
            .ok_or_else(|| io::Error::other("The loopback port file needs an absolute parent"))?;
        let root = paths
            .canonicalize(&options.test_root)
            .map_err(io::Error::other)?;
        let canonical = paths.canonicalize(directory).map_err(io::Error::other)?;
        if !paths.is_within(&root, &canonical) {
            return Err(io::Error::other(
                "The loopback port file lies outside the isolated test root",
            ));
        }
        paths
            .ensure_private_dir(directory)
            .map_err(io::Error::other)?;
        let socket = StdListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
        socket.set_nonblocking(true)?;
        let address = socket.local_addr()?;
        eprintln!("core published test loopback: {address}");
        let mut proof = [0; 32];
        getrandom::fill(&mut proof).map_err(|error| io::Error::other(error.to_string()))?;
        let token: Arc<str> = STANDARD.encode(proof).into();
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&options.port_file)?;
        let listener = Self {
            socket: std::sync::Mutex::new(Some(socket)),
            authority: address.to_string(),
            origin: options.origin.clone(),
            token,
            port_file: options.port_file.clone(),
        };
        serde_json::to_writer(
            &mut file,
            &serde_json::json!({"port": address.port(), "token": &*listener.token}),
        )?;
        file.write_all(b"\n")?;
        Ok(listener)
    }

    pub(crate) fn socket(&self) -> io::Result<TcpListener> {
        let mut socket = self.socket.lock().unwrap();
        let socket = if std::env::var_os("ADE_PROBE_OWN_LISTENER").is_some() {
            socket.take().unwrap()
        } else {
            socket.as_ref().unwrap().try_clone()?
        };
        TcpListener::from_std(socket)
    }

    pub(crate) fn spawn(
        &self,
        service: Arc<Service>,
        stream: TcpStream,
        tasks: &mut tokio::task::JoinSet<()>,
    ) {
        let authority = self.authority.clone();
        let origin = self.origin.clone();
        let token = self.token.clone();
        let hello_time = Duration::from_millis(service.limits.hello_timeout_ms);
        let accepted = Instant::now();
        tasks.spawn(async move {
            eprintln!("test loopback upgrade task started");
            let allowed = move |headers: &HeaderMap| {
                exact_header(headers, header::HOST) == Some(authority.as_str())
                    && exact_header(headers, header::ORIGIN) == Some(origin.as_str())
            };
            let address = stream.local_addr();
            eprintln!("core polling test loopback upgrade: {address:?}");
            let socket = match timeout(hello_time, upgrade(stream, Vec::new(), allowed)).await {
                Ok(Ok(socket)) => {
                    eprintln!("core completed test loopback upgrade: {address:?}");
                    socket
                }
                Ok(Err(error)) => {
                    eprintln!("core test loopback handshake error: {error}");
                    return;
                }
                Err(_) => {
                    eprintln!("core test loopback handshake expired: {address:?}");
                    return;
                }
            };
            connection(
                service,
                Socket(socket),
                Authentication::Loopback(token),
                hello_time.saturating_sub(accepted.elapsed()),
            )
            .await;
        });
    }
}

#[cfg(feature = "test-loopback")]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.port_file);
    }
}

#[cfg(feature = "test-loopback")]
pub(super) fn token_matches(expected: &str, supplied: &str) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(expected.as_bytes().ct_eq(supplied.as_bytes()))
}

/// The header's value when the request carries it exactly once.
pub(crate) fn exact_header(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Completes the server handshake. `prefix` holds bytes of the request already read from
/// `stream`; `allowed` judges its `Host` and `Origin`, and a refused upgrade gets HTTP 403.
pub(crate) async fn upgrade(
    stream: TcpStream,
    prefix: Vec<u8>,
    allowed: impl FnOnce(&HeaderMap) -> bool + Send + 'static,
) -> Result<WebSocket<PollIo>, WsError> {
    let callback = move |request: &Request, mut response: Response| {
        let headers = request.headers();
        if !allowed(headers) {
            return Err(tungstenite::http::Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(None)
                .expect("403 response"));
        }
        let supported = headers
            .get_all(header::SEC_WEBSOCKET_PROTOCOL)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|line| line.split(','))
            .any(|protocol| protocol.trim() == "ade-core.1");
        if !supported {
            return Err(tungstenite::http::Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(None)
                .expect("400 response"));
        }
        response.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        Ok(response)
    };
    let mut initial = Some((stream, prefix, callback));
    let mut interrupted = None;
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_message_size(Some(HELLO_BYTES as usize))
        .max_frame_size(Some(HELLO_BYTES as usize));
    poll_fn(move |cx| {
        let result = if let Some((stream, prefix, callback)) = initial.take() {
            accept_hdr_with_config(
                PollIo {
                    stream,
                    waker: cx.waker().clone(),
                    prefix,
                    offset: 0,
                },
                callback,
                Some(config),
            )
        } else {
            let mut mid: tungstenite::handshake::MidHandshake<_> =
                interrupted.take().expect("paused upgrade");
            let io: &mut PollIo = mid.get_mut().get_mut();
            io.waker.clone_from(cx.waker());
            mid.handshake()
        };
        match result {
            Ok(socket) => Poll::Ready(Ok(socket)),
            Err(HandshakeError::Failure(error)) => Poll::Ready(Err(error)),
            Err(HandshakeError::Interrupted(mid)) => {
                interrupted = Some(mid);
                Poll::Pending
            }
        }
    })
    .await
}

pub(crate) struct PollIo {
    stream: TcpStream,
    waker: Waker,
    /// Request bytes read before the handshake started; served first.
    prefix: Vec<u8>,
    offset: usize,
}

impl Read for PollIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.offset < self.prefix.len() {
            let count = buffer.len().min(self.prefix.len() - self.offset);
            buffer[..count].copy_from_slice(&self.prefix[self.offset..self.offset + count]);
            self.offset += count;
            if self.offset == self.prefix.len() {
                self.prefix = Vec::new();
                self.offset = 0;
            }
            return Ok(count);
        }
        let mut read = ReadBuf::new(buffer);
        match Pin::new(&mut self.stream).poll_read(&mut Context::from_waker(&self.waker), &mut read)
        {
            Poll::Ready(result) => result.map(|()| read.filled().len()),
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl Write for PollIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match Pin::new(&mut self.stream).poll_write(&mut Context::from_waker(&self.waker), buffer) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Socket(pub(crate) WebSocket<PollIo>);

impl Socket {
    async fn write(&mut self, message: Message) -> io::Result<()> {
        let mut next = Some(message);
        poll_fn(|cx| {
            self.0.get_mut().waker.clone_from(cx.waker());
            if let Some(message) = next.take() {
                match self.0.write(message) {
                    Ok(()) => {}
                    Err(WsError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                        return Poll::Pending;
                    }
                    Err(error) => return Poll::Ready(Err(io::Error::other(error))),
                }
            }
            match self.0.flush() {
                Ok(()) | Err(WsError::ConnectionClosed) => Poll::Ready(Ok(())),
                Err(WsError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                    Poll::Pending
                }
                Err(error) => Poll::Ready(Err(io::Error::other(error))),
            }
        })
        .await
    }
}

impl Carrier for Socket {
    async fn receive(&mut self, limit: u64) -> Receive {
        self.0.set_config(|config| {
            config.max_frame_size = Some(limit as usize);
            config.max_message_size = Some(limit as usize);
        });
        poll_fn(|cx| {
            self.0.get_mut().waker.clone_from(cx.waker());
            loop {
                let item = match self.0.read() {
                    Ok(Message::Text(text)) => Receive::Text(text.to_string()),
                    Ok(Message::Binary(_)) => Receive::Fault(Fault::BadFrame("client_binary")),
                    Ok(Message::Close(_)) => {
                        let _ = self.0.flush();
                        Receive::End
                    }
                    Ok(_) => continue,
                    Err(WsError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                        return Poll::Pending;
                    }
                    Err(WsError::Capacity(_)) => Receive::Fault(Fault::FrameTooLarge(limit)),
                    Err(WsError::Utf8(_)) => Receive::Fault(Fault::BadFrame("utf8")),
                    Err(WsError::Protocol(
                        tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                    )) => Receive::End,
                    Err(WsError::Protocol(_)) => Receive::Fault(Fault::BadFrame("type")),
                    Err(_) => Receive::End,
                };
                return Poll::Ready(item);
            }
        })
        .await
    }

    async fn send(&mut self, text: &str) -> io::Result<()> {
        self.write(Message::Text(text.into())).await
    }

    async fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        self.write(Message::Binary(data.to_vec().into())).await
    }

    async fn close(&mut self, fault: Fault) {
        if self.send(&fault.bye()).await.is_err() {
            return;
        }
        let code = CloseCode::from(fault.close_code());
        if self
            .write(Message::Close(Some(CloseFrame {
                code,
                reason: "".into(),
            })))
            .await
            .is_err()
        {
            return;
        }
        // A rejected frame can leave unread payload in TCP. Half-close after
        // writing the close frame, then discard incoming bytes within the
        // connection's close deadline so dropping the socket does not reset it.
        let stream = &mut self.0.get_mut().stream;
        if stream.shutdown().await.is_ok() {
            let _ = tokio::io::copy(stream, &mut tokio::io::sink()).await;
        }
    }
}

#[cfg(all(test, feature = "test-loopback"))]
mod tests;
