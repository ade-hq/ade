//! A one-model OpenAI Chat Completions stand-in for the isolated attachment carrier.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const CHAT: &str = "POST /v1/chat/completions";
const IO_BOUND: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 4 * 1024 * 1024;

pub struct Provider {
    addr: SocketAddr,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Provider {
    pub fn start(observe: impl Fn(Instant, &Value) -> Option<Value> + Send + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let worker = thread::spawn(move || {
            for connection in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(error) = connection.and_then(|stream| serve(stream, &observe)) {
                    eprintln!("Loopback Chat Completions stand-in: {error}");
                }
            }
        });
        Self {
            addr,
            stopping,
            worker: Some(worker),
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect_timeout(&self.addr, IO_BOUND);
        let _ = self.worker.take().unwrap().join();
    }
}

fn serve(
    mut stream: TcpStream,
    observe: &impl Fn(Instant, &Value) -> Option<Value>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_BOUND))?;
    stream.set_write_timeout(Some(IO_BOUND))?;
    let mut input = BufReader::new(&mut stream);
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let at = Instant::now();
    let mut words = line.split_ascii_whitespace();
    let request = format!(
        "{} {}",
        words.next().unwrap_or(""),
        words.next().unwrap_or("")
    );
    if request != CHAT {
        eprintln!("Unexpected loopback request: {request}");
        return write_response(&mut stream, "404 Not Found", "application/json", "{}");
    }
    let mut size = None;
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "HTTP headers"));
        }
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                size = value.trim().parse::<usize>().ok();
            }
            if key.eq_ignore_ascii_case("authorization") || key.eq_ignore_ascii_case("x-api-key") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected provider authorization header",
                ));
            }
        }
    }
    let size = size
        .filter(|size| *size <= MAX_BODY)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid Content-Length"))?;
    let mut body = vec![0; size];
    input.read_exact(&mut body)?;
    let body: Value = serde_json::from_slice(&body)?;
    let tool = observe(at, &body);
    let title = body["messages"][0]
        .as_object()
        .and_then(|message| message.get("content"))
        .is_some_and(|content| content.to_string().contains("You name conversations"));
    let answer = if title { "Attachment proof" } else { "ok" };
    let model = body["model"].as_str().unwrap_or("proof");
    let finish = if tool.is_some() { "tool_calls" } else { "stop" };
    let usage = json!({"prompt_tokens": 20, "completion_tokens": 5, "total_tokens": 25});

    if body["stream"] == true {
        let delta = match tool {
            Some(mut call) => {
                call["index"] = json!(0);
                json!({"role": "assistant", "tool_calls": [call]})
            }
            None => json!({"role": "assistant", "content": answer}),
        };
        let chunk = |choices: Value, usage: Value| {
            json!({
                "id": "chatcmpl-ade1206", "object": "chat.completion.chunk", "created": 1,
                "model": model, "choices": choices, "usage": usage,
            })
        };
        let first = chunk(
            json!([{"index": 0, "delta": delta, "finish_reason": null}]),
            Value::Null,
        );
        let end = chunk(
            json!([{"index": 0, "delta": {}, "finish_reason": finish}]),
            Value::Null,
        );
        let counts = chunk(json!([]), usage);
        let sse = format!("data: {first}\n\ndata: {end}\n\ndata: {counts}\n\ndata: [DONE]\n\n");
        write_response(&mut stream, "200 OK", "text/event-stream", &sse)
    } else {
        let message = match tool {
            Some(call) => json!({"role": "assistant", "content": null, "tool_calls": [call]}),
            None => json!({"role": "assistant", "content": answer}),
        };
        let reply = json!({
            "id": "chatcmpl-ade1206", "object": "chat.completion", "created": 1,
            "model": model, "usage": usage,
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
        });
        write_response(
            &mut stream,
            "200 OK",
            "application/json",
            &reply.to_string(),
        )
    }
}

fn write_response(stream: &mut TcpStream, status: &str, kind: &str, body: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
