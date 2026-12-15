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

pub(in crate::local_models) struct Exchange {
    pub(in crate::local_models) request: &'static str,
    pub(in crate::local_models) body: &'static str,
    pub(in crate::local_models) hold_open: bool,
}

pub(in crate::local_models) fn reply(request: &'static str, body: &'static str) -> Exchange {
    Exchange {
        request,
        body,
        hold_open: false,
    }
}

pub(in crate::local_models) async fn fake(exchanges: Vec<Exchange>) -> (Ollama, JoinHandle<()>) {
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
            if content_length != 0 {
                let mut body = vec![0; content_length];
                socket.read_exact(&mut body).await.unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["model"], TAG);
                if exchange.request.contains("/api/pull")
                    || exchange.request.contains("/api/generate")
                {
                    assert_eq!(body["stream"], true);
                }
                if exchange.request.contains("/api/generate") {
                    assert_eq!(body["prompt"], "Say good morning");
                }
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
    assert_eq!(
        tags.iter().map(|tag| tag.tag.as_str()).collect::<Vec<_>>(),
        [TAG]
    );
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

#[tokio::test]
async fn pull_with_progress_and_no_terminal_success_fails() {
    let (ollama, server) = fake(vec![reply(
        "POST /api/pull HTTP/1.1",
        "{\"status\":\"verifying sha256 digest\"}\n",
    )])
    .await;
    assert_eq!(
        ollama.pull(TAG, 10, 20, |_, _| {}).await,
        Err(Fault::InvalidResponse)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn try_reads_one_local_reply_and_delete_uses_the_runtime() {
    let show = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        r##"{"modelfile":"# A generated model\nFROM C:/srv/ollama/blobs/sha256-123\n"}"##
    } else {
        r##"{"modelfile":"# A generated model\nFROM /srv/ollama/blobs/sha256-123\n"}"##
    };
    let (ollama, server) = fake(vec![
        reply("POST /api/show HTTP/1.1", show),
        reply(
            "POST /api/generate HTTP/1.1",
            concat!(
                "{\"response\":\"Good\",\"done\":false}\n",
                "{\"response\":\" morning\",\"done\":true}\n",
            ),
        ),
        reply("DELETE /api/delete HTTP/1.1", ""),
    ])
    .await;
    let mut reply = String::new();
    ollama
        .generate(TAG, "Say good morning", |delta| {
            reply.push_str(delta);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(reply, "Good morning");
    assert_eq!(ollama.delete(TAG).await, Ok(()));
    server.await.unwrap();
}

#[tokio::test]
async fn try_does_not_send_a_prompt_to_a_remote_model() {
    let (ollama, server) = fake(vec![reply(
        "POST /api/show HTTP/1.1",
        r#"{"modelfile":"FROM vendor:model-cloud","remote_host":"https://ollama.com","remote_model":"vendor:model"}"#,
    )])
    .await;
    assert_eq!(
        ollama.generate(TAG, "local only", |_| Ok(())).await,
        Err(Fault::CloudModel)
    );
    server.await.unwrap();
}
