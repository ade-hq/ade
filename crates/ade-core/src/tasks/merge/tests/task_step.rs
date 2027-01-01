//! A task with a step of its own at the merge (strictness.md 3): the checks of the branch it is
//! merged into hold at Draft and Fast, and the reviews the task has stay what they are.

use super::*;

/// The person's choice for this task.
fn step(repo: &Repo, id: &str, step: &str) {
    let args = json!({"project_id":repo.project,"task_id":id,"step":step});
    repo.call(&Caller::Owner, "strictness.set", args).unwrap();
}

fn review_dispatch(repo: &Repo, id: &str) -> Result<JsonObject, crate::tasks::TaskFault> {
    let to = crate::tasks::caller_holder(&repo.reviewer);
    let args = json!({"task_id":id,"to":to,"purpose":"review"});
    repo.call(&repo.pm, "task.dispatch", args)
}

/// Event: `main` waits for the project's check, and a small fix for it is set to Draft, then Fast.
#[test]
fn a_task_at_draft_or_fast_waits_for_the_checks_of_its_branch() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        repo.review(&id, &head, "approve", "Read feature.txt");
        repo.ci();
        assert!(repo.detail(&id).get("destination_checks").is_none());
        failure(&repo.check(&[&id]), "ci_passed", "missing");

        for name in ["draft", "fast"] {
            step(&repo, &id, name);
            let shown = repo.detail(&id);
            assert_eq!(shown["strictness"]["step"], name);
            assert_eq!(shown["strictness"]["source"], "task", "{name}");
            let added = &shown["destination_checks"];
            assert_eq!(added["mode"], "required", "{name}: {shown}");
            assert_eq!(added["required"][0]["check"], "gate", "{name}");
            failure(&repo.check(&[&id]), "ci_passed", "missing");
            let denied = repo.approve(&[(&id, &head)]).unwrap_err();
            assert_eq!(denied.code, ErrorCode::MergeRefused, "{name}");
            assert_eq!(
                denied.details["items"],
                json!([{"name":"ci_passed","task_id":null,"reason":"missing"}]),
                "{name}"
            );
        }

        // The same commit, once the check has passed on it.
        *repo.jobs.lock().unwrap() = Some(vec![gate(&head, 1)]);
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check:#}");
        step(&repo, &id, "draft");
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check:#}");
        let approval = repo.approve(&[(&id, &head)]).unwrap();
        repo.move_target(&head);
        repo.record(&approval["receipt"]["id"], &head, false)
            .unwrap();
        let closed = repo.detail(&id);
        assert_eq!(closed["outcome"], "merged");
        assert_eq!(closed["close"]["gate"]["result"], "pass");
        assert_eq!(closed["close"]["gate"]["head"], head);
    });
}

/// Event: two fixes at Fast, the second built on the first, go onto `main` together.
#[test]
fn a_stack_of_fast_tasks_waits_for_the_checks_on_its_last_head() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("first.txt", "first", "first");
        let (first, first_head) = repo.task(None);
        repo.review(&first, &first_head, "approve", "Read first.txt");
        repo.git(&["switch", "-c", "upper"]);
        repo.commit("second.txt", "second", "second");
        let (second, second_head) = repo.task(Some(&first));
        repo.review(&second, &second_head, "approve", "Read second.txt");
        repo.ci();
        for id in [&first, &second] {
            step(&repo, id, "fast");
        }
        let members = [
            (first.as_str(), first_head.as_str()),
            (second.as_str(), second_head.as_str()),
        ];
        failure(&repo.check(&[&first, &second]), "ci_passed", "missing");
        let denied = repo.approve(&members).unwrap_err();
        assert_eq!(denied.code, ErrorCode::MergeRefused, "{denied:?}");

        // One run on the commit the target will be at serves both.
        *repo.jobs.lock().unwrap() = Some(vec![gate(&second_head, 1)]);
        let check = repo.check(&[&first, &second]);
        assert_eq!(check["ready"], true, "{check:#}");
        repo.approve(&members).unwrap();
    });
}

/// Event: a task was reviewed twice at the project's two rounds, and is then set to Fast, which
/// has one.
#[test]
fn a_lower_task_step_keeps_the_reviews_and_grants_no_round() {
    run(async {
        let repo = Repo::new().await;
        let head = repo.commit("work.txt", "implementation", "Implement the change");
        let (id, _) = repo.task(None);
        repo.no_ci();
        for _ in 0..2 {
            repo.review(&id, &head, "approve", "Read work.txt");
        }
        let review = repo.detail(&id)["review"].clone();
        assert_eq!(review["rounds_used"], 2, "{review}");
        assert_eq!(review["max_rounds"], 2, "{review}");

        step(&repo, &id, "fast");
        let review = repo.detail(&id)["review"].clone();
        assert_eq!(review["rounds_used"], 2, "{review}");
        assert_eq!(review["max_rounds"], 1, "{review}");
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check:#}");
        let refused = review_dispatch(&repo, &id).unwrap_err();
        assert_eq!(refused.code, ErrorCode::RoundLimit, "{refused:?}");
    });
}

/// Event: a second review is given out, and before its answer the person sets the task to Draft,
/// which asks for no review.
#[test]
fn a_review_that_is_still_out_holds_a_task_set_to_draft() {
    run(async {
        let repo = Repo::new().await;
        let head = repo.commit("work.txt", "implementation", "Implement the change");
        let (id, _) = repo.task(None);
        repo.no_ci();
        repo.review(&id, &head, "approve", "Read work.txt");
        review_dispatch(&repo, &id).unwrap();

        step(&repo, &id, "draft");
        failure(&repo.check(&[&id]), "review_approved", "review_in_progress");
    });
}
