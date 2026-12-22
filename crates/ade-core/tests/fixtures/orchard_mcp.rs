//! Synthetic ORCH-7 peers. The fake client reads the launch home, and the loopback server
//! records requests independently of the client's responses.

use std::{
    env,
    io::{self, BufRead, BufReader, Read, Seek, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use ade_platform::LaunchSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const SERVER: &str = "orchard-tools";
pub const ADDRESS_VAR: &str = "ORCHARD_MCP_ADDRESS";
pub const TOOL: &str = "echo_marker";
pub const MARKER: &str = "pear-7";
pub const CASE: &str = "orch-7-a";
pub const PROTOCOL: &str = "2025-06-18";
const CLIENT_MODE: &str = "ORCHARD_FAKE_CLIENT";
const OUTPUT: &str = "ORCH-7 observation ";
const IO_LIMIT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub fn configured_entry(home: &Path) -> Option<toml::Value> {
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    let config: toml::Table = config.parse().unwrap();
    config.get("mcp_servers")?.get(SERVER).cloned()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Observation {
    pub tools: Value,
    pub result: Option<Value>,
    pub stderr: String,
}

pub fn run_client(spec: &LaunchSpec) -> Observation {
    launch_client(spec, "1")
}

pub fn run_observed_client(spec: &LaunchSpec, arguments: Option<&Value>) -> Observation {
    launch_client(spec, &serde_json::to_string(&arguments).unwrap())
}

fn launch_client(spec: &LaunchSpec, mode: &str) -> Observation {
    let stdout = tempfile::tempfile_in(&spec.cwd).unwrap();
    let mut read_stdout = stdout.try_clone().unwrap();
    let mut command = Command::new(&spec.program);
    command
        .current_dir(&spec.cwd)
        // These arguments select the synthetic client in the Rust test harness.
        .args(["--ignored", "--exact", "orchard_fake_client", "--nocapture"])
        .env_clear()
        .envs(spec.env.iter())
        .env(CLIENT_MODE, mode)
        .stdin(Stdio::null())
        .stdout(stdout);
    if let Some(root) = env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let mut child = Process(
        command
            .spawn()
            .expect("spawn mcp_catalogue as the ORCH-7 fake client"),
    );
    let status = child.finish(Duration::from_secs(60));
    let mut output = String::new();
    read_stdout.rewind().unwrap();
    read_stdout.read_to_string(&mut output).unwrap();
    assert!(
        status.success(),
        "ORCH-7 fake client exited {status}: {output}"
    );
    let observation = output
        .lines()
        .find_map(|line| line.split_once(OUTPUT).map(|(_, value)| value))
        .expect("fake client exited without a complete ORCH-7 observation");
    serde_json::from_str(observation).unwrap()
}

pub fn fake_client() {
    let Some(mode) = env::var_os(CLIENT_MODE) else {
        return;
    };
    let home = env::var_os("CODEX_HOME").expect("launch supplies CODEX_HOME");
    let entry = configured_entry(Path::new(&home)).expect("a generated MCP entry in CODEX_HOME");
    // The launch cwd is the disposable root established by run_client.
    let mut stderr = tempfile::tempfile_in(env::current_dir().unwrap()).unwrap();
    let mut command = Command::new(entry["command"].as_str().unwrap());
    command
        .args(
            entry["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap()),
        )
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr.try_clone().unwrap());
    if let Some(root) = env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    for name in entry["env_vars"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }

    let mut child = Process(command.spawn().expect("spawn the configured ade-mcp entry"));
    let stdout = child.0.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if send.send(line).is_err() {
                return;
            }
        }
    });
    let mut stdin = child.0.stdin.take().unwrap();
    let mut send = |message: Value| {
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    };
    let response = |id: u32| -> Value {
        let line = receive
            .recv_timeout(IO_LIMIT)
            .expect("missing MCP response (EOF or timeout)")
            .unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], id);
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    };

    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": PROTOCOL, "capabilities": {},
            "clientInfo": {"name": "orchard-fake-client", "version": "1"}
        }}),
    );
    let initialized = response(1);
    assert_eq!(initialized["protocolVersion"], PROTOCOL);
    assert_eq!(initialized["serverInfo"]["name"], SERVER);
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let tools = response(2)["tools"].clone();
    let result = tools
        .as_array()
        .expect("a tools list")
        .iter()
        .any(|tool| tool["name"] == TOOL)
        .then(|| {
            let request = if mode == "1" {
                call()
            } else {
                let arguments: Option<Value> =
                    serde_json::from_str(mode.to_str().unwrap()).unwrap();
                tool_call(arguments.expect("tool exposed without observed arguments"))
            };
            send(request);
            response(3)
        });

    drop(stdin);
    assert!(
        child.finish(IO_LIMIT).success(),
        "ade-mcp failed at shutdown"
    );
    assert!(
        matches!(
            receive.recv_timeout(IO_LIMIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ),
        "ade-mcp stdout must end without further messages"
    );
    reader.join().unwrap();
    stderr.rewind().unwrap();
    let mut diagnostics = String::new();
    stderr.read_to_string(&mut diagnostics).unwrap();
    let observation = Observation {
        tools,
        result,
        stderr: diagnostics,
    };
    println!("{OUTPUT}{}", serde_json::to_string(&observation).unwrap());
}

pub fn call() -> Value {
    tool_call(json!({"marker": MARKER, "case": CASE}))
}

fn tool_call(arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": TOOL, "arguments": arguments}})
}

struct Process(Child);

impl Process {
    fn finish(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "ORCH-7 process shutdown timed out"
            );
            thread::sleep(POLL_INTERVAL);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub struct OrchardServer(TcpListener);

impl OrchardServer {
    pub fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    pub fn address(&self) -> std::net::SocketAddr {
        self.0.local_addr().unwrap()
    }

    /// Stop only after the client reports its entry exited and stdout reached EOF. Drain pending
    /// connections before returning. A failed accept, failed read or panicked observer fails the
    /// test rather than yielding an empty observation.
    pub fn observe(&self, run: impl FnOnce() -> Observation) -> (Observation, Vec<Value>) {
        thread::scope(|scope| {
            let (stop, running) = mpsc::channel::<()>();
            let listener = &self.0;
            let observer = scope.spawn(move || {
                let mut requests = Vec::new();
                loop {
                    let finished = running.try_recv() == Err(mpsc::TryRecvError::Disconnected);
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &mut requests),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            if finished {
                                return requests;
                            }
                            thread::sleep(POLL_INTERVAL);
                        }
                        Err(error) => panic!("ORCH-7 server accept failed: {error}"),
                    }
                }
            });
            let observation = run();
            drop(stop);
            (observation, observer.join().unwrap())
        })
    }
}

fn serve(mut stream: TcpStream, requests: &mut Vec<Value>) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(IO_LIMIT)).unwrap();
    stream.set_write_timeout(Some(IO_LIMIT)).unwrap();
    let mut input = BufReader::new(&mut stream);
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), "POST /mcp HTTP/1.1");
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(
            input.read_line(&mut line).unwrap(),
            0,
            "truncated HTTP headers"
        );
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.expect("MCP request has a content length")];
    input.read_exact(&mut body).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    requests.push(request.clone());

    let result = match request["method"].as_str().unwrap() {
        "initialize" => json!({"protocolVersion": PROTOCOL, "serverInfo": {
            "name": SERVER, "version": "1"
        }, "capabilities": {"tools": {}}}),
        "notifications/initialized" => {
            stream
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .unwrap();
            return;
        }
        "tools/list" => json!({"tools": [{"name": TOOL, "inputSchema": {"type": "object"}}]}),
        "tools/call" => json!({
            "content": [{"type": "text", "text": request["params"]["arguments"]["marker"]}],
            "structuredContent": request["params"]["arguments"],
        }),
        method => panic!("unexpected MCP request {method}"),
    };
    let body = json!({"jsonrpc": "2.0", "id": request["id"], "result": result}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}
