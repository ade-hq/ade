//! The step of a branch goes with the branch (strictness.md 3).

use super::*;
use crate::strictness::usual;

/// Gives each branch a step.
fn choose(store: &Mutex<Store>, project: &ProjectRecord, branches: &[&str]) {
    let step = usual(1);
    let changes: Vec<_> = (branches.iter())
        .map(|branch| Change::SetStrictness {
            project: &project.id,
            branch: Some(branch),
            strictness: Some(&step),
        })
        .collect();
    store.lock().unwrap().apply(&changes).unwrap();
}

fn held(store: &Mutex<Store>, project: &ProjectRecord) -> Vec<String> {
    let held = store.lock().unwrap().strict_branches(&project.id).unwrap();
    held.into_iter().map(|(branch, _)| branch).collect()
}

#[test]
fn a_listing_takes_the_step_of_a_branch_that_is_gone() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let told = Mutex::new(Vec::new());
    let publish = |event| {
        if let SubscriptionData::StrictnessUpdated { project_id } = event {
            told.lock().unwrap().push(project_id);
        }
    };
    let mut context = f.context(&store);
    context.publish = &publish;
    f.git(&f.repo, &["branch", "try"]);
    f.git(&f.repo, &["branch", "tryout"]);
    let fetched = "refs/remotes/origin/server";
    f.git(&f.repo, &["update-ref", fetched, "HEAD"]);
    choose(&store, &project, &["main", "server", "try"]);
    f.list(&context, &project);
    assert_eq!(held(&store, &project), ["main", "server", "try"]);
    assert!(told.lock().unwrap().is_empty());

    // The person deletes them in a terminal.
    f.git(&f.repo, &["branch", "-D", "try"]);
    f.git(&f.repo, &["update-ref", "-d", fetched]);
    f.list(&context, &project);
    assert_eq!(held(&store, &project), ["main"]);
    assert_eq!(*told.lock().unwrap(), [project.id.clone()]);
    f.list(&context, &project);
    assert_eq!(told.lock().unwrap().len(), 1);
}

#[test]
fn a_removed_branch_takes_its_step_along_unless_a_remote_has_it() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, project) = f.store();
    let context = f.context(&store);
    let remove = |task: &str, fetched: bool| {
        let made = create_worktree(
            &context,
            &request("worktree.create"),
            create_args(&project, task),
        );
        choose(&store, &project, &[task]);
        if fetched {
            let reference = format!("refs/remotes/origin/{task}");
            f.git(&f.repo, &["update-ref", &reference, "HEAD"]);
        }
        let mut args = remove_args(&made.unwrap().worktree.id);
        args.delete_branch = Some(true);
        let removed = remove_worktree(&context, &request("worktree.remove"), args).unwrap();
        assert_eq!(removed.branch.outcome, BranchDisposition::Deleted);
    };
    remove("try", false);
    assert!(held(&store, &project).is_empty());
    remove("server", true);
    assert_eq!(held(&store, &project), ["server"]);
}

#[test]
fn a_step_stays_while_another_repository_is_in_the_folder() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let (_guard, store, mut project) = f.store();
    let context = f.context(&store);
    choose(&store, &project, &["try"]);
    let own = project.file_id.clone();
    project.file_id = f.runner.platform.paths.file_id(f.root.path()).unwrap();
    forget_gone(&context, &project).unwrap();
    assert_eq!(held(&store, &project), ["try"]);
    project.file_id = own;
    forget_gone(&context, &project).unwrap();
    assert!(held(&store, &project).is_empty());
}
