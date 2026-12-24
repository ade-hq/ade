//! Probe for ADE-649, never for main: what a person meets after Git refused a new worktree. It
//! calls what the buttons call, in their order, and prints the core's answers.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use ade_core::git::{self, GitContext, GitRunner, RepositoryQueue};
use ade_core::store::{
    Change, OperationRequest, OperationScope, ProjectRecord, Store, UnitKind, hash_arguments,
};
use ade_core::wire::JsonObject;
use ade_core::wire::common::{AuthScheme, Error, Principal, PrincipalKind};
use ade_core::wire::projects::{ProjectOrigin, ProjectState};
use ade_core::wire::worktrees::{Base, Branch, BranchMode, CreateArgs, ListArgs, RemoveArgs};
use ade_platform::fake::{self, FakeConfig};
use ade_platform::{Environment, Platform, PlatformConfig};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

fn say(line: &str) {
    // Straight to stderr, past the capture of libtest.
    writeln!(std::io::stderr().lock(), "ADE-649 {line}").expect("report");
}

fn answer<T: Serialize>(step: &str, result: &Result<T, Error>) {
    match result {
        Ok(value) => say(&format!("{step}: ok {}", json!(value))),
        Err(failure) => say(&format!("{step}: refused {}", json!(failure))),
    }
}

/// One run of the core: its platform and its Git runner. The store outlives it.
struct Core<'a> {
    platform: Arc<Platform>,
    runner: GitRunner,
    queue: RepositoryQueue,
    instance: &'static str,
    store: &'a Mutex<Store>,
    projects: &'a Path,
    project: &'a ProjectRecord,
}

impl Core<'_> {
    fn with<T>(&self, call: impl FnOnce(&GitContext<'_>) -> T) -> T {
        let root = self.platform.paths.canonicalize(self.projects).unwrap();
        call(&GitContext {
            runner: &self.runner,
            store: self.store,
            queue: &self.queue,
            projects_root: &root,
            publish: &|_| (),
            core_instance: self.instance,
            recheck_generations: &|_| Ok(()),
        })
    }

    fn request(&self, op: &str, args: &impl Serialize) -> OperationRequest {
        let args: JsonObject = serde_json::from_value(serde_json::to_value(args).unwrap()).unwrap();
        OperationRequest {
            op_id: Uuid::now_v7(),
            op: op.into(),
            args_hash: hash_arguments(&args).unwrap(),
            target: None,
            scope: OperationScope::default(),
            principal: Principal {
                kind: PrincipalKind::Owner,
                via: AuthScheme::Peer,
                role_id: None,
                project_id: None,
                generation: None,
                device_id: None,
                set: None,
                session: None,
            },
            core_instance: self.instance.into(),
        }
    }

    fn create(&self, step: &str, task: &str, branch: &str) {
        let args = CreateArgs {
            project_id: self.project.id.clone(),
            task: task.into(),
            branch: Branch {
                name: branch.into(),
                mode: BranchMode::New,
            },
            base: Some(Base {
                r#ref: "main".into(),
                expect_commit: None,
            }),
        };
        let request = self.request("worktree.create", &args);
        let result = self.with(|context| git::create_worktree(context, &request, args));
        answer(step, &result);
    }

    /// The rows of the list a person sees, the main folder left out. The window asks for the same
    /// list before it asks "Delete the folder?".
    fn list(&self, step: &str) -> Vec<Value> {
        let args = ListArgs {
            project_id: self.project.id.clone(),
            status: None,
        };
        let result = self.with(|context| git::list_worktrees(context, args));
        let rows = match result {
            Ok(list) => list.worktrees,
            Err(failure) => {
                answer::<()>(step, &Err(failure));
                return Vec::new();
            }
        };
        let rows: Vec<_> = rows
            .iter()
            .map(|row| json!(row))
            .filter(|row| row["location"] != "main")
            .collect();
        say(&format!(
            "{step}: {} rows beside the main folder",
            rows.len()
        ));
        for row in &rows {
            say(&format!(
                "{step}: task {} branch {} state {} failure {} holders {} folder on disk {}",
                row["task"],
                row["branch"],
                row["state"],
                row["failure"]["code"],
                row["holders"],
                Path::new(row["path"].as_str().unwrap()).exists()
            ));
        }
        rows
    }

    fn remove(&self, step: &str, rows: &[Value], task: &str) {
        let Some(row) = rows.iter().find(|row| row["task"] == task) else {
            say(&format!("{step}: no row {task} to delete"));
            return;
        };
        let args = RemoveArgs {
            worktree_id: row["id"].as_str().unwrap().into(),
            delete_branch: Some(false),
            confirm_external: None,
            ignored_digest: None,
            cleanup: None,
        };
        let request = self.request("worktree.remove", &args);
        let result = self.with(|context| git::remove_worktree(context, &request, args));
        answer(step, &result);
    }
}

#[test]
fn what_a_person_meets_after_a_refused_worktree() {
    let scratch = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let suffix = format!("p{}", &Uuid::now_v7().simple().to_string()[20..]);
    let paths = fake::test_paths(&root, &suffix).unwrap();
    let home = paths.home().to_path_buf();
    assert!(home.starts_with(&root) && home != root);
    let projects = home.join("project");
    let repo = projects.join("demo");
    fs::create_dir_all(&repo).unwrap();

    let path = std::env::var_os("PATH").unwrap();
    let program: PathBuf = std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("Git on the CI runner's PATH");
    let mut environment = Environment::new();
    environment.set("PATH", path);
    environment.set("HOME", &home);
    environment.set("GIT_CONFIG_GLOBAL", home.join("global.gitconfig"));
    environment.set("GIT_CONFIG_NOSYSTEM", "1");
    fs::write(
        home.join("global.gitconfig"),
        "[user]\nname = ADE test\nemail = ade-test@example.invalid\n[maintenance]\nauto = false\n",
    )
    .unwrap();
    let by_hand = |args: &[&str]| {
        let output = Command::new(&program)
            .args(args)
            .current_dir(&repo)
            .env_clear()
            .envs(environment.iter())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    by_hand(&["init", "--initial-branch=main"]);
    by_hand(&["commit", "--allow-empty", "-m", "root"]);
    // An ordinary project: release branches under one prefix.
    by_hand(&["branch", "release/1.0"]);
    say(by_hand(&["--version"]).trim());

    let start = || {
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix.clone()),
            paths_override: Some(fake::test_paths(&root, &suffix).unwrap()),
            ..PlatformConfig::default()
        });
        let platform = Arc::new(platform.unwrap());
        let runner = GitRunner::new(
            Arc::clone(&platform),
            Arc::new(Mutex::new(UnitKind::Unknown)),
        );
        let info = git::refresh_git(&runner, &repo, Some(program.clone()), environment.clone());
        assert!(info.unwrap().available);
        (platform, runner)
    };
    let (platform, runner) = start();
    let (lifetime, _) = fake::platform(FakeConfig::new(root.join("instance"))).unwrap();
    let guard = lifetime.lifetime.acquire_instance().unwrap();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let mut store = Store::open(paths.as_ref(), &guard).unwrap();
    let common_dir = paths.canonicalize(&repo.join(".git")).unwrap();
    let at = chrono::Utc::now().timestamp_millis();
    let project = ProjectRecord {
        id: Uuid::now_v7().to_string(),
        key: "demo".into(),
        name: "demo".into(),
        path: repo.to_str().unwrap().into(),
        canonical_path: paths.canonicalize(&repo).unwrap(),
        file_id: paths.file_id(&repo).unwrap(),
        common_dir_file_id: paths.file_id(common_dir.as_path()).unwrap(),
        common_dir,
        default_branch: Some("main".into()),
        state: ProjectState::Ok,
        origin: ProjectOrigin::Local,
        added_at: at,
        updated_at: at,
        removed_at: None,
    };
    store.apply(&[Change::PutProject(&project)]).unwrap();
    let store = Mutex::new(store);

    let core = Core {
        platform,
        runner,
        queue: RepositoryQueue::default(),
        instance: "first-run",
        store: &store,
        projects: &projects,
        project: &project,
    };
    core.create(
        "1 create task release, branch release",
        "release",
        "release",
    );
    say(&format!(
        "1 Git itself lists {} worktree, and has the branches {:?}",
        by_hand(&["worktree", "list"]).lines().count(),
        by_hand(&["branch", "--format=%(refname:short)"])
            .lines()
            .collect::<Vec<_>>()
    ));
    let rows = core.list("2 the list");
    core.remove("3 delete the failed row", &rows, "release");
    core.create(
        "4 the same task with another branch",
        "release",
        "release-work",
    );
    core.create("5 another task name", "release-2", "release-2");
    core.list("6 the list");
    // The old run ends with everything it kept.
    drop(core);

    let (platform, runner) = start();
    let core = Core {
        platform,
        runner,
        queue: RepositoryQueue::default(),
        instance: "second-run",
        store: &store,
        projects: &projects,
        project: &project,
    };
    let recovered = core.with(git::recover_worktrees_at_startup);
    answer("7 the core starts again", &recovered);
    let rows = core.list("8 the list after the restart");
    core.remove(
        "9 delete the failed row after the restart",
        &rows,
        "release",
    );
    core.create(
        "10 the same task after the restart",
        "release",
        "release-work",
    );
}
