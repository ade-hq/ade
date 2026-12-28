use std::{
    fs::{self, File},
    io,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::Duration,
};

use ade_platform::Paths;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

use super::Passes;

const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
const HEAD_LIMIT: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_LIMIT: usize = 64;

#[derive(Debug)]
pub enum BindError {
    AddressInUse(SocketAddr),
    Socket(io::Error),
    Identity,
}

impl std::fmt::Display for BindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AddressInUse(address) => write!(formatter, "gateway address {address} is in use"),
            Self::Socket(_) => formatter.write_str("gateway listener could not bind"),
            Self::Identity => formatter.write_str("gateway identity could not be opened"),
        }
    }
}

impl std::error::Error for BindError {}

#[derive(Serialize, Deserialize)]
struct Identity {
    port: u16,
    certificate_der: Vec<u8>,
    private_key_der: Vec<u8>,
}

impl Identity {
    fn new(port: u16) -> Result<Self, BindError> {
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(vec![LOOPBACK.to_string()])
                .map_err(|_| BindError::Identity)?;
        Ok(Self {
            port,
            certificate_der: cert.der().to_vec(),
            private_key_der: signing_key.serialize_der(),
        })
    }

    fn save(&self, paths: &dyn Paths, path: &Path) -> Result<(), BindError> {
        let bytes = serde_json::to_vec(self).map_err(|_| BindError::Identity)?;
        crate::lan::records::write_private(paths, path, &bytes).map_err(|_| BindError::Identity)?;
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.sync_all())
            .map_err(|_| BindError::Identity)?;
        paths
            .sync_dir(path.parent().ok_or(BindError::Identity)?)
            .map_err(|_| BindError::Identity)
    }

    fn acceptor(&self) -> Result<TlsAcceptor, BindError> {
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![self.certificate_der.clone().into()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.private_key_der.clone())),
            )
            .map_err(|_| BindError::Identity)?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

pub struct Gateway {
    listener: TcpListener,
    address: SocketAddr,
    acceptor: TlsAcceptor,
    certificate_der: Vec<u8>,
    passes: Arc<Passes>,
}

impl Gateway {
    /// Open under the core's installation lock. A saved port is never replaced
    /// on bind failure. A client that trusts this certificate can reconnect.
    pub async fn bind(paths: &dyn Paths) -> Result<Self, BindError> {
        let directory = paths.dirs().state.join("linked-key-gateway");
        paths
            .ensure_private_dir(&directory)
            .map_err(|_| BindError::Identity)?;
        let path = directory.join("identity.json");
        let saved = match fs::read(&path) {
            Ok(bytes) => {
                let identity: Identity =
                    serde_json::from_slice(&bytes).map_err(|_| BindError::Identity)?;
                if identity.port == 0 {
                    return Err(BindError::Identity);
                }
                Some(identity)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(BindError::Identity),
        };
        let requested = SocketAddr::from((LOOPBACK, saved.as_ref().map_or(0, |saved| saved.port)));
        let listener = TcpListener::bind(requested).await.map_err(|error| {
            if error.kind() == io::ErrorKind::AddrInUse {
                BindError::AddressInUse(requested)
            } else {
                BindError::Socket(error)
            }
        })?;
        let address = listener.local_addr().map_err(BindError::Socket)?;
        let identity = match saved {
            Some(identity) => identity,
            None => {
                let identity = Identity::new(address.port())?;
                identity.save(paths, &path)?;
                identity
            }
        };
        Ok(Self {
            listener,
            address,
            acceptor: identity.acceptor()?,
            certificate_der: identity.certificate_der,
            passes: Arc::new(Passes::default()),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn origin(&self) -> String {
        format!("https://{}", self.address)
    }

    pub fn certificate(&self) -> &[u8] {
        &self.certificate_der
    }

    pub fn passes(&self) -> &Passes {
        &self.passes
    }

    pub async fn serve(&self) -> io::Result<()> {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                incoming = self.listener.accept(), if connections.len() < CONNECTION_LIMIT => {
                    let (stream, _) = incoming?;
                    let acceptor = self.acceptor.clone();
                    let passes = Arc::clone(&self.passes);
                    connections.spawn(async move {
                        let _ = timeout(REQUEST_TIMEOUT, async {
                            let mut stream = acceptor.accept(stream).await?;
                            respond(&mut stream, &passes).await
                        }).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }
}

async fn respond(stream: &mut TlsStream<TcpStream>, passes: &Passes) -> io::Result<()> {
    let mut head = Vec::new();
    let response = loop {
        // Reading only the head leaves the body untouched before authentication.
        head.push(stream.read_u8().await?);
        if head.ends_with(b"\r\n\r\n") {
            let status = match read_pass(&head) {
                Ok(Some(pass)) if passes.authenticate(pass).is_some() => "503 Service Unavailable",
                Ok(_) => "401 Unauthorized",
                Err(()) => "400 Bad Request",
            };
            break status;
        }
        if head.len() == HEAD_LIMIT {
            break "431 Request Header Fields Too Large";
        }
    };
    let response = format!("HTTP/1.1 {response}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

fn read_pass(head: &[u8]) -> Result<Option<&[u8]>, ()> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(head).map_err(|_| ())?.is_complete() {
        return Err(());
    }
    let mut pass = None;
    for header in request.headers {
        let value = if header.name.eq_ignore_ascii_case("x-api-key") {
            header.value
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
            &rest[1..]
        } else {
            continue;
        };
        if pass.replace(value).is_some() {
            return Err(());
        }
    }
    Ok(pass)
}
