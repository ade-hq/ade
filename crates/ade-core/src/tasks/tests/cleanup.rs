//! What a close leaves behind for the automatic cleanup of the task's folder, and the pass that
//! follows it (core-ipc.md 4.4.9).

use std::{
    process::Command,
    sync::{Mutex, mpsc::channel},
};

use ade_platform::{Environment, PlatformConfig};

use super::*;

const WITH_CLEANUP: [&str; 3] = ["agents", "tasks", "worktree_cleanup"];

/// A core with real Git, real folders and the programs of this computer. Its first pass does not
/// wait for the ten minutes.
struct RealCore {
    // It goes before the core that it is connected to.
    owner: Client,
    core: Core,
    environment: Environment,
    repo: PathBuf,
    project: String,
}

impl RealCore {
    async fn start() -> Option<Self> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "ADE-904: automatic cleanup needs native process enumeration and a native Git fixture",
            );
            return None;
        }
        let (core, environment) = Self::begin(tempfile::tempdir().unwrap());
        let mut owner = core.owner(&WITH_CLEANUP).await;
        owner.ready().await;
        let mut real = Self {
            repo: core
                .service
                .platform
                .paths
                .projects_root_default()
                .join("shop"),
            owner,
            core,
            environment,
            project: String::new(),
        };
        let repo = real.repo.clone();
        std::fs::create_dir_all(&repo).unwrap();
        real.git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("tracked.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        real.git(&repo, &["add", "--all"]);
        real.git(&repo, &["commit", "-m", "files"]);
        let added = real.change("project.register", json!({"path": repo})).await;
        real.project = added["project"]["id"].as_str().unwrap().into();
        // Only a team project closes tasks. The request for it needs the feature `control`, which not
        // every computer offers.
        real.core
            .service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[Change::SetAgentMode {
                project: &real.project,
                mode: AdapterAgentMode::Team,
            }])
            .unwrap();
        Some(real)
    }

    fn begin(root: tempfile::TempDir) -> (Core, Environment) {
        let canonical = root.path().canonicalize().unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&canonical)).unwrap();
        let native = ade_platform::native(PlatformConfig {
            root_override: Some(canonical),
            instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].into()),
            paths_override: Some(platform.paths.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        platform.processes = native.processes;
        platform.pty = native.pty;
        let mut environment = Environment::new();
        environment.set("HOME", platform.paths.home());
        for (name, value) in [
            ("PATH", "/usr/bin:/bin"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_AUTHOR_NAME", "ADE test"),
            ("GIT_AUTHOR_EMAIL", "ade@example.invalid"),
            ("GIT_COMMITTER_NAME", "ADE test"),
            ("GIT_COMMITTER_EMAIL", "ade@example.invalid"),
        ] {
            environment.set(name, value);
        }
        platform.shells = Arc::new(FixtureShells {
            delegate: native.shells,
            git: Some(("/usr/bin/git".into(), environment.clone())),
            refresh_pause: None,
        });
        // The core starts in a computer where the projects folder is there.
        std::fs::create_dir_all(platform.paths.projects_root_default()).unwrap();
        let lifetime = machine.another_instance().lifetime;
        let (send, receive) = sync_channel(1);
        let thread = thread::spawn(move || {
            run_service(
                platform,
                Options::default(),
                ipc::default_limits(),
                Some(vec![Ipv4Addr::LOCALHOST]),
                |service| {
                    service.clean_up_from_the_start();
                    send.send(service.clone()).unwrap();
                },
            )
        });
        let core = Core {
            service: receive.recv_timeout(BOUND).unwrap(),
            running: Running::new(lifetime, thread),
            machine,
            root,
        };
        (core, environment)
    }

    /// The core ends and starts again on what it left.
    async fn restart(self) -> Self {
        let Self {
            owner,
            core,
            repo,
            project,
            ..
        } = self;
        drop(owner);
        let Core {
            service,
            running,
            root,
            ..
        } = core;
        drop(service);
        drop(running);
        let (core, environment) = Self::begin(root);
        let mut owner = core.owner(&WITH_CLEANUP).await;
        owner.ready().await;
        Self {
            owner,
            core,
            environment,
            repo,
            project,
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        let output = Command::new("/usr/bin/git")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(self.environment.iter())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    async fn ask(&mut self, op: &str, args: Value) -> Value {
        result(&self.owner.request(op, args, None).await).clone()
    }

    async fn change(&mut self, op: &str, args: Value) -> Value {
        let answer = self.owner.request(op, args, Some(Uuid::now_v7())).await;
        result(&answer).clone()
    }

    /// A folder with a task of its own.
    async fn folder(&mut self, name: &str) -> TaskFolder {
        let made = self
            .change(
                "worktree.create",
                json!({"project_id": self.project, "task": name,
                    "branch": {"name": name, "mode": "new"}, "base": {"ref": "main"}}),
            )
            .await;
        let task = self
            .change(
                "task.create",
                json!({"project_id": self.project, "kind": "research", "title": name}),
            )
            .await;
        let folder = TaskFolder {
            id: made["worktree"]["id"].as_str().unwrap().into(),
            path: made["worktree"]["path"].as_str().unwrap().into(),
            task: task["task"]["id"].as_str().unwrap().into(),
        };
        self.change(
            "task.update",
            json!({"task_id": folder.task, "worktree_id": folder.id}),
        )
        .await;
        folder
    }

    async fn close(&mut self, folder: &TaskFolder) {
        let close = json!({"task_id": folder.task, "outcome": "abandoned"});
        let closed = self.change("task.close", close).await;
        assert_eq!(closed["task"]["state"], "closed");
    }

    async fn watcher(&self, features: &[&str]) -> Client {
        let mut watcher = self.core.owner(features).await;
        let topics = json!({"topics": ["worktrees"]});
        result(&watcher.request("events.subscribe", topics, None).await);
        watcher
    }

    fn db(&self) -> Connection {
        let db = Connection::open(self.core.database()).unwrap();
        db.busy_timeout(BOUND).unwrap();
        db
    }

    async fn set(&mut self, id: &str, value: Value) {
        let set = json!({"id": id, "value": value});
        assert_eq!(self.ask("settings.set", set).await["value"], value);
    }

    async fn last_pass(&mut self) -> Value {
        let plan = json!({"project_id": self.project});
        self.ask("worktree.cleanup.plan", plan).await["last_pass"].clone()
    }

    /// The next stored pass that is not this one.
    async fn pass_after(&mut self, before: &Value) -> Value {
        timeout(BOUND, async {
            loop {
                let pass = self.last_pass().await;
                if pass != *before {
                    return pass;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    /// Everything that the store knows of the close and of the last pass is this much older.
    fn time_passes(&self, days: i64) {
        let db = self.db();
        let span = days * 86_400_000;
        db.execute(
            "UPDATE tasks SET closed_at = closed_at - ?1 WHERE closed_at IS NOT NULL",
            [span],
        )
        .unwrap();
        db.execute(
            "UPDATE worktrees SET finished = json_set(finished, '$.at', finished ->> '$.at' - ?1)
             WHERE finished IS NOT NULL",
            [span],
        )
        .unwrap();
        db.execute(
            "UPDATE projects SET cleanup_pass = json_set(cleanup_pass, '$.at', ?1)
             WHERE cleanup_pass IS NOT NULL",
            [crate::supervisor::timestamp(now() - span)],
        )
        .unwrap();
    }

    fn has_branch(&self, name: &str) {
        let reference = format!("refs/heads/{name}");
        self.git(&self.repo, &["rev-parse", "--verify", &reference]);
    }
}

struct TaskFolder {
    id: String,
    path: PathBuf,
    task: String,
}

/// The result of the next pass, as its event tells it.
async fn next_pass(watcher: &mut Client) -> Value {
    loop {
        let event = watcher.read().await;
        if event["name"] == "worktree.cleanup.passed" {
            return event["data"].clone();
        }
    }
}

/// `task.close` starts a pass over the project. By default it only counts, and the person's window
/// is told of it.
#[test]
fn a_close_is_followed_by_a_pass_and_its_event() {
    run(async {
        let Some(mut real) = RealCore::start().await else {
            return;
        };
        let mut watcher = real.watcher(&WITH_CLEANUP).await;
        let mut older = real.watcher(&FEATURES).await;
        let open = real.folder("open").await;
        let done = real.folder("done").await;
        real.close(&done).await;

        let told = next_pass(&mut watcher).await;
        assert_eq!(told["project_id"], json!(real.project));
        let pass = &told["last_pass"];
        assert_eq!(pass["mode"], "suggest");
        assert_eq!(pass["removed"], 0);
        assert_eq!(pass["kept"], json!({"task_open": 1, "waiting": 1}));
        assert!(open.path.is_dir() && done.path.is_dir());
        let plan = json!({"project_id": real.project});
        let plan = real.ask("worktree.cleanup.plan", plan).await;
        assert_eq!(plan["last_pass"], *pass);

        // A window that does not know the feature hears of the folders and not of the pass.
        let last = real.folder("last").await;
        loop {
            let event = older.read().await;
            assert_ne!(event["name"], "worktree.cleanup.passed");
            if event["data"]["worktree"]["id"] == json!(last.id) {
                break;
            }
        }
    });
}

/// The project's disk is away at the close. Nothing is stored, and the look of every minute leaves
/// the project alone for an hour. The next close does not wait that long.
#[test]
fn a_project_that_is_away_is_tried_again_an_hour_later() {
    run(async {
        let Some(mut real) = RealCore::start().await else {
            return;
        };
        let mut watcher = real.watcher(&WITH_CLEANUP).await;
        let first = real.folder("first").await;
        let second = real.folder("second").await;
        let away = real.core.root.path().join("away");
        std::fs::rename(&real.repo, &away).unwrap();
        real.close(&first).await;
        let waits = timeout(BOUND, async {
            loop {
                // Before the try it waits for no time at all.
                let waits = real.core.service.cleanup_waits(&real.project);
                if let Some(waits) = waits.filter(|waits| !waits.is_zero()) {
                    break waits;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(waits > Duration::from_secs(3500), "{waits:?}");
        let stored: Option<String> = real
            .db()
            .query_row("SELECT cleanup_pass FROM projects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, None);
        assert!(first.path.is_dir());

        std::fs::rename(&away, &real.repo).unwrap();
        real.close(&second).await;
        let told = next_pass(&mut watcher).await;
        assert_eq!(told["last_pass"]["kept"], json!({"waiting": 2}));
        assert_eq!(real.core.service.cleanup_waits(&real.project), None);
    });
}

/// Git is asked for the folder only after the close was answered. Whatever becomes of that question,
/// the close stands. A list that was not read leaves no record, and a later pass writes it.
#[test]
fn a_close_does_not_wait_for_the_record_of_its_folder() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let root = core.root.path().canonicalize().unwrap();
        let (asked, was_asked) = channel();
        let (answer, answers) = channel::<Option<String>>();
        let answers = Mutex::new(answers);

        let paths = &core.service.platform.paths;
        let folder = root.join("topic");
        std::fs::create_dir(&folder).unwrap();
        let folder = paths.canonicalize(&folder).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, branch,
                 state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 'sibling', 'ade', 'topic', 'ready', 1, 1)",
            params![tree, project, folder.to_string()],
        )
        .unwrap();
        let created = owner.create(&project, None).await;
        let task = result(&created)["task"]["id"].clone();
        // The create reads the project's origin, so this Git takes over only after it.
        core.machine.register_program(
            root.join("git-fixture"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args.iter().any(|arg| arg == "worktree") && args.iter().any(|arg| arg == "list")
                {
                    asked.send(()).unwrap();
                    let answer = answers.lock().unwrap().recv_timeout(BOUND);
                    if let Ok(Some(list)) = answer {
                        let _ = ctx.write_out(list.as_bytes());
                        ctx.exit(0);
                        return;
                    }
                }
                ctx.exit(2);
            }),
        );
        db.execute(
            "UPDATE tasks SET worktree_id = ?1 WHERE id = ?2",
            params![tree, task.as_str()],
        )
        .unwrap();
        let record = || -> Option<Value> {
            let text: Option<String> = db
                .query_row(
                    "SELECT finished FROM worktrees WHERE id = ?1",
                    [&tree],
                    |row| row.get(0),
                )
                .unwrap();
            text.map(|text| serde_json::from_str(&text).unwrap())
        };
        // The record is written in the project's queue, so it is settled once a later turn begins.
        let main = paths.canonicalize(&root.join("shop")).unwrap();
        let common = paths.canonicalize(&root.join("shop/.git")).unwrap();
        let settled = || drop(core.service.repositories.enter(&common).unwrap());
        let close = json!({"task_id":task,"outcome":"abandoned"});

        // The answer is here while Git still owes its own, which is then a failure.
        let closed = owner
            .request("task.close", close.clone(), Some(Uuid::now_v7()))
            .await;
        assert_eq!(result(&closed)["task"]["state"], "closed");
        was_asked.recv_timeout(BOUND).unwrap();
        assert_eq!(record(), None);
        answer.send(None).unwrap();
        settled();
        assert_eq!(record(), None);

        let reopened = owner
            .request(
                "task.reopen",
                json!({"task_id":task,"why":"More work"}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(result(&reopened)["task"]["state"], "open");
        let closed = owner
            .request("task.close", close, Some(Uuid::now_v7()))
            .await;
        assert_eq!(result(&closed)["task"]["state"], "closed");
        was_asked.recv_timeout(BOUND).unwrap();
        let head = "1".repeat(40);
        answer
            .send(Some(format!(
                "worktree {main}\0HEAD {head}\0branch refs/heads/main\0\0\
                 worktree {folder}\0HEAD {head}\0branch refs/heads/topic\0\0"
            )))
            .unwrap();
        settled();
        let record = record().unwrap();
        let closed_at: i64 = db
            .query_row(
                "SELECT closed_at FROM tasks WHERE id = ?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let at = record["at"].as_i64().unwrap();
        assert!(at >= closed_at, "{record}");
        assert_eq!(
            record,
            json!({"task_id":task,"branch":"topic","head":head,"at":at})
        );
    });
}

/// The whole way on a real repository: the person chose that adehq removes by itself, and the tasks
/// close one after another. The folder that nothing keeps goes, and its branch stays. Every other
/// one is as it was, and the counts say why.
#[test]
fn a_finished_folder_goes_by_itself_and_one_in_use_stays() {
    run(async {
        let Some(mut real) = RealCore::start().await else {
            return;
        };
        let mut watcher = real.watcher(&WITH_CLEANUP).await;
        real.set("worktree_cleanup", json!("automatic")).await;
        real.set("worktree_cleanup_days", json!(0)).await;

        let unsaved = real.folder("unsaved").await;
        std::fs::write(unsaved.path.join("notes.txt"), "mine\n").unwrap();
        let secret = real.folder("secret").await;
        std::fs::write(secret.path.join(".env"), "KEY=mine\n").unwrap();
        let pinned = real.folder("pinned").await;
        let pin = json!({"worktree_id": pinned.id, "pinned": true});
        real.ask("worktree.pin", pin).await;
        let open = real.folder("open").await;
        let cwd = json!({"cwd": {"kind": "worktree", "worktree_id": open.id}});
        real.change("terminal.create", cwd).await;
        let works = real.folder("works").await;
        let mut program = Command::new("sleep")
            .arg("300")
            .current_dir(&works.path)
            .spawn()
            .unwrap();
        let free = real.folder("free").await;
        let kept = [&unsaved, &secret, &pinned, &open, &works];
        for folder in kept {
            real.close(folder).await;
        }
        real.close(&free).await;

        let pass = loop {
            let told = next_pass(&mut watcher).await;
            if told["last_pass"]["removed"] != json!(0) {
                break told["last_pass"].clone();
            }
        };
        program.kill().unwrap();
        program.wait().unwrap();
        assert_eq!(pass["mode"], "automatic");
        assert_eq!(pass["removed"], 1, "{pass}");
        assert_eq!(
            pass["kept"],
            json!({"ignored_files": 1, "in_use": 1, "outside_program": 1, "pinned": 1,
                "uncommitted": 1})
        );
        assert!(!free.path.exists());
        real.has_branch("free");
        for folder in kept {
            assert!(folder.path.join("tracked.txt").is_file());
        }
        assert!(unsaved.path.join("notes.txt").is_file());
        assert!(secret.path.join(".env").is_file());
        let log = json!({"project_id": real.project});
        let log = real.ask("worktree.cleanup.log", log).await;
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{log}");
        assert_eq!(entries[0]["branch"], "free");
        assert_eq!(entries[0]["by"], json!({"kind": "automatic"}));
    });
}

/// Three days and a night later the computer comes back. The look at the projects finds the pass of
/// that evening too old, and the folder's days are over.
#[test]
fn after_a_long_sleep_the_daily_pass_removes_what_has_waited_enough() {
    run(async {
        let Some(mut real) = RealCore::start().await else {
            return;
        };
        let mut watcher = real.watcher(&WITH_CLEANUP).await;
        real.set("worktree_cleanup", json!("automatic")).await;
        let done = real.folder("done").await;
        real.close(&done).await;
        let pass = next_pass(&mut watcher).await["last_pass"].clone();
        assert_eq!(pass["removed"], 0);
        assert_eq!(pass["kept"], json!({"waiting": 1}));
        drop(watcher);

        assert!(done.path.is_dir());
        real.time_passes(4);
        let before = real.last_pass().await;
        real = real.restart().await;
        let pass = real.pass_after(&before).await;
        assert_eq!((&pass["removed"], &pass["kept"]), (&json!(1), &json!({})));
        assert!(!done.path.exists());
        real.has_branch("done");
    });
}

/// The mode was saved while no core did anything by it, and the task closed long before. The update
/// takes nothing at once: its first pass writes the record, and the days count from there.
#[test]
fn a_mode_saved_before_the_update_waits_the_days_from_the_first_pass() {
    run(async {
        let Some(mut real) = RealCore::start().await else {
            return;
        };
        let mut watcher = real.watcher(&WITH_CLEANUP).await;
        let old = real.folder("old").await;
        real.close(&old).await;
        next_pass(&mut watcher).await;
        drop(watcher);
        let db = real.db();
        for sql in [
            "UPDATE worktrees SET finished = NULL",
            "UPDATE projects SET cleanup_pass = NULL",
            "UPDATE tasks SET closed_at = closed_at - 7776000000 WHERE closed_at IS NOT NULL",
        ] {
            db.execute(sql, []).unwrap();
        }
        drop(db);
        let state = real.core.service.platform.paths.dirs().state.clone();
        let saved = json!({"worktree_cleanup": "automatic"});
        std::fs::write(state.join("ui-settings.json"), saved.to_string()).unwrap();

        real = real.restart().await;
        let first = real.pass_after(&Value::Null).await;
        assert_eq!(first["mode"], "automatic");
        assert_eq!(first["removed"], 0);
        assert_eq!(first["kept"], json!({"waiting": 1}));
        for (days, removed) in [(2, 0), (2, 1)] {
            assert!(old.path.is_dir());
            real.time_passes(days);
            let before = real.last_pass().await;
            real = real.restart().await;
            let pass = real.pass_after(&before).await;
            assert_eq!(pass["removed"], removed, "{pass}");
        }
        assert!(!old.path.exists());
        real.has_branch("old");
    });
}
