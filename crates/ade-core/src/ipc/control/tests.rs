use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
    time::Duration,
};

use ade_platform::{
    BootId, CoreLifetime, DiskSpace, Environment, MachineCounters, MachineLoadSource, Platform,
    PlatformError, ProcessSample, ProcessTicks, RecordedTree, Stage, Stopped, TraceEvent,
    TraceSink,
    fake::{self, Event, FakeConfig, FakeContainment, FakeHandle, ProcCtx},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use uuid::Uuid;

use crate::{
    claude_answers,
    homes::codex_process::Procs,
    ipc::{self, Authentication, Local},
    store::{Change, ProjectRecord},
    supervisor::{
        HELD_STORE_BOUND, Options, Service, StartError, dispatch_tests::FixtureShells, now,
        run_service,
    },
    wire::{
        agents::AdapterAgentMode,
        projects::{ProjectOrigin, ProjectState},
    },
};

mod account_plan;
mod agent_answer;
mod attachments;
mod cleanup_settings;
mod failed_read;
mod held_press;
mod introduction;
mod matrix;
mod open_wait;
mod owner_pages;
mod project_branches;
mod project_run;
mod prompt_context;
mod reads;
mod return_dispatch;
mod start_message;
mod stop_reasons;
mod terminal_file;
mod turn_end;
mod waits;
mod worktree_changes;
mod worktree_cleanup;
mod worktree_commits;

const BOUND: Duration = Duration::from_secs(10);
/// More than a start has; a core that repeats a step must not fill the log.
const START_STEPS: usize = 30;
/// More than the stop of some twenty agents has.
const STOP_STEPS: usize = 200;
const FEATURES: &[&str] = &[
    "agents",
    "accounts",
    "usage",
    "control",
    "tasks",
    "create_project",
    "window_close",
];

/// The events, and what the wall clock showed when the core last began to stop.
#[derive(Default)]
struct Trace(Mutex<Vec<TraceEvent>>, std::sync::atomic::AtomicI64);

impl TraceSink for Trace {
    fn event(&self, event: &TraceEvent) {
        if event.stage == Stage::Core("core.stopping") {
            self.1.store(now(), std::sync::atomic::Ordering::Relaxed);
        }
        self.0.lock().unwrap().push(event.clone());
    }
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap()
}

/// The fake machine's own readings, and a disk with room. A core with it can install a package.
struct RoomyDisk(Arc<dyn MachineLoadSource>);

impl MachineLoadSource for RoomyDisk {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError> {
        self.0.read(projects_root)
    }

    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        self.0.read_processes(boot, trees, previous)
    }

    fn disk_space(&self, _: &Path) -> Result<DiskSpace, PlatformError> {
        Ok(DiskSpace {
            available_bytes: 1 << 40,
            total_bytes: 1 << 40,
        })
    }
}

struct Launch {
    pid: u32,
    env: Environment,
    session: String,
    args: Vec<String>,
    input_bytes: Arc<std::sync::atomic::AtomicUsize>,
}

struct Core {
    service: Weak<Service>,
    lifetime: Arc<dyn CoreLifetime>,
    thread: Option<thread::JoinHandle<Result<(), StartError>>>,
    launches: mpsc::Receiver<Launch>,
    /// What the fixture's own Claude was asked beside its sessions, when, and what it said.
    asked: Arc<Mutex<Vec<(i64, String)>>>,
    trace: Arc<Trace>,
    root: tempfile::TempDir,
    store: PathBuf,
    program_files: Option<PathBuf>,
    /// ADE-49: the base environment names no `ProgramFiles`, as no Windows profile block does.
    without_program_files: bool,
    /// ADE-662: from its next restart the core reads a disk with room. The fake machine has none.
    roomy_disk: bool,
    machine: Arc<FakeHandle>,
    owner_pid: u32,
}

fn with_codex_processes(
    processes: Option<Arc<dyn Procs + Send + Sync>>,
) -> impl FnOnce(&Arc<Service>) + Send + 'static {
    move |service| {
        if let Some(processes) = processes {
            service.set_test_codex_processes(processes);
        }
    }
}

impl Core {
    fn start(containment: FakeContainment) -> Self {
        Self::start_with_config(containment, "")
    }

    fn start_with_config(containment: FakeContainment, contents: &str) -> Self {
        Self::start_fixture(containment, contents, None)
    }

    fn start_with_claude_managed_settings(settings: &str) -> Self {
        Self::start_fixture(FakeContainment::Cgroup, "", Some(settings))
    }

    /// A core whose base environment names no `ProgramFiles`. On a Windows host the fake names
    /// one, as a real profile block does; without it a launch finds no root for Claude Code's
    /// managed settings.
    fn start_without_program_files() -> Self {
        let mut core = Self::start(FakeContainment::Cgroup);
        core.without_program_files = true;
        core.restart();
        core
    }

    fn start_fixture(
        containment: FakeContainment,
        contents: &str,
        claude_managed_settings: Option<&str>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let program_files = claude_managed_settings.map(|settings| {
            let program_files = path.join("ProgramFiles");
            let settings_dir = program_files.join("ClaudeCode");
            fs::create_dir_all(&settings_dir).unwrap();
            fs::write(settings_dir.join("managed-settings.json"), settings).unwrap();
            program_files
        });
        let trace = Arc::new(Trace::default());
        let mut config = FakeConfig::new(&path);
        config.containment = containment;
        config.trace_sinks.push(trace.clone());
        let (platform, machine) = fake::platform(config).unwrap();
        if !contents.is_empty() {
            let config = &platform.paths.dirs().config;
            fs::create_dir_all(config).unwrap();
            fs::write(config.join("config.toml"), contents).unwrap();
        }
        let store = platform.paths.dirs().state.join("ade.sqlite3");
        // The core asks a client for its version in the person's home.
        fs::create_dir_all(platform.paths.home()).unwrap();
        let bin = path.join("bin");
        fs::create_dir(&bin).unwrap();
        let git = bin.join("git");
        let team = path.join("team");
        machine.register_program(
            &git,
            Arc::new(move |ctx: ProcCtx, args| {
                let output = match args.last().map(String::as_str) {
                    Some("--version") => "git version 2.49.0\n".into(),
                    Some("--show-toplevel") => format!("{}\n", team.display()),
                    Some("--git-common-dir") => format!("{}\n", team.join(".git").display()),
                    Some("origin") => "https://github.com/example/team.git\n".into(),
                    _ => {
                        ctx.exit(1);
                        return;
                    }
                };
                ctx.write_out(output.as_bytes()).unwrap();
                ctx.exit(0);
            }),
        );
        let claude = bin.join("claude");
        fs::write(&claude, "").unwrap();
        let (send, launches) = mpsc::channel();
        let client_trace = platform.trace.clone();
        let installed = bin.join("claude-version");
        let asked = Arc::<Mutex<Vec<(i64, String)>>>::default();
        let notes = asked.clone();
        machine.register_program(
            claude,
            Arc::new(move |ctx: ProcCtx, args| {
                let note = |what: &str| {
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let folder = home.and_then(|home| Path::new(home).file_name());
                    let line = format!("{what}, in {folder:?}");
                    notes.lock().unwrap().push((now(), line));
                };
                if args == ["--version"] {
                    // Another version than the usual one, where a case has installed it.
                    let version = fs::read_to_string(&installed);
                    let version = version.unwrap_or_else(|_| "2.1.341".into());
                    note(&format!("its version: {version}"));
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                        .map(PathBuf::from);
                    // A case that names a method also counts the questions, a byte for each.
                    let named = home.as_ref().map(|home| home.join("auth-method"));
                    let method = named.and_then(|named| fs::read_to_string(named).ok());
                    if method.is_some() {
                        let asked = home.as_ref().unwrap().join("asked");
                        let mut file = fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(asked)
                            .unwrap();
                        std::io::Write::write_all(&mut file, b".").unwrap();
                    }
                    let method = method.as_deref().unwrap_or("claude.ai");
                    note(&format!("who is signed in: {method}"));
                    if method == "silent" {
                        return;
                    }
                    if method == "open" {
                        // The client says nothing, and stays until the case names another method.
                        let named = home.as_ref().unwrap().join("auth-method");
                        while fs::read_to_string(&named).is_ok_and(|named| named == "open")
                            && matches!(ctx.sleep(Duration::from_millis(10)), Ok(None))
                        {
                        }
                        return;
                    }
                    let mut status = if method == "untold" {
                        json!({"configDirectory": home})
                    } else {
                        json!({"authMethod": method, "configDirectory": home})
                    };
                    account_plan::add_claude_organization(&mut status, home.as_deref());
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    if home.is_some_and(|home| home.join("trace-auth-answer").is_file()) {
                        client_trace.emit(
                            "claude auth status",
                            Some(ctx.pid()),
                            Stage::Core("fixture.claude_auth_answered"),
                        );
                    }
                    return;
                }
                if claude_answers::asked(&args) {
                    note("its limits");
                    claude_answers::answer(&ctx);
                    return;
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                let input_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: input_bytes.clone(),
                })
                .unwrap();
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            input_bytes
                                .fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
                        }
                        Ok(Event::Tick | Event::Resize(_)) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }),
        );
        let client = machine.another_instance();
        let owner_pid = client.processes.current().unwrap().pid;
        let lifetime = client.lifetime;
        let (service, thread) = Self::serve(platform, &bin, program_files.as_deref(), false, None);
        Self {
            service,
            lifetime,
            thread: Some(thread),
            launches,
            asked,
            trace,
            root,
            store,
            program_files,
            without_program_files: false,
            roomy_disk: false,
            machine: Arc::new(machine),
            owner_pid,
        }
    }

    fn serve(
        platform: Platform,
        bin: &Path,
        program_files: Option<&Path>,
        without_program_files: bool,
        codex_processes: Option<Arc<dyn Procs + Send + Sync>>,
    ) -> (Weak<Service>, thread::JoinHandle<Result<(), StartError>>) {
        let prepare = with_codex_processes(codex_processes);
        Self::serve_with(platform, bin, program_files, without_program_files, prepare)
    }

    /// `prepare` changes the core before it opens its store.
    fn serve_with(
        mut platform: Platform,
        bin: &Path,
        program_files: Option<&Path>,
        without_program_files: bool,
        prepare: impl FnOnce(&Arc<Service>) + Send + 'static,
    ) -> (Weak<Service>, thread::JoinHandle<Result<(), StartError>>) {
        let mut env = platform.shells.base_environment(false).unwrap().env;
        env.set("PATH", bin);
        if let Some(program_files) = program_files {
            env.set("ProgramFiles", program_files);
        } else if without_program_files {
            env.remove(OsStr::new("ProgramFiles"));
        }
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            git: Some((bin.join("git"), env)),
            refresh_pause: None,
        });
        let (send, receive) = mpsc::sync_channel(1);
        let thread = thread::spawn(move || {
            run_service(
                platform,
                Options::default(),
                ipc::default_limits(),
                Some(vec![Ipv4Addr::LOCALHOST]),
                move |service| {
                    prepare(service);
                    // The fixture must not retain the service's instance guard during stop.
                    send.send(Arc::downgrade(service)).unwrap();
                },
            )
        });
        let service = receive.recv_timeout(BOUND).unwrap();
        (service, thread)
    }

    fn service(&self) -> Arc<Service> {
        self.service.upgrade().expect("fixture core is running")
    }

    fn restart(&mut self) {
        self.restart_with_codex_processes(None);
    }

    fn restart_with_codex_processes(
        &mut self,
        codex_processes: Option<Arc<dyn Procs + Send + Sync>>,
    ) {
        self.restart_with(with_codex_processes(codex_processes));
    }

    fn restart_with(&mut self, prepare: impl FnOnce(&Arc<Service>) + Send + 'static) {
        let stopped = self.lifetime.stop(BOUND).unwrap();
        assert_eq!(stopped, Stopped::Graceful, "{}", self.stop_steps());
        self.thread.take().unwrap().join().unwrap().unwrap();
        let bin = self.root.path().canonicalize().unwrap().join("bin");
        let mut platform = self.machine.another_instance();
        if self.roomy_disk {
            platform.machine_load = Arc::new(RoomyDisk(platform.machine_load));
        }
        let (service, thread) = Self::serve_with(
            platform,
            &bin,
            self.program_files.as_deref(),
            self.without_program_files,
            prepare,
        );
        self.service = service;
        self.thread = Some(thread);
    }

    async fn owner(&self) -> Client {
        let (mut owner, welcome) = self.hello(self.owner_pid, None, FEATURES).await;
        assert_eq!(welcome["principal"]["kind"], "owner");
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!("create_project"))
        );
        let ready = tokio::time::timeout(BOUND, async {
            loop {
                let status = owner.req("core.status", json!({})).await;
                if status["result"]["core"]["state"] == "ready" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if ready.is_err() {
            panic!(
                "the core was not ready in {BOUND:?}: {}",
                self.start_steps()
            );
        }
        owner
    }

    /// The core's state and what its last start came through, each step with its time since the
    /// platform was built. Only states and the core's own markers: no path and no value of the
    /// environment, because the log of a run is public.
    fn start_steps(&self) -> String {
        let state = self.service.upgrade().map_or_else(
            || String::from("the service is gone"),
            |service| {
                let status = service.status_data();
                format!(
                    "core {:?}, store {:?}",
                    status.core.state, status.store.state
                )
            },
        );
        let trace = self.trace.0.lock().unwrap();
        let start = trace
            .iter()
            .rposition(|event| event.stage == Stage::Core("endpoint.serving"))
            .unwrap_or(0);
        let steps: Vec<_> = trace[start..]
            .iter()
            .filter_map(|event| match event.stage {
                Stage::Core(step) => Some(format!("{step} at {} ms", event.at.as_millis())),
                _ => None,
            })
            .take(START_STEPS)
            .collect();
        format!("{state}; {}", steps.join(", "))
    }

    /// What the last stop came through, each step with its time since the core began to stop. The
    /// trace says how each terminal was closed, and the store when its end was noted there, one
    /// after another. As above only the core's own markers: whatever ended has a number, not its id.
    fn stop_steps(&self) -> String {
        let trace = self.trace.0.lock().unwrap().clone();
        let last = |step| {
            trace
                .iter()
                .rposition(|event| event.stage == Stage::Core(step))
        };
        let begun = last("core.stopping").filter(|begun| last("endpoint.serving") < Some(*begun));
        let Some(begun) = begun else {
            return String::from("it did not come to core.stopping");
        };
        let zero = trace[begun].at;
        let mut terminals: Vec<String> = Vec::new();
        let mut number = |tag: &str| {
            let known = terminals.iter().position(|known| known == tag);
            known.unwrap_or_else(|| {
                terminals.push(tag.into());
                terminals.len() - 1
            }) + 1
        };
        let mut steps: Vec<(i64, String)> = trace[begun..]
            .iter()
            .filter_map(|event| {
                let at = millis(event.at.saturating_sub(zero));
                let step = match event.stage {
                    Stage::Core(step) => return Some((at, step.into())),
                    Stage::CloseBegin => "close_begin",
                    Stage::Hangup => "hangup",
                    Stage::Kill => "kill",
                    Stage::Exit(_) => "exit",
                    Stage::CloseEnd { ok: true } => "close_end",
                    Stage::CloseEnd { ok: false } => "close_end with an error",
                    _ => return None,
                };
                Some((at, format!("{step} of {}", number(&event.tag))))
            })
            .collect();
        let zero = self.trace.1.load(std::sync::atomic::Ordering::Relaxed);
        let left = match self.ends_since(zero) {
            Some((ends, open)) => {
                for (tag, at) in ends {
                    steps.push((at - zero, format!("end noted of {}", number(&tag))));
                }
                format!("{open} without a noted end")
            }
            None => String::from("the store said nothing of the ends"),
        };
        steps.sort_by_key(|(at, _)| *at);
        let more = steps.len().saturating_sub(STOP_STEPS);
        let steps: Vec<_> = steps
            .iter()
            .take(STOP_STEPS)
            .map(|(at, step)| format!("{step} at {at} ms"))
            .collect();
        let over = now() - zero;
        format!(
            "{}; {more} more; {left}; over at {over} ms; core_stopping_utc_ms={zero}",
            steps.join(", ")
        )
    }

    /// The terminals whose end the store has noted since, by the tag that they have in the trace, and
    /// how many it still holds for running. The service can be gone by now, and its file is still
    /// there. A stop that hangs can hold the store as well.
    fn ends_since(&self, at: i64) -> Option<(Vec<(String, i64)>, i64)> {
        let db = Connection::open_with_flags(&self.store, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        db.busy_timeout(Duration::from_secs(1)).ok()?;
        let ends = "SELECT terminal_id || ':' || n, ended_at FROM generations WHERE ended_at >= ?1";
        let mut ends = db.prepare(ends).ok()?;
        let ends = ends
            .query_map([at], |row| Ok((row.get(0)?, row.get(1)?)))
            .ok()?
            .collect::<Result<_, _>>()
            .ok()?;
        let open = "SELECT COUNT(*) FROM generations WHERE ended_at IS NULL";
        Some((ends, db.query_row(open, [], |row| row.get(0)).ok()?))
    }

    async fn hello(&self, pid: u32, auth: Option<Value>, features: &[&str]) -> (Client, Value) {
        let (client, server) = tokio::io::duplex(65_536);
        let mut client = Client::new(client);
        let mut hello = json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"ct2-fixture","version":"1"},"features":features});
        if let Some(auth) = auth {
            hello["auth"] = auth;
        }
        tokio::spawn(ipc::connection(
            self.service(),
            Local::new(server),
            Authentication::LocalPeer {
                pid: Some(pid),
                parent: None,
            },
            BOUND,
        ));
        client.send(&hello).await;
        let welcome = client.read().await;
        (client, welcome)
    }

    fn project(&self, key: &str) -> String {
        let home = self.root.path().canonicalize().unwrap();
        let path = home.join(key);
        let git = path.join(".git");
        fs::create_dir_all(&git).unwrap();
        let service = self.service();
        let paths = service.platform.paths.as_ref();
        let id = Uuid::now_v7().to_string();
        let project = ProjectRecord {
            id: id.clone(),
            key: key.into(),
            name: key.into(),
            path: path.to_string_lossy().into_owned(),
            canonical_path: paths.canonicalize(&path).unwrap(),
            file_id: paths.file_id(&path).unwrap(),
            common_dir: paths.canonicalize(&git).unwrap(),
            common_dir_file_id: paths.file_id(&git).unwrap(),
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: now(),
            updated_at: now(),
            removed_at: None,
        };
        service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[
                Change::PutProject(&project),
                Change::SetAgentMode {
                    project: &id,
                    mode: AdapterAgentMode::Team,
                },
            ])
            .unwrap();
        id
    }

    /// The owner's policy with this project on pause (pick.md).
    fn pause_project(&self, project: &str) {
        let release = crate::pick::ActivePolicy::release();
        let mut policy = serde_json::to_value(&*release).unwrap();
        policy["projects"][project] = json!({"paused": true});
        self.write_pick_policy(&policy.to_string());
    }

    fn write_pick_policy(&self, text: &str) {
        let config = self.service().platform.paths.dirs().config.clone();
        fs::create_dir_all(&config).unwrap();
        // The held-start watcher may read the policy while the fixture replaces it.
        let next = config.join(format!(".pick-policy-{}.tmp", Uuid::now_v7()));
        fs::write(&next, text).unwrap();
        fs::rename(next, config.join(crate::pick::POLICY_FILE)).unwrap();
    }

    async fn account(&self, owner: &mut Client) -> String {
        let path = self.root.path().join("account");
        fs::create_dir_all(&path).unwrap();
        let response = owner
            .mutation(
                "account.register",
                json!({
                    "client": "claude_code", "kind": "subscription", "path": path
                }),
                Uuid::now_v7(),
            )
            .await;
        ok(&response)["account"]["id"].as_str().unwrap().into()
    }

    fn db(&self) -> Connection {
        let db = Connection::open(
            self.service()
                .platform
                .paths
                .dirs()
                .state
                .join("ade.sqlite3"),
        )
        .unwrap();
        db.busy_timeout(BOUND).unwrap();
        db
    }

    async fn launch(
        &self,
        caller: &mut Client,
        project: &str,
        account: &str,
        key: &str,
        set: &str,
    ) -> (Value, Launch) {
        let response = caller
            .mutation(
                "agent.start",
                json!({
                    "project_id": project, "role": {"key":key,"title":key}, "client": "claude_code",
                    "account_id": account, "cwd": {"kind":"project"}, "control": {"set":set}
                }),
                Uuid::now_v7(),
            )
            .await;
        let result = ok(&response).clone();
        (result, self.launches.recv_timeout(BOUND).unwrap())
    }

    async fn capability(&self, launch: &Launch) -> (Client, Value) {
        let proof = read_proof(launch);
        self.hello(
            launch.pid,
            Some(json!({"scheme":"role-capability","proof":proof})),
            FEATURES,
        )
        .await
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if let Some(service) = self.service.upgrade() {
                service.stop_snapshot("stop_begin");
            }
            if self.lifetime.stop(BOUND).unwrap() == Stopped::Forced {
                if let Some(service) = self.service.upgrade() {
                    service.stop_snapshot("forced_at_bound");
                } else {
                    eprintln!(
                        "ADE-1206 {} forced_at_bound service=gone",
                        crate::supervisor::now()
                    );
                }
                // The stop waited out its whole bound: something still holds the service.
                assert!(
                    thread::panicking(),
                    "the core did not stop by itself: {}",
                    self.stop_steps()
                );
                return;
            }
            thread.join().unwrap().unwrap();
            eprintln!("ADE-1206 {} stop_complete", crate::supervisor::now());
        }
    }
}

struct Client {
    stream: DuplexStream,
    id: u32,
    pending_events: Option<VecDeque<Value>>,
}

impl Client {
    fn new(stream: DuplexStream) -> Self {
        Self {
            stream,
            id: 0,
            pending_events: None,
        }
    }

    fn keep_events(&mut self) {
        self.pending_events.get_or_insert_default();
    }

    async fn send(&mut self, frame: &Value) {
        let bytes = serde_json::to_vec(frame).unwrap();
        self.stream
            .write_u32(u32::try_from(bytes.len() + 1).unwrap())
            .await
            .unwrap();
        self.stream.write_u8(0).await.unwrap();
        self.stream.write_all(&bytes).await.unwrap();
    }

    async fn read(&mut self) -> Value {
        if let Some(event) = self.pending_events.as_mut().and_then(VecDeque::pop_front) {
            return event;
        }
        tokio::time::timeout(BOUND, self.read_frame())
            .await
            .unwrap()
    }

    async fn read_frame(&mut self) -> Value {
        let len = self.stream.read_u32().await.unwrap();
        assert_eq!(self.stream.read_u8().await.unwrap(), 0);
        let mut body = vec![0; usize::try_from(len - 1).unwrap()];
        self.stream.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    async fn req(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, None).await
    }

    async fn mutation(&mut self, op: &str, args: Value, id: Uuid) -> Value {
        self.call(op, args, Some(id)).await
    }

    /// Turns the LAN listener on, which the fixture binds to loopback, and gives its address.
    /// Another socket can take the free port before the core does, so the core's word that this
    /// very port is in use gets another one, a few times. Any other answer fails at once and is
    /// printed with the core's reason.
    async fn listen_on_lan(&mut self) -> SocketAddr {
        let mut tries_left = 5;
        loop {
            tries_left -= 1;
            let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let address = free.local_addr().unwrap();
            drop(free);
            let args = json!({"enabled":true,"port":address.port()});
            let lan = self.req("lan.configure", args).await;
            let status = ok(&lan);
            if status["state"] == "listening" {
                return address;
            }
            let taken = status["failure"] == "port_in_use" && status["port"] == address.port();
            assert!(taken && tries_left > 0, "{tries_left} tries left: {lan}");
        }
    }

    async fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        self.id += 1;
        let mut request = json!({"t":"req","id":self.id,"op":op,"args":args});
        if let Some(op_id) = op_id {
            request["op_id"] = json!(op_id);
        }
        self.send(&request).await;
        tokio::time::timeout(BOUND, async {
            loop {
                let frame = self.read_frame().await;
                if frame["t"] == "evt"
                    && let Some(events) = &mut self.pending_events
                {
                    events.push_back(frame);
                    continue;
                }
                assert!(
                    frame["t"] == "res" && frame["id"] == self.id,
                    "{op}: expected response id {}, received {frame}",
                    self.id
                );
                return frame;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{op}: timed out waiting for response id {}", self.id))
    }
}

#[tokio::test]
#[should_panic(
    expected = r#"terminal.list: expected response id 1, received {"data":{"terminal":{"id":"worker","limit_goes_on":false}},"ev":1,"name":"terminal.updated","sub":1,"t":"evt"}"#
)]
async fn control_call_names_the_operation_and_full_foreign_frame() {
    let (local, remote) = tokio::io::duplex(4096);
    let mut client = Client::new(local);
    let mut server = Client::new(remote);
    server
        .send(&json!({
            "data": {"terminal": {"id": "worker", "limit_goes_on": false}},
            "ev": 1, "name": "terminal.updated", "sub": 1, "t": "evt"
        }))
        .await;
    server
        .send(&json!({"t":"res","id":1,"ok":true,"ev":1,"result":{"terminals":[]}}))
        .await;
    client.req("terminal.list", json!({})).await;
}

#[tokio::test]
async fn subscribed_control_call_keeps_events_before_its_reply_in_order() {
    let (local, remote) = tokio::io::duplex(4096);
    let mut client = Client::new(local);
    let mut server = Client::new(remote);
    client.keep_events();
    let event = |ev, answer: Value| {
        json!({
            "t": "evt", "sub": 1, "ev": ev, "name": "terminal.updated",
            "data": {"terminal": {"id": "worker", "limit_goes_on": answer}}
        })
    };
    let first = event(1, Value::Null);
    let second = event(2, json!(false));
    let later = event(3, json!(true));
    let reply = json!({"t":"res","id":1,"ok":true,"ev":2,"result":{"terminals":[]}});
    for frame in [&first, &second, &reply, &later] {
        server.send(frame).await;
    }
    assert_eq!(client.req("terminal.list", json!({})).await, reply);
    assert_eq!(client.read().await, first);
    assert_eq!(client.read().await, second);
    assert_eq!(client.read().await, later);
}

fn ok(response: &Value) -> &Value {
    assert_eq!(response["ok"], true, "{response}");
    &response["result"]
}

fn reason(response: &Value, expected: &str) {
    assert_eq!(response["error"]["code"], "permission_denied", "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], expected,
        "{response}"
    );
}

#[test]
fn hook_status_is_quiet_but_other_refusals_name_the_reason_and_caller() {
    use crate::wire::common::{AuthScheme, Principal, PrincipalKind};

    let core = Core::start(FakeContainment::Session);
    let service = core.service();
    let file = tempfile::NamedTempFile::new().unwrap();
    let writer = file.reopen().unwrap();
    let subscriber = crate::log::subscriber(tracing::level_filters::LevelFilter::WARN, move || {
        writer.try_clone().unwrap()
    });
    let person = ipc::owner_principal(AuthScheme::Peer);
    let role_id = Uuid::now_v7().to_string();
    let hook = Principal {
        kind: PrincipalKind::Role,
        role_id: Some(role_id.clone()),
        ..person.clone()
    };
    tracing::subscriber::with_default(subscriber, || {
        let (connection, _) = service.hub.attach();
        for (id, principal, op) in [
            (1, &hook, "core.status"),
            (2, &hook, "role.list"),
            (3, &person, crate::wire::agents::PROMPT_CONTEXT_OP),
        ] {
            let frame = json!({"t":"req","id":id,"op":op,"args":{}});
            let call = service
                .decode_call(
                    frame,
                    ipc::Features {
                        agents: true,
                        control: true,
                        ..ipc::Features::default()
                    },
                    false,
                )
                .unwrap();
            service.hub.begin_request(connection, id);
            service.dispatch(
                connection,
                principal,
                &super::callers::Binding::default(),
                call,
            );
            let output = service.hub.next(connection).unwrap();
            reason(
                &serde_json::from_str(output.text().unwrap()).unwrap(),
                "capability_required",
            );
        }
        service.hub.detach(connection);
    });
    let log = fs::read_to_string(file.path()).unwrap();
    assert!(!log.contains("op=core.status"), "{log}");
    assert!(!log.contains(&role_id), "{log}");
    for (op, caller) in [
        ("role.list", "hook"),
        (crate::wire::agents::PROMPT_CONTEXT_OP, "person"),
    ] {
        let warning = log
            .lines()
            .find(|line| line.contains(&format!("op={op}")))
            .unwrap_or_else(|| panic!("missing warning for {op}: {log}"));
        assert!(
            warning.contains("WARN") && warning.contains("code=permission_denied"),
            "{warning}"
        );
        assert!(
            warning.contains(&format!("caller={caller}"))
                && warning.contains("reason=capability_required"),
            "{warning}"
        );
    }
}

fn control_file(launch: &Launch) -> PathBuf {
    launch
        .env
        .get(OsStr::new("ADE_CONTROL_FILE"))
        .map(PathBuf::from)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_starting_a_lead_sees_the_granted_rights() {
    let core = Core::start_with_claude_managed_settings(account_plan::SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account,"overage":"none"}),
        )
        .await);
    let mut printed = Vec::new();
    for (project_key, lead_rights) in [("with-default", false), ("with-lead", true)] {
        let project = core.project(project_key);
        let (_, pm_process) = core
            .launch(&mut owner, &project, &account, "pm", "pm")
            .await;
        let (mut pm, welcome) = core.capability(&pm_process).await;
        assert_eq!(welcome["principal"]["set"], "pm", "{welcome}");
        let mut args = json!({"project_id":project,"role":{"key":"lead","title":"Lead"},
            "client":"claude_code","account_id":account,"cwd":{"kind":"project"}});
        if lead_rights {
            args["control"] = json!({"set":"lead"});
        }
        let mut response = pm
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        if lead_rights {
            assert_eq!(response["error"]["code"], "approval_required", "{response}");
            let id = &response["error"]["details"]["approval_id"];
            ok(&owner
                .req(
                    "control.approval.decide",
                    json!({"approval_id":id,"decision":"approve"}),
                )
                .await);
            pm.id += 1;
            pm.send(
                &json!({"t":"req","id":pm.id,"op":"agent.start","op_id":Uuid::now_v7(),
                "approval":{"approval_id":id},"args":args}),
            )
            .await;
            response = pm.read().await;
        }
        let role = &ok(&response)["role"];
        assert_eq!(
            role["control"]["set"],
            if lead_rights { "lead" } else { "worker" },
            "{role}"
        );
        printed.push(crate::cli::start_rights(role));
        core.launches.recv_timeout(BOUND).unwrap();
    }
    assert_eq!(
        printed,
        [
            "Rights: worker\nThe role key gives no rights. For lead rights, remove the role and start it with --as lead.\n",
            "Rights: lead\n",
        ]
    );
}

fn read_proof(launch: &Launch) -> String {
    fs::read_to_string(control_file(launch)).unwrap()
}

fn stop(launch: &Value) -> Value {
    json!({"role_id": launch["role"]["id"], "expect_generation": launch["terminal"]["generation"], "grace_ms": 0})
}

fn report(launch: &Value, session: &str, transcript: &std::path::Path) -> Value {
    let payload = json!({"session_id":session,"transcript_path":transcript,"hook_event_name":"SessionStart","source":"startup"});
    json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":launch["terminal"]["id"], "generation":launch["terminal"]["generation"],
        "source":"claude_hook", "event":"SessionStart", "payload":payload, "truncated":false, "payload_bytes":payload.to_string().len()
    }})
}

/// How a closing connection holds the store. In WAL mode only the exclusive locking mode keeps
/// readers out too.
const CLOSING: &str = "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;";
/// How a connection in the middle of a write holds it: others can still read.
const WRITING: &str = "BEGIN IMMEDIATE;";

fn hold_store(store: &Path, lock: &str) -> Connection {
    let held = Connection::open(store).unwrap();
    held.busy_timeout(BOUND).unwrap();
    held.execute_batch(lock).unwrap();
    held
}

/// A core that was ready once and has stopped, and its store.
async fn stopped_core() -> (Core, PathBuf) {
    let mut core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let store = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ade.sqlite3");
    stop_core(&mut core);
    (core, store)
}

fn stop_core(core: &mut Core) {
    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
}

fn start_again(core: &mut Core) {
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let (service, thread) = Core::serve(core.machine.another_instance(), &bin, None, false, None);
    core.service = service;
    core.thread = Some(thread);
}

async fn start_reaches(core: &Core, step: &str, within: Duration) {
    let reached = tokio::time::timeout(within, async {
        while !core.start_steps().contains(&format!("{step} at ")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "no {step} in {within:?}: {}",
        core.start_steps()
    );
}

/// Event: the core starts again while the last connection of the one before it is still closing
/// or writing, and the store is free a second later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_started_on_a_held_store_opens_it_once_it_is_free() {
    let (mut core, store) = stopped_core().await;
    for lock in [CLOSING, WRITING] {
        let held = hold_store(&store, lock);
        start_again(&mut core);
        start_reaches(&core, "store.locked", BOUND).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let steps = core.start_steps();
        assert!(
            steps.starts_with("core Starting, store Opening; "),
            "{steps}"
        );
        // A window that connects meanwhile sees a core that is starting.
        let (mut window, welcome) = core.hello(core.owner_pid, None, FEATURES).await;
        assert_eq!(welcome["core"]["state"], "starting");
        let refused = window.req("project.list", json!({})).await;
        assert_eq!(refused["error"]["code"], "not_ready", "{refused}");

        drop(held);
        drop(core.owner().await);
        ok(&window.req("project.list", json!({})).await);
        drop(window);
        assert!(core.service().store_handle().is_some());
        let steps = core.start_steps();
        assert!(!steps.contains("core.degraded"), "{steps}");
        stop_core(&mut core);
    }
}

/// Event: another copy or program keeps the store open for longer than any core takes to close.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_held_beyond_the_bound_is_named_and_still_opens_without_a_restart() {
    let (mut core, store) = stopped_core().await;
    let held = hold_store(&store, CLOSING);
    let started = std::time::Instant::now();
    start_again(&mut core);
    start_reaches(&core, "core.degraded", HELD_STORE_BOUND + BOUND).await;
    assert!(started.elapsed() >= HELD_STORE_BOUND);
    let steps = core.start_steps();
    assert!(
        steps.starts_with("core Degraded, store Locked; "),
        "{steps}"
    );
    assert!(steps.contains(", store.locked at "), "{steps}");
    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let refused = window.req("project.list", json!({})).await;
    assert_eq!(refused["error"]["code"], "store_unavailable", "{refused}");
    assert_eq!(refused["error"]["details"], json!({"state": "locked"}));

    drop(held);
    drop(core.owner().await);
    ok(&window.req("project.list", json!({})).await);
    assert!(core.service().store_handle().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_or_newer_store_is_answered_without_a_wait() {
    let (mut core, store) = stopped_core().await;
    let bytes = fs::read(&store).unwrap();
    for state in ["Foreign", "StoreTooNew"] {
        if state == "Foreign" {
            fs::write(&store, vec![0x5a; bytes.len()]).unwrap();
        } else {
            fs::write(&store, &bytes).unwrap();
            Connection::open(&store)
                .unwrap()
                .pragma_update(None, "user_version", 1_000_000)
                .unwrap();
        }
        start_again(&mut core);
        start_reaches(&core, "core.degraded", BOUND).await;
        let steps = core.start_steps();
        assert!(
            steps.starts_with(&format!("core Degraded, store {state}; ")),
            "{steps}"
        );
        assert!(steps.contains(", store.failed at "), "{steps}");
        assert!(!steps.contains("store.locked"), "{steps}");
        stop_core(&mut core);
    }
}

/// Event: an agent of another program runs a command of its session while something holds the
/// store. A proof that the store never knew gets the same answer, so it tells a stranger nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_store_answers_every_session_alike_and_an_open_one_as_before() {
    use sha2::{Digest, Sha256};

    const KNOWN: &str = "ZGVzaw==";
    const UNKNOWN: &str = "c3RyYW5nZXI=";

    async fn answer(core: &Core, proof: &str) -> Value {
        let auth = json!({"scheme":"cli-approval","proof":proof});
        core.hello(core.owner_pid, Some(auth), FEATURES).await.1
    }

    let mut core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let project = core.project("team");
    let digest = Sha256::digest(KNOWN.as_bytes());
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                "desk",
                project,
                "lead",
                digest.as_slice(),
                now(),
                now() + 60_000
            ],
        )
        .unwrap();
    let store = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ade.sqlite3");
    stop_core(&mut core);

    let held = hold_store(&store, CLOSING);
    start_again(&mut core);
    start_reaches(&core, "store.locked", BOUND).await;
    for proof in [KNOWN, UNKNOWN] {
        assert_eq!(
            answer(&core, proof).await,
            json!({
                "t":"bye", "code":"not_ready", "message":"The core is starting",
                "reconnect_after_ms":250, "details":{"retry_after_ms":100}
            })
        );
    }

    drop(held);
    drop(core.owner().await);
    let welcome = answer(&core, KNOWN).await;
    assert_eq!(welcome["principal"]["session"], "desk", "{welcome}");
    assert_eq!(
        answer(&core, UNKNOWN).await,
        json!({
            "t":"bye", "code":"unauthenticated", "message":"Authentication failed",
            "reconnect_after_ms":null, "details":{"reason":"session_unknown"}
        })
    );
    stop_core(&mut core);

    fs::write(&store, vec![0x5a; 4096]).unwrap();
    start_again(&mut core);
    start_reaches(&core, "core.degraded", BOUND).await;
    for proof in [KNOWN, UNKNOWN] {
        assert_eq!(
            answer(&core, proof).await,
            json!({
                "t":"bye", "code":"store_unavailable", "message":"The store is unavailable",
                "reconnect_after_ms":null, "details":{"state":"foreign"}
            })
        );
    }
}

/// Before the bound and after it, when the next try is seconds away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_the_wait_for_a_held_store_at_once() {
    let (mut core, store) = stopped_core().await;
    let _held = hold_store(&store, CLOSING);
    for step in ["store.locked", "core.degraded"] {
        start_again(&mut core);
        start_reaches(&core, step, HELD_STORE_BOUND + BOUND).await;
        stop_core(&mut core);
        let steps = core.start_steps();
        assert!(steps.contains(", store.closed at "), "{steps}");
        assert!(!steps.contains("requests.drain_timeout"), "{steps}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_peer_reports_and_capabilities_end_with_the_generation() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let other = core.project("other");
    let account = core.account(&mut owner).await;
    let (lead, launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let (foreign, foreign_launch) = core
        .launch(&mut owner, &other, &account, "lead", "lead")
        .await;
    let proof = read_proof(&launch);
    assert_eq!(proof.len(), 44);
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        use ade_platform::fixture_fs::file_mode;
        let file = control_file(&launch);
        assert_eq!(file_mode(&file).unwrap(), 0o600);
        assert_eq!(file_mode(file.parent().unwrap()).unwrap(), 0o700);
    }
    assert!(launch.env.names().all(|name| {
        !launch
            .env
            .get(name)
            .unwrap()
            .to_string_lossy()
            .contains(&proof)
    }));
    let cli = core.service().platform.paths.dirs().data.join("bin/ade");
    assert_eq!(launch.env.get(OsStr::new("ADE_CLI")), Some(cli.as_os_str()));
    assert_eq!(
        std::env::split_paths(launch.env.get(OsStr::new("PATH")).unwrap())
            .next()
            .as_deref(),
        cli.parent()
    );

    for auth in [None, Some(json!({"scheme":"peer"}))] {
        let (mut peer, welcome) = core.hello(launch.pid, auth, FEATURES).await;
        assert_eq!(welcome["principal"]["via"], "peer");
        assert_eq!(welcome["principal"]["kind"], "role");
        assert_eq!(welcome["grants"][0]["ops"], json!(["adapter.report"]));
        reason(
            &peer
                .mutation("agent.stop", stop(&foreign), Uuid::now_v7())
                .await,
            "capability_required",
        );
        let transcript = core.root.path().join("conversation.jsonl");
        peer.send(&report(&lead, &launch.session, &transcript))
            .await;
        peer.send(&report(&foreign, &launch.session, &transcript))
            .await;
        reason(
            &peer.req("core.status", json!({})).await,
            "capability_required",
        );
    }
    {
        let trace = core.trace.0.lock().unwrap();
        assert!(
            trace
                .iter()
                .any(|event| event.stage == Stage::Core("adapter.report.accepted"))
        );
        assert!(
            trace.iter().any(
                |event| event.stage == Stage::Core("adapter.report.refused.foreign_generation")
            )
        );
        assert!(trace.iter().any(|event| matches!(
            &event.stage,
            Stage::ControlRefused { op, reason, .. }
                if op == "agent.stop" && reason == "capability_required"
        )));
        assert!(!trace.iter().any(|event| matches!(
            &event.stage,
            Stage::ControlRefused { op, .. } if op == "core.status"
        )));
        assert!(!format!("{trace:?}").contains(&proof));
    }
    let (_, bye) = core
        .hello(launch.pid, Some(json!({"scheme":"cli-approval"})), FEATURES)
        .await;
    assert_eq!(bye["details"]["reason"], "capability_required");
    let (_, wrong) = core
        .hello(
            launch.pid,
            Some(json!({"scheme":"role-capability","proof":read_proof(&foreign_launch)})),
            FEATURES,
        )
        .await;
    assert_eq!(wrong["details"]["reason"], "capability_unknown");
    let (mut role, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["generation"], 1);
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("tasks"))
    );
    let response = role.req("control.context", json!({})).await;
    assert_eq!(ok(&response)["role"]["id"], lead["role"]["id"]);

    ok(&owner
        .mutation("agent.stop", stop(&lead), Uuid::now_v7())
        .await);
    assert_eq!(role.read().await["code"], "capability_revoked");
    assert!(!control_file(&launch).exists());
    let (next, spawned) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    assert_eq!(next["terminal"]["generation"], 2);
    let (_, bye) = core
        .hello(
            core.owner_pid,
            Some(json!({"scheme":"role-capability","proof":proof})),
            FEATURES,
        )
        .await;
    assert_eq!(bye["details"]["reason"], "capability_unknown");
    let (_, next_welcome) = core.capability(&spawned).await;
    assert_eq!(next_welcome["principal"]["generation"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teams_and_receipts_follow_the_role_across_generations() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (lead_a, launch_a) = core
        .launch(&mut owner, &project, &account, "a", "lead")
        .await;
    let (lead_b, launch_b) = core
        .launch(&mut owner, &project, &account, "b", "lead")
        .await;
    let (mut a, _) = core.capability(&launch_a).await;
    let (mut b, _) = core.capability(&launch_b).await;
    // CT-4 adds approvals. Supply the owner's existing project consent for this fixture.
    ok(&owner
        .req(
            "control.overage.set",
            json!({"project_id":project,"account_id":account,"allowed":true}),
        )
        .await);
    let (worker_a, _) = core
        .launch(&mut a, &project, &account, "worker-a", "worker")
        .await;
    let (worker_b, _) = core
        .launch(&mut b, &project, &account, "worker-b", "worker")
        .await;
    reason(
        &a.mutation("agent.stop", stop(&worker_b), Uuid::now_v7())
            .await,
        "outside_scope",
    );
    reason(
        &b.mutation("agent.stop", stop(&worker_a), Uuid::now_v7())
            .await,
        "outside_scope",
    );
    reason(
        &a.mutation("agent.stop", stop(&lead_a), Uuid::now_v7())
            .await,
        "self",
    );
    reason(&a.req("usage.limits", json!({})).await, "outside_scope");
    reason(&a.req("role.list", json!({})).await, "outside_scope");

    let remove = json!({"role_id":worker_a["role"]["id"]});
    let id = Uuid::now_v7();
    let removed = ok(&a.mutation("role.remove", remove.clone(), id).await).clone();
    ok(&owner
        .mutation("agent.stop", stop(&lead_a), Uuid::now_v7())
        .await);
    let (_, launch_a) = core
        .launch(&mut owner, &project, &account, "a", "lead")
        .await;
    let (mut a, _) = core.capability(&launch_a).await;
    assert_eq!(
        ok(&a.mutation("role.remove", remove.clone(), id).await),
        &removed
    );
    reason(
        &b.mutation("role.remove", remove.clone(), id).await,
        "outside_scope",
    );
    reason(
        &b.req("operation.get", json!({"op_id":id})).await,
        "outside_scope",
    );
    assert_eq!(
        ok(&a.req("operation.get", json!({"op_id":id})).await)["operation"]["result"],
        removed
    );

    // With their respective starters removed, the two live leads can stop either worker.
    let (former, former_launch) = core
        .launch(&mut owner, &project, &account, "former", "lead")
        .await;
    let (mut former_client, _) = core.capability(&former_launch).await;
    let (orphan_a, _) = core
        .launch(&mut former_client, &project, &account, "orphan-a", "worker")
        .await;
    let (orphan_b, _) = core
        .launch(
            &mut former_client,
            &project,
            &account,
            "orphan-b",
            "reviewer",
        )
        .await;
    ok(&owner
        .mutation(
            "role.remove",
            json!({"role_id":former["role"]["id"]}),
            Uuid::now_v7(),
        )
        .await);
    ok(&a
        .mutation("agent.stop", stop(&orphan_a), Uuid::now_v7())
        .await);
    ok(&b
        .mutation("agent.stop", stop(&orphan_b), Uuid::now_v7())
        .await);
    ok(&owner
        .req(
            "role.set_control",
            json!({"role_id":lead_b["role"]["id"],"set":"worker"}),
        )
        .await);
    reason(
        &b.mutation("agent.stop", stop(&worker_b), Uuid::now_v7())
            .await,
        "not_in_set",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_containment_withdraws_control_and_keeps_owner_launches() {
    let core = Core::start(FakeContainment::Session);
    let mut owner = core.owner().await;
    let (_, welcome) = core.hello(core.owner_pid, None, FEATURES).await;
    assert!(
        !welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("control"))
    );
    let response = owner.req("core.status", json!({})).await;
    let status = &ok(&response)["control"];
    let cause = if ade_platform::host_os() == ade_platform::HostOs::Linux {
        "no_containment"
    } else {
        "platform"
    };
    assert_eq!(status, &json!({"available":false,"cause":cause}));
    let availability_events = core
        .trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event.stage {
            Stage::ControlAvailability { cause } => Some(cause),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(availability_events, [Some(cause)]);
    for auth in [
        json!({"scheme":"role-capability","proof":"AAAA"}),
        json!({"scheme":"cli-approval"}),
    ] {
        let (_, bye) = core.hello(core.owner_pid, Some(auth), FEATURES).await;
        assert_eq!(
            bye["details"],
            json!({"reason":"control_unavailable","cause":cause})
        );
    }
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let started = owner.mutation("agent.start", json!({
        "project_id":project,"role":{"key":"worker","title":"Worker"},"client":"claude_code","account_id":account
    }), Uuid::now_v7()).await;
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    assert!(launch.env.get(OsStr::new("ADE_CONTROL_FILE")).is_none());
    let tab = &ok(&started)["terminal"];
    let dir = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("agents")
        .join(tab["id"].as_str().unwrap())
        .join("1");
    assert!(dir.is_dir());
    assert!(!dir.join("control").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_session_and_role_get_task_grants_in_their_project() {
    use sha2::{Digest, Sha256};
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let foreign = core.project("other");
    let account = core.account(&mut owner).await;
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let (mut role, role_welcome) = core.capability(&launch).await;
    let digest = Sha256::digest(b"c2Vzc2lvbg==");
    let db = core.db();
    db.execute(
        "INSERT INTO control_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            "lead-desk",
            project,
            "lead",
            digest.as_slice(),
            now(),
            now() + 60_000
        ],
    )
    .unwrap();
    let auth = json!({"scheme":"cli-approval","proof":"c2Vzc2lvbg=="});
    let (mut session, welcome) = core
        .hello(core.owner_pid, Some(auth.clone()), FEATURES)
        .await;
    assert_eq!(welcome["principal"]["session"], "lead-desk");
    assert_eq!(welcome["principal"]["set"], "lead");
    assert_eq!(role_welcome["features"], welcome["features"]);
    assert!(
        !welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("create_project"))
    );
    let response = session.req("control.context", json!({})).await;
    assert_eq!(ok(&response)["project"]["id"], project);
    for client in [&mut role, &mut session] {
        ok(&client.req("task.list", json!({"project_id":project})).await);
        reason(
            &client.req("task.list", json!({"project_id":foreign})).await,
            "outside_scope",
        );
    }
    let created = session
        .mutation(
            "task.create",
            json!({"project_id":project,"title":"Review grants","kind":"implementation"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let updated = session
        .mutation(
            "task.update",
            json!({"task_id":task,"title":"Review caller grants"}),
            Uuid::now_v7(),
        )
        .await;
    ok(&updated);
    reason(
        &role
            .mutation(
                "task.update",
                json!({"task_id":task,"title":"Out of chain"}),
                Uuid::now_v7(),
            )
            .await,
        "outside_scope",
    );

    db.execute(
        "UPDATE control_sessions SET expires_at = ?1 WHERE name = 'lead-desk'",
        [now() - 1],
    )
    .unwrap();
    assert_eq!(session.read().await["code"], "session_expired");
    let (_, bye) = core.hello(core.owner_pid, Some(auth), FEATURES).await;
    assert_eq!(bye["details"]["name"], "lead-desk");
    let (mut outside, _) = core
        .hello(
            core.owner_pid,
            Some(json!({"scheme":"cli-approval"})),
            FEATURES,
        )
        .await;
    ok(&outside
        .req("task.list", json!({"project_id":foreign}))
        .await);
    reason(
        &outside
            .mutation(
                "task.create",
                json!({"project_id":project,"title":"Outside","kind":"implementation"}),
                Uuid::now_v7(),
            )
            .await,
        "owner_only",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_without_control_receive_filtered_events_and_receipts() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let (mut legacy, _) = core
        .hello(core.owner_pid, None, &["agents", "accounts"])
        .await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    ok(&legacy
        .req("events.subscribe", json!({"topics":["roles","operations"]}))
        .await);
    let op_id = Uuid::now_v7();
    let response = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project,"account_id":account,"client":"claude_code",
                "role":{"key":"lead","title":"Lead"},
            }),
            op_id,
        )
        .await;
    assert_eq!(ok(&response)["role"]["control"]["set"], "lead");

    tokio::time::timeout(BOUND, async {
        let mut saw_role = false;
        let mut saw_receipt = false;
        while !(saw_role && saw_receipt) {
            let event = legacy.read().await;
            match event["name"].as_str() {
                Some("role.added" | "role.updated") => {
                    assert!(event["data"]["role"].get("control").is_none());
                    saw_role = true;
                }
                Some("operation.updated") if event["data"]["operation"]["state"] == "succeeded" => {
                    assert!(event["data"]["operation"]["result"]["role"].is_object());
                    assert!(
                        event["data"]["operation"]["result"]["role"]
                            .get("control")
                            .is_none()
                    );
                    saw_receipt = true;
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    let response = legacy.req("operation.get", json!({"op_id":op_id})).await;
    let role = &ok(&response)["operation"]["result"]["role"];
    assert!(role.is_object());
    assert!(role.get("control").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delegated_role_sandbox_authority_is_target_scoped_and_cannot_change_self() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (pm, process) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let (child, _) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let (mut caller, welcome) = core.capability(&process).await;
    assert!(welcome["grants"].as_array().unwrap().iter().any(|grant| {
        grant["ops"]
            .as_array()
            .unwrap()
            .contains(&json!("role.set_sandbox"))
    }));
    let preference =
        |target: &Value, mode: &str| json!({"role_id":target["role"]["id"],"sandbox":mode});
    reason(
        &caller
            .req("role.set_sandbox", preference(&pm, "worktree"))
            .await,
        "self",
    );
    reason(
        &caller
            .mutation(
                "agent.start",
                json!({"project_id":project,"role":{"key":"pm","title":"PM"},
        "client":"claude_code","sandbox":"off"}),
                Uuid::now_v7(),
            )
            .await,
        "self",
    );
    assert_eq!(
        ok(&caller
            .req("role.set_sandbox", preference(&child, "worktree"))
            .await)["role"]["sandbox"],
        "worktree"
    );
    assert_eq!(
        ok(&caller
            .req("role.set_sandbox", preference(&child, "off"))
            .await)["role"]["sandbox"],
        "off"
    );
    ok(&caller
        .req("role.set_sandbox", preference(&child, "worktree"))
        .await);
    ok(&owner
        .req("role.set_sandbox", preference(&child, "worktree"))
        .await);
    reason(
        &caller
            .req("role.set_sandbox", preference(&child, "off"))
            .await,
        "sandbox_set_by_owner",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_grants_follow_the_delegated_set_and_start_scope() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account,"overage":"none"}),
        )
        .await);
    let (pm, pm_process) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let (lead, lead_process) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let (duty, duty_process) = core
        .launch(&mut owner, &project, &account, "duty", "duty")
        .await;
    let (owner_worker, _) = core
        .launch(&mut owner, &project, &account, "owner-worker", "worker")
        .await;
    let (mut pm_client, _) = core.capability(&pm_process).await;
    let (mut lead_client, _) = core.capability(&lead_process).await;
    let (mut duty_client, _) = core.capability(&duty_process).await;
    let (worker, _) = core
        .launch(
            &mut lead_client,
            &project,
            &account,
            "lead-worker",
            "worker",
        )
        .await;
    let set = |target: &Value, mode: &str| json!({"role_id":target["role"]["id"],"sandbox":mode});

    for target in [&lead, &duty] {
        reason(
            &pm_client
                .req("role.set_sandbox", set(target, "worktree"))
                .await,
            "outside_scope",
        );
    }
    reason(
        &lead_client
            .req("role.set_sandbox", set(&owner_worker, "worktree"))
            .await,
        "outside_scope",
    );
    ok(&lead_client
        .req("role.set_sandbox", set(&worker, "worktree"))
        .await);
    ok(&pm_client
        .req("role.set_sandbox", set(&worker, "worktree"))
        .await);
    reason(
        &pm_client.req("role.set_sandbox", set(&worker, "off")).await,
        "sandbox_set_by_other",
    );
    ok(&lead_client
        .req("role.set_sandbox", set(&worker, "off"))
        .await);
    reason(
        &duty_client
            .mutation(
                "agent.relaunch",
                json!({
                    "role_id":pm["role"]["id"], "expect_generation":1, "session":"resume",
                    "recovery_revision":1, "sandbox":"off",
                }),
                Uuid::now_v7(),
            )
            .await,
        "not_in_set",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_phone_can_use_the_sandbox_preference_and_launch_arguments() {
    use std::net::TcpStream;
    use tungstenite::{
        Message, client,
        client::IntoClientRequest,
        http::{HeaderValue, header},
    };

    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, pm_process) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&pm_process).await;

    let address = owner.listen_on_lan().await;
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let connect = |auth: Value| {
        let stream = TcpStream::connect_timeout(&address, BOUND).unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        stream.set_write_timeout(Some(BOUND)).unwrap();
        let mut request = format!("ws://{address}/core")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_str(&format!("http://{address}")).unwrap(),
        );
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        let mut socket = client(request, stream).expect("WebSocket upgrade").0;
        let hello = json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"phone-fixture","version":"1"},"features":["agents","control"],"auth":auth});
        socket
            .send(Message::Text(hello.to_string().into()))
            .unwrap();
        let welcome: Value =
            serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(welcome["t"], "welcome");
        (socket, welcome)
    };
    let call = |socket: &mut tungstenite::WebSocket<TcpStream>, id, op, args, mutate| {
        let mut request = json!({"t":"req","id":id,"op":op,"args":args});
        if mutate {
            request["op_id"] = json!(Uuid::now_v7());
        }
        socket
            .send(Message::Text(request.to_string().into()))
            .unwrap();
        serde_json::from_str::<Value>(socket.read().unwrap().to_text().unwrap()).unwrap()
    };

    let (mut pairing, welcome) = connect(json!({"scheme":"phone-pairing"}));
    assert_eq!(welcome["principal"]["kind"], "pairing");
    let pair = call(
        &mut pairing,
        1,
        "device.pair",
        json!({"code":code,"name":"Fixture phone"}),
        false,
    );
    let proof = pair["result"]["token"]
        .as_str()
        .expect("pairing produced a token");
    let (mut phone, welcome) = connect(json!({"scheme":"phone-session","proof":proof}));
    assert_eq!(welcome["principal"]["kind"], "phone");
    let status = call(&mut phone, 1, "core.status", json!({}), false);
    assert_eq!(
        ok(&status)["sandbox"]["worktree"],
        ok(&owner.req("core.status", json!({})).await)["sandbox"]["worktree"]
    );

    let start = call(
        &mut phone,
        2,
        "agent.start",
        json!({
            "project_id":project,"role":{"key":"phone-worker","title":"Phone worker"},
            "client":"claude_code","account_id":account,"sandbox":"off",
        }),
        true,
    );
    let first = ok(&start);
    let role = &first["role"]["id"];
    assert_eq!(first["terminal"]["agent"]["sandbox"], "off");
    let set = call(
        &mut phone,
        3,
        "role.set_sandbox",
        json!({"role_id":role,"sandbox":"worktree"}),
        false,
    );
    assert_eq!(ok(&set)["role"]["sandbox"], "worktree");
    reason(
        &pm.req("role.set_sandbox", json!({"role_id":role,"sandbox":"off"}))
            .await,
        "sandbox_set_by_owner",
    );

    let mut replace =
        json!({"role_id":role,"expect_generation":1,"session":"new","sandbox":"worktree"});
    let refused = call(&mut phone, 4, "agent.relaunch", replace.clone(), true);
    assert_eq!(refused["error"]["admitted"], false);
    assert_eq!(
        refused["error"]["code"],
        if ade_platform::host_os() == ade_platform::HostOs::Linux {
            "spawn_failed"
        } else {
            "unsupported"
        }
    );
    replace["sandbox"] = json!("off");
    let relaunched = call(&mut phone, 5, "agent.relaunch", replace, true);
    assert_eq!(ok(&relaunched)["role"]["sandbox"], "off");
    assert_eq!(ok(&relaunched)["terminal"]["generation"], 2);
    assert_eq!(ok(&relaunched)["terminal"]["agent"]["sandbox"], "off");
}
