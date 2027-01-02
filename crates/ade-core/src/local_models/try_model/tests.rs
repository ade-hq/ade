use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_platform::{
    HostOs, IpcStream, Platform,
    fake::{FakeConfig, platform},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc},
    time::timeout,
};
use uuid::Uuid;

use super::LiveModel;
use crate::{
    ipc::{self, Authentication, Carrier, Fault, Receive},
    supervisor::{Options, Service, StartError, run_service},
    wire::{
        RequestDecoder,
        local_models::{EngineBackend, EngineId},
    },
};

const IO_BOUND: Duration = Duration::from_secs(5);
const POLL_BOUND: Duration = Duration::from_secs(10);

struct ChannelCarrier {
    incoming: mpsc::UnboundedReceiver<Receive>,
    outgoing: mpsc::UnboundedSender<String>,
}

impl Carrier for ChannelCarrier {
    async fn receive(&mut self, _limit: u64) -> Receive {
        self.incoming.recv().await.unwrap_or(Receive::End)
    }

    async fn send(&mut self, text: &str) -> std::io::Result<()> {
        self.outgoing
            .send(text.to_owned())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))
    }

    async fn send_binary(&mut self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    async fn close(&mut self, fault: Fault) {
        let _ = self.outgoing.send(fault.bye());
    }
}

struct BlockingWriteCarrier {
    incoming: mpsc::UnboundedReceiver<Receive>,
    outgoing: mpsc::UnboundedSender<String>,
    block_writes: Arc<AtomicBool>,
    write_blocked: Arc<Notify>,
    release_write: Arc<Notify>,
}

impl Carrier for BlockingWriteCarrier {
    async fn receive(&mut self, _limit: u64) -> Receive {
        self.incoming.recv().await.unwrap_or(Receive::End)
    }

    async fn send(&mut self, text: &str) -> std::io::Result<()> {
        if self.block_writes.load(Ordering::SeqCst) {
            self.write_blocked.notify_one();
            self.release_write.notified().await;
        }
        self.outgoing
            .send(text.to_owned())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))
    }

    async fn send_binary(&mut self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    async fn close(&mut self, fault: Fault) {
        let _ = self.outgoing.send(fault.bye());
    }
}

struct TestCore {
    root: tempfile::TempDir,
    client: Platform,
    service: Arc<Service>,
    task: Option<JoinHandle<Result<(), StartError>>>,
}

impl TestCore {
    fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let client = machine.another_instance();
        let (tx, rx) = std::sync::mpsc::channel();
        let task = thread::Builder::new()
            .name("ade-789-try-core".into())
            .spawn(move || {
                run_service(
                    platform,
                    Options::default(),
                    ipc::default_limits(),
                    None,
                    move |service| {
                        let _ = tx.send(service.clone());
                    },
                )
            })
            .unwrap();
        let service = rx.recv_timeout(IO_BOUND).expect("service started");
        Self {
            root,
            client,
            service,
            task: Some(task),
        }
    }

    async fn connect_owner(&self) -> Box<dyn IpcStream> {
        self.client
            .ipc
            .connect(IO_BOUND)
            .await
            .expect("platform IPC connected")
            .stream
    }

    async fn connect_owner_with_try(&self) -> Box<dyn IpcStream> {
        let mut owner = self.connect_owner().await;
        write_frame(
            &mut *owner,
            &json!({
                "t": "hello",
                "protocol": {"versions": [1]},
                "client": {"name": "try-test", "version": "1"},
                "features": ["local_model_try"]
            }),
        )
        .await;
        let welcome = read_frame(&mut *owner).await;
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature == "local_model_try"),
            "owner must negotiate local_model_try: {welcome}"
        );
        self.wait_ready(&mut *owner).await;
        owner
    }

    async fn wait_ready(&self, stream: &mut dyn IpcStream) -> Value {
        let deadline = std::time::Instant::now() + IO_BOUND;
        loop {
            let reply = request_stream(stream, 1, "core.status", json!({})).await;
            match reply["result"]["core"]["state"].as_str() {
                Some("ready" | "degraded") => return reply,
                Some("starting") if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                _ => panic!("core did not reach ready: {reply}"),
            }
        }
    }

    fn mount_fake_model(&self, engine: EngineId, backend: Option<EngineBackend>, origin: String) {
        self.service
            .local_models
            .set_test_try_models(vec![LiveModel {
                launch: Uuid::now_v7(),
                engine,
                backend,
                model: "Fixture Model".into(),
                origin,
                key: "fixture-secret-key".into(),
                strata: None,
            }]);
    }
}

impl Drop for TestCore {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished() {
                let _ = self.client.lifetime.stop(IO_BOUND);
            }
            let _ = task.join();
        }
    }
}

async fn write_frame(stream: &mut dyn IpcStream, message: &Value) {
    let body = serde_json::to_vec(message).unwrap();
    timeout(IO_BOUND, async {
        stream
            .write_u32((body.len() + 1).try_into().unwrap())
            .await?;
        stream.write_u8(0).await?;
        stream.write_all(&body).await
    })
    .await
    .expect("write timeout")
    .expect("write frame");
}

async fn read_frame(stream: &mut dyn IpcStream) -> Value {
    let body = timeout(IO_BOUND, async {
        let length = stream.read_u32().await?;
        assert!((1..=4_194_305).contains(&length));
        assert_eq!(stream.read_u8().await?, 0);
        let mut body = vec![0; length as usize - 1];
        stream.read_exact(&mut body).await?;
        Ok::<_, std::io::Error>(body)
    })
    .await
    .expect("read timeout")
    .expect("read frame");
    serde_json::from_slice(&body).unwrap()
}

async fn request_stream(stream: &mut dyn IpcStream, id: u32, op: &str, args: Value) -> Value {
    write_frame(
        stream,
        &json!({"t": "req", "id": id, "op": op, "args": args}),
    )
    .await;
    let reply = read_frame(stream).await;
    assert_eq!(reply["id"], id, "{reply}");
    reply
}

async fn read_http_request(stream: &mut TcpStream) -> (String, Value) {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        header.push(
            timeout(IO_BOUND, stream.read_u8())
                .await
                .expect("header timeout")
                .expect("header byte"),
        );
    }
    let head = String::from_utf8(header).expect("utf-8 request head");
    let content_length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .expect("Content-Length header");
    let mut body = vec![0; content_length];
    timeout(IO_BOUND, stream.read_exact(&mut body))
        .await
        .expect("body timeout")
        .expect("body bytes");
    let parsed = serde_json::from_slice(&body).expect("JSON request body");
    (head, parsed)
}

async fn wait_client_closed(stream: &mut TcpStream) {
    let mut buf = [0; 64];
    timeout(POLL_BOUND, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await
    .expect("client must close the engine HTTP connection");
}

async fn poll_until(
    stream: &mut dyn IpcStream,
    try_id: &str,
    next_id: &mut u32,
    mut predicate: impl FnMut(&str, &Value) -> bool,
) -> (String, Value) {
    let deadline = std::time::Instant::now() + POLL_BOUND;
    let mut text = String::new();
    let mut cursor = 0u64;
    loop {
        let id = *next_id;
        *next_id += 1;
        let reply = request_stream(
            stream,
            id,
            "local_models.try_read",
            json!({"try_id": try_id, "after": cursor}),
        )
        .await;
        assert_eq!(reply["ok"], true, "{reply}");
        let result = &reply["result"];
        text.push_str(result["delta"].as_str().unwrap());
        cursor = result["next"].as_u64().unwrap();
        assert_eq!(cursor as usize, text.len(), "{reply}");
        if predicate(&text, result) {
            return (text, reply);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for try state; last reply: {reply}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn is_terminal(state: &str) -> bool {
    matches!(
        state,
        "finished" | "cut" | "stopped" | "failed" | "model_stopped"
    )
}

fn find_bytes_in_dir(base: &Path, dir: &Path, needle: &[u8]) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if let Some(found) = find_bytes_in_dir(base, &path, needle) {
                return Some(found);
            }
        } else if let Ok(bytes) = fs::read(&path)
            && bytes.windows(needle.len()).any(|window| window == needle)
        {
            return Some(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
        }
    }
    None
}

#[test]
fn ade_789_decoder_accepts_the_four_try_operations() {
    let decoder = RequestDecoder::new().unwrap();
    let target_id = Uuid::now_v7();
    let try_id = Uuid::now_v7();
    for frame in [
        json!({"t": "req", "id": 1, "op": "local_models.try_targets", "args": {}}),
        json!({"t": "req", "id": 2, "op": "local_models.try_start", "args": {"target_id": target_id, "question": "Hello"}}),
        json!({"t": "req", "id": 3, "op": "local_models.try_read", "args": {"try_id": try_id, "after": 0}}),
        json!({"t": "req", "id": 4, "op": "local_models.try_cancel", "args": {"try_id": try_id}}),
    ] {
        decoder
            .decode(frame.clone())
            .unwrap_or_else(|error| panic!("decoder rejected {frame}: {error:?}"));
    }
}

#[test]
fn ade_789_windows_llama_server_reports_cpu_backend() {
    use crate::local_models::llama::try_backend;

    assert_eq!(
        try_backend(HostOs::Windows, false),
        Some(EngineBackend::Cpu)
    );
    assert_eq!(try_backend(HostOs::Windows, true), Some(EngineBackend::Cpu));
    assert_eq!(try_backend(HostOs::Linux, true), Some(EngineBackend::Cpu));
    assert_eq!(try_backend(HostOs::Linux, false), None);
    assert_eq!(try_backend(HostOs::Macos, false), None);
}

#[tokio::test]
async fn ade_789_owner_negotiates_local_model_try_and_lists_targets() {
    let core = TestCore::start();
    let mut owner = core.connect_owner_with_try().await;
    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    assert_eq!(targets["ok"], true, "{targets}");
    assert!(targets["result"]["targets"].is_array(), "{targets}");
}

#[tokio::test]
async fn ade_789_owner_without_feature_gets_unsupported() {
    let core = TestCore::start();
    let mut owner = core.connect_owner().await;
    write_frame(
        &mut *owner,
        &json!({
            "t": "hello",
            "protocol": {"versions": [1]},
            "client": {"name": "old-ui", "version": "1"},
            "features": []
        }),
    )
    .await;
    let welcome = read_frame(&mut *owner).await;
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    core.wait_ready(&mut *owner).await;
    let reply = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "unsupported", "{reply}");
}

#[tokio::test]
async fn ade_789_remote_pairing_is_refused_local_model_try() {
    let core = TestCore::start();
    let mut owner = core.connect_owner().await;
    write_frame(
        &mut *owner,
        &json!({
            "t": "hello",
            "protocol": {"versions": [1]},
            "client": {"name": "try-test", "version": "1"},
            "features": []
        }),
    )
    .await;
    let _ = read_frame(&mut *owner).await;
    core.wait_ready(&mut *owner).await;

    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let carrier = ChannelCarrier {
        incoming: in_rx,
        outgoing: out_tx,
    };
    let conn = tokio::spawn(ipc::connection(
        core.service.clone(),
        carrier,
        Authentication::Remote("remote-pairing-peer".into()),
        IO_BOUND,
    ));
    in_tx
        .send(Receive::Text(
            json!({
                "t": "hello",
                "protocol": {"versions": [1]},
                "client": {"name": "phone-test", "version": "1"},
                "auth": {"scheme": "remote-pairing"},
                "features": ["local_model_try"]
            })
            .to_string(),
        ))
        .unwrap();
    let welcome: Value = serde_json::from_str(
        &timeout(IO_BOUND, out_rx.recv())
            .await
            .expect("welcome timeout")
            .expect("welcome"),
    )
    .unwrap();
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    assert!(
        !welcome["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == "local_model_try"),
        "remote pairing must not negotiate local_model_try: {welcome}"
    );
    in_tx
        .send(Receive::Text(
            json!({"t": "req", "id": 10, "op": "local_models.try_targets", "args": {}}).to_string(),
        ))
        .unwrap();
    let reply: Value = serde_json::from_str(
        &timeout(IO_BOUND, out_rx.recv())
            .await
            .expect("reply timeout")
            .expect("reply"),
    )
    .unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "owner_only", "{reply}");
    drop(in_tx);
    let _ = timeout(IO_BOUND, conn).await;
}

#[tokio::test]
async fn ade_789_stream_with_thinking_before_first_word_reports_time_and_speed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let release_answer = Arc::new(Notify::new());
    let release_for_server = release_answer.clone();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (head, body) = read_http_request(&mut stream).await;
        assert!(
            head.contains("Authorization: Bearer fixture-secret-key")
                || head
                    .to_ascii_lowercase()
                    .contains("authorization: bearer fixture-secret-key")
        );
        assert_eq!(body["cache_prompt"], json!(false));
        assert_eq!(body["logprobs"], json!(true));
        assert_eq!(body["stream"], json!(true));
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Hidden plan\"},\"logprobs\":{\"content\":[{},{}]}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        release_for_server.notified().await;
        tokio::time::sleep(Duration::from_millis(25)).await;
        stream
            .write_all(
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"},\"logprobs\":{\"content\":[{},{}]}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"world\"},\"logprobs\":{\"content\":[{},{}]}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"completion_tokens\":6}}\n\n",
                    "data: [DONE]\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    assert_eq!(targets["ok"], true, "{targets}");
    let target = &targets["result"]["targets"][0];
    assert_eq!(target["engine"], "llama_server");
    assert_eq!(target["backend"], "cpu");
    let target_id = target["target_id"].as_str().unwrap().to_owned();

    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Say hello"}),
    )
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (during_thinking, thinking_reply) =
        poll_until(&mut *owner, &try_id, &mut id, |_, result| {
            result["state"] == "thinking"
        })
        .await;
    assert_eq!(during_thinking, "", "thinking text must not leak to delta");
    assert_eq!(thinking_reply["result"]["state"], "thinking");

    release_answer.notify_one();

    let (answer_text, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        is_terminal(result["state"].as_str().unwrap())
    })
    .await;
    assert_eq!(final_reply["result"]["state"], "finished", "{final_reply}");
    assert_eq!(answer_text, "Hello world");
    assert!(
        !answer_text.contains("Hidden plan"),
        "thinking must stay hidden: {answer_text}"
    );
    let measurements = &final_reply["result"]["measurements"];
    assert!(measurements["first_word_ms"].is_u64(), "{measurements}");
    let speed = measurements["tokens_per_second"]
        .as_f64()
        .expect("covered stream must report tokens_per_second");
    assert!(speed.is_finite() && speed > 0.0, "{measurements}");

    timeout(IO_BOUND, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn ade_789_missing_token_coverage_reports_unmeasured_speed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (_, body) = read_http_request(&mut stream).await;
        assert_eq!(body["return_token_ids"], json!(true));
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Uncovered \"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        stream
            .write_all(
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"reply\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"completion_tokens\":6}}\n\n",
                    "data: [DONE]\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::Vllm, Some(EngineBackend::Rocm), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Check speed coverage"}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (text, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        is_terminal(result["state"].as_str().unwrap())
    })
    .await;
    assert_eq!(text, "Uncovered reply");
    assert_eq!(final_reply["result"]["state"], "finished", "{final_reply}");
    let measurements = &final_reply["result"]["measurements"];
    assert!(measurements["first_word_ms"].is_u64(), "{measurements}");
    assert!(
        measurements["tokens_per_second"].is_null(),
        "uncovered stream must leave speed unmeasured: {measurements}"
    );

    timeout(IO_BOUND, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn ade_789_cancel_stops_stream_closes_request_and_keeps_partial_answer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Partial answer\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Stream slowly"}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (partial, _) = poll_until(&mut *owner, &try_id, &mut id, |text, result| {
        text == "Partial answer" && result["state"] == "answering"
    })
    .await;
    assert_eq!(partial, "Partial answer");

    let cancel = request_stream(
        &mut *owner,
        id,
        "local_models.try_cancel",
        json!({"try_id": try_id}),
    )
    .await;
    id += 1;
    assert_eq!(cancel["ok"], true, "{cancel}");
    assert_eq!(cancel["result"]["state"], "stopped", "{cancel}");

    timeout(IO_BOUND, server).await.unwrap().unwrap();

    let (_, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        result["state"] == "stopped" && result["measurements"].is_object()
    })
    .await;
    assert_eq!(final_reply["result"]["state"], "stopped");
    let full = request_stream(
        &mut *owner,
        id,
        "local_models.try_read",
        json!({"try_id": try_id, "after": 0}),
    )
    .await;
    assert_eq!(full["result"]["delta"], "Partial answer");
}

#[tokio::test]
async fn ade_789_model_stopped_in_the_middle_reports_model_stopped() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Before stop\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::Strata, Some(EngineBackend::Hip), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Keep streaming"}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (partial, _) = poll_until(&mut *owner, &try_id, &mut id, |text, result| {
        text == "Before stop" && result["state"] == "answering"
    })
    .await;
    assert_eq!(partial, "Before stop");

    // Simulate the running model stopping in the middle of the answer.
    core.service.local_models.set_test_try_models(Vec::new());

    timeout(POLL_BOUND, server).await.unwrap().unwrap();

    let (_, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        is_terminal(result["state"].as_str().unwrap())
    })
    .await;
    assert_eq!(
        final_reply["result"]["state"], "model_stopped",
        "{final_reply}"
    );
    let full = request_stream(
        &mut *owner,
        id,
        "local_models.try_read",
        json!({"try_id": try_id, "after": 0}),
    )
    .await;
    assert_eq!(full["result"]["delta"], "Before stop");
}

#[tokio::test]
async fn ade_789_client_disconnect_wipes_text_and_ends_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Volatile reply\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Temporary question"}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (partial, _) = poll_until(&mut *owner, &try_id, &mut id, |text, result| {
        text == "Volatile reply" && result["state"] == "answering"
    })
    .await;
    assert_eq!(partial, "Volatile reply");
    assert!(core.service.local_models.tries.has_any_stored_text());

    // Client disconnects: request must end and answer text must be wiped.
    drop(owner);
    timeout(POLL_BOUND, server).await.unwrap().unwrap();

    let deadline = std::time::Instant::now() + POLL_BOUND;
    while core.service.local_models.tries.has_any_stored_text()
        || core.service.local_models.tries.session_count() > 0
    {
        assert!(
            std::time::Instant::now() < deadline,
            "disconnected client's try state was not wiped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn ade_789_second_start_while_one_runs_is_refused_busy() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Busy\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner_a = core.connect_owner_with_try().await;
    let mut owner_b = core.connect_owner_with_try().await;

    let targets_a = request_stream(&mut *owner_a, 2, "local_models.try_targets", json!({})).await;
    let target_a = targets_a["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let targets_b = request_stream(&mut *owner_b, 2, "local_models.try_targets", json!({})).await;
    let target_b = targets_b["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let started = request_stream(
        &mut *owner_a,
        3,
        "local_models.try_start",
        json!({"target_id": target_a, "question": "First question"}),
    )
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let _ = poll_until(&mut *owner_a, &try_id, &mut id, |text, _| text == "Busy").await;

    // Second start on the same connection is refused as busy.
    let same_conn = request_stream(
        &mut *owner_a,
        id,
        "local_models.try_start",
        json!({"target_id": target_a, "question": "Second on same connection"}),
    )
    .await;
    id += 1;
    assert_eq!(same_conn["ok"], false, "{same_conn}");
    assert_eq!(same_conn["error"]["code"], "conflict", "{same_conn}");
    assert_eq!(
        same_conn["error"]["details"]["reason"], "busy",
        "{same_conn}"
    );

    // Second start on another owner connection against the same live model is also refused.
    let other_conn = request_stream(
        &mut *owner_b,
        3,
        "local_models.try_start",
        json!({"target_id": target_b, "question": "Second on other connection"}),
    )
    .await;
    assert_eq!(other_conn["ok"], false, "{other_conn}");
    assert_eq!(other_conn["error"]["code"], "conflict", "{other_conn}");
    assert_eq!(
        other_conn["error"]["details"]["reason"], "busy",
        "{other_conn}"
    );

    let _ = request_stream(
        &mut *owner_a,
        id,
        "local_models.try_cancel",
        json!({"try_id": try_id}),
    )
    .await;
    timeout(IO_BOUND, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn ade_789_question_over_4096_bytes_and_blank_are_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_server = hits.clone();
    let server = tokio::spawn(async move {
        if listener.accept().await.is_ok() {
            hits_for_server.fetch_add(1, Ordering::SeqCst);
        }
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 4097 ASCII bytes fails schema maxLength (4096).
    let ascii_over = "a".repeat(4097);
    // 2049 Cyrillic letters = 4098 UTF-8 bytes (<= 4096 chars), caught by try_model byte cap.
    let utf8_over = "ж".repeat(2049);
    assert_eq!(utf8_over.chars().count(), 2049);
    assert_eq!(utf8_over.len(), 4098);
    let blank = "   \n\t  ".to_owned();

    for (req_id, question) in [(3, ascii_over), (4, utf8_over), (5, blank)] {
        let reply = request_stream(
            &mut *owner,
            req_id,
            "local_models.try_start",
            json!({"target_id": target_id, "question": question}),
        )
        .await;
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["code"], "invalid_argument", "{reply}");
        assert_eq!(
            reply["error"]["details"]["pointer"], "/args/question",
            "{reply}"
        );
    }

    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "refused questions must never reach the engine"
    );
    server.abort();
}

#[tokio::test]
async fn ade_789_answer_over_64_kib_interrupts_without_exceeding_cap() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await;
        let piece = "x".repeat(1024);
        let event =
            format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{piece}\"}}}}]}}\n\n");
        for _ in 0..70 {
            if stream.write_all(event.as_bytes()).await.is_err() {
                break;
            }
        }
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Write a long answer"}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let (text, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        is_terminal(result["state"].as_str().unwrap())
    })
    .await;
    assert_eq!(final_reply["result"]["state"], "failed", "{final_reply}");
    assert_eq!(
        final_reply["result"]["failure"], "interrupted",
        "{final_reply}"
    );
    assert!(
        text.len() <= 65_536,
        "answer exceeded 64 KiB: {}",
        text.len()
    );
    assert_eq!(text.len(), 65_536);

    timeout(POLL_BOUND, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn ade_789_engine_error_body_is_never_shown_raw() {
    const SECRET: &str = "RAW_ENGINE_SECRET_STACKTRACE_98765";
    let cases = [
        (
            format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{\"error\":{{\"message\":\"{SECRET}\"}}}}"
            ),
            "request",
        ),
        (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {{\"error\":{{\"message\":\"{SECRET}\"}}}}\n\n"
            ),
            "engine",
        ),
        (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: error\ndata: {SECRET}\n\n"
            ),
            "interrupted",
        ),
    ];

    let core = TestCore::start();
    let mut owner = core.connect_owner_with_try().await;
    let mut id = 2;

    for (raw_response, expected_failure) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let _ = stream.write_all(raw_response.as_bytes()).await;
            let _ = stream.shutdown().await;
        });

        core.mount_fake_model(EngineId::Vllm, Some(EngineBackend::Rocm), origin);
        let targets = request_stream(&mut *owner, id, "local_models.try_targets", json!({})).await;
        id += 1;
        let target_id = targets["result"]["targets"][0]["target_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let started = request_stream(
            &mut *owner,
            id,
            "local_models.try_start",
            json!({"target_id": target_id, "question": "Trigger engine error"}),
        )
        .await;
        id += 1;
        let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

        let (text, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
            is_terminal(result["state"].as_str().unwrap())
        })
        .await;
        assert_eq!(text, "", "raw error text must never enter answer");
        assert_eq!(final_reply["result"]["state"], "failed", "{final_reply}");
        assert_eq!(
            final_reply["result"]["failure"], expected_failure,
            "{final_reply}"
        );
        assert!(
            !final_reply.to_string().contains(SECRET),
            "engine error body leaked to wire: {final_reply}"
        );

        timeout(IO_BOUND, server).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn ade_789_try_stores_nothing_in_store_and_keeps_ollama_unchanged() {
    let question_sentinel = format!("ADE_789_VOLATILE_QUESTION_{}", Uuid::now_v7());
    let answer_sentinel = format!("ADE_789_VOLATILE_ANSWER_{}", Uuid::now_v7());
    let server_answer = answer_sentinel.clone();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
             data: {{\"choices\":[{{\"delta\":{{\"content\":\"{server_answer}\"}}}}]}}\n\n\
             data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
             data: [DONE]\n\n"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner = core.connect_owner_with_try().await;

    let snapshot = request_stream(&mut *owner, 2, "local_models.get", json!({})).await;
    assert_eq!(snapshot["ok"], true, "{snapshot}");
    assert_eq!(snapshot["result"]["runtime"], "ollama", "{snapshot}");

    let targets = request_stream(&mut *owner, 3, "local_models.try_targets", json!({})).await;
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = request_stream(
        &mut *owner,
        4,
        "local_models.try_start",
        json!({"target_id": target_id, "question": question_sentinel}),
    )
    .await;
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 5;
    let (text, final_reply) = poll_until(&mut *owner, &try_id, &mut id, |_, result| {
        is_terminal(result["state"].as_str().unwrap())
    })
    .await;
    assert_eq!(final_reply["result"]["state"], "finished", "{final_reply}");
    assert_eq!(text, answer_sentinel);
    timeout(IO_BOUND, server).await.unwrap().unwrap();

    // Neither question nor answer may be written to any file under the core's temp/state root.
    if let Some(found) = find_bytes_in_dir(
        core.root.path(),
        core.root.path(),
        question_sentinel.as_bytes(),
    ) {
        panic!("question sentinel was persisted at {}", found.display());
    }
    if let Some(found) = find_bytes_in_dir(
        core.root.path(),
        core.root.path(),
        answer_sentinel.as_bytes(),
    ) {
        panic!("answer sentinel was persisted at {}", found.display());
    }
}

#[tokio::test]
async fn ade_789_start_racing_cancel_waits_for_previous_connection_teardown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let (_, first_body) = read_http_request(&mut first).await;
        assert_eq!(first_body["messages"][0]["content"], "First question");
        first
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"First\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();

        let mut buf = [0u8; 64];
        let mut first_closed = false;
        let mut second = loop {
            tokio::select! {
                biased;
                read = first.read(&mut buf), if !first_closed => {
                    match read {
                        Ok(0) | Err(_) => first_closed = true,
                        Ok(_) => {}
                    }
                }
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    break stream;
                }
            }
        };
        if !first_closed {
            first_closed = match first.try_read(&mut buf) {
                Ok(0) => true,
                Err(error) => error.kind() != std::io::ErrorKind::WouldBlock,
                Ok(_) => false,
            };
        }
        assert!(
            first_closed,
            "second try connection arrived while first HTTP driver was still open"
        );
        drop(first);

        let (_, second_body) = read_http_request(&mut second).await;
        assert_eq!(second_body["messages"][0]["content"], "Second question");
        second
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Second\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let core = TestCore::start();
    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);
    let mut owner_a = core.connect_owner_with_try().await;
    let mut owner_b = core.connect_owner_with_try().await;

    let targets_a = request_stream(&mut *owner_a, 2, "local_models.try_targets", json!({})).await;
    let target_a = targets_a["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let targets_b = request_stream(&mut *owner_b, 2, "local_models.try_targets", json!({})).await;
    let target_b = targets_b["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let started = request_stream(
        &mut *owner_a,
        3,
        "local_models.try_start",
        json!({"target_id": target_a, "question": "First question"}),
    )
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let first_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id_a = 4;
    let (partial, _) = poll_until(&mut *owner_a, &first_id, &mut id_a, |text, result| {
        text == "First" && result["state"] == "answering"
    })
    .await;
    assert_eq!(partial, "First");

    // Race a second start on the same launch against cancel without waiting for the fake server.
    let cancel_fut = request_stream(
        &mut *owner_a,
        id_a,
        "local_models.try_cancel",
        json!({"try_id": first_id}),
    );
    let restart_fut = async {
        let mut id_b = 3;
        let deadline = std::time::Instant::now() + POLL_BOUND;
        loop {
            let reply = request_stream(
                &mut *owner_b,
                id_b,
                "local_models.try_start",
                json!({"target_id": target_b, "question": "Second question"}),
            )
            .await;
            id_b += 1;
            if reply["ok"] == true {
                return (reply["result"]["try_id"].as_str().unwrap().to_owned(), id_b);
            }
            assert_eq!(reply["error"]["code"], "conflict", "{reply}");
            assert_eq!(reply["error"]["details"]["reason"], "busy", "{reply}");
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for launch reservation to clear after cancel"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (cancel_reply, (second_id, mut id_b)) = tokio::join!(cancel_fut, restart_fut);
    assert_eq!(cancel_reply["ok"], true, "{cancel_reply}");
    assert_eq!(cancel_reply["result"]["state"], "stopped", "{cancel_reply}");

    let (second_text, final_reply) =
        poll_until(&mut *owner_b, &second_id, &mut id_b, |_, result| {
            is_terminal(result["state"].as_str().unwrap())
        })
        .await;
    timeout(IO_BOUND, server).await.unwrap().unwrap();
    assert_eq!(final_reply["result"]["state"], "finished", "{final_reply}");
    assert_eq!(second_text, "Second");
}

#[tokio::test]
async fn ade_789_aborted_ipc_connection_with_blocked_write_wipes_text_and_ends_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        stream
            .write_all(
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Blocked write reply\"}}]}\n\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        wait_client_closed(&mut stream).await;
    });

    let core = TestCore::start();
    let mut ready_probe = core.connect_owner().await;
    write_frame(
        &mut *ready_probe,
        &json!({
            "t": "hello",
            "protocol": {"versions": [1]},
            "client": {"name": "ready-probe", "version": "1"},
            "features": []
        }),
    )
    .await;
    let _ = read_frame(&mut *ready_probe).await;
    core.wait_ready(&mut *ready_probe).await;
    drop(ready_probe);

    core.mount_fake_model(EngineId::LlamaServer, Some(EngineBackend::Cpu), origin);

    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let block_writes = Arc::new(AtomicBool::new(false));
    let write_blocked = Arc::new(Notify::new());
    let release_write = Arc::new(Notify::new());
    let carrier = BlockingWriteCarrier {
        incoming: in_rx,
        outgoing: out_tx,
        block_writes: block_writes.clone(),
        write_blocked: write_blocked.clone(),
        release_write: release_write.clone(),
    };
    let conn = tokio::spawn(ipc::connection(
        core.service.clone(),
        carrier,
        Authentication::Peer(None),
        IO_BOUND,
    ));

    in_tx
        .send(Receive::Text(
            json!({
                "t": "hello",
                "protocol": {"versions": [1]},
                "client": {"name": "try-blocked-write", "version": "1"},
                "features": ["local_model_try"]
            })
            .to_string(),
        ))
        .unwrap();
    let welcome: Value = serde_json::from_str(
        &timeout(IO_BOUND, out_rx.recv())
            .await
            .expect("welcome timeout")
            .expect("welcome"),
    )
    .unwrap();
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == "local_model_try"),
        "owner must negotiate local_model_try: {welcome}"
    );

    let send_req = |id: u32, op: &str, args: Value| {
        in_tx
            .send(Receive::Text(
                json!({"t": "req", "id": id, "op": op, "args": args}).to_string(),
            ))
            .unwrap();
    };

    send_req(2, "local_models.try_targets", json!({}));
    let targets: Value = serde_json::from_str(
        &timeout(IO_BOUND, out_rx.recv())
            .await
            .expect("targets timeout")
            .expect("targets"),
    )
    .unwrap();
    assert_eq!(targets["ok"], true, "{targets}");
    let target_id = targets["result"]["targets"][0]["target_id"]
        .as_str()
        .unwrap()
        .to_owned();

    send_req(
        3,
        "local_models.try_start",
        json!({"target_id": target_id, "question": "Blocked write question"}),
    );
    let started: Value = serde_json::from_str(
        &timeout(IO_BOUND, out_rx.recv())
            .await
            .expect("start timeout")
            .expect("start"),
    )
    .unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let try_id = started["result"]["try_id"].as_str().unwrap().to_owned();

    let mut id = 4;
    let deadline = std::time::Instant::now() + POLL_BOUND;
    loop {
        send_req(
            id,
            "local_models.try_read",
            json!({"try_id": try_id, "after": 0}),
        );
        let reply: Value = serde_json::from_str(
            &timeout(IO_BOUND, out_rx.recv())
                .await
                .expect("read timeout")
                .expect("read"),
        )
        .unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        assert_eq!(reply["ok"], true, "{reply}");
        id += 1;
        if reply["result"]["delta"] == "Blocked write reply"
            && reply["result"]["state"] == "answering"
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for partial reply before blocked write; last reply: {reply}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(core.service.local_models.tries.has_any_stored_text());

    // Block the next outgoing frame so the IPC task suspends in carrier.send, then abort it.
    block_writes.store(true, Ordering::SeqCst);
    send_req(
        id,
        "local_models.try_read",
        json!({"try_id": try_id, "after": 0}),
    );
    timeout(IO_BOUND, write_blocked.notified())
        .await
        .expect("connection task did not block in carrier.send");

    conn.abort();
    let join = timeout(IO_BOUND, conn)
        .await
        .expect("aborted connection task did not finish within IO_BOUND");
    assert!(
        matches!(&join, Err(error) if error.is_cancelled()),
        "expected cancelled connection task, got {join:?}"
    );

    assert!(
        !core.service.local_models.tries.has_any_stored_text(),
        "aborted IPC connection must wipe try answer text immediately"
    );
    timeout(POLL_BOUND, server).await.unwrap().unwrap();

    let wipe_deadline = std::time::Instant::now() + POLL_BOUND;
    while core.service.local_models.tries.session_count() > 0 {
        assert!(
            std::time::Instant::now() < wipe_deadline,
            "aborted IPC connection's try session was not removed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
