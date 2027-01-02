//! Loopback Chat Completions stand-in for the isolated Qwen Code attachment cases.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

pub const CHAT: &str = "/v1/chat/completions";
pub const ANSWER: &str = "The attachment stand-in is ready.";
const BODY_LIMIT: usize = 4 * 1024 * 1024;

pub struct Request {
    pub received_at: Instant,
    pub path: String,
    pub body: Value,
}

type Observe = dyn Fn(Request) -> Option<Value> + Send + Sync;

/// The observer records what Qwen sent and may ask for one tool call. It never reads a fixture.
pub fn start(
    model: &'static str,
    observe: impl Fn(Request) -> Option<Value> + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let observe: Arc<Observe> = Arc::new(observe);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let observe = Arc::clone(&observe);
            thread::spawn(move || {
                if let Err(error) = serve(stream.unwrap(), model, &*observe) {
                    eprintln!("Qwen stand-in connection: {error}");
                }
            });
        }
    });
    format!("http://{address}/v1")
}

fn serve(mut stream: TcpStream, model: &str, observe: &Observe) -> io::Result<()> {
    let timeout = Some(Duration::from_secs(10));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut http = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    if http.read_line(&mut first)? == 0 {
        return Ok(());
    }
    let received_at = Instant::now();
    let mut request_line = first.split_whitespace();
    let method = request_line.next().unwrap_or_default();
    let target = request_line.next().unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if http.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid content length")
            })?;
        }
    }
    if length > BODY_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request too large",
        ));
    }
    let mut raw = vec![0; length];
    http.read_exact(&mut raw)?;
    let body = serde_json::from_slice::<Value>(&raw)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()));
    let streaming = body["stream"] == true;
    let chat = method == "POST" && path == CHAT;
    let tool = observe(Request {
        received_at,
        path: path.to_owned(),
        body,
    });
    if !chat {
        return stream.write_all(
            b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
    }

    let (mut message, finish) = match tool {
        Some(call) => (
            json!({"role": "assistant", "content": null, "tool_calls": [call]}),
            "tool_calls",
        ),
        None => (json!({"role": "assistant", "content": ANSWER}), "stop"),
    };
    let usage = json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
    let packet = |object: &str, choices: Value, usage: &Value| {
        json!({"id": "qwen-attachment-stand-in", "object": object, "model": model,
            "created": 1, "choices": choices, "usage": usage})
    };
    let (kind, response) = if streaming {
        let object = "chat.completion.chunk";
        let chunk = packet(
            object,
            json!([{"index": 0, "delta": message, "finish_reason": finish}]),
            &Value::Null,
        );
        let used = packet(object, json!([]), &usage);
        (
            "text/event-stream",
            format!("data: {chunk}\n\ndata: {used}\n\ndata: [DONE]\n\n"),
        )
    } else {
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                call.as_object_mut().unwrap().remove("index");
            }
        }
        let choices = json!([{"index": 0, "message": message, "finish_reason": finish}]);
        (
            "application/json",
            packet("chat.completion", choices, &usage).to_string(),
        )
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
        response.len()
    )
}
