use std::{
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_core::supervisor::{Options, StartError, run};
use ade_platform::{CoreLifetime, IpcStream, Platform};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};

const IO_BOUND: Duration = Duration::from_secs(5);

pub fn hello() -> Value {
    json!({
        "t": "hello",
        "protocol": {"versions": [1]},
        "client": {"name": "service-test", "version": "1"},
        "features": []
    })
}

pub struct Core {
    pub client: Platform,
    pub runtime: Runtime,
    task: Option<JoinHandle<Result<(), StartError>>>,
}

impl Core {
    pub fn start(platform: Platform, client: Platform) -> Self {
        Self::start_with(platform, client, |platform| {
            run(platform, Options::default())
        })
    }

    pub fn start_with(
        platform: Platform,
        client: Platform,
        run: impl FnOnce(Platform) -> Result<(), StartError> + Send + 'static,
    ) -> Self {
        let task = thread::Builder::new()
            .name("service-test-core".into())
            .spawn(move || run(platform))
            .unwrap();
        Self {
            client,
            runtime: Builder::new_current_thread().enable_all().build().unwrap(),
            task: Some(task),
        }
    }

    pub fn connect(&self) -> Box<dyn IpcStream> {
        self.runtime
            .block_on(self.client.ipc.connect(IO_BOUND))
            .expect("platform IPC connected")
            .stream
    }

    pub fn write(&self, stream: &mut dyn IpcStream, message: &Value) {
        self.runtime
            .block_on(timeout_on(IO_BOUND, write_frame(stream, message)));
    }

    pub fn read(&self, stream: &mut dyn IpcStream) -> Value {
        self.read_with_timeout(stream, IO_BOUND)
    }

    pub fn read_with_timeout(&self, stream: &mut dyn IpcStream, bound: Duration) -> Value {
        serde_json::from_slice(&self.read_bytes(stream, bound)).unwrap()
    }

    pub fn read_bytes(&self, stream: &mut dyn IpcStream, bound: Duration) -> Vec<u8> {
        self.runtime.block_on(timeout_on(bound, read_frame(stream)))
    }

    pub fn greet(&self, stream: &mut dyn IpcStream) -> Value {
        self.write(stream, &hello());
        let frame = self.read(stream);
        assert_eq!(frame["t"], "welcome", "{frame}");
        frame
    }

    pub fn request(&self, stream: &mut dyn IpcStream, id: u32, op: &str, args: Value) -> Value {
        self.write(
            stream,
            &json!({"t": "req", "id": id, "op": op, "args": args}),
        );
        let response = self.read(stream);
        assert_eq!(response["id"], id, "{response}");
        response
    }

    pub fn wait_initialized(&self, stream: &mut dyn IpcStream) -> Value {
        let deadline = std::time::Instant::now() + IO_BOUND;
        loop {
            let response = self.request(stream, 1, "core.status", json!({}));
            match response["result"]["core"]["state"].as_str() {
                Some("ready" | "degraded") => return response,
                Some("starting") if std::time::Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10))
                }
                _ => panic!("service did not finish initialization: {response}"),
            }
        }
    }

    pub fn stop(&mut self, stream: &mut dyn IpcStream) -> Value {
        let lifetime = self.client.lifetime.clone();
        let stopping = thread::spawn(move || request_stop(lifetime));
        let bye = self.read(stream);
        let end = stopping.join().unwrap();
        assert!(end, "platform completed the stop");
        self.task.take().unwrap().join().unwrap().unwrap();
        bye
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished() {
                let _ = request_stop(self.client.lifetime.clone());
            }
            if task.is_finished() {
                let _ = task.join();
            }
        }
    }
}

fn request_stop(lifetime: Arc<dyn CoreLifetime>) -> bool {
    lifetime.stop(IO_BOUND).is_ok()
}

async fn timeout_on<T>(bound: Duration, operation: impl Future<Output = std::io::Result<T>>) -> T {
    timeout(bound, operation)
        .await
        .expect("bounded local I/O")
        .expect("local I/O")
}

async fn write_frame(stream: &mut dyn IpcStream, message: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(message).unwrap();
    stream
        .write_u32((body.len() + 1).try_into().unwrap())
        .await?;
    stream.write_u8(0).await?;
    stream.write_all(&body).await
}

async fn read_frame(stream: &mut dyn IpcStream) -> std::io::Result<Vec<u8>> {
    let length = stream.read_u32().await?;
    assert!((1..=4_194_305).contains(&length));
    assert_eq!(stream.read_u8().await?, 0);
    let mut body = vec![0; length as usize - 1];
    stream.read_exact(&mut body).await?;
    Ok(body)
}
