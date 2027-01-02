//! What a failed `worktree.create` leaves in the core on macOS (ADE-645, platform.md 1.5.1). No
//! macOS unit is proved empty, so the core keeps the process tree of a Git write that failed. This
//! is a program of its own with one case, because it counts the descriptors and the threads of the
//! whole process.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, thread};

use ade_core::git::{self, GitContext, GitRunner, RepositoryQueue};
use ade_core::store::{
    Change, OperationRequest, OperationScope, ProjectRecord, Store, UnitKind, hash_arguments,
};
use ade_core::wire::JsonObject;
use ade_core::wire::common::{AuthScheme, Error, Principal, PrincipalKind};
use ade_core::wire::projects::{ProjectOrigin, ProjectState};
use ade_core::wire::worktrees::{Base, Branch, BranchMode, CreateArgs};
use ade_platform::fake::{self, FakeConfig};
use ade_platform::{Environment, PlatformConfig};
use serde_json::json;
use uuid::Uuid;

/// Reading the folder opens one descriptor itself, the same one in every count.
fn open_descriptors() -> usize {
    fs::read_dir("/dev/fd").expect("/dev/fd").count()
}

/// `ps -M` prints a line for each thread after the head line.
fn threads() -> usize {
    let output = Command::new("/bin/ps")
        .args(["-M", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    assert!(output.status.success(), "{output:?}");
    let lines = String::from_utf8_lossy(&output.stdout).lines().count();
    assert!(lines > 1, "{output:?}");
    lines - 1
}

fn request(args: &CreateArgs) -> OperationRequest {
    let args: JsonObject = serde_json::from_value(serde_json::to_value(args).unwrap()).unwrap();
    OperationRequest {
        op_id: Uuid::now_v7(),
        op: "worktree.create".into(),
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
        core_instance: "failed-writes".into(),
    }
}

/// The repository names a filter program that is not installed. Every check before the write passes,
/// and the checkout of `git worktree add` dies, which does not say that Git ended (core-ipc 4.4.8).
fn create_without_the_filter_program(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    task: &str,
) -> Error {
    let args = CreateArgs {
        project_id: project.id.clone(),
        task: task.into(),
        branch: Branch {
            name: task.into(),
            mode: BranchMode::New,
        },
        base: Some(Base {
            r#ref: "main".into(),
            expect_commit: None,
        }),
    };
    git::create_worktree(context, &request(&args), args).expect_err("the filter program is missing")
}

#[test]
fn failed_worktree_creations_hold_no_descriptor_and_no_thread() {
    // The counts and the unit that is never proved empty are those of macOS.
    if std::env::consts::OS != "macos" {
        ade_platform::fixture_fs::left_out("the test needs Darwin process or filesystem behavior");
        return;
    }
    // macOS reaches its temporary folder through a link.
    let scratch = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let suffix = format!("w{}", &Uuid::now_v7().simple().to_string()[20..]);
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
    let set_up = |args: &[&str]| {
        let output = Command::new(&program)
            .args(args)
            .current_dir(&repo)
            .env_clear()
            .envs(environment.iter())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    set_up(&["init", "--initial-branch=main"]);
    fs::write(repo.join("tracked.txt"), "one\n").unwrap();
    fs::write(repo.join(".gitattributes"), "tracked.txt filter=absent\n").unwrap();
    set_up(&["add", "--all"]);
    set_up(&["commit", "-m", "root"]);
    set_up(&["config", "filter.absent.required", "true"]);
    set_up(&["config", "filter.absent.smudge", "ade-no-such-filter"]);

    let platform = Arc::new(
        ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix),
            paths_override: Some(paths),
            ..PlatformConfig::default()
        })
        .unwrap(),
    );
    let paths = platform.paths.as_ref();
    let (lifetime, _) = fake::platform(FakeConfig::new(root.join("instance"))).unwrap();
    let guard = lifetime.lifetime.acquire_instance().unwrap();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let canonical = |path: &Path| paths.canonicalize(path).unwrap();
    let common_dir = canonical(&repo.join(".git"));
    let at = chrono::Utc::now().timestamp_millis();
    let project = ProjectRecord {
        id: Uuid::now_v7().to_string(),
        key: "demo".into(),
        name: "demo".into(),
        path: repo.to_str().unwrap().into(),
        canonical_path: canonical(&repo),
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
    let runner = GitRunner::new(
        Arc::clone(&platform),
        Arc::new(Mutex::new(UnitKind::Unknown)),
    );
    let info = git::refresh_git(&runner, &repo, Some(program.clone()), environment.clone());
    assert!(info.unwrap().available);
    let context = GitContext {
        runner: &runner,
        store: &Mutex::new(store),
        queue: &RepositoryQueue::default(),
        projects_root: &canonical(&projects),
        publish: &|_| (),
        core_instance: "failed-writes",
        recheck_generations: &|_| Ok(()),
    };

    let before = (open_descriptors(), threads());
    // Three, because each runs seven Git commands and one of them takes a third of a second here.
    for task in ["one", "two", "three"] {
        let failure = create_without_the_filter_program(&context, &project, task);
        assert_eq!(failure.code, "git_failed", "{failure:?}");
        // So the write was reached, and the core keeps its tree.
        assert_eq!(failure.details["phase"], json!("adding"), "{failure:?}");
        assert_eq!(
            failure.details["survivors"],
            json!("possible"),
            "{failure:?}"
        );
    }
    // The thread of a child ends just after the child.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut after = (open_descriptors(), threads());
    while (after.0 > before.0 || after.1 > before.1) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        after = (open_descriptors(), threads());
    }
    assert!(
        after.0 <= before.0 && after.1 <= before.1,
        "(descriptors, threads): {before:?} before three failed creations, {after:?} after"
    );
}
