//! Removals by the list, their history and the finish of one that was cut off (core-ipc.md 4.4.9).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;

use super::*;
use crate::store::WorktreeRecord;
use crate::wire::worktrees::{
    CleanupLogArgs, CleanupLogResult, ListedFolder, RemovalOutcome, RemovedBy,
};

mod close;
mod pass;
mod refused;

const IGNORED: &str = "target/\ndist/\nnode_modules\n.env\n";

type Act = fn(&Case, &Folder);

fn case() -> Option<Case> {
    Case::with_files(&[
        ("tracked.txt", "one\n"),
        ("package.json", "{}\n"),
        (".gitignore", IGNORED),
    ])
}

fn builds(folder: &Folder) {
    write(&folder.path.join("target/CACHEDIR.TAG"), TAG);
    write(&folder.path.join("target/debug/app"), "built\n");
    write(&folder.path.join("dist/index.js"), "made\n");
    // A package brings such a file, and it is nobody's key.
    write(&folder.path.join("node_modules/tool/.env"), "sample\n");
}

/// The files of a folder, each with what a write to it would change.
fn files(folder: &Folder) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut found = Vec::new();
    entries(&folder.path, &mut found);
    found.retain(|(path, ..)| !path.is_dir());
    found.sort();
    found
}

fn with_reason(reason: FolderReason, mut details: Value) -> Value {
    details["reason"] = json!(reason);
    details
}

fn one_ignored(group: &str) -> Value {
    json!({"groups": [{"path": group, "files": 1}], "count": 1})
}

impl Case {
    /// What the list showed the person.
    fn shown(&self, folder: &Folder) -> ListedFolder {
        let judged = self.judged(&folder.id);
        ListedFolder {
            branch: judged.branch,
            head: judged.head,
        }
    }

    fn remove_shown(
        &self,
        context: &GitContext<'_>,
        folder: &Folder,
        shown: ListedFolder,
    ) -> Result<RemoveResult, Error> {
        let mut args = remove_args(&folder.id);
        args.cleanup = Some(shown);
        remove_worktree(context, &request("worktree.remove"), args)
    }

    fn remove_by_list(&self, folder: &Folder) -> Result<RemoveResult, Error> {
        let shown = self.shown(folder);
        self.remove_shown(&self.context(), folder, shown)
    }

    #[track_caller]
    fn goes(&self, folder: &Folder) -> RemoveResult {
        let removed = self.remove_by_list(folder).unwrap();
        assert!(!folder.path.exists());
        assert!(self.row(folder).is_none());
        assert_eq!(removed.branch.outcome, BranchDisposition::NotRequested);
        removed
    }

    fn row(&self, folder: &Folder) -> Option<WorktreeRecord> {
        self.store.lock().unwrap().worktree(&folder.id).unwrap()
    }

    /// Told to remove a folder, Git runs these commands in it instead and exits with this code.
    fn git_does(&self, commands: &str, exit: u8) {
        self.git_instead(
            "worktree remove",
            &format!(
                "set -e\n  touch '{}'\n  for folder; do :; done\n  cd \"$folder\"\n  {commands}\n  \
                 exit {exit}",
                self.started().display(),
            ),
        );
    }

    /// Git runs this in place of one of its commands.
    fn git_instead(&self, of: &str, script: &str) {
        self.git_after(&format!(
            "case \" $* \" in\n*' {of} '*)\n  {script};;\nesac"
        ));
    }

    /// Git keeps a list of its commands with every argument.
    fn git_recorded(&self) {
        let _ = fs::remove_file(self.record());
        self.git_after(&format!(
            "{{ printf '%s\\n' \"$@\"; echo; }} >> '{}'",
            self.record().display()
        ));
    }

    fn record(&self) -> PathBuf {
        self.f.root.path().join("git-commands")
    }

    /// The commands since then, without the settings that every command gets first.
    fn commands(&self) -> Vec<Vec<String>> {
        let record = fs::read_to_string(self.record()).unwrap();
        let commands: Vec<Vec<String>> = record
            .split_terminator("\n\n")
            .map(|command| {
                let mut arguments = command.lines().map(str::to_owned).peekable();
                while arguments.next_if(|argument| argument == "-c").is_some() {
                    arguments.next();
                }
                arguments.collect()
            })
            // Asked each time that the core is told which Git to use.
            .filter(|command: &Vec<String>| command[0] != "--version")
            .collect();
        assert!(!commands.is_empty(), "Git was not asked");
        commands
    }

    fn git_after(&self, first: &str) {
        let wrapper = self.f.root.path().join("git-wrapper");
        let script = format!(
            "#!/bin/sh\n{first}\nexec '{git}' \"$@\"\n",
            git = self.f.git.display(),
        );
        ade_platform::fixture_fs::write_script(&wrapper, &script, 0o700).unwrap();
        self.f.make_executable(&wrapper);
        self.f.use_git(wrapper);
    }

    /// The core starts again, after a restart of the computer or without one.
    fn core_starts(&self, computer_too: bool) {
        if computer_too {
            self.sql(
                "UPDATE operations SET plan = json_set(plan, '$.launch.boot', ?1)
                 WHERE survivors = 'possible'",
                [Uuid::now_v7().to_string()],
            );
        }
        recover_worktrees_at_startup(&GitContext {
            core_instance: "restart",
            ..self.context()
        })
        .unwrap();
    }

    /// The computer goes off in the middle of a removal, after Git ran these commands in the folder.
    /// `core_starts` is the next start.
    #[track_caller]
    fn goes_off_in_a_removal(&self, folder: &Folder, cut: &str) {
        self.git_does(cut, 0);
        let started = self.started();
        let publish = |_: SubscriptionData| assert!(!started.exists(), "the core ends here");
        let mut context = self.context();
        context.publish = &publish;
        let request = request("worktree.remove");
        let removal =
            AssertUnwindSafe(|| remove_worktree(&context, &request, remove_args(&folder.id)));
        assert!(catch_unwind(removal).is_err());
        assert_eq!(self.row(folder).unwrap().state, State::Removing);
        self.git_as_always();
    }

    /// A creation that Git was cut off in, as its settlement leaves it.
    fn failed_creation(&self, folder: &Folder) {
        let failure = json!({
            "code": "interrupted", "message": "Git operation was interrupted",
            "retryable": false, "admitted": true, "details": {"finding": "incomplete_checkout"},
        });
        self.sql(
            "UPDATE worktrees SET state = 'failed', failure = ?2 WHERE id = ?1",
            params![folder.id, failure.to_string()],
        );
    }

    /// The disk of what is at the folder's path now had another number when its row was stored.
    fn renumbered(&self, folder: &Folder) {
        let paths = &self.f.runner.platform.paths;
        let present = paths.file_id(&folder.path).unwrap();
        let (_, object) = present.as_str().split_once(':').unwrap();
        self.sql(
            "UPDATE worktrees SET file_id = ?2 WHERE id = ?1",
            params![folder.id, format!("other-disk:{object}")],
        );
        let stored = self.row(folder).unwrap().file_id.unwrap();
        assert!(stored != present && stored.same_object(&present));
    }

    fn git_as_always(&self) {
        self.f.use_git(self.f.git.clone());
        let _ = fs::remove_file(self.started());
    }

    /// There once Git was told to remove a folder.
    fn started(&self) -> PathBuf {
        self.f.root.path().join("git-started")
    }

    /// Whether the system leaves open that a process tree ended (4.4.8). CI always does, so no case
    /// passes there without its checks. It does not inside a unit of ADE's own.
    fn end_stays_open(&self) -> bool {
        let session = self.f.runner.unit_kind().unwrap() == UnitKind::Session;
        assert!(session || std::env::var_os("CI").is_none());
        session
    }

    /// While a Git command may still change the folder, neither the list nor the row removes it,
    /// and no attempt starts a command that writes. Returns what each of them answers.
    #[track_caller]
    fn waits(&self, folder: &Folder, shown: ListedFolder) -> [Error; 2] {
        self.git_recorded();
        let files = files(folder);
        self.keeps_all(folder, FolderReason::MayBeInUse, json!({}));
        let request = request("worktree.remove");
        let failures = [
            self.remove_shown(&self.context(), folder, shown),
            remove_worktree(&self.context(), &request, remove_args(&folder.id)),
        ]
        .map(Result::unwrap_err);
        for failure in &failures {
            assert!(!failure.admitted, "{failure:?}");
        }
        for command in self.commands() {
            let writes = match command[0].as_str() {
                "worktree" => command[1] != "list",
                "checkout-index" | "update-ref" | "config" => true,
                _ => false,
            };
            assert!(!writes, "{command:?}");
        }
        assert_eq!(self::files(folder), files);
        self.git_as_always();
        failures
    }

    fn log(&self, before: Option<String>, limit: Option<u32>) -> CleanupLogResult {
        let args = CleanupLogArgs {
            project_id: self.project.id.clone(),
            before,
            limit,
        };
        cleanup_log(&self.context(), &args).unwrap()
    }
}

#[test]
fn build_folders_go_with_a_finished_folder_and_its_branch_stays() {
    let Some(case) = case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("finished");
    builds(&folder);
    let path = case.row(&folder).unwrap().canonical_path.unwrap();
    case.git_recorded();
    let removed = case.goes(&folder);
    // Git refuses a folder with a new file, unless it is forced.
    let removals: Vec<_> = case
        .commands()
        .into_iter()
        .filter(|command| command[0] == "worktree" && command[1] == "remove")
        .collect();
    assert_eq!(removals, [["worktree", "remove", "--", path.as_str()]]);
    case.git_as_always();
    assert_eq!(removed.evidence.kind, EvidenceKind::Merged);
    assert!(case.branch("finished").is_some());

    // A detached folder has no branch to name.
    let folder = case.done("detached");
    case.f.git(&folder.path, &["switch", "--detach"]);
    case.refresh();
    let shown = case.shown(&folder);
    assert_eq!(shown.branch, None);
    assert!(shown.head.is_some());
    case.goes(&folder);

    // A reason that stops only the pass does not stop the person.
    let folder = case.folder("without-a-task");
    case.keeps(
        &folder,
        FolderReason::NoClosedTask,
        FolderHold::Automatic,
        json!({}),
    );
    case.goes(&folder);
}

#[test]
fn a_squash_merge_is_the_evidence_only_of_a_removal_by_the_list() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.folder("squashed");
    let task = case.task(&folder, Some(1));
    let head = case.commit(&folder.path, "own work\n");
    case.f.git(&case.f.repo, &["merge", "--squash", "squashed"]);
    case.f.git(&case.f.repo, &["commit", "-m", "squashed"]);
    let merged = case.head(&case.f.repo);

    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_kept");
    assert_eq!(
        Value::Object(failure.details),
        with_reason(FolderReason::NotInMain, json!({"merge_recorded": false}))
    );

    case.squashed(&task, &head, &merged, 2);
    let failure = case.remove(&folder).unwrap_err();
    assert_eq!(failure.code, "branch_not_merged_or_pushed");
    let removed = case.goes(&folder);
    assert_eq!(removed.evidence.kind, EvidenceKind::Squashed);
    assert_eq!(removed.evidence.r#ref.as_deref(), Some("refs/heads/main"));
    assert_eq!(removed.evidence.commit, Some(merged));
    assert_eq!(case.branch("squashed"), Some(head));
}

/// The list was shown, and then something changed: before the request, and again after its
/// admission, when only the last check is left.
#[test]
fn what_changes_after_the_list_was_shown_keeps_the_folder_at_each_step() {
    let Some(case) = case() else {
        return;
    };
    let changes: [(&str, FolderReason, Value, Act); 8] = [
        (
            "env",
            FolderReason::IgnoredFiles,
            one_ignored(".env"),
            |_, folder| write(&folder.path.join(".env"), "KEY=mine\n"),
        ),
        (
            "env-in-dist",
            FolderReason::IgnoredFiles,
            one_ignored("dist"),
            |_, folder| write(&folder.path.join("dist/.env"), "KEY=mine\n"),
        ),
        (
            "mark-taken",
            FolderReason::IgnoredFiles,
            one_ignored("target"),
            |_, folder| fs::remove_file(folder.path.join("target/CACHEDIR.TAG")).unwrap(),
        ),
        (
            "new-file",
            FolderReason::Uncommitted,
            json!({"modified": 0, "untracked": 1}),
            |_, folder| write(&folder.path.join("notes.txt"), "mine\n"),
        ),
        (
            "edited",
            FolderReason::Uncommitted,
            json!({"modified": 1, "untracked": 0}),
            |_, folder| write(&folder.path.join("tracked.txt"), "mine\n"),
        ),
        (
            "new-commit",
            FolderReason::ChangedSincePlan,
            json!({}),
            |case, folder| {
                case.f
                    .git(&folder.path, &["commit", "--allow-empty", "-m", "mine"]);
            },
        ),
        (
            "other-branch",
            FolderReason::ChangedSincePlan,
            json!({}),
            |case, folder| {
                case.f
                    .git(&folder.path, &["switch", "-c", &format!("{}-2", folder.id)]);
            },
        ),
        ("pin", FolderReason::Pinned, json!({}), |case, folder| {
            case.pin(folder, true);
        }),
    ];
    // Git would leave a mark if it were started.
    case.git_does("true", 0);
    for (name, reason, details, change) in &changes {
        for admitted in [false, true] {
            let folder = case.done(&format!("{name}-{admitted}"));
            builds(&folder);
            let shown = case.shown(&folder);
            let publish = |event: SubscriptionData| {
                if admitted
                    && matches!(&event, SubscriptionData::WorktreeUpdated { worktree }
                        if worktree.state == State::Removing)
                {
                    change(&case, &folder);
                }
            };
            let mut context = case.context();
            context.publish = &publish;
            if !admitted {
                change(&case, &folder);
            }
            let failure = case.remove_shown(&context, &folder, shown).unwrap_err();
            assert_eq!(failure.code, "worktree_kept", "{name}: {failure:?}");
            assert_eq!(
                Value::Object(failure.details),
                with_reason(*reason, details.clone()),
                "{name}"
            );
            assert_eq!(failure.admitted, admitted, "{name}");
            assert!(!case.started().exists(), "{name}: Git was started");
            assert!(folder.path.join("dist/index.js").is_file(), "{name}");
            let row = case.row(&folder).unwrap();
            assert_eq!((row.state, row.failure), (State::Ready, None), "{name}");
        }
    }
    // Nothing was deleted, so the history has nothing to say.
    assert!(case.log(None, None).entries.is_empty());
}

/// `ade` prints the removal from the folder's own row with it, for a person to run.
#[test]
fn the_list_gives_the_digest_of_the_ignored_files_and_a_later_file_makes_it_useless() {
    let Some(case) = case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("own-key");
    builds(&folder);
    assert_eq!(case.judged(&folder.id).ignored_digest, None);
    write(&folder.path.join(".env"), "KEY=mine\n");
    let remove = |digest: Option<String>| {
        let mut args = remove_args(&folder.id);
        args.ignored_digest = digest;
        remove_worktree(&case.context(), &request("worktree.remove"), args)
    };

    let shown = case.judged(&folder.id).ignored_digest;
    assert_eq!(
        json!(shown),
        remove(None).unwrap_err().details["digest"],
        "both name the same files"
    );
    write(&folder.path.join("dist/.env"), "KEY=other\n");
    let before = files(&folder);
    let refused = remove(shown).unwrap_err();
    assert_eq!(refused.code, "worktree_has_ignored", "{refused:?}");
    assert_eq!(files(&folder), before);

    remove(case.judged(&folder.id).ignored_digest).unwrap();
    assert!(!folder.path.exists());

    // What a cut-off removal shows before its finish is not what the removal will count.
    let folder = case.folder("cut-off");
    write(&folder.path.join(".env"), "KEY=mine\n");
    case.cut_off(&folder, &[]);
    let judged = case.judged(&folder.id);
    assert_eq!(judged.reason, Some(FolderReason::IgnoredFiles));
    assert_eq!(judged.ignored_digest, None);
}

#[test]
fn a_link_goes_and_what_it_leads_to_stays() {
    let Some(case) = case() else {
        return;
    };
    let shared = case.f.projects.as_path().join("shared");
    write(&shared.join("package/file"), "shared\n");
    for (task, link) in [("named", "node_modules"), ("inside", "node_modules/shared")] {
        let folder = case.done(task);
        let link = folder.path.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        case.f.symlink(&shared, &link);
        case.goes(&folder);
        assert_eq!(
            fs::read_to_string(shared.join("package/file")).unwrap(),
            "shared\n"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// Git ended, and the core saw what it left.
    Git,
    /// The core ended before it could settle the removal, and does it at its next start.
    Core,
    /// Git failed. Where the system cannot prove that nothing of it still runs, a restart of the
    /// computer does.
    Computer,
}

/// Git began to delete and did not end, in each way that it can stop.
#[test]
fn a_removal_that_git_did_not_end_is_recorded_kept_and_finished() {
    let cuts = [
        ("tracked", "rm tracked.txt"),
        ("tracked-and-git", "rm tracked.txt .git"),
        ("mark", "rm tracked.txt target/CACHEDIR.TAG"),
        ("ignore", "rm .gitignore"),
        ("ignore-and-git", "rm .gitignore target/CACHEDIR.TAG .git"),
    ];
    for (name, cut) in cuts {
        for end in [End::Git, End::Core, End::Computer] {
            let Some(case) = case().and_then(Case::where_programs_are_told) else {
                return;
            };
            let folder = case.done("cut-off");
            builds(&folder);
            let shown = case.shown(&folder);
            let taken: Vec<_> = cut.split(' ').skip(1).collect();
            let mut left = files(&folder);
            left.retain(|(path, ..)| !taken.iter().any(|file| *path == folder.path.join(file)));
            case.git_does(cut, u8::from(end == End::Computer));
            if end == End::Core {
                let started = case.started();
                let publish =
                    |_: SubscriptionData| assert!(!started.exists(), "the core ends here");
                let mut context = case.context();
                context.publish = &publish;
                let removal =
                    AssertUnwindSafe(|| case.remove_shown(&context, &folder, shown.clone()));
                assert!(catch_unwind(removal).is_err());
                let row = case.row(&folder).unwrap();
                assert_eq!(row.state, State::Removing, "{name}");
                case.git_as_always();
                case.core_starts(false);
            } else {
                let failure = case
                    .remove_shown(&case.context(), &folder, shown.clone())
                    .unwrap_err();
                assert_eq!(failure.code, "git_failed", "{name}: {failure:?}");
                assert!(failure.admitted);
                assert!(case.started().exists(), "{name}");
                case.git_as_always();
                if end == End::Computer {
                    if case.end_stays_open() {
                        assert_eq!(failure.details["survivors"], "possible", "{name}");
                        assert_eq!(failure.details.get("finding"), None, "{name}");
                        let [by_list, from_row] = case.waits(&folder, shown.clone());
                        // Also without its `.git` file nobody replaced the folder.
                        assert_eq!(by_list.code, "worktree_kept", "{name}");
                        assert_eq!(by_list.details["reason"], "may_be_in_use", "{name}");
                        assert_eq!(from_row.code, "worktree_has_survivors", "{name}");
                    }
                    case.core_starts(true);
                } else {
                    assert_eq!(failure.details["finding"], "partly_removed", "{name}");
                }
            }
            let name = format!("{name}, {end:?}");

            let row = case.row(&folder).unwrap();
            assert_eq!(row.state, State::Failed, "{name}");
            let details = &row.failure.as_ref().unwrap().details;
            assert_eq!(details["finding"], "partly_removed", "{name}");
            assert_eq!(details["branch"], json!(shown.branch), "{name}");
            assert_eq!(details["head"], json!(shown.head), "{name}");
            assert_eq!(
                details["build_folders"],
                json!(["dist", "node_modules", "target"]),
                "{name}"
            );
            // Neither the settlement nor what follows puts a file back or changes one.
            assert_eq!(files(&folder), left, "{name}");
            // Git calls the folder without its `.git` file prunable. The row stays all the same.
            case.refresh();
            assert_eq!(case.row(&folder).unwrap().failure, row.failure, "{name}");
            assert_eq!(files(&folder), left, "{name}");
            let judged = case.judged(&folder.id);
            assert_eq!(files(&folder), left, "{name}");
            assert!(judged.partly_removed, "{name}");
            assert_eq!(judged.reason, None, "{name}: {judged:?}");

            // Somebody's new file keeps what is left, in the list and in the removal.
            let new = [
                (
                    "notes.txt",
                    FolderReason::Uncommitted,
                    json!({"modified": 0, "untracked": 1}),
                ),
                ("dist/.env", FolderReason::IgnoredFiles, one_ignored("dist")),
            ];
            for (file, reason, details) in &new {
                let file = folder.path.join(file);
                write(&file, "mine\n");
                case.keeps_all(&folder, *reason, details.clone());
                fs::remove_file(&file).unwrap();
            }
            for (file, reason, details) in new {
                let file = folder.path.join(file);
                write(&file, "mine\n");
                let failure = case.remove_by_list(&folder).unwrap_err();
                assert_eq!(failure.code, "worktree_kept", "{name}: {failure:?}");
                assert_eq!(Value::Object(failure.details), with_reason(reason, details));
                assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
                fs::remove_file(&file).unwrap();
            }

            case.goes(&folder);
            assert_eq!(
                read_git_worktrees(&case.f.runner, &case.f.repo)
                    .unwrap()
                    .len(),
                1
            );
            let outcomes: Vec<_> = case
                .log(None, None)
                .entries
                .into_iter()
                .map(|entry| (entry.outcome, entry.code))
                .collect();
            let code = if end == End::Core {
                "interrupted"
            } else {
                "git_failed"
            };
            assert_eq!(
                outcomes,
                [
                    (RemovalOutcome::Removed, None),
                    (RemovalOutcome::Failed, Some(code.to_owned())),
                ],
                "{name}"
            );
        }
    }
}

/// Git took the `.git` file and may still run. The folder is told by its file id from another one
/// that somebody put in its place.
#[test]
fn a_folder_that_git_left_without_its_link_is_told_from_a_replaced_one() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("linkless");
    builds(&folder);
    let shown = case.shown(&folder);
    case.git_does("rm tracked.txt .git", 1);
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "git_failed");
    case.git_as_always();
    if !case.end_stays_open() {
        return;
    }
    let [by_list, from_row] = case.waits(&folder, shown.clone());
    assert_eq!(by_list.code, "worktree_kept");
    assert_eq!(by_list.details["reason"], "may_be_in_use");
    assert_eq!(from_row.code, "worktree_has_survivors");

    fs::rename(&folder.path, case.f.projects.as_path().join("aside")).unwrap();
    write(&folder.path.join("notes.txt"), "somebody's\n");
    for failure in case.waits(&folder, shown) {
        assert_eq!(failure.code, "worktree_identity_mismatch");
    }
}

/// Event: the computer restarts, and the disk of the task folders gets another number. What failed
/// before that or was cut off by it is removed in the end, and what is not saved keeps the folder
/// with the same answer as under the old number.
#[track_caller]
fn a_renumbered_disk_changes_no_answer(fails: impl Fn(&Case, &Folder)) {
    let Some(case) = case() else {
        return;
    };
    let answers = [false, true].map(|renumbered| {
        let folder = case.done(if renumbered { "renumbered" } else { "same" });
        fails(&case, &folder);
        if renumbered {
            renumber(&case.store, &case.project.id);
        }
        case.core_starts(true);
        let row = case
            .row(&folder)
            .expect("the row stays for the next removal");
        assert_eq!(row.state, State::Failed);

        let judged = case.judged(&folder.id);
        let mut said = vec![json!([judged.reason, judged.partly_removed])];
        for (file, text) in [
            ("tracked.txt", "mine\n"),
            ("notes.txt", "mine\n"),
            (".env", "KEY=mine\n"),
        ] {
            let file = folder.path.join(file);
            write(&file, text);
            let refused = case.remove(&folder).unwrap_err();
            said.push(json!([refused.code, refused.admitted, refused.details]));
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            if file.ends_with("tracked.txt") {
                write(&file, "one\n");
            } else {
                fs::remove_file(&file).unwrap();
            }
        }

        case.remove(&folder).unwrap();
        assert!(!folder.path.exists());
        assert!(case.row(&folder).is_none());
        said
    });
    assert_eq!(answers[0], answers[1]);
    // Ignored files are looked for last, after the admission.
    let refused: Vec<_> = answers[1][1..]
        .iter()
        .map(|said| json!([said[0], said[1]]))
        .collect();
    let expected = [
        json!(["worktree_dirty", false]),
        json!(["worktree_dirty", false]),
        json!(["worktree_has_ignored", true]),
    ];
    assert_eq!(refused, expected);
}

#[test]
fn a_failed_creation_is_removed_on_a_renumbered_disk() {
    a_renumbered_disk_changes_no_answer(Case::failed_creation);
}

#[test]
fn a_removal_cut_off_by_a_restart_is_finished_on_a_renumbered_disk() {
    a_renumbered_disk_changes_no_answer(|case, folder| {
        case.goes_off_in_a_removal(folder, "rm tracked.txt");
    });
}

/// Git has deleted the folder's own proof, and the time noted before it started takes its place.
#[test]
fn a_removal_cut_off_after_the_link_went_is_finished_on_a_renumbered_disk() {
    a_renumbered_disk_changes_no_answer(|case, folder| {
        case.goes_off_in_a_removal(folder, "rm tracked.txt .git");
    });
}

/// An earlier version noted no time, and some file systems keep none. Then a folder without its
/// link stays as it is once its disk has another number.
#[test]
fn a_folder_without_its_link_and_without_a_creation_time_is_left_alone() {
    let Some(case) = case() else {
        return;
    };
    for (task, noted) in [
        ("old-receipt", "json_remove(plan, '$.record.made_at')"),
        (
            "no-time",
            "json_set(plan, '$.record.made_at', json('null'))",
        ),
    ] {
        let folder = case.done(task);
        let made = registry::folder_made(&folder.path);
        assert!(
            made.is_some(),
            "the file system of the cases keeps the time"
        );
        case.goes_off_in_a_removal(&folder, "rm tracked.txt .git");
        let plan = |column: &str| -> Option<String> {
            let sql = format!(
                "SELECT {column} FROM operations WHERE op = 'worktree.remove' AND target_id = ?1"
            );
            let db = case.db();
            db.query_row(&sql, [&folder.id], |row| row.get(0)).unwrap()
        };
        assert_eq!(plan("json_extract(plan, '$.record.made_at')"), made);
        case.sql(
            &format!(
                "UPDATE operations SET plan = {noted} WHERE op = 'worktree.remove' AND target_id = ?1"
            ),
            [&folder.id],
        );
        assert_eq!(plan("json_extract(plan, '$.record.made_at')"), None);
        case.renumbered(&folder);
        let left = files(&folder);

        case.core_starts(true);
        assert!(case.row(&folder).is_none(), "{task}");
        assert_eq!(files(&folder), left, "{task}");
        let failure: Value = serde_json::from_str(&plan("error").unwrap()).unwrap();
        assert_eq!(
            failure["details"]["leftover_path"],
            json!(folder.path),
            "{task}"
        );
    }

    // The same for a removal that an earlier version had already settled.
    let folder = case.done("settled-before");
    case.cut_off(&folder, &[]);
    for gone in ["tracked.txt", ".git"] {
        fs::remove_file(folder.path.join(gone)).unwrap();
    }
    case.renumbered(&folder);
    let left = files(&folder);
    assert!(case.judged(&folder.id).reason.is_some());
    let refused = case.remove(&folder).unwrap_err();
    assert_eq!(refused.code, "worktree_identity_mismatch");
    assert_eq!(files(&folder), left);

    // Neither time is known here, and that they agree in it proves nothing.
    if std::env::consts::OS == "linux" {
        let kernel = Path::new("/proc");
        assert_eq!(registry::folder_made(kernel), None);
        let paths = &case.f.runner.platform.paths;
        let present = paths.file_id(kernel).unwrap();
        let (_, object) = present.as_str().split_once(':').unwrap();
        let row = WorktreeRecord {
            canonical_path: Some(paths.canonicalize(kernel).unwrap()),
            file_id: serde_json::from_value(json!(format!("other-disk:{object}"))).unwrap(),
            ..case.row(&folder).unwrap()
        };
        let context = case.context();
        for noted in [None, Some("1970-01-01T00:00:00.000Z")] {
            assert!(!crate::git::cleanup::is_left(
                &context,
                &case.project,
                &row,
                noted
            ));
        }
    }
}

/// Event: another disk is mounted where the task folders were, and the folder at the path has by
/// chance the object number of the recorded one. It is somebody's.
#[test]
fn a_strangers_folder_with_the_same_object_number_is_not_touched() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("stranger");
    case.goes_off_in_a_removal(&folder, "rm tracked.txt .git");
    case.core_starts(true);
    assert!(case.row(&folder).unwrap().failure.is_some());
    let aside = case.f.projects.as_path().join("aside");
    fs::rename(&folder.path, aside).unwrap();
    // A file system stamps by its tick, up to 10 ms behind.
    std::thread::sleep(Duration::from_millis(20));
    write(&folder.path.join("package.json"), "{}\n");
    write(&folder.path.join("notes.txt"), "somebody's\n");
    case.renumbered(&folder);
    let theirs = files(&folder);

    assert!(case.judged(&folder.id).reason.is_some());
    let refused = case.remove(&folder).unwrap_err();
    assert_eq!(refused.code, "worktree_identity_mismatch");
    assert_eq!(files(&folder), theirs);
    case.core_starts(true);
    case.remove(&folder).unwrap_err();
    assert_eq!(files(&folder), theirs);
}

/// The same with a folder of a second copy of the repository, which keeps its worktrees under the
/// same names. What Git recorded in the copy has the same name and time as the project's own.
#[test]
fn a_task_folder_of_a_second_copy_of_the_repository_is_not_touched() {
    let Some(case) = case() else {
        return;
    };
    for (task, cut_off) in [("copy-cut-off", true), ("copy-failed", false)] {
        let folder = case.done(task);
        if cut_off {
            case.cut_off(&folder, &[]);
        } else {
            case.failed_creation(&folder);
        }
        let copy = case.f.projects.as_path().join(format!("second-{task}"));
        let args = [OsStr::new("-a"), case.f.repo.as_os_str(), copy.as_os_str()];
        case.f.utility("cp", &args);
        let record = copy.join(".git/worktrees").join(task);
        write(
            &folder.path.join(".git"),
            &format!("gitdir: {}\n", record.display()),
        );
        fs::remove_file(folder.path.join("tracked.txt")).unwrap();
        case.renumbered(&folder);
        let theirs = files(&folder);

        let context = case.context();
        let listed = read_git_worktrees(&case.f.runner, &case.f.repo).unwrap();
        let row = case.row(&folder).unwrap();
        let item = registry::find_listed(&context, &row, &listed).unwrap();
        let checkout = registry::inspect_checkout(&context, item.unwrap()).unwrap();
        assert!(
            registry::is_recorded(&row, &checkout),
            "the name and the time alone would take it"
        );

        assert!(case.judged(&folder.id).reason.is_some(), "{task}");
        let refused = case.remove(&folder).unwrap_err();
        assert_eq!(refused.code, "worktree_identity_mismatch", "{task}");
        assert_eq!(files(&folder), theirs, "{task}");
        assert!(record.join("HEAD").is_file(), "{task}");
    }
}

/// The finish belongs to every removal, and never writes over a file that is there.
#[test]
fn a_removal_from_the_row_finishes_a_cut_off_one_too() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("from-the-row");
    case.git_does("rm package.json .git", 0);
    let failure = remove_worktree(
        &case.context(),
        &request("worktree.remove"),
        remove_args(&folder.id),
    )
    .unwrap_err();
    assert_eq!(failure.details["finding"], "partly_removed");
    assert_eq!(failure.details["build_folders"], json!([]));
    case.git_as_always();

    write(&folder.path.join("tracked.txt"), "mine\n");
    let failure = case.remove(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_dirty");
    assert_eq!(failure.details["modified"], 1);
    assert_eq!(
        fs::read_to_string(folder.path.join("tracked.txt")).unwrap(),
        "mine\n"
    );
    assert!(
        folder.path.join("package.json").is_file(),
        "it was put back"
    );

    write(&folder.path.join("tracked.txt"), "one\n");
    case.remove(&folder).unwrap();
    assert!(!folder.path.exists());
}

#[test]
fn a_removal_that_git_refused_whole_leaves_the_folder_as_it_was() {
    let Some(case) = case().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("refused");
    builds(&folder);
    case.git_does("true", 0);
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "git_failed");
    assert_eq!(failure.details.get("finding"), None);
    let row = case.row(&folder).unwrap();
    assert_eq!((row.state, row.failure), (State::Ready, None));
    case.git_as_always();
    case.keeps(
        &folder,
        FolderReason::RemovalFailed,
        FolderHold::Automatic,
        json!({"code": "git_failed"}),
    );
}

/// The failure holds only the automatic pass: the person can try again at once.
#[test]
fn a_person_removes_a_folder_right_after_its_removal_failed() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("again");
    case.git_does("true", 0);
    case.remove_by_list(&folder).unwrap_err();
    case.git_as_always();
    case.goes(&folder);
}

/// Once the tracked files are back, the ignore rules that are there now decide, not the record.
#[test]
fn a_new_file_that_no_rule_ignores_any_more_keeps_a_recorded_build_folder() {
    let Some(case) = case() else {
        return;
    };
    let rules = case.f.repo.join(".git/info/exclude");
    write(&rules, "build/\n");
    let folder = case.done("rule-gone");
    write(&folder.path.join("build/out.js"), "made\n");
    case.git_does("rm tracked.txt", 255);
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.details["build_folders"], json!(["build"]));
    case.git_as_always();

    write(&rules, "");
    let draft = folder.path.join("build/draft.txt");
    write(&draft, "mine\n");
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_kept");
    assert_eq!(
        Value::Object(failure.details),
        with_reason(
            FolderReason::Uncommitted,
            json!({"modified": 0, "untracked": 2})
        )
    );
    assert_eq!(fs::read_to_string(&draft).unwrap(), "mine\n");

    fs::remove_file(&draft).unwrap();
    write(&rules, "build/\n");
    case.goes(&folder);
}

/// Nothing brings back the untracked `.gitignore` by which a build folder ignored itself, so the
/// list does not offer what the removal would refuse.
#[test]
fn a_build_folder_that_lost_its_own_ignore_file_is_not_offered() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("own-rules");
    // As `python -m venv` makes it.
    let venv = folder.path.join(".venv");
    write(&venv.join(".gitignore"), "*\n");
    write(&venv.join("pyvenv.cfg"), "home = /usr/bin\n");
    write(&venv.join("bin/tool"), "made\n");
    case.git_does("rm tracked.txt .venv/.gitignore", 255);
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.details["build_folders"], json!([".venv"]));
    case.git_as_always();

    let details = json!({"modified": 0, "untracked": 2});
    case.keeps_all(&folder, FolderReason::Uncommitted, details.clone());
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_kept");
    assert_eq!(
        Value::Object(failure.details),
        with_reason(FolderReason::Uncommitted, details)
    );
    assert!(venv.join("bin/tool").is_file());

    fs::remove_dir_all(&venv).unwrap();
    case.goes(&folder);
}

/// The finish put the file back, so its absence at the last check is not Git's work.
#[test]
fn a_tracked_file_deleted_after_the_finish_keeps_the_folder() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("deleted-again");
    builds(&folder);
    case.git_does("rm tracked.txt", 255);
    case.remove_by_list(&folder).unwrap_err();
    case.git_as_always();

    // Git would leave a mark if it were started.
    case.git_does("true", 0);
    let shown = case.shown(&folder);
    let publish = |event: SubscriptionData| {
        if matches!(&event, SubscriptionData::WorktreeUpdated { worktree }
            if worktree.state == State::Removing)
        {
            fs::remove_file(folder.path.join("tracked.txt")).unwrap();
        }
    };
    let mut context = case.context();
    context.publish = &publish;
    let failure = case.remove_shown(&context, &folder, shown).unwrap_err();
    assert_eq!(failure.code, "worktree_kept", "{failure:?}");
    assert!(failure.admitted);
    assert_eq!(
        Value::Object(failure.details),
        with_reason(
            FolderReason::Uncommitted,
            json!({"modified": 1, "untracked": 0})
        )
    );
    assert!(!case.started().exists(), "Git was started");
    assert!(folder.path.join("dist/index.js").is_file());
    let row = case.row(&folder).unwrap();
    assert_eq!(row.failure.unwrap().details["finding"], "partly_removed");
    case.git_as_always();
    case.goes(&folder);
}

/// What Git's exit proves where the system itself cannot say that a process tree ended (4.4.8): the
/// named codes do, and no other. Each command of a removal is asked, and the one of a creation.
#[test]
fn only_the_named_exits_say_that_git_ended() {
    let Some(case) = case() else {
        return;
    };
    let commands: [(&[&str], &[u8], &[u8]); 6] = [
        (&["worktree", "repair"], &[0, 1], &[2, 128, 255]),
        (&["worktree", "remove"], &[0, 255], &[1, 128]),
        (&["worktree", "add"], &[0, 255], &[1, 128]),
        (&["checkout-index"], &[0], &[1, 128]),
        (&["update-ref"], &[0], &[1, 128]),
        (&["config"], &[0], &[1, 128]),
    ];
    for (command, named, others) in commands {
        let args: Vec<std::ffi::OsString> = command.iter().map(Into::into).collect();
        for exit in named.iter().chain(others) {
            case.git_instead(&command.join(" "), &format!("exit {exit}"));
            let tag = format!("git:exit:{exit}");
            let done = case.f.runner.mutate(&case.f.repo, &args, tag, |_| Ok(()));
            let code = done.result.unwrap().exit_code();
            assert_eq!(code, Some(i64::from(*exit)), "{command:?}");
            let system_proves = case.f.runner.unit_kind().unwrap() != UnitKind::Session;
            assert_eq!(
                done.possible,
                !system_proves && !named.contains(exit),
                "{command:?} {exit}"
            );
        }
    }
}

/// Git could not delete one of the files and says so. That needs no restart of the computer.
#[test]
fn a_deletion_that_git_reports_as_failed_is_settled_at_once() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("not-deleted");
    builds(&folder);
    case.git_does("rm tracked.txt .git", 255);
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert_eq!(failure.code, "git_failed");
    assert_eq!(failure.details["exit_code"], 255);
    assert_eq!(failure.details["finding"], "partly_removed");
    assert_eq!(failure.details.get("survivors"), None);
    case.git_as_always();
    case.goes(&folder);
}

/// The commands of a finish, each with an exit that does not say that Git ended.
const FINISH: [(&str, u8); 2] = [("worktree repair", 128), ("checkout-index", 1)];

/// A folder whose finish stopped at this command, which was reached once and may still run. None
/// where the system proves that it ended.
fn finish_that_may_run(case: &Case, (command, exit): (&str, u8)) -> Option<Folder> {
    let folder = case.done("waits");
    builds(&folder);
    case.git_does("rm tracked.txt package.json .git", 0);
    case.remove_by_list(&folder).unwrap_err();
    case.git_as_always();
    let reached = case.started();
    case.git_instead(
        command,
        &format!("echo reached >> '{}'; exit {exit}", reached.display()),
    );
    let failure = case.remove_by_list(&folder).unwrap_err();
    assert!(!failure.admitted, "{command}");
    assert_eq!(fs::read_to_string(&reached).unwrap(), "reached\n");
    case.git_as_always();
    case.end_stays_open().then(|| {
        assert_eq!(failure.code, "git_failed", "{command}");
        assert_eq!(failure.details["survivors"], "possible", "{command}");
        folder
    })
}

/// No removal starts the finish again beside the first one, and the row keeps what it needs.
#[track_caller]
fn no_second_finish(case: &Case, folder: &Folder) {
    let shown = case.shown(folder);
    let [by_list, from_row] = case.waits(folder, shown);
    assert_eq!(by_list.code, "worktree_kept");
    assert_eq!(by_list.details["reason"], "may_be_in_use");
    assert_eq!(from_row.code, "worktree_has_survivors");
    let op_ids = from_row.details["op_ids"].as_array().unwrap();
    assert_eq!(op_ids.len(), 1);
    let id = Uuid::parse_str(op_ids[0].as_str().unwrap()).unwrap();
    let finish = record(&case.store, id);
    assert_eq!(finish.request.op, "worktree.mend");
    assert!(crate::ipc::operation_view(finish).is_none(), "a client");
    let failure = case.row(folder).unwrap().failure.unwrap();
    assert_eq!(failure.details["finding"], "partly_removed");
    assert_eq!(
        failure.details["build_folders"],
        json!(["dist", "node_modules", "target"])
    );
}

#[test]
fn a_finish_that_may_still_run_is_not_started_again_at_once() {
    for command in FINISH {
        let Some(case) = case() else {
            return;
        };
        let Some(folder) = finish_that_may_run(&case, command) else {
            return;
        };
        no_second_finish(&case, &folder);
        case.refresh();
        no_second_finish(&case, &folder);
    }
}

/// Only a restart of the computer proves that the command ended, also when the core itself ended
/// before it could record how the command did.
#[test]
fn a_finish_that_may_still_run_waits_across_a_restart_of_the_core() {
    for command in FINISH {
        for core_ended_first in [false, true] {
            let Some(case) = case() else {
                return;
            };
            let Some(folder) = finish_that_may_run(&case, command) else {
                return;
            };
            if core_ended_first {
                case.sql(
                    "UPDATE operations SET state = 'running', survivors = 'none', error = NULL,
                     finished_at = NULL WHERE op = 'worktree.mend'",
                    [],
                );
            }
            case.core_starts(false);
            no_second_finish(&case, &folder);

            case.core_starts(true);
            case.goes(&folder);
        }
    }
}

#[test]
fn the_missing_files_are_split_over_command_lines() {
    let batches = |names: Vec<String>| -> Vec<Vec<String>> {
        let names = names.into_iter().map(Into::into).collect();
        let text = |name: std::ffi::OsString| name.into_string().unwrap();
        crate::git::cleanup::batches(names)
            .into_iter()
            .map(|batch| batch.into_iter().map(text).collect())
            .collect()
    };
    assert!(batches(Vec::new()).is_empty());
    let names: Vec<_> = (0..1000).map(|at| format!("folder/file-{at:04}")).collect();
    let split = batches(names.clone());
    assert_eq!(split.len(), 2);
    assert_eq!(split.concat(), names);
    // One that fills a command line alone is still asked for.
    let long = "n".repeat(20_000);
    let split = batches(vec!["first".into(), long.clone(), "last".into()]);
    assert_eq!(
        split,
        [
            vec!["first".to_owned()],
            vec![long],
            vec!["last".to_owned()]
        ]
    );
}

#[test]
fn the_freed_space_leaves_out_links_and_files_that_have_another_name() {
    const MIB: usize = 1024 * 1024;
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("measured");
    let store = case.f.projects.as_path().join("store");
    fs::create_dir(&store).unwrap();
    let bytes: Vec<u8> = (0..MIB).map(|at| (at * at % 251) as u8).collect();
    let packages = folder.path.join("node_modules/tool");
    fs::create_dir_all(&packages).unwrap();
    fs::write(packages.join("own"), &bytes).unwrap();
    fs::write(store.join("shared"), bytes.repeat(4)).unwrap();
    fs::hard_link(store.join("shared"), packages.join("shared")).unwrap();
    case.f.symlink(&store, &packages.join("linked"));
    case.goes(&folder);

    let freed = case.log(None, None).entries[0].freed_bytes.unwrap();
    assert!(
        (MIB as u64..2 * MIB as u64).contains(&freed),
        "{freed} bytes"
    );
    assert!(store.join("shared").is_file());
}

#[test]
fn the_history_names_who_removed_what_and_how_it_ended() {
    let Some(case) = case() else {
        return;
    };
    let keeper = case.done("keeper");
    let role = case.role(&keeper);
    let remove = |task: &str, principal: fn(&mut Principal, &str)| {
        let folder = case.folder(task);
        let closed = case.task(&folder, Some(1));
        let mut request = request("worktree.remove");
        principal(&mut request.principal, &role);
        let removed = remove_worktree(&case.context(), &request, remove_args(&folder.id));
        (request.op_id.to_string(), folder, closed, removed)
    };
    let (_, first, closed, removed) = remove("by-owner", |_, _| ());
    removed.unwrap();
    remove("by-phone", |by, _| by.kind = PrincipalKind::Phone)
        .3
        .unwrap();
    remove("by-role", |by, role| {
        by.kind = PrincipalKind::Role;
        by.role_id = Some(role.into());
    })
    .3
    .unwrap();
    remove("by-cli", |by, _| {
        by.kind = PrincipalKind::Cli;
        by.session = Some("terminal".into());
    })
    .3
    .unwrap();
    // Somebody writes into the folder while Git deletes it.
    case.git_does(
        &format!(
            "cd /\n  '{}' -C '{}' worktree remove \"$folder\"\n  mkdir \"$folder\"",
            case.f.git.display(),
            case.f.repo.display(),
        ),
        0,
    );
    let (_, left, _, removed) = remove("left-over", |_, _| ());
    let left = left.path.to_str().unwrap().to_owned();
    assert_eq!(removed.unwrap_err().details["leftover_path"], left);
    case.git_as_always();

    let log = case.log(None, None);
    assert_eq!(log.next, None);
    let shown: Vec<_> = log
        .entries
        .iter()
        .map(|entry| (entry.branch.as_deref().unwrap(), &entry.by, entry.outcome))
        .collect();
    let owner = RemovedBy::Owner;
    assert_eq!(
        shown,
        [
            ("left-over", &owner, RemovalOutcome::Leftover),
            (
                "by-cli",
                &RemovedBy::Cli {
                    session: Some("terminal".into())
                },
                RemovalOutcome::Removed
            ),
            (
                "by-role",
                &RemovedBy::Role {
                    key: Some(role.clone())
                },
                RemovalOutcome::Removed
            ),
            ("by-phone", &RemovedBy::Phone, RemovalOutcome::Removed),
            ("by-owner", &owner, RemovalOutcome::Removed),
        ]
    );
    assert_eq!(log.entries[0].leftover_path.as_deref(), Some(left.as_str()));
    assert_eq!(log.entries[0].freed_bytes, None);
    let oldest = log.entries.last().unwrap();
    assert_eq!(oldest.path, first.path.to_str().unwrap());
    assert_eq!(oldest.task_ids, [closed]);
    assert!(oldest.freed_bytes.is_some());

    // In pages, each entry once.
    let mut paged = Vec::new();
    let mut before = None;
    loop {
        let page = case.log(before, Some(2));
        assert!(page.entries.len() <= 2);
        paged.extend(page.entries);
        before = page.next;
        if before.is_none() {
            break;
        }
    }
    assert_eq!(paged, log.entries);

    // A receipt of an earlier version says less, and one that is too old says nothing.
    case.sql(
        "UPDATE operations SET plan = json_remove(plan, '$.record') WHERE op_id = ?1",
        [&oldest.op_id],
    );
    let before = log.entries[3].op_id.clone();
    let old = case.log(Some(before.clone()), None).entries.remove(0);
    assert_eq!(old.by, owner);
    assert!(old.task_ids.is_empty());
    assert_eq!(old.freed_bytes, None);
    case.sql(
        "UPDATE operations SET finished_at = ?2 WHERE op_id = ?1",
        params![oldest.op_id, now() - 31 * 24 * 60 * 60 * 1000],
    );
    assert!(case.log(Some(before), None).entries.is_empty());
}

/// Which links are still there each time that a program is about to start.
#[derive(Default)]
struct LinksAtStart {
    links: Mutex<Vec<PathBuf>>,
    seen: Mutex<Vec<(String, Vec<bool>)>>,
}

impl TraceSink for LinksAtStart {
    fn event(&self, event: &TraceEvent) {
        if event.stage == Stage::SpawnBegin {
            let links = self.links.lock().unwrap();
            let there = links.iter().map(|link| fs::symlink_metadata(link).is_ok());
            let seen = (event.tag.clone(), there.collect());
            self.seen.lock().unwrap().push(seen);
        }
    }
}

/// The shared fixture is for Unix. This one has what a removal needs of it.
fn on_windows(starts: Arc<LinksAtStart>) -> Case {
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
    write(
        &config,
        "[user]\nname = ADE Git tests\nemail = ade-test@example.invalid\n",
    );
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
        trace_sinks: vec![starts],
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
    write(&f.repo.join(".gitignore"), "node_modules\nshared\n");
    f.git(&f.repo, &["init", "--initial-branch=main"]);
    f.git(&f.repo, &["add", "--all"]);
    f.git(&f.repo, &["commit", "-m", "files"]);
    f.use_git(f.git.clone());
    let (guard, store, project) = f.store();
    Case {
        store,
        project,
        _guard: guard,
        f,
    }
}

/// Windows alone has junctions. The removal is the real one, with a junction that a package manager
/// adds after the folder was measured.
#[test]
fn a_junction_goes_before_git_and_what_it_leads_to_stays() {
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let starts = Arc::new(LinksAtStart::default());
    let case = on_windows(starts.clone());
    let folder = case.folder("task");
    let targets = case.f.root.path().join("targets");
    let links: Vec<_> = ["node_modules/tool", "shared", "node_modules/late"]
        .iter()
        .map(|link| folder.path.join(link))
        .collect();
    starts.links.lock().unwrap().clone_from(&links);
    let junction = |at: usize| {
        let target = targets.join(at.to_string());
        write(&target.join("deep/file"), "somebody's\n");
        fs::create_dir_all(links[at].parent().unwrap()).unwrap();
        let made = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .args([&links[at], &target].map(|path| {
                // It reads a forward slash as the start of an option.
                path.to_str().unwrap().replace('/', "\\")
            }))
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J {}", links[at].display());
    };
    junction(0);
    junction(1);
    write(&folder.path.join("node_modules/own/file"), "made\n");

    let remove = |request: &OperationRequest, digest: Option<String>| {
        // The core measures the folder and then says that it removes it. The last check follows.
        let added = AtomicBool::new(false);
        let publish = |event: SubscriptionData| {
            if matches!(&event, SubscriptionData::OperationUpdated { operation }
                if operation.phase.as_deref() == Some("removing_tree"))
                && !added.swap(true, Ordering::Relaxed)
            {
                junction(2);
            }
        };
        let mut context = case.context();
        context.publish = &publish;
        let mut args = remove_args(&folder.id);
        args.ignored_digest = digest;
        let removed = remove_worktree(&context, request, args);
        assert!(added.into_inner());
        removed
    };
    let refused = remove(&request("worktree.remove"), None).unwrap_err();
    assert_eq!(refused.code, "worktree_has_ignored", "{refused:?}");
    for link in &links {
        assert!(fs::symlink_metadata(link).is_ok(), "{}", link.display());
    }
    fs::remove_dir(&links[2]).unwrap();

    let request = request("worktree.remove");
    let digest = refused.details["digest"].as_str().map(str::to_owned);
    remove(&request, digest).unwrap();
    assert!(!folder.path.exists());
    let first = format!("git:{}:1", request.op_id);
    let seen = starts.seen.lock().unwrap();
    let seen: Vec<_> = seen.iter().filter(|(tag, _)| *tag == first).collect();
    assert_eq!(seen, [&(first.clone(), vec![false; links.len()])]);
    for at in 0..links.len() {
        let file = targets.join(at.to_string()).join("deep/file");
        assert_eq!(fs::read_to_string(file).unwrap(), "somebody's\n");
    }
}
