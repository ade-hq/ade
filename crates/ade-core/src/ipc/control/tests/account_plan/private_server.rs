//! A generation ends with its private server, whatever ends it (adapters.md 6). Only an OpenCode
//! launch starts such a server and no real OpenCode runs here, so a running role gets one.
use ade_platform::{
    Containment, ExitStatus, LaunchSpec, Members, PipedStdio, PlatformError, ProcessIdentity,
    ProcessTree, RecordedTree, Signal, StopReport, UnitState,
};
use rusqlite::OptionalExtension;

use super::*;
use crate::{agents::opencode::server::Lease, pty::tests_hook};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Stop,
    Exit,
    Kill,
    Restart,
    CoreStop,
}

const WAYS: [Way; 5] = [Way::Stop, Way::Exit, Way::Kill, Way::Restart, Way::CoreStop];

#[derive(Default)]
struct Watched {
    /// The server does not go when it is told to.
    stays: AtomicBool,
    /// Its processes can no longer be recorded.
    unreadable: AtomicBool,
    /// Whether its generation had ended already when it was told to go.
    late: Mutex<Option<bool>>,
    /// A test can observe the right while the server is still being asked to end.
    ending: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl Watched {
    /// The server was told to go, and its generation had not ended by then.
    fn in_time(&self) -> bool {
        *self.late.lock().unwrap() == Some(false)
    }
}

struct Server {
    tree: Box<dyn ProcessTree>,
    watched: Arc<Watched>,
    db: PathBuf,
    project: String,
}

impl Server {
    fn stays(&self) -> bool {
        self.watched.stays.load(Ordering::SeqCst)
    }
}

impl ProcessTree for Server {
    fn identity(&self) -> &ProcessIdentity {
        self.tree.identity()
    }

    fn containment(&self) -> &Containment {
        self.tree.containment()
    }

    fn members(&self) -> Result<Members, PlatformError> {
        self.tree.members()
    }

    fn signal(&self, signal: Signal) -> Result<(), PlatformError> {
        self.tree.signal(signal)
    }

    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError> {
        self.tree.try_wait()
    }

    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError> {
        if let Some((asked, release)) = self.watched.ending.lock().unwrap().take() {
            let _ = asked.send(());
            let _ = release.recv_timeout(BOUND);
        }
        if self.stays() {
            return Ok(None);
        }
        self.tree.wait(timeout)
    }

    fn unit(&self) -> Result<UnitState, PlatformError> {
        if self.stays() {
            return Ok(UnitState::Live { members: 1 });
        }
        self.tree.unit()
    }

    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError> {
        *self.watched.late.lock().unwrap() = Some(ended(&self.db, &self.project).is_some());
        if self.stays() {
            return Ok(StopReport {
                root: ExitStatus::Unknown,
                forced: true,
                unit: self.unit()?,
            });
        }
        self.tree.stop(first, grace)
    }

    fn record(&self) -> Result<RecordedTree, PlatformError> {
        if self.watched.unreadable.load(Ordering::SeqCst) {
            return Err(PlatformError::Unsupported {
                what: "process tree",
            });
        }
        self.tree.record()
    }
}

/// Once the project's first generation has ended: what may be left of it, and the root of the tree
/// that is recorded for the next core.
fn ended(db: &Path, project: &str) -> Option<(String, Option<u32>)> {
    let db = Connection::open(db).unwrap();
    db.busy_timeout(BOUND).unwrap();
    db.query_row(
        "SELECT g.survivors, json_extract(g.tree, '$.root.pid') FROM generations g
         JOIN terminals t ON t.id = g.terminal_id
         WHERE t.project_id = ?1 AND g.n = 1 AND g.ended_at IS NOT NULL",
        [project],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .unwrap()
}

fn database(core: &Core) -> PathBuf {
    let service = core.service();
    service.platform.paths.dirs().state.join("ade.sqlite3")
}

/// A server that ends at EOF as OpenCode's does, and its pid.
fn server(core: &Core, project: &str, stays: bool) -> (Lease, Arc<Watched>, u32) {
    let program = core.root.path().join("private-server");
    core.machine.register_program(
        &program,
        Arc::new(|ctx: ProcCtx, _| {
            while matches!(
                ctx.next_event(true, BOUND),
                Ok(Event::Input(_) | Event::Tick | Event::Resize(_))
            ) {}
        }),
    );
    let spec = LaunchSpec {
        program,
        args: vec![],
        cwd: core.root.path().canonicalize().unwrap(),
        env: Environment::new(),
        tag: "private-server".into(),
        sandbox: None,
    };
    let stdio = PipedStdio {
        stdin: true,
        stdout: false,
        stderr: false,
    };
    let child = core
        .service()
        .platform
        .processes
        .spawn_piped(&spec, stdio)
        .unwrap();
    let pid = child.tree.identity().pid;
    let watched = Arc::new(Watched::default());
    watched.stays.store(stays, Ordering::SeqCst);
    let tree = Box::new(Server {
        tree: child.tree,
        watched: watched.clone(),
        db: database(core),
        project: project.into(),
    });
    (Lease::new(child.stdin, tree).unwrap(), watched, pid)
}

/// A role whose session is verified, with a private server beside its tab.
struct Role {
    project: String,
    started: Value,
    launch: Launch,
    tab: Arc<dyn ProcessTree>,
    watched: Arc<Watched>,
    server: u32,
}

impl Role {
    async fn start(core: &Core, owner: &mut Client, account: &str, way: Way, stays: bool) -> Self {
        let project = core.project(&format!("{way:?}").to_lowercase());
        let (started, launch) = core
            .launch(owner, &project, account, "worker", "lead")
            .await;
        drop(verified_claude(core, &started["terminal"], &launch, false).await);
        let (lease, watched, server) = server(core, &project, stays);
        let terminal = started["terminal"]["id"].as_str().unwrap();
        let tab = tests_hook::give_server(&core.service().pty, terminal, lease);
        Self {
            project,
            started,
            launch,
            tab,
            watched,
            server,
        }
    }

    async fn resume(&self, owner: &mut Client) -> Value {
        let mut args = stop(&self.started);
        args["session"] = json!("resume");
        owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
    }

    /// End the generation. A restart has an answer of its own.
    async fn end(&self, core: &mut Core, owner: &mut Client, way: Way) -> Option<Value> {
        match way {
            Way::Stop => {
                let args = stop(&self.started);
                ok(&owner.mutation("agent.stop", args, Uuid::now_v7()).await);
            }
            // The fixture's client leaves by itself on this one.
            Way::Exit => self.tab.signal(Signal::Terminate).unwrap(),
            Way::Kill => self.tab.signal(Signal::Kill).unwrap(),
            Way::Restart => return Some(self.resume(owner).await),
            Way::CoreStop => {
                assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
                core.thread.take().unwrap().join().unwrap().unwrap();
            }
        }
        None
    }

    fn assert_resumed(&self, core: &Core, answer: &Value) {
        assert_eq!(ok(answer)["terminal"]["generation"], 2);
        assert_eq!(last_launch(core).session, self.launch.session);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_way_to_end_a_generation_leaves_its_private_server_behind() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    let db = database(&core);
    // Every way is looked at before any is judged, so one that fails does not hide the next.
    let mut seen = Vec::new();
    for way in WAYS {
        let role = Role::start(&core, &mut owner, &account, way, false).await;
        let answer = role.end(&mut core, &mut owner, way).await;
        let (survivors, _) = wait("the end of the generation", || ended(&db, &role.project)).await;
        let runs = core.machine.identity_of(role.server).is_some();
        seen.push((way, role.watched.in_time(), survivors, runs));
        if let Some(answer) = answer {
            role.assert_resumed(&core, &answer);
        }
    }
    assert_eq!(seen, WAYS.map(|way| (way, true, "none".to_owned(), false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_server_that_does_not_go_keeps_the_session() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    let db = database(&core);
    let mut seen = Vec::new();
    for way in WAYS {
        let role = Role::start(&core, &mut owner, &account, way, true).await;
        let answer = role.end(&mut core, &mut owner, way).await;
        let (survivors, tree) =
            wait("the end of the generation", || ended(&db, &role.project)).await;
        // The tab itself is gone: what is recorded for the next core is the server.
        let recorded = tree == Some(role.server);
        let held = survivors == "possible";
        seen.push((way, role.watched.in_time(), survivors, recorded));
        if way == Way::CoreStop {
            continue;
        }
        if !held {
            // A restart that was let through has started a client: the next role must not meet it.
            if let Some(answer) = answer {
                role.assert_resumed(&core, &answer);
            }
            continue;
        }
        let refused = match answer {
            Some(answer) => answer,
            None => role.resume(&mut owner).await,
        };
        assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
        assert_eq!(refused["error"]["details"]["reason"], "lease_held");
        assert_no_launch(&core);

        // It goes in the end, and the session is free.
        role.watched.stays.store(false, Ordering::SeqCst);
        let terminal = role.started["terminal"]["id"].as_str().unwrap();
        wait("the proof that nothing is left", || {
            let service = core.service();
            let store = service.store_handle().unwrap();
            let keys = [(terminal.to_owned(), 1)];
            service.pty.recheck(&service, &store, &keys).unwrap();
            (ended(&db, &role.project)?.0 == "none").then_some(())
        })
        .await;
        let resumed = role.resume(&mut owner).await;
        role.assert_resumed(&core, &resumed);
    }
    assert_eq!(
        seen,
        WAYS.map(|way| (way, true, "possible".to_owned(), true))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_core_asks_about_the_private_server_even_if_its_last_record_failed() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    let db = database(&core);
    let role = Role::start(&core, &mut owner, &account, Way::Stop, true).await;
    role.watched.unreadable.store(true, Ordering::SeqCst);
    role.end(&mut core, &mut owner, Way::Stop).await;
    let left = wait("the end of the generation", || ended(&db, &role.project)).await;
    // The tab is empty: its tree would free the session in the next core.
    assert_eq!(left, ("possible".to_owned(), Some(role.server)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_that_fails_ends_the_private_server_it_started() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    let db = database(&core);
    let mut seen = Vec::new();
    let mut expected = Vec::new();
    for (key, stays) in [("goes", false), ("stays", true)] {
        let project = core.project(key);
        let (lease, watched, pid) = server(&core, &project, stays);
        tests_hook::fail_after_server(&project, lease);
        let args = json!({
            "project_id": project, "role": {"key":"worker","title":"Worker"},
            "client": "claude_code", "account_id": account, "cwd": {"kind":"project"},
            "control": {"set":"lead"}
        });
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        assert_eq!(response["error"]["code"], "spawn_failed", "{response}");
        assert_no_launch(&core);
        let left = if stays {
            ("possible".to_owned(), Some(pid))
        } else {
            ("none".to_owned(), None)
        };
        seen.push((key, watched.in_time(), ended(&db, &project)));
        expected.push((key, true, Some(left)));
    }
    assert_eq!(seen, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_start_record_revokes_before_waiting_and_rechecks_the_held_server() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = core.account(&mut owner).await;
    let project = core.project("failed-record");
    let (lease, watched, pid) = server(&core, &project, true);
    let (asked, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *watched.ending.lock().unwrap() = Some((asked, released));
    tests_hook::give_server_before_record(&project, lease);

    let db = database(&core);
    core.db().execute_batch(
        "CREATE TRIGGER fixture_running_record BEFORE INSERT ON generations
         WHEN NEW.state = 'running' BEGIN SELECT RAISE(ABORT, 'fixture start record failure'); END;",
    ).unwrap();
    let args = json!({
        "project_id": project, "role": {"key":"worker","title":"Worker"},
        "client": "claude_code", "account_id": account, "cwd": {"kind":"project"},
        "control": {"set":"worker"}
    });
    let start =
        tokio::spawn(async move { owner.mutation("agent.start", args, Uuid::now_v7()).await });
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    waiting.recv_timeout(BOUND).unwrap();
    let revoked_before_wait = !control_file(&launch).exists();
    release.send(()).unwrap();
    let response = start.await.unwrap();
    assert_eq!(response["error"]["code"], "internal", "{response}");
    assert!(
        revoked_before_wait,
        "the right was live while the server was held"
    );
    assert_eq!(ended(&db, &project), Some(("possible".into(), Some(pid))));

    let terminal = launch
        .env
        .get(OsStr::new("ADE_TERMINAL_ID"))
        .unwrap()
        .to_str()
        .unwrap();
    let service = core.service();
    let store = service.store_handle().unwrap();
    let keys = [(terminal.to_owned(), 1)];
    watched.stays.store(false, Ordering::SeqCst);
    wait("the held server to be cleared", || {
        service.pty.recheck(&service, &store, &keys).unwrap();
        (ended(&db, &project)?.0 == "none").then_some(())
    })
    .await;
}
