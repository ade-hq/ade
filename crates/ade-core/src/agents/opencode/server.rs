//! Process lease and scoped HTTP access for the pinned OpenCode server.

use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use ade_platform::{LaunchSpec, PipedStdio, Platform, ProcessTree, Signal};
use reqwest::{Client, Method, RequestBuilder, Response, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{PASSWORD, model_selection, pinned, valid_id};
use crate::agents::claude::LaunchPlan;

const READY_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const QUOTA_TIMEOUT: Duration = Duration::from_secs(18);
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_READY: u64 = 4096;

pub(crate) struct Lease {
    stdin: Option<Box<dyn Write + Send>>,
    tree: Box<dyn ProcessTree>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // The pinned server interprets EOF as the end of its lease.
        drop(self.stdin.take());
        let _ = self.tree.wait(Duration::from_millis(350));
        let _ = self.tree.stop(Signal::Terminate, Duration::ZERO);
    }
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    url: Url,
    password: String,
    http: Client,
    cwd: PathBuf,
    scoped_tmp: Option<PathBuf>,
}

pub(crate) struct Attached {
    pub lease: Lease,
    pub endpoint: Endpoint,
    pub session: String,
    /// The client answers permission requests itself (`--auto`).
    pub auto: bool,
}

#[derive(Deserialize)]
struct Ready {
    url: String,
}

#[derive(Deserialize)]
struct Location {
    directory: PathBuf,
}

#[derive(Deserialize)]
struct SessionData {
    id: String,
    location: Location,
    #[serde(rename = "parentID")]
    parent_id: Option<String>,
    #[serde(default)]
    time: SessionTime,
}

#[derive(Default, Deserialize)]
struct SessionTime {
    archived: Option<i64>,
}

#[derive(Deserialize)]
struct SessionResponse {
    data: SessionData,
}

fn unavailable() -> io::Error {
    io::Error::other("OpenCode 2 private server did not respond with the expected protocol")
}

fn loopback_url(raw: &str) -> io::Result<Url> {
    let url = Url::parse(raw).map_err(|_| unavailable())?;
    if url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some_and(|port| port > 0)
        && url.path() == "/"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
    {
        Ok(url)
    } else {
        Err(unavailable())
    }
}

fn start(platform: &Platform, spec: &LaunchSpec) -> io::Result<(Lease, Endpoint)> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    let password = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes);
    let mut server = spec.clone();
    server.tag.push_str(":opencode-server");
    server.args = ["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"]
        .into_iter()
        .map(Into::into)
        .collect();
    server.env.set(PASSWORD, &password);
    let mut child = platform
        .processes
        .spawn_piped(
            &server,
            PipedStdio {
                stdin: true,
                stdout: true,
                stderr: false,
            },
        )
        .map_err(|_| unavailable())?;
    let lease = Lease {
        stdin: child.stdin.take(),
        tree: child.tree,
    };
    if lease.stdin.is_none() {
        return Err(unavailable());
    }
    let stdout = child.stdout.take().ok_or_else(unavailable)?;
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("opencode-server-stdout".into())
        .spawn(move || {
            let mut input = BufReader::new(stdout);
            let mut line = Vec::new();
            let ready = input
                .by_ref()
                .take(MAX_READY)
                .read_until(b'\n', &mut line)
                .ok()
                .filter(|_| line.ends_with(b"\n"))
                .and_then(|_| serde_json::from_slice::<Ready>(&line).ok());
            let _ = send.send(ready);
            // Drain output without letting vendor diagnostic text reach ADE's logs.
            let _ = io::copy(&mut input, &mut io::sink());
        })?;
    let ready = receive
        .recv_timeout(READY_TIMEOUT)
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
    let url = loopback_url(&ready.url)?;
    let http = local_client()?;
    let cwd = spec.cwd.canonicalize()?;
    let scoped_tmp = spec
        .env
        .get(OsStr::new("TMPDIR"))
        .map(PathBuf::from)
        .ok_or_else(unavailable)?
        .canonicalize()?;
    Ok((
        lease,
        Endpoint {
            url,
            password,
            http,
            cwd,
            scoped_tmp: Some(scoped_tmp),
        },
    ))
}

fn local_client() -> io::Result<Client> {
    #[allow(
        deprecated,
        reason = "reqwest initializes TLS even for loopback HTTP and ADE ships the ring provider"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .local_address(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST))
        .connect_timeout(REQUEST_TIMEOUT)
        .read_timeout(QUOTA_TIMEOUT)
        .build()
        .map_err(|_| unavailable())
}

pub(crate) fn attach(
    platform: &Platform,
    spec: &mut LaunchSpec,
    plan: &LaunchPlan,
) -> io::Result<Attached> {
    let version = plan
        .generation
        .client_version
        .as_deref()
        .filter(|version| pinned(version))
        .ok_or_else(unavailable)?;
    let resume = plan.generation.binding.session.id.as_deref();
    let model = model_selection(
        plan.generation.binding.model.as_deref(),
        plan.generation.binding.effort.as_deref(),
    )?;
    let (lease, endpoint) = start(platform, spec)?;
    let pid = lease.tree.identity().pid;
    // Start runs on a core blocking worker. The short-lived runtime also lets
    // the fixture use this path without an application runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let session = runtime.block_on(endpoint.select_session(version, pid, resume, model))?;
    spec.args.extend([
        "--server".into(),
        endpoint.url.as_str().into(),
        "--session".into(),
        session.as_str().into(),
    ]);
    spec.env.set(PASSWORD, &endpoint.password);
    Ok(Attached {
        lease,
        endpoint,
        session,
        auto: spec.args.iter().any(|arg| arg == "--auto"),
    })
}

impl Endpoint {
    #[cfg(test)]
    pub(super) fn fixture(url: &str, cwd: PathBuf) -> Self {
        Self {
            url: loopback_url(url).unwrap(),
            password: "fixture".into(),
            http: local_client().unwrap(),
            cwd,
            scoped_tmp: None,
        }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.request_with_query(method, path, &[])
    }

    fn request_with_query(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> RequestBuilder {
        let mut url = self.url.clone();
        url.set_path(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        self.http
            .request(method, url)
            .basic_auth("opencode", Some(&self.password))
    }

    pub(crate) fn matches_location(&self, directory: &Path) -> bool {
        directory.is_absolute() && directory.canonicalize().is_ok_and(|path| path == self.cwd)
    }

    async fn select_session(
        &self,
        version: &str,
        pid: u32,
        resume: Option<&str>,
        model: Option<Value>,
    ) -> io::Result<String> {
        let info = body(self.request(Method::GET, "/api/info")).await?;
        if info["version"].as_str() != Some(version.trim())
            || info["pid"].as_u64() != Some(u64::from(pid))
            || self.scoped_tmp.as_ref().is_some_and(|tmp| {
                !info["paths"]["tmp"].as_str().is_some_and(|path| {
                    let path = Path::new(path);
                    path.is_absolute()
                        && path.starts_with(tmp)
                        && !path
                            .components()
                            .any(|part| part == std::path::Component::ParentDir)
                })
            })
        {
            return Err(unavailable());
        }
        let payload = if let Some(id) = resume {
            if !valid_id(id) {
                return Err(unavailable());
            }
            body(self.request(Method::GET, &format!("/api/session/{id}"))).await?
        } else {
            let mut create = json!({"location": {"directory": self.cwd}});
            if let Some(model) = &model {
                create["model"] = model.clone();
            }
            body(self.request(Method::POST, "/api/session").json(&create)).await?
        };
        let response: SessionResponse =
            serde_json::from_value(payload).map_err(|_| unavailable())?;
        let session = response.data;
        if session.parent_id.is_some()
            || session.time.archived.is_some()
            || !valid_id(&session.id)
            || resume.is_some_and(|id| id != session.id)
            || !self.matches_location(&session.location.directory)
        {
            return Err(unavailable());
        }
        if let (Some(id), Some(model)) = (resume, model) {
            response_ok(
                self.request(Method::POST, &format!("/api/session/{id}/model"))
                    .json(&json!({"model": model}))
                    .timeout(REQUEST_TIMEOUT),
            )
            .await?;
        }
        Ok(session.id)
    }

    pub(crate) async fn events(&self) -> io::Result<Response> {
        let response = response_ok(
            self.request(Method::GET, "/api/event")
                .header("Accept", "text/event-stream"),
        )
        .await?;
        if response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            != Some("text/event-stream")
        {
            return Err(unavailable());
        }
        Ok(response)
    }

    pub(crate) async fn owns_session(&self, id: &str) -> bool {
        if !valid_id(id) {
            return false;
        }
        let Ok(payload) = body(self.request(Method::GET, &format!("/api/session/{id}"))).await
        else {
            return false;
        };
        let Ok(response) = serde_json::from_value::<SessionResponse>(payload) else {
            return false;
        };
        response.data.id == id
            && response.data.parent_id.is_none()
            && response.data.time.archived.is_none()
            && self.matches_location(&response.data.location.directory)
    }

    /// Open permission requests of the tab's worktree. The server belongs to this tab, and the
    /// client shows a subagent's request in the parent session, so none is left out.
    pub(crate) async fn permissions(&self) -> io::Result<Value> {
        self.pending("/api/permission/request").await
    }

    /// Open forms: a question of the model, or an MCP server's request for input.
    pub(crate) async fn forms(&self) -> io::Result<Value> {
        self.pending("/api/form").await
    }

    async fn pending(&self, route: &str) -> io::Result<Value> {
        let directory = self.cwd.to_str().ok_or_else(unavailable)?;
        let query = [("location[directory]", directory)];
        body(self.request_with_query(Method::GET, route, &query)).await
    }

    pub(crate) async fn active(&self) -> io::Result<Value> {
        body(self.request(Method::GET, "/api/session/active")).await
    }

    pub(crate) async fn messages(&self, id: &str, cursor: Option<&str>) -> io::Result<Value> {
        let route = format!("/api/session/{id}/message");
        let page = cursor.map_or(("order", "desc"), |cursor| ("cursor", cursor));
        body(self.request_with_query(
            Method::GET,
            &route,
            &[("limit", "50"), ("type", "assistant"), page],
        ))
        .await
    }

    pub(crate) async fn quota(&self) -> io::Result<Value> {
        let directory = self.cwd.to_str().ok_or_else(unavailable)?;
        let response = response_ok(
            self.request_with_query(
                Method::GET,
                "/api/experimental/usage/limits",
                &[("directory", directory)],
            )
            .timeout(QUOTA_TIMEOUT),
        )
        .await?;
        let envelope = decode_body(response).await?;
        let location: Location =
            serde_json::from_value(envelope["location"].clone()).map_err(|_| unavailable())?;
        if !self.matches_location(&location.directory) {
            return Err(unavailable());
        }
        envelope.get("data").cloned().ok_or_else(unavailable)
    }
}

async fn body(request: RequestBuilder) -> io::Result<Value> {
    decode_body(response_ok(request.timeout(REQUEST_TIMEOUT)).await?).await
}

async fn response_ok(request: RequestBuilder) -> io::Result<Response> {
    let response = request.send().await.map_err(|_| unavailable())?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(unavailable())
    }
}

async fn decode_body(mut response: Response) -> io::Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if bytes.len().saturating_add(chunk.len()) > MAX_BODY {
            return Err(unavailable());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use ade_platform::{
        Environment,
        fake::{Event, FakeConfig, platform},
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;

    #[test]
    fn sidecar_lease_owns_readiness_and_signals_eof_per_account() {
        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let program = root.path().join("opencode2-fixture");
        let tmp_a = root.path().join("a");
        let tmp_b = root.path().join("b");
        let worktree = root.path().join("worktree");
        for dir in [&tmp_a, &tmp_b, &worktree] {
            std::fs::create_dir(dir).unwrap();
        }
        let next = Arc::new(AtomicUsize::new(0));
        let (events, read) = mpsc::sync_channel(2);
        machine.register_program(
            program.clone(),
            Arc::new(move |ctx, args| {
                assert_eq!(
                    args,
                    ["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"]
                );
                assert!(ctx.environment().get(OsStr::new(PASSWORD)).is_some());
                let port = 47170 + next.fetch_add(1, Ordering::SeqCst);
                let readiness = json!({"url": format!("http://127.0.0.1:{port}")});
                ctx.write_out(format!("{readiness}\n").as_bytes()).unwrap();
                let event = ctx.next_event(true, READY_TIMEOUT);
                events
                    .send((ctx.pid(), matches!(event, Ok(Event::Eof))))
                    .unwrap();
            }),
        );
        let spec = |tmp: &Path| {
            let mut env = Environment::new();
            env.set("TMPDIR", tmp.as_os_str());
            LaunchSpec {
                program: program.clone(),
                args: vec![],
                cwd: worktree.clone(),
                env,
                tag: "opencode-fixture".into(),
                sandbox: None,
            }
        };
        let (a, endpoint_a) = start(&platform, &spec(&tmp_a)).unwrap();
        let (b, endpoint_b) = start(&platform, &spec(&tmp_b)).unwrap();
        assert_ne!(endpoint_a.url, endpoint_b.url);
        assert_ne!(endpoint_a.scoped_tmp, endpoint_b.scoped_tmp);
        let a_pid = a.tree.identity().pid;
        let b_pid = b.tree.identity().pid;
        assert_ne!(a_pid, b_pid);
        drop(a);
        assert_eq!(read.recv_timeout(READY_TIMEOUT).unwrap(), (a_pid, true));
        assert!(read.try_recv().is_err());
        assert!(matches!(b.tree.wait(Duration::ZERO), Ok(None)));
        drop(b);
        assert_eq!(read.recv_timeout(READY_TIMEOUT).unwrap(), (b_pid, true));
    }

    // A bounded listener using the production HTTP client. Return only the
    // requests declared here, including on each pin's error paths.
    async fn fixture(
        cwd: PathBuf,
        responses: Vec<(&str, &'static str, Value)>,
    ) -> (Endpoint, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = Endpoint::fixture(&url, cwd);
        let responses: Vec<_> = responses
            .into_iter()
            .map(|(route, status, body)| (route.to_owned(), status, body))
            .collect();
        let server = tokio::spawn(async move {
            for (route, status, data) in responses {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim_end(), route);
                loop {
                    line.clear();
                    let length = stream.read_line(&mut line).await.unwrap();
                    assert!(length > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                let body = data.to_string();
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (endpoint, server)
    }

    #[tokio::test]
    async fn console_limits_require_a_successful_response_from_the_owned_scope() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let mut query = Url::parse("http://127.0.0.1").unwrap();
        query
            .query_pairs_mut()
            .append_pair("directory", worktree.to_str().unwrap());
        let request = format!(
            "GET /api/experimental/usage/limits?{} HTTP/1.1",
            query.query().unwrap()
        );
        let limits: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/limits.json"
        ))
        .unwrap();
        let no_go = json!({"go":null,"budgets":limits["budgets"]});
        let other = worktree.join("other");
        std::fs::create_dir(&other).unwrap();
        for (status, directory, data, expected) in [
            ("200 OK", &worktree, limits, Some(3)),
            ("200 OK", &worktree, no_go, Some(1)),
            ("200 OK", &worktree, Value::Null, None),
            ("200 OK", &other, json!({"budgets":[]}), None),
            ("503 Service Unavailable", &worktree, Value::Null, None),
        ] {
            let (endpoint, server) = fixture(
                worktree.clone(),
                vec![(
                    &request,
                    status,
                    json!({"location":{"directory":directory},"data":data}),
                )],
            )
            .await;
            let result = endpoint.quota().await;
            if directory != &worktree || status != "200 OK" {
                assert!(result.is_err());
            }
            let reading = result
                .ok()
                .and_then(|data| super::super::quota::read(data, 1));
            assert_eq!(reading.map(|reading| reading.windows.len()), expected);
            tokio::time::timeout(REQUEST_TIMEOUT, server)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn resume_verifies_pin_owned_process_id_and_exact_session_scope() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let other = worktree.join("neighbor");
        std::fs::create_dir(&other).unwrap();
        for version in ["2.4.1", "2.5.1"] {
            for (id, directory, status, archived, expected) in [
                ("ses_saved", &worktree, "200 OK", None, true),
                ("ses_neighbor", &worktree, "200 OK", None, false),
                ("ses_saved", &other, "200 OK", None, false),
                ("ses_saved", &worktree, "404 Not Found", None, false),
                ("ses_saved", &worktree, "200 OK", Some(1000), false),
            ] {
                let (endpoint, task) = fixture(
                    worktree.clone(),
                    vec![
                        (
                            "GET /api/info HTTP/1.1",
                            "200 OK",
                            json!({"version": version, "pid": 42}),
                        ),
                        (
                            "GET /api/session/ses_saved HTTP/1.1",
                            status,
                            json!({"data":{"id":id,"location":{"directory":directory}, "time":{"archived":archived}}}),
                        ),
                    ],
                )
                .await;
                let selection = endpoint
                    .select_session(version, 42, Some("ses_saved"), None)
                    .await;
                assert_eq!(selection.as_deref().ok(), expected.then_some("ses_saved"));
                tokio::time::timeout(REQUEST_TIMEOUT, task)
                    .await
                    .unwrap()
                    .unwrap();
            }
            let (endpoint, task) = fixture(
                worktree.clone(),
                vec![(
                    "GET /api/info HTTP/1.1",
                    "200 OK",
                    json!({"version":version,"pid":43}),
                )],
            )
            .await;
            assert!(
                endpoint
                    .select_session(version, 42, Some("ses_saved"), None)
                    .await
                    .is_err()
            );
            tokio::time::timeout(REQUEST_TIMEOUT, task)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn concurrent_tabs_select_sessions_on_their_own_account_servers() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let tmp_a = worktree.join("account-a");
        let tmp_b = worktree.join("account-b");
        let (mut a, server_a) = fixture(
            worktree.clone(),
            vec![
                (
                    "GET /api/info HTTP/1.1",
                    "200 OK",
                    json!({"version":"2.4.1","pid":41,"paths":{"tmp":tmp_a}}),
                ),
                (
                    "GET /api/session/ses_a HTTP/1.1",
                    "200 OK",
                    json!({"data":{"id":"ses_a","location":{"directory":worktree}}}),
                ),
            ],
        )
        .await;
        let (mut b, server_b) = fixture(
            worktree.clone(),
            vec![
                (
                    "GET /api/info HTTP/1.1",
                    "200 OK",
                    json!({"version":"2.5.1","pid":42,"paths":{"tmp":tmp_b}}),
                ),
                (
                    "GET /api/session/ses_a HTTP/1.1",
                    "404 Not Found",
                    Value::Null,
                ),
                (
                    "GET /api/info HTTP/1.1",
                    "200 OK",
                    json!({"version":"2.5.1","pid":42,"paths":{"tmp":tmp_b}}),
                ),
                (
                    "GET /api/session/ses_b HTTP/1.1",
                    "200 OK",
                    json!({"data":{"id":"ses_b","location":{"directory":worktree}}}),
                ),
            ],
        )
        .await;
        a.scoped_tmp = Some(tmp_a);
        b.scoped_tmp = Some(tmp_b);
        let (selected, wrong_account) = tokio::join!(
            a.select_session("2.4.1", 41, Some("ses_a"), None),
            b.select_session("2.5.1", 42, Some("ses_a"), None)
        );
        assert_eq!(selected.unwrap(), "ses_a");
        assert!(wrong_account.is_err());
        assert_eq!(
            b.select_session("2.5.1", 42, Some("ses_b"), None)
                .await
                .unwrap(),
            "ses_b"
        );
        for server in [server_a, server_b] {
            tokio::time::timeout(REQUEST_TIMEOUT, server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}
