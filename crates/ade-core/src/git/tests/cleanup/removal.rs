//! Removals by the list, their history and the finish of one that was cut off (core-ipc.md 4.4.9).

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::store::WorktreeRecord;
use crate::wire::worktrees::{
    CleanupLogArgs, CleanupLogResult, ListedFolder, RemovalOutcome, RemovedBy,
};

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
        let wrapper = self.f.root.path().join("git-wrapper");
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in\n*' {of} '*)\n  {script};;\nesac\nexec '{git}' \"$@\"\n",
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

    fn git_as_always(&self) {
        self.f.use_git(self.f.git.clone());
        let _ = fs::remove_file(self.started());
    }

    /// There once Git was told to remove a folder.
    fn started(&self) -> PathBuf {
        self.f.root.path().join("git-started")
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
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("finished");
    builds(&folder);
    let removed = case.goes(&folder);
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
            let Some(case) = case() else {
                return;
            };
            let folder = case.done("cut-off");
            builds(&folder);
            let shown = case.shown(&folder);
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
                case.git_as_always();
                if end == End::Computer {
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
            // Git calls the folder without its `.git` file prunable. The row stays all the same.
            case.refresh();
            assert_eq!(case.row(&folder).unwrap().failure, row.failure, "{name}");
            let judged = case.judged(&folder.id);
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
    let Some(case) = case() else {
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
    case.free(&folder);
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
/// named codes do, and no other. Each command of a removal is asked.
#[test]
fn only_the_named_exits_say_that_git_ended() {
    let Some(case) = case() else {
        return;
    };
    let commands: [(&[&str], &[u8], &[u8]); 5] = [
        (&["worktree", "repair"], &[0, 1], &[2, 128, 255]),
        (&["worktree", "remove"], &[0, 255], &[1, 128]),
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

/// The finish stops at a Git command that may still run, and the next one starts again.
#[test]
fn a_finish_waits_while_git_may_still_change_the_folder() {
    let Some(case) = case() else {
        return;
    };
    let folder = case.done("waits");
    builds(&folder);
    case.git_does("rm tracked.txt package.json .git", 0);
    case.remove_by_list(&folder).unwrap_err();
    case.git_as_always();
    for (command, exit) in [("worktree repair", 128), ("checkout-index", 1)] {
        case.git_instead(command, &format!("exit {exit}"));
        let failure = case.remove_by_list(&folder).unwrap_err();
        // Another system proves that Git ended, and then a later check stops the removal.
        if case.f.runner.unit_kind().unwrap() == UnitKind::Session {
            assert_eq!(failure.code, "git_failed", "{command}");
            assert!(!failure.admitted, "{command}");
        }
        assert!(folder.path.join("target/debug/app").is_file(), "{command}");
        let row = case.row(&folder).unwrap();
        assert_eq!(row.failure.unwrap().details["finding"], "partly_removed");
    }
    case.git_as_always();
    case.goes(&folder);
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

/// Package managers link packages with junctions on Windows, and people link folders of their own
/// the same way. Git for Windows before 2.54 deletes what a junction leads to.
#[test]
fn a_junction_goes_before_git_and_what_it_leads_to_stays() {
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let git = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .args(["-c", "user.name=ADE Git tests"])
            .args(["-c", "user.email=ade-test@example.invalid"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("no.gitconfig"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let (repo, folder) = (root.join("demo"), root.join("task"));
    write(&repo.join(".gitignore"), "node_modules\nshared\n");
    write(&root.join("no.gitconfig"), "");
    git(&repo, &["init", "--initial-branch=main"]);
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "-m", "files"]);
    git(&repo, &["worktree", "add", folder.to_str().unwrap()]);

    let links = ["node_modules/tool", "shared"];
    for (at, link) in links.iter().enumerate() {
        let target = root.join(format!("target-{at}"));
        write(&target.join("deep/file"), "somebody's\n");
        let link = folder.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let made = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .args([&link, &target])
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J {}", link.display());
    }
    write(&folder.join("node_modules/own/file"), "made\n");

    let contents = crate::git::cleanup::contents(&folder);
    contents.unlink_junctions().unwrap();
    for link in links {
        assert!(fs::symlink_metadata(folder.join(link)).is_err(), "{link}");
    }
    assert!(folder.join("node_modules/own/file").is_file());
    git(&repo, &["worktree", "remove", folder.to_str().unwrap()]);
    assert!(!folder.exists());
    for at in 0..links.len() {
        let target = root.join(format!("target-{at}"));
        assert_eq!(
            fs::read_to_string(target.join("deep/file")).unwrap(),
            "somebody's\n"
        );
    }
}
