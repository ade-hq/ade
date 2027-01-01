//! The core's launch poll and hook admission, with process facts supplied by the fixture.
use super::{role_profile::relaunch, *};
use crate::homes::codex_process::{Shape, platform_package, shape};

const CHILD: u32 = 100_001;
const NESTED: u32 = 100_002;
const SHELL: u32 = 100_003;

#[derive(Clone, Copy)]
enum NativePlace {
    Root,
    Child,
}

struct Process {
    stamp: ProcessStamp,
    program: PathBuf,
    children: Vec<u32>,
}

struct Processes {
    machine: Arc<FakeHandle>,
    launcher_program: PathBuf,
    native_program: PathBuf,
    visible: Mutex<HashMap<u32, Process>>,
}

impl Processes {
    fn launch_stamp(&self, pid: u32) -> ProcessStamp {
        let root = self.machine.identity_of(pid).expect("live launcher");
        ProcessStamp {
            pid,
            start: root.started.parse().unwrap(),
        }
    }

    fn expose(&self, root: ProcessStamp, place: NativePlace) -> ProcessStamp {
        let mut visible = self.visible.lock().unwrap();
        let (host, program, children) = match place {
            NativePlace::Root => (root, self.native_program.clone(), vec![]),
            NativePlace::Child => {
                let child = ProcessStamp {
                    pid: CHILD,
                    start: root.start + 1,
                };
                visible.insert(
                    child.pid,
                    Process {
                        stamp: child,
                        program: self.native_program.clone(),
                        children: vec![],
                    },
                );
                (child, self.launcher_program.clone(), vec![child.pid])
            }
        };
        visible.insert(
            root.pid,
            Process {
                stamp: root,
                program,
                children,
            },
        );
        host
    }

    fn nested_under(&self, host: ProcessStamp) -> ProcessStamp {
        let mut visible = self.visible.lock().unwrap();
        let shell = ProcessStamp {
            pid: SHELL,
            start: host.start + 1,
        };
        let nested = ProcessStamp {
            pid: NESTED,
            start: shell.start + 1,
        };
        visible.get_mut(&host.pid).unwrap().children.push(shell.pid);
        visible.insert(
            shell.pid,
            Process {
                stamp: shell,
                program: PathBuf::from("fixture-tool-shell"),
                children: vec![nested.pid],
            },
        );
        visible.insert(
            nested.pid,
            Process {
                stamp: nested,
                program: self.native_program.clone(),
                children: vec![],
            },
        );
        nested
    }

    /// The old process has exited and the OS now supplies another start time for the same PID.
    fn reuse(&self, stamp: ProcessStamp) -> ProcessStamp {
        let mut visible = self.visible.lock().unwrap();
        let process = visible.get_mut(&stamp.pid).unwrap();
        assert_eq!(process.stamp, stamp);
        process.stamp.start += 10;
        process.stamp
    }
}

impl Procs for Processes {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        self.visible
            .lock()
            .unwrap()
            .get(&pid)
            .map(|process| process.program.clone())
            .or_else(|| {
                self.machine
                    .identity_of(pid)
                    .map(|_| self.launcher_program.clone())
            })
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        self.visible
            .lock()
            .unwrap()
            .get(&pid)
            .map_or_else(Vec::new, |process| process.children.clone())
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        self.visible
            .lock()
            .unwrap()
            .get(&pid)
            .map(|process| process.stamp.start)
            .or_else(|| self.machine.identity_of(pid)?.started.parse().ok())
    }
}

struct Scene {
    core: Core,
    owner: Client,
    account: Account,
    started: Value,
    launches: mpsc::Receiver<Launch>,
    processes: Arc<Processes>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Npm,
    Wrapper,
    UnapprovedHooks,
    Resume,
}

impl Scene {
    async fn start(setup: Setup) -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let root = core.root.path().canonicalize().unwrap();
        let path_program = root.join("bin/codex");
        let package = root.join("node_modules/@openai/codex");
        let launcher = package.join("bin/codex.js");
        let (platform, triple) = platform_package().unwrap();
        let native = package
            .join("node_modules")
            .join(platform)
            .join("vendor")
            .join(triple)
            .join("bin")
            .join(
                if ade_platform::host_os() == ade_platform::HostOs::Windows {
                    "codex.exe"
                } else {
                    "codex"
                },
            );
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, "fixture native Codex executable").unwrap();
        let launcher_program = root.join("bin/node");
        fs::write(&launcher_program, "fixture launcher interpreter").unwrap();
        let processes = Arc::new(Processes {
            machine: core.machine.clone(),
            launcher_program,
            native_program: native.canonicalize().unwrap(),
            visible: Mutex::default(),
        });
        let service = core.service();
        service.set_test_codex_processes(processes.clone());
        let launches = fake_codex_at_version(&core, "0.177.0", |_, _| {}, {
            let processes = processes.clone();
            move |pid, resume| {
                if setup == Setup::Resume && !resume {
                    let root = processes.launch_stamp(pid);
                    processes.expose(root, NativePlace::Child);
                }
            }
        });
        if setup == Setup::Wrapper {
            fs::write(&path_program, "#!/bin/sh\n").unwrap();
            assert_eq!(shape(&path_program), Shape::Unresolved);
        } else {
            core.machine.move_program(&path_program, &launcher);
            fs::write(&launcher, "#!/usr/bin/env node\n").unwrap();
            fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
            assert_eq!(
                shape(&launcher),
                Shape::NpmLauncher(processes.native_program.clone())
            );
            service
                .ui_preference("codex_launcher", None, Some(json!(launcher)))
                .unwrap();
            assert_eq!(service.preferred_codex_launcher(), Some(launcher));
        }
        drop(service);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = if setup == Setup::UnapprovedHooks {
            Account::create_codex(&mut owner, "late-codex").await
        } else {
            Account::register(&core, &mut owner, "late-codex", AccountClient::Codex, false).await
        };
        account.catalogue(&["gpt-6.2-sol"]);
        let started = start_codex(&mut owner, &project, &account, "worker").await;
        Self {
            core,
            owner,
            account,
            started,
            launches,
            processes,
        }
    }

    fn terminal(&self) -> &Value {
        &self.started["terminal"]
    }

    fn binding(&self) -> Value {
        adapter(&self.core, self.terminal()).expect("running adapter")["binding"].clone()
    }

    async fn wait_for_timeout(&self) {
        wait(
            "the launch poll's launch_shape and hooks_pending notes",
            || {
                let binding = adapter(&self.core, self.terminal())?["binding"].clone();
                (note(&binding, "launch_shape") && note(&binding, "hooks_pending")).then_some(())
            },
        )
        .await;
        self.assert_pending();
    }

    #[track_caller]
    fn assert_pending(&self) {
        let binding = self.binding();
        assert_eq!(binding["session"]["verification"], "pending", "{binding}");
        assert!(note(&binding, "launch_shape"), "{binding}");
        assert!(note(&binding, "hooks_pending"), "{binding}");
    }

    async fn report(&self, launch: &Launch, host: ProcessStamp, thread: &str, source: &str) {
        // The core runs the normal IPC and binding paths. The fixture supplies the
        // host stamp that a real LocalPeer carries from the kernel connection.
        let (client, server) = tokio::io::duplex(65_536);
        let mut peer = Client::new(client);
        let connection = tokio::spawn(ipc::connection(
            self.core.service(),
            Local::new(server),
            Authentication::LocalPeer {
                pid: Some(launch.pid),
                parent: Some(host),
            },
            BOUND,
        ));
        peer.send(&json!({
            "t":"hello", "protocol":{"versions":[1]}, "client":{"name":"ade-hook","version":"1"},
            "features":["agents"], "auth":{"scheme":"peer"},
        }))
        .await;
        assert_eq!(peer.read().await["principal"]["kind"], "role");
        let prior = self.core.trace.0.lock().unwrap().len();
        let payload = json!({"session_id":thread, "source":source});
        peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":self.terminal()["id"], "generation":self.terminal()["generation"],
            "source":"codex_hook", "event":"SessionStart", "payload":payload,
            "truncated":false, "payload_bytes":payload.to_string().len(),
            "host":{"pid":host.pid,"start":host.start},
        }}))
        .await;
        let terminal = self.terminal()["id"].as_str().unwrap();
        wait("the core to handle the hook report", || {
            self.core.trace.0.lock().unwrap()[prior..]
                .iter()
                .any(|event| {
                    event.tag == terminal && event.stage == Stage::Core("adapter.report.accepted")
                })
                .then_some(())
        })
        .await;
        drop(peer);
        tokio::time::timeout(BOUND, connection)
            .await
            .expect("the Codex hook disconnects")
            .unwrap();
    }

    #[track_caller]
    fn assert_bound(&self, expected: &str, hooks_pending: bool) {
        let binding = self.binding();
        assert_eq!(binding["session"]["verification"], "verified", "{binding}");
        assert_eq!(binding["session"]["id"], expected, "{binding}");
        assert!(!note(&binding, "launch_shape"), "{binding}");
        assert_eq!(note(&binding, "hooks_pending"), hooks_pending, "{binding}");
    }
}

fn note(binding: &Value, name: &str) -> bool {
    binding["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|note| note == name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_npm_codex_binds_after_the_launch_poll_times_out() {
    let places: &[NativePlace] = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        &[NativePlace::Child]
    } else {
        &[NativePlace::Child, NativePlace::Root]
    };
    for &place in places {
        let scene = Scene::start(Setup::Npm).await;
        let launch = scene.launches.recv_timeout(BOUND).unwrap();
        scene.wait_for_timeout().await;
        let host = scene
            .processes
            .expose(scene.processes.launch_stamp(launch.pid), place);
        scene
            .report(&launch, host, &launch.session, "startup")
            .await;
        scene.assert_bound(&launch.session, false);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unresolved_wrapper_stays_pending_after_a_late_hook() {
    let scene = Scene::start(Setup::Wrapper).await;
    let launch = scene.launches.recv_timeout(BOUND).unwrap();
    scene.wait_for_timeout().await;
    let host = scene
        .processes
        .expose(scene.processes.launch_stamp(launch.pid), NativePlace::Root);
    scene
        .report(&launch, host, &launch.session, "startup")
        .await;
    scene.assert_pending();
    assert!(scene.binding()["session"]["id"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_codex_cannot_bind_before_the_real_late_hook() {
    let scene = Scene::start(Setup::Npm).await;
    let launch = scene.launches.recv_timeout(BOUND).unwrap();
    scene.wait_for_timeout().await;
    let host = scene
        .processes
        .expose(scene.processes.launch_stamp(launch.pid), NativePlace::Child);
    let nested = scene.processes.nested_under(host);
    scene
        .report(&launch, nested, "nested-thread", "startup")
        .await;
    scene.assert_pending();
    assert!(scene.binding()["session"]["id"].is_null());
    scene
        .report(&launch, host, &launch.session, "startup")
        .await;
    scene.assert_bound(&launch.session, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reused_pid_cannot_bind_a_late_codex() {
    let scene = Scene::start(Setup::Npm).await;
    let launch = scene.launches.recv_timeout(BOUND).unwrap();
    let root = scene.processes.launch_stamp(launch.pid);
    scene.wait_for_timeout().await;
    let child = scene.processes.expose(root, NativePlace::Child);
    scene.processes.reuse(child);
    scene
        .report(&launch, child, &launch.session, "startup")
        .await;
    scene.assert_pending();
    assert!(scene.binding()["session"]["id"].is_null());

    let replacement = scene.processes.reuse(root);
    let new_host = scene.processes.expose(replacement, NativePlace::Child);
    scene
        .report(&launch, new_host, &launch.session, "startup")
        .await;
    scene.assert_pending();
    assert!(scene.binding()["session"]["id"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_binding_keeps_the_note_for_unapproved_hooks() {
    let scene = Scene::start(Setup::UnapprovedHooks).await;
    let launch = scene.launches.recv_timeout(BOUND).unwrap();
    scene.wait_for_timeout().await;
    let launched_with_scoped_hooks =
        adapter(&scene.core, scene.terminal()).unwrap()["codex_scoped_hooks"] == true;
    assert!(
        scene
            .core
            .service()
            .codex_trust_pending(&scene.account.id, launched_with_scoped_hooks)
    );
    let host = scene
        .processes
        .expose(scene.processes.launch_stamp(launch.pid), NativePlace::Child);
    scene
        .report(&launch, host, &launch.session, "startup")
        .await;
    scene.assert_bound(&launch.session, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_resume_binds_only_the_expected_session_id() {
    for matches in [false, true] {
        let mut scene = Scene::start(Setup::Resume).await;
        let first = scene.launches.recv_timeout(BOUND).unwrap();
        let host = ProcessStamp {
            pid: CHILD,
            start: scene.processes.launch_stamp(first.pid).start + 1,
        };
        scene.report(&first, host, &first.session, "startup").await;
        scene.assert_bound(&first.session, false);
        write_codex_rollout(&scene.account, &first);
        wait("the original session becomes resumable", || {
            (adapter(&scene.core, scene.terminal())?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        scene.started = relaunch(&mut scene.owner, &scene.started, "resume", json!({})).await;
        let resumed = scene.launches.recv_timeout(BOUND).unwrap();
        assert_eq!(resumed.session, first.session);
        scene.wait_for_timeout().await;
        assert_eq!(scene.binding()["session"]["id"], first.session);
        let host = scene.processes.expose(
            scene.processes.launch_stamp(resumed.pid),
            NativePlace::Child,
        );
        let thread = if matches {
            &resumed.session
        } else {
            "other-thread"
        };
        scene.report(&resumed, host, thread, "resume").await;
        if matches {
            scene.assert_bound(&resumed.session, false);
        } else {
            let binding = scene.binding();
            assert_ne!(binding["session"]["verification"], "verified", "{binding}");
            assert_ne!(binding["session"]["id"], thread, "{binding}");
        }
    }
}
