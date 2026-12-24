//! `ade worktree cleanup` and `ade worktree log` against a real core and real Git (control.md 2.6).

use super::approvals::{complete_open, decision, pending, project};
use super::*;

struct Case<'a> {
    root: &'a Root,
    core: Core<'a>,
    /// The person's window, which asks for the cleanup.
    window: Owner,
    project: Value,
    repo: PathBuf,
}

struct Folder {
    id: String,
    path: PathBuf,
    /// The key of its task.
    task: Option<String>,
}

fn commit(repo: &Path) {
    git(repo, &["add", "--all"]);
    git(
        repo,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Files",
        ],
    );
}

impl<'a> Case<'a> {
    /// The waiting time is off, so a folder can go as soon as its task is closed.
    fn start(root: &'a Root) -> Self {
        let mut case = Self::start_with_days(root);
        case.window.call(
            "settings.set",
            json!({"id":"worktree_cleanup_days","value":0}),
            None,
        );
        case
    }

    /// The same with the days that the core has by default.
    fn start_with_days(root: &'a Root) -> Self {
        let core = writes::start_core(root, None);
        let mut owner = core.owner();
        let (repo, project) = project(root, &mut owner, "alpha");
        // Only a team project closes tasks.
        owner.call(
            "project.set_agent_mode",
            json!({"project_id":project,"mode":"team"}),
            None,
        );
        fs::write(repo.join(".gitignore"), ".env*\n").unwrap();
        fs::write(repo.join("tracked.txt"), "one\n").unwrap();
        commit(&repo);
        complete_open(root, &mut owner, &project);

        let runtime = runtime();
        let stream = runtime
            .block_on(root.platform.ipc.connect(BOUND))
            .unwrap()
            .stream;
        let mut window = Owner {
            stream,
            runtime,
            id: 0,
        };
        window.send(&json!({"t":"hello","protocol":{"versions":[1]},
            "client":{"name":"ade-test","version":"1"},
            "features":["agents","accounts","usage","control","tasks","worktree_cleanup"],
            "auth":{"scheme":"peer"}}));
        assert_eq!(window.receive()["t"], "welcome");
        Self {
            root,
            core,
            window,
            project,
            repo,
        }
    }

    fn folder(&mut self, name: &str) -> Folder {
        let made = self.window.call(
            "worktree.create",
            json!({"project_id":self.project,"task":name,
                "branch":{"name":name,"mode":"new"},"base":{"ref":"main"}}),
            Some(Uuid::now_v7()),
        );
        Folder {
            id: made["worktree"]["id"].as_str().unwrap().into(),
            path: made["worktree"]["path"].as_str().unwrap().into(),
            task: None,
        }
    }

    /// A folder whose task is open, or closed.
    fn with_task(&mut self, name: &str, closed: bool) -> Folder {
        let mut folder = self.folder(name);
        let made = self.window.call(
            "task.create",
            json!({"project_id":self.project,"kind":"research","title":name}),
            Some(Uuid::now_v7()),
        );
        let task = &made["task"];
        self.window.call(
            "task.update",
            json!({"task_id":task["id"],"worktree_id":folder.id}),
            Some(Uuid::now_v7()),
        );
        if closed {
            self.window.call(
                "task.close",
                json!({"task_id":task["id"],"outcome":"abandoned"}),
                Some(Uuid::now_v7()),
            );
        }
        folder.task = task["key"].as_str().map(str::to_owned);
        folder
    }

    /// A removal that Git began and did not end, as the core records it.
    fn cut_off(&mut self, name: &str) -> Folder {
        let folder = self.with_task(name, true);
        let db =
            rusqlite::Connection::open(self.root.platform.paths.dirs().state.join("ade.sqlite3"))
                .unwrap();
        db.busy_timeout(BOUND).unwrap();
        let head: String = db
            .query_row(
                "SELECT head FROM worktrees WHERE id = ?1",
                [&folder.id],
                |row| row.get(0),
            )
            .unwrap();
        let failure = json!({
            "code": "git_failed", "message": "The removal did not finish", "retryable": false,
            "admitted": true, "details": {"finding": "partly_removed", "branch": name,
                "head": head, "build_folders": []},
        });
        db.execute(
            "UPDATE worktrees SET state = 'failed', failure = ?2 WHERE id = ?1",
            rusqlite::params![folder.id, failure.to_string()],
        )
        .unwrap();
        fs::remove_file(folder.path.join("tracked.txt")).unwrap();
        folder
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut args = args.to_vec();
        args.extend(["--session", "control-lead"]);
        self.root.cli(Path::new(CORE), &args)
    }

    fn told(&self, args: &[&str], exit: i32) -> String {
        String::from_utf8(result(&mut self.cli(args), exit).stdout).unwrap()
    }

    /// Runs a command as it was printed, by a shell and the installed `ade`.
    fn printed(&self, text: &str, before: &str) -> Command {
        let line = text
            .lines()
            .find_map(|line| Some(line.split_once(before)?.1))
            .unwrap_or_else(|| panic!("no {before:?} in {text}"));
        let ade = self.root.platform.paths.dirs().data.join("bin/ade");
        let line = line
            .strip_prefix("ade ")
            .map(|rest| format!("'{}' {rest}", ade.display()))
            .unwrap_or_else(|| panic!("no command in {line}"));
        let mut command = self.root.cli(Path::new("/bin/sh"), &["-c", &line]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    /// The same, for a removal that the owner has to allow.
    fn allowed(&mut self, mut command: Command, reasons: &[&str]) {
        let child = command.spawn().unwrap();
        let card = pending(&mut self.window, &self.project);
        assert_eq!(card["reasons"], json!(reasons));
        decision(&mut self.window, &card["id"], "approve");
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn has_branch(&self, name: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(["rev-parse", "--verify", "--quiet", name])
            .output()
            .unwrap()
            .status
            .success()
    }
}

/// The lines under one folder's own line.
fn under(text: &str, id: &str) -> Vec<String> {
    let mut lines = text.lines().skip_while(|line| !line.starts_with(id));
    assert!(lines.next().is_some(), "{id} is not in {text}");
    lines
        .take_while(|line| line.starts_with("  "))
        .map(|line| line.trim_start().to_owned())
        .collect()
}

/// The heading that a folder's line stands under.
fn group(text: &str, id: &str) -> String {
    let at = text.lines().position(|line| line.starts_with(id)).unwrap();
    let mut before: Vec<_> = text.lines().take(at).collect();
    before.reverse();
    before
        .iter()
        .take_while(|line| !line.is_empty())
        .last()
        .map(|line| (*line).to_owned())
        .unwrap()
}

#[test]
fn the_list_names_what_can_go_and_why_every_other_folder_stays() {
    if !waiting::in_delegated_scope(
        "cleanup::the_list_names_what_can_go_and_why_every_other_folder_stays",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let done = case.with_task("done", true);
    let half = case.cut_off("half");
    let loose = case.folder("loose");
    let open = case.with_task("open", false);
    let dirty = case.with_task("dirty", true);
    fs::write(dirty.path.join("notes.txt"), "mine\n").unwrap();
    let half_new = case.cut_off("half-new");
    fs::write(half_new.path.join("notes.txt"), "mine\n").unwrap();
    let pinned = case.with_task("pinned", true);
    case.window.call(
        "worktree.pin",
        json!({"worktree_id":pinned.id,"pinned":true}),
        None,
    );

    let text = case.told(&["worktree", "cleanup"], 0);
    let summary = text.lines().next().unwrap();
    assert_eq!(summary, "Can be removed: 3. Will stay: 4.", "{text}");
    let cut = "The removal was cut off half way, and some files are already deleted. The branch is intact, and the removal can be finished.";
    let expected: [(&Folder, &str, Vec<String>); 7] = [
        (&done, "Can be removed", vec![]),
        (&half, "Can be removed", vec![cut.into()]),
        (&loose, "Can be removed by hand", vec!["The folder has no task.".into()]),
        (
            &open,
            "Will stay",
            vec![format!("Task {} is still open.", open.task.as_deref().unwrap())],
        ),
        (
            &dirty,
            "Will stay",
            vec!["Files not saved in Git: 1. Commit or delete them.".into()],
        ),
        (
            &half_new,
            "Will stay",
            vec!["The removal was cut off half way, and the folder has new files: 1. Move them elsewhere, then finish the removal.".into()],
        ),
        (
            &pinned,
            "Will stay",
            vec!["The owner pinned it. Only the owner can take the pin off, in the \"Worktree\" tab.".into()],
        ),
    ];
    for (folder, heading, lines) in expected {
        assert_eq!(group(&text, &folder.id), heading, "{text}");
        assert_eq!(under(&text, &folder.id), lines, "{text}");
        assert!(folder.path.is_dir());
    }
    // The project's own folder is nobody's task folder.
    assert_eq!(text.matches("\tmain").count(), 0, "{text}");

    // The window gets the same answer.
    let shown = case.window.call(
        "worktree.cleanup.plan",
        json!({"project_id":case.project}),
        None,
    );
    let told = read_json(case.told(&["worktree", "cleanup", "--json"], 0).as_bytes());
    assert_eq!(told, shown);
}

/// The days hold only the automatic cleanup. Whoever asks for the folder by name gets it at once.
#[test]
fn a_folder_that_still_waits_goes_by_hand() {
    if !waiting::in_delegated_scope("cleanup::a_folder_that_still_waits_goes_by_hand") {
        return;
    }
    let root = Root::new();
    let mut case = Case::start_with_days(&root);
    let done = case.with_task("done", true);
    // The core writes the record after it has answered the close.
    let details = poll(|| {
        let shown = case.window.call(
            "worktree.cleanup.plan",
            json!({"project_id":case.project,"worktree_ids":[done.id]}),
            None,
        );
        let folder = &shown["folders"][0];
        (folder["reason"] == "waiting").then(|| folder["details"].clone())
    });
    let text = case.told(&["worktree", "cleanup"], 0);
    assert_eq!(group(&text, &done.id), "Can be removed by hand", "{text}");
    let closed = details["closed_at"].as_str().unwrap();
    assert_eq!(
        under(&text, &done.id),
        [format!("The task closed {closed}.")]
    );

    let text = case.told(&["worktree", "cleanup", "--remove", "done"], 0);
    assert_eq!(text, format!("Removed {} (merged)\n", done.path.display()));
    assert!(!done.path.exists());
    assert!(case.has_branch("done"));
}

#[test]
fn a_command_that_the_list_prints_works_as_it_is_printed() {
    if !waiting::in_delegated_scope(
        "cleanup::a_command_that_the_list_prints_works_as_it_is_printed",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let outside = root.temp.path().join("outside");
    git(
        &case.repo,
        &["worktree", "add", "--detach", outside.to_str().unwrap()],
    );
    let text = case.told(&["worktree", "cleanup"], 0);
    let external = "It is outside the projects folder. Remove it with: ";
    assert!(text.contains("Nothing to remove yet"), "{text}");
    let command = case.printed(&text, external);
    case.allowed(command, &["external_worktree"]);
    assert!(!outside.exists());

    let own = case.with_task("own-key", true);
    fs::write(own.path.join(".env"), "KEY=mine\n").unwrap();
    let ignored = "It has files that are not in Git: .env. They are deleted with the folder, so check them first. Then: ";
    let text = case.told(&["worktree", "cleanup"], 0);
    // Another file came after the list: nobody agreed to that one.
    fs::write(own.path.join(".env.local"), "KEY=other\n").unwrap();
    let refused = result(&mut case.printed(&text, ignored), 1);
    let told = String::from_utf8_lossy(&refused.stderr);
    assert!(told.contains("worktree_has_ignored"), "{told}");
    for file in [".env", ".env.local", "tracked.txt", ".git"] {
        assert!(own.path.join(file).is_file(), "{file}");
    }
    fs::remove_file(own.path.join(".env.local")).unwrap();
    let text = case.told(&["worktree", "cleanup"], 0);
    let command = case.printed(&text, ignored);
    case.allowed(command, &["ignored_files"]);
    assert!(!own.path.exists());

    let done = case.with_task("done", true);
    let text = case.told(&["worktree", "cleanup"], 0);
    let gone = result(&mut case.printed(&text, "Remove by name: "), 0);
    assert_eq!(
        String::from_utf8(gone.stdout).unwrap(),
        format!("Removed {} (merged)\n", done.path.display())
    );
    assert!(!done.path.exists());
}

/// The list says only where the folder is. Its ignored files come up at the removal.
#[test]
fn an_outside_folder_with_ignored_files_goes_by_two_printed_commands() {
    if !waiting::in_delegated_scope(
        "cleanup::an_outside_folder_with_ignored_files_goes_by_two_printed_commands",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let outside = root.temp.path().join("outside");
    git(
        &case.repo,
        &["worktree", "add", "--detach", outside.to_str().unwrap()],
    );
    fs::write(outside.join(".env"), "KEY=mine\n").unwrap();
    let text = case.told(&["worktree", "cleanup"], 0);
    let external = "It is outside the projects folder. Remove it with: ";
    let refused = result(&mut case.printed(&text, external), 1);
    let told = String::from_utf8(refused.stderr).unwrap();
    assert!(told.contains("  '.env'\t1\n"), "{told}");
    for file in [".env", "tracked.txt", ".git"] {
        assert!(outside.join(file).is_file(), "{file}");
    }
    let command = case.printed(&told.replace("\nade ", "\nNext: ade "), "Next: ");
    case.allowed(command, &["external_worktree", "ignored_files"]);
    assert!(!outside.exists());
}

/// More names than a sentence holds are counted, so nobody accepts a file unseen and uncounted.
#[test]
fn many_ignored_files_are_counted_where_their_names_are_cut() {
    if !waiting::in_delegated_scope(
        "cleanup::many_ignored_files_are_counted_where_their_names_are_cut",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let folder = case.with_task("many", true);
    for at in 10..32 {
        fs::write(folder.path.join(format!(".env{at}")), "KEY=mine\n").unwrap();
    }
    fs::create_dir(folder.path.join(".env-dir")).unwrap();
    for at in 0..3 {
        fs::write(folder.path.join(format!(".env-dir/{at}")), "KEY=mine\n").unwrap();
    }
    let text = case.told(&["worktree", "cleanup"], 0);
    let lines = under(&text, &folder.id);
    assert!(
        lines[0].starts_with("It has files that are not in Git: .env-dir (3), .env10, .env11, "),
        "{text}"
    );
    assert!(
        lines[0].contains(", .env28 and 3 more, 25 files in all. They are deleted with"),
        "{text}"
    );
}

#[test]
fn a_file_that_came_after_the_list_keeps_its_folder_and_the_others_go() {
    if !waiting::in_delegated_scope(
        "cleanup::a_file_that_came_after_the_list_keeps_its_folder_and_the_others_go",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let first = case.with_task("first", true);
    let second = case.with_task("second", true);
    let half = case.cut_off("half");
    let text = case.told(&["worktree", "cleanup"], 0);
    for folder in [&first, &second, &half] {
        assert_eq!(group(&text, &folder.id), "Can be removed");
    }
    fs::write(second.path.join("notes.txt"), "mine\n").unwrap();

    // By name and by id, in the order given, and a folder that is named twice goes once.
    let words = [
        "worktree",
        "cleanup",
        "--remove",
        "second",
        half.id.as_str(),
        "first",
        "half",
    ];
    let text = case.told(&words, 1);
    assert_eq!(
        text,
        format!(
            "Kept second: Files not saved in Git: 1. Commit or delete them.\n\
             Removed {} (merged)\nRemoved {} (merged)\n",
            half.path.display(),
            first.path.display()
        )
    );
    assert!(second.path.join("notes.txt").is_file());
    assert!(!first.path.exists() && !half.path.exists());
    for branch in ["first", "second", "half"] {
        assert!(case.has_branch(branch), "{branch}");
    }

    let told = case.told(&["worktree", "cleanup", "--remove", "second", "--json"], 1);
    let told = read_json(told.as_bytes());
    assert_eq!(told["not_tried"], json!([]));
    assert_eq!(told["removals"][0]["worktree_id"], second.id.as_str());
    let refused = &told["removals"][0]["error"];
    assert_eq!(refused["code"], "worktree_kept");
    assert_eq!(refused["details"]["reason"], "uncommitted");

    // The newest first; what was kept is no removal.
    let log = case.told(&["worktree", "log"], 0);
    let rows: Vec<Vec<&str>> = log.lines().map(|line| line.split('\t').collect()).collect();
    assert_eq!(rows.len(), 2, "{log}");
    for (row, folder) in rows.iter().zip([&first, &half]) {
        assert_eq!(Path::new(row[1]), folder.path);
        assert_eq!(row[2], folder.task.as_deref().unwrap());
        assert_eq!(row[3], "from the command line");
        assert!(row[4].ends_with('B'), "{log}");
    }
    let log = case.told(&["worktree", "log", "--limit", "1"], 0);
    assert_eq!(log.lines().count(), 2, "{log}");
    assert!(log.ends_with("Older removals: --limit N, up to 100.\n"));
    let shown = case.window.call(
        "worktree.cleanup.log",
        json!({"project_id":case.project}),
        None,
    );
    let told = read_json(case.told(&["worktree", "log", "--json"], 0).as_bytes());
    assert_eq!(told, shown);

    // The pin holds for a plain removal by `ade` too, and the answer says who can take it off.
    fs::remove_file(second.path.join("notes.txt")).unwrap();
    case.window.call(
        "worktree.pin",
        json!({"worktree_id":second.id,"pinned":true}),
        None,
    );
    let refused = result(&mut case.cli(&["worktree", "remove", "second"]), 1);
    let told = String::from_utf8_lossy(&refused.stderr);
    assert!(
        told.contains("ade: worktree_kept: The owner pinned it."),
        "{told}"
    );
    let text = case.told(&["worktree", "cleanup", "--remove", "second"], 1);
    assert!(
        text.starts_with("Kept second: The owner pinned it."),
        "{text}"
    );
    assert!(second.path.is_dir());
}

#[test]
fn a_wrong_command_removes_nothing() {
    if !waiting::in_delegated_scope("cleanup::a_wrong_command_removes_nothing") {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let first = case.with_task("first", true);
    let second = case.with_task("second", true);
    let log = case.told(&["worktree", "log"], 0);
    assert_eq!(log, "Nothing was removed in 30 days\n");
    let op = Uuid::now_v7().to_string();
    let op = op.as_str();
    for (words, exit) in [
        (vec!["cleanup", "first"], 2),
        (vec!["cleanup", "--remove"], 2),
        (vec!["cleanup", "first", "--remove", "second"], 2),
        (vec!["cleanup", "--remove", "first", "--external"], 2),
        (vec!["cleanup", "--op-id", op], 2),
        (
            vec!["cleanup", "--remove", "first", "second", "--op-id", op],
            2,
        ),
        (vec!["log", "--limit", "101"], 2),
        (vec!["log", "--op-id", op], 2),
        // One wrong name stops the whole command.
        (vec!["cleanup", "--remove", "first", "scond"], 1),
    ] {
        let mut args = vec!["worktree"];
        args.extend(&words);
        result(&mut case.cli(&args), exit);
        assert!(first.path.is_dir() && second.path.is_dir(), "{words:?}");
    }
}

#[test]
fn without_a_session_the_owner_allows_each_folder() {
    if !waiting::in_delegated_scope("cleanup::without_a_session_the_owner_allows_each_folder") {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let first = case.with_task("first", true);
    let second = case.with_task("second", true);
    let outside = |args: &[&str]| {
        let mut command = root.cli(Path::new(CORE), args);
        command.args(["--project", "alpha"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    };
    // Reading needs no approval.
    let text = String::from_utf8(result(&mut outside(&["worktree", "cleanup"]), 0).stdout).unwrap();
    assert!(
        text.starts_with("Can be removed: 2. Will stay: 0."),
        "{text}"
    );

    let child = outside(&["worktree", "cleanup", "--remove", "first", "second"])
        .spawn()
        .unwrap();
    let card = pending(&mut case.window, &case.project);
    assert_eq!(
        card["subject"]["worktree_path"],
        first.path.to_str().unwrap()
    );
    assert!(first.path.is_dir());
    decision(&mut case.window, &card["id"], "approve");
    let card = pending(&mut case.window, &case.project);
    assert_eq!(
        card["subject"]["worktree_path"],
        second.path.to_str().unwrap()
    );
    decision(&mut case.window, &card["id"], "deny");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(6));
    assert!(!first.path.exists());
    assert!(second.path.is_dir());
}

/// The core gives no digest before the finish, so the first command only asks about the files.
#[test]
fn a_cut_off_removal_with_ignored_files_is_confirmed_in_two_printed_commands() {
    if !waiting::in_delegated_scope(
        "cleanup::a_cut_off_removal_with_ignored_files_is_confirmed_in_two_printed_commands",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let half = case.cut_off("half");
    fs::write(half.path.join(".env"), "KEY=mine\n").unwrap();
    let text = case.told(&["worktree", "cleanup"], 0);
    assert_eq!(group(&text, &half.id), "Will stay", "{text}");
    let asks = "It has files that are not in Git: .env. They are deleted with the folder, so check them first. While such files are there, the next command deletes nothing: it lists them and prints the command that confirms them: ";
    let refused = result(&mut case.printed(&text, asks), 1);
    assert!(half.path.join(".env").is_file());
    let told = String::from_utf8(refused.stderr).unwrap();
    assert!(told.contains("  '.env'\t1\n"), "{told}");
    let command = case.printed(&told.replace("\nade ", "\nNext: ade "), "Next: ");
    case.allowed(command, &["ignored_files"]);
    assert!(!half.path.exists());
    assert!(case.has_branch("half"));
}

/// The owner takes a while to decide, and meanwhile an ignored file is written in the folder.
#[test]
fn a_command_that_a_refused_removal_prints_works_as_it_is_printed() {
    if !waiting::in_delegated_scope(
        "cleanup::a_command_that_a_refused_removal_prints_works_as_it_is_printed",
    ) {
        return;
    }
    let root = Root::new();
    let mut case = Case::start(&root);
    let first = case.with_task("first", true);
    let mut command = root.cli(
        Path::new(CORE),
        &[
            "worktree",
            "cleanup",
            "--remove",
            "first",
            "--project",
            "alpha",
        ],
    );
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(&mut case.window, &case.project);
    fs::write(first.path.join(".env"), "KEY=mine\n").unwrap();
    decision(&mut case.window, &card["id"], "approve");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    let kept = "Kept first: It has files that are not in Git: .env. They are deleted with the folder, so check them first. Then: ";
    assert!(text.starts_with(kept), "{text}");
    assert!(first.path.join(".env").is_file());

    let child = case.printed(&text, kept).spawn().unwrap();
    let card = pending(&mut case.window, &case.project);
    assert!(
        card["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("ignored_files")),
        "{card}"
    );
    decision(&mut case.window, &card["id"], "approve");
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!first.path.exists());
}

/// The computer goes to sleep or the core ends while a folder is being deleted.
#[test]
fn a_lost_answer_ends_the_run_and_names_what_was_never_tried() {
    if !waiting::in_delegated_scope(
        "cleanup::a_lost_answer_ends_the_run_and_names_what_was_never_tried",
    ) {
        return;
    }
    let root = Root::new();
    let dir = root.temp.path().to_owned();
    let bin = dir.join("fixture-home/bin");
    fs::create_dir_all(&bin).unwrap();
    // Git reaches the second folder and does not come back while the core is there.
    ade_platform::fixture_fs::write_script(
        &bin.join("git"),
        &format!(
            "#!/bin/sh\ncase \" $* \" in\n*' worktree remove '*/second' ')\n  : > '{dir}/git.reached'\n  \
             at=0\n  while [ ! -e '{dir}/git.go' ] && [ $at -lt 60 ]; do sleep 1; at=$((at + 1)); done\n  \
             exit 1;;\nesac\nexec /usr/bin/git \"$@\"\n",
            dir = dir.display()
        ),
        0o700,
    )
    .unwrap();
    let mut case = Case::start(&root);
    let first = case.with_task("first", true);
    let second = case.with_task("second", true);
    let third = case.with_task("third", true);
    let mut command = case.cli(&[
        "worktree", "cleanup", "--remove", "first", "second", "third",
    ]);
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    poll(|| dir.join("git.reached").exists().then_some(()));
    case.core.child.kill().unwrap();
    case.core.child.wait().unwrap();
    let output = child.wait_with_output().unwrap();
    fs::write(dir.join("git.go"), "").unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "Removed {} (merged)\n\
             No answer about second: it may be removed already. Check with: ade worktree log --session 'control-lead'\n\
             Not tried: third\n",
            first.path.display()
        )
    );
    assert!(second.path.is_dir() && third.path.is_dir());
}
