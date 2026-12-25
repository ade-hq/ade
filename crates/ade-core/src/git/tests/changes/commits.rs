//! What the commits in a folder changed that are not handed in yet (core-ipc.md 4.4.11): where the
//! comparison starts, its limits, and what happens during a read. What needs the socket is in
//! `tests/worktree_changes.rs`.

use rusqlite::{Connection, params};

use super::*;
use crate::wire::tasks::{TaskCiChecks, TaskHandin, TaskIndependence, TaskPolicy, TaskTarget};
use crate::wire::worktrees::{CommitsArgs, CommitsResult, CommitsSince};

mod own_target;

const BRANCH: Option<CommitsSince> = Some(CommitsSince::Branch);
const HANDED_IN: Option<CommitsSince> = Some(CommitsSince::HandedIn);
const LAST_COMMIT: Option<CommitsSince> = Some(CommitsSince::LastCommit);

struct Folder {
    id: String,
    path: PathBuf,
}

impl Case {
    fn start() -> Option<Self> {
        Fixture::new().map(Self::new)
    }

    fn main_folder(&self) -> Folder {
        Folder {
            id: self.main.id.clone(),
            path: self.f.repo.clone(),
        }
    }

    /// A folder that ADE made for a task, on a branch of its own from this point.
    fn folder(&self, task: &str, from: &str) -> Folder {
        let mut args = create_args(&self.project, task);
        args.base = Some(Base {
            r#ref: from.into(),
            expect_commit: None,
        });
        let context = self.f.context(&self.store);
        let made = create_worktree(&context, &request("worktree.create"), args).unwrap();
        Folder {
            id: made.worktree.id,
            path: self.f.target(task),
        }
    }

    fn sql(&self, sql: &str, args: impl rusqlite::Params) {
        let state = &self.f.runner.platform.paths.dirs().state;
        let db = Connection::open(state.join("ade.sqlite3")).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(db.execute(sql, args).unwrap(), 1, "{sql}");
    }

    /// The person made this folder in a terminal, so ADE does not know where it began.
    fn made_by_hand(&self, folder: &Folder) {
        self.made_from(folder, None);
    }

    fn made_from(&self, folder: &Folder, commit: Option<&str>) {
        self.sql(
            "UPDATE worktrees SET base_commit = ?2 WHERE id = ?1",
            params![folder.id, commit],
        );
    }

    /// An open task in the folder, on top of another one or not.
    fn task(&self, folder: &Folder, below: Option<&str>) -> String {
        let task = Uuid::now_v7().to_string();
        self.sql(
            "INSERT INTO tasks (id, project_id, key, title, kind, worktree_id, stacked_on, state,
                 last_step, created_by, created_at, opened_at, updated_at)
             VALUES (?1, ?2, ?1, 'Task', 'implementation', ?3, ?4, 'open', 'pm',
                 '{\"kind\":\"owner\"}', 1, 1, 1)",
            params![task, self.project.id, folder.id, below],
        );
        task
    }

    fn hand_in(&self, task: &str, commit: &str) {
        self.sql(
            "UPDATE tasks SET head = ?2 WHERE id = ?1",
            params![task, commit],
        );
    }

    fn close(&self, task: &str) {
        self.sql(
            "UPDATE tasks SET state = 'closed', closed_at = 2 WHERE id = ?1",
            [task],
        );
    }

    fn git(&self, folder: &Folder, args: &[&str]) -> String {
        let printed = self.f.git(&folder.path, args);
        String::from_utf8(printed).unwrap().trim().to_owned()
    }

    /// Git ends with a failure, as at a conflict.
    fn git_stops(&self, folder: &Folder, args: &[&str]) {
        let ended = Command::new(&self.f.git)
            .args(args)
            .current_dir(&folder.path)
            .env_clear()
            .envs(self.f.env.iter())
            .output()
            .unwrap();
        assert_eq!(ended.status.code(), Some(1), "{ended:?}");
    }

    fn head(&self, folder: &Folder) -> String {
        self.git(folder, &["rev-parse", "HEAD"])
    }

    fn commit_all(&self, folder: &Folder) -> String {
        self.git(folder, &["add", "--all", "--force"]);
        self.git(folder, &["commit", "-m", "work"]);
        self.head(folder)
    }

    /// One file with this text in a commit of its own.
    fn commit_file(&self, folder: &Folder, path: &str, text: &str) -> String {
        let file = folder.path.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
        self.commit_all(folder)
    }

    /// What `git fetch` leaves behind when the remote's main branch is at this commit.
    fn fetched(&self, commit: &str) {
        let main = self.main_folder();
        if self.git(&main, &["remote"]).is_empty() {
            let url = "https://example.invalid/project.git";
            self.git(&main, &["remote", "add", "origin", url]);
        }
        self.git(&main, &["update-ref", "refs/remotes/origin/main", commit]);
    }

    fn read_commits(&self, folder: &Folder) -> Result<CommitsResult, Error> {
        let args = CommitsArgs {
            worktree_id: folder.id.clone(),
        };
        worktree_commits(&self.f.context(&self.store), &args)
    }

    #[track_caller]
    fn shows(
        &self,
        folder: &Folder,
        base: Option<&str>,
        since: Option<CommitsSince>,
        commits: u64,
        files: &[&str],
    ) -> CommitsResult {
        let read = self.read_commits(folder).unwrap();
        let names: Vec<_> = read.files.iter().map(|row| name(&row.file)).collect();
        assert_eq!(names, files, "{read:?}");
        assert_eq!(read.base.as_deref(), base, "{read:?}");
        assert_eq!(read.since, since, "{read:?}");
        assert_eq!(read.commits, commits, "{read:?}");
        assert_eq!(read.total, Some(files.len() as u64), "{read:?}");
        assert!(!read.truncated, "{read:?}");
        assert_eq!(read.worktree_id, folder.id);
        assert_eq!(read.project_id, self.project.id);
        read
    }

    /// Git in the core runs this shell text right before it looks for the merge base.
    fn before_the_base(&self, text: &str) {
        let wrapper = self.f.root.path().join("git-wrapper");
        let git = self.f.git.display();
        let script = format!(
            "#!/bin/sh\ngit='{git}'\nfor word; do\n  if [ \"$word\" = merge-base ]; then\n    \
             {text}\n  fi\ndone\nexec \"$git\" \"$@\"\n"
        );
        ade_platform::fixture_fs::write_script(&wrapper, &script, 0o700).unwrap();
        self.f.make_executable(&wrapper);
        self.f.use_git(wrapper);
    }

    fn git_as_always(&self) {
        self.f.use_git(self.f.git.clone());
    }
}

#[test]
fn a_branch_shows_what_it_has_since_it_left_the_target() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let left = case.commit_file(&main, "shared.txt", "one\n");
    let folder = case.folder("fix", "main");
    case.made_by_hand(&folder);
    let nothing = case.shows(&folder, Some(&left), BRANCH, 0, &[]);
    assert_eq!(nothing.head.as_ref(), Some(&left));
    assert_eq!(nothing.branch.as_deref(), Some("fix"));
    assert_eq!(nothing.target, "main");
    assert!(!nothing.includes_handed_in);

    let own = case.commit_file(&folder, "fix.txt", "one\n");
    let ahead = case.commit_file(&main, "later.txt", "later\n");
    let read = case.shows(&folder, Some(&left), BRANCH, 1, &["fix.txt"]);
    assert_eq!(read.head, Some(own));
    assert_eq!(added(&read.files[0]), ["one"]);

    // Taken back by a later commit: both count, and nothing is changed.
    case.git(&folder, &["revert", "--no-edit", "HEAD"]);
    case.shows(&folder, Some(&left), BRANCH, 2, &[]);

    // The team branches from the fetched main, and nobody updates the local one.
    case.fetched(&ahead);
    case.git(&main, &["reset", "--hard", &left]);
    let fresh = case.folder("fresh", &ahead);
    case.made_by_hand(&fresh);
    case.commit_file(&fresh, "fresh.txt", "one\n");
    let read = case.shows(&fresh, Some(&ahead), BRANCH, 1, &["fresh.txt"]);
    assert_eq!(read.target, "main");
    // A lead merged here and pushes later.
    case.fetched(&left);
    case.git(&main, &["reset", "--hard", &ahead]);
    case.shows(&fresh, Some(&ahead), BRANCH, 1, &["fresh.txt"]);
}

#[test]
fn a_folder_made_from_an_integration_branch_shows_its_own_commits() {
    let Some(case) = Case::start() else {
        return;
    };
    let group = case.folder("group", "main");
    let gathered = case.commit_file(&group, "group.txt", "of others\n");
    let folder = case.folder("fix", "group");
    case.commit_file(&folder, "fix.txt", "one\n");
    case.shows(&folder, Some(&gathered), BRANCH, 1, &["fix.txt"]);

    // Accepted: with the target merged in, the group's changes are shown too, but not main's.
    let target = case.commit_file(&case.main_folder(), "main.txt", "main\n");
    case.git(&folder, &["merge", "--no-edit", "main"]);
    let files = ["fix.txt", "group.txt"];
    let read = case.shows(&folder, Some(&target), BRANCH, 3, &files);
    assert!(!read.includes_handed_in);
}

#[test]
fn after_a_hand_in_only_the_later_commits_are_new() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let first = case.commit_file(&folder, "first.txt", "one\n");
    let task = case.task(&folder, None);
    let start = case.git(&folder, &["rev-parse", "HEAD~1"]);
    case.shows(&folder, Some(&start), BRANCH, 1, &["first.txt"]);

    case.hand_in(&task, &first);
    case.shows(&folder, Some(&first), HANDED_IN, 0, &[]);
    case.commit_file(&folder, "second.txt", "two\n");
    let read = case.shows(&folder, Some(&first), HANDED_IN, 1, &["second.txt"]);
    assert!(!read.includes_handed_in);

    // Main's squash of the task does not change what the folder has beyond it.
    case.close(&task);
    case.commit_file(&case.main_folder(), "first.txt", "one\n");
    case.shows(&folder, Some(&first), HANDED_IN, 1, &["second.txt"]);
}

#[test]
fn main_merged_in_after_a_hand_in_is_not_shown_as_the_agents_work() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let first = case.commit_file(&folder, "first.txt", "one\n");
    let task = case.task(&folder, None);
    case.hand_in(&task, &first);
    let target = case.commit_file(&case.main_folder(), "main.txt", "main\n");
    case.commit_file(&case.main_folder(), "not-merged.txt", "main\n");
    case.git(&folder, &["merge", "--no-edit", &target]);
    case.commit_file(&folder, "second.txt", "two\n");
    let files = ["first.txt", "second.txt"];
    let read = case.shows(&folder, Some(&target), BRANCH, 3, &files);
    assert!(read.includes_handed_in);

    case.close(&task);
    let read = case.shows(&folder, Some(&target), BRANCH, 3, &files);
    assert!(!read.includes_handed_in);
}

#[test]
fn a_rebase_after_a_hand_in_shows_the_whole_branch() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let first = case.commit_file(&folder, "first.txt", "one\n");
    let task = case.task(&folder, None);
    case.hand_in(&task, &first);
    let target = case.commit_file(&case.main_folder(), "main.txt", "main\n");
    case.git(&folder, &["rebase", "main"]);
    let read = case.shows(&folder, Some(&target), BRANCH, 1, &["first.txt"]);
    // The handed-in commit is no longer in the branch's history.
    assert!(!read.includes_handed_in);
}

#[test]
fn a_task_on_top_of_another_does_not_show_the_lower_one() {
    let Some(case) = Case::start() else {
        return;
    };
    let lower = case.folder("lower", "main");
    case.commit_file(&lower, "lower.txt", "one\n");
    let below = case.task(&lower, None);
    let upper = case.folder("upper", "lower");
    let task = case.task(&upper, Some(&below));
    case.commit_file(&upper, "upper.txt", "one\n");
    // A review of the lower task ends with a fix, and the upper one follows it.
    let fixed = case.commit_file(&lower, "lower.txt", "two\n");
    case.hand_in(&below, &fixed);
    case.git(&upper, &["rebase", "lower"]);
    case.shows(&upper, Some(&fixed), BRANCH, 1, &["upper.txt"]);

    // Merged by squash, and then main is merged into the upper branch.
    case.close(&below);
    let target = case.commit_file(&case.main_folder(), "lower.txt", "two\n");
    case.shows(&upper, Some(&fixed), BRANCH, 1, &["upper.txt"]);
    case.git(&upper, &["merge", "--no-edit", "main"]);
    let read = case.shows(&upper, Some(&target), BRANCH, 4, &["upper.txt"]);
    assert!(!read.includes_handed_in);

    // A closed task no longer says what the folder is built on.
    case.git(&upper, &["reset", "--hard", "HEAD^1"]);
    case.close(&task);
    let names = ["lower.txt", "upper.txt"];
    let read = case.read_commits(&upper).unwrap();
    let shown: Vec<_> = read.files.iter().map(|row| name(&row.file)).collect();
    assert_eq!(shown, names, "{read:?}");
}

#[test]
fn a_rewritten_target_leaves_the_commit_that_the_folder_was_made_from() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let kept = case.head(&main);
    let dropped = case.commit_file(&main, "dropped.txt", "one\n");
    let folder = case.folder("fix", "main");
    case.commit_file(&folder, "fix.txt", "one\n");
    case.git(&main, &["reset", "--hard", &kept]);
    case.commit_file(&main, "instead.txt", "one\n");
    case.shows(&folder, Some(&dropped), BRANCH, 1, &["fix.txt"]);

    // Accepted: nothing else knows where a folder made by hand began.
    case.made_by_hand(&folder);
    let files = ["dropped.txt", "fix.txt"];
    case.shows(&folder, Some(&kept), BRANCH, 2, &files);
}

/// The branch behind a task was rewritten, and Git cleaned up.
#[test]
fn a_commit_that_git_no_longer_has_is_no_point() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let left = case.head(&main);
    let folder = case.folder("fix", "main");
    let gone = "1".repeat(40);
    let below = case.task(&main, None);
    let task = case.task(&folder, Some(&below));
    case.hand_in(&below, &gone);
    case.hand_in(&task, &gone);
    case.made_from(&folder, Some(&gone));
    let first = case.commit_file(&folder, "first.txt", "one\n");
    case.commit_file(&folder, "second.txt", "two\n");
    let files = ["first.txt", "second.txt"];
    case.shows(&folder, Some(&left), BRANCH, 2, &files);

    // Nor is the target, when it has another name now.
    case.git(&main, &["branch", "--move", "main", "trunk"]);
    case.shows(&folder, Some(&first), LAST_COMMIT, 1, &["second.txt"]);
}

#[test]
fn the_main_folder_shows_what_was_not_pushed_or_its_last_commit() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let pushed = case.head(&main);
    let first = case.commit_file(&main, "first.txt", "one\n");
    let second = case.commit_file(&main, "second.txt", "two\n");
    let read = case.shows(&main, Some(&first), LAST_COMMIT, 1, &["second.txt"]);
    assert_eq!(read.target, "main");
    // The defaults were asked for and not written down.
    let stored = case.store.lock().unwrap().task_policy(&case.project.id);
    assert_eq!(stored.unwrap(), None);

    case.fetched(&pushed);
    let files = ["first.txt", "second.txt"];
    let read = case.shows(&main, Some(&pushed), BRANCH, 2, &files);
    assert_eq!(read.target, "origin/main");
    case.fetched(&second);
    case.shows(&main, Some(&second), BRANCH, 0, &[]);

    case.git(&main, &["switch", "--create", "topic"]);
    case.commit_file(&main, "topic.txt", "one\n");
    let read = case.shows(&main, Some(&second), BRANCH, 1, &["topic.txt"]);
    assert_eq!(read.target, "main");
    assert_eq!(read.branch.as_deref(), Some("topic"));
}

#[test]
fn the_target_is_the_one_of_the_projects_policy() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    case.git(&main, &["switch", "--create", "develop"]);
    let develop = case.commit_file(&main, "develop.txt", "one\n");
    case.git(&main, &["switch", "main"]);
    let policy = TaskPolicy {
        prefix: "DEMO".into(),
        target: TaskTarget {
            branch: "develop".into(),
            remote: None,
        },
        independence: TaskIndependence::Role,
        max_review_rounds: 2,
        handin: TaskHandin {
            pushed: false,
            ci: TaskCiChecks::None,
        },
        ci: TaskCiChecks::None,
        refuse_attribution: false,
        require_files_named: false,
    };
    let mut store = case.store.lock().unwrap();
    store.put_task_policy(&case.project.id, &policy).unwrap();
    drop(store);
    let folder = case.folder("fix", "develop");
    case.made_by_hand(&folder);
    case.commit_file(&folder, "fix.txt", "one\n");
    let read = case.shows(&folder, Some(&develop), BRANCH, 1, &["fix.txt"]);
    assert_eq!(read.target, "develop");
}

#[test]
fn a_history_of_its_own_begins_with_nothing() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    case.git(&main, &["switch", "--orphan", "new"]);
    let read = case.shows(&main, None, None, 0, &[]);
    assert_eq!(read.head, None);
    assert_eq!(read.branch.as_deref(), Some("new"));

    let first = case.commit_file(&main, "first.txt", "one\n");
    let read = case.shows(&main, None, LAST_COMMIT, 1, &["first.txt"]);
    assert_eq!(added(&read.files[0]), ["one"]);
    case.commit_file(&main, "second.txt", "two\n");
    case.shows(&main, Some(&first), LAST_COMMIT, 1, &["second.txt"]);
}

#[test]
fn a_stopped_rebase_and_a_merge_under_way_show_only_commits() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let start = case.head(&folder);
    case.commit_file(&folder, "moved.txt", "one\n");
    let own = case.commit_file(&folder, "same.txt", "mine\n");
    case.commit_file(&case.main_folder(), "main.txt", "main\n");
    let target = case.commit_file(&case.main_folder(), "same.txt", "theirs\n");
    let files = ["moved.txt", "same.txt"];

    case.git_stops(&folder, &["merge", "--no-edit", "main"]);
    let read = case.shows(&folder, Some(&start), BRANCH, 2, &files);
    assert_eq!(read.head, Some(own));
    case.git(&folder, &["merge", "--abort"]);

    case.git_stops(&folder, &["rebase", "main"]);
    let read = case.shows(&folder, Some(&target), BRANCH, 1, &["moved.txt"]);
    assert_eq!(read.branch, None);
}

#[test]
fn a_long_file_and_a_mass_of_files_leave_the_rest_in_sight() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let write = |path: &str, text: &str| {
        let path = folder.path.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("a.lock", &"line\n".repeat(3000));
    write("src/cart.txt", "own\n");
    case.commit_all(&folder);
    let read = case.read_commits(&folder).unwrap();
    assert_eq!(read.total, Some(2));
    assert!(read.truncated);
    assert!(read.files[0].file.truncated);
    assert_eq!(read.files[0].file.lines.len(), 2048);
    assert_eq!(added(&read.files[1]), ["own"]);
    assert!(!read.files[1].file.truncated);

    // The comparison ends inside the second file, and the third one is still named.
    let start = case.head(&folder);
    case.made_from(&folder, Some(&start));
    let long = format!("{}\n", "x".repeat(99)).repeat(22_000);
    write("large/a.txt", &long);
    write("large/b.txt", &long);
    write("large/c.txt", "own\n");
    case.commit_all(&folder);
    let read = case.read_commits(&folder).unwrap();
    assert_eq!(read.total, Some(3));
    assert!(read.truncated);
    let last = &read.files[2].file;
    assert_eq!(name(last), "large/c.txt");
    assert!(last.truncated && last.lines.is_empty(), "{last:?}");

    // Not one row, as a new folder that is not in Git: the person has to see that it got in.
    let start = case.head(&folder);
    case.made_from(&folder, Some(&start));
    for number in 0..129 {
        write(&format!("node_modules/{number:03}.js"), "x\n");
    }
    case.commit_all(&folder);
    let read = case.read_commits(&folder).unwrap();
    assert_eq!((read.files.len(), read.total), (128, Some(129)));
    assert!(read.truncated);
    assert!(read.files.iter().all(|row| row.count.is_none()));
    assert_eq!(added(&read.files[127]), ["x"]);
}

#[test]
fn more_names_than_the_core_reads_have_no_total() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    // Only in Git: a disk would take long for so many files.
    let mut commit = "commit refs/heads/fix\ncommitter A <a@example.invalid> 0 +0000\n\
                      data 4\nmass\nfrom refs/heads/fix^0\n"
        .to_owned();
    let long = "x".repeat(200);
    for number in 0..20_000 {
        commit += &format!("M 100644 inline {long}/{number:05}\ndata 0\n");
    }
    let stream = case.f.root.path().join("stream");
    fs::write(&stream, commit).unwrap();
    let made = Command::new(&case.f.git)
        .args(["fast-import", "--quiet"])
        .current_dir(&folder.path)
        .env_clear()
        .envs(case.f.env.iter())
        .stdin(fs::File::open(&stream).unwrap())
        .status()
        .unwrap();
    assert!(made.success());
    let read = case.read_commits(&folder).unwrap();
    assert_eq!((read.files.len(), read.total), (128, None));
    assert_eq!(read.commits, 1);
    assert!(read.truncated);
}

#[test]
fn a_commit_another_branch_or_the_end_of_the_folder_during_the_read_is_told() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    case.commit_file(&folder, "fix.txt", "one\n");
    for step in [
        "\"$git\" commit --quiet --allow-empty -m during",
        "\"$git\" switch --quiet --create during",
    ] {
        case.before_the_base(step);
        let failure = case.read_commits(&folder).unwrap_err();
        assert_eq!(failure.code, "conflict", "{step}: {failure:?}");
        let details = serde_json::Value::Object(failure.details);
        assert_eq!(details, json!({"reason": "changed"}), "{step}");
        case.git_as_always();
    }
    let start = case.git(&folder, &["rev-parse", "main"]);
    let read = case.shows(&folder, Some(&start), BRANCH, 2, &["fix.txt"]);
    assert_eq!(read.branch.as_deref(), Some("during"));

    case.before_the_base(&format!("rm -rf '{}'", folder.path.display()));
    let failure = case.read_commits(&folder).unwrap_err();
    assert_eq!(failure.code, "conflict", "{failure:?}");
    let details = serde_json::Value::Object(failure.details);
    assert_eq!(details, json!({"state": "missing"}));
}

#[test]
fn a_slow_git_ends_the_read_of_the_commits_and_frees_the_queue() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    let start = case.head(&folder);
    case.commit_file(&folder, "fix.txt", "one\n");
    case.before_the_base("sleep 60");
    let began = Instant::now();
    let failure = case.read_commits(&folder).unwrap_err();
    let took = began.elapsed();
    assert_eq!(failure.code, "timeout", "{failure:?}");
    let details = serde_json::Value::Object(failure.details);
    assert_eq!(details, json!({"what": "git", "after_ms": 10_000}));
    assert!(took >= Duration::from_secs(10), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    case.git_as_always();
    case.shows(&folder, Some(&start), BRANCH, 1, &["fix.txt"]);
}

#[test]
fn the_commits_of_a_folder_that_is_not_ready_are_refused() {
    let Some(case) = Case::start() else {
        return;
    };
    let folder = case.folder("fix", "main");
    for state in ["creating", "missing", "removing", "failed"] {
        case.sql(
            "UPDATE worktrees SET state = ?2 WHERE id = ?1",
            params![folder.id, state],
        );
        let failure = case.read_commits(&folder).unwrap_err();
        assert_eq!(failure.code, "conflict", "{failure:?}");
        let details = serde_json::Value::Object(failure.details);
        assert_eq!(details, json!({"state": state}));
    }
    let unknown = Folder {
        id: Uuid::now_v7().to_string(),
        path: folder.path,
    };
    assert_eq!(case.read_commits(&unknown).unwrap_err().code, "not_found");
}
