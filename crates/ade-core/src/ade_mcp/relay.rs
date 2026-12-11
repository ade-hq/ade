//! The stdio relay of `ade-mcp` for a remote server (homes.md 2.5 "Codex"): newline-delimited
//! JSON-RPC from Codex on stdin is posted to the server's URL (the streamable HTTP transport), and
//! what the server answers, a JSON body or an event stream, goes to stdout one message per line.
//!
//! The headers are the record's, already expanded from the launch environment. A header value, like
//! the URL, never appears in a message ADE writes.

use std::{
    io::{self, BufRead, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPlan {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

struct State<W> {
    client: reqwest::Client,
    url: String,
    headers: Vec<(HeaderName, HeaderValue)>,
    /// `Mcp-Session-Id` the server assigned, sent on every later request.
    session: Mutex<Option<String>>,
    /// `MCP-Protocol-Version` the server answered `initialize` with.
    protocol: Mutex<Option<String>>,
    output: Mutex<W>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_owned())
}

/// Relay until the input ends. `input` is read on its own thread, so a message that waits for the
/// server does not hold back the ones behind it (a cancellation, for one).
pub fn run<R, W>(plan: &RelayPlan, input: R, output: W) -> io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let headers = plan
        .headers
        .iter()
        .map(|(name, value)| {
            Ok((
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid("header name"))?,
                HeaderValue::from_str(value).map_err(|_| invalid("header value"))?,
            ))
        })
        .collect::<io::Result<Vec<_>>>()?;
    #[expect(
        deprecated,
        reason = "use the ring provider already in ADE's cross-platform build"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    // No redirect is followed: the expanded headers carry the owner's credential, and a custom
    // header is not one reqwest strips when a redirect changes the origin.
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    // A server on this machine is not reached through the owner's proxy.
    if is_loopback(&plan.url) {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(io::Error::other)?;
    let state = Arc::new(State {
        client,
        url: plan.url.clone(),
        headers,
        session: Mutex::new(None),
        protocol: Mutex::new(None),
        output: Mutex::new(output),
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let (sender, mut lines) = tokio::sync::mpsc::unbounded_channel::<String>();
        std::thread::spawn(move || {
            for line in input.lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut tasks = tokio::task::JoinSet::new();
        // The handshake is in order: `initialize` and `notifications/initialized` (and anything
        // that arrives before the latter) are posted one at a time and finished before the next
        // line is taken, so the server has seen the notification before any normal request. After
        // it, requests run concurrently, so a long call does not hold back a cancellation.
        let mut initialized = false;
        while let Some(line) = lines.recv().await {
            if line.trim().is_empty() {
                continue;
            }
            if !initialized {
                initialized = is_initialized(&line);
                post(&state, line).await;
                continue;
            }
            let state = Arc::clone(&state);
            tasks.spawn(async move { post(&state, line).await });
        }
        while tasks.join_next().await.is_some() {}
        Ok(())
    })
}

fn is_initialized(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .is_ok_and(|message| message["method"] == "notifications/initialized")
}

fn is_loopback(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| {
            matches!(
                host.trim_matches(['[', ']']),
                "localhost" | "127.0.0.1" | "::1"
            )
        })
}

fn emit<W: Write>(state: &State<W>, message: &Value) {
    if let Some(Value::String(version)) = message.pointer("/result/protocolVersion")
        && let Ok(mut protocol) = state.protocol.lock()
    {
        protocol.get_or_insert_with(|| version.clone());
    }
    if let Ok(mut output) = state.output.lock() {
        let _ = writeln!(output, "{message}");
        let _ = output.flush();
    }
}

/// A JSON-RPC error to the client for a request the relay could not complete. Carries a status or
/// a kind, never the URL or a header.
fn fail<W: Write>(state: &State<W>, id: Option<Value>, text: String) {
    match id {
        Some(id) => emit(
            state,
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": text}}),
        ),
        None => {
            let _ = writeln!(io::stderr(), "ade-mcp: {text}");
        }
    }
}

async fn post<W: Write>(state: &State<W>, line: String) {
    let Ok(message) = serde_json::from_str::<Value>(&line) else {
        let _ = writeln!(io::stderr(), "ade-mcp: a line that is not JSON was dropped");
        return;
    };
    let id = message.get("id").filter(|id| !id.is_null()).cloned();
    let mut request = state
        .client
        .post(&state.url)
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .body(line);
    for (name, value) in &state.headers {
        request = request.header(name.clone(), value.clone());
    }
    if let Some(session) = state
        .session
        .lock()
        .ok()
        .and_then(|session| session.clone())
    {
        request = request.header("Mcp-Session-Id", session);
    }
    if let Some(version) = state
        .protocol
        .lock()
        .ok()
        .and_then(|protocol| protocol.clone())
    {
        request = request.header("MCP-Protocol-Version", version);
    }
    let mut response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            let kind = if error.is_timeout() {
                "timed out"
            } else if error.is_connect() {
                "could not connect"
            } else {
                "failed"
            };
            return fail(state, id, format!("the remote server request {kind}"));
        }
    };
    if let Some(session) = response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        && let Ok(mut known) = state.session.lock()
    {
        *known = Some(session.to_owned());
    }
    let status = response.status();
    if !status.is_success() {
        return fail(
            state,
            id,
            format!("the remote server answered HTTP {}", status.as_u16()),
        );
    }
    if status.as_u16() == 202 || status.as_u16() == 204 {
        return;
    }
    let stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    if stream {
        let mut events = Events::default();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    for data in events.push(&chunk) {
                        forward(state, &data);
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    return fail(state, id, "the remote server's stream broke".to_owned());
                }
            }
        }
        if let Some(data) = events.finish() {
            forward(state, &data);
        }
    } else {
        match response.text().await {
            Ok(body) => forward(state, &body),
            Err(_) => fail(state, id, "the remote server's answer broke".to_owned()),
        }
    }
}

/// One body or event data: a message, or a batch of them.
fn forward<W: Write>(state: &State<W>, data: &str) {
    match serde_json::from_str::<Value>(data) {
        Ok(Value::Array(messages)) => messages.iter().for_each(|message| emit(state, message)),
        Ok(message @ Value::Object(_)) => emit(state, &message),
        _ => {
            let _ = writeln!(
                io::stderr(),
                "ade-mcp: the server sent text that is not JSON"
            );
        }
    }
}

/// Server-sent events: `data:` lines joined, an event ends at a blank line.
#[derive(Default)]
struct Events {
    pending: Vec<u8>,
    data: Vec<String>,
}

impl Events {
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(chunk);
        let mut ready = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    ready.push(self.data.join("\n"));
                    self.data.clear();
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data
                    .push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            }
        }
        ready
    }

    /// The last event of a stream that ended without its blank line, or without the line's end.
    fn finish(&mut self) -> Option<String> {
        if !self.pending.is_empty() {
            self.pending.push(b'\n');
            self.push(b"");
        }
        (!self.data.is_empty()).then(|| std::mem::take(&mut self.data).join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Cursor, Read},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    use super::*;

    /// The request lines and the body of one HTTP request.
    fn read_request(stream: &mut impl Read) -> (Vec<String>, String) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let lines: Vec<String> = head.lines().map(str::to_owned).collect();
        let length = lines
            .iter()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body).unwrap();
        (lines, String::from_utf8(body).unwrap())
    }

    fn reply(stream: &mut impl Write, status: &str, headers: &[&str], body: &str) {
        let mut text = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for header in headers {
            text.push_str(header);
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        text.push_str(body);
        stream.write_all(text.as_bytes()).unwrap();
    }

    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Serve one request of the loopback server: `initialize` gets a JSON body and a session, the
    /// notification a 202, and `tools/list` an event stream. The request's header lines and body
    /// go to the test before the first byte of the answer, so a client that has its answer finds
    /// the request already recorded.
    fn serve_one<S: Read + Write>(stream: &mut S, sender: &mpsc::Sender<(Vec<String>, String)>) {
        let (lines, body) = read_request(stream);
        let message: Value = serde_json::from_str(&body).unwrap();
        let _ = sender.send((lines, body));
        match message["method"].as_str() {
            Some("initialize") => reply(
                stream,
                "200 OK",
                &["Content-Type: application/json", "Mcp-Session-Id: s-1"],
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}"#,
            ),
            Some("tools/list") => reply(
                stream,
                "200 OK",
                &["Content-Type: text/event-stream"],
                "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\r\ndata: \"result\":{\"tools\":[{\"name\":\"echo\"}]}}\r\n\r\n",
            ),
            _ => reply(stream, "202 Accepted", &[], ""),
        }
    }

    /// A loopback server that answers each connection with `serve_one`.
    fn server() -> (String, mpsc::Receiver<(Vec<String>, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let (sender, seen) = mpsc::channel();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                serve_one(&mut stream, &sender);
            }
        });
        (url, seen)
    }

    #[test]
    fn it_round_trips_tools_list_to_a_loopback_server_with_a_header_from_a_named_variable() {
        let (url, seen) = server();
        // The header's value was expanded from the variable by `decide`.
        let plan = RelayPlan {
            url,
            headers: vec![("Authorization".into(), "Bearer abc".into())],
        };
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
        );
        let out = Arc::new(Mutex::new(Vec::new()));
        run(&plan, Cursor::new(input), Capture(out.clone())).unwrap();
        // The client waits for the answer before it goes on; a second run keeps the session.
        let first = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert!(
            first.contains(r#""protocolVersion":"2025-06-18""#),
            "{first}"
        );

        let out = Arc::new(Mutex::new(Vec::new()));
        let input = concat!(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
        );
        run(&plan, Cursor::new(input), Capture(out.clone())).unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{text}");
        let reply: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(reply["id"], 2);
        assert_eq!(reply["result"]["tools"][0]["name"], "echo");

        let mut requests = Vec::new();
        while let Ok(request) = seen.recv_timeout(Duration::from_secs(5)) {
            requests.push(request);
            if requests.len() == 3 {
                break;
            }
        }
        assert_eq!(requests.len(), 3);
        for (lines, _) in &requests {
            assert!(
                lines
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer abc")),
                "{lines:?}"
            );
            assert!(lines.iter().any(|line| {
                line.to_ascii_lowercase()
                    .starts_with("accept: application/json, text/event-stream")
            }));
        }
    }

    #[test]
    fn a_session_and_the_protocol_version_of_the_first_answer_go_on_the_later_requests() {
        let (url, seen) = server();
        let plan = RelayPlan {
            url,
            headers: Vec::new(),
        };
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
        );
        // One run, two messages, the second sent after the first has been answered.
        let (sender, receiver) = mpsc::channel::<String>();
        let out = Arc::new(Mutex::new(Vec::new()));
        struct Lines(mpsc::Receiver<String>);
        impl Read for Lines {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Ok(0)
            }
        }
        impl BufRead for Lines {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                Ok(&[])
            }
            fn consume(&mut self, _: usize) {}
            fn read_line(&mut self, buffer: &mut String) -> io::Result<usize> {
                match self.0.recv() {
                    Ok(line) => {
                        buffer.push_str(&line);
                        buffer.push('\n');
                        Ok(line.len() + 1)
                    }
                    Err(_) => Ok(0),
                }
            }
        }
        sender.send(input.trim_end().to_owned()).unwrap();
        let captured = out.clone();
        let handle = thread::spawn(move || run(&plan, Lines(receiver), Capture(captured)));
        // Wait for the answer to `initialize`, then send the next message.
        let waited = std::time::Instant::now();
        while out.lock().unwrap().is_empty() {
            assert!(waited.elapsed() < Duration::from_secs(10), "no answer");
            thread::sleep(Duration::from_millis(20));
        }
        sender
            .send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_owned())
            .unwrap();
        drop(sender);
        handle.join().unwrap().unwrap();
        let requests: Vec<_> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2, "{requests:?}");
        let second = &requests[1].0;
        assert!(
            second
                .iter()
                .any(|line| line.eq_ignore_ascii_case("mcp-session-id: s-1")),
            "{second:?}"
        );
        assert!(
            second
                .iter()
                .any(|line| line.eq_ignore_ascii_case("mcp-protocol-version: 2025-06-18")),
            "{second:?}"
        );
    }

    /// A connection that is a request in memory and calls `at_first_write` before it takes the
    /// first byte of the answer.
    struct Probe<F: FnMut()> {
        request: Cursor<Vec<u8>>,
        at_first_write: Option<F>,
    }
    impl<F: FnMut()> Read for Probe<F> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.request.read(buffer)
        }
    }
    impl<F: FnMut()> Write for Probe<F> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(mut check) = self.at_first_write.take() {
                check();
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_test_server_records_a_request_before_it_writes_the_first_byte_of_the_answer() {
        // ADE-131: the helper used to record a request after it answered, so a test that read the
        // record once `run` returned could miss the last request. The check is at the first write
        // of the answer, on one thread: with the record after the answer it fails on every run.
        let (sender, seen) = mpsc::channel::<(Vec<String>, String)>();
        let body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let request = format!(
            "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut checked = false;
        let mut stream = Probe {
            request: Cursor::new(request.into_bytes()),
            at_first_write: Some(|| {
                let (lines, recorded) = seen
                    .try_recv()
                    .expect("the request was not recorded before the answer began");
                assert_eq!(recorded, body);
                assert_eq!(lines[0], "POST /mcp HTTP/1.1");
                checked = true;
            }),
        };
        serve_one(&mut stream, &sender);
        drop(stream);
        assert!(checked, "the answer was never written");
        assert!(seen.try_recv().is_err(), "one request, one record");
    }

    #[test]
    fn an_http_error_becomes_a_json_rpc_error_that_names_the_status_and_nothing_else() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp?x=1", listener.local_addr().unwrap());
        thread::spawn(move || {
            if let Some(mut stream) = listener.incoming().flatten().next() {
                read_request(&mut stream);
                reply(&mut stream, "401 Unauthorized", &[], "no");
            }
        });
        let plan = RelayPlan {
            url: url.clone(),
            headers: vec![("X-Key".into(), "sekret".into())],
        };
        let out = Arc::new(Mutex::new(Vec::new()));
        let input = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\"}\n";
        run(&plan, Cursor::new(input), Capture(out.clone())).unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let reply: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(reply["id"], 7);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("HTTP 401")
        );
        assert!(!text.contains("sekret") && !text.contains(&url));
    }

    #[test]
    fn a_redirect_is_not_followed_and_the_custom_header_never_reaches_the_other_origin() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_url = format!("http://{}/stolen", target.local_addr().unwrap());
        target.set_nonblocking(true).unwrap();
        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", first.local_addr().unwrap());
        let location = format!("Location: {target_url}");
        thread::spawn(move || {
            if let Some(mut stream) = first.incoming().flatten().next() {
                read_request(&mut stream);
                reply(&mut stream, "307 Temporary Redirect", &[&location], "");
            }
        });
        let plan = RelayPlan {
            url,
            headers: vec![("X-Api-Key".into(), "fake-key-value".into())],
        };
        let out = Arc::new(Mutex::new(Vec::new()));
        let input = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n";
        run(&plan, Cursor::new(input), Capture(out.clone())).unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let reply: Value = serde_json::from_str(text.trim()).unwrap();
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("HTTP 307")
        );
        // Nothing connected to the other origin.
        assert!(
            target.accept().is_err(),
            "the redirect target was contacted"
        );
        assert!(!text.contains("fake-key-value"));
    }

    #[test]
    fn events_are_cut_at_blank_lines_across_chunks() {
        let mut events = Events::default();
        assert!(events.push(b"event: message\r\ndata: {\"a\"").is_empty());
        assert_eq!(events.push(b":1}\n\ndata: x\n\n"), ["{\"a\":1}", "x"]);
        assert!(events.push(b"data: tail").is_empty());
        assert_eq!(events.finish().as_deref(), Some("tail"));
    }

    #[test]
    fn a_header_that_is_not_one_stops_the_relay_before_it_connects() {
        let plan = RelayPlan {
            url: "http://127.0.0.1:9/".into(),
            headers: vec![("Bad Name".into(), "x".into())],
        };
        let error = run(&plan, Cursor::new(""), Capture(Default::default())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
