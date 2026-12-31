//! A loopback Gemini stand-in using the same SSE reply as antigravity_real.rs.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use flate2::read::GzDecoder;
use serde_json::{Value, json};

const MAX_BODY: usize = 8 * 1024 * 1024;

pub(super) struct Request {
    pub at: Instant,
    pub path: String,
    pub body: Value,
    pub body_bytes: usize,
    pub non_json_body: bool,
    pub media_body: bool,
}

type Observe = dyn Fn(Request) -> Value + Send + Sync;

pub(super) fn start(observe: impl Fn(Request) -> Value + Send + Sync + 'static) {
    let endpoint = std::env::var("GOOGLE_GEMINI_BASE_URL").expect("the hosted carrier sets it");
    let address: SocketAddr = endpoint.strip_prefix("http://").unwrap().parse().unwrap();
    assert!(address.ip().is_loopback(), "the stand-in must use loopback");
    let listener = TcpListener::bind(address).unwrap();
    let observe = Arc::new(observe);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let observe = Arc::clone(&observe);
            thread::spawn(move || {
                if let Err(error) = answer(stream, &*observe) {
                    eprintln!("Antigravity attachment stand-in connection: {error}");
                }
            });
        }
    });
}

fn answer(stream: TcpStream, observe: &Observe) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut stream = BufReader::new(stream);
    let mut first = String::new();
    stream.read_line(&mut first)?;
    let at = Instant::now();
    let Some(target) = first.split_whitespace().nth(1) else {
        return Ok(());
    };
    // The query string may include the synthetic key. It is never part of the journal.
    let path = target.split('?').next().unwrap_or_default().to_owned();
    let (mut length, mut gzip, mut declared_media) = (0, false, false);
    loop {
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().map_err(io::Error::other)?;
        } else if name.eq_ignore_ascii_case("content-encoding") {
            gzip = value.eq_ignore_ascii_case("gzip");
        } else if name.eq_ignore_ascii_case("content-type") {
            declared_media = value.starts_with("image/") || value == "application/octet-stream";
        }
    }
    if length > MAX_BODY {
        return Err(io::Error::other("oversized request"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    if gzip {
        let mut decoded = Vec::new();
        GzDecoder::new(bytes.as_slice())
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut decoded)?;
        if decoded.len() > MAX_BODY {
            return Err(io::Error::other("oversized decoded request"));
        }
        bytes = decoded;
    }
    let parsed = serde_json::from_slice(&bytes);
    let part = observe(Request {
        at,
        path,
        body_bytes: bytes.len(),
        non_json_body: !bytes.is_empty() && parsed.is_err(),
        media_body: declared_media || bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        body: parsed.unwrap_or_default(),
    });
    let reply = json!({
        "candidates": [{"index": 0, "finishReason": "STOP",
            "content": {"role": "model", "parts": [part]}}],
        "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2},
        "modelVersion": "stand-in",
    });
    write!(
        stream.get_mut(),
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {reply}\r\n\r\n"
    )
}
