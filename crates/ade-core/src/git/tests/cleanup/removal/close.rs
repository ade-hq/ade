//! The record made at the close of a task, and rows 20, 22 and 23 of the table (core-ipc.md 4.4.9).

use super::*;
use crate::store::DAY;

impl Case {
    /// The folder's task closes, and the core writes its record at the same moment.
    pub(super) fn closes(&self, folder: &Folder, at: i64) -> String {
        let task = self.task(folder, Some(at));
        record_close(&self.context(), &folder.id).unwrap();
        self.recorded_at(folder, at);
        task
    }

    pub(super) fn recorded_at(&self, folder: &Folder, at: i64) {
        self.sql(
            "UPDATE worktrees SET finished = json_set(finished, '$.at', ?2) WHERE id = ?1",
            params![folder.id, at],
        );
    }

    pub(super) fn close_record(&self, folder: &Folder) -> Value {
        let text: Option<String> = self
            .db()
            .query_row(
                "SELECT finished FROM worktrees WHERE id = ?1",
                [&folder.id],
                |row| row.get(0),
            )
            .unwrap();
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }
}

#[test]
fn the_record_has_the_folder_as_it_is_or_the_head_that_was_merged() {
    let Some(case) = Case::new() else {
        return;
    };
    let folder = case.folder("as-it-is");
    let head = case.commit(&folder.path, "work\n");
    let task = case.task(&folder, Some(7));
    assert_eq!(case.close_record(&folder), Value::Null);
    let before = now();
    record_close(&case.context(), &folder.id).unwrap();
    let record = case.close_record(&folder);
    let at = record["at"].as_i64().unwrap();
    assert!((before..=now()).contains(&at), "{record}");
    assert_eq!(
        record,
        json!({"task_id": task, "branch": "as-it-is", "head": head, "at": at})
    );

    // Somebody committed between the merge and the close.
    let folder = case.folder("merged");
    let merged = case.commit(&folder.path, "merged\n");
    let task = case.task(&folder, Some(7));
    case.squashed(&task, &merged, &case.head(&case.f.repo), 5);
    let after = case.commit(&folder.path, "one more\n");
    assert_ne!(after, merged);
    record_close(&case.context(), &folder.id).unwrap();
    assert_eq!(case.close_record(&folder)["head"], json!(merged));

    // Set back since the close, the clock would end the waiting time too early.
    let folder = case.folder("clock");
    let close = now() + DAY;
    case.task(&folder, Some(close));
    record_close(&case.context(), &folder.id).unwrap();
    assert_eq!(case.close_record(&folder)["at"], json!(close));

    // A folder without a closed task and the project itself have none.
    let open = case.folder("open");
    case.task(&open, None);
    let main = Folder {
        id: case.refresh().worktrees.remove(0).id,
        path: case.f.repo.clone(),
    };
    case.task(&main, Some(7));
    for folder in [open, main] {
        record_close(&case.context(), &folder.id).unwrap();
        assert_eq!(case.close_record(&folder), Value::Null);
    }
}

#[test]
fn only_a_later_close_replaces_the_record() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.folder("twice");
    let first = case.closes(&folder, now() - 9 * DAY);
    let record = case.close_record(&folder);
    record_close(&case.context(), &folder.id).unwrap();
    assert_eq!(case.close_record(&folder), record);
    case.free(&folder);

    let second = case.task(&folder, Some(now() - 8 * DAY));
    // Until its own record is written, that of the first close says nothing.
    case.free(&folder);
    record_close(&case.context(), &folder.id).unwrap();
    let record = case.close_record(&folder);
    assert_eq!(record["task_id"], json!(second));
    assert_ne!(first, second);

    // The same task, reopened and closed again.
    let again = record["at"].as_i64().unwrap() + 1;
    case.sql(
        "UPDATE tasks SET opened_at = ?2, closed_at = ?2 WHERE id = ?1",
        params![second, again],
    );
    record_close(&case.context(), &folder.id).unwrap();
    assert!(case.close_record(&folder)["at"].as_i64().unwrap() >= again);
}

/// Row 23. It holds nobody but the pass: the person removes the folder at once.
#[test]
fn a_folder_waits_three_days_after_the_close_of_its_task() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.folder("waits");
    let closed = now() - 3 * DAY + 60_000;
    case.closes(&folder, closed);
    case.keeps(
        &folder,
        FolderReason::Waiting,
        FolderHold::Automatic,
        json!({"until": timestamp(closed + 3 * DAY), "closed_at": timestamp(closed)}),
    );
    // Both move, for a record from before the close would say nothing.
    let over = now() - 3 * DAY;
    case.sql(
        "UPDATE tasks SET closed_at = ?2 WHERE worktree_id = ?1",
        params![folder.id, over],
    );
    case.recorded_at(&folder, over);
    case.free(&folder);

    // A folder from before the update waits from its record, and the list still names the close.
    let old = case.folder("old");
    case.closes(&old, 1);
    let written = now();
    case.recorded_at(&old, written);
    case.keeps(
        &old,
        FolderReason::Waiting,
        FolderHold::Automatic,
        json!({"until": timestamp(written + 3 * DAY), "closed_at": timestamp(1)}),
    );
    case.goes(&old);

    // A removal that was cut off had been decided already.
    let cut_off = case.folder("cut-off");
    case.closes(&cut_off, now());
    case.cut_off(&cut_off, &[]);
    fs::remove_file(cut_off.path.join("tracked.txt")).unwrap();
    let judged = case.judged(&cut_off.id);
    assert!(judged.partly_removed);
    assert_eq!(judged.reason, None, "{judged:?}");
}

/// Row 20 by the record: the commits are elsewhere too, yet somebody went on in the folder.
#[test]
fn work_after_the_close_keeps_a_folder_whose_commits_are_safe() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let long_ago = now() - 9 * DAY;
    let changed = |folder: &Folder, task: &str, branch: &str, head: &str| {
        case.keeps(
            folder,
            FolderReason::ChangedSinceClose,
            FolderHold::Automatic,
            json!({"recorded": {"task_id": task, "branch": branch, "head": head}}),
        );
    };

    let switched = case.folder("switched");
    let head = case.head(&switched.path);
    let task = case.closes(&switched, long_ago);
    case.free(&switched);
    case.f.git(&switched.path, &["switch", "-c", "next"]);
    case.refresh();
    changed(&switched, &task, "switched", &head);
    case.f.git(&switched.path, &["switch", "switched"]);
    case.refresh();
    case.free(&switched);
    case.f.git(&switched.path, &["switch", "--detach"]);
    case.refresh();
    changed(&switched, &task, "switched", &head);
    case.goes(&switched);

    let committed = case.folder("committed");
    let head = case.head(&committed.path);
    let task = case.closes(&committed, long_ago);
    case.commit(&committed.path, "after the close\n");
    case.push(&committed, "committed");
    changed(&committed, &task, "committed", &head);
}

/// Row 22, and the order of the three rows.
#[test]
fn a_failed_removal_keeps_the_folder_from_the_pass_for_a_day() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.done("fails");
    case.git_does("true", 0);
    assert_eq!(case.remove_by_list(&folder).unwrap_err().code, "git_failed");
    case.git_as_always();
    let failed = || {
        case.keeps(
            &folder,
            FolderReason::RemovalFailed,
            FolderHold::Automatic,
            json!({"code": "git_failed"}),
        );
    };
    failed();
    record_close(&case.context(), &folder.id).unwrap();
    failed();
    case.f.git(&folder.path, &["switch", "-c", "next"]);
    case.refresh();
    let judged = case.judged(&folder.id);
    assert_eq!(judged.reason, Some(FolderReason::ChangedSinceClose));
    case.f.git(&folder.path, &["switch", "fails"]);
    case.refresh();

    let ends = |ago: i64| {
        case.sql(
            "UPDATE operations SET finished_at = ?2 WHERE target_id = ?1 AND state = 'failed'",
            params![folder.id, now() - ago],
        );
    };
    ends(DAY - 60_000);
    failed();
    ends(DAY);
    let judged = case.judged(&folder.id);
    assert_eq!(judged.reason, Some(FolderReason::Waiting));
    case.recorded_at(&folder, now() - 3 * DAY);
    case.free(&folder);

    // What a last check refused deleted nothing, so it is no failed removal.
    ends(0);
    for code in ["worktree_kept", "worktree_dirty", "worktree_has_ignored"] {
        case.sql(
            "UPDATE operations SET error = json_set(error, '$.code', ?2)
             WHERE target_id = ?1 AND state = 'failed'",
            params![folder.id, code],
        );
        case.free(&folder);
    }
}
