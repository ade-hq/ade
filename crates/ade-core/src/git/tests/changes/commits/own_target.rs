//! A folder is compared with the branch that its task is merged into (strictness.md 4).

use serde_json::json;

use super::*;

#[test]
fn the_latest_open_task_of_a_folder_names_the_target() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let left = case.head(&main);
    case.git(&main, &["switch", "--create", "try"]);
    let tried = case.commit_file(&main, "try.txt", "one\n");
    case.git(&main, &["switch", "main"]);
    let policy = serde_json::from_value(json!({
        "prefix":"DEMO","target":{"branch":"main","remote":null},"independence":"role",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    }))
    .unwrap();
    let mut store = case.store.lock().unwrap();
    store.put_task_policy(&case.project.id, &policy).unwrap();
    drop(store);
    let folder = case.folder("fix", "try");
    case.made_by_hand(&folder);
    case.commit_file(&folder, "fix.txt", "one\n");

    let earlier = case.task(&folder, None);
    let files = ["fix.txt", "try.txt"];
    let read = case.shows(&folder, Some(&left), BRANCH, 2, &files);
    assert_eq!(read.target, "main");

    let merged_into = |task: &str, branch: &str, at: i64| {
        case.sql(
            "UPDATE tasks SET target = ?2, updated_at = ?3 WHERE id = ?1",
            params![task, json!({"branch":branch,"remote":null}).to_string(), at],
        );
    };
    merged_into(&earlier, "try", 2);
    let read = case.shows(&folder, Some(&tried), BRANCH, 1, &["fix.txt"]);
    assert_eq!(read.target, "try");

    // Another task took the folder over, and then it was closed.
    let later = case.task(&folder, None);
    merged_into(&later, "main", 3);
    let read = case.shows(&folder, Some(&left), BRANCH, 2, &files);
    assert_eq!(read.target, "main");
    case.close(&later);
    let read = case.shows(&folder, Some(&tried), BRANCH, 1, &["fix.txt"]);
    assert_eq!(read.target, "try");
}

#[test]
fn a_branch_is_known_here_and_on_each_remote() {
    let Some(case) = Case::start() else {
        return;
    };
    let main = case.main_folder();
    let head = case.head(&main);
    case.git(&main, &["branch", "try"]);
    for reference in ["origin/try", "fork/try", "origin/also/try", "origin/server"] {
        let reference = format!("refs/remotes/{reference}");
        case.git(&main, &["update-ref", &reference, &head]);
    }
    let repo = crate::git::MergeRead {
        runner: &case.f.runner,
        path: &main.path,
    };
    let known = |names: &[&str]| {
        let mut places: Vec<_> = (repo.branches(names).unwrap().into_iter())
            .map(|(name, remote)| (name.to_owned(), remote.unwrap_or_default()))
            .collect();
        places.sort();
        places
    };
    let place = |name: &str, remote: &str| (name.to_owned(), remote.to_owned());
    assert_eq!(
        known(&["try", "server", "gone"]),
        [
            place("server", "origin"),
            place("try", ""),
            place("try", "fork"),
            place("try", "origin"),
        ]
    );
    // Two names in one question, and one is the end of the other.
    assert_eq!(
        known(&["try", "also/try"]),
        [
            place("also/try", "origin"),
            place("try", ""),
            place("try", "fork"),
            place("try", "origin"),
        ]
    );
    assert!(known(&["gone"]).is_empty());
    assert!(known(&[]).is_empty());
}
