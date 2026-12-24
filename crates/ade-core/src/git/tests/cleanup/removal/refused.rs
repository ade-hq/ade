//! Creations that Git refused, where the system cannot say that a process tree ended (core-ipc.md
//! 4.4.5 and 4.4.8).

use super::*;
use crate::wire::worktrees::{CreateResult, KeepReason};

impl Case {
    fn create(&self, task: &str, branch: &str) -> Result<CreateResult, Error> {
        let mut args = create_args(&self.project, task);
        args.branch.name = branch.into();
        create_worktree(&self.context(), &request("worktree.create"), args)
    }

    /// The row of a creation that ended with this in place of `git worktree add`, and that may still
    /// run. None where the system proves that it ended.
    fn refused(&self, task: &str, script: &str) -> Option<Folder> {
        self.git_instead("worktree add", script);
        let failure = self.create(task, task).unwrap_err();
        self.git_as_always();
        assert_eq!(failure.code, "git_failed");
        assert_eq!(failure.details["exit_code"], 128);
        self.end_stays_open()
            .then(|| self.row_of(task, &failure.details))
    }

    fn row_of(&self, task: &str, details: &JsonObject) -> Folder {
        assert_eq!(details["phase"], "adding");
        assert_eq!(details["survivors"], "possible");
        let rows = self.store.lock().unwrap().worktrees(&self.project.id);
        let row = rows
            .unwrap()
            .into_iter()
            .find(|row| row.task.as_deref() == Some(task));
        let folder = Folder {
            id: row.unwrap().id,
            path: self.f.target(task),
        };
        self.still_failed(&folder);
        folder
    }

    #[track_caller]
    fn still_failed(&self, folder: &Folder) {
        assert_eq!(self.row(folder).unwrap().state, State::Failed);
        let holders = project_holders(&self.context(), &self.project.id).unwrap();
        assert!(matches!(
            holders[&folder.id][..],
            [Holder::PossibleGitSurvivors { .. }]
        ));
    }

    /// The row is gone, and so is what would have held up every later look at the project.
    #[track_caller]
    fn let_go(&self, folder: &Folder) {
        assert!(self.row(folder).is_none());
        let store = self.store.lock().unwrap();
        assert!(store.operations_for_recovery().unwrap().is_empty());
        drop(store);
        assert_eq!(self.refresh().worktrees.len(), 1);
    }

    /// What a version stored that did not know this exit of `git worktree add`.
    fn refused_by_an_earlier_version(&self) {
        self.sql(
            "UPDATE operations SET error = json_set(error, '$.details.exit_code', 255)
             WHERE survivors = 'possible'",
            [],
        );
    }
}

/// `release` cannot be a branch beside `release/1.0`. Git says so and made nothing.
#[test]
fn a_branch_name_that_git_refuses_leaves_no_row() {
    let Some(case) = case() else {
        return;
    };
    case.f.git(&case.f.repo, &["branch", "release/1.0"]);
    let failure = case.create("release", "release").unwrap_err();
    assert_eq!(failure.code, "git_failed");
    assert_eq!(failure.details["exit_code"], 255);
    assert_eq!(failure.details.get("survivors"), None);
    assert_eq!(case.refresh().worktrees.len(), 1);
    let made = case.create("release", "release-work").unwrap().worktree;
    assert_eq!(made.state, State::Ready);
}

#[test]
fn a_refused_creation_of_an_earlier_version_goes_when_the_core_starts() {
    let Some(case) = case() else {
        return;
    };
    let Some(folder) = case.refused("early", "exit 128") else {
        return;
    };
    case.core_starts(false);
    case.still_failed(&folder);
    case.refused_by_an_earlier_version();
    case.core_starts(false);
    case.let_go(&folder);
    case.create("early", "early").unwrap();
}

#[test]
fn a_refused_creation_of_an_earlier_version_stays_beside_a_folder() {
    let Some(case) = case() else {
        return;
    };
    let Some(folder) = case.refused("early", "exit 128") else {
        return;
    };
    case.refused_by_an_earlier_version();
    let file = folder.path.join("notes.txt");
    write(&file, "mine\n");
    case.core_starts(false);
    case.still_failed(&folder);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
}

/// The repository names a filter program that is not installed, as `git-lfs` often is not. The
/// checkout dies, and Git takes the folder and its record away itself.
#[test]
fn a_creation_without_its_filter_program_can_be_deleted() {
    let Some(case) = Case::with_files(&[
        ("tracked.txt", "one\n"),
        (".gitattributes", "tracked.txt filter=absent\n"),
    ]) else {
        return;
    };
    let filter = |key: &str, value: &str| {
        let key = format!("filter.absent.{key}");
        case.f.git(&case.f.repo, &["config", &key, value]);
    };
    filter("required", "true");
    filter("clean", "cat");
    filter("smudge", "ade-no-such-filter");
    let failure = case.create("pictures", "pictures").unwrap_err();
    assert_eq!(failure.code, "git_failed");
    assert_eq!(failure.details["exit_code"], 128, "{failure:?}");
    assert!(!case.f.target("pictures").exists());
    if !case.end_stays_open() {
        return;
    }
    let folder = case.row_of("pictures", &failure.details);
    case.core_starts(false);
    case.still_failed(&folder);
    let taken = case.create("pictures", "other").unwrap_err();
    assert_eq!(taken.code, "worktree_path_taken");

    let request = request("worktree.remove");
    let delete = || {
        let mut args = remove_args(&folder.id);
        args.delete_branch = Some(true);
        remove_worktree(&case.context(), &request, args)
    };
    let removed = delete().unwrap();
    assert_eq!(removed.evidence.kind, EvidenceKind::Unborn);
    assert_eq!(removed.branch.outcome, BranchDisposition::Kept);
    assert_eq!(removed.branch.reason, Some(KeepReason::NotTried));
    assert!(case.branch("pictures").is_some());
    case.let_go(&folder);
    // The same request again gets the same answer.
    assert_eq!(delete().unwrap(), removed);
    // No folder went, so the history has nothing to say.
    assert!(case.log(None, None).entries.is_empty());

    filter("smudge", "cat");
    case.create("pictures", "other").unwrap();
}

#[test]
fn a_folder_at_the_path_of_a_refused_creation_keeps_the_row() {
    let Some(case) = case() else {
        return;
    };
    let Some(folder) = case.refused("mine", "exit 128") else {
        return;
    };
    let file = folder.path.join("notes.txt");
    write(&file, "mine\n");
    let failure = case.remove(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_identity_mismatch");
    assert!(!failure.admitted);
    case.still_failed(&folder);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
}

/// Git made the worktree, and then its disk went away. Nothing is at the path, but Git lists it.
#[test]
fn a_failed_creation_on_a_disk_that_is_away_stays() {
    let Some(case) = case() else {
        return;
    };
    let git = case.f.git.display();
    let Some(folder) = case.refused("away", &format!("'{git}' \"$@\"\n  exit 128")) else {
        return;
    };
    let before = files(&folder);
    let elsewhere = case.f.projects.as_path().join("elsewhere");
    fs::rename(&folder.path, &elsewhere).unwrap();
    let failure = case.remove(&folder).unwrap_err();
    assert_eq!(failure.code, "worktree_identity_mismatch");
    case.refused_by_an_earlier_version();
    case.core_starts(false);
    case.still_failed(&folder);
    fs::rename(&elsewhere, &folder.path).unwrap();
    assert_eq!(files(&folder), before);
}

/// The core stops right after it recorded that Git starts, or a signal ends Git. Neither says that
/// no Git is left that makes the folder later.
#[test]
fn a_creation_whose_exit_the_core_did_not_see_keeps_the_row() {
    let Some(case) = case() else {
        return;
    };
    if !case.end_stays_open() {
        return;
    }
    let publish = |event: SubscriptionData| {
        if let SubscriptionData::OperationUpdated { operation } = event {
            assert_ne!(operation.phase.as_deref(), Some("adding"), "the core ends");
        }
    };
    let mut context = case.context();
    context.publish = &publish;
    let args = create_args(&case.project, "stopped");
    let creation =
        AssertUnwindSafe(|| create_worktree(&context, &request("worktree.create"), args));
    assert!(catch_unwind(creation).is_err());
    case.core_starts(false);

    case.git_instead("worktree add", "kill -KILL $$");
    let killed = case.create("killed", "killed").unwrap_err();
    case.git_as_always();
    assert_eq!(killed.details["exit_code"], 137);

    for (task, code) in [("stopped", "interrupted"), ("killed", "git_failed")] {
        let rows = case.store.lock().unwrap().worktrees(&case.project.id);
        let mut rows = rows.unwrap().into_iter();
        let row = rows.find(|row| row.task.as_deref() == Some(task)).unwrap();
        let failure = row.failure.unwrap();
        assert_eq!(failure.code, code);
        let folder = case.row_of(task, &failure.details);
        assert!(!folder.path.exists());
        let refusal = case.remove(&folder).unwrap_err();
        assert_eq!(refusal.code, "worktree_identity_mismatch", "{task}");
        assert!(!refusal.admitted);
        case.still_failed(&folder);
    }
}
