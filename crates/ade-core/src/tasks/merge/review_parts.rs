use super::*;

fn part(id: &str, scope: &str, path: &str) -> Value {
    json!({"id": id, "scope": scope, "paths": [path]})
}

fn dispatch(
    repo: &Repo,
    task_id: &str,
    part_id: &str,
    plan: Option<Value>,
) -> Result<JsonObject, crate::tasks::TaskFault> {
    let mut args = json!({
        "task_id": task_id,
        "to": crate::tasks::caller_holder(&repo.reviewer),
        "purpose": "review",
        "review_part": part_id
    });
    if let Some(plan) = plan {
        args["review_plan"] = plan;
    }
    repo.call(&repo.pm, "task.dispatch", args)
}

fn submit(repo: &Repo, task_id: &str, head: &str, path: &str, changes: bool) -> String {
    let (verdict, findings) = if changes {
        (
            "changes",
            json!([{"severity":"blocking","trigger":"observed","text":"Fix the output"}]),
        )
    } else {
        ("approve", json!([]))
    };
    let receipt = repo
        .call(
            &repo.reviewer,
            "review.submit",
            json!({
                "task_id": task_id, "of": {"kind":"commit","head":head},
                "verdict": verdict, "findings": findings, "report": format!("Read {path}")
            }),
        )
        .unwrap();
    receipt["receipt_id"].as_str().unwrap().to_owned()
}

#[test]
fn declared_parts_join_the_round_at_the_cap_and_cannot_merge_early() {
    run(async {
        let repo = Repo::new().await;
        repo.no_ci();
        repo.commit("a.txt", "a", "Implement part A");
        let head = repo.commit("b.txt", "b", "Implement part B");
        let (id, _) = repo.task(None);
        repo.call(
            &Caller::Owner,
            "task.update",
            json!({"task_id":id,"max_review_rounds":1}),
        )
        .unwrap();
        let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
        dispatch(&repo, &id, "a", Some(plan)).unwrap();
        submit(&repo, &id, &head, "a.txt", false);
        failure(&repo.check(&[&id]), "review_approved", "parts_pending");

        dispatch(&repo, &id, "b", None).unwrap();
        submit(&repo, &id, &head, "b.txt", false);
        let task = repo.detail(&id);
        assert_eq!(task["review"]["rounds_used"], 1);
        assert_eq!(task["reviews"][0]["round"], 1);
        assert_eq!(task["reviews"][1]["round"], 2);
        assert_eq!(task["reviews"][1]["budget_round"], 1);
        assert_eq!(repo.check(&[&id])["ready"], true);

        let refused = dispatch(&repo, &id, "b", None).unwrap_err();
        assert_eq!(refused.code, ErrorCode::RoundLimit);
    });
}

#[test]
fn fifth_or_unlisted_part_is_refused() {
    run(async {
        let repo = Repo::new().await;
        let plan: Vec<_> = (1..=5)
            .map(|n| {
                let path = format!("part-{n}.txt");
                repo.commit(&path, "content", &format!("Implement part {n}"));
                part(&n.to_string(), &format!("Part {n}"), &path)
            })
            .collect();
        let (id, _) = repo.task(None);
        let too_many = dispatch(&repo, &id, "1", Some(json!(plan))).unwrap_err();
        assert_eq!(too_many.code, ErrorCode::InvalidArgument);
        assert_eq!(too_many.details["pointer"], "/args/review_plan");

        let missing = dispatch(&repo, &id, "unknown", Some(json!([plan[0]]))).unwrap_err();
        assert_eq!(missing.code, ErrorCode::InvalidArgument);
        assert_eq!(missing.details["pointer"], "/args/review_part");
        assert!(repo.detail(&id)["reviews"].as_array().unwrap().is_empty());
    });
}

#[test]
fn a_fix_keeps_only_approvals_for_unchanged_files() {
    run(async {
        for changes_a in [false, true] {
            let repo = Repo::new().await;
            repo.no_ci();
            repo.commit("a.txt", "a", "Implement part A");
            let head = repo.commit("b.txt", "b", "Implement part B");
            let (id, _) = repo.task(None);
            let a = part("a", "Part A", "a.txt");
            let b = part("b", "Part B", "b.txt");
            dispatch(&repo, &id, "a", Some(json!([a, b]))).unwrap();
            let receipt_a = submit(&repo, &id, &head, "a.txt", false);
            dispatch(&repo, &id, "b", None).unwrap();
            submit(&repo, &id, &head, "b.txt", true);
            let fixed_b = repo.commit("b.txt", "b fixed", "Fix part B");
            let fixed = if changes_a {
                repo.commit("a.txt", "a also changed", "Change part A")
            } else {
                fixed_b
            };
            repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":fixed}))
                .unwrap();
            repo.call(
                &repo.pm,
                "review.resolve",
                json!({"task_id":id,"finding":"F2.1","action":"fixed","ref":fixed}),
            )
            .unwrap();

            if changes_a {
                let refused = dispatch(&repo, &id, "b", Some(json!([b]))).unwrap_err();
                assert_eq!(refused.code, ErrorCode::InvalidArgument);
                assert_eq!(refused.details["pointer"], "/args/review_plan");
                assert_eq!(repo.check(&[&id])["ready"], false);
                dispatch(&repo, &id, "b", Some(json!([a, b]))).unwrap();
                submit(&repo, &id, &fixed, "b.txt", false);
                failure(&repo.check(&[&id]), "review_approved", "parts_pending");
                dispatch(&repo, &id, "a", None).unwrap();
                submit(&repo, &id, &fixed, "a.txt", false);
            } else {
                dispatch(&repo, &id, "b", Some(json!([b]))).unwrap();
                submit(&repo, &id, &fixed, "b.txt", false);
            }

            let approved = repo.approve(&[(&id, &fixed)]).unwrap();
            let coverage = approved["receipt"]["members"][0]["covered_by"]
                .as_array()
                .unwrap();
            assert_eq!(coverage.len(), 2);
            assert_eq!(
                coverage
                    .iter()
                    .any(|item| { item["receipt_id"] == receipt_a && item["how"] == "carried" }),
                !changes_a
            );
            assert_eq!(repo.detail(&id)["review"]["rounds_used"], 2);
        }
    });
}

#[test]
fn a_plan_refuses_a_changed_file_without_a_part() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement part A");
        repo.commit("missing.txt", "unreviewed", "Add another change");
        let (id, _) = repo.task(None);

        let refusal =
            dispatch(&repo, &id, "a", Some(json!([part("a", "Part A", "a.txt")]))).unwrap_err();
        assert_eq!(refusal.code, ErrorCode::InvalidArgument);
        assert_eq!(refusal.details["pointer"], "/args/review_plan");
        assert!(refusal.message.contains("missing.txt"));
        assert!(repo.detail(&id)["review"].is_null());
    });
}

#[test]
fn an_approval_cannot_cover_a_new_file_outside_the_old_parts() {
    run(async {
        let repo = Repo::new().await;
        repo.no_ci();
        repo.commit("a.txt", "a", "Implement part A");
        let head = repo.commit("b.txt", "b", "Implement part B");
        let (id, _) = repo.task(None);
        let a = part("a", "Part A", "a.txt");
        let b = part("b", "Part B", "b.txt");
        dispatch(&repo, &id, "a", Some(json!([a, b]))).unwrap();
        submit(&repo, &id, &head, "a.txt", false);
        dispatch(&repo, &id, "b", None).unwrap();
        submit(&repo, &id, &head, "b.txt", true);

        repo.commit("b.txt", "b fixed", "Fix part B");
        let fixed = repo.commit("new.txt", "new", "Add output used by the fix");
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":fixed}))
            .unwrap();
        repo.call(
            &repo.pm,
            "review.resolve",
            json!({"task_id":id,"finding":"F2.1","action":"fixed","ref":fixed}),
        )
        .unwrap();

        let refusal = dispatch(&repo, &id, "b", Some(json!([b]))).unwrap_err();
        assert_eq!(refusal.code, ErrorCode::InvalidArgument);
        assert_eq!(refusal.details["pointer"], "/args/review_plan");
        assert!(refusal.message.contains("new.txt"));
        assert_eq!(repo.check(&[&id])["ready"], false);

        let new = part("new", "New output", "new.txt");
        dispatch(&repo, &id, "b", Some(json!([b, new]))).unwrap();
        submit(&repo, &id, &fixed, "b.txt", false);
        failure(&repo.check(&[&id]), "review_approved", "parts_pending");
        dispatch(&repo, &id, "new", None).unwrap();
        submit(&repo, &id, &fixed, "new.txt", false);
        assert_eq!(repo.check(&[&id])["ready"], true);
    });
}
