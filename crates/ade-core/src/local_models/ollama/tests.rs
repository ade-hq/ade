use std::time::Duration;

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::oneshot,
    task::JoinHandle,
    time::timeout,
};

use super::*;

const BOUND: Duration = Duration::from_secs(5);
const TAG: &str = "smollm2:135m";

struct Exchange {
    request: &'static str,
    body: &'static str,
    hold_open: bool,
}

fn reply(request: &'static str, body: &'static str) -> Exchange {
    Exchange {
        request,
        body,
        hold_open: false,
    }
}

async fn fake(exchanges: Vec<Exchange>) -> (Ollama, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for exchange in exchanges {
            let (socket, _) = timeout(BOUND, listener.accept()).await.unwrap().unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), exchange.request);
            let mut content_length = 0;
            loop {
                line.clear();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    content_length = value.trim().parse().unwrap();
                }
            }
            if exchange.request.starts_with("POST /api/pull") {
                let mut body = vec![0; content_length];
                socket.read_exact(&mut body).await.unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["model"], TAG);
                assert_eq!(body["stream"], true);
            }
            let length = exchange.body.len() + usize::from(exchange.hold_open) * 1000;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(exchange.body.as_bytes()).await.unwrap();
            if exchange.hold_open {
                assert_eq!(
                    timeout(BOUND, socket.read_u8())
                        .await
                        .unwrap()
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::UnexpectedEof,
                    "cancelling must close the HTTP stream"
                );
            }
        }
    });
    (Ollama::new(endpoint), server)
}

#[tokio::test]
async fn probe_reads_version_and_installed_models() {
    let (ollama, server) = fake(vec![
        reply("GET /api/version HTTP/1.1", r#"{"version":"0.18.0"}"#),
        reply(
            "GET /api/tags HTTP/1.1",
            r#"{"models":[{"name":"smollm2:135m","size":271000000,"digest":"digest"}]}"#,
        ),
    ])
    .await;
    let (version, tags) = ollama.probe().await.expect("the loopback API is ready");
    assert_eq!(version, "0.18.0");
    assert_eq!(tags, [TAG]);
    server.await.unwrap();
}

#[tokio::test]
async fn pull_reports_streamed_progress_and_requires_success() {
    let (ollama, server) = fake(vec![reply(
        "POST /api/pull HTTP/1.1",
        concat!(
            "{\"status\":\"pulling layer\",\"digest\":\"sha256:layer\",\"total\":10,\"completed\":4}\n",
            "{\"status\":\"pulling layer\",\"digest\":\"sha256:layer\",\"total\":10,\"completed\":10}\n",
            "{\"status\":\"success\"}\n",
        ),
    )])
    .await;
    let mut progress = Vec::new();
    assert_eq!(
        ollama
            .pull(TAG, 10, 20, |completed, total| progress
                .push((completed, total)))
            .await,
        Ok(())
    );
    assert_eq!(progress, [(4, 10), (10, 10)]);
    server.await.unwrap();
}

#[tokio::test]
async fn pull_surfaces_in_band_error() {
    let (ollama, server) = fake(vec![reply(
        "POST /api/pull HTTP/1.1",
        "{\"status\":\"pulling manifest\"}\n{\"error\":\"digest mismatch\"}\n",
    )])
    .await;
    assert_eq!(
        ollama.pull(TAG, 10, 20, |_, _| {}).await,
        Err(Fault::Runtime)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn pull_refuses_shortage_before_sending_a_request() {
    let (ollama, server) = fake(vec![]).await;
    assert_eq!(
        ollama.pull(TAG, 11, 10, |_, _| {}).await,
        Err(Fault::DiskShortage {
            required: 11,
            available: 10,
        })
    );
    server.await.unwrap();
}

#[tokio::test]
async fn cancelling_pull_drops_the_stream() {
    let (ollama, server) = fake(vec![Exchange {
        request: "POST /api/pull HTTP/1.1",
        body: "{\"status\":\"pulling layer\",\"digest\":\"sha256:layer\",\"total\":10,\"completed\":4}\n",
        hold_open: true,
    }])
    .await;
    let (send, seen) = oneshot::channel();
    let pull = tokio::spawn(async move {
        let mut send = Some(send);
        ollama
            .pull(TAG, 10, 20, |_, _| {
                if let Some(send) = send.take() {
                    let _ = send.send(());
                }
            })
            .await
    });
    timeout(BOUND, seen)
        .await
        .unwrap()
        .expect("progress before cancellation");
    pull.abort();
    assert!(pull.await.unwrap_err().is_cancelled());
    server.await.unwrap();
}
