//! Process lease and scoped HTTP access for the pinned OpenCode server.

use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

use ade_platform::{
    LaunchSpec, PipedStdio, Platform, PlatformError, ProcessTree, RecordedTree, Signal,
};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    CONFIG, PASSWORD, SETTINGS,
    choice::{Choice, Model, Seen, Settings},
    files, pinned,
    question::Answered,
    valid_id,
};
use crate::{
    agents::claude::LaunchPlan, ipc::control::callers::RoleStart, lan::records::save_json,
};

const READY_TIMEOUT: Duration = Duration::from_secs(8);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const QUOTA_TIMEOUT: Duration = Duration::from_secs(18);
/// Within the HTTP client's own bound for one read.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(18);
/// OpenCode answers before its plugins are up, and until then it knows no agent of the person.
const PLUGINS_BOUND: Duration = Duration::from_secs(20);
/// Its model list grows while the providers load.
const LISTED_BOUND: Duration = Duration::from_secs(10);
/// It reads a changed settings file again after a tenth of a second, and then its plugins.
const TAKEN_BOUND: Duration = Duration::from_secs(10);
const ASK_EVERY: Duration = Duration::from_millis(200);
const MAX_BODY: usize = 2 * 1024 * 1024;
/// The models of every provider the person signed in to.
const MAX_LIST: usize = 16 * 1024 * 1024;
const MAX_READY: u64 = 4096;
/// Subagents that start subagents.
const MAX_DEPTH: usize = 16;
/// Sessions whose names have the text of one title.
const MAX_NAMED: usize = 100;
/// How the client begins the terminal's title while it shows a session that has a name.
pub(super) const SHOWN: &str = "OC | ";

/// The private server of one launch. It writes the session, so the launch has not ended while this
/// process can still run.
pub(crate) struct Lease {
    stdin: Option<Box<dyn Write + Send>>,
    tree: Arc<dyn ProcessTree>,
    ended: bool,
    /// Its processes, for a later core to look for: from its start on, and once more before it is
    /// told to end.
    record: RecordedTree,
}

/// A private server that was told to end and is not proved gone.
pub(crate) struct Left {
    pub tree: Arc<dyn ProcessTree>,
    pub record: RecordedTree,
}

impl Lease {
    /// A server that cannot be recorded is ended at once: if it outlived this core, no later one
    /// could tell that it still writes the session.
    pub(crate) fn new(
        stdin: Option<Box<dyn Write + Send>>,
        tree: Box<dyn ProcessTree>,
    ) -> Result<Self, PlatformError> {
        let record = match tree.record() {
            Ok(record) => record,
            Err(failure) => {
                drop(stdin);
                let _ = tree.stop(Signal::Kill, Duration::ZERO);
                return Err(failure);
            }
        };
        Ok(Self {
            stdin,
            tree: Arc::from(tree),
            ended: false,
            record,
        })
    }

    /// End the server and wait for it, bounded. `None` only when its processes are proved gone. A
    /// second call looks again and ends nothing.
    pub(crate) fn end(&mut self) -> Option<Left> {
        let unit = if self.ended {
            self.tree.unit()
        } else {
            self.ended = true;
            if let Ok(record) = self.tree.record() {
                self.record = record;
            }
            // The pinned server interprets EOF as the end of its lease.
            drop(self.stdin.take());
            let _ = self.tree.wait(Duration::from_millis(350));
            self.tree
                .stop(Signal::Terminate, Duration::ZERO)
                .map(|stop| stop.unit)
        };
        if unit.is_ok_and(|unit| unit.proves_empty()) {
            return None;
        }
        Some(Left {
            tree: self.tree.clone(),
            record: self.record.clone(),
        })
    }

    pub(crate) fn tree(&self) -> Arc<dyn ProcessTree> {
        self.tree.clone()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.ended {
            self.end();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    url: Url,
    password: String,
    http: Client,
    cwd: PathBuf,
    scoped_tmp: Option<PathBuf>,
    /// Its launch had a model picked in ADE, which stands among the settings it shows.
    picked: bool,
}

pub(crate) struct Attached {
    pub endpoint: Endpoint,
    pub session: String,
    /// The model the session was given.
    pub model: Model,
    /// The client answers permission requests itself (`--auto`).
    pub auto: bool,
}

/// Why an OpenCode launch does not go on.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// The person picked no model and the settings name none.
    NotChosen,
    /// OpenCode does not have the model.
    NotListed(String),
    /// OpenCode did not show in time that it goes by the model.
    NotTaken(String),
    /// ADE cannot read the settings text in the person's environment.
    Unreadable,
    LocalKey,
    Server,
}

impl From<io::Error> for Refusal {
    fn from(_: io::Error) -> Self {
        Self::Server
    }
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
    #[serde(default)]
    model: Value,
    /// What `/undo` took back, while the person can still have it again.
    #[serde(default)]
    revert: Value,
}

#[derive(Default, Deserialize)]
struct SessionTime {
    archived: Option<i64>,
}

/// What the monitor reads of its session.
pub(crate) struct Session {
    pub model: Option<Model>,
}

/// A line of the core's own to the agent.
#[derive(Clone)]
pub(crate) struct Notice {
    /// OpenCode takes one id once, so a call that got no answer can be made again.
    pub id: String,
    pub text: String,
    /// What the client shows the person in place of the text.
    pub shown: &'static str,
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

/// A server that is no role's, as the cases below start one.
#[cfg(test)]
fn start(
    platform: &Platform,
    spec: &LaunchSpec,
    server: &mut Option<Lease>,
) -> io::Result<Endpoint> {
    start_for(platform, spec, server, None)
}

/// `server` takes the lease as soon as the process runs, so a start that fails later leaves it with
/// the launch that has to end it. The process is the role's from then on: the agent's commands run
/// in it (adapters.md 6.8).
fn start_for(
    platform: &Platform,
    spec: &LaunchSpec,
    server: &mut Option<Lease>,
    role: Option<&mut RoleStart<'_>>,
) -> io::Result<Endpoint> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    let password = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes);
    let mut serve = spec.clone();
    serve.tag.push_str(":opencode-server");
    serve.args = ["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"]
        .into_iter()
        .map(Into::into)
        .collect();
    serve.env.set(PASSWORD, &password);
    let mut spawn = || {
        let mut child = platform
            .processes
            .spawn_piped(
                &serve,
                PipedStdio {
                    stdin: true,
                    stdout: true,
                    stderr: false,
                },
            )
            .map_err(|_| unavailable())?;
        let lease = Lease::new(child.stdin.take(), child.tree).map_err(|_| unavailable())?;
        let lease = server.insert(lease);
        Ok::<_, io::Error>(((lease.stdin.is_some(), child.stdout.take()), lease.tree()))
    };
    let (held, stdout) = match role {
        Some(role) => role.start(spawn)?,
        None => spawn()?.0,
    };
    if !held {
        return Err(unavailable());
    }
    let stdout = stdout.ok_or_else(unavailable)?;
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
    Ok(Endpoint {
        url,
        password,
        http,
        cwd,
        scoped_tmp: Some(scoped_tmp),
        picked: false,
    })
}

pub(super) fn direct_client() -> reqwest::ClientBuilder {
    #[allow(
        deprecated,
        reason = "reqwest initializes TLS even for loopback HTTP and ADE ships the ring provider"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().redirect(Policy::none())
}

fn local_client() -> io::Result<Client> {
    direct_client()
        .local_address(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST))
        .connect_timeout(REQUEST_TIMEOUT)
        .read_timeout(QUOTA_TIMEOUT)
        .build()
        .map_err(|_| unavailable())
}

fn version(plan: &LaunchPlan) -> io::Result<&str> {
    plan.generation
        .client_version
        .as_deref()
        .filter(|version| pinned(version))
        .ok_or_else(unavailable)
}

/// Start runs on a core blocking worker. The short-lived runtime also lets the fixture use this
/// path without an application runtime.
pub(crate) fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn pick(plan: &LaunchPlan) -> io::Result<Option<Model>> {
    let binding = &plan.generation.binding;
    Model::picked(binding.model.as_deref(), binding.effort.as_deref())
}

/// Settle what OpenCode takes only at its start, and refuse what can be refused before anything
/// of the role is stopped: a launch without a model, and one whose model is not there.
///
/// `running` is the server the role has now. It is asked where it can say more than ADE, which
/// starts none for a question: whichever server is there also runs the person's automations.
pub(crate) fn settle(plan: &mut LaunchPlan, running: Option<&Endpoint>) -> Result<(), Refusal> {
    let pick = pick(plan)?;
    let files = files::read(&plan.spec.env, &plan.spec.cwd);
    let named = pick.is_some() || files.name_a_model();
    let told = match running.filter(|endpoint| endpoint.serves(&plan.spec, pick.is_some())) {
        Some(endpoint) => {
            let remaining = crate::accounts::handover_deadline::remaining(
                crate::wire::agents::AccountClient::OpenCode2,
            );
            runtime()?.block_on(async {
                let check = endpoint.would_take(pick.clone());
                match remaining {
                    Some(bound) => tokio::time::timeout(bound, check)
                        .await
                        .unwrap_or(Err(Refusal::Server)),
                    None => check.await,
                }
            })
        }
        None => Err(Refusal::Server),
    };
    match told {
        Ok(()) => {}
        Err(Refusal::Server) if named => {}
        Err(Refusal::Server) => return Err(Refusal::NotChosen),
        Err(refusal) => return Err(refusal),
    }
    let mut switches = files.settings().switches(pick.as_ref());
    if plan.recorded.get("local").is_some() {
        switches.free = false;
    }
    super::settle(plan, &switches)
}

/// Refuse a launch without a model that ADE finds by itself. What the role's own server names does
/// not count: a handover ends that server before it plans the start.
pub(crate) fn finds_a_model(plan: &LaunchPlan) -> Result<(), Refusal> {
    let named = pick(plan)?.is_some() || files::read(&plan.spec.env, &plan.spec.cwd).name_a_model();
    named.then_some(()).ok_or(Refusal::NotChosen)
}

/// Start the launch's own server, and give it the model before a client or a message can reach
/// it. ADE's settings file is on disk already, without a model. `server` holds the process from
/// its start, also when this fails.
pub(crate) fn attach(
    platform: &Platform,
    spec: &mut LaunchSpec,
    plan: &LaunchPlan,
    server: &mut Option<Lease>,
    role: &mut RoleStart<'_>,
) -> Result<Attached, Refusal> {
    let version = version(plan)?;
    let resume = plan.generation.binding.session.id.as_deref();
    let pick = pick(plan)?;
    let file = spec
        .env
        .get(OsStr::new(CONFIG))
        .map(PathBuf::from)
        .ok_or_else(unavailable)?;
    let mut settings = plan
        .settings
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(unavailable)?;
    let local = plan.recorded.get("local").is_some();
    let mut private = spec.clone();
    if local {
        super::local::private_environment(platform, &mut private.env, &plan.recorded["local"])?;
    }
    let mut endpoint = start_for(platform, &private, server, Some(role))?;
    endpoint.picked = pick.is_some();
    let pid = server.as_ref().ok_or_else(unavailable)?.tree.identity().pid;
    let (session, model) = runtime()?.block_on(async {
        endpoint.owned(version, pid).await?;
        let mut choice = endpoint.choose(pick).await?;
        if local {
            choice.disable_title();
        }
        choice.write(&mut settings);
        save_json(platform.paths.as_ref(), &file, &settings).map_err(|_| unavailable())?;
        endpoint.takes(&choice, TAKEN_BOUND).await?;
        let session = endpoint
            .select_session(version, pid, resume, Some(&choice.model))
            .await?;
        // A client that starts on a half-loaded list takes the first model on it.
        endpoint.lists(&choice.model).await?;
        if local {
            let seen = endpoint.seen().await?;
            let current = endpoint.session(&session).await?.and_then(|s| s.model);
            if Model::read(&seen.default).as_ref() != Some(&choice.model)
                || current.as_ref() != Some(&choice.model)
                || seen
                    .all
                    .agents
                    .iter()
                    .any(|agent| agent["id"] == "title" && agent["disabled"] != true)
                || !super::local::accepts(
                    &Value::Object(settings),
                    &seen.all.entries,
                    &endpoint.list("/api/model").await?,
                    &choice.model.name,
                )
            {
                return Err(Refusal::NotTaken(choice.model.name));
            }
        }
        Ok::<_, Refusal>((session, choice.model))
    })?;
    spec.args.extend([
        "--server".into(),
        endpoint.url.as_str().into(),
        "--session".into(),
        session.as_str().into(),
    ]);
    spec.env.set(PASSWORD, &endpoint.password);
    Ok(Attached {
        endpoint,
        session,
        model,
        auto: spec.args.iter().any(|arg| arg == "--auto"),
    })
}

/// Whether a settings file as the server names it is ADE's own.
fn ades_own(entry: &Value) -> bool {
    entry["path"]
        .as_str()
        .is_some_and(|path| Path::new(path).file_name() == Some(OsStr::new(SETTINGS)))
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
            picked: false,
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

    async fn owned(&self, version: &str, pid: u32) -> io::Result<()> {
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
        Ok(())
    }

    /// Whether this server can speak for a launch of that spec: the same folder and account, and
    /// for a launch without a pick none in its own settings.
    fn serves(&self, spec: &LaunchSpec, picked: bool) -> bool {
        (picked || !self.picked)
            && self.matches_location(&spec.cwd)
            && spec
                .env
                .get(OsStr::new("TMPDIR"))
                .and_then(|tmp| Path::new(tmp).canonicalize().ok())
                .is_some_and(|tmp| self.scoped_tmp.as_ref() == Some(&tmp))
    }

    /// The person's settings as OpenCode joins them.
    async fn settings(&self) -> io::Result<Settings> {
        let mut entries = self.entries().await?;
        entries.retain(|entry| !ades_own(entry));
        Ok(Settings {
            entries,
            agents: self.list("/api/agent").await?,
        })
    }

    /// Whether the next launch finds its model, as this server knows the settings and models.
    async fn would_take(&self, pick: Option<Model>) -> Result<(), Refusal> {
        let settings = self.settings().await?;
        // A pick stands above the files. Without one, the model they name has to be there too,
        // also when the agent has its own.
        let preset = settings.preset().filter(|_| pick.is_none());
        let model = settings.choose(pick).ok_or(Refusal::NotChosen)?.model;
        let preset = preset.filter(|preset| preset.name != model.name);
        for model in [Some(model), preset].into_iter().flatten() {
            // It may run without OpenCode's own free models, and the next one with them.
            if !model.own() {
                self.lists(&model).await?;
            }
        }
        Ok(())
    }

    /// Choose by the person's settings.
    async fn choose(&self, pick: Option<Model>) -> Result<Choice, Refusal> {
        self.until(PLUGINS_BOUND, "/api/plugin", |plugins| !plugins.is_empty())
            .await?
            .then_some(())
            .ok_or(Refusal::Server)?;
        let choice = self.settings().await?.choose(pick);
        let choice = choice.ok_or(Refusal::NotChosen)?;
        self.lists(&choice.model).await?;
        Ok(choice)
    }

    /// Wait until the server goes by ADE's settings file, which it reads again by itself, and
    /// would give a new session the model that is named.
    async fn takes(&self, choice: &Choice, bound: Duration) -> Result<(), Refusal> {
        let started = tokio::time::Instant::now();
        loop {
            if let Ok(seen) = self.seen().await
                && choice.taken(&seen)
            {
                let Some(named) = choice.astray(&seen) else {
                    return Ok(());
                };
                self.until(bound, "/api/model", |models| named.listed(models))
                    .await?
                    .then_some(())
                    .ok_or_else(|| Refusal::NotListed(named.name.clone()))?;
            }
            if started.elapsed() >= bound {
                return Err(Refusal::NotTaken(choice.model.name.clone()));
            }
            tokio::time::sleep(ASK_EVERY).await;
        }
    }

    /// What the server goes by now.
    async fn seen(&self) -> io::Result<Seen> {
        let entries = self.entries().await?;
        Ok(Seen {
            own: entries
                .iter()
                .find(|entry| ades_own(entry))
                .map(|entry| entry["info"].clone())
                .unwrap_or_default(),
            all: Settings {
                entries,
                agents: self.list("/api/agent").await?,
            },
            default: self.data("/api/model/default").await?,
        })
    }

    /// Wait until the server has the model.
    async fn lists(&self, model: &Model) -> Result<(), Refusal> {
        self.until(LISTED_BOUND, "/api/model", |models| model.listed(models))
            .await?
            .then_some(())
            .ok_or_else(|| Refusal::NotListed(model.name.clone()))
    }

    /// Ask for a list until it is as wanted. An error is one only if it is the last answer: the
    /// first requests make the server load the worktree.
    async fn until(
        &self,
        bound: Duration,
        route: &str,
        wanted: impl Fn(&[Value]) -> bool,
    ) -> io::Result<bool> {
        let started = tokio::time::Instant::now();
        loop {
            let answer = self.list(route).await;
            if answer.as_ref().is_ok_and(|list| wanted(list)) {
                return Ok(true);
            }
            if started.elapsed() >= bound {
                return answer.map(|_| false);
            }
            tokio::time::sleep(ASK_EVERY).await;
        }
    }

    /// A list of the tab's worktree.
    async fn list(&self, route: &str) -> io::Result<Vec<Value>> {
        match self.data(route).await? {
            Value::Array(list) => Ok(list),
            _ => Err(unavailable()),
        }
    }

    async fn data(&self, route: &str) -> io::Result<Value> {
        match self.located(route).await? {
            Value::Object(mut envelope) => Ok(envelope.remove("data").unwrap_or_default()),
            _ => Err(unavailable()),
        }
    }

    /// The settings files in their order. This route answers without an envelope.
    async fn entries(&self) -> io::Result<Vec<Value>> {
        match self.located("/api/config").await? {
            Value::Array(entries) => Ok(entries),
            _ => Err(unavailable()),
        }
    }

    async fn located(&self, route: &str) -> io::Result<Value> {
        let directory = self.cwd.to_str().ok_or_else(unavailable)?;
        let request = self
            .request_with_query(Method::GET, route, &[("location[directory]", directory)])
            .timeout(REQUEST_TIMEOUT);
        decode(response_ok(request).await?, MAX_LIST).await
    }

    async fn select_session(
        &self,
        version: &str,
        pid: u32,
        resume: Option<&str>,
        model: Option<&Model>,
    ) -> io::Result<String> {
        self.owned(version, pid).await?;
        let payload = if let Some(id) = resume {
            if !valid_id(id) {
                return Err(unavailable());
            }
            body(self.request(Method::GET, &format!("/api/session/{id}"))).await?
        } else {
            let mut create = json!({"location": {"directory": self.cwd}});
            if let Some(model) = model {
                create["model"] = model.selection();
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
        if let (Some(id), Some(model)) = (resume, model)
            && Model::read(&session.model).as_ref() != Some(model)
        {
            response_ok(
                self.request(Method::POST, &format!("/api/session/{id}/model"))
                    .json(&json!({"model": model.selection()}))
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

    /// A session the tab can show as its own: of its folder, and not a subagent's. `None`: it is
    /// not one. An error says nothing about it.
    pub(crate) async fn session(&self, id: &str) -> io::Result<Option<Session>> {
        let session = self.session_data(id).await?.filter(|session| {
            session.parent_id.is_none()
                && session.time.archived.is_none()
                && self.matches_location(&session.location.directory)
        });
        Ok(session.map(|session| Session {
            model: Model::read(&session.model),
        }))
    }

    /// `None`: OpenCode has no such session, or not as the pinned versions have one. To ask again
    /// would change neither.
    async fn session_data(&self, id: &str) -> io::Result<Option<SessionData>> {
        if !valid_id(id) {
            return Ok(None);
        }
        let request = self
            .request(Method::GET, &format!("/api/session/{id}"))
            .timeout(REQUEST_TIMEOUT);
        let response = request.send().await.map_err(|_| unavailable())?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let session = serde_json::from_value::<SessionResponse>(decode_body(response).await?);
        Ok(session
            .ok()
            .map(|response| response.data)
            .filter(|session| session.id == id))
    }

    /// The session a subagent's session works for, or the session itself. `None`: OpenCode names
    /// none.
    pub(crate) async fn root(&self, id: &str) -> io::Result<Option<String>> {
        let mut id = id.to_owned();
        for _ in 0..MAX_DEPTH {
            let Some(session) = self.session_data(&id).await? else {
                return Ok(None);
            };
            let Some(parent) = session.parent_id else {
                return Ok(Some(id));
            };
            id = parent;
        }
        Ok(None)
    }

    /// The sessions of this folder that the client shows under this terminal title. OpenCode finds
    /// the text anywhere in a name. When it finds more names than it gives here, another session
    /// can have this title too, so there is none to tell.
    pub(crate) async fn titled(&self, title: &str) -> io::Result<Vec<String>> {
        let directory = self.cwd.to_str().ok_or_else(unavailable)?;
        // The client can have cut the name, also in the middle of a character.
        let name = title.strip_prefix(SHOWN).unwrap_or(title);
        let name = name.trim_end_matches(['…', char::REPLACEMENT_CHARACTER]);
        let limit = MAX_NAMED.to_string();
        let query = [
            ("directory", directory),
            ("parentID", "null"),
            ("archived", "false"),
            ("order", "desc"),
            ("limit", limit.as_str()),
            ("search", name),
        ];
        let sessions = body(self.request_with_query(Method::GET, "/api/session", &query)).await?;
        let sessions = sessions["data"].as_array().ok_or_else(unavailable)?;
        if sessions.len() >= MAX_NAMED {
            return Ok(Vec::new());
        }
        Ok(sessions
            .iter()
            .filter(|session| {
                session["title"]
                    .as_str()
                    .is_some_and(|name| terminal_title(name) == title)
            })
            .filter_map(|session| Some(session["id"].as_str()?.to_owned()))
            .collect())
    }

    /// Give the session the person's first message. The answer comes once OpenCode has it for
    /// good, which waits for the plugins; it is asked once, since a late answer can still be a
    /// yes.
    pub(crate) async fn prompt(&self, id: &str, text: &str) -> io::Result<()> {
        response_ok(
            self.request(Method::POST, &format!("/api/session/{id}/prompt"))
                .json(&json!({"text": text}))
                .timeout(PROMPT_TIMEOUT),
        )
        .await
        .map(drop)
    }

    /// Whether the session only waits: it has no work, no open request and no staged undo. The
    /// server is asked right before the core acts on an idle agent, since the monitor's last look
    /// can be seconds old.
    pub(crate) async fn stands(&self, id: &str) -> io::Result<bool> {
        let session = self.session_data(id).await?.ok_or_else(unavailable)?;
        let active = self.active().await?;
        let active = active["data"].as_object().ok_or_else(unavailable)?;
        if active.contains_key(id) || !session.revert.is_null() {
            return Ok(false);
        }
        for open in [self.permissions().await?, self.forms().await?] {
            if !open["data"].as_array().ok_or_else(unavailable)?.is_empty() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Begin a turn of an idle session with the core's own line. `false`: the session does not
    /// only wait (`stands`), and nothing was sent.
    ///
    /// `synthetic` is the kind OpenCode uses for its own notices. A `prompt` would stand there as
    /// the person's words and make a staged undo final. Queued, the line waits for the end of a
    /// turn that began in between.
    pub(crate) async fn notify(&self, id: &str, notice: &Notice) -> io::Result<bool> {
        if !self.stands(id).await? {
            return Ok(false);
        }
        response_ok(
            self.request(Method::POST, &format!("/api/session/{id}/synthetic"))
                .json(&json!({
                    "id": notice.id, "text": notice.text, "description": notice.shown,
                    "delivery": "queue",
                }))
                .timeout(PROMPT_TIMEOUT),
        )
        .await?;
        Ok(true)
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

    /// One message of a session. The caller has checked both ids.
    pub(super) async fn message(&self, session: &str, id: &str) -> io::Result<Value> {
        let route = format!("/api/session/{session}/message/{id}");
        body(self.request(Method::GET, &route))
            .await?
            .get_mut("data")
            .map(Value::take)
            .ok_or_else(unavailable)
    }

    /// Send the person's answer to one open request. OpenCode takes the first for each.
    pub(super) async fn reply(&self, route: &str, answer: &Value) -> Answered {
        let request = self.request(Method::POST, route).json(answer);
        match request.timeout(REQUEST_TIMEOUT).send().await {
            Ok(response) if response.status().is_success() => Answered::Taken,
            Ok(response) => match response.status() {
                StatusCode::NOT_FOUND | StatusCode::CONFLICT => Answered::Gone,
                _ => Answered::Refused,
            },
            Err(_) => Answered::Silent,
        }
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

/// The client's title for a terminal in which it shows a session of this name: up to 40 UTF-16
/// units of it (`packages/tui/src/app.tsx`, the same in 2.4.1 and 2.5.1).
fn terminal_title(name: &str) -> String {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.len() > 40 {
        format!("{SHOWN}{}…", String::from_utf16_lossy(&units[..37]))
    } else {
        format!("{SHOWN}{name}")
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

async fn decode_body(response: Response) -> io::Result<Value> {
    decode(response, MAX_BODY).await
}

pub(super) async fn decode(mut response: Response, bound: usize) -> io::Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if bytes.len().saturating_add(chunk.len()) > bound {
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

    fn start(platform: &Platform, spec: &LaunchSpec) -> io::Result<(Lease, Endpoint)> {
        let mut server = None;
        let endpoint = super::start(platform, spec, &mut server)?;
        Ok((server.unwrap(), endpoint))
    }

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

    /// Events: between the monitor's look and the call the agent goes on or asks something, and the
    /// person takes a message back with `/undo` to look at what was before it.
    #[tokio::test]
    async fn a_notice_goes_only_to_a_session_without_work_a_question_or_a_staged_undo() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let notice = Notice {
            id: "msg_one".into(),
            text: "adehq: there is mail".into(),
            shown: "adehq: unread mail",
        };
        let permission = located(&worktree, "/api/permission/request");
        let form = located(&worktree, "/api/form");
        let none = || json!([]);
        let one = || json!([{"id": "one"}]);
        let undone = json!({"messageID": "msg_old"});
        for (works, revert, open, sent, expected) in [
            ("ses_saved", Value::Null, None, None, Some(false)),
            ("ses_other", undone, None, None, Some(false)),
            (
                "ses_other",
                Value::Null,
                Some((one(), none())),
                None,
                Some(false),
            ),
            (
                "ses_other",
                Value::Null,
                Some((none(), one())),
                None,
                Some(false),
            ),
            (
                "ses_other",
                Value::Null,
                Some((none(), none())),
                Some("200 OK"),
                Some(true),
            ),
            (
                "ses_other",
                Value::Null,
                Some((none(), none())),
                Some("409 Conflict"),
                None,
            ),
        ] {
            let session = json!({"data": {
                "id": "ses_saved", "location": {"directory": worktree}, "revert": revert,
            }});
            let mut responses = vec![
                ("GET /api/session/ses_saved HTTP/1.1", "200 OK", session),
                (
                    "GET /api/session/active HTTP/1.1",
                    "200 OK",
                    json!({"data": {works: {}}}),
                ),
            ];
            if let Some((permissions, forms)) = open {
                let permissions = json!({"data": permissions});
                responses.push((permission.as_str(), "200 OK", permissions));
                responses.push((form.as_str(), "200 OK", json!({"data": forms})));
            }
            if let Some(status) = sent {
                let route = "POST /api/session/ses_saved/synthetic HTTP/1.1";
                responses.push((route, status, json!({"data": {}})));
            }
            let (endpoint, server) = fixture(worktree.clone(), responses).await;
            let told = endpoint.notify("ses_saved", &notice).await;
            assert_eq!(told.ok(), expected);
            all_asked(server).await;
        }
    }

    /// The first line of a request for something of this worktree.
    fn located(worktree: &Path, route: &str) -> String {
        let mut url = Url::parse("http://127.0.0.1").unwrap();
        url.query_pairs_mut()
            .append_pair("location[directory]", worktree.to_str().unwrap());
        format!("GET {route}?{} HTTP/1.1", url.query().unwrap())
    }

    /// A server that is asked these routes of the worktree in this order.
    async fn answering(
        worktree: &Path,
        answers: Vec<(&str, Value)>,
    ) -> (Endpoint, tokio::task::JoinHandle<()>) {
        let lines: Vec<_> = answers
            .into_iter()
            .map(|(route, data)| {
                // The settings files come without an envelope.
                let body = if route == "/api/config" {
                    data
                } else {
                    json!({"location": {"directory": worktree}, "data": data})
                };
                (located(worktree, route), body)
            })
            .collect();
        let responses = lines
            .iter()
            .map(|(line, body)| (line.as_str(), "200 OK", body.clone()))
            .collect();
        fixture(worktree.to_owned(), responses).await
    }

    async fn all_asked(server: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(REQUEST_TIMEOUT, server)
            .await
            .unwrap()
            .unwrap();
    }

    fn standin(id: &str) -> Value {
        json!({"providerID": "standin", "id": id})
    }

    /// ADE's own settings file as a server names it.
    fn ades_file(info: Value) -> Value {
        json!({"type": "document", "path": format!("/made/up/{SETTINGS}"), "info": info})
    }

    /// OpenCode answers before it has read the person's plugins, agents and models.
    #[tokio::test]
    async fn the_model_is_chosen_by_the_settings_once_the_server_has_them() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let own = ades_file(json!({"model": standin("earlier")}));
        let preset = json!([own, {"type": "document", "info": {
            "model": standin("preset"),
        }}]);
        for (pick, entries, chosen, more) in [
            (
                None,
                preset,
                Some("standin/preset"),
                vec![
                    // The list is still loading.
                    ("/api/model", json!([])),
                    ("/api/model", json!([standin("other"), standin("preset")])),
                ],
            ),
            (
                Some("standin/pick"),
                json!([]),
                Some("standin/pick"),
                vec![("/api/model", json!([standin("pick")]))],
            ),
            // Nothing of the person's names a model: no list is asked for, since none of it is
            // their choice.
            (None, json!([own]), None, vec![]),
        ] {
            let mut answers = vec![
                ("/api/plugin", json!([])),
                ("/api/plugin", json!([{"id": "made-up"}])),
                ("/api/config", entries),
                ("/api/agent", json!([{"id": "build"}, {"id": "title"}])),
            ];
            answers.extend(more);
            let (endpoint, server) = answering(&worktree, answers).await;
            let choice = endpoint.choose(Model::picked(pick, None).unwrap()).await;
            match chosen {
                Some(name) => {
                    let choice = choice.unwrap_or_else(|_| panic!("{name} is chosen"));
                    assert_eq!(choice.model.name, name);
                    let mut file = serde_json::Map::new();
                    choice.write(&mut file);
                    assert_eq!(file["agents"]["title"]["model"], name);
                }
                None => assert!(matches!(choice, Err(Refusal::NotChosen))),
            }
            all_asked(server).await;
        }
    }

    /// No client starts and no message goes on a server that does not show the model.
    #[tokio::test]
    async fn a_launch_waits_until_the_server_shows_both_models_and_ends_without_them() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let settings = Settings {
            entries: vec![],
            agents: vec![json!({"id": "title"})],
        };
        let pick = Model::picked(Some("standin/pick"), None).unwrap();
        let choice = settings.choose(pick).unwrap();
        let round = |own: Value, title: Value, default: &str| {
            vec![
                ("/api/config", json!([ades_file(own)])),
                ("/api/agent", json!([{"id": "title", "model": title}])),
                ("/api/model/default", standin(default)),
            ]
        };
        let named = || json!({"model": standin("pick")});
        let before = || round(json!({}), Value::Null, "other");
        let without_title = || round(named(), Value::Null, "pick");
        let after = || round(named(), standin("pick"), "pick");

        let answers = [before(), without_title(), after()].concat();
        let (endpoint, server) = answering(&worktree, answers).await;
        endpoint.takes(&choice, TAKEN_BOUND).await.unwrap();
        all_asked(server).await;

        for shown in [before(), without_title()] {
            let (endpoint, server) = answering(&worktree, shown).await;
            let refusal = endpoint.takes(&choice, Duration::ZERO).await;
            assert!(
                matches!(&refusal, Err(Refusal::NotTaken(model)) if model == "standin/pick"),
                "{refusal:?}"
            );
            all_asked(server).await;
        }
    }

    /// The agent has its own model, so the launch would run. But the file names one that is gone,
    /// and what the person starts inside the client would get the first one on the list.
    #[tokio::test]
    async fn a_launch_ends_when_the_strongest_file_names_a_model_that_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let file = json!({"type": "document", "info": {"model": standin("gone")}});
        let agents = json!([
            {"id": "build", "model": standin("agent")},
            {"id": "title", "model": standin("agent")},
        ]);
        let settings = Settings {
            entries: vec![file.clone()],
            agents: agents.as_array().unwrap().clone(),
        };
        let choice = settings.choose(None).unwrap();
        assert_eq!(choice.model.name, "standin/agent");
        let round = |default: &str| {
            vec![
                ("/api/config", json!([ades_file(json!({})), file])),
                ("/api/agent", agents.clone()),
                ("/api/model/default", standin(default)),
            ]
        };
        let first = || json!([standin("first"), standin("agent")]);
        let answers = [round("first"), vec![("/api/model", first())]].concat();
        let (endpoint, server) = answering(&worktree, answers).await;
        let refusal = endpoint.takes(&choice, Duration::ZERO).await;
        assert!(
            matches!(&refusal, Err(Refusal::NotListed(model)) if model == "standin/gone"),
            "{refusal:?}"
        );
        all_asked(server).await;

        // It was only late.
        let late = json!([standin("first"), standin("gone")]);
        let models = vec![("/api/model", first()), ("/api/model", late)];
        let answers = [round("first"), models, round("gone")].concat();
        let (endpoint, server) = answering(&worktree, answers).await;
        endpoint.takes(&choice, TAKEN_BOUND).await.unwrap();
        all_asked(server).await;
    }

    /// Asked before the running agent is stopped for the next launch.
    #[tokio::test]
    async fn a_running_server_says_whether_the_next_launch_finds_its_model() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let earlier = ades_file(json!({"model": standin("earlier")}));
        let models = || ("/api/model", json!([standin("pick")]));
        for (pick, more, refused) in [
            (Some("standin/pick"), vec![models()], false),
            // This server can be without OpenCode's own free models. The next one has them.
            (Some("opencode/made-up-free"), vec![], false),
            // The last launch's model is not the person's setting.
            (None, vec![], true),
        ] {
            let mut answers = vec![
                ("/api/config", json!([earlier])),
                ("/api/agent", json!([{"id": "build"}])),
            ];
            answers.extend(more);
            let (endpoint, server) = answering(&worktree, answers).await;
            let told = endpoint
                .would_take(Model::picked(pick, None).unwrap())
                .await;
            match told {
                Ok(()) => assert!(!refused),
                Err(refusal) => assert!(refused && matches!(refusal, Refusal::NotChosen)),
            }
            all_asked(server).await;
        }
        // The agent's own model is there, and the one the file names is not looked for with a pick.
        let file = json!({"type": "document", "info": {"model": standin("preset")}});
        let listed = || {
            (
                "/api/model",
                json!([standin("agent"), standin("pick"), standin("preset")]),
            )
        };
        for (pick, more) in [
            (None, vec![listed(), listed()]),
            (Some("standin/pick"), vec![listed()]),
        ] {
            let build = json!({"id": "build", "model": standin("agent")});
            let mut answers = vec![
                ("/api/config", json!([earlier, file])),
                ("/api/agent", json!([build])),
            ];
            answers.extend(more);
            let (endpoint, server) = answering(&worktree, answers).await;
            let pick = Model::picked(pick, None).unwrap();
            endpoint.would_take(pick).await.unwrap();
            all_asked(server).await;
        }
        // One that is gone says nothing.
        let (endpoint, server) = answering(&worktree, vec![]).await;
        all_asked(server).await;
        let told = endpoint.would_take(None).await;
        assert!(matches!(told, Err(Refusal::Server)));
    }

    #[test]
    fn a_server_is_asked_only_about_a_launch_of_its_own_folder_and_account() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let dirs = ["one", "two", "account", "other"].map(|name| root.join(name));
        for dir in &dirs {
            std::fs::create_dir(dir).unwrap();
        }
        let [one, two, account, other] = dirs;
        let mut endpoint = Endpoint::fixture("http://127.0.0.1:9", one.clone());
        endpoint.scoped_tmp = Some(account.clone());
        for (cwd, tmp, expected) in [
            (&one, &account, true),
            (&two, &account, false),
            (&one, &other, false),
        ] {
            let mut env = Environment::new();
            env.set("TMPDIR", tmp.as_os_str());
            let spec = LaunchSpec {
                program: root.join("opencode2"),
                args: vec![],
                cwd: cwd.clone(),
                env,
                tag: "opencode-fixture".into(),
                sandbox: None,
            };
            assert_eq!(endpoint.serves(&spec, false), expected, "{cwd:?} {tmp:?}");
            // With a pick of its own launch it shows no settings without one.
            endpoint.picked = true;
            assert!(!endpoint.serves(&spec, false));
            assert_eq!(endpoint.serves(&spec, true), expected, "{cwd:?} {tmp:?}");
            endpoint.picked = false;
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
