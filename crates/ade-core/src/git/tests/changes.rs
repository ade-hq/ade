//! What an agent changed and Git does not have yet (core-ipc.md 4.4.10): the states of the registry,
//! and what only macOS or Windows does. The rest is in `tests/worktree_changes.rs`.

use std::io::{BufRead, BufReader};
use std::process::Stdio;

use super::*;
use crate::store::WorktreeRecord;
use crate::wire::tasks::{TaskDiffFile, TaskDiffKind, TaskDiffStatus};
use crate::wire::worktrees::{ChangesArgs, ChangesResult, Omitted, PathIssue, WorktreeChange};

mod commits;

const SECRET: &str = "correct-horse-battery-staple";

struct Case {
    store: Mutex<Store>,
    project: ProjectRecord,
    main: WorktreeRecord,
    _guard: InstanceGuard,
    f: Fixture,
}

impl Case {
    fn new(f: Fixture) -> Self {
        let (guard, store, project) = f.store();
        let listed = f.list(&f.context(&store), &project);
        let main = store.lock().unwrap().worktree(&listed.worktrees[0].id);
        Self {
            store,
            project,
            main: main.unwrap().unwrap(),
            _guard: guard,
            f,
        }
    }

    fn read(&self) -> Result<ChangesResult, Error> {
        let args = ChangesArgs {
            worktree_id: self.main.id.clone(),
        };
        worktree_changes(&self.f.context(&self.store), &args)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.f.repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self) {
        self.f.git(&self.f.repo, &["add", "--all"]);
        self.f.git(&self.f.repo, &["commit", "-m", "files"]);
    }
}

fn name(file: &TaskDiffFile) -> &str {
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .unwrap()
}

fn find<'a>(changes: &'a ChangesResult, path: &str) -> &'a WorktreeChange {
    changes
        .files
        .iter()
        .find(|row| name(&row.file) == path)
        .unwrap_or_else(|| panic!("{path} in {:?}", changes.files))
}

fn added(row: &WorktreeChange) -> Vec<&str> {
    let lines = row.file.lines.iter();
    lines
        .filter(|line| line.kind == TaskDiffKind::Add)
        .map(|line| line.text.as_str())
        .collect()
}

#[test]
fn a_folder_that_is_not_ready_is_told_without_waiting_for_the_queue() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let case = Case::new(f);
    // A creation holds the queue while its folder is `creating`.
    let turn = case.f.queue.enter(&case.project.common_dir).unwrap();
    let refused = |change: &dyn Fn(&mut WorktreeRecord)| {
        let mut row = case.main.clone();
        change(&mut row);
        let mut store = case.store.lock().unwrap();
        store.apply(&[Change::PutWorktree(&row)]).unwrap();
        drop(store);
        let started = Instant::now();
        let failure = case.read().unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(4), "{failure:?}");
        (failure.code, serde_json::Value::Object(failure.details))
    };
    for (state, name) in [
        (State::Creating, "creating"),
        (State::Missing, "missing"),
        (State::Removing, "removing"),
        (State::Failed, "failed"),
    ] {
        let expected = ("conflict".into(), json!({"state": name}));
        assert_eq!(refused(&|row| row.state = state), expected);
    }
    for (issue, code) in [
        (PathIssue::NonUtf8, "path_unsupported"),
        (PathIssue::Unc, "path_unsupported"),
        (PathIssue::TooLong, "path_too_long"),
    ] {
        let (refusal, _) = refused(&|row| {
            row.path_issue = Some(issue);
            row.canonical_path = None;
        });
        assert_eq!(refusal, code);
    }
    drop(turn);

    let unknown = ChangesArgs {
        worktree_id: Uuid::now_v7().to_string(),
    };
    let failure = worktree_changes(&case.f.context(&case.store), &unknown).unwrap_err();
    assert_eq!(failure.code, "not_found");
}

/// The disk of a Mac takes `.ENV` and `.env` for one name.
#[test]
fn a_key_name_counts_in_capitals_on_every_disk() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let case = Case::new(f);
    case.write(".env", "old\n");
    case.write("config/Secrets.json", "old\n");
    case.commit();
    fs::remove_file(case.f.repo.join(".env")).unwrap();
    case.write(".ENV", SECRET);
    case.write("config/Secrets.json", SECRET);
    case.write("NEW/.Env.Local", SECRET);
    case.write("open.txt", "open\n");
    let changes = case.read().unwrap();
    assert!(!format!("{changes:?}").contains(SECRET), "{changes:?}");
    assert_eq!(added(find(&changes, "open.txt")), ["open"]);
    let hidden: Vec<_> = changes
        .files
        .iter()
        .filter(|row| name(&row.file) != "open.txt")
        .collect();
    // On Linux the first is one deleted and one new file.
    assert!(hidden.len() == 3 || hidden.len() == 4, "{hidden:?}");
    for row in hidden {
        assert_eq!(row.omitted, Some(Omitted::KeyName), "{row:?}");
        assert!(row.file.lines.is_empty(), "{row:?}");
    }
}

/// The shared fixture is for Unix.
fn on_windows() -> Fixture {
    let plain = |path: PathBuf| {
        let path = path.canonicalize().unwrap();
        PathBuf::from(path.to_str().unwrap().trim_start_matches(r"\\?\"))
    };
    let root = tempfile::tempdir_in(plain(std::env::temp_dir())).unwrap();
    let suffix = format!("g{}", &Uuid::now_v7().simple().to_string()[20..]);
    let paths = fake::test_paths(root.path(), &suffix).unwrap();
    let home = paths.home().to_owned();
    let projects = home.join("project");
    let repo = projects.join("demo");
    fs::create_dir_all(&repo).unwrap();
    let config = home.join("global.gitconfig");
    // Git for Windows turns line ends unless the person says otherwise.
    let settings = "[user]\nname = ADE Git tests\nemail = ade-test@example.invalid\n\
                    [core]\nautocrlf = true\n";
    fs::write(&config, settings).unwrap();
    let mut env = Environment::new();
    for (name, value) in std::env::vars_os() {
        env.set(name, value);
    }
    env.set("HOME", &home);
    env.set("GIT_CONFIG_GLOBAL", &config);
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git.exe"))
        .find(|candidate| candidate.is_file())
        .expect("Git on the CI runner's PATH");
    let projects = paths.canonicalize(&projects).unwrap();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.path().to_owned()),
        instance_suffix: Some(suffix),
        paths_override: Some(paths),
        ..PlatformConfig::default()
    })
    .unwrap();
    let f = Fixture {
        root,
        git,
        env,
        projects,
        repo,
        runner: GitRunner::new(Arc::new(platform), Arc::new(Mutex::new(UnitKind::Unknown))),
        queue: RepositoryQueue::default(),
        traced: Arc::default(),
    };
    f.git(&f.repo, &["init", "--initial-branch=main"]);
    f.git(&f.repo, &["commit", "--allow-empty", "-m", "test root"]);
    f.use_git(f.git.clone());
    f
}

#[test]
fn line_ends_a_junction_and_a_file_in_use_are_read_on_windows() {
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let case = Case::new(on_windows());
    for name in ["same.txt", "changed.txt", "held.txt"] {
        case.write(name, "one\r\n");
    }
    case.commit();
    case.write("changed.txt", "two\r\n");
    case.write("held.txt", "two\r\n");
    // Git compares its content again and finds the other line ends alone.
    case.write("same.txt", "one\n");
    case.write("new.txt", "new\n");
    case.write("new-held.txt", "new\n");
    let outside = case.f.root.path().join("pictures");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("a.txt"), SECRET).unwrap();
    let made = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .args([&case.f.repo.join("shared"), &outside].map(|path| {
            // It reads a forward slash as the start of an option.
            path.to_str().unwrap().replace('/', "\\")
        }))
        .status()
        .unwrap();
    assert!(made.success());

    // As Word holds the document that it shows.
    let mut script = String::new();
    for (at, name) in ["held.txt", "new-held.txt"].iter().enumerate() {
        let path = case.f.repo.join(name);
        let path = path.to_str().unwrap();
        script += &format!("$f{at} = [IO.File]::Open('{path}', 'Open', 'ReadWrite', 'None')\n");
    }
    script += "'held'\nStart-Sleep 120\n";
    let mut program = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let mut output = BufReader::new(program.stdout.take().unwrap());
    output.read_line(&mut said).unwrap();
    let changes = case.read();
    program.kill().unwrap();
    program.wait().unwrap();
    assert_eq!(said.trim(), "held");

    let changes = changes.unwrap();
    assert!(!format!("{changes:?}").contains(SECRET), "{changes:?}");
    assert_eq!(added(find(&changes, "changed.txt")), ["two"]);
    assert_eq!(added(find(&changes, "new.txt")), ["new"]);
    for name in ["held.txt", "new-held.txt"] {
        let row = find(&changes, name);
        assert_eq!(row.omitted, Some(Omitted::Unreadable), "{row:?}");
    }
    let linked = find(&changes, "shared/a.txt");
    assert_eq!(linked.omitted, Some(Omitted::Outside), "{linked:?}");
    assert_eq!(linked.file.status, TaskDiffStatus::Added);
    assert_eq!(changes.files.len(), 5, "{changes:?}");
    assert_eq!(changes.total, Some(5));
}

/// The core reads a new file through such a handle.
#[test]
fn the_agent_can_rename_and_delete_a_file_that_the_core_reads() {
    let folder = tempfile::tempdir().unwrap();
    let (path, other) = (folder.path().join("a.txt"), folder.path().join("b.txt"));
    fs::write(&path, "text\n").unwrap();
    let reading = ade_platform::open_regular_nofollow(&path).unwrap();
    fs::rename(&path, &other).unwrap();
    fs::remove_file(&other).unwrap();
    drop(reading);
}
