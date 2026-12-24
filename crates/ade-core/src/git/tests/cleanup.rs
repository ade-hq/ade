//! Which task folders may go (core-ipc.md 4.4.9), judged on real repositories.

use std::io::Write;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{Connection, params, types::Value as Sql};
use serde_json::Value;

use super::*;
use crate::store::{EndReason, GenerationRecord, GenerationState, TerminalRecord};
use crate::wire::common::Size;
use crate::wire::terminals::{self, Shell, Survivors};
use crate::wire::worktrees::{
    CleanupFolder, CleanupMode, CleanupPlanArgs, CleanupPlanResult, CleanupProjectMode,
    EvidenceKind, FolderHold, FolderReason, PinArgs, RemoveResult,
};

mod removal;

const MAIN_FILES: [(&str, &str); 2] = [("tracked.txt", "one\n"), ("other.txt", "two\n")];

struct Case {
    store: Mutex<Store>,
    project: ProjectRecord,
    _guard: InstanceGuard,
    f: Fixture,
}

struct Folder {
    id: String,
    path: PathBuf,
}

/// A program that the person left running in a folder.
struct Program(Child);

impl Program {
    fn start(dir: &Path) -> Self {
        let child = Command::new("sleep")
            .arg("300")
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Some cases need what only some systems can do. The log counts the ones that did not run, past
/// the test harness, which shows no output of a case that passed.
pub(super) fn left_out(why: &str) {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let thread = std::thread::current();
    let case = thread.name().unwrap_or("a case");
    let line = format!("\nleft out, {count} so far: {case}: {why}\n");
    std::io::stderr().write_all(line.as_bytes()).unwrap();
}

fn id() -> String {
    Uuid::now_v7().to_string()
}

/// Every entry below a folder, with what a write to it would change.
fn entries(dir: &Path, found: &mut Vec<(PathBuf, std::time::SystemTime, Vec<u8>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap();
        let content = if kind.is_file() {
            // One case makes a file that nobody can read.
            fs::read(&path).unwrap_or_default()
        } else {
            Vec::new()
        };
        found.push((path.clone(), kind.modified().unwrap(), content));
        if kind.is_dir() {
            entries(&path, found);
        }
    }
}

impl Case {
    fn new() -> Option<Self> {
        Self::with_files(&MAIN_FILES)
    }

    /// A project whose main branch has these files.
    fn with_files(files: &[(&str, &str)]) -> Option<Self> {
        let f = Fixture::new()?;
        for (path, text) in files {
            write(&f.repo.join(path), text);
        }
        f.git(&f.repo, &["add", "--all", "--force"]);
        f.git(&f.repo, &["commit", "-m", "files"]);
        let (guard, store, project) = f.store();
        Some(Self {
            store,
            project,
            _guard: guard,
            f,
        })
    }

    fn programs_are_told(&self) -> bool {
        let told = ade_platform::processes_in(&self.project.canonical_path).is_some();
        assert!(told || std::env::consts::OS != "linux");
        told
    }

    /// For a case that expects a folder which nothing keeps, also not from the automatic pass.
    fn where_programs_are_told(self) -> Option<Self> {
        if self.programs_are_told() {
            return Some(self);
        }
        left_out("the system cannot tell which programs work in a folder");
        None
    }

    fn context(&self) -> GitContext<'_> {
        self.f.context(&self.store)
    }

    fn db(&self) -> Connection {
        let state = &self.f.runner.platform.paths.dirs().state;
        let db = Connection::open(state.join("ade.sqlite3")).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        db
    }

    fn sql(&self, sql: &str, args: impl rusqlite::Params) {
        self.db().execute(sql, args).unwrap();
    }

    /// A folder ADE made for a task, on a branch of its own at main's commit.
    fn folder(&self, task: &str) -> Folder {
        let made = create_worktree(
            &self.context(),
            &request("worktree.create"),
            create_args(&self.project, task),
        )
        .unwrap()
        .worktree;
        Folder {
            id: made.id,
            path: self.f.target(task),
        }
    }

    /// The same with its task closed: nothing keeps it.
    fn done(&self, task: &str) -> Folder {
        let folder = self.folder(task);
        self.task(&folder, Some(1));
        folder
    }

    /// The registry as it is after ADE listed the folders again.
    fn refresh(&self) -> ListResult {
        self.f.list(&self.context(), &self.project)
    }

    fn head(&self, dir: &Path) -> String {
        String::from_utf8(self.f.git(dir, &["rev-parse", "HEAD"]))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn commit(&self, dir: &Path, text: &str) -> String {
        write(&dir.join("tracked.txt"), text);
        self.f.git(dir, &["commit", "--all", "-m", text]);
        self.refresh();
        self.head(dir)
    }

    /// What `git push -u` leaves behind.
    fn push(&self, folder: &Folder, branch: &str) {
        let remotes = self.f.git(&self.f.repo, &["remote"]);
        if remotes.is_empty() {
            let url = "https://example.invalid/project.git";
            self.f.git(&self.f.repo, &["remote", "add", "origin", url]);
        }
        let reference = format!("refs/remotes/origin/{branch}");
        self.f
            .git(&folder.path, &["update-ref", &reference, "HEAD"]);
        let upstream = format!("--set-upstream-to=origin/{branch}");
        self.f.git(&folder.path, &["branch", &upstream]);
    }

    /// A commit of the main branch that the local one lacks: the person has not updated it.
    fn main_left_behind(&self) -> String {
        let main = &self.f.repo;
        let merged = self.commit(main, "merged by somebody else\n");
        self.f.git(main, &["reset", "--hard", "HEAD~1"]);
        self.refresh();
        merged
    }

    /// What `git fetch` leaves behind when the remote's main branch is at this commit.
    fn fetched(&self, remote: &str, commit: &str) {
        let main = &self.f.repo;
        let remotes = String::from_utf8(self.f.git(main, &["remote"])).unwrap();
        if !remotes.lines().any(|name| name == remote) {
            let url = format!("https://example.invalid/{remote}.git");
            self.f.git(main, &["remote", "add", remote, &url]);
        }
        let reference = format!("refs/remotes/{remote}/main");
        self.f.git(main, &["update-ref", &reference, commit]);
    }

    /// A folder whose branch starts at this commit, with its task closed.
    fn done_from(&self, task: &str, base: &str) -> Folder {
        let mut args = create_args(&self.project, task);
        args.base.as_mut().unwrap().r#ref = base.into();
        let made = create_worktree(&self.context(), &request("worktree.create"), args)
            .unwrap()
            .worktree;
        let folder = Folder {
            id: made.id,
            path: self.f.target(task),
        };
        self.task(&folder, Some(1));
        folder
    }

    /// The person's own removal, the branch included.
    fn remove(&self, folder: &Folder) -> Result<RemoveResult, Error> {
        let mut args = remove_args(&folder.id);
        args.delete_branch = Some(true);
        remove_worktree(&self.context(), &request("worktree.remove"), args)
    }

    fn branch(&self, name: &str) -> Option<String> {
        let reference = format!("refs/heads/{name}");
        create::resolve_ref(&self.f.runner, &self.f.repo, &reference).unwrap()
    }

    #[track_caller]
    fn goes_with_its_branch(&self, folder: &Folder, reference: &str, commit: &str) {
        let removed = self.remove(folder).unwrap();
        assert_eq!(removed.evidence.kind, EvidenceKind::Merged);
        assert_eq!(removed.evidence.r#ref.as_deref(), Some(reference));
        assert_eq!(removed.evidence.commit.as_deref(), Some(commit));
        assert_eq!(removed.branch.outcome, BranchDisposition::Deleted);
        assert!(!folder.path.exists());
        let branch = folder.path.file_name().unwrap().to_str().unwrap();
        assert_eq!(self.branch(branch), None);
    }

    /// The removal is refused with the refs it compared, and nothing is gone.
    #[track_caller]
    fn stays(&self, folder: &Folder, checked: Value) {
        let failure = self.remove(folder).unwrap_err();
        assert_eq!(failure.code, "branch_not_merged_or_pushed");
        assert_eq!(failure.details["checked"], checked);
        assert!(!failure.admitted);
        assert!(folder.path.is_dir());
        let branch = folder.path.file_name().unwrap().to_str().unwrap();
        assert!(self.branch(branch).is_some());
    }

    fn task(&self, folder: &Folder, closed_at: Option<i64>) -> String {
        let task = id();
        let state = if closed_at.is_some() {
            "closed"
        } else {
            "open"
        };
        self.sql(
            "INSERT INTO tasks (id, project_id, key, title, kind, worktree_id, state, last_step,
                 created_by, created_at, opened_at, updated_at, closed_at)
             VALUES (?1, ?2, ?1, 'Task', 'implementation', ?3, ?4, 'pm', '{\"kind\":\"owner\"}',
                 1, 1, 1, ?5)",
            params![task, self.project.id, folder.id, state, closed_at],
        );
        task
    }

    /// The receipt of a squash merge of the task at this head.
    fn squashed(&self, task: &str, head: &str, commit: &str, at: i64) {
        let receipt = id();
        self.sql(
            "INSERT INTO merge_receipts VALUES (?1, ?2, 'merged', ?3, ?4)",
            params![
                receipt,
                self.project.id,
                json!({"method": "squash", "commit": commit}).to_string(),
                at
            ],
        );
        self.sql(
            "INSERT INTO merge_members VALUES (?1, 0, ?2, 'merged', ?3)",
            params![
                receipt,
                task,
                json!({"subject": {"kind": "commit", "head": head}}).to_string()
            ],
        );
    }

    fn role(&self, folder: &Folder) -> String {
        let role = id();
        self.sql(
            "INSERT INTO roles (id, project_id, key, title, client, worktree_id, state,
                 created_at, updated_at)
             VALUES (?1, ?2, ?1, 'Worker', 'claude_code', ?3, 'never_started', 1, 1)",
            params![role, self.project.id, folder.id],
        );
        role
    }

    /// ADE brings the folder's agent back after a crash.
    fn recovering(&self, folder: &Folder) {
        self.sql(
            "INSERT INTO recovery_episodes (id, project_id, role_id, terminal_id, generation,
                 current_generation, cause, state, revision, attempts, deadline_at, opened_at)
             VALUES (?1, ?2, ?3, ?1, 1, 1, 'crash', 'waiting', 1, 0, 9, 1)",
            params![id(), self.project.id, self.role(folder)],
        );
    }

    fn run_in(&self, folder: &Folder) {
        let binding = json!({
            "revision": "1", "label": "Run", "command": "true", "worktree_id": folder.id,
            "last_cwd": folder.path, "bound_by": null, "bound_at": 1, "consent": null,
        });
        self.sql(
            "INSERT INTO project_run_bindings VALUES (?1, ?2)",
            params![self.project.id, binding.to_string()],
        );
    }

    fn lock(&self, folder: &Folder, reason: &str) {
        let path = folder.path.to_str().unwrap();
        self.f.git(
            &self.f.repo,
            &["worktree", "lock", "--reason", reason, path],
        );
    }

    fn submodule(&self, folder: &Folder) {
        let entry = format!("160000,{},library", self.head(&folder.path));
        self.f.git(
            &folder.path,
            &["update-index", "--add", "--cacheinfo", &entry],
        );
    }

    fn state(&self, folder: &Folder, state: &str) {
        self.sql(
            "UPDATE worktrees SET state = ?2 WHERE id = ?1",
            params![folder.id, state],
        );
    }

    fn pin(&self, folder: &Folder, pinned: bool) -> Option<String> {
        let args = PinArgs {
            worktree_id: folder.id.clone(),
            pinned,
        };
        pin_worktree(&self.context(), &args)
            .unwrap()
            .worktree
            .pinned_at
            .expect("the Git layer always has the pin")
    }

    /// A tab in the folder: running, or gone with processes that may still be there.
    fn tab(&self, folder: &Folder, running: bool) -> String {
        let paths = &self.f.runner.platform.paths;
        let cwd = paths.canonicalize(&folder.path).unwrap();
        let at = now();
        let terminal = TerminalRecord {
            id: id(),
            project_id: Some(self.project.id.clone()),
            worktree_id: Some(folder.id.clone()),
            cwd: folder.path.to_string_lossy().into_owned(),
            cwd_canonical: cwd.clone(),
            shell: Shell {
                program: "/bin/sh".into(),
                args: Vec::new(),
            },
            env_names: Vec::new(),
            title_user: None,
            size: Size { cols: 80, rows: 24 },
            state: if running {
                terminals::State::Running
            } else {
                terminals::State::Exited
            },
            generation: 1,
            position: 0,
            created_at: at,
            updated_at: at,
            closed_at: None,
        };
        let mut store = self.store.lock().unwrap();
        store.apply(&[Change::PutTerminal(&terminal)]).unwrap();
        if !running {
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
                core_instance: "git-test-instance".into(),
                started_at: at,
                ended_at: Some(at),
                end_reason: Some(EndReason::Closed),
                exit_status: None,
                forced: Some(false),
                final_seq: Some(0),
                survivors: Survivors::Possible,
            };
            store.apply(&[Change::PutGeneration(&generation)]).unwrap();
        }
        terminal.id
    }

    /// The removal that Git began for this branch and commit and did not end.
    fn cut_off(&self, folder: &Folder, build_folders: &[&str]) {
        let failure = json!({
            "code": "git_failed", "message": "The removal did not finish", "retryable": false,
            "admitted": true,
            "details": {
                "finding": "partly_removed",
                "branch": folder.path.file_name().unwrap().to_str().unwrap(),
                "head": self.head(&folder.path),
                "build_folders": build_folders,
            },
        });
        self.sql(
            "UPDATE worktrees SET state = 'failed', failure = ?2 WHERE id = ?1",
            params![folder.id, failure.to_string()],
        );
    }

    fn registry(&self) -> Vec<(String, Vec<Vec<Sql>>)> {
        let db = self.db();
        let tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        tables
            .into_iter()
            .map(|table| {
                let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
                let columns = statement.column_count();
                let rows = statement
                    .query_map([], |row| (0..columns).map(|at| row.get(at)).collect())
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap();
                (table, rows)
            })
            .collect()
    }

    fn disk(&self) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
        let mut found = Vec::new();
        entries(self.f.projects.as_path(), &mut found);
        found.sort();
        found
    }

    /// Every plan of these cases also shows that it wrote nothing: not to the registry, not to a
    /// folder, not to Git's own files, and that it told nobody of a change.
    fn plan(&self, worktree_ids: Option<Vec<String>>, after: Option<String>) -> CleanupPlanResult {
        let (registry, disk) = (self.registry(), self.disk());
        let mut context = self.context();
        context.publish = &|_| panic!("a plan published an event");
        let args = CleanupPlanArgs {
            project_id: self.project.id.clone(),
            worktree_ids,
            after,
        };
        let plan = cleanup_plan(&context, &args).unwrap();
        assert!(
            registry == self.registry(),
            "the plan wrote to the registry"
        );
        assert!(disk == self.disk(), "the plan wrote to the disk");
        plan
    }

    fn judged(&self, folder: &str) -> CleanupFolder {
        let mut folders = self.plan(Some(vec![folder.to_owned()]), None).folders;
        assert_eq!(folders.len(), 1);
        folders.remove(0)
    }

    #[track_caller]
    fn free(&self, folder: &Folder) {
        let judged = self.judged(&folder.id);
        assert_eq!((judged.reason, judged.holds), (None, None), "{judged:?}");
        assert!(judged.details.is_empty(), "{judged:?}");
    }

    #[track_caller]
    fn keeps(&self, folder: &Folder, reason: FolderReason, holds: FolderHold, details: Value) {
        let judged = self.judged(&folder.id);
        assert_eq!(
            (judged.reason, judged.holds),
            (Some(reason), Some(holds)),
            "{judged:?}"
        );
        assert_eq!(Value::Object(judged.details), details, "{reason:?}");
    }

    #[track_caller]
    fn keeps_all(&self, folder: &Folder, reason: FolderReason, details: Value) {
        self.keeps(folder, reason, FolderHold::All, details);
    }
}

#[test]
fn rows_1_to_11_each_keep_a_folder_that_nothing_else_keeps() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let main = case.refresh().worktrees.remove(0);
    let main = Folder {
        id: main.id,
        path: case.f.repo.clone(),
    };
    case.keeps_all(&main, FolderReason::MainFolder, json!({}));

    let free = case.done("free");
    case.free(&free);

    let folder = case.done("pinned");
    case.pin(&folder, true);
    case.keeps_all(&folder, FolderReason::Pinned, json!({}));
    case.pin(&folder, false);
    case.free(&folder);

    let path = case.f.projects.as_path().join("elsewhere");
    case.f.add(&path, "elsewhere");
    let listed = case.refresh().worktrees;
    let external = listed
        .iter()
        .find(|row| row.branch.as_deref() == Some("elsewhere"));
    let external = Folder {
        id: external.unwrap().id.clone(),
        path,
    };
    case.keeps_all(&external, FolderReason::External, json!({}));

    let folder = case.done("busy");
    for state in ["creating", "removing"] {
        case.state(&folder, state);
        case.keeps_all(&folder, FolderReason::Busy, json!({}));
    }
    case.state(&folder, "ready");

    let folder = case.done("missing");
    fs::remove_dir_all(&folder.path).unwrap();
    case.refresh();
    let judged = case.judged(&folder.id);
    assert_eq!(judged.reason, Some(FolderReason::Missing));
    assert_eq!(judged.holds, Some(FolderHold::All));
    assert!(judged.details["prunable"].is_string(), "{judged:?}");

    let folder = case.done("in-use");
    let tab = case.tab(&folder, true);
    case.keeps_all(&folder, FolderReason::InUse, json!({"terminal_ids": [tab]}));

    let folder = case.done("may-be-in-use");
    case.tab(&folder, false);
    case.keeps_all(&folder, FolderReason::MayBeInUse, json!({}));

    let folder = case.done("outside-program");
    fs::create_dir(folder.path.join("below")).unwrap();
    let program = Program::start(&folder.path.join("below"));
    case.keeps_all(
        &folder,
        FolderReason::OutsideProgram,
        json!({"programs": ["sleep"]}),
    );
    drop(program);
    case.free(&folder);

    let folder = case.done("will-resume");
    case.recovering(&folder);
    case.keeps_all(&folder, FolderReason::WillResume, json!({}));

    let folder = case.done("task-open");
    let open = case.task(&folder, None);
    case.keeps_all(&folder, FolderReason::TaskOpen, json!({"task_ids": [open]}));

    let folder = case.done("run-folder");
    case.run_in(&folder);
    case.keeps_all(&folder, FolderReason::RunFolder, json!({}));
}

#[test]
fn rows_12_to_20_each_keep_a_folder_that_nothing_else_keeps() {
    let Some(case) = Case::with_files(&[("tracked.txt", "one\n"), (".gitignore", "*.local\n")])
        .and_then(Case::where_programs_are_told)
    else {
        return;
    };
    let folder = case.done("locked");
    case.lock(&folder, "on a disk that is away");
    case.keeps_all(
        &folder,
        FolderReason::Locked,
        json!({"lock_reason": "on a disk that is away"}),
    );

    let folder = case.done("submodules");
    case.submodule(&folder);
    case.keeps_all(&folder, FolderReason::Submodules, json!({}));

    let folder = case.done("uncommitted");
    write(&folder.path.join("tracked.txt"), "changed\n");
    write(&folder.path.join("new/one.txt"), "new\n");
    write(&folder.path.join("new/two.txt"), "new\n");
    case.keeps_all(
        &folder,
        FolderReason::Uncommitted,
        json!({"modified": 1, "untracked": 2}),
    );

    let folder = case.done("not-in-main");
    let head = case.commit(&folder.path, "own work\n");
    let judged = case.judged(&folder.id);
    assert_eq!(judged.head.as_deref(), Some(head.as_str()));
    assert_eq!(judged.branch.as_deref(), Some("not-in-main"));
    case.keeps_all(
        &folder,
        FolderReason::NotInMain,
        json!({"merge_recorded": false}),
    );
    case.push(&folder, "not-in-main");
    case.keeps(
        &folder,
        FolderReason::PushedOnly,
        FolderHold::Automatic,
        json!({"merge_recorded": false}),
    );

    let folder = case.done("ignored-files");
    write(&folder.path.join("notes/a.local"), "mine\n");
    write(&folder.path.join("notes/b.local"), "mine\n");
    write(&folder.path.join("c.local"), "mine\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({
            "groups": [{"path": "c.local", "files": 1}, {"path": "notes", "files": 2}],
            "count": 3,
        }),
    );

    let path = case.f.target("by-hand");
    case.f.add(&path, "by-hand");
    let listed = case.refresh().worktrees;
    let by_hand = listed
        .iter()
        .find(|row| row.branch.as_deref() == Some("by-hand"));
    let by_hand = Folder {
        id: by_hand.unwrap().id.clone(),
        path,
    };
    case.task(&by_hand, Some(1));
    case.keeps(
        &by_hand,
        FolderReason::NotByAde,
        FolderHold::Automatic,
        json!({}),
    );

    let folder = case.folder("no-task");
    case.keeps(
        &folder,
        FolderReason::NoClosedTask,
        FolderHold::Automatic,
        json!({}),
    );
    assert_eq!(case.judged(&folder.id).task_ids, Vec::<String>::new());
}

/// One folder that gathers reasons from the bottom of the table up: each new one is the answer,
/// though all the earlier ones still apply.
#[test]
fn the_first_row_that_applies_is_the_one_reason() {
    let Some(case) = Case::with_files(&[("tracked.txt", "one\n"), (".gitignore", "*.local\n")])
        .and_then(Case::where_programs_are_told)
    else {
        return;
    };
    let folder = case.folder("all-of-them");
    let first = |reason| {
        let judged = case.judged(&folder.id);
        assert_eq!(judged.reason, Some(reason), "{judged:?}");
        judged
    };
    first(FolderReason::NoClosedTask);
    write(&folder.path.join("mine.local"), "mine\n");
    first(FolderReason::IgnoredFiles);
    let head = case.commit(&folder.path, "own work\n");
    first(FolderReason::NotInMain);
    let task = case.task(&folder, Some(1));
    case.squashed(&task, &"1".repeat(40), &head, 2);
    first(FolderReason::ChangedSinceClose);
    write(&folder.path.join("new.txt"), "new\n");
    first(FolderReason::Uncommitted);
    case.submodule(&folder);
    first(FolderReason::Submodules);
    case.lock(&folder, "kept");
    first(FolderReason::Locked);
    case.run_in(&folder);
    first(FolderReason::RunFolder);
    let open = case.task(&folder, None);
    let judged = first(FolderReason::TaskOpen);
    assert_eq!(judged.task_ids, [task, open]);
    case.recovering(&folder);
    first(FolderReason::WillResume);
    let _program = Program::start(&folder.path);
    first(FolderReason::OutsideProgram);
    case.tab(&folder, false);
    first(FolderReason::MayBeInUse);
    case.tab(&folder, true);
    first(FolderReason::InUse);
    case.state(&folder, "missing");
    first(FolderReason::Missing);
    case.state(&folder, "removing");
    first(FolderReason::Busy);
    case.pin(&folder, true);
    first(FolderReason::Pinned);
}

/// A role that still works on a closed task of the folder, and a place in the list of agents that
/// come back after the window closed.
#[test]
fn a_role_of_the_folder_keeps_it_by_its_task_and_by_the_restore_list() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("still-working");
    let role = case.role(&folder);
    case.free(&folder);
    let other = case.folder("another");
    let task = case.task(&other, None);
    case.sql(
        "INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor, started_at)
         VALUES (?1, ?2, ?3, 'work', 1, '{\"kind\":\"owner\"}', 1)",
        params![id(), task, role],
    );
    case.keeps_all(&folder, FolderReason::TaskOpen, json!({"task_ids": [task]}));
    case.sql("UPDATE task_assignments SET ended_at = 2", []);
    case.free(&folder);

    let list = |committed: bool| {
        json!({
            "tabs": [], "committed": committed,
            "roles": [{
                "role_id": role, "project_id": case.project.id, "title": "Worker",
                "terminal_id": id(), "generation": 1, "client": "claude_code",
                "session": {
                    "client": "claude_code", "id": null, "bound_by": null,
                    "verification": "pending", "resumable": false,
                },
                "can_resume": false, "account_id": null, "model": null, "effort": null,
                "worktree_id": folder.id, "cwd": folder.path, "limit": null, "stopped": null,
                "problem": null,
            }],
        })
        .to_string()
    };
    // A window that crashed while it closed brings nobody back.
    for (committed, reason) in [(false, None), (true, Some(FolderReason::WillResume))] {
        case.sql(
            "UPDATE window_close SET restore_list = ?1",
            [list(committed)],
        );
        assert_eq!(case.judged(&folder.id).reason, reason);
    }
}

/// Between the stop of the old agent and the start of the new one no terminal runs, and neither a
/// recovery nor the restore list names the role.
#[test]
fn a_move_or_a_handover_under_way_keeps_the_folder() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("changing-hands");
    let role = case.role(&folder);
    let tab = case.tab(&folder, false);
    case.sql("UPDATE generations SET survivors = 'none'", []);
    case.free(&folder);

    let accounts = [id(), id()];
    for account in &accounts {
        case.sql(
            "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
                 home_file_id, home_location, home_origin, projection, sign_in, created_at,
                 updated_at)
             VALUES (?1, 'claude_code', ?1, 'subscription', ?1, ?1, ?1, 'ade', 'created', 'ade',
                 'unknown', 1, 1)",
            [account],
        );
    }
    case.sql(
        "INSERT INTO account_moves (move_id, terminal_id, role_key, generation, client,
             from_account_id, to_account_id, trigger, vendor_session_id, state, created_at,
             updated_at)
         VALUES (?1, ?2, ?3, 1, 'claude_code', ?4, ?5, 'manual', ?1, 'stopping', 1, 1)",
        params![id(), tab, role, accounts[0], accounts[1]],
    );
    case.keeps_all(&folder, FolderReason::WillResume, json!({}));
    case.sql("UPDATE account_moves SET finished_at = 2", []);
    case.free(&folder);

    let side = |client: &str| {
        json!({
            "client": client, "model": null, "effort": null, "account_id": null,
            "session_id": null,
        })
    };
    let request = json!({
        "from": side("claude_code"), "to": side("codex"), "note": "request",
        "note_timeout_ms": 300_000, "confirm": true, "owner_note_set": false,
    });
    case.sql(
        "INSERT INTO role_handovers (id, role_id, terminal_id, op_id, kind, from_generation, phase,
             phase_started_at, request, note, pack_dir, created_at)
         VALUES (?1, ?2, ?3, ?1, 'other_client', 1, 'confirming', 1, ?4,
             '{\"state\":\"received\",\"reason\":null,\"bytes\":9}', '/pack', 1)",
        params![id(), role, tab, request.to_string()],
    );
    // The holders of the folder name its tab, although it has ended.
    case.keeps_all(&folder, FolderReason::InUse, json!({"terminal_ids": [tab]}));
    // The tab was opened elsewhere: the role is still the folder's.
    let elsewhere = case.f.repo.to_str().unwrap();
    case.sql("UPDATE terminals SET cwd_canonical = ?1", [elsewhere]);
    case.keeps_all(&folder, FolderReason::WillResume, json!({}));
    case.sql("UPDATE role_handovers SET phase = 'done', ended_at = 2", []);
    case.free(&folder);
}

#[test]
fn a_fact_that_cannot_be_read_keeps_the_folder_and_names_its_row() {
    let Some(case) = Case::new() else {
        return;
    };
    let folder = case.done("broken-index");
    let index = case.f.repo.join(".git/worktrees/broken-index/index");
    fs::write(&index, "not an index").unwrap();
    case.keeps_all(
        &folder,
        FolderReason::NotChecked,
        json!({"what": "submodules"}),
    );

    let folder = case.done("another-commit");
    case.f
        .git(&folder.path, &["commit", "--allow-empty", "-m", "unseen"]);
    case.keeps_all(&folder, FolderReason::NotChecked, json!({"what": "locked"}));
    // No listing renews the branch and commit of a failed row, so Git's own are judged.
    case.state(&folder, "failed");
    case.keeps_all(
        &folder,
        FolderReason::NotInMain,
        json!({"merge_recorded": false}),
    );

    let folder = case.done("no-default-branch");
    case.sql("UPDATE projects SET default_branch = NULL", []);
    case.keeps_all(
        &folder,
        FolderReason::NotChecked,
        json!({"what": "changed_since_close"}),
    );
}

#[test]
fn a_squash_merge_lets_the_folder_go_only_by_the_receipt_of_its_exact_commit() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.folder("squashed");
    let task = case.task(&folder, Some(1));
    let head = case.commit(&folder.path, "own work\n");
    case.f.git(&case.f.repo, &["merge", "--squash", "squashed"]);
    case.f.git(&case.f.repo, &["commit", "-m", "squashed"]);
    let merged = case.head(&case.f.repo);
    case.keeps_all(
        &folder,
        FolderReason::NotInMain,
        json!({"merge_recorded": false}),
    );

    case.squashed(&task, &head, &merged, 2);
    case.free(&folder);

    // One commit after the merge. Bringing main up to date would not help, so nothing says so.
    case.commit(&folder.path, "one more\n");
    let recorded = json!({"recorded": {"task_id": task, "head": head}});
    case.keeps_all(&folder, FolderReason::ChangedSinceClose, recorded.clone());
    case.push(&folder, "squashed");
    case.keeps(
        &folder,
        FolderReason::ChangedSinceClose,
        FolderHold::Automatic,
        recorded,
    );

    // A reopened task starts over: the merge of its earlier round says nothing any more.
    case.sql("UPDATE tasks SET opened_at = 3, closed_at = 4", []);
    case.keeps(
        &folder,
        FolderReason::PushedOnly,
        FolderHold::Automatic,
        json!({"merge_recorded": false}),
    );
}

/// Merged on the server, and the person has not updated the main branch here.
#[test]
fn a_main_branch_that_is_behind_is_told_from_work_that_is_nowhere() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.folder("behind");
    let task = case.task(&folder, Some(1));
    let head = case.commit(&folder.path, "own work\n");
    case.squashed(&task, &head, &"1".repeat(40), 2);
    let behind = json!({"merge_recorded": true});
    case.keeps_all(&folder, FolderReason::NotInMain, behind.clone());

    let main = &case.f.repo;
    case.f.git(main, &["merge", "--squash", "behind"]);
    case.f.git(main, &["commit", "-m", "squashed"]);
    let merged = case.head(main);
    case.f.git(main, &["reset", "--hard", "HEAD~1"]);
    case.refresh();
    case.sql("DELETE FROM merge_receipts", []);
    case.squashed(&task, &head, &merged, 2);
    case.keeps_all(&folder, FolderReason::NotInMain, behind.clone());
    case.fetched("origin", &merged);
    case.free(&folder);

    case.f
        .git(main, &["update-ref", "-d", "refs/remotes/origin/main"]);
    case.push(&folder, "behind");
    case.keeps(
        &folder,
        FolderReason::PushedOnly,
        FolderHold::Automatic,
        behind,
    );

    case.f.git(main, &["reset", "--hard", &merged]);
    case.refresh();
    case.free(&folder);
}

#[test]
fn a_folder_of_the_remote_main_goes_with_its_branch_while_the_local_main_is_behind() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let merged = case.main_left_behind();
    case.fetched("origin", &merged);
    let folder = case.done_from("read-only", "origin/main");
    assert_eq!(case.head(&folder.path), merged);
    case.free(&folder);
    case.goes_with_its_branch(&folder, "refs/remotes/origin/main", &merged);

    // A branch that follows origin/main is merged by it, and not only pushed.
    let folder = case.done_from("follows-main", "origin/main");
    case.f
        .git(&folder.path, &["branch", "--set-upstream-to=origin/main"]);
    case.free(&folder);
    case.goes_with_its_branch(&folder, "refs/remotes/origin/main", &merged);

    // Where both have the commit, the local one is named.
    let local = case.head(&case.f.repo);
    let folder = case.done("in-both");
    case.goes_with_its_branch(&folder, "refs/heads/main", &local);
}

#[test]
fn a_commit_that_no_main_branch_has_keeps_the_folder_until_a_fetch_brings_it() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let local = case.head(&case.f.repo);
    let fetched = case.main_left_behind();
    case.fetched("origin", &fetched);
    let folder = case.done_from("own-work", "origin/main");
    let head = case.commit(&folder.path, "own work\n");
    let refused = |remote: &str| {
        case.keeps_all(
            &folder,
            FolderReason::NotInMain,
            json!({"merge_recorded": false}),
        );
        case.stays(
            &folder,
            json!([
                {"ref": "refs/heads/main", "commit": local},
                {"ref": "refs/remotes/origin/main", "commit": remote},
            ]),
        );
    };
    refused(&fetched);
    // Following origin/main neither publishes the commit nor names the ref a second time.
    case.f
        .git(&folder.path, &["branch", "--set-upstream-to=origin/main"]);
    refused(&fetched);

    case.fetched("origin", &head);
    case.free(&folder);
    // A fetch after a forced push takes the evidence away again.
    case.fetched("origin", &fetched);
    refused(&fetched);
    case.fetched("origin", &head);
    case.goes_with_its_branch(&folder, "refs/remotes/origin/main", &head);
}

#[test]
fn the_remote_that_the_main_branch_follows_is_the_one_that_counts() {
    // The remotes, the one that main follows, and the one whose main branch counts.
    let cases: [(&[&str], Option<&str>, Option<&str>); 5] = [
        (&[], None, None),
        (&["company"], None, Some("company")),
        (&["fork", "origin"], None, Some("origin")),
        (&["origin", "upstream"], Some("upstream"), Some("upstream")),
        (&["fork", "upstream"], None, None),
    ];
    for (remotes, followed, counts) in cases {
        let Some(case) = Case::new() else {
            return;
        };
        let local = case.head(&case.f.repo);
        let merged = case.main_left_behind();
        let folder = case.done_from("from-remote", &merged);
        // The others have the commit too, and it must not help.
        for remote in remotes.iter().filter(|remote| Some(**remote) != counts) {
            case.fetched(remote, &merged);
        }
        let mut checked = vec![json!({"ref": "refs/heads/main", "commit": local})];
        if let Some(remote) = counts {
            case.fetched(remote, &local);
            let reference = format!("refs/remotes/{remote}/main");
            checked.push(json!({"ref": reference, "commit": local}));
        }
        if let Some(remote) = followed {
            case.f
                .git(&case.f.repo, &["config", "branch.main.remote", remote]);
        }
        case.stays(&folder, Value::Array(checked));
        if let Some(remote) = counts {
            case.fetched(remote, &merged);
            let reference = format!("refs/remotes/{remote}/main");
            case.goes_with_its_branch(&folder, &reference, &merged);
        }
    }
}

#[test]
fn the_main_branch_itself_is_never_deleted() {
    let Some(case) = Case::new() else {
        return;
    };
    let head = case.head(&case.f.repo);
    case.f.git(&case.f.repo, &["switch", "-c", "elsewhere"]);
    case.fetched("origin", &head);
    let path = case.f.target("main");
    case.f.git(
        &case.f.repo,
        &["worktree", "add", path.to_str().unwrap(), "main"],
    );
    let listed = case.refresh().worktrees;
    let row = listed
        .iter()
        .find(|row| row.branch.as_deref() == Some("main"));
    let folder = Folder {
        id: row.unwrap().id.clone(),
        path,
    };
    case.stays(&folder, json!([]));

    case.f
        .git(&folder.path, &["branch", "--set-upstream-to=origin/main"]);
    let failure = case.remove(&folder).unwrap_err();
    assert_eq!(failure.code, "branch_not_merged");
    assert!(folder.path.is_dir());
    assert_eq!(case.branch("main"), Some(head));
}

#[test]
fn a_removal_that_was_cut_off_can_be_ended_unless_something_new_is_there() {
    let Some(case) = Case::with_files(&[
        ("tracked.txt", "one\n"),
        ("other.txt", "two\n"),
        (".gitignore", "target/\ndist/\n*.local\n"),
    ])
    .and_then(Case::where_programs_are_told) else {
        return;
    };
    let partly = |folder: &Folder| {
        let judged = case.judged(&folder.id);
        assert!(judged.partly_removed);
        assert_eq!(judged.reason, None, "{judged:?}");
    };

    // No task is needed: the removal was decided already.
    let folder = case.folder("with-git");
    case.cut_off(&folder, &[]);
    fs::remove_file(folder.path.join("tracked.txt")).unwrap();
    partly(&folder);
    write(&folder.path.join("other.txt"), "changed\n");
    case.keeps_all(
        &folder,
        FolderReason::Uncommitted,
        json!({"modified": 1, "untracked": 0}),
    );

    let folder = case.folder("without-git");
    case.cut_off(&folder, &[]);
    for gone in ["tracked.txt", ".git"] {
        fs::remove_file(folder.path.join(gone)).unwrap();
    }
    partly(&folder);
    write(&folder.path.join("new.txt"), "new\n");
    case.keeps_all(
        &folder,
        FolderReason::Uncommitted,
        json!({"modified": 0, "untracked": 1}),
    );
    fs::remove_file(folder.path.join("new.txt")).unwrap();
    write(&folder.path.join("mine.local"), "mine\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "mine.local", "files": 1}], "count": 1}),
    );

    let folder = case.folder("new-commit");
    case.cut_off(&folder, &[]);
    case.f
        .git(&folder.path, &["commit", "--allow-empty", "-m", "new"]);
    case.keeps_all(
        &folder,
        FolderReason::NotInMain,
        json!({"merge_recorded": false}),
    );
    case.push(&folder, "new-commit");
    case.keeps(
        &folder,
        FolderReason::NoClosedTask,
        FolderHold::Automatic,
        json!({}),
    );

    // Git may delete the mark of a build folder before the rest of it.
    let folder = case.folder("mark-gone");
    write(&folder.path.join("target/debug/app"), "built\n");
    case.cut_off(&folder, &["target/"]);
    partly(&folder);
    case.cut_off(&folder, &[]);
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "target", "files": 1}], "count": 1}),
    );

    // No project file is beside it, so the record alone lets it go, and not a key put there since.
    let folder = case.folder("key-after");
    write(&folder.path.join("dist/index.js"), "made\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "dist", "files": 1}], "count": 1}),
    );
    case.cut_off(&folder, &["dist/"]);
    partly(&folder);
    write(&folder.path.join("dist/.env"), "KEY=mine\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "dist", "files": 1}], "count": 1}),
    );
}

const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# made by a tool\n";

/// The ignored folder, and the file inside it that proves what it is, where one does.
const BUILD_FOLDERS: [(&str, &str, &str); 15] = [
    ("node_modules", "", ""),
    ("target", "CACHEDIR.TAG", TAG),
    (".pytest_cache", "CACHEDIR.TAG", TAG),
    (".mypy_cache", "CACHEDIR.TAG", TAG),
    (".ruff_cache", "CACHEDIR.TAG", TAG),
    (".venv", "pyvenv.cfg", "home = /usr/bin\n"),
    ("venv", "pyvenv.cfg", "home = /usr/bin\n"),
    ("__pycache__", "", ""),
    ("dist", "", ""),
    ("build", "", ""),
    (".next", "", ""),
    (".nuxt", "", ""),
    (".svelte-kit", "", ""),
    (".turbo", "", ""),
    (".gradle", "", ""),
];

fn ignored_case() -> Option<Case> {
    let mut ignore = String::from("output/\nloose/\nnode_modules\n");
    for (name, ..) in BUILD_FOLDERS {
        ignore.push_str(name);
        ignore.push_str("/\n");
    }
    Case::with_files(&[
        (".gitignore", &ignore),
        ("app/package.json", "{}\n"),
        ("app/build.gradle", "\n"),
        ("app/mod.py", "\n"),
        ("plain/readme.txt", "\n"),
        ("kept/package.json", "{}\n"),
        ("kept/build/tracked.txt", "\n"),
    ])
}

#[test]
fn a_build_folder_goes_by_its_name_and_its_mark_together() {
    let Some(case) = ignored_case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("builds");
    let kept = |group: &str, files: u64| {
        case.keeps_all(
            &folder,
            FolderReason::IgnoredFiles,
            json!({"groups": [{"path": group, "files": files}], "count": files}),
        );
    };
    for (name, mark, text) in BUILD_FOLDERS {
        let file = if name == "__pycache__" {
            "mod.cpython-314.pyc"
        } else {
            "deep/file"
        };
        for (parent, goes) in [("app", true), ("plain", false)] {
            let dir = folder.path.join(parent).join(name);
            write(&dir.join(file), "made\n");
            if goes {
                if !mark.is_empty() {
                    write(&dir.join(mark), text);
                }
                case.free(&folder);
            } else {
                kept(parent, 1);
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}

#[test]
fn a_name_alone_or_a_mark_alone_does_not_make_a_build_folder() {
    let Some(case) = ignored_case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("doubtful");
    let kept = |path: &str, group: &str, files: u64| {
        write(&folder.path.join(path), "mine\n");
        case.keeps_all(
            &folder,
            FolderReason::IgnoredFiles,
            json!({"groups": [{"path": group, "files": files}], "count": files}),
        );
        fs::remove_file(folder.path.join(path)).unwrap();
    };
    // Git does not track the project file beside it.
    write(&folder.path.join("loose/package.json"), "{}\n");
    kept("loose/node_modules/file", "loose", 2);
    fs::remove_dir_all(folder.path.join("loose")).unwrap();
    // Somebody keeps files of their own in `build`: one is tracked.
    kept("kept/build/result.bin", "kept", 1);
    // Another name beside a project file.
    kept("app/output/result.bin", "app", 1);
    // Not a compiled file.
    kept("app/__pycache__/notes.txt", "app", 1);
    // A tag that says nothing.
    kept("app/target/CACHEDIR.TAG", "app", 1);
    // A build copies the keys of the project into what it makes.
    write(&folder.path.join("app/dist/index.js"), "made\n");
    case.free(&folder);
    kept("app/dist/config/.env", "app", 1);
    write(&folder.path.join("app/node_modules/tool/.env"), "sample\n");
    case.free(&folder);
}

/// Git ignores the person's log in `build`, but not `build`.
#[test]
fn an_ignored_file_does_not_make_its_folder_an_ignored_one() {
    let Some(case) = Case::with_files(&[(".gitignore", "*.log\n"), ("app/package.json", "{}\n")])
        .and_then(Case::where_programs_are_told)
    else {
        return;
    };
    let folder = case.done("logs");
    write(&folder.path.join("app/build/notes.log"), "mine\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "app", "files": 1}], "count": 1}),
    );
    // By name anywhere, and by its path.
    for pattern in ["build/\n", "app/build\n"] {
        write(&case.f.repo.join(".git/info/exclude"), pattern);
        case.free(&folder);
    }
}

#[test]
fn a_folder_that_ignores_all_of_itself_counts_and_one_that_hides_some_files_does_not() {
    let Some(case) =
        Case::with_files(&[("app/package.json", "{}\n")]).and_then(Case::where_programs_are_told)
    else {
        return;
    };
    let folder = case.done("own-ignore");
    let app = folder.path.join("app");
    // As `python -m venv` makes it, in a project whose own `.gitignore` does not name it.
    write(
        &app.join(".venv/.gitignore"),
        "# Created by venv; see https://docs.python.org/3/library/venv.html\n*\n",
    );
    write(&app.join(".venv/pyvenv.cfg"), "home = /usr/bin\n");
    write(&app.join(".venv/bin/activate"), "made\n");
    case.free(&folder);

    write(&app.join("build/.gitignore"), ".gitignore\n*.log\n");
    write(&app.join("build/notes.log"), "mine\n");
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "app", "files": 2}], "count": 2}),
    );
}

/// Somebody works on a package in the place where it is used.
#[test]
fn a_repository_of_its_own_in_a_build_folder_keeps_the_task_folder() {
    let Some(case) = ignored_case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("own-repository");
    let packages = folder.path.join("app/node_modules");
    write(&packages.join("other/index.js"), "made\n");
    case.free(&folder);
    let tool = packages.join("tool");
    write(&tool.join("index.js"), "mine\n");
    case.f.git(&tool, &["init"]);
    case.f.git(&tool, &["config", "maintenance.auto", "false"]);
    case.f.git(&tool, &["config", "user.name", "ADE Git tests"]);
    case.f
        .git(&tool, &["config", "user.email", "ade-test@example.invalid"]);
    case.f.git(&tool, &["add", "--all"]);
    case.f.git(&tool, &["commit", "-m", "mine"]);
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "app", "files": 1}], "count": 1}),
    );
}

#[test]
fn a_mark_that_cannot_be_read_is_no_mark() {
    let Some(case) = ignored_case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("unreadable");
    let mark = folder.path.join("app/.venv/pyvenv.cfg");
    write(&mark, "home = /usr/bin\n");
    case.free(&folder);
    case.f
        .utility("chmod", &[OsStr::new("000"), mark.as_os_str()]);
    case.keeps_all(
        &folder,
        FolderReason::IgnoredFiles,
        json!({"groups": [{"path": "app", "files": 1}], "count": 1}),
    );
}

#[test]
fn a_link_with_a_build_folders_name_goes_without_its_target() {
    let Some(case) = ignored_case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("linked");
    let shared = case.f.projects.as_path().join("shared");
    write(&shared.join("package/file"), "shared\n");
    case.f
        .symlink(&shared, &folder.path.join("plain/node_modules"));
    case.free(&folder);
}

#[test]
fn a_plan_comes_in_pages_and_names_every_folder_once() {
    let Some(case) = Case::new() else {
        return;
    };
    for number in 0..21 {
        let task = format!("page-{number}");
        case.f.add(&case.f.target(&task), &task);
    }
    let mut expected: Vec<_> = case
        .refresh()
        .worktrees
        .into_iter()
        .map(|row| row.id)
        .collect();
    expected.sort();
    assert_eq!(expected.len(), 22);

    let mut found = Vec::new();
    let mut after = None;
    let mut pages = 0;
    loop {
        let plan = case.plan(None, after);
        pages += 1;
        assert!((1..=20).contains(&plan.folders.len()));
        found.extend(plan.folders.iter().map(|folder| folder.worktree_id.clone()));
        if plan.next.is_none() {
            break;
        }
        assert_eq!(plan.next.as_ref(), found.last());
        after = plan.next;
    }
    assert_eq!(found, expected);
    assert!(pages >= 2);

    let missing = id();
    let args = CleanupPlanArgs {
        project_id: case.project.id.clone(),
        worktree_ids: Some(vec![expected[1].clone(), missing.clone()]),
        after: None,
    };
    let failure = cleanup_plan(&case.context(), &args).unwrap_err();
    assert_eq!(failure.code, "not_found");
    assert_eq!(failure.details["id"], missing);
}

#[test]
fn a_plan_shows_the_defaults_and_the_stored_pass() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let ids = Some(vec![case.done("one").id]);
    let plan = case.plan(ids.clone(), None);
    assert_eq!(plan.mode, CleanupMode::Suggest);
    assert_eq!(plan.project_mode, CleanupProjectMode::Inherit);
    assert_eq!(plan.days, 3);
    assert!(plan.automatic_available);
    assert_eq!(plan.default_branch.as_deref(), Some("main"));
    assert_eq!(plan.last_pass, None);

    let pass = json!({
        "at": "2026-01-02T03:04:05.000Z", "mode": "suggest", "removed": 0, "freed_bytes": null,
        "removable": 2, "kept": {"in_use": 1},
    });
    case.sql("UPDATE projects SET cleanup_pass = ?1", [pass.to_string()]);
    let plan = case.plan(ids, None);
    assert_eq!(serde_json::to_value(plan.last_pass).unwrap(), pass);
}

/// Where the system cannot tell which programs work in a folder, as on macOS, the plan says so. That
/// holds the folder from the automatic pass, while the person can still remove it.
#[test]
fn a_folder_whose_programs_are_unknown_is_left_to_the_person() {
    let Some(case) = Case::new() else {
        return;
    };
    if case.programs_are_told() {
        left_out("the system tells which programs work in a folder");
        return;
    }
    let folder = case.done("unknown");
    let program = Program::start(&folder.path);
    case.refresh();
    recover_worktrees_at_startup(&case.context()).unwrap();

    // The plan itself is checked to change nothing, neither on disk nor in the registry.
    let plan = case.plan(None, None);
    assert!(!plan.automatic_available);
    assert_eq!(plan.last_pass, None);
    case.keeps(
        &folder,
        FolderReason::NotChecked,
        FolderHold::Automatic,
        json!({"what": "outside_program"}),
    );
    for (file, text) in MAIN_FILES {
        assert_eq!(fs::read_to_string(folder.path.join(file)).unwrap(), text);
    }
    assert_eq!(case.branch("unknown"), Some(case.head(&case.f.repo)));

    drop(program);
    // A reason that holds everybody comes first, so an unknown program hides no work.
    write(&folder.path.join("notes.txt"), "mine\n");
    case.keeps_all(
        &folder,
        FolderReason::Uncommitted,
        json!({"modified": 0, "untracked": 1}),
    );
    fs::remove_file(folder.path.join("notes.txt")).unwrap();
    case.remove(&folder).unwrap();
    assert!(!folder.path.exists());
}

#[test]
fn a_pin_stops_everybody_but_the_person() {
    let Some(case) = Case::new() else {
        return;
    };
    let folder = case.done("pinned");
    let first = case.pin(&folder, true);
    assert!(first.is_some());
    assert_eq!(
        case.pin(&folder, true),
        first,
        "a repeated pin is the same pin"
    );
    let listed = case.refresh().worktrees;
    let row = listed.iter().find(|row| row.id == folder.id).unwrap();
    assert_eq!(row.pinned_at, Some(first), "a reconciliation keeps the pin");
    assert_eq!(listed[0].pinned_at, Some(None));

    let args = PinArgs {
        worktree_id: listed[0].id.clone(),
        pinned: true,
    };
    let failure = pin_worktree(&case.context(), &args).unwrap_err();
    assert_eq!(failure.code, "worktree_is_main");

    for kind in [PrincipalKind::Role, PrincipalKind::Cli] {
        let mut request = request("worktree.remove");
        request.principal.kind = kind;
        let failure =
            remove_worktree(&case.context(), &request, remove_args(&folder.id)).unwrap_err();
        assert_eq!(failure.code, "worktree_kept");
        assert_eq!(Value::Object(failure.details), json!({"reason": "pinned"}));
        assert!(!failure.admitted);
    }
    assert!(folder.path.is_dir());

    remove_worktree(
        &case.context(),
        &request("worktree.remove"),
        remove_args(&folder.id),
    )
    .unwrap();
    assert!(!folder.path.exists());
}

#[test]
fn only_a_change_of_the_pin_is_told() {
    let Some(case) = Case::new() else {
        return;
    };
    let folder = case.done("told");
    let told = Mutex::new(Vec::new());
    let publish = |event| {
        if let SubscriptionData::WorktreeUpdated { worktree } = event {
            told.lock()
                .unwrap()
                .push(worktree.pinned_at.unwrap().is_some());
        }
    };
    let mut context = case.context();
    context.publish = &publish;
    for pinned in [true, true, false, false] {
        let args = PinArgs {
            worktree_id: folder.id.clone(),
            pinned,
        };
        pin_worktree(&context, &args).unwrap();
    }
    assert_eq!(*told.lock().unwrap(), [true, false]);
}

/// PROBE ADE-614: how often Git writes by itself after such a commit on a busy machine, with no
/// plan at all: with its own settings, and with the case's new line.
#[test]
fn probe_614_git_writes_after_a_commit_on_a_busy_machine() {
    static WROTE: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    fn rounds(quiet: bool) {
        let case = ignored_case().unwrap();
        for round in 0..150 {
            let tool = case.f.projects.as_path().join(format!("probe-{round}"));
            write(&tool.join("index.js"), "mine\n");
            case.f.git(&tool, &["init"]);
            if quiet {
                case.f.git(&tool, &["config", "maintenance.auto", "false"]);
            }
            case.f.git(&tool, &["config", "user.name", "ADE Git tests"]);
            case.f
                .git(&tool, &["config", "user.email", "ade-test@example.invalid"]);
            case.f.git(&tool, &["add", "--all"]);
            case.f.git(&tool, &["commit", "-m", "mine"]);
            // A file that goes between its listing and its reading ends a look, too.
            let look = || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut found = Vec::new();
                    entries(&tool, &mut found);
                    found.sort();
                    found
                }))
                .unwrap_or_default()
            };
            let before = look();
            std::thread::sleep(Duration::from_millis(50));
            let after = look();
            if before != after {
                WROTE[usize::from(quiet)].fetch_add(1, Ordering::SeqCst);
                let changed: Vec<_> = (before.iter().filter(|one| !after.contains(one)))
                    .chain(after.iter().filter(|one| !before.contains(one)))
                    .map(|(path, ..)| path.strip_prefix(&tool).unwrap())
                    .collect();
                eprintln!("PROBE ADE-614: quiet={quiet}, Git changed {changed:?}");
            }
        }
    }
    let spinners: Vec<_> = (0..16)
        .map(|_| {
            std::thread::spawn(|| {
                while BUSY.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let workers: Vec<_> = (0..8)
        .map(|at| std::thread::spawn(move || rounds(at % 2 == 1)))
        .collect();
    let done: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
    BUSY.store(false, Ordering::Relaxed);
    for spinner in spinners {
        spinner.join().unwrap();
    }
    let wrote = WROTE.each_ref().map(|count| count.load(Ordering::SeqCst));
    eprintln!("PROBE ADE-614: of 600 rounds each, as it was {wrote:?} with the line");
    assert!(done.iter().all(Result::is_ok));
    assert_eq!(wrote[1], 0);
}
