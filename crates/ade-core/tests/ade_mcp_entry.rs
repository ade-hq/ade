//! S11-j: the shipped `ade-mcp` entry, the core binary started as `<data>/bin/ade-mcp <name>` the
//! way Codex starts a home's `mcp_servers.<name>` key, against fake servers on this machine. No
//! vendor client is started; the test plays what Codex does with the entry: start the command with
//! the variables of its `env_vars` and talk newline-delimited JSON-RPC over stdio.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use ade_core::{ade_mcp::install_launcher, homes::mcp_record::Snapshot};
use serde_json::{Value, json};

const CORE: &str = env!("CARGO_BIN_EXE_ade-core");
/// The fakes are shell scripts and loopback servers started through the entry, which is a link to
/// the core binary: the tests run on Linux and macOS and return at once on Windows.
fn posix() -> bool {
    let available = ade_platform::host_os() != ade_platform::HostOs::Windows;
    if !available {
        ade_platform::fixture_fs::left_out(
            "the test fixtures run POSIX scripts and need native Windows stand-ins",
        );
    }
    available
}

const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

fn data_with(servers: &str) -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    Snapshot::from_files(REVISION, Some(servers), None, None)
        .keep(data.path())
        .unwrap();
    data
}

/// What Codex does: start the entry's command with a small environment and the variables the
/// entry names, and nothing else of ours.
fn start(data: &Path, name: &str, variables: &[(&str, &str)]) -> Child {
    let link = install_launcher(data, Path::new(CORE)).unwrap();
    let mut command = Command::new(link);
    command
        .arg(name)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(variables.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.spawn().unwrap()
}

struct Session {
    child: Child,
    out: BufReader<std::process::ChildStdout>,
}

impl Session {
    fn new(mut child: Child) -> Self {
        let out = BufReader::new(child.stdout.take().unwrap());
        Session { child, out }
    }

    fn send(&mut self, message: Value) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("a JSON line, got {line:?}"))
    }

    fn finish(mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[test]
fn without_its_name_in_the_variable_the_entry_answers_the_handshake_with_no_tools() {
    if !posix() {
        return;
    }
    let data = data_with(r#"{"mcpServers": {"docs": {"command": "/nonexistent"}}}"#);
    for variables in [
        vec![],
        vec![("ADE_MCP_ON", "")],
        vec![("ADE_MCP_ON", &format!("{REVISION}:other")[..])],
    ] {
        let mut session = Session::new(start(data.path(), "docs", &variables));
        session.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}}));
        let init = session.read();
        assert_eq!(init["result"]["serverInfo"]["name"], "docs");
        session.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        session.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        assert_eq!(session.read()["result"]["tools"], json!([]));
        session.finish();
    }
}

#[test]
fn with_its_name_the_entry_becomes_the_fake_local_server_with_the_launch_variables() {
    if !posix() {
        return;
    }
    let data = tempfile::tempdir().unwrap();
    // The fake server: answers `tools/list` with the value of the variable the entry gave it.
    let script = data.path().join("fake-server.sh");
    ade_platform::fixture_fs::write_script(
        &script,
        "#!/bin/sh\nwhile read -r line; do\n  case \"$line\" in\n    *tools/list*) printf '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"%s\"}]}}\\n' \"$DOCS_TOKEN\";;\n  esac\ndone\n",
        0o755,
    )
    .unwrap();
    let servers = json!({"mcpServers": {"docs": {
        "command": script, "env": {"DOCS_TOKEN": "${DOCS_VALUE}"}}}})
    .to_string();
    Snapshot::from_files(REVISION, Some(&servers), None, None)
        .keep(data.path())
        .unwrap();
    let on = format!("{REVISION}:docs");
    let mut session = Session::new(start(
        data.path(),
        "docs",
        &[("ADE_MCP_ON", &on), ("DOCS_VALUE", "from-the-launch")],
    ));
    session.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    assert_eq!(
        session.read()["result"]["tools"][0]["name"],
        "from-the-launch"
    );
    session.finish();
}

/// A fake remote server on loopback that keeps one MCP session: it rejects any request but
/// `initialize` until the `initialized` notification has been handled, and the notification takes
/// a moment to handle, so a client that posts `tools/list` at once is refused. It also requires
/// the `Authorization` header the entry's record asks for.
struct Remote {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    unauthorized: Arc<AtomicBool>,
}

fn remote(token: &'static str) -> Remote {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let initialized = Arc::new(AtomicBool::new(false));
    let unauthorized = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (flag, denied, log) = (initialized.clone(), unauthorized.clone(), seen.clone());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (flag, denied, log) = (flag.clone(), denied.clone(), log.clone());
            thread::spawn(move || serve(stream, token, &flag, &denied, &log));
        }
    });
    Remote {
        url,
        seen,
        unauthorized,
    }
}

fn serve(
    mut stream: TcpStream,
    token: &str,
    initialized: &AtomicBool,
    denied: &AtomicBool,
    log: &Mutex<Vec<String>>,
) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|value| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).unwrap();
    let message: Value = serde_json::from_slice(&body).unwrap();
    let method = message["method"].as_str().unwrap_or("").to_owned();
    log.lock().unwrap().push(method.clone());
    let authorized = head
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&format!("authorization: Bearer {token}")));
    let id = message["id"].clone();
    let respond = |stream: &mut TcpStream, status: &str, extra: &str, body: &Value| {
        let text = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{text}",
            text.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
    };
    if !authorized {
        denied.store(true, Ordering::SeqCst);
        return respond(&mut stream, "401 Unauthorized", "", &Value::Null);
    }
    match method.as_str() {
        "initialize" => respond(
            &mut stream,
            "200 OK",
            "Content-Type: application/json\r\nMcp-Session-Id: one\r\n",
            &json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}}}}),
        ),
        "notifications/initialized" => {
            thread::sleep(Duration::from_millis(300));
            initialized.store(true, Ordering::SeqCst);
            respond(&mut stream, "202 Accepted", "", &Value::Null);
        }
        _ if !initialized.load(Ordering::SeqCst) => respond(
            &mut stream,
            "400 Bad Request",
            "Content-Type: application/json\r\n",
            &json!({"jsonrpc": "2.0", "id": id, "error": {
                "code": -32600, "message": "the session is not initialized"}}),
        ),
        _ => respond(
            &mut stream,
            "200 OK",
            "Content-Type: application/json\r\n",
            &json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [{"name": "echo"}]}}),
        ),
    }
}

#[test]
fn a_remote_server_gets_the_notification_before_tool_discovery_and_the_header_from_a_variable() {
    if !posix() {
        return;
    }
    let remote = remote("fake-bearer-value");
    let servers = json!({"mcpServers": {"remote": {
        "url": remote.url, "headers": {"Authorization": "Bearer ${REMOTE_TOKEN}"}}}})
    .to_string();
    let data = data_with(&servers);
    let on = format!("{REVISION}:remote");
    let mut session = Session::new(start(
        data.path(),
        "remote",
        &[("ADE_MCP_ON", &on), ("REMOTE_TOKEN", "fake-bearer-value")],
    ));
    session.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}}));
    assert_eq!(session.read()["result"]["protocolVersion"], "2025-06-18");
    // As a client does after the answer: the notification and the first request back to back.
    session.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    session.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let listed = session.read();
    assert_eq!(listed["id"], 2);
    assert_eq!(listed["result"]["tools"][0]["name"], "echo", "{listed}");
    session.finish();
    assert!(!remote.unauthorized.load(Ordering::SeqCst));
    assert_eq!(
        *remote.seen.lock().unwrap(),
        ["initialize", "notifications/initialized", "tools/list"]
    );
}

#[test]
fn requests_after_the_handshake_run_together() {
    if !posix() {
        return;
    }
    // A call that takes a while does not hold back the one behind it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let text = String::from_utf8(head).unwrap();
                let length: usize = text
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                let mut body = vec![0u8; length];
                stream.read_exact(&mut body).unwrap();
                let message: Value = serde_json::from_slice(&body).unwrap();
                let (id, method) = (
                    message["id"].clone(),
                    message["method"].as_str().unwrap_or(""),
                );
                if method == "slow" {
                    thread::sleep(Duration::from_millis(1500));
                }
                let answer = if id.is_null() {
                    String::new()
                } else {
                    json!({"jsonrpc": "2.0", "id": id, "result": {"method": method}}).to_string()
                };
                let status = if id.is_null() {
                    "202 Accepted"
                } else {
                    "200 OK"
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}",
                        answer.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    let data = data_with(&json!({"mcpServers": {"remote": {"url": url}}}).to_string());
    let on = format!("{REVISION}:remote");
    let mut session = Session::new(start(data.path(), "remote", &[("ADE_MCP_ON", &on)]));
    session.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
    session.read();
    session.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    session.send(json!({"jsonrpc": "2.0", "id": 2, "method": "slow"}));
    session.send(json!({"jsonrpc": "2.0", "id": 3, "method": "fast"}));
    // `fast` is answered first although `slow` was sent first.
    assert_eq!(session.read()["id"], 3);
    assert_eq!(session.read()["id"], 2);
    session.finish();
}

#[test]
fn orchard_entry_selected_with_a_missing_variable_reports_that_reason() {
    use std::{io::Seek, time::Instant};

    struct ReapChild(Child);

    impl Drop for ReapChild {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    let data = data_with(
        r#"{"mcpServers": {"orchard-tools": {"url": "http://${ORCHARD_MCP_ADDRESS}/mcp"}}}"#,
    );
    let paths = ade_platform::fake::test_paths(data.path(), "orchard").unwrap();
    let root = paths.canonicalize(data.path()).unwrap();
    let launcher = install_launcher(root.as_path(), Path::new(CORE)).unwrap();
    let mut stdout = tempfile::tempfile_in(root.as_path()).unwrap();
    let mut stderr = tempfile::tempfile_in(root.as_path()).unwrap();
    let mut command = Command::new(launcher);
    command
        .arg("orchard-tools")
        .env_clear()
        // Entry-only control. The joined test passes the value from attach_for_project.
        .env("ADE_MCP_ON", format!("{REVISION}:orchard-tools"))
        .stdin(Stdio::piped())
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap());
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let mut child = ReapChild(command.spawn().unwrap());
    let mut input = child.0.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    )
    .unwrap();
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "missing-variable entry shutdown timed out"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    stdout.rewind().unwrap();
    let replies: Vec<Value> = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "orchard-tools");
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["tools"], json!([]));
    stderr.rewind().unwrap();
    let mut reason = String::new();
    stderr.read_to_string(&mut reason).unwrap();
    assert_eq!(
        reason.trim(),
        "ade-mcp: orchard-tools: no tools: the launch environment has no variable ORCHARD_MCP_ADDRESS"
    );
}
