use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ade_platform::fake::{self, FakeConfig};
use ade_platform::{Environment, InstanceGuard, PlatformConfig, Stage, TraceEvent, TraceSink};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use crate::store::{
    Change, OperationLookup, OperationRequest, OperationScope, ProjectRecord, UnitKind,
};
use crate::wire::JsonObject;
use crate::wire::common::{AuthScheme, Principal, PrincipalKind};
use crate::wire::projects::{ProjectOrigin, ProjectState};
use crate::wire::worktrees::{
    Base, Branch, BranchDisposition, BranchMode, CreateArgs, Holder, ListArgs, ListResult, Origin,
    RemoveArgs, State,
};

use super::*;

mod branch_steps;
mod changes;
mod cleanup;

struct Fixture {
    root: TempDir,
    git: PathBuf,
    env: Environment,
    projects: CanonicalPath,
    repo: PathBuf,
    runner: GitRunner,
    queue: RepositoryQueue,
    traced: Arc<Traced>,
}

#[derive(Default)]
struct Traced(Mutex<Vec<TraceEvent>>);

impl TraceSink for Traced {
    fn event(&self, event: &TraceEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

impl Fixture {
    fn new() -> Option<Self> {
        // These fixtures exercise native Git and process supervision, with shell scripts.
        if !["linux", "macos"].contains(&std::env::consts::OS) {
            ade_platform::fixture_fs::left_out(
                "the Git fixture needs a native Git executable and substitutes for POSIX scripts",
            );
            return None;
        }
        // macOS reaches its temporary folder through a link.
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let suffix = format!("g{}", &Uuid::now_v7().simple().to_string()[20..]);
        let paths = fake::test_paths(&root_path, &suffix).unwrap();
        let home = paths.home();
        assert!(home.starts_with(&root_path) && home != root_path);
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path)
            .filter(|path| path.is_absolute())
            .map(|path| path.join("git"))
            .find(|candidate| candidate.is_file())
            .expect("Git on the CI runner's PATH");
        let mut env = Environment::new();
        env.set("PATH", path);
        env.set("HOME", home);
        env.set("XDG_CONFIG_HOME", home.join(".config"));
        env.set("GIT_CONFIG_GLOBAL", home.join("global.gitconfig"));
        env.set("GIT_CONFIG_SYSTEM", home.join("system.gitconfig"));
        env.set("GIT_CONFIG_NOSYSTEM", "1");
        env.set("LANG", "de_DE.UTF-8");
        env.set("LANGUAGE", "de:fr");
        fs::create_dir_all(home).unwrap();
        fs::write(home.join("global.gitconfig"), "").unwrap();
        fs::write(home.join("system.gitconfig"), "").unwrap();
        let projects = home.join("project");
        let repo = projects.join("demo");
        fs::create_dir_all(&repo).unwrap();
        let projects = paths.canonicalize(&projects).unwrap();
        let traced = Arc::new(Traced::default());
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root_path),
            instance_suffix: Some(suffix),
            paths_override: Some(paths),
            trace_sinks: vec![traced.clone()],
            ..PlatformConfig::default()
        })
        .unwrap();
        let runner = GitRunner::new(Arc::new(platform), Arc::new(Mutex::new(UnitKind::Unknown)));
        let fixture = Self {
            root,
            git,
            env,
            projects,
            repo,
            runner,
            queue: RepositoryQueue::default(),
            traced,
        };
        fixture.git(&fixture.repo, &["init", "--initial-branch=main"]);
        fixture.git(&fixture.repo, &["config", "maintenance.auto", "false"]);
        fixture.git(&fixture.repo, &["config", "user.name", "ADE Git tests"]);
        fixture.git(
            &fixture.repo,
            &["config", "user.email", "ade-test@example.invalid"],
        );
        fixture.git(
            &fixture.repo,
            &["commit", "--allow-empty", "-m", "test root"],
        );
        fixture.use_git(fixture.git.clone());
        Some(fixture)
    }

    fn use_git(&self, program: PathBuf) {
        let info = refresh_git(&self.runner, &self.repo, Some(program), self.env.clone()).unwrap();
        assert!(info.available && info.version.unwrap().starts_with("git version "));
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Vec<u8> {
        assert!(dir.starts_with(self.root.path()));
        let home = self.env.get(std::ffi::OsStr::new("HOME")).unwrap();
        assert!(Path::new(home).starts_with(self.root.path()));
        let output = Command::new(&self.git)
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(self.env.iter())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture Git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn store(&self) -> (InstanceGuard, Mutex<Store>, ProjectRecord) {
        let platform = &self.runner.platform;
        let (lifetime, _) =
            fake::platform(FakeConfig::new(self.root.path().join("instance"))).unwrap();
        let guard = lifetime.lifetime.acquire_instance().unwrap();
        platform
            .paths
            .ensure_private_dir(&platform.paths.dirs().state)
            .unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let row = self.project_record(&self.repo, "demo");
        store.apply(&[Change::PutProject(&row)]).unwrap();
        (guard, Mutex::new(store), row)
    }

    fn project_record(&self, repo: &Path, key: &str) -> ProjectRecord {
        let platform = &self.runner.platform;
        let RegistrationProbe::Ok {
            toplevel,
            common_dir,
            ..
        } = probe_registration(&self.runner, repo).unwrap()
        else {
            panic!("fixture repository was not recognized");
        };
        ProjectRecord {
            id: Uuid::now_v7().to_string(),
            key: key.into(),
            name: key.into(),
            path: repo.to_string_lossy().into_owned(),
            file_id: platform.paths.file_id(toplevel.as_path()).unwrap(),
            common_dir_file_id: platform.paths.file_id(common_dir.as_path()).unwrap(),
            canonical_path: toplevel,
            common_dir,
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: now(),
            updated_at: now(),
            removed_at: None,
        }
    }

    fn context<'a>(&'a self, store: &'a Mutex<Store>) -> GitContext<'a> {
        GitContext {
            runner: &self.runner,
            store,
            queue: &self.queue,
            projects_root: &self.projects,
            publish: &|_| (),
            core_instance: "git-test-instance",
            recheck_generations: &|_| Ok(()),
        }
    }

    fn target(&self, task: &str) -> PathBuf {
        self.projects.as_path().join(".worktrees/demo").join(task)
    }

    fn add(&self, path: &Path, branch: &str) {
        self.git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
    }

    fn make_executable(&self, path: &Path) {
        assert!(path.starts_with(self.root.path()));
        self.utility("chmod", &[OsStr::new("700"), path.as_os_str()]);
    }

    fn symlink(&self, source: &Path, target: &Path) {
        assert!(source.starts_with(self.root.path()));
        assert!(target.starts_with(self.root.path()));
        self.utility(
            "ln",
            &[OsStr::new("-s"), source.as_os_str(), target.as_os_str()],
        );
    }

    fn utility(&self, program: &str, args: &[&OsStr]) {
        assert!(Path::new(self.env.get(OsStr::new("HOME")).unwrap()).starts_with(self.root.path()));
        let output = Command::new(program)
            .args(args)
            .current_dir(self.root.path())
            .env_clear()
            .envs(self.env.iter())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn list(&self, context: &GitContext<'_>, project: &ProjectRecord) -> ListResult {
        list_worktrees(
            context,
            ListArgs {
                project_id: project.id.clone(),
                status: None,
            },
        )
        .unwrap()
    }
}

fn request(op: &str) -> OperationRequest {
    OperationRequest {
        op_id: Uuid::now_v7(),
        op: op.into(),
        args_hash: [0; 32],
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
        core_instance: "git-test-instance".into(),
    }
}

fn create_args(project: &ProjectRecord, task: &str) -> CreateArgs {
    CreateArgs {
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
    }
}

fn remove_args(id: &str) -> RemoveArgs {
    RemoveArgs {
        worktree_id: id.into(),
        delete_branch: None,
        confirm_external: None,
        ignored_digest: None,
        cleanup: None,
    }
}

#[test]
fn worktree_list_uses_three_git_launches_for_1800_linked_checkouts() {
    let Some(f) = Fixture::new() else {
        return;
    };
    const LINKED: usize = 1800;
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let paths = f.runner.platform.paths.as_ref();
    assert_eq!(f.list(&context, &project).worktrees.len(), 1);
    let main = store
        .lock()
        .unwrap()
        .worktrees(&project.id)
        .unwrap()
        .remove(0);
    let head = main.head.as_deref().unwrap();

    // The repository has an empty tree. Materialize the Git layout of detached linked
    // checkouts without running 1,800 setup commands, then seed their observed registry rows.
    let admin_root = project.common_dir.as_path().join("worktrees");
    fs::create_dir(&admin_root).unwrap();
    let mut rows = Vec::with_capacity(LINKED);
    for number in 0..LINKED {
        let task = format!("checkout-{number:04}");
        let path = f.projects.as_path().join(&task);
        let admin = admin_root.join(&task);
        fs::create_dir(&path).unwrap();
        fs::create_dir(&admin).unwrap();
        fs::write(path.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        fs::write(
            admin.join("gitdir"),
            format!("{}\n", path.join(".git").display()),
        )
        .unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::write(admin.join("HEAD"), format!("{head}\n")).unwrap();

        let admin_dir = paths.canonicalize(&admin).unwrap();
        rows.push(crate::store::WorktreeRecord {
            id: Uuid::now_v7().to_string(),
            path: path.to_str().unwrap().into(),
            canonical_path: Some(paths.canonicalize(&path).unwrap()),
            file_id: Some(paths.file_id(&path).unwrap()),
            seen_at: Some(registry::seen_now(Some(&admin_dir))),
            admin_dir: Some(admin_dir),
            location: crate::wire::worktrees::Location::External,
            task: None,
            branch: None,
            ..main.clone()
        });
    }
    {
        let mut writer = store.lock().unwrap();
        let changes: Vec<_> = rows.iter().map(Change::PutWorktree).collect();
        writer.apply(&changes).unwrap();
    }
    let before = store.lock().unwrap().worktrees(&project.id).unwrap();
    let list_and_count = || {
        f.traced.0.lock().unwrap().clear();
        let listed = f.list(&context, &project);
        let launches = f
            .traced
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| {
                event.tag.starts_with("git:read:") && event.stage == Stage::ProcessCreated
            })
            .count();
        assert_eq!(listed.worktrees.len(), LINKED + 1);
        assert_eq!(listed.worktrees.first().unwrap().id, main.id);
        assert!(listed.worktrees.iter().all(|row| row.state == State::Ready));
        assert_eq!(
            store.lock().unwrap().worktrees(&project.id).unwrap(),
            before
        );
        launches
    };
    assert_eq!(
        list_and_count(),
        3,
        "two project identity reads and one list"
    );

    let first = &rows[0];
    let admin = first.admin_dir.as_ref().unwrap().as_path();
    let dot_git = Path::new(&first.path).join(".git");
    // Git resolves this absolute spelling to the same admin directory.
    fs::write(
        &dot_git,
        format!(
            "gitdir: {}\n",
            admin_root
                .join("..")
                .join("worktrees")
                .join(admin.file_name().unwrap())
                .display()
        ),
    )
    .unwrap();
    assert_eq!(
        list_and_count(),
        4,
        "forward pointer required checkout discovery"
    );
    fs::write(&dot_git, format!("gitdir: {}\n", admin.display())).unwrap();

    // Git also accepts its reverse path without the usual newline.
    fs::write(admin.join("gitdir"), dot_git.to_str().unwrap()).unwrap();
    assert_eq!(
        list_and_count(),
        4,
        "back pointer required checkout discovery"
    );
}

#[test]
fn native_porcelain_preserves_literal_paths_and_lock_reasons() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let path = f.projects.as_path().join("linked\ncheckout");
    f.add(&path, "linked");
    f.git(
        &f.repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "line one\nline two",
            path.to_str().unwrap(),
        ],
    );
    let output = f.git(&f.repo, &["worktree", "list", "--porcelain", "-z"]);
    let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].path, f.repo.as_os_str().as_encoded_bytes());
    assert_eq!(listed[1].path, path.as_os_str().as_encoded_bytes());
    assert!(
        output
            .windows(listed[1].path.len())
            .any(|window| window == listed[1].path)
    );
    assert_eq!(
        listed[1].locked.as_ref().unwrap().reason.as_deref(),
        Some("line one\nline two")
    );
}

#[test]
fn registration_probe_classifies_linked_bare_and_non_repositories() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let path = f.projects.as_path().join("linked\ncheckout");
    f.add(&path, "linked");
    assert!(matches!(
        probe_registration(&f.runner, &f.repo).unwrap(),
        RegistrationProbe::Ok { toplevel, git_dir, common_dir }
            if toplevel.as_path() == f.repo && git_dir == common_dir
    ));
    assert!(matches!(
        probe_registration(&f.runner, &path).unwrap(),
        RegistrationProbe::LinkedWorktree { .. }
    ));
    let empty = f.projects.as_path().join("empty");
    fs::create_dir(&empty).unwrap();
    assert_eq!(
        probe_registration(&f.runner, &empty).unwrap(),
        RegistrationProbe::NoRepository
    );
    let bare = f.projects.as_path().join("bare");
    fs::create_dir(&bare).unwrap();
    f.git(&bare, &["init", "--bare"]);
    assert_eq!(
        probe_registration(&f.runner, &bare).unwrap(),
        RegistrationProbe::Bare
    );
}

#[test]
fn native_git_forces_locale_and_redacts_stderr() {
    let Some(f) = Fixture::new() else {
        return;
    };
    f.git(&f.repo, &["config", "alias.ade-locale", r#"!printf '%s|%s\n' "$LC_ALL" "$LANGUAGE" >&2; printf '%s https://name:secret@example.invalid/error\n' "$HOME" >&2; exit 1"#]);
    let output = run_git_read(&f.runner, &f.repo, &["ade-locale".into()]).unwrap();
    assert_eq!(output.exit_code(), Some(1));
    assert_eq!(
        output.stderr_tail,
        "C.UTF-8|\n~ https://***@example.invalid/error\n"
    );
}

#[test]
fn native_git_timeout_terminates_the_git_tree() {
    let Some(mut f) = Fixture::new() else {
        return;
    };
    f.git(
        &f.repo,
        &[
            "config",
            "alias.ade-slow",
            r#"!sleep 30 & pid=$!; echo "$pid" > git-child; wait "$pid""#,
        ],
    );
    f.runner.read_timeout = Duration::from_secs(2);
    let start = Instant::now();
    let failure = run_git_read(&f.runner, &f.repo, &["ade-slow".into()]).unwrap_err();
    assert_eq!(failure.code, "timeout");
    assert_eq!(failure.details["what"], "git");
    assert!(start.elapsed() < Duration::from_secs(12));
    let pid = fs::read_to_string(f.repo.join("git-child")).unwrap();
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
    assert!(stat.is_err() || stat.unwrap().rsplit_once(") ").unwrap().1.starts_with('Z'));
}

#[test]
fn sibling_create_replays_and_never_runs_the_post_checkout_hook() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let hook = f.repo.join(".git/hooks/post-checkout");
    let marker = f.repo.join("checkout-hook-ran");
    ade_platform::fixture_fs::write_script(
        &hook,
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
        0o700,
    )
    .unwrap();
    f.make_executable(&hook);
    f.git(&f.repo, &["checkout", "main"]);
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();
    let request = request("worktree.create");
    let args = create_args(&project, "ade-created");
    let created = create_worktree(&context, &request, args.clone())
        .unwrap()
        .worktree;
    assert_eq!(created.path, f.target("ade-created").to_str().unwrap());
    assert_eq!(created.state, State::Ready);
    assert_eq!(created.location, crate::wire::worktrees::Location::Sibling);
    assert_eq!(created.task.as_deref(), Some("ade-created"));
    assert!(created.locked.is_none());
    assert!(!marker.exists());
    assert_eq!(
        create_worktree(&context, &request, args).unwrap().worktree,
        created
    );
}

#[test]
fn worktree_changes_publish_the_project_summary_when_counts_change() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let events = Mutex::new(Vec::new());
    let publish = |event: crate::wire::events::SubscriptionData| events.lock().unwrap().push(event);
    let context = GitContext {
        publish: &publish,
        ..f.context(&store)
    };
    // §7.1: a count change reaches clients as `project.updated` with the fresh summary.
    let linked = || -> Vec<u64> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                crate::wire::events::SubscriptionData::ProjectUpdated { project: updated }
                    if updated.id == project.id =>
                {
                    Some(updated.summary.worktrees.sibling)
                }
                _ => None,
            })
            .collect()
    };
    let created = create_worktree(
        &context,
        &request("worktree.create"),
        create_args(&project, "counted"),
    )
    .unwrap()
    .worktree;
    assert_eq!(linked(), vec![1]);
    remove_worktree(
        &context,
        &request("worktree.remove"),
        remove_args(&created.id),
    )
    .unwrap();
    assert_eq!(linked(), vec![1, 0]);
    // A checkout added outside ADE: `worktree.list` reconciles it and the count follows.
    f.add(&f.target("outside"), "outside");
    f.list(&context, &project);
    assert_eq!(linked(), vec![1, 0, 1]);
}

#[test]
fn create_and_remove_run_no_config_hooks() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    fs::write(f.repo.join("tracked"), "content").unwrap();
    f.git(&f.repo, &["add", "tracked"]);
    f.git(&f.repo, &["commit", "-m", "tracked file"]);
    // Every event in `CONFIG_HOOKS_OFF`, under names that are not event names.
    let markers = [
        "post-checkout",
        "post-index-change",
        "reference-transaction",
    ]
    .map(|event| {
        let marker = f.root.path().join(format!("ran-{event}"));
        let name = format!("hook.probe-{event}");
        f.git(&f.repo, &["config", &format!("{name}.event"), event]);
        let command = format!("touch '{}' #", marker.display());
        f.git(&f.repo, &["config", &format!("{name}.command"), &command]);
        marker
    });
    let ran = || {
        markers
            .iter()
            .filter(|marker| marker.exists())
            .collect::<Vec<_>>()
    };
    f.add(&f.target("control"), "control");
    assert_eq!(
        ran().len(),
        markers.len(),
        "the config hooks are not set up"
    );
    for marker in &markers {
        fs::remove_file(marker).unwrap();
    }

    let created = create_worktree(
        &context,
        &request("worktree.create"),
        create_args(&project, "quiet"),
    )
    .unwrap()
    .worktree;
    assert!(ran().is_empty(), "worktree.create ran {:?}", ran());

    // New stat data with the same content makes `worktree remove` rewrite the index.
    fs::write(f.target("quiet").join("tracked"), "content").unwrap();
    let mut args = remove_args(&created.id);
    args.delete_branch = Some(true);
    let removed = remove_worktree(&context, &request("worktree.remove"), args).unwrap();
    assert_eq!(removed.branch.outcome, BranchDisposition::Deleted);
    assert!(ran().is_empty(), "worktree.remove ran {:?}", ran());
}

#[test]
fn startup_recovery_logs_a_failing_project_and_reconciles_the_other_eight() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, broken) = f.store();
    let context = f.context(&store);
    // The failing project sorts first, so the ninth is in the second batch.
    let others: Vec<_> = (1..9)
        .map(|n| {
            let key = format!("other-{n}");
            let repo = f.projects.as_path().join(&key);
            fs::create_dir(&repo).unwrap();
            f.git(&repo, &["init", "--initial-branch=main"]);
            let mut row = f.project_record(&repo, &key);
            row.added_at = broken.added_at + n;
            store
                .lock()
                .unwrap()
                .apply(&[Change::PutProject(&row)])
                .unwrap();
            row
        })
        .collect();
    fs::write(f.repo.join(".git/config"), "[broken\n").unwrap();

    let mut log = Vec::new();
    let result = recovery::recover_projects(&context, &mut log);
    for other in &others {
        let rows = store.lock().unwrap().worktrees(&other.id).unwrap();
        assert_eq!(rows.len(), 1, "{} was not reconciled", other.key);
    }
    result.unwrap();
    let logged: Vec<_> = f
        .traced
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.stage == Stage::Core("project_recovery_failed"))
        .map(|event| event.tag.clone())
        .collect();
    assert_eq!(logged, [format!("git:recovery:{}:git_failed", broken.id)]);
    // The service log gets the id and the code only, no Git output.
    assert_eq!(
        String::from_utf8(log).unwrap(),
        format!("Project {} start-up recovery: git_failed\n", broken.id)
    );
}

#[test]
fn create_refuses_taken_paths_and_symlink_escape_before_admission() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    fs::create_dir_all(f.target("occupied")).unwrap();
    let op = request("worktree.create");
    let failure = create_worktree(&context, &op, create_args(&project, "occupied")).unwrap_err();
    assert_eq!(failure.code, "worktree_path_taken");
    assert!(!failure.admitted);
    let outside = f.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    f.symlink(&outside, &f.target("escape"));
    let op = request("worktree.create");
    let failure = create_worktree(&context, &op, create_args(&project, "escape")).unwrap_err();
    assert_eq!(failure.code, "path_outside_root");
    assert!(!failure.admitted);
    assert!(outside.read_dir().unwrap().next().is_none());
}

#[test]
fn remove_refuses_a_dirty_checkout_before_admission() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("dirty");
    f.add(&path, "dirty");
    let row = f.list(&context, &project).worktrees.pop().unwrap();
    fs::write(path.join("dirty.txt"), "keep").unwrap();
    let dirty =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(dirty.code, "worktree_dirty");
    assert!(!dirty.admitted);
    assert!(path.join("dirty.txt").exists());
}

#[test]
fn remove_checks_confirmed_ignored_paths_and_deletes_a_merged_branch() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("removable");
    f.add(&path, "removable");
    f.git(&path, &["branch", "--set-upstream-to=main"]);
    let row = f.list(&context, &project).worktrees.pop().unwrap();
    fs::write(f.repo.join(".git/info/exclude"), "scratch/\n").unwrap();
    fs::create_dir(path.join("scratch")).unwrap();
    fs::write(path.join("scratch/a"), "a").unwrap();
    let refused =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(refused.code, "worktree_has_ignored");
    assert_eq!(
        refused.details["groups"],
        json!([{"path": "scratch", "files": 1}])
    );
    assert!(refused.admitted);
    let mut args = remove_args(&row.id);
    args.ignored_digest = refused.details["digest"].as_str().map(str::to_owned);
    fs::write(path.join("scratch/b"), "b").unwrap();
    let moved = remove_worktree(&context, &request("worktree.remove"), args.clone()).unwrap_err();
    assert_eq!(moved.code, "worktree_has_ignored");
    assert_ne!(moved.details["digest"], refused.details["digest"]);
    args.ignored_digest = moved.details["digest"].as_str().map(str::to_owned);
    args.delete_branch = Some(true);
    let removed = remove_worktree(&context, &request("worktree.remove"), args).unwrap();
    assert_eq!(removed.branch.outcome, BranchDisposition::Deleted);
    assert!(!path.exists());
    assert!(store.lock().unwrap().worktree(&row.id).unwrap().is_none());
    let config = f.git(&f.repo, &["config", "--local", "--name-only", "--list"]);
    assert!(
        !String::from_utf8(config)
            .unwrap()
            .contains("branch.removable.")
    );
}

#[test]
fn reconciliation_discovers_updates_marks_missing_and_removes_rows() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.projects.as_path().join("external");
    f.add(&path, "external");
    let first = f.list(&context, &project);
    assert_eq!(first.worktrees.len(), 2);
    let linked = &first.worktrees[1];
    assert_eq!(linked.origin, Origin::Discovered);
    assert_eq!(linked.location, crate::wire::worktrees::Location::External);
    f.git(&path, &["commit", "--allow-empty", "-m", "changed"]);
    let second = f.list(&context, &project);
    assert_eq!(second.worktrees[1].id, linked.id);
    assert_ne!(second.worktrees[1].head, linked.head);
    let stored = f.root.path().join("moved");
    fs::rename(&path, &stored).unwrap();
    let missing = f.list(&context, &project);
    assert_eq!(missing.worktrees[1].state, State::Missing);
    assert!(missing.worktrees[1].prunable.is_some());
    fs::rename(&stored, &path).unwrap();
    assert_eq!(f.list(&context, &project).worktrees[1].state, State::Ready);
    f.git(&f.repo, &["worktree", "remove", path.to_str().unwrap()]);
    assert_eq!(f.list(&context, &project).worktrees.len(), 1);
    assert!(
        store
            .lock()
            .unwrap()
            .worktree(&linked.id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn remove_refuses_live_and_possible_terminal_holders() {
    use crate::store::{EndReason, GenerationRecord, GenerationState, TerminalRecord};
    use crate::wire::common::Size;
    use crate::wire::terminals::{self, Shell, Survivors};

    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let mut context = f.context(&store);
    let path = f.target("held");
    f.add(&path, "held");
    let row = f.list(&context, &project).worktrees.pop().unwrap();
    let cwd = f.runner.platform.paths.canonicalize(&path).unwrap();
    let at = now();
    let mut terminal = TerminalRecord {
        id: Uuid::now_v7().to_string(),
        project_id: Some(project.id.clone()),
        worktree_id: Some(row.id.clone()),
        cwd: path.to_string_lossy().into_owned(),
        cwd_canonical: cwd.clone(),
        shell: Shell {
            program: "/bin/sh".into(),
            args: Vec::new(),
        },
        env_names: Vec::new(),
        title_user: None,
        size: Size { cols: 80, rows: 24 },
        state: terminals::State::Starting,
        generation: 1,
        position: 0,
        created_at: at,
        updated_at: at,
        closed_at: None,
    };
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutTerminal(&terminal)])
        .unwrap();
    let failure =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(failure.code, "worktree_has_holders");
    assert!(!failure.admitted);

    terminal.state = terminals::State::Exited;
    let generation = GenerationRecord {
        terminal_id: terminal.id.clone(),
        n: 1,
        op_id: None,
        state: GenerationState::Ended,
        boot: ade_platform::BootId::Unknown,
        process: None,
        tree: None,
        unit_kind: UnitKind::Session,
        cwd_canonical: cwd,
        core_instance: context.core_instance.into(),
        started_at: at,
        ended_at: Some(at),
        end_reason: Some(EndReason::Closed),
        exit_status: None,
        forced: Some(false),
        final_seq: Some(0),
        survivors: Survivors::Possible,
    };
    store
        .lock()
        .unwrap()
        .apply(&[
            Change::PutTerminal(&terminal),
            Change::PutGeneration(&generation),
        ])
        .unwrap();
    let failure =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(failure.code, "worktree_has_survivors");
    assert_eq!(failure.details["terminal_ids"], json!([terminal.id]));
    assert!(project_holders(&context, &project.id).unwrap()[&row.id].iter().any(|holder| {
        matches!(holder, Holder::PossibleSurvivors { terminal_id, generation: 1 } if terminal_id == &terminal.id)
    }));
    assert!(path.exists());

    let clear = |pairs: &[(String, u64)]| {
        assert_eq!(pairs, &[(terminal.id.clone(), 1)]);
        generation_cleared(&store, &generation)
    };
    context.recheck_generations = &clear;
    remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap();
    assert!(!path.exists());

    fn generation_cleared(
        store: &Mutex<Store>,
        generation: &GenerationRecord,
    ) -> Result<(), Error> {
        let mut generation = generation.clone();
        generation.survivors = Survivors::None;
        store
            .lock()
            .unwrap()
            .apply(&[Change::PutGeneration(&generation)])
            .unwrap();
        Ok(())
    }
}

#[test]
fn repository_queue_serializes_two_gits_in_fifo_order() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let paths = f.runner.platform.paths.as_ref();
    let common = paths.canonicalize(&f.repo.join(".git")).unwrap();
    let other = paths.canonicalize(f.projects.as_path()).unwrap();
    let held = f.queue.enter(&common).unwrap();
    assert!(
        matches!(f.queue.enter_with_timeout(&common, Duration::ZERO), Err(failure) if failure.code == "timeout"),
        "a second request entered while the repository turn was held"
    );
    let (send, received) = std::sync::mpsc::channel();
    let wait_for = |count| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while f.queue.queued(&common) != count {
            assert!(Instant::now() < deadline, "the expected queue did not form");
            std::thread::yield_now();
        }
    };
    std::thread::scope(|scope| {
        let first = send.clone();
        let fixture = &f;
        let key = &common;
        let first_command = move || {
            let turn = fixture.queue.enter(key).unwrap();
            let version = git(&fixture.runner, &fixture.repo, &["--version"])
                .unwrap()
                .checked()
                .unwrap();
            assert!(version.starts_with(b"git version"));
            first.send(1).unwrap();
            drop(turn);
        };
        scope.spawn(first_command);
        wait_for(2);
        let second = send.clone();
        let second_command = move || {
            let turn = fixture.queue.enter(key).unwrap();
            assert!(read_git_worktrees(&fixture.runner, &fixture.repo).is_ok());
            second.send(2).unwrap();
            drop(turn);
        };
        scope.spawn(second_command);
        wait_for(3);
        assert!(received.try_recv().is_err());
        assert!(f.queue.enter(&other).is_ok());
        drop(held);
        assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
        assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), 2);
    });
}

#[test]
fn reconcile_reverifies_file_id_only_with_the_same_git_admin_directory() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("existing");
    f.add(&path, "existing");
    let first = f.list(&context, &project).worktrees.pop().unwrap();
    let old = f.root.path().join("old");
    fs::rename(&path, &old).unwrap();
    fs::create_dir(&path).unwrap();
    fs::copy(old.join(".git"), path.join(".git")).unwrap();
    let refusal = remove_worktree(
        &context,
        &request("worktree.remove"),
        remove_args(&first.id),
    )
    .unwrap_err();
    assert_eq!(refusal.code, "worktree_identity_mismatch");
    assert_eq!(
        f.list(&context, &project).worktrees.pop().unwrap().id,
        first.id
    );

    f.git(&f.repo, &["worktree", "remove", path.to_str().unwrap()]);
    let alternate = f.target("alternate");
    f.add(&alternate, "alternate");
    f.git(
        &f.repo,
        &[
            "worktree",
            "move",
            alternate.to_str().unwrap(),
            path.to_str().unwrap(),
        ],
    );
    let replaced = f.list(&context, &project).worktrees.pop().unwrap();
    assert_ne!(replaced.id, first.id);
    assert_eq!(replaced.branch.as_deref(), Some("alternate"));
}

/// Remove a worktree and add it again outside ADE at the same path and on the same branch.
fn add_again(f: &Fixture, path: &Path, branch: &str) {
    let path = path.to_str().unwrap();
    f.git(&f.repo, &["worktree", "remove", path]);
    // The kernel stamps files by its tick, up to 10 ms behind the clock the row was stored by.
    std::thread::sleep(Duration::from_millis(20));
    f.git(&f.repo, &["worktree", "add", path, branch]);
}

#[test]
fn a_new_worktree_at_an_old_path_with_the_old_file_id_gets_its_own_record() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("again");
    f.add(&path, "again");
    let first = f.list(&context, &project).worktrees.pop().unwrap();
    add_again(&f, &path, "again");

    // The system may give the new folder the old number. Here the record always holds it.
    let mut row = registry::worktree(&context, &first.id).unwrap();
    row.file_id = Some(f.runner.platform.paths.file_id(&path).unwrap());
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutWorktree(&row)])
        .unwrap();
    let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
    let checkout = registry::inspect_checkout(&context, &listed[1]).unwrap();
    assert_eq!(row.canonical_path.as_ref(), Some(&checkout.path));
    assert_eq!(row.file_id.as_ref(), Some(&checkout.file_id));
    assert_eq!(row.admin_dir.as_ref(), Some(&checkout.admin_dir));
    assert_eq!(row.branch, checkout.branch);
    assert_eq!(row.head, checkout.head);

    let refusal = remove_worktree(
        &context,
        &request("worktree.remove"),
        remove_args(&first.id),
    )
    .unwrap_err();
    assert_eq!(refusal.code, "worktree_identity_mismatch");
    assert!(path.join(".git").is_file());

    let second = f.list(&context, &project).worktrees.pop().unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(second.path, first.path);
    assert!(store.lock().unwrap().worktree(&first.id).unwrap().is_none());
    assert_eq!(
        f.list(&context, &project).worktrees.pop().unwrap().id,
        second.id
    );
    remove_worktree(
        &context,
        &request("worktree.remove"),
        remove_args(&second.id),
    )
    .unwrap();
    assert!(!path.exists());
}

#[test]
fn a_worktree_replaced_while_its_folder_was_away_gets_its_own_record() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("disk");
    f.add(&path, "disk");
    let first = f.list(&context, &project).worktrees.pop().unwrap();
    add_again(&f, &path, "disk");
    let away = f.root.path().join("away");
    fs::rename(&path, &away).unwrap();
    let missing = f.list(&context, &project).worktrees.pop().unwrap();
    assert_eq!(missing.id, first.id);
    assert_eq!(missing.state, State::Missing);
    fs::rename(&away, &path).unwrap();
    let back = f.list(&context, &project).worktrees.pop().unwrap();
    assert_ne!(back.id, first.id);
    assert_eq!(back.state, State::Ready);
}

#[test]
fn moves_repairs_and_branch_changes_keep_a_worktrees_record() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("first");
    f.add(&path, "first");
    let id = f.list(&context, &project).worktrees.pop().unwrap().id;
    let listed = || {
        let listed = f.list(&context, &project).worktrees;
        assert_eq!(listed.len(), 2);
        listed.into_iter().next_back().unwrap()
    };

    f.git(&path, &["branch", "-m", "renamed"]);
    let renamed = listed();
    assert_eq!(renamed.id, id);
    assert_eq!(renamed.branch.as_deref(), Some("renamed"));
    f.git(&path, &["switch", "-c", "switched"]);
    let switched = listed();
    assert_eq!(switched.id, id);
    assert_eq!(switched.branch.as_deref(), Some("switched"));

    let second = f.target("second");
    f.git(
        &f.repo,
        &[
            "worktree",
            "move",
            path.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
    );
    let moved = listed();
    assert_eq!(moved.id, id);
    assert_eq!(moved.path, second.to_str().unwrap());
    assert_eq!(moved.task.as_deref(), Some("second"));

    // Moved by hand, it is missing until the person repairs Git's links.
    let outside = f.projects.as_path().join("outside");
    fs::rename(&second, &outside).unwrap();
    assert_eq!(listed().state, State::Missing);
    f.git(&f.repo, &["worktree", "repair", outside.to_str().unwrap()]);
    let repaired = listed();
    assert_eq!(repaired.id, id);
    assert_eq!(repaired.state, State::Ready);
    assert_eq!(repaired.path, outside.to_str().unwrap());
    assert_eq!(
        repaired.location,
        crate::wire::worktrees::Location::External
    );
    assert_eq!(repaired.task, None);
}

#[test]
fn records_follow_worktrees_that_take_each_others_paths() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let (one, two, aside) = (f.target("one"), f.target("two"), f.target("aside"));
    f.add(&one, "one");
    f.add(&two, "two");
    let id_on = |branch: &str| {
        f.list(&context, &project)
            .worktrees
            .into_iter()
            .find(|tree| tree.branch.as_deref() == Some(branch))
            .map(|tree| (tree.id, tree.path))
            .unwrap()
    };
    let (first, _) = id_on("one");
    let (second, _) = id_on("two");
    let move_to = |from: &Path, to: &Path| {
        f.git(
            &f.repo,
            &[
                "worktree",
                "move",
                from.to_str().unwrap(),
                to.to_str().unwrap(),
            ],
        );
    };
    move_to(&one, &aside);
    move_to(&two, &one);
    move_to(&aside, &two);
    assert_eq!(id_on("one"), (first.clone(), two.to_str().unwrap().into()));
    assert_eq!(id_on("two"), (second, one.to_str().unwrap().into()));

    // Moved aside, with a new worktree in its place.
    move_to(&two, &aside);
    f.add(&two, "three");
    let (third, path) = id_on("three");
    assert_eq!(path, two.to_str().unwrap());
    assert_ne!(third, first);
    assert_eq!(id_on("one"), (first, aside.to_str().unwrap().into()));
}

#[test]
fn a_replaced_worktree_gets_its_record_while_a_locked_one_is_on_a_missing_disk() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let (locked, healthy) = (f.target("a-locked"), f.target("b-healthy"));
    f.add(&locked, "locked");
    f.add(&healthy, "healthy");
    let rows = || store.lock().unwrap().worktrees(&project.id).unwrap();
    let id_at = |path: &Path| {
        rows()
            .into_iter()
            .find(|row| row.path == path.to_str().unwrap())
            .unwrap()
            .id
    };
    f.list(&context, &project);
    let (away, old) = (id_at(&locked), id_at(&healthy));

    f.git(&f.repo, &["worktree", "lock", locked.to_str().unwrap()]);
    let disk = f.root.path().join("disk");
    fs::rename(&locked, &disk).unwrap();
    add_again(&f, &healthy, "healthy");
    let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
    assert_eq!(listed[1].path, locked.as_os_str().as_encoded_bytes());
    assert!(listed[1].prunable.is_none());
    assert_eq!(listed[2].path, healthy.as_os_str().as_encoded_bytes());

    let removed = Mutex::new(Vec::new());
    let publish = |event: SubscriptionData| {
        if let SubscriptionData::WorktreeRemoved { worktree_id, .. } = event {
            // The new row is stored before anyone hears that the old one is gone.
            assert_ne!(id_at(&healthy), worktree_id);
            removed.lock().unwrap().push(worktree_id);
        }
    };
    let watched = GitContext {
        publish: &publish,
        ..f.context(&store)
    };
    let args = || ListArgs {
        project_id: project.id.clone(),
        status: None,
    };
    list_worktrees(&watched, args()).unwrap_err();
    let new = id_at(&healthy);
    assert_ne!(new, old);
    assert_eq!(*removed.lock().unwrap(), [old]);
    assert_eq!(id_at(&locked), away);
    assert_eq!(rows().len(), 3);

    fs::rename(&disk, &locked).unwrap();
    f.list(&context, &project);
    assert_eq!((id_at(&locked), id_at(&healthy)), (away, new));
}

#[test]
fn a_path_swap_waits_for_a_checkout_that_cannot_be_read() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let (one, two, aside) = (f.target("one"), f.target("two"), f.target("aside"));
    f.add(&one, "one");
    f.add(&two, "two");
    f.list(&context, &project);
    let places = || {
        let mut rows: Vec<_> = store
            .lock()
            .unwrap()
            .worktrees(&project.id)
            .unwrap()
            .into_iter()
            .map(|row| (row.id, row.path, row.branch))
            .collect();
        rows.sort();
        rows
    };
    let before = places();
    assert_eq!(before.len(), 3);
    for (from, to) in [(&one, &aside), (&two, &one), (&aside, &two)] {
        f.git(
            &f.repo,
            &[
                "worktree",
                "move",
                from.to_str().unwrap(),
                to.to_str().unwrap(),
            ],
        );
    }

    for unread in [&two, &one] {
        let link = unread.join(".git");
        let content = fs::read(&link).unwrap();
        fs::write(&link, "unreadable").unwrap();
        list_worktrees(
            &context,
            ListArgs {
                project_id: project.id.clone(),
                status: None,
            },
        )
        .unwrap_err();
        assert_eq!(places(), before);
        fs::write(&link, content).unwrap();
    }

    f.list(&context, &project);
    let after = places();
    assert_eq!(after.len(), 3);
    for ((id, path, branch), (new_id, new_path, new_branch)) in before.iter().zip(&after) {
        assert_eq!((id, branch), (new_id, new_branch));
        let expected = if path == one.to_str().unwrap() {
            &two
        } else if path == two.to_str().unwrap() {
            &one
        } else {
            &f.repo
        };
        assert_eq!(new_path, expected.to_str().unwrap());
    }
}

#[test]
fn worktree_records_survive_a_moved_project_folder_and_a_restored_copy() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("kept");
    f.add(&path, "kept");
    let ids = |project: &ProjectRecord| {
        f.list(&context, project)
            .worktrees
            .into_iter()
            .map(|tree| tree.id)
            .collect::<Vec<_>>()
    };
    let before = ids(&project);
    assert_eq!(before.len(), 2);

    // A copy on another disk, or out of a backup, has the same paths, content and times and
    // new file ids.
    let backup = f.root.path().join("backup");
    fs::create_dir(&backup).unwrap();
    for (place, name) in [(&f.repo, "repo"), (&path, "tree")] {
        let kept = backup.join(name);
        let old = f.runner.platform.paths.file_id(place).unwrap();
        fs::rename(place, &kept).unwrap();
        f.utility(
            "cp",
            &[OsStr::new("-a"), kept.as_os_str(), place.as_os_str()],
        );
        assert_ne!(f.runner.platform.paths.file_id(place).unwrap(), old);
    }
    assert_eq!(ids(&project), before);

    // The project's folder moves, the person repairs Git's links and registers the new place.
    let moved = f.projects.as_path().join("moved");
    fs::rename(&f.repo, &moved).unwrap();
    f.git(&moved, &["worktree", "repair"]);
    let relocated = ProjectRecord {
        id: project.id.clone(),
        ..f.project_record(&moved, "demo")
    };
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutProject(&relocated)])
        .unwrap();
    assert_eq!(ids(&relocated), before);
    let row = registry::worktree(&context, &before[1]).unwrap();
    assert!(
        row.admin_dir
            .unwrap()
            .as_path()
            .starts_with(relocated.common_dir.as_path())
    );
}

/// What the core stored of a project and its folders, as if an earlier start of the computer had
/// given their disk another number.
fn renumber(store: &Mutex<Store>, project_id: &str) {
    let other = |id: &ade_platform::FileId| -> ade_platform::FileId {
        let (_, object) = id.as_str().split_once(':').unwrap();
        serde_json::from_value(json!(format!("other-disk:{object}"))).unwrap()
    };
    let mut store = store.lock().unwrap();
    let mut project = store.project(project_id).unwrap().unwrap();
    project.file_id = other(&project.file_id);
    project.common_dir_file_id = other(&project.common_dir_file_id);
    store.apply(&[Change::PutProject(&project)]).unwrap();
    for mut row in store.worktrees(project_id).unwrap() {
        row.file_id = row.file_id.as_ref().map(other);
        store.apply(&[Change::PutWorktree(&row)]).unwrap();
    }
}

/// Event: a person deletes a task folder by hand, or only its `.git` file, and the computer
/// restarts. The folder is missing, and the project stays open.
#[test]
fn a_task_folder_that_is_gone_does_not_close_its_project_on_a_renumbered_disk() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let [kept, deleted, unlinked] = ["kept", "deleted", "unlinked"].map(|task| {
        let path = f.target(task);
        f.add(&path, task);
        path
    });
    let before = f.list(&context, &project).worktrees;
    assert_eq!(before.len(), 4);
    fs::remove_dir_all(&deleted).unwrap();
    fs::remove_file(unlinked.join(".git")).unwrap();
    renumber(&store, &project.id);

    recover_worktrees_at_startup(&context).unwrap();
    let stored = registry::project(&context, &project.id).unwrap();
    assert_eq!(stored.state, ProjectState::Ok);
    assert_eq!(
        (stored.file_id, stored.common_dir_file_id),
        (project.file_id.clone(), project.common_dir_file_id.clone())
    );
    let after = f.list(&context, &project).worktrees;
    assert!(
        after
            .iter()
            .map(|tree| &tree.id)
            .eq(before.iter().map(|tree| &tree.id))
    );
    for (path, state) in [
        (&f.repo, State::Ready),
        (&kept, State::Ready),
        (&deleted, State::Missing),
        (&unlinked, State::Missing),
    ] {
        let path = path.to_str().unwrap();
        let tree = after.iter().find(|tree| tree.path == path).unwrap();
        assert_eq!(tree.state, state, "{path}");
    }
}

/// Event: a person or a tool adds or deletes worktrees while ADE is closed, and the computer
/// restarts. Nothing is recorded of such a path yet.
#[test]
fn a_worktree_without_a_recorded_directory_does_not_close_its_project_on_a_renumbered_disk() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let [gone, back, added] = ["gone", "back", "added"].map(|task| f.target(task));
    let away = f.root.path().join("away");
    f.add(&gone, "gone");
    f.add(&back, "back");
    fs::remove_dir_all(&gone).unwrap();
    fs::rename(&back, &away).unwrap();
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let before = f.list(&context, &project).worktrees;
    assert_eq!(before.len(), 3);
    for tree in &before[1..] {
        assert_eq!(tree.state, State::Missing);
        let row = registry::worktree(&context, &tree.id).unwrap();
        assert_eq!(row.admin_dir, None);
    }
    fs::rename(&away, &back).unwrap();
    f.add(&added, "added");
    renumber(&store, &project.id);

    recover_worktrees_at_startup(&context).unwrap();
    let stored = registry::project(&context, &project.id).unwrap();
    assert_eq!(stored.state, ProjectState::Ok);
    assert_eq!(stored.file_id, project.file_id);
    let rows = store.lock().unwrap().worktrees(&project.id).unwrap();
    assert_eq!(rows.len(), 4);
    for (path, state) in [
        (&gone, State::Missing),
        (&back, State::Ready),
        (&added, State::Ready),
    ] {
        let path = path.to_str().unwrap();
        let row = rows.iter().find(|row| row.path == path).unwrap();
        assert_eq!(row.state, state, "{path}");
        if let Some(tree) = before.iter().find(|tree| tree.path == path) {
            assert_eq!(row.id, tree.id, "{path}");
        }
    }
}

/// Puts another worktree in the place of the one at the path.
type Replacement = fn(&Fixture, &Path);

/// The folder becomes a worktree of a second copy of the repository, under the same name.
fn link_to_a_second_copy(f: &Fixture, path: &Path) {
    let copy = f.projects.as_path().join("second");
    let args = [OsStr::new("-a"), f.repo.as_os_str(), copy.as_os_str()];
    f.utility("cp", &args);
    let record = copy.join(".git/worktrees").join(path.file_name().unwrap());
    assert!(record.join("HEAD").is_file());
    let link = format!("gitdir: {}\n", record.display());
    fs::write(path.join(".git"), link).unwrap();
}

#[test]
fn an_unrecorded_worktree_of_another_repository_closes_its_project_on_a_renumbered_disk() {
    for has_row in [true, false] {
        let Some(f) = Fixture::new() else {
            return;
        };
        let (_guard, store, project) = f.store();
        let context = f.context(&store);
        let path = f.target("task");
        if has_row {
            let away = f.root.path().join("away");
            f.add(&path, "task");
            fs::rename(&path, &away).unwrap();
            assert_eq!(f.list(&context, &project).worktrees.len(), 2);
            fs::rename(&away, &path).unwrap();
        } else {
            assert_eq!(f.list(&context, &project).worktrees.len(), 1);
            f.add(&path, "task");
        }
        link_to_a_second_copy(&f, &path);
        renumber(&store, &project.id);

        recover_worktrees_at_startup(&context).unwrap();
        let stored = registry::project(&context, &project.id).unwrap();
        assert_eq!(stored.state, ProjectState::IdentityChanged, "{has_row}");
        assert_ne!(stored.file_id, project.file_id, "{has_row}");
    }
}

/// The record in the common directory stands in only for a folder that is gone, and a record made
/// after the row was last seen belongs to a later worktree.
#[test]
fn another_worktree_at_a_recorded_path_still_closes_its_project_on_a_renumbered_disk() {
    let changes: [(&str, Replacement); 3] = [
        ("deleted, with a newer record", |f, path| {
            add_again(f, path, "task");
            fs::remove_dir_all(path).unwrap();
        }),
        (
            "linked to a second copy of the repository",
            link_to_a_second_copy,
        ),
        ("with a link that leads nowhere", |f, path| {
            let nowhere = f.projects.as_path().join("nowhere");
            let link = format!("gitdir: {}\n", nowhere.display());
            fs::write(path.join(".git"), link).unwrap();
        }),
    ];
    for (name, change) in changes {
        let Some(f) = Fixture::new() else {
            return;
        };
        let (_guard, store, project) = f.store();
        let context = f.context(&store);
        let path = f.target("task");
        f.add(&path, "task");
        assert_eq!(f.list(&context, &project).worktrees.len(), 2);
        change(&f, &path);
        renumber(&store, &project.id);

        recover_worktrees_at_startup(&context).unwrap();
        let stored = registry::project(&context, &project.id).unwrap();
        assert_eq!(stored.state, ProjectState::IdentityChanged, "{name}");
        assert_ne!(stored.file_id, project.file_id, "{name}");
        let args = ListArgs {
            project_id: project.id.clone(),
            status: None,
        };
        let refused = list_worktrees(&context, args).unwrap_err();
        assert_eq!(refused.code, "repository_identity_mismatch", "{name}");
    }
}

#[test]
fn verify_identity_persists_missing_moved_and_bare_projects() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let main = f.list(&context, &project).worktrees.pop().unwrap();
    let turn = f.queue.enter(&project.common_dir).unwrap();
    let moved = f.projects.as_path().join("moved");
    fs::rename(&f.repo, &moved).unwrap();
    for (code, state) in [
        ("not_found", ProjectState::Missing),
        (
            "repository_identity_mismatch",
            ProjectState::IdentityChanged,
        ),
        ("not_a_repository", ProjectState::NotARepository),
    ] {
        match state {
            ProjectState::IdentityChanged => f.symlink(&moved, &f.repo),
            ProjectState::NotARepository => {
                fs::remove_file(&f.repo).unwrap();
                fs::rename(&moved, &f.repo).unwrap();
                f.git(&f.repo, &["config", "core.bare", "true"]);
            }
            _ => {}
        }
        let latest = registry::project(&context, &project.id).unwrap();
        let failure = verify_identity(&context, &turn, &latest).unwrap_err();
        assert_eq!(failure.code, code);
        assert_eq!(
            registry::project(&context, &project.id).unwrap().state,
            state
        );
        assert_eq!(
            registry::worktree(&context, &main.id).unwrap().state,
            State::Ready
        );
    }
}

#[test]
fn verify_identity_rejects_uncommitted_and_removed_projects_without_writing() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = GitContext {
        publish: &|_| panic!("an ineligible project must publish no changes"),
        ..f.context(&store)
    };
    fs::rename(&f.repo, f.projects.as_path().join("moved")).unwrap();

    let candidate_path = f.projects.as_path().join("candidate");
    let paths = f.runner.platform.paths.as_ref();
    let candidate = ProjectRecord {
        id: Uuid::now_v7().to_string(),
        key: "candidate".into(),
        path: candidate_path.to_string_lossy().into_owned(),
        canonical_path: paths.canonicalize(&candidate_path).unwrap(),
        common_dir: paths.canonicalize(&candidate_path.join(".git")).unwrap(),
        ..project.clone()
    };
    let candidate_turn = f.queue.enter(&candidate.common_dir).unwrap();
    let failure = verify_identity(&context, &candidate_turn, &candidate).unwrap_err();
    assert_eq!(failure.code, "internal");
    assert!(
        store
            .lock()
            .unwrap()
            .project(&candidate.id)
            .unwrap()
            .is_none()
    );

    let removed = ProjectRecord {
        removed_at: Some(now()),
        ..project.clone()
    };
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutProject(&removed)])
        .unwrap();
    let turn = f.queue.enter(&project.common_dir).unwrap();
    let failure = verify_identity(&context, &turn, &project).unwrap_err();
    assert_eq!(failure.code, "internal");
    assert_eq!(
        store.lock().unwrap().project(&project.id).unwrap(),
        Some(removed)
    );
}

fn record(store: &Mutex<Store>, op: Uuid) -> crate::store::OperationRecord {
    match store.lock().unwrap().operation(op, now()).unwrap() {
        OperationLookup::Found(record) => *record,
        result => panic!("expected an operation record, got {result:?}"),
    }
}

#[test]
fn startup_kills_an_exact_recorded_git_survivor() {
    use ade_platform::{ExitStatus, LaunchSpec, PipedStdio};

    if !ade_platform::can_kill_recovery_survivors() {
        cleanup::left_out("recovery kills no process on this system");
        return;
    }
    let Some(f) = Fixture::new() else {
        return;
    };
    let restarted = ade_platform::native(PlatformConfig {
        root_override: Some(f.root.path().canonicalize().unwrap()),
        instance_suffix: Some("gitrestart".into()),
        paths_override: Some(f.runner.platform.paths.clone()),
        ..PlatformConfig::default()
    })
    .unwrap();
    let child = f
        .runner
        .platform
        .processes
        .spawn_piped(
            &LaunchSpec {
                program: f.git.clone(),
                cwd: f.repo.clone(),
                args: vec!["hash-object".into(), "--stdin".into()],
                env: f.env.clone(),
                tag: format!("git:{}:1", Uuid::now_v7()),
                sandbox: None,
            },
            PipedStdio {
                stdin: true,
                stdout: false,
                stderr: false,
            },
        )
        .unwrap();
    // With stdin still open, Git stays in the recorded tree until recovery signals it.
    let recorded = [child.tree.record().unwrap()];
    assert!(!recovery::recover_recorded(
        restarted.processes.as_ref(),
        &recorded,
        false
    ));
    assert_eq!(child.tree.try_wait().unwrap(), None);

    recovery::recover_recorded(restarted.processes.as_ref(), &recorded, true);
    let status = child.tree.wait(Duration::from_secs(2)).unwrap();
    assert!(
        matches!(&status, Some(ExitStatus::UnixSignal { name: Some(name), .. }) if name == "SIGKILL"),
        "startup did not kill the exact recorded Git process: {status:?}"
    );
}

#[test]
fn restart_settles_a_recorded_running_creation_with_proven_reboot() {
    use super::operation::{CreatePlan, Effect, Pending};
    use crate::store::Completion;

    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let old_context = f.context(&store);
    let path = f.target("recoverable");
    let request = request("worktree.create");
    let reason = create::creation_lock(request.op_id);
    let head = create::resolve_ref(&f.runner, &f.repo, "refs/heads/main")
        .unwrap()
        .unwrap();
    f.git(
        &f.repo,
        &[
            "worktree",
            "add",
            "--lock",
            "--reason",
            &reason,
            "-b",
            "recoverable",
            path.to_str().unwrap(),
            &head,
        ],
    );
    let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
    let mut row = registry::discovered(&old_context, &project, &listed[1], false).unwrap();
    row.state = State::Creating;
    row.origin = Origin::Ade;
    row.created_op = Some(request.op_id);
    row.base_commit = Some(head.clone());
    let row_id = row.id.clone();
    let plan = Effect::Create(CreatePlan {
        branch: "recoverable".into(),
        mode: BranchMode::New,
        commit: head,
        verified: None,
    });
    let mut operation = Pending::new(&request, row, "prepared", plan).unwrap();
    assert!(
        operation
            .admit::<JsonObject>(&old_context, Some(Change::PutWorktree(&operation.row)))
            .unwrap()
            .is_none()
    );
    operation
        .launch(&old_context, "adding", &project.canonical_path)
        .unwrap();

    let launch = operation.plan.launch.as_mut().unwrap();
    let child = f
        .runner
        .platform
        .processes
        .spawn_piped(
            &ade_platform::LaunchSpec {
                program: f.git.clone(),
                cwd: f.repo.clone(),
                args: vec!["--version".into()],
                env: f.env.clone(),
                tag: launch.tag.clone(),
                sandbox: None,
            },
            ade_platform::PipedStdio {
                stdin: false,
                stdout: false,
                stderr: false,
            },
        )
        .unwrap();
    let mut tree = child.tree.record().unwrap();
    child.tree.wait(Duration::from_secs(2)).unwrap().unwrap();
    let earlier = Uuid::now_v7().to_string();
    tree.root.boot.clone_from(&earlier);
    launch.boot = earlier;
    operation.progress.trees.push(tree);
    operation.set_phase(&old_context, "adding").unwrap();
    assert_eq!(record(&store, request.op_id).progress.trees.len(), 1);
    let context = GitContext {
        core_instance: "restarted-git-test-instance",
        ..old_context
    };
    let recorded = record(&store, request.op_id);
    let info = refresh_git(&f.runner, &f.repo, None, f.env.clone()).unwrap();
    assert!(!info.available && info.version.is_none());
    recover_worktrees_at_startup(&context).unwrap();
    let waiting = record(&store, request.op_id);
    assert_eq!(waiting.progress, recorded.progress);
    assert!(waiting.finished.is_none());
    let failure = list_worktrees(
        &context,
        ListArgs {
            project_id: project.id.clone(),
            status: None,
        },
    )
    .unwrap_err();
    assert_eq!(failure.code, "unavailable");

    f.use_git(f.git.clone());
    let turn = f.queue.enter(&project.common_dir).unwrap();
    reconcile_project(&context, &turn, &project.id).unwrap();
    assert!(matches!(
        record(&store, request.op_id).finished,
        Some((_, Completion::Succeeded(_)))
    ));
    let ready = store.lock().unwrap().worktree(&row_id).unwrap().unwrap();
    assert_eq!(ready.state, State::Ready);
    assert!(ready.locked.is_none());
    assert!(path.is_dir());
}

#[test]
fn reconciliation_retries_an_ade_unlock_after_original_receipt_retention() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let before = f.context(&store);
    let hooks = f.runner.platform.paths.empty_dir().unwrap();
    let guard_file = hooks.join("test-must-block-unlock");
    let wrapper = f.root.path().join("git-block-unlock");
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in\n*' --untracked-files=no '*)\n  '{}' \"$@\"; result=$?; touch '{}'; exit \"$result\";;\nesac\nexec '{}' \"$@\"\n",
        f.git.display(),
        guard_file.display(),
        f.git.display(),
    );
    ade_platform::fixture_fs::write_script(&wrapper, &script, 0o700).unwrap();
    f.make_executable(&wrapper);
    f.use_git(wrapper);
    let request = request("worktree.create");
    let row = create_worktree(&before, &request, create_args(&project, "pending-unlock"))
        .unwrap()
        .worktree;
    assert_eq!(row.state, State::Ready);
    assert!(row.locked.is_some());
    assert!(guard_file.exists());
    fs::remove_file(guard_file).unwrap();
    f.use_git(f.git.clone());

    let later = now() + 31 * 24 * 60 * 60 * 1000;
    assert_eq!(store.lock().unwrap().retain(later).unwrap().operations, 1);
    assert!(
        store
            .lock()
            .unwrap()
            .worktree(&row.id)
            .unwrap()
            .unwrap()
            .created_op
            .is_none()
    );
    let restarted = GitContext {
        core_instance: "restart-after-retention",
        ..before
    };
    recover_worktrees_at_startup(&restarted).unwrap();
    assert!(
        store
            .lock()
            .unwrap()
            .worktree(&row.id)
            .unwrap()
            .unwrap()
            .locked
            .is_none()
    );
    assert!(
        read_git_worktrees(&f.runner, &f.repo).unwrap()[1]
            .locked
            .is_none()
    );
}

#[test]
fn creation_settlement_table_after_restart() {
    use super::operation::{CreatePlan, Effect, Pending};
    use crate::store::Completion;

    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let before = f.context(&store);
    let main = read_git_worktrees(&f.runner, &f.repo).unwrap();
    let template = registry::discovered(&before, &project, &main[0], true).unwrap();
    let head = main[0].head.clone().unwrap();
    let turn = f.queue.enter(&project.common_dir).unwrap();

    for (slug, phase, disk, wanted, detail) in [
        ("prepared", "prepared", "gone", "absent", None),
        (
            "adding-leftovers",
            "adding",
            "leftovers",
            "absent",
            Some(("leftover_branch", "adding-leftovers")),
        ),
        ("adding-complete", "adding", "ours", "ready", None),
        (
            "adding-incomplete",
            "adding",
            "incomplete",
            "failed",
            Some(("finding", "incomplete_checkout")),
        ),
        (
            "adding-foreign",
            "adding",
            "foreign",
            "discovered",
            Some(("found", "foreign")),
        ),
        ("verified-locked", "verified", "ours", "ready", None),
        ("verified-unlocked", "verified", "unlocked", "ready", None),
        (
            "verified-incompatible",
            "verified",
            "different",
            "failed",
            Some(("finding", "identity_mismatch")),
        ),
        (
            "verified-missing",
            "verified",
            "vanished",
            "absent",
            Some(("found", "gone")),
        ),
    ] {
        let request = request("worktree.create");
        let path = f.target(slug);
        let paths = f.runner.platform.paths.as_ref();
        let canonical = paths.canonicalize(&path).unwrap();
        let mut row = template.clone();
        row.id = Uuid::now_v7().to_string();
        row.path = path.to_string_lossy().into_owned();
        row.canonical_path = Some(canonical);
        row.file_id = None;
        row.admin_dir = None;
        row.location = crate::wire::worktrees::Location::Sibling;
        row.origin = Origin::Ade;
        row.task = Some(slug.into());
        row.branch = Some(slug.into());
        row.base_commit = Some(head.clone());
        row.state = State::Creating;
        row.created_op = Some(request.op_id);
        let id = row.id.clone();

        let reason = create::creation_lock(request.op_id);
        let mut verified = None;
        if disk == "leftovers" {
            f.git(&f.repo, &["branch", slug]);
            fs::create_dir_all(&path).unwrap();
        } else if disk != "gone" {
            let lock = if disk == "foreign" {
                "not the ADE lock"
            } else {
                &reason
            };
            f.git(
                &f.repo,
                &[
                    "worktree", "add", "--lock", "--reason", lock, "-b", slug, &row.path, &head,
                ],
            );
            let list = read_git_worktrees(&f.runner, &f.repo).unwrap();
            let item = registry::find_listed(&before, &row, &list)
                .unwrap()
                .unwrap();
            if phase == "verified" {
                verified = Some(registry::inspect_checkout(&before, item).unwrap());
            }
            if disk == "incomplete" || disk == "different" {
                f.git(
                    &path,
                    &["commit", "--allow-empty", "-m", "changed checkout head"],
                );
            }
            if disk == "unlocked" || disk == "vanished" {
                f.git(&f.repo, &["worktree", "unlock", &row.path]);
            }
            if disk == "vanished" {
                f.git(&f.repo, &["worktree", "remove", &row.path]);
            }
        }

        let plan = Effect::Create(CreatePlan {
            branch: slug.into(),
            mode: BranchMode::New,
            commit: head.clone(),
            verified,
        });
        let pending = Pending::new(&request, row, phase, plan).unwrap();
        assert!(
            pending
                .admit::<JsonObject>(&before, Some(Change::PutWorktree(&pending.row)))
                .unwrap()
                .is_none()
        );
        let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
        let recovered = GitContext {
            core_instance: "restart",
            ..f.context(&store)
        };
        settle_git_step(
            &recovered,
            &turn,
            &project,
            &record(&store, request.op_id),
            &listed,
        )
        .unwrap();
        let row = store.lock().unwrap().worktree(&id).unwrap();
        let completion = record(&store, request.op_id).finished.unwrap().1;
        match wanted {
            "ready" => {
                let row = row.unwrap();
                assert_eq!(row.state, State::Ready, "{slug}");
                assert!(row.locked.is_none(), "{slug}");
                assert!(matches!(completion, Completion::Succeeded(_)), "{slug}");
            }
            "discovered" => assert_eq!(row.unwrap().origin, Origin::Discovered, "{slug}"),
            "failed" => assert_eq!(row.unwrap().state, State::Failed, "{slug}"),
            _ => assert!(row.is_none(), "{slug}"),
        }
        if let Some((key, value)) = detail {
            let Completion::Failed(error) = completion else {
                panic!("expected {slug} to fail")
            };
            assert_eq!(error.details[key], value, "{slug}");
        }
    }
}

#[test]
fn removal_settlement_table_after_restart() {
    use super::operation::{Effect, Pending, RemovePlan};
    use crate::store::Completion;
    use crate::wire::worktrees::{Evidence, EvidenceKind};

    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let before = f.context(&store);
    let head = create::resolve_ref(&f.runner, &f.repo, "refs/heads/main")
        .unwrap()
        .unwrap();
    let turn = f.queue.enter(&project.common_dir).unwrap();

    for (slug, phase, disk, result, detail) in [
        ("checked-present", "checked", "present", "restored", None),
        (
            "checked-missing",
            "checked",
            "gone",
            "failed",
            Some("found"),
        ),
        (
            "removing-present",
            "removing_tree",
            "present",
            "restored",
            None,
        ),
        ("removing-gone", "removing_tree", "gone", "not_tried", None),
        (
            "removing-leftover",
            "removing_tree",
            "leftover",
            "failed",
            Some("leftover_path"),
        ),
        (
            "removing-file-id",
            "removing_tree",
            "new_inode",
            "failed",
            Some("leftover_path"),
        ),
        ("removed", "tree_removed", "gone", "not_tried", None),
        (
            "delete-absent",
            "deleting_branch",
            "absent_branch",
            "deleted",
            None,
        ),
        (
            "delete-same",
            "deleting_branch",
            "gone",
            "interrupted",
            None,
        ),
        (
            "delete-moved",
            "deleting_branch",
            "moved_branch",
            "moved",
            None,
        ),
        (
            "delete-failed",
            "deleting_branch",
            "gone",
            "git_failed",
            None,
        ),
        (
            "delete-possible",
            "deleting_branch",
            "gone",
            "interrupted",
            None,
        ),
    ] {
        let request = request("worktree.remove");
        let path = f.target(slug);
        f.add(&path, slug);
        if disk == "moved_branch" {
            f.git(&path, &["commit", "--allow-empty", "-m", "new tip"]);
        }
        let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
        let item = listed
            .iter()
            .find(|item| item.branch.as_deref() == Some(slug))
            .unwrap();
        let mut row = registry::discovered(&before, &project, item, false).unwrap();
        let recorded = registry::inspect_checkout(&before, item).unwrap();
        row.state = State::Removing;
        row.prior_state = Some(State::Ready);
        let id = row.id.clone();
        let effect = Effect::Remove(Box::new(RemovePlan {
            evidence: Evidence {
                kind: EvidenceKind::Merged,
                r#ref: Some("refs/heads/main".into()),
                commit: Some(head.clone()),
            },
            repository: (&project).into(),
            recorded,
            branch_tip: Some(head.clone()),
            delete_branch: true,
            default_branch: Some("main".into()),
            prior_failure: None,
            branch_deleted: false,
            record: Default::default(),
        }));
        let mut operation = Pending::new(&request, row, phase, effect).unwrap();
        assert!(
            operation
                .admit::<JsonObject>(&before, Some(Change::PutWorktree(&operation.row)))
                .unwrap()
                .is_none()
        );
        if disk == "new_inode" {
            let old = f.root.path().join("old-inode");
            fs::rename(&path, &old).unwrap();
            fs::create_dir(&path).unwrap();
            fs::copy(old.join(".git"), path.join(".git")).unwrap();
        } else if disk != "present" {
            f.git(&f.repo, &["worktree", "remove", path.to_str().unwrap()]);
            if disk == "leftover" {
                fs::create_dir(&path).unwrap();
            } else if disk == "absent_branch" {
                f.git(&f.repo, &["branch", "-d", slug]);
            }
        }
        let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
        let recovered = GitContext {
            core_instance: "restart",
            ..f.context(&store)
        };
        let mut succeeded_with_holder = None;
        if slug == "delete-failed" {
            let result = remove::settle_remove(
                &before,
                &project,
                &mut operation,
                &listed,
                runner::git_failure("Branch deletion failed"),
                false,
            )
            .unwrap();
            assert_eq!(
                result.branch.reason,
                Some(crate::wire::worktrees::KeepReason::GitFailed)
            );
        } else {
            if slug == "delete-possible" {
                operation
                    .launch(&before, phase, &project.canonical_path)
                    .unwrap();
                operation.plan.launch.as_mut().unwrap().boot = Uuid::now_v7().to_string();
                operation.progress.survivors = crate::wire::terminals::Survivors::Possible;
                let result = remove::finish_branch_with_survivors(
                    &before,
                    &mut operation,
                    runner::git_failure("Branch deletion failed"),
                )
                .unwrap();
                assert_eq!(
                    result.branch.reason,
                    Some(crate::wire::worktrees::KeepReason::Interrupted)
                );
                let retained = store.lock().unwrap().worktree(&id).unwrap().unwrap();
                assert_eq!(retained.state, State::Failed);
                assert_eq!(
                    project_holders(&before, &project.id).unwrap()[&id],
                    [Holder::PossibleGitSurvivors {
                        op_id: request.op_id.to_string()
                    }]
                );
                succeeded_with_holder = record(&store, request.op_id).finished;
            }
            settle_git_step(
                &recovered,
                &turn,
                &project,
                &record(&store, request.op_id),
                &listed,
            )
            .unwrap();
        }
        let row = store.lock().unwrap().worktree(&id).unwrap();
        let after = record(&store, request.op_id);
        if let Some(succeeded) = succeeded_with_holder {
            assert_eq!(after.finished.as_ref(), Some(&succeeded));
            assert_eq!(
                after.progress.survivors,
                crate::wire::terminals::Survivors::None
            );
        }
        let completion = after.finished.unwrap().1;
        if result == "restored" {
            assert_eq!(row.unwrap().state, State::Ready, "{slug}");
            assert!(matches!(completion, Completion::Failed(_)), "{slug}");
        } else if result == "failed" {
            assert!(row.is_none(), "{slug}");
            let Completion::Failed(error) = completion else {
                panic!("expected {slug} to fail")
            };
            assert!(error.details.contains_key(detail.unwrap()), "{slug}");
        } else {
            assert!(row.is_none(), "{slug}");
            let Completion::Succeeded(outcome) = completion else {
                panic!("expected {slug} to succeed")
            };
            assert_eq!(
                outcome["branch"][if result == "deleted" {
                    "outcome"
                } else {
                    "reason"
                }],
                result,
                "{slug}"
            );
        }
    }
}

#[test]
fn remove_unpublished_detached_head_reports_checked_refs() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("detached");
    f.git(
        &f.repo,
        &[
            "worktree",
            "add",
            "--detach",
            path.to_str().unwrap(),
            "HEAD",
        ],
    );
    f.git(
        &path,
        &["commit", "--allow-empty", "-m", "local detached commit"],
    );
    let row = f.list(&context, &project).worktrees.pop().unwrap();
    let failure =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(failure.code, "branch_not_merged_or_pushed");
    assert_eq!(failure.details["branch"], "");
    assert_eq!(failure.details["checked"][0]["ref"], "refs/heads/main");
    assert!(path.exists());
}

#[test]
fn remove_accepts_remote_tracking_evidence_without_deleting_the_branch() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("published");
    f.add(&path, "published");
    f.git(&path, &["commit", "--allow-empty", "-m", "unmerged"]);
    f.git(&path, &["branch", "local-upstream"]);
    f.git(&path, &["branch", "--set-upstream-to=local-upstream"]);
    let row = f.list(&context, &project).worktrees.pop().unwrap();

    let failure =
        remove_worktree(&context, &request("worktree.remove"), remove_args(&row.id)).unwrap_err();
    assert_eq!(failure.code, "branch_not_merged_or_pushed");

    f.git(
        &f.repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/project.git",
        ],
    );
    f.git(
        &path,
        &["update-ref", "refs/remotes/origin/published", "HEAD"],
    );
    f.git(&path, &["branch", "--set-upstream-to=origin/published"]);
    let mut args = remove_args(&row.id);
    args.delete_branch = Some(true);
    let failure = remove_worktree(&context, &request("worktree.remove"), args.clone()).unwrap_err();
    assert_eq!(failure.code, "branch_not_merged");
    assert!(path.is_dir());

    args.delete_branch = None;
    let removed = remove_worktree(&context, &request("worktree.remove"), args).unwrap();
    assert_eq!(
        removed.evidence.kind,
        crate::wire::worktrees::EvidenceKind::Pushed
    );
    assert_eq!(
        removed.evidence.r#ref.as_deref(),
        Some("refs/remotes/origin/published")
    );
    assert_eq!(removed.branch.outcome, BranchDisposition::NotRequested);
    assert!(!path.exists());
    assert!(
        create::resolve_ref(&f.runner, &f.repo, "refs/heads/published")
            .unwrap()
            .is_some()
    );
}

#[test]
fn remove_unborn_checkout_has_no_branch_ref_to_delete() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let path = f.target("unborn");
    f.add(&path, "temporary");
    f.git(&path, &["switch", "--orphan", "vacant"]);
    let row = f.list(&context, &project).worktrees.pop().unwrap();
    assert_eq!(row.branch.as_deref(), Some("vacant"));
    assert!(row.head.is_none());
    let mut args = remove_args(&row.id);
    args.delete_branch = Some(true);
    let result = remove_worktree(&context, &request("worktree.remove"), args).unwrap();
    assert_eq!(
        result.evidence.kind,
        crate::wire::worktrees::EvidenceKind::Unborn
    );
    assert_eq!(result.branch.outcome, BranchDisposition::NotFound);
    assert!(!path.exists());
}

#[test]
fn unrecorded_session_launch_fences_the_row_but_a_job_launch_clears() {
    use super::operation::{CreatePlan, Effect, Pending};
    use crate::store::Completion;

    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let before = f.context(&store);
    let listed = read_git_worktrees(&f.runner, &f.repo).unwrap();
    let main = registry::discovered(&before, &project, &listed[0], true).unwrap();
    let turn = f.queue.enter(&project.common_dir).unwrap();
    let restarted = GitContext {
        core_instance: "restart",
        ..f.context(&store)
    };
    for (slug, kind) in [("job", UnitKind::Job), ("session", UnitKind::Session)] {
        let request = request("worktree.create");
        let mut row = main.clone();
        row.id = Uuid::now_v7().to_string();
        row.path = f.target(slug).to_string_lossy().into_owned();
        row.canonical_path = Some(
            f.runner
                .platform
                .paths
                .canonicalize(Path::new(&row.path))
                .unwrap(),
        );
        row.state = State::Creating;
        row.origin = Origin::Ade;
        row.location = crate::wire::worktrees::Location::Sibling;
        row.created_op = Some(request.op_id);
        row.file_id = None;
        row.admin_dir = None;
        row.task = Some(slug.into());
        let id = row.id.clone();
        let plan = Effect::Create(CreatePlan {
            branch: slug.into(),
            mode: BranchMode::New,
            commit: main.head.clone().unwrap(),
            verified: None,
        });
        let mut pending = Pending::new(&request, row, "prepared", plan).unwrap();
        pending
            .admit::<JsonObject>(&before, Some(Change::PutWorktree(&pending.row)))
            .unwrap();
        pending
            .launch(&before, "adding", &project.canonical_path)
            .unwrap();
        pending.progress.unit_kind = Some(kind);
        pending.set_phase(&before, "adding").unwrap();
        let run = record(&store, request.op_id);
        assert!(run.progress.trees.is_empty());
        settle_git_step(&restarted, &turn, &project, &run, &listed).unwrap();
        let stored = record(&store, request.op_id);
        let Some((_, Completion::Failed(failure))) = stored.finished else {
            panic!("interrupted receipt")
        };
        assert_eq!(failure.code, "interrupted");
        if kind == UnitKind::Session {
            assert_eq!(failure.details["survivors"], "possible");
            assert_eq!(
                store.lock().unwrap().worktree(&id).unwrap().unwrap().state,
                State::Failed
            );
            assert!(project_holders(&restarted, &project.id).unwrap()[&id].iter().any(|holder| matches!(
                holder, Holder::PossibleGitSurvivors { op_id } if op_id == &request.op_id.to_string()
            )));
        } else {
            assert!(store.lock().unwrap().worktree(&id).unwrap().is_none());
        }
    }
}

#[test]
fn review_coverage_compares_whole_trees_after_moving_a_change() {
    use crate::{
        tasks::coverage::{Coverage, coverage},
        wire::tasks::TaskSubject,
    };

    let Some(fixture) = Fixture::new() else {
        return;
    };
    let repo = &fixture.repo;
    let git = |args: &[&str]| {
        String::from_utf8(fixture.git(repo, args))
            .unwrap()
            .trim()
            .to_owned()
    };
    let commit = |file: &str, text: &str| {
        fs::write(repo.join(file), text).unwrap();
        git(&["add", "--", file]);
        git(&["commit", "-m", file]);
        git(&["rev-parse", "HEAD"])
    };
    let subject = |base: &str, head: &str| TaskSubject::Commit {
        base: base.into(),
        head: head.into(),
    };
    let base = commit("reviewed.txt", "original\n");
    git(&["switch", "-c", "topic"]);
    let head = commit("reviewed.txt", "reviewed change\n");
    let reviewed = subject(&base, &head);
    let check = |expected: Coverage, from: &TaskSubject, to: &TaskSubject| {
        assert_eq!(
            coverage(Some((&fixture.runner, repo)), from, to).unwrap(),
            expected
        );
    };
    git(&["switch", "main"]);
    let new_base = commit("target.txt", "new target\n");
    git(&["switch", "-c", "rebased", &head]);
    git(&["rebase", "main"]);
    let rebased = git(&["rev-parse", "HEAD"]);
    check(Coverage::Carried, &reviewed, &subject(&new_base, &rebased));
    git(&["commit", "--allow-empty", "-m", "empty"]);
    let empty = git(&["rev-parse", "HEAD"]);
    check(Coverage::Carried, &reviewed, &subject(&new_base, &empty));
    let changed = commit("reviewed.txt", "reviewed change\nadditional line\n");
    check(Coverage::Stale, &reviewed, &subject(&new_base, &changed));
    git(&["switch", "topic"]);
    git(&["merge", "--no-edit", "main"]);
    let merged = git(&["rev-parse", "HEAD"]);
    check(Coverage::Carried, &reviewed, &subject(&new_base, &merged));
    git(&["switch", "-c", "lower", "main"]);
    let lower = commit("lower.txt", "lower task\n");
    git(&["switch", "-c", "stacked"]);
    git(&["cherry-pick", &head]);
    let stacked = git(&["rev-parse", "HEAD"]);
    check(Coverage::Carried, &reviewed, &subject(&lower, &stacked));
    check(
        Coverage::Stale,
        &subject(&lower, &stacked),
        &subject(&new_base, &stacked),
    );

    git(&["switch", "-c", "conflict-base", &base]);
    let conflict_base = commit("reviewed.txt", "competing change\n");
    git(&["switch", "-c", "resolved"]);
    let resolved = commit("reviewed.txt", "resolved change\n");
    check(
        Coverage::Stale,
        &reviewed,
        &subject(&conflict_base, &resolved),
    );

    let (platform, fake_git) = fake::platform(FakeConfig::new(
        fixture.root.path().join("old-git-platform"),
    ))
    .unwrap();
    let program = fixture.root.path().join("old-git");
    fake_git.register_program(
        &program,
        Arc::new(|ctx, args| {
            if args.iter().any(|arg| arg == "--version") {
                ctx.write_out(b"git version 2.39.0\n").unwrap();
                ctx.exit(0);
            } else {
                assert!(args.iter().any(|arg| arg.starts_with("--merge-base=")));
                ctx.exit(129);
            }
        }),
    );
    let runner = GitRunner::new(Arc::new(platform), Arc::new(Mutex::new(UnitKind::Unknown)));
    refresh_git(&runner, repo, Some(program), Environment::new()).unwrap();
    let older =
        |offered: &TaskSubject| coverage(Some((&runner, repo)), &reviewed, offered).unwrap();
    assert_eq!(older(&reviewed), Coverage::Same);
    assert_eq!(older(&subject(&new_base, &rebased)), Coverage::Stale);
}
