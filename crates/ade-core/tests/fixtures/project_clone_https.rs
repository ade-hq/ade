//! Git's dumb HTTP transport over TLS on an ephemeral loopback port.

use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

pub struct HttpsGit {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
    pub cert: PathBuf,
}

impl HttpsGit {
    pub fn start(scratch: &Path, repository: PathBuf) -> Self {
        let cert = scratch.join("loopback.crt");
        let key = scratch.join("loopback.key");
        assert!(
            Command::new("openssl")
                .current_dir(scratch)
                .args([
                    "req",
                    "-x509",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-days",
                    "1",
                    "-subj",
                    "/CN=127.0.0.1",
                    "-addext",
                    "subjectAltName=IP:127.0.0.1",
                    "-out",
                    "loopback.crt",
                    "-keyout",
                    "loopback.key",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("openssl creates the loopback certificate")
                .success()
        );
        let config = Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_file(&cert).unwrap()],
                    PrivateKeyDer::from_pem_file(&key).unwrap(),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let server = thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let _ = respond(stream, &config, &repository);
            }
        });
        Self {
            addr,
            stop,
            server: Some(server),
            cert,
        }
    }

    pub fn url(&self, repo: &str) -> String {
        format!("https://{}/{repo}", self.addr)
    }
}

impl Drop for HttpsGit {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(2));
        self.server.take().unwrap().join().unwrap();
    }
}

fn respond(stream: TcpStream, config: &Arc<ServerConfig>, repository: &Path) -> io::Result<()> {
    let bound = Some(Duration::from_secs(4));
    stream.set_read_timeout(bound)?;
    stream.set_write_timeout(bound)?;
    let connection = ServerConnection::new(Arc::clone(config)).map_err(io::Error::other)?;
    let tls = StreamOwned::new(connection, stream);
    let mut tls = BufReader::new(tls);
    let mut request = String::new();
    tls.read_line(&mut request)?;
    let target = request
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    // Git and curl can close an idle connection without making a request.
    if target.is_empty() {
        return Ok(());
    }
    let response = if target.starts_with("/private.git/") {
        (
            "401 Unauthorized",
            "WWW-Authenticate: Basic realm=\"fixture\"\r\n",
            Vec::new(),
        )
    } else {
        let body = target
            .strip_prefix("/sample.git/")
            .map(Path::new)
            .filter(|path| {
                path.components()
                    .all(|part| matches!(part, Component::Normal(_)))
            })
            .and_then(|path| fs::read(repository.join(path)).ok());
        match body {
            Some(body) => ("200 OK", "", body),
            None => ("404 Not Found", "", Vec::new()),
        }
    };
    loop {
        let mut line = String::new();
        if tls.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
    }
    if target == "/stalled.git/info/refs" {
        // Begin the response, then leave the body pending until Git closes the connection.
        let mut tls = tls.into_inner();
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 32\r\n\r\n")?;
        tls.flush()?;
        let _ = tls.read(&mut [0]);
        return Ok(());
    }
    let (status, headers, body) = response;
    let mut tls = tls.into_inner();
    write!(
        tls,
        "HTTP/1.1 {status}\r\n{headers}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    tls.write_all(&body)?;
    tls.conn.send_close_notify();
    tls.flush()
}
