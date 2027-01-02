use std::{
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_platform::{
    IpcStream, Platform,
    fake::{FakeConfig, platform},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};
use uuid::Uuid;

use crate::{
    ipc::{self, Authentication, Carrier, Fault, Receive},
    supervisor::{Options, Service, StartError, run_service},
    wire::RequestDecoder,
};

const IO_BOUND: Duration = Duration::from_secs(5);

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

struct TestCore {
    _root: tempfile::TempDir,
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
            _root: root,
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

#[tokio::test]
async fn ade_789_owner_negotiates_local_model_try_and_lists_targets() {
    let core = TestCore::start();
    let mut owner = core.connect_owner().await;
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
    core.wait_ready(&mut *owner).await;
    let targets = request_stream(&mut *owner, 2, "local_models.try_targets", json!({})).await;
    assert_eq!(targets["ok"], true, "{targets}");
    assert!(targets["result"]["targets"].is_array(), "{targets}");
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
