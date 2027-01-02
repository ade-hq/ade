use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddr},
    ops::RangeInclusive,
    sync::Arc,
    time::Duration,
};

use ade_platform::{HostOs, Paths, host_os};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{sleep, timeout},
};

use super::{Failure, Passes};

#[cfg(test)]
mod tests;

const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PORTS: RangeInclusive<u16> = 16384..=32767;
const HEAD_LIMIT: usize = 16 * 1024;
// First-party Anthropic Messages allows 128 MB. OpenAI Responses allows 128 MiB.
const REFUSAL_DRAIN_LIMIT: u64 = 128 * 1024 * 1024;
const REFUSAL_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_RETRY: Duration = Duration::from_millis(50);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_LIMIT: usize = 64;

/// Only the core, after inspecting the live processes under its installation
/// lock, can decide whether the fixed address may be repaired.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LiveGenerations {
    Present,
    None,
}

#[derive(Debug)]
pub enum BindError {
    AddressInUse(SocketAddr),
    Socket(io::Error),
    PortRecord,
    NoFreePort,
}

impl std::fmt::Display for BindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AddressInUse(address) => write!(formatter, "gateway address {address} is in use"),
            Self::Socket(_) => formatter.write_str("gateway listener could not bind"),
            Self::PortRecord => formatter.write_str("saved gateway port could not be opened"),
            Self::NoFreePort => formatter.write_str("no free port for the gateway"),
        }
    }
}

impl std::error::Error for BindError {}

pub struct Gateway {
    listener: TcpListener,
    address: SocketAddr,
    passes: Arc<Passes>,
}

impl Gateway {
    /// Open under the core's installation lock. While a linked-key generation
    /// lives, every client keeps its address until that generation ends.
    pub async fn bind(paths: &dyn Paths, live: LiveGenerations) -> Result<Self, BindError> {
        Self::bind_with_range(paths, live, dynamic_ports()).await
    }

    async fn bind_with_range(
        paths: &dyn Paths,
        live: LiveGenerations,
        dynamic: RangeInclusive<u16>,
    ) -> Result<Self, BindError> {
        let directory = paths.dirs().state.join("linked-key-gateway");
        paths
            .ensure_private_dir(&directory)
            .map_err(|_| BindError::PortRecord)?;
        let record = directory.join("port");
        let saved = fs::read_to_string(&record)
            .map_err(|_| BindError::PortRecord)
            .and_then(|text| {
                let port = text
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| BindError::PortRecord)?;
                if !PORTS.contains(&port) {
                    return Err(BindError::PortRecord);
                }
                Ok(port)
            });
        let existing = match saved {
            Ok(port) => bind_port(port).await,
            Err(error) => Err(error),
        };
        let listener = match (existing, live) {
            (Ok(listener), _) => listener,
            (Err(BindError::PortRecord | BindError::AddressInUse(_)), LiveGenerations::None) => {
                let (port, listener) = bind_free_port(&dynamic).await?;
                crate::lan::records::write_private(paths, &record, port.to_string().as_bytes())
                    .map_err(|_| BindError::PortRecord)?;
                listener
            }
            (Err(error), _) => return Err(error),
        };
        let address = listener.local_addr().map_err(BindError::Socket)?;
        Ok(Self {
            listener,
            address,
            passes: Arc::new(Passes::default()),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn passes(&self) -> &Passes {
        &self.passes
    }

    pub async fn serve(&self) -> io::Result<()> {
        self.serve_with(|| self.listener.accept()).await
    }

    async fn serve_with<F>(&self, mut accept: impl FnMut() -> F) -> io::Result<()>
    where
        F: Future<Output = io::Result<(TcpStream, SocketAddr)>> + Send,
    {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                incoming = accept(), if connections.len() < CONNECTION_LIMIT => {
                    let stream = match incoming {
                        Ok((stream, _)) => stream,
                        Err(error) => {
                            // The listener still owns its socket after a transient accept failure.
                            if self.listener.local_addr().is_err() {
                                return Err(error);
                            }
                            sleep(ACCEPT_RETRY).await;
                            continue;
                        }
                    };
                    let passes = Arc::clone(&self.passes);
                    connections.spawn(async move {
                        let _ = timeout(REQUEST_TIMEOUT, respond(stream, &passes)).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }
}

async fn bind_port(port: u16) -> Result<TcpListener, BindError> {
    let address = SocketAddr::from((LOOPBACK, port));
    TcpListener::bind(address).await.map_err(|error| {
        let kind = error.kind();
        // Windows also reports access denied for an excluded or exclusively held port.
        if kind == io::ErrorKind::AddrInUse
            || host_os() == HostOs::Windows && kind == io::ErrorKind::PermissionDenied
        {
            BindError::AddressInUse(address)
        } else {
            BindError::Socket(error)
        }
    })
}

async fn bind_free_port(dynamic: &RangeInclusive<u16>) -> Result<(u16, TcpListener), BindError> {
    let count = PORTS.end() - PORTS.start() + 1;
    let mut random = [0; 2];
    getrandom::fill(&mut random).map_err(|_| BindError::NoFreePort)?;
    let offset = u16::from_ne_bytes(random) % count;
    let start = PORTS.start() + offset;
    let ports = (start..=*PORTS.end()).chain(*PORTS.start()..start);
    let preferred = ports.clone().filter(|port| !dynamic.contains(port));
    let fallback = ports.filter(|port| dynamic.contains(port));
    for port in preferred.chain(fallback) {
        match bind_port(port).await {
            Ok(listener) => return Ok((port, listener)),
            Err(BindError::AddressInUse(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Err(BindError::NoFreePort)
}

/// The ports the system hands out by itself. Linux names its range; elsewhere it is the usual one.
fn dynamic_ports() -> RangeInclusive<u16> {
    if host_os() != HostOs::Linux {
        return 49152..=65535;
    }
    let range = fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|text| {
            let mut numbers = text.split_whitespace();
            let first = numbers.next()?.parse::<u16>().ok()?;
            let last = numbers.next()?.parse::<u16>().ok()?;
            (first <= last && numbers.next().is_none()).then_some(first..=last)
        });
    range.unwrap_or(32768..=60999)
}

async fn respond(mut stream: TcpStream, passes: &Passes) -> io::Result<()> {
    let mut head = Vec::new();
    let (status, body) = loop {
        // Reading only the head leaves the body untouched before authentication.
        head.push(stream.read_u8().await?);
        if head.ends_with(b"\r\n\r\n") {
            break match request_head(&head) {
                Ok((Some(pass), refusal)) if passes.authenticate(pass).is_some() => {
                    if let Some(message) = refusal {
                        let body = serde_json::json!({
                            "type": "error",
                            "error": {
                                "type": "invalid_request_error",
                                "message": message,
                            }
                        });
                        ("400 Bad Request", Some(body.to_string()))
                    } else {
                        ("503 Service Unavailable", None)
                    }
                }
                Ok(_) => ("401 Unauthorized", None),
                Err(()) => ("400 Bad Request", None),
            };
        }
        if head.len() == HEAD_LIMIT {
            break ("431 Request Header Fields Too Large", None);
        }
    };
    let content_type = if body.is_some() {
        "Content-Type: application/json\r\n"
    } else {
        ""
    };
    let body = body.as_deref().unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status}\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    // Send the final status before discarding incoming bytes. Closing with a
    // small request still in flight can otherwise reset the connection.
    let mut incoming = (&mut stream).take(REFUSAL_DRAIN_LIMIT);
    let mut discard = tokio::io::sink();
    let _ = timeout(
        REFUSAL_DRAIN_TIMEOUT,
        tokio::io::copy(&mut incoming, &mut discard),
    )
    .await;
    stream.shutdown().await
}

fn request_head(head: &[u8]) -> Result<(Option<&[u8]>, Option<&'static str>), ()> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(head).map_err(|_| ())?.is_complete() {
        return Err(());
    }
    let mut bearer = None;
    let mut api_key = None;
    for header in request.headers.iter() {
        let (slot, value) = if header.name.eq_ignore_ascii_case("x-api-key") {
            (&mut api_key, header.value)
        } else if header.name.eq_ignore_ascii_case("authorization") {
            let split = header
                .value
                .iter()
                .position(|byte| *byte == b' ')
                .ok_or(())?;
            let (scheme, rest) = header.value.split_at(split);
            if !scheme.eq_ignore_ascii_case(b"bearer") {
                return Err(());
            }
            (&mut bearer, &rest[1..])
        } else {
            continue;
        };
        if slot.replace(value).is_some() {
            return Err(());
        }
    }
    // Claude Code can send both credentials from the same helper result.
    if let (Some(token), Some(key)) = (bearer, api_key)
        && token != key
    {
        return Err(());
    }
    let refusal = request_refusal(&request).and_then(Failure::explanation);
    Ok((bearer.or(api_key), refusal))
}

fn request_refusal(request: &httparse::Request<'_, '_>) -> Option<Failure> {
    if request.method != Some("POST") {
        return None;
    }
    match request.path.and_then(|path| path.split('?').next()) {
        Some("/v1/responses/compact") => Some(Failure::VendorSummary),
        Some("/v1/responses") => request
            .headers
            .iter()
            .any(|header| {
                // Both pinned Codex clients identify local compaction on the ordinary route.
                header.name.eq_ignore_ascii_case("x-codex-turn-metadata")
                    && serde_json::from_slice::<serde_json::Value>(header.value)
                        .is_ok_and(|metadata| metadata["request_kind"] == "compaction")
            })
            .then_some(Failure::VendorSummary),
        Some("/v1/messages") => request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("anthropic-beta"))
            .filter_map(|header| std::str::from_utf8(header.value).ok())
            .flat_map(|header| header.split(','))
            .find_map(|beta| match beta.trim() {
                "context-management-2025-06-27" => Some(Failure::ClaudeContextManagement),
                "compact-2026-01-12" | "compact-2026-09-04" => Some(Failure::VendorSummary),
                _ => None,
            }),
        _ => None,
    }
}
