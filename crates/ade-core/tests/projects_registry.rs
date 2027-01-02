use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use ade_core::git::{self, GitContext, GitRunner, RepositoryQueue};
use ade_core::pick::{ActivePolicy, POLICY_FILE};
use ade_core::projects;
use ade_core::store::{
    Change, Completion, EndReason, GenerationRecord, GenerationState, OperationLookup,
    OperationRequest, ProjectRecord, Store, TerminalRecord, UnitKind, hash_arguments,
};
use ade_core::wire::JsonObject;
use ade_core::wire::common::{AuthScheme, Error, Principal, PrincipalKind, Size};
use ade_core::wire::events::SubscriptionData;
use ade_core::wire::projects::{
    ListResult, ProjectState, RegisterArgs, RegisterOutcome, RegisterResult, RemoveArgs,
    RemoveResult, WorktreeCounts,
};
use ade_core::wire::requests::EmptyArgs;
use ade_core::wire::terminals::{self, Shell, Survivors};
use ade_core::wire::worktrees::{ListArgs, Location};
use ade_platform::fake::{self, FakeConfig};
use ade_platform::{BootId, CanonicalPath, Environment, InstanceGuard, Platform, PlatformConfig};
use tempfile::TempDir;
use uuid::Uuid;

struct Fixture {
    platform: Arc<Platform>,
    runner: GitRunner,
    store: Mutex<Store>,
    queue: RepositoryQueue,
    root: CanonicalPath,
    events: Mutex<Vec<SubscriptionData>>,
    environment: Environment,
    instance: String,
    _guard: InstanceGuard,
    scratch: TempDir,
}

impl Fixture {
    fn new() -> Option<Self> {
        // This fixture exercises the native Linux process supervisor and tools.
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the project registry fixture needs native Git, links, and process supervision",
            );
            return None;
        }
        let scratch = tempfile::tempdir().unwrap();
        let safe_root = scratch.path().canonicalize().unwrap();
        let suffix = &Uuid::now_v7().simple().to_string()[16..];
        let paths = fake::test_paths(&safe_root, suffix).unwrap();
        let home = paths.home();
        assert_eq!(home, safe_root.join("home"));
        assert!(home.starts_with(&safe_root));
        let global = home.join("gitconfig");
        let empty_config = home.join("system-gitconfig");
        let mut environment = Environment::new();
        environment.set("HOME", home);
        environment.set("GIT_CONFIG_GLOBAL", &global);
        environment.set("GIT_CONFIG_SYSTEM", &empty_config);
        environment.set("GIT_CONFIG_NOSYSTEM", "1");
        environment.set("LC_ALL", "C");
        environment.set("PATH", "/usr/bin:/bin");
        environment.set("GIT_AUTHOR_NAME", "ADE test");
        environment.set("GIT_AUTHOR_EMAIL", "ade@example.invalid");
        environment.set("GIT_COMMITTER_NAME", "ADE test");
        environment.set("GIT_COMMITTER_EMAIL", "ade@example.invalid");
        assert_eq!(environment.get(OsStr::new("HOME")), Some(home.as_os_str()));
        fs::create_dir(home).unwrap();
        fs::write(&global, "").unwrap();
        fs::write(&empty_config, "").unwrap();
        let root = safe_root.join("projects");
        fs::create_dir(&root).unwrap();
        let root = paths.canonicalize(&root).unwrap();
        let platform = Arc::new(
            ade_platform::native(PlatformConfig {
                root_override: Some(safe_root.clone()),
                instance_suffix: Some(suffix.to_owned()),
                paths_override: Some(paths),
                ..PlatformConfig::default()
            })
            .unwrap(),
        );
        assert!(platform.paths.home().starts_with(&safe_root));
        // Keep service lifetime outside the registry fixture.
        let (lifetime_platform, _) = fake::platform(FakeConfig::new(&safe_root)).unwrap();
        let guard = lifetime_platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let runner = GitRunner::new(
            Arc::clone(&platform),
            Arc::new(Mutex::new(UnitKind::Unknown)),
        );
        let info = git::refresh_git(
            &runner,
            root.as_path(),
            Some(PathBuf::from("/usr/bin/git")),
            environment.clone(),
        )
        .unwrap();
        assert!(info.available);
        Some(Self {
            platform,
            runner,
            store: Mutex::new(store),
            queue: RepositoryQueue::default(),
            root,
            events: Mutex::new(Vec::new()),
            environment,
            instance: Uuid::now_v7().to_string(),
            _guard: guard,
            scratch,
        })
    }

    fn with_context<T>(&self, f: impl FnOnce(&GitContext<'_>) -> T) -> T {
        let publish = |event| self.events.lock().unwrap().push(event);
        f(&GitContext {
            runner: &self.runner,
            store: &self.store,
            queue: &self.queue,
            projects_root: &self.root,
            publish: &publish,
            core_instance: &self.instance,
            recheck_generations: &|_| Ok(()),
        })
    }

    fn disable_git(&self) {
        let info = git::refresh_git(
            &self.runner,
            self.root.as_path(),
            None,
            self.environment.clone(),
        )
        .unwrap();
        assert!(!info.available);
    }

    fn request(&self, op: &str, args: &impl serde::Serialize) -> OperationRequest {
        let args: JsonObject = serde_json::from_value(serde_json::to_value(args).unwrap()).unwrap();
        OperationRequest {
            op_id: Uuid::now_v7(),
            op: op.into(),
            args_hash: hash_arguments(&args).unwrap(),
            target: None,
            scope: Default::default(),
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
            core_instance: self.instance.clone(),
        }
    }

    fn git(&self, cwd: &Path, args: &[&str]) {
        let empty = self.platform.paths.empty_dir().unwrap();
        let hooks = format!("core.hooksPath={}", empty.display());
        self.tool(
            cwd,
            "/usr/bin/git",
            ["-c", &hooks].into_iter().chain(args.iter().copied()),
        );
    }

    fn symlink(&self, target: &Path, link: &Path) {
        let scratch = self.scratch.path().canonicalize().unwrap();
        assert!(target.canonicalize().unwrap().starts_with(&scratch));
        assert!(
            link.parent()
                .unwrap()
                .canonicalize()
                .unwrap()
                .starts_with(&scratch)
        );
        self.tool(
            self.root.as_path(),
            "/usr/bin/ln",
            ["-s", "--", target.to_str().unwrap(), link.to_str().unwrap()],
        );
    }

    fn make_executable(&self, file: &Path) {
        let scratch = self.scratch.path().canonicalize().unwrap();
        assert!(file.canonicalize().unwrap().starts_with(&scratch));
        self.tool(
            self.root.as_path(),
            "/usr/bin/chmod",
            ["700", "--", file.to_str().unwrap()],
        );
    }

    fn tool(&self, cwd: &Path, program: &str, args: impl IntoIterator<Item = impl AsRef<OsStr>>) {
        let scratch = self.scratch.path().canonicalize().unwrap();
        assert!(cwd.canonicalize().unwrap().starts_with(&scratch));
        assert!(Path::new(self.environment.get(OsStr::new("HOME")).unwrap()).starts_with(&scratch));
        let result = Command::new(program)
            .current_dir(cwd)
            .env_clear()
            .envs(self.environment.iter())
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{program}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn init(&self, path: &Path) {
        fs::create_dir_all(path).unwrap();
        self.git(path, &["init", "-b", "main"]);
    }

    fn commit(&self, path: &Path) {
        self.git(path, &["commit", "--allow-empty", "-m", "project fixture"]);
    }

    fn add_worktree(&self, repo: &Path, at: &Path, branch: &str) {
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        self.git(
            repo,
            &["worktree", "add", "-b", branch, at.to_str().unwrap()],
        );
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.as_path().join(name)
    }

    fn register(&self, path: &Path) -> RegisterResult {
        self.register_with(register_args(path))
    }

    fn register_with(&self, args: RegisterArgs) -> RegisterResult {
        let request = self.request("project.register", &args);
        self.with_context(|context| {
            projects::register(context, self.platform.paths.as_ref(), &request, args).unwrap()
        })
    }

    fn refuse(&self, context: &GitContext<'_>, args: RegisterArgs, code: &str) -> Error {
        let request = self.request("project.register", &args);
        let error =
            projects::register(context, self.platform.paths.as_ref(), &request, args).unwrap_err();
        assert_eq!(error.code, code, "{error:?}");
        assert!(!error.admitted);
        let lookup = self
            .store
            .lock()
            .unwrap()
            .operation(request.op_id, chrono::Utc::now().timestamp_millis())
            .unwrap();
        assert_eq!(lookup, OperationLookup::Missing);
        error
    }

    fn remove(&self, project_id: &str) -> RemoveResult {
        let args = RemoveArgs {
            project_id: project_id.to_owned(),
        };
        let request = self.request("project.remove", &args);
        self.with_context(|context| projects::remove(context, &request, args).unwrap())
    }

    fn list(&self) -> ListResult {
        self.with_context(|context| projects::list(context, EmptyArgs {}).unwrap())
    }

    fn terminal(&self, project_id: &str, cwd: &Path, state: terminals::State) -> TerminalRecord {
        let now = chrono::Utc::now().timestamp_millis();
        let canonical = self.platform.paths.canonicalize(cwd).unwrap();
        let worktree_id = self
            .store
            .lock()
            .unwrap()
            .worktrees(project_id)
            .unwrap()
            .into_iter()
            .find(|worktree| worktree.canonical_path.as_ref() == Some(&canonical))
            .map(|worktree| worktree.id);
        TerminalRecord {
            id: Uuid::now_v7().to_string(),
            project_id: Some(project_id.to_owned()),
            worktree_id,
            cwd: cwd.to_str().unwrap().to_owned(),
            cwd_canonical: canonical,
            shell: Shell {
                program: "/bin/sh".into(),
                args: Vec::new(),
            },
            env_names: Vec::new(),
            title_user: None,
            size: Size { cols: 80, rows: 24 },
            state,
            generation: 1,
            position: 0,
            created_at: now,
            updated_at: now,
            closed_at: None,
        }
    }
}

fn register_args(path: &Path) -> RegisterArgs {
    RegisterArgs {
        path: path.to_str().unwrap().to_owned(),
        key: None,
        name: None,
    }
}

#[test]
fn refuses_a_relative_path_before_git() {
    let Some(f) = Fixture::new() else {
        return;
    };
    f.with_context(|context| {
        let relative = f.refuse(
            context,
            register_args(Path::new("relative")),
            "invalid_argument",
        );
        assert_eq!(relative.details["pointer"], "/path");
    });
}

#[test]
fn refuses_a_missing_path_before_containment() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let missing = f.scratch.path().join("missing");
    f.with_context(|context| f.refuse(context, register_args(&missing), "path_not_found"));
}

#[test]
fn refuses_an_outside_path_before_git() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let outside = f.scratch.path().join("outside");
    fs::create_dir(&outside).unwrap();
    f.with_context(|context| f.refuse(context, register_args(&outside), "path_outside_root"));
}

#[test]
fn refuses_a_sibling_worktree_path_before_git() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let sibling = f.path(".worktrees/project/task");
    fs::create_dir_all(&sibling).unwrap();
    f.with_context(|context| f.refuse(context, register_args(&sibling), "path_outside_root"));
}

#[test]
fn refuses_a_non_git_directory() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let plain = f.path("plain");
    fs::create_dir(&plain).unwrap();
    let err =
        f.with_context(|context| f.refuse(context, register_args(&plain), "not_a_repository"));
    assert_eq!(err.details["reason"], "no_git");
}

#[test]
fn refuses_a_bare_repository() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let bare = f.path("bare");
    fs::create_dir(&bare).unwrap();
    f.git(&bare, &["init", "--bare"]);
    let err = f.with_context(|context| f.refuse(context, register_args(&bare), "not_a_repository"));
    assert_eq!(err.details["reason"], "bare");
}

#[test]
fn refuses_a_linked_worktree() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("main");
    let linked = f.path("linked");
    f.init(&main);
    f.commit(&main);
    f.add_worktree(&main, &linked, "linked");
    let err =
        f.with_context(|context| f.refuse(context, register_args(&linked), "not_main_worktree"));
    assert_eq!(err.details["toplevel"], linked.to_str().unwrap());
}

#[test]
fn refuses_a_repository_subdirectory() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("main");
    let subdir = main.join("subdir");
    f.init(&main);
    fs::create_dir(&subdir).unwrap();
    let err =
        f.with_context(|context| f.refuse(context, register_args(&subdir), "not_main_worktree"));
    assert_eq!(err.details["toplevel"], main.to_str().unwrap());
}

#[test]
fn refuses_a_live_repository_through_a_symlink() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("repository");
    let alias = f.path("alias");
    f.init(&main);
    f.symlink(&main, &alias);
    let result = f.register(&main);
    let err = f.with_context(|context| f.refuse(context, register_args(&alias), "already_exists"));
    assert_eq!(err.details["id"], result.project.id);
    assert_eq!(f.list().projects.len(), 1);
}

#[test]
fn replacing_a_checkout_before_admission_leaves_no_project_or_receipt() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("changing");
    f.init(&main);
    let original_id = f.platform.paths.file_id(&main).unwrap();
    let original_common_id = f.platform.paths.file_id(&main.join(".git")).unwrap();
    let replacement = f.scratch.path().join("replacement");
    f.init(&replacement);
    let moved = f.scratch.path().join("original-checkout");
    let wrapper = f.scratch.path().join("git-rename-fixture");
    let scratch = f.scratch.path().canonicalize().unwrap();
    assert!(main.canonicalize().unwrap().starts_with(&scratch));
    assert!(replacement.canonicalize().unwrap().starts_with(&scratch));
    assert!(moved.starts_with(&scratch));
    assert!(wrapper.starts_with(&scratch));
    // Git performs every read. The wrapper replaces the scratch checkout
    // directory once Git has returned the unborn branch for registration.
    ade_platform::fixture_fs::write_script(
        &wrapper,
        r#"#!/bin/sh
case " $*" in
    *" symbolic-ref --quiet HEAD")
        /usr/bin/git "$@" || exit $?
        /usr/bin/mv -- "$PROJECTS_TEST_CHECKOUT" "$PROJECTS_TEST_MOVED" || exit $?
        exec /usr/bin/mv -- "$PROJECTS_TEST_REPLACEMENT" "$PROJECTS_TEST_CHECKOUT"
        ;;
esac
exec /usr/bin/git "$@"
"#,
        0o700,
    )
    .unwrap();
    f.make_executable(&wrapper);
    let mut environment = f.environment.clone();
    environment.set("PROJECTS_TEST_CHECKOUT", &main);
    environment.set("PROJECTS_TEST_MOVED", &moved);
    environment.set("PROJECTS_TEST_REPLACEMENT", &replacement);
    assert!(
        git::refresh_git(&f.runner, f.root.as_path(), Some(wrapper), environment)
            .unwrap()
            .available
    );
    let error = f.with_context(|context| {
        f.refuse(
            context,
            register_args(&main),
            "repository_identity_mismatch",
        )
    });
    assert_eq!(f.platform.paths.file_id(&moved).unwrap(), original_id);
    assert_ne!(f.platform.paths.file_id(&main).unwrap(), original_id);
    assert_ne!(
        f.platform.paths.file_id(&main.join(".git")).unwrap(),
        original_common_id
    );
    let expected = &error.details["expected"];
    let actual = &error.details["actual"];
    assert_eq!(expected["path"], actual["path"]);
    assert_eq!(expected["common_dir"], actual["common_dir"]);
    assert_eq!(expected["file_id"], original_id.as_str());
    assert_eq!(expected["common_dir_file_id"], original_common_id.as_str());
    assert!(f.store.lock().unwrap().projects(true).unwrap().is_empty());
    assert!(f.events.lock().unwrap().is_empty());
}

#[test]
fn restores_the_same_repository_with_its_original_id_and_worktree_rows() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("пример");
    f.init(&main);
    let first = f.register_with(RegisterArgs {
        key: Some("example".into()),
        name: Some("Custom name".into()),
        ..register_args(&main)
    });
    let project_id = &first.project.id;
    let before = f.store.lock().unwrap().worktrees(project_id).unwrap();
    assert_eq!(before.len(), 1);
    f.remove(project_id);
    let alias = f.path("restore-alias");
    f.symlink(&main, &alias);
    let restored = f.register(&alias);
    assert_eq!(restored.outcome, RegisterOutcome::Restored);
    assert_eq!(restored.project.id, *project_id);
    assert_eq!(restored.project.added_at, first.project.added_at);
    assert_eq!(restored.project.path, alias.to_str().unwrap());
    assert_eq!(restored.project.key, first.project.key);
    assert_eq!(restored.project.name, first.project.name);
    assert_eq!(
        f.store.lock().unwrap().worktrees(project_id).unwrap()[0].id,
        before[0].id
    );
    assert!(f.events.lock().unwrap().iter().any(|event| {
        matches!(event, SubscriptionData::ProjectUpdated { project } if project.id == *project_id)
    }));
    f.remove(project_id);
    let renamed = f.register_with(RegisterArgs {
        key: Some("replacement".into()),
        name: Some("Replacement name".into()),
        ..register_args(&alias)
    });
    assert_eq!(renamed.outcome, RegisterOutcome::Restored);
    assert_eq!(renamed.project.id, *project_id);
    assert_eq!(renamed.project.key, "replacement");
    assert_eq!(renamed.project.name, "Replacement name");
}

/// The policy names a project by its id, which a restored project keeps (ADE-549).
#[test]
fn a_restored_project_answers_with_the_pause_of_the_policy() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("paused");
    f.init(&main);
    let first = f.register(&main);
    assert_eq!(first.project.paused, None);
    let mut policy = (*ActivePolicy::release()).clone();
    policy
        .projects
        .entry(first.project.id.clone())
        .or_default()
        .paused = true;
    let config = &f.platform.paths.dirs().config;
    fs::create_dir_all(config).unwrap();
    fs::write(
        config.join(POLICY_FILE),
        serde_json::to_vec(&policy).unwrap(),
    )
    .unwrap();
    f.remove(&first.project.id);
    let restored = f.register(&main);
    assert_eq!(restored.outcome, RegisterOutcome::Restored);
    assert_eq!(restored.project.id, first.project.id);
    assert_eq!(restored.project.paused, Some(true));
}

#[test]
fn relocates_a_missing_project_by_common_directory_file_id() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("before");
    let moved = f.path("after");
    f.init(&main);
    let result = f.register(&main);
    let project_id = &result.project.id;
    let mut row = f
        .store
        .lock()
        .unwrap()
        .project(project_id)
        .unwrap()
        .unwrap();
    fs::rename(&main, &moved).unwrap();
    // Start-up/worktree reconciliation owns the transition to Missing.
    row.state = ProjectState::Missing;
    f.store
        .lock()
        .unwrap()
        .apply(&[Change::PutProject(&row)])
        .unwrap();
    let moved_common = f.platform.paths.canonicalize(&moved.join(".git")).unwrap();
    assert_eq!(
        f.platform.paths.file_id(moved_common.as_path()).unwrap(),
        row.common_dir_file_id
    );
    let relocated = f.register(&moved);
    assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
    assert_eq!(relocated.project.id, *project_id);
    assert_eq!(relocated.project.state, ProjectState::Ok);
    assert_eq!(relocated.project.key, result.project.key);
    assert_eq!(relocated.project.name, result.project.name);
    assert_eq!(relocated.project.canonical_path, moved.to_str().unwrap());
    assert_eq!(relocated.project.common_dir, moved_common.as_str());
    assert_eq!(f.list().projects.len(), 1);
}

#[test]
fn relocates_a_moved_project_before_reconciliation_marks_it_missing() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("example");
    let moved = f.path("clients/example");
    f.init(&main);
    let original = f.register(&main);
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&main, &moved).unwrap();
    let row = f
        .store
        .lock()
        .unwrap()
        .project(&original.project.id)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, ProjectState::Ok);

    let relocated = f.register(&moved);
    assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
    assert_eq!(relocated.project.id, original.project.id);
    assert_eq!(relocated.project.canonical_path, moved.to_str().unwrap());
    assert_eq!(f.list().projects.len(), 1);
}

/// Give the stored project the file ids of a repository that Linux could have put on its freed
/// inodes.
fn repeat_file_ids(f: &Fixture, project_id: &str, repository: &Path) -> ProjectRecord {
    let mut store = f.store.lock().unwrap();
    let mut row = store.project(project_id).unwrap().unwrap();
    row.file_id = f.platform.paths.file_id(repository).unwrap();
    row.common_dir_file_id = f.platform.paths.file_id(&repository.join(".git")).unwrap();
    store.apply(&[Change::PutProject(&row)]).unwrap();
    row
}

fn reconcile(f: &Fixture, project_id: &str) -> Result<(), Error> {
    let args = ListArgs {
        project_id: project_id.to_owned(),
        status: None,
    };
    f.with_context(|context| git::list_worktrees(context, args).map(|_| ()))
}

#[test]
fn a_new_repository_with_a_deleted_projects_file_id_is_a_new_project() {
    let Some(f) = Fixture::new() else {
        return;
    };
    for seen_missing in [false, true] {
        let old = f.path(&format!("old-{seen_missing}"));
        let away = f.scratch.path().join(format!("away-{seen_missing}"));
        f.init(&old);
        f.commit(&old);
        let original = f.register(&old).project;
        fs::rename(&old, &away).unwrap();
        if seen_missing {
            assert_eq!(reconcile(&f, &original.id).unwrap_err().code, "not_found");
        }
        // The kernel stamps files by a tick of up to 10 ms.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let new = f.path(&format!("new-{seen_missing}"));
        f.init(&new);
        f.commit(&new);
        let before = repeat_file_ids(&f, &original.id, &new);

        let registered = f.register(&new);
        assert_eq!(registered.outcome, RegisterOutcome::Registered);
        assert_ne!(registered.project.id, original.id);
        assert_eq!(
            f.store.lock().unwrap().project(&original.id).unwrap(),
            Some(before)
        );

        // The earlier project stays in the list as unavailable.
        let listed = |id: &str| {
            f.list()
                .projects
                .into_iter()
                .find(|project| project.id == id)
                .unwrap()
        };
        assert_eq!(reconcile(&f, &original.id).unwrap_err().code, "not_found");
        assert_eq!(listed(&original.id).state, ProjectState::Missing);
        assert_eq!(listed(&registered.project.id).state, ProjectState::Ok);
        // Both records have the file id now; the new folder's move belongs to the new one.
        let moved = f.path(&format!("moved-{seen_missing}"));
        fs::rename(&new, &moved).unwrap();
        let relocated = f.register(&moved);
        assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
        assert_eq!(relocated.project.id, registered.project.id);

        fs::rename(&away, &old).unwrap();
        let error =
            f.with_context(|context| f.refuse(context, register_args(&old), "already_exists"));
        assert_eq!(error.details["id"], original.id);
        reconcile(&f, &original.id).unwrap();
        assert_eq!(listed(&original.id).state, ProjectState::Ok);
    }
}

#[test]
fn a_new_repository_in_a_removed_projects_place_with_its_file_id_is_a_new_project() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("again");
    f.init(&main);
    let original = f.register(&main).project;
    f.remove(&original.id);
    fs::rename(&main, f.scratch.path().join("away")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    f.init(&main);
    repeat_file_ids(&f, &original.id, &main);
    let registered = f.register(&main);
    assert_eq!(registered.outcome, RegisterOutcome::Registered);
    assert_ne!(registered.project.id, original.id);
}

#[test]
fn a_project_moved_after_ordinary_git_work_keeps_its_record() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("worked");
    fs::create_dir(&main).unwrap();
    // As ADE makes a repository: without the template files that Git would never write again.
    f.git(&main, &["init", "--template=", "-b", "main"]);
    let original = f.register(&main).project;
    std::thread::sleep(std::time::Duration::from_millis(20));
    f.commit(&main);
    for work in [
        &["switch", "-c", "topic"][..],
        &["tag", "first"],
        &["config", "user.name", "ADE test"],
        &["pack-refs", "--all"],
        &["repack", "-ad"],
        &["gc"],
        &["init"],
    ] {
        f.git(&main, work);
    }
    let moved = f.path("moved");
    fs::rename(&main, &moved).unwrap();
    let relocated = f.register(&moved);
    assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
    assert_eq!(relocated.project.id, original.id);
}

#[test]
fn a_restored_copy_or_another_disk_keeps_the_project_and_its_later_move() {
    let Some(f) = Fixture::new() else {
        return;
    };
    for remounted in [false, true] {
        let main = f.path(&format!("kept-{remounted}"));
        f.init(&main);
        f.commit(&main);
        let original = f.register(&main).project;
        std::thread::sleep(std::time::Duration::from_millis(20));
        if remounted {
            // The same folder on a disk that got another device number.
            let mut store = f.store.lock().unwrap();
            let mut row = store.project(&original.id).unwrap().unwrap();
            for id in [&mut row.file_id, &mut row.common_dir_file_id] {
                let (_, inode) = id.as_str().split_once(':').unwrap();
                *id = serde_json::from_value(format!("0:{inode}").into()).unwrap();
            }
            store.apply(&[Change::PutProject(&row)]).unwrap();
        } else {
            // Out of a backup, or copied to another disk mounted at the same path.
            let backup = f.scratch.path().join("backup");
            fs::rename(&main, &backup).unwrap();
            f.tool(
                f.scratch.path(),
                "/usr/bin/cp",
                [OsStr::new("-a"), backup.as_os_str(), main.as_os_str()],
            );
        }
        let common_id = f.platform.paths.file_id(&main.join(".git")).unwrap();
        let stored = || {
            let store = f.store.lock().unwrap();
            store.project(&original.id).unwrap().unwrap()
        };
        assert_ne!(stored().common_dir_file_id, common_id);
        reconcile(&f, &original.id).unwrap();
        assert_eq!(stored().common_dir_file_id, common_id);
        assert_eq!(stored().state, ProjectState::Ok);

        let moved = f.path(&format!("kept-moved-{remounted}"));
        fs::rename(&main, &moved).unwrap();
        let relocated = f.register(&moved);
        assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
        assert_eq!(relocated.project.id, original.id);
    }
}

#[test]
fn a_project_with_only_its_git_directory_restored_keeps_its_record_when_it_moves() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("restored");
    let git_dir = main.join(".git");
    f.init(&main);
    f.commit(&main);
    let original = f.register(&main).project;
    let stored = || {
        let store = f.store.lock().unwrap();
        let project = store.project(&original.id).unwrap().unwrap();
        (project, store.worktrees(&original.id).unwrap().remove(0))
    };
    let (project, tree) = stored();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let backup = f.scratch.path().join("backup.git");
    fs::rename(&git_dir, &backup).unwrap();
    f.tool(
        f.scratch.path(),
        "/usr/bin/cp",
        [OsStr::new("-a"), backup.as_os_str(), git_dir.as_os_str()],
    );
    let common_id = f.platform.paths.file_id(&git_dir).unwrap();
    assert_ne!(project.common_dir_file_id, common_id);
    reconcile(&f, &original.id).unwrap();
    let (restored, seen) = stored();
    assert_eq!(restored.common_dir_file_id, common_id);
    assert!(seen.seen_at > tree.seen_at);
    // The folder, the branch and the commit are the same: nothing else renews `seen_at`.
    assert_eq!(
        (seen.file_id, seen.branch, seen.head),
        (tree.file_id, tree.branch, tree.head)
    );

    let moved = f.path("restored-moved");
    fs::rename(&main, &moved).unwrap();
    let relocated = f.register(&moved);
    assert_eq!(relocated.outcome, RegisterOutcome::Relocated);
    assert_eq!(relocated.project.id, original.id);
}

#[test]
fn a_new_repository_at_a_removed_projects_path_gets_its_own_main_worktree() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("replace");
    f.init(&main);
    let original = f.register(&main);
    f.remove(&original.project.id);
    fs::rename(&main, f.path("old-checkout")).unwrap();
    let source = f.path("clone-source");
    f.init(&source);
    f.commit(&source);
    f.git(
        f.root.as_path(),
        &[
            "clone",
            "--local",
            "--",
            source.to_str().unwrap(),
            main.to_str().unwrap(),
        ],
    );
    let replacement = f.register(&main);
    assert_eq!(replacement.outcome, RegisterOutcome::Registered);
    assert_ne!(replacement.project.id, original.project.id);
    let store = f.store.lock().unwrap();
    let old = store.worktrees(&original.project.id).unwrap();
    let new = store.worktrees(&replacement.project.id).unwrap();
    assert_eq!(old.len(), 1);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].location, Location::Main);
    assert_eq!(old[0].canonical_path, new[0].canonical_path);
    assert_ne!(old[0].id, new[0].id);
}

#[test]
fn remove_refuses_live_terminals_then_closes_history_and_keeps_files() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("remove");
    f.init(&main);
    f.commit(&main);
    let path = main.join("keep.txt");
    fs::write(&path, "keep these bytes").unwrap();
    let registered = f.register(&main);
    let id = &registered.project.id;
    let mut terminal = f.terminal(id, &main, terminals::State::Starting);
    let args = RemoveArgs {
        project_id: id.clone(),
    };
    let request = f.request("project.remove", &args);
    for state in [terminals::State::Starting, terminals::State::Running] {
        terminal.state = state;
        f.store
            .lock()
            .unwrap()
            .apply(&[Change::PutTerminal(&terminal)])
            .unwrap();
        let err = f
            .with_context(|context| projects::remove(context, &request, args.clone()).unwrap_err());
        assert_eq!(err.code, "project_has_live_terminals");
        assert!(!err.admitted);
        assert_eq!(err.details["terminal_ids"][0], terminal.id);
    }
    terminal.state = terminals::State::Exited;
    f.store
        .lock()
        .unwrap()
        .apply(&[Change::PutTerminal(&terminal)])
        .unwrap();
    f.events.lock().unwrap().clear();
    f.disable_git();
    let result =
        f.with_context(|context| projects::remove(context, &request, args.clone()).unwrap());
    assert_eq!(result.project_id, *id);
    assert!(f.list().projects.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep these bytes");
    assert!(main.join(".git").is_dir());
    let expected_events = f.events.lock().unwrap().clone();
    assert!(matches!(expected_events.as_slice(), [
        SubscriptionData::TerminalRemoved { terminal_id },
        SubscriptionData::ProjectRemoved { project_id },
        SubscriptionData::OperationUpdated { .. }
    ] if *terminal_id == terminal.id && project_id == id));
    assert_eq!(
        f.with_context(|context| projects::remove(context, &request, args).unwrap()),
        result
    );
    assert_eq!(f.events.lock().unwrap().len(), expected_events.len());
    let store = f.store.lock().unwrap();
    assert_eq!(store.worktrees(id).unwrap().len(), 1);
    let after = store.terminal(&terminal.id).unwrap().unwrap();
    assert_eq!(after.state, terminals::State::Closed);
    assert!(after.closed_at.is_some());
}

#[test]
fn list_summarizes_worktrees_and_terminals_from_the_registry() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("summary");
    let sibling = f.path(".worktrees/summary/task");
    let external = f.scratch.path().join("external");
    let missing = f.scratch.path().join("missing");
    f.init(&main);
    f.commit(&main);
    f.add_worktree(&main, &sibling, "task");
    f.add_worktree(&main, &external, "external");
    f.add_worktree(&main, &missing, "missing");
    fs::rename(&missing, f.scratch.path().join("moved-worktree")).unwrap();
    let registered = f.register(&main);
    let id = &registered.project.id;
    let running = f.terminal(id, &sibling, terminals::State::Running);
    let starting = f.terminal(id, &main, terminals::State::Starting);
    let exited = f.terminal(id, &external, terminals::State::Exited);
    let possible = GenerationRecord {
        terminal_id: exited.id.clone(),
        n: 1,
        op_id: None,
        state: GenerationState::Ended,
        boot: BootId::Unknown,
        process: None,
        tree: None,
        unit_kind: UnitKind::Session,
        cwd_canonical: exited.cwd_canonical.clone(),
        core_instance: f.instance.clone(),
        started_at: exited.created_at,
        ended_at: Some(exited.updated_at),
        end_reason: Some(EndReason::Exited),
        exit_status: None,
        forced: Some(false),
        final_seq: Some(0),
        survivors: Survivors::Possible,
    };
    f.store
        .lock()
        .unwrap()
        .apply(&[
            Change::PutTerminal(&running),
            Change::PutTerminal(&starting),
            Change::PutTerminal(&exited),
            Change::PutGeneration(&possible),
            Change::PutGeneration(&GenerationRecord {
                n: 2,
                ..possible.clone()
            }),
        ])
        .unwrap();
    f.events.lock().unwrap().clear();
    f.disable_git();
    let listed = f.list();
    assert_eq!(listed.root, f.root.as_str());
    assert_eq!(listed.projects.len(), 1);
    assert_eq!(listed.projects[0].id, *id);
    assert_eq!(
        listed.projects[0].summary.worktrees,
        WorktreeCounts {
            total: 4,
            sibling: 1,
            external: 2,
            missing: 1,
            possible_survivors: 1
        }
    );
    assert_eq!(listed.projects[0].summary.terminals.running, 1);
    assert!(f.events.lock().unwrap().is_empty());
}

#[test]
fn register_sets_metadata_and_replays_the_exact_committed_result() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("Sample___Repo");
    f.init(&main);
    let args = register_args(&main);
    let request = f.request("project.register", &args);
    f.with_context(|context| {
        let result =
            projects::register(context, f.platform.paths.as_ref(), &request, args.clone()).unwrap();
        assert_eq!(result.outcome, RegisterOutcome::Registered);
        assert_eq!(result.project.key, "sample-repo");
        assert_eq!(result.project.name, "Sample___Repo");
        assert_eq!(result.project.default_branch.as_deref(), Some("main"));
        assert_eq!(result.project.summary.worktrees.total, 0);
        let recorded = f
            .store
            .lock()
            .unwrap()
            .operation(request.op_id, chrono::Utc::now().timestamp_millis())
            .unwrap();
        let OperationLookup::Found(receipt) = recorded else {
            panic!("missing receipt")
        };
        assert_eq!(
            receipt.request.scope.project_id.as_deref(),
            Some(result.project.id.as_str())
        );
        let Some((_, Completion::Succeeded(stored))) = receipt.finished else {
            panic!("unfinished receipt")
        };
        assert_eq!(
            serde_json::Value::Object(stored),
            serde_json::to_value(&result).unwrap()
        );
        let events = f.events.lock().unwrap().clone();
        assert!(
            matches!(
                events.as_slice(),
                [
                    SubscriptionData::ProjectAdded { project: added },
                    SubscriptionData::WorktreeAdded { worktree },
                    SubscriptionData::ProjectUpdated { project: updated },
                    SubscriptionData::OperationUpdated { operation },
                ] if added == &result.project
                    && worktree.project_id == result.project.id
                    && updated.id == result.project.id
                    && updated.summary.worktrees.total == 1
                    && operation.op_id == request.op_id.to_string()
            ),
            "{events:?}"
        );
        fs::rename(&main, f.path("moved-for-replay")).unwrap();
        assert_eq!(
            projects::register(context, f.platform.paths.as_ref(), &request, args).unwrap(),
            result
        );
        assert_eq!(f.events.lock().unwrap().len(), events.len());
    });
}

#[test]
fn default_branch_falls_back_from_a_single_conventional_branch_to_head() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let main = f.path("branches");
    f.init(&main);
    f.commit(&main);
    f.git(&main, &["switch", "-c", "current"]);
    let first = f.register(&main);
    assert_eq!(first.project.default_branch.as_deref(), Some("main"));
    f.remove(&first.project.id);
    f.git(&main, &["branch", "master"]);
    let both = f.register(&main);
    assert_eq!(both.project.default_branch.as_deref(), Some("current"));
    f.remove(&both.project.id);
    f.git(&main, &["switch", "--detach"]);
    assert_eq!(f.register(&main).project.default_branch, None);
}

#[test]
fn validates_portable_keys_and_uses_origin_head_before_local_branches() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let international = f.path("Проект");
    let reserved = f.path("CON");
    let truncated_at_separator = f.path(&format!("{}-tail", "x".repeat(63)));
    f.init(&international);
    f.init(&reserved);
    f.init(&truncated_at_separator);
    f.commit(&international);
    f.git(
        &international,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/stable",
        ],
    );
    f.with_context(|context| {
        let err = f.refuse(context, register_args(&international), "invalid_argument");
        assert_eq!(err.details["reason"], "cannot_derive");
        let err = f.refuse(context, register_args(&reserved), "invalid_argument");
        assert_eq!(err.details["pointer"], "/key");
        let err = f.refuse(
            context,
            register_args(&truncated_at_separator),
            "invalid_argument",
        );
        assert_eq!(err.details["reason"], "invalid_slug");
        let args = RegisterArgs {
            key: Some("valid-key".into()),
            name: Some("Display name".into()),
            ..register_args(&international)
        };
        let request = f.request("project.register", &args);
        let result =
            projects::register(context, f.platform.paths.as_ref(), &request, args).unwrap();
        assert_eq!(result.project.key, "valid-key");
        assert_eq!(result.project.name, "Display name");
        assert_eq!(result.project.default_branch.as_deref(), Some("stable"));
        let conflict = RegisterArgs {
            key: Some("valid-key".into()),
            ..register_args(&reserved)
        };
        let err = f.refuse(context, conflict, "project_key_taken");
        assert_eq!(err.details["project_id"], result.project.id);
    });
}
