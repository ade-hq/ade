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
        repo.commit("a.txt", "a", "Implement part A");
        let head = repo.commit("b.txt", "b", "Implement part B");
        let (id, _) = repo.task(None);
        repo.no_ci();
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
        assert_eq!(repo.detail(&id)["review"]["parts"]["can_continue"], true);

        dispatch(&repo, &id, "b", None).unwrap();
        submit(&repo, &id, &head, "b.txt", false);
        let task = repo.detail(&id);
        assert_eq!(task["review"]["parts"]["can_continue"], Value::Null);
        assert_eq!(task["review"]["rounds_used"], 1);
        assert_eq!(task["reviews"][0]["round"], 1);
        assert_eq!(task["reviews"][1]["round"], 2);
        assert_eq!(task["reviews"][1]["budget_round"], 1);
        assert_eq!(repo.check(&[&id])["ready"], true);
        assert_eq!(task["step"], "merge");
        for caller in [&repo.pm, &Caller::Owner] {
            repo.call(
                caller,
                "merge.approve",
                json!({
                    "project_id":repo.project,"integration_head":head,
                    "members":[{"task_id":id,"head":head}]
                }),
            )
            .unwrap();
        }

        let refused = dispatch(&repo, &id, "b", None).unwrap_err();
        assert_eq!(refused.code, ErrorCode::RoundLimit);
    });
}

#[test]
fn a_split_review_summarizes_all_standing_verdicts() {
    run(async {
        for first_requests_changes in [false, true] {
            let repo = Repo::new().await;
            repo.commit("a.txt", "a", "Implement part A");
            repo.commit("b.txt", "b", "Implement part B");
            let head = repo.commit("c.txt", "c", "Implement part C");
            let (id, _) = repo.task(None);
            repo.no_ci();
            let plan = json!([
                part("a", "Part A", "a.txt"),
                part("b", "Part B", "b.txt"),
                part("c", "Part C", "c.txt"),
            ]);
            dispatch(&repo, &id, "a", Some(plan)).unwrap();
            submit(&repo, &id, &head, "a.txt", first_requests_changes);
            dispatch(&repo, &id, "b", None).unwrap();
            submit(&repo, &id, &head, "b.txt", false);
            let review = &repo.detail(&id)["review"];
            assert_eq!(review["parts"]["submitted"], 2);
            let verdict = if first_requests_changes {
                json!("changes")
            } else {
                Value::Null
            };
            assert_eq!(review["verdict"], verdict, "while part C is open");
            assert_eq!(review["covers"], false);

            dispatch(&repo, &id, "c", None).unwrap();
            submit(&repo, &id, &head, "c.txt", false);
            let review = &repo.detail(&id)["review"];
            assert_eq!(review["parts"]["submitted"], 3);
            assert_eq!(
                review["verdict"],
                if first_requests_changes {
                    "changes"
                } else {
                    "approve"
                },
                "after every part has answered",
            );
            if !first_requests_changes {
                assert_eq!(review["covers"], true);
                let changed = repo.commit("a.txt", "changed", "Change reviewed work");
                repo.call(
                    &repo.pm,
                    "task.update",
                    json!({"task_id":id,"head":changed}),
                )
                .unwrap();
                let review = &repo.detail(&id)["review"];
                assert_eq!(review["verdict"], "approve");
                assert_eq!(review["covers"], false);
                assert!(review["accepted_by"].is_null());
            }
        }
    });
}

#[test]
fn fifth_or_unlisted_part_is_refused() {
    run(async {
        use crate::wire::{DecodeError, RequestDecoder};

        let repo = Repo::new().await;
        let plan: Vec<_> = (1..=5)
            .map(|n| {
                let path = format!("part-{n}.txt");
                repo.commit(&path, "content", &format!("Implement part {n}"));
                part(&n.to_string(), &format!("Part {n}"), &path)
            })
            .collect();
        let (id, _) = repo.task(None);
        let request = json!({
            "t": "req", "id": 1, "op": "task.dispatch", "op_id": Uuid::now_v7(),
            "args": {
                "task_id": id,
                "to": crate::tasks::caller_holder(&repo.reviewer),
                "purpose": "review",
                "review_part": "1",
                "review_plan": plan,
            }
        });
        let too_many = RequestDecoder::new()
            .unwrap()
            .decode_with_extensions(request, true, false, false, false, (false, true))
            .err();
        assert_eq!(
            too_many,
            Some(DecodeError::InvalidArgument {
                id: 1,
                pointer: "/args/review_plan".into(),
            }),
        );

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
            repo.commit("a.txt", "a", "Implement part A");
            let head = repo.commit("b.txt", "b", "Implement part B");
            let (id, _) = repo.task(None);
            repo.no_ci();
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
        repo.commit("a.txt", "a", "Implement part A");
        let head = repo.commit("b.txt", "b", "Implement part B");
        let (id, _) = repo.task(None);
        repo.no_ci();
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

#[test]
fn three_parts_keep_unchanged_approvals_through_two_repairs() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement part A");
        repo.commit("b.txt", "b", "Implement part B");
        let head = repo.commit("c.txt", "c", "Implement part C");
        let (id, _) = repo.task(None);
        repo.no_ci();
        repo.call(
            &Caller::Owner,
            "task.update",
            json!({"task_id":id,"max_review_rounds":5}),
        )
        .unwrap();
        let a = part("a", "Part A", "a.txt");
        let b = part("b", "Part B", "b.txt");
        let c = part("c", "Part C", "c.txt");
        dispatch(&repo, &id, "a", Some(json!([a, b, c]))).unwrap();
        let receipt_a = submit(&repo, &id, &head, "a.txt", false);
        dispatch(&repo, &id, "b", None).unwrap();
        submit(&repo, &id, &head, "b.txt", false);
        dispatch(&repo, &id, "c", None).unwrap();
        let receipt_c = submit(&repo, &id, &head, "c.txt", false);

        for change in ["first fix to B", "second fix to B"] {
            let latest = repo.commit("b.txt", change, change);
            repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":latest}))
                .unwrap();
            dispatch(&repo, &id, "b", Some(json!([b]))).unwrap();
            let receipt_b = submit(&repo, &id, &latest, "b.txt", false);
            let check = repo.check(&[&id]);
            assert_eq!(check["ready"], true, "{check:#}");
            let covered = check["members"][0]["covered_by"].as_array().unwrap();
            assert_eq!(covered.len(), 3);
            for receipt in [&receipt_a, &receipt_c] {
                assert!(
                    covered
                        .iter()
                        .any(|item| item["receipt_id"] == *receipt && item["how"] == "carried"),
                    "{covered:?}"
                );
            }
            assert!(covered.iter().any(|item| item["receipt_id"] == receipt_b));
        }

        let pending = dispatch(&repo, &id, "b", Some(json!([b]))).unwrap();
        failure(&repo.check(&[&id]), "review_approved", "parts_pending");
        repo.call(
            &repo.pm,
            "task.recall",
            json!({"assignment_id":pending["assignment_id"],"why":"Review request withdrawn"}),
        )
        .unwrap();

        repo.commit("b.txt", "third fix to B", "Fix part B again");
        let mixed = repo.commit("a.txt", "a also changed", "Change part A");
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":mixed}))
            .unwrap();
        let refusal = dispatch(&repo, &id, "b", Some(json!([b]))).unwrap_err();
        assert_eq!(refusal.code, ErrorCode::InvalidArgument);
        assert_eq!(refusal.details["pointer"], "/args/review_plan");
        assert!(refusal.message.contains("Part A"), "{}", refusal.message);
        assert!(refusal.message.contains("a.txt"), "{}", refusal.message);
        assert_eq!(repo.check(&[&id])["ready"], false);
    });
}

#[test]
fn a_whole_approval_waits_for_a_newer_review_and_returns_after_no_answer() {
    run(async {
        use crate::wire::tasks::TaskAssignmentEndReason;

        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement work");
        let (id, head) = repo.task(None);
        repo.no_ci();
        repo.call(
            &Caller::Owner,
            "task.update",
            json!({"task_id":id,"max_review_rounds":2}),
        )
        .unwrap();
        repo.review(&id, &head, "approve", "Read a.txt");
        let ask = || {
            repo.call(
                &repo.pm,
                "task.dispatch",
                json!({
                    "task_id":id, "purpose":"review",
                    "to":crate::tasks::caller_holder(&repo.reviewer),
                }),
            )
            .unwrap()
        };

        let recalled = ask();
        failure(&repo.check(&[&id]), "review_approved", "review_in_progress");
        assert_eq!(repo.detail(&id)["step"], "review");
        repo.call(
            &repo.pm,
            "task.recall",
            json!({"assignment_id":recalled["assignment_id"],"why":"Review request withdrawn"}),
        )
        .unwrap();
        assert_eq!(repo.check(&[&id])["ready"], true);
        assert_eq!(repo.detail(&id)["review"]["rounds_used"], 1);

        let failed = ask();
        let assignment = failed["assignment_id"].as_str().unwrap();
        let at = crate::supervisor::now();
        let end = crate::tasks::chain::end(TaskAssignmentEndReason::StartFailed, at);
        // Reproduce the persisted end recorded by the generation-start failure.
        repo.db
            .execute(
                "UPDATE task_assignments SET end = ?2, ended_at = ?3 WHERE id = ?1",
                params![assignment, serde_json::to_string(&end).unwrap(), at],
            )
            .unwrap();
        repo.db
            .execute(
                "UPDATE assignment_generations SET ended_at = ?2 WHERE assignment_id = ?1 AND ended_at IS NULL",
                params![assignment, at],
            )
            .unwrap();
        assert_eq!(repo.check(&[&id])["ready"], true);
        assert_eq!(repo.detail(&id)["review"]["rounds_used"], 1);

        ask();
        failure(&repo.check(&[&id]), "review_approved", "review_in_progress");
        submit(&repo, &id, &head, "a.txt", true);
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], false, "{check}");
        for (name, reason) in [("review_approved", "changes"), ("findings_settled", "open")] {
            assert!(
                check["members"][0]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| {
                        item["name"] == name && item["reason"] == reason && item["state"] == "fail"
                    }),
                "{check}"
            );
        }
    });
}

#[test]
fn a_recalled_reviewer_cannot_submit_after_the_part_is_assigned_again() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement part A");
        let head = repo.commit("b.txt", "b", "Implement part B");
        let (id, _) = repo.task(None);
        repo.no_ci();
        repo.call(
            &Caller::Owner,
            "task.update",
            json!({"task_id":id,"max_review_rounds":1}),
        )
        .unwrap();
        let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
        dispatch(&repo, &id, "a", Some(plan)).unwrap();
        submit(&repo, &id, &head, "a.txt", false);
        let old = dispatch(&repo, &id, "b", None).unwrap();
        repo.call(
            &repo.pm,
            "task.recall",
            json!({"assignment_id":old["assignment_id"],"why":"Give the part to another reader"}),
        )
        .unwrap();
        let replacement = running_role(&repo.db, &repo.project, "replacement", "reviewer");
        repo.call(
            &repo.pm,
            "task.dispatch",
            json!({
                "task_id":id,"to":crate::tasks::caller_holder(&replacement),
                "purpose":"review","review_part":"b",
            }),
        )
        .unwrap();

        let verdict = json!({
            "task_id":id,"of":{"kind":"commit","head":head},
            "verdict":"approve","findings":[],"report":"Read b.txt",
        });
        let late = repo
            .call(&repo.reviewer, "review.submit", verdict.clone())
            .unwrap_err();
        assert_eq!(late.code, ErrorCode::NotHolder);
        assert_eq!(repo.detail(&id)["reviews"].as_array().unwrap().len(), 1);
        failure(&repo.check(&[&id]), "review_approved", "parts_pending");

        repo.call(&replacement, "review.submit", verdict).unwrap();
        let task = repo.detail(&id);
        assert_eq!(task["reviews"].as_array().unwrap().len(), 2);
        assert_eq!(task["reviews"][1]["budget_round"], 1);
        assert_eq!(task["review"]["rounds_used"], 1);
        assert_eq!(repo.check(&[&id])["ready"], true);
    });
}

#[test]
fn a_new_split_blocks_an_older_whole_approval_until_called_off() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Part A");
        let head = repo.commit("b.txt", "b", "Part B");
        let (id, _) = repo.task(None);
        repo.no_ci();
        let previous = repo.review(&id, &head, "approve", "Read a.txt and b.txt");
        let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
        let approval = || {
            json!({"project_id":repo.project, "integration_head":head,
            "members":[{"task_id":id,"head":head}]})
        };
        let active = dispatch(&repo, &id, "a", Some(plan.clone())).unwrap();
        failure(&repo.check(&[&id]), "review_approved", "parts_pending");
        assert_eq!(
            repo.call(&Caller::Owner, "merge.approve", approval())
                .unwrap_err()
                .code,
            ErrorCode::MergeRefused
        );
        repo.call(
            &repo.pm,
            "task.recall",
            json!({
                "assignment_id":active["assignment_id"], "why":"Close unanswered review"
            }),
        )
        .unwrap();
        assert_eq!(repo.check(&[&id])["ready"], true);

        let current = dispatch(&repo, &id, "a", Some(plan)).unwrap();
        submit(&repo, &id, &head, "a.txt", false);
        let raw = repo
            .call(
                &Caller::Owner,
                "task.update",
                json!({"task_id":id,"title":"Still reviewing"}),
            )
            .unwrap();
        assert_eq!(raw["task"]["step"], "review");
        assert_eq!(repo.detail(&id)["step"], "review");
        for caller in [&repo.pm, &Caller::Owner] {
            assert_eq!(
                repo.call(caller, "merge.approve", approval())
                    .unwrap_err()
                    .code,
                ErrorCode::MergeRefused
            );
        }
        let recall = |assignment: &Value| {
            repo.call(&Caller::Owner, "task.recall",
            json!({"assignment_id":assignment, "why":"Use the existing whole approval", "split_round":true}))
        };
        assert!(recall(&active["assignment_id"]).is_err());
        recall(&current["assignment_id"]).unwrap();
        let detail = repo.detail(&id);
        assert_eq!(detail["reviews"].as_array().unwrap().len(), 2);
        assert_eq!(detail["review"]["rounds_used"], 2);
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check}");
        assert_eq!(check["members"][0]["covered_by"][0]["receipt_id"], previous);
        repo.call(&Caller::Owner, "merge.approve", approval())
            .unwrap();
    });
}

#[test]
fn calling_off_a_split_does_not_erase_changes_or_open_findings() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Part A");
        let head = repo.commit("b.txt", "b", "Part B");
        let (id, _) = repo.task(None);
        repo.no_ci();
        repo.review(&id, &head, "approve", "Read a.txt and b.txt");
        let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
        let active = dispatch(&repo, &id, "a", Some(plan)).unwrap();
        submit(&repo, &id, &head, "a.txt", true);
        repo.call(
            &Caller::Owner,
            "task.recall",
            json!({
                "assignment_id":active["assignment_id"], "why":"Close split", "split_round":true
            }),
        )
        .unwrap();
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], false, "{check}");
        let items = check["members"][0]["items"].as_array().unwrap();
        for (name, reason) in [("review_approved", "changes"), ("findings_settled", "open")] {
            assert!(
                items.iter().any(|item| item["name"] == name
                    && item["reason"] == reason
                    && item["state"] == "fail"),
                "{check}"
            );
        }
    });
}

#[test]
fn closing_a_report_as_merged_waits_for_all_parts() {
    run(async {
        let repo = Repo::new().await;
        let created = repo
            .call(
                &repo.pm,
                "task.create",
                json!({
                    "project_id":repo.project, "kind":"research", "title":"Read the report"
                }),
            )
            .unwrap();
        let id = created["task"]["id"].as_str().unwrap();
        repo.call(
            &repo.pm,
            "task.dispatch",
            json!({
                "task_id":id, "to":crate::tasks::caller_holder(&repo.worker), "purpose":"work"
            }),
        )
        .unwrap();
        let result = repo
            .call(
                &repo.worker,
                "task.return",
                json!({
                    "task_id":id, "result":"ready", "summary":"Hand in", "report":"Two-part report"
                }),
            )
            .unwrap();
        let report = &result["task"]["report_id"];
        repo.no_ci();
        let give_whole = || {
            repo.call(&repo.pm, "task.dispatch", json!({
            "task_id":id, "to":crate::tasks::caller_holder(&repo.reviewer), "purpose":"review"
        })).unwrap()
        };
        let approve = || {
            repo.call(
                &repo.reviewer,
                "review.submit",
                json!({
                    "task_id":id,"of":{"kind":"report","report_id":report},
                    "verdict":"approve","findings":[],"report":"Read the assigned section"
                }),
            )
            .unwrap()
        };
        let close = || {
            repo.call(
                &Caller::Owner,
                "task.close",
                json!({
                    "task_id":id, "outcome":"merged", "withdraw":true
                }),
            )
        };
        give_whole();
        approve();
        let whole = give_whole();
        assert_eq!(
            close().unwrap_err().details["items"][0]["reason"],
            "review_in_progress"
        );
        repo.call(
            &repo.pm,
            "task.recall",
            json!({
                "assignment_id":whole["assignment_id"],"why":"Use a split instead"
            }),
        )
        .unwrap();

        let plan = json!([
            {"id":"a","scope":"First section","paths":[]},
            {"id":"b","scope":"Second section","paths":[]},
        ]);
        dispatch(&repo, id, "a", Some(plan)).unwrap();
        assert_eq!(
            close().unwrap_err().details["items"][0]["reason"],
            "parts_pending"
        );
        approve();
        assert_eq!(
            close().unwrap_err().details["items"][0]["reason"],
            "parts_pending"
        );
        assert_eq!(repo.detail(id)["step"], "review");
        dispatch(&repo, id, "b", None).unwrap();
        approve();
        let closed = close().unwrap();
        assert_eq!(closed["task"]["outcome"], "merged");
    });
}

#[test]
fn a_lower_limit_keeps_the_review_and_one_owner_grant_allows_exactly_one_round() {
    run(async {
        let repo = Repo::new().await;
        let head = repo.commit("work.txt", "implementation", "Implement the change");
        let (id, _) = repo.task(None);
        repo.no_ci();
        let limit = |max| {
            repo.call(
                &Caller::Owner,
                "task.update",
                json!({"task_id":id,"max_review_rounds":max}),
            )
            .unwrap();
        };
        limit(3);
        let dispatch = || {
            repo.call(
                &repo.pm,
                "task.dispatch",
                json!({"task_id":id,"to":crate::tasks::caller_holder(&repo.reviewer),"purpose":"review"}),
            )
        };
        for _ in 0..2 {
            dispatch().unwrap();
            submit(&repo, &id, &head, "work.txt", false);
        }
        dispatch().unwrap();
        limit(2);
        submit(&repo, &id, &head, "work.txt", false);
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check:#}");
        assert_eq!(dispatch().unwrap_err().code, ErrorCode::RoundLimit);

        let review = repo.detail(&id)["review"].clone();
        assert_eq!(review["rounds_used"], 3);
        assert_eq!(review["max_rounds"], 2);
        let grant = |caller| {
            repo.call(
                caller,
                "task.update",
                json!({
                    "task_id":id,
                    "allow_review_round":{
                        "opening":review["opening"],"rounds_used":3,"max_rounds":2
                    }
                }),
            )
        };
        assert!(grant(&repo.pm).is_err());
        grant(&Caller::Owner).unwrap();
        grant(&Caller::Owner).unwrap();
        let recalled = dispatch().unwrap();
        assert_eq!(repo.detail(&id)["review"]["round_granted"], Value::Null);
        repo.call(
            &repo.pm,
            "task.recall",
            json!({"assignment_id":recalled["assignment_id"],"why":"Reviewer stopped before answering"}),
        )
        .unwrap();
        let after_recall = repo.detail(&id);
        assert_eq!(after_recall["review"]["rounds_used"], 3);
        assert_eq!(after_recall["review"]["round_granted"], true);
        dispatch().unwrap();
        submit(&repo, &id, &head, "work.txt", false);
        assert_eq!(repo.detail(&id)["review"]["rounds_used"], 4);
        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check:#}");
        assert!(grant(&Caller::Owner).is_err());
        assert_eq!(dispatch().unwrap_err().code, ErrorCode::RoundLimit);
    });
}

#[test]
fn merge_rechecks_the_reviewer_after_the_task_kind_target_or_step_changes() {
    run(async {
        use crate::{tasks::tests::add_account, wire::accounts::AccountSignIn};

        for change in ["kind", "target", "step"] {
            let repo = Repo::new().await;
            for (position, client) in [(0, "codex"), (1, "claude_code")] {
                let account = Uuid::now_v7().to_string();
                add_account(
                    &repo.core.database(),
                    &repo.project,
                    &account,
                    client,
                    position,
                );
                repo.db
                    .execute(
                        "UPDATE accounts SET sign_in = ?2 WHERE id = ?1",
                        params![account, json!(AccountSignIn::default()).to_string()],
                    )
                    .unwrap();
            }
            let step = |name| {
                repo.call(
                    &Caller::Owner,
                    "strictness.set",
                    json!({"project_id":repo.project,"step":name}),
                )
                .unwrap();
            };
            step("usual");
            repo.git(&["branch", "stricter", &repo.base]);
            let head = repo.commit("work.txt", "implementation", "Implement the change");
            let (id, _) = repo.task(None);
            repo.no_ci();
            // Careful may require CI even when the project has no checks.
            *repo.jobs.lock().unwrap() = Some(vec![gate(&head, 1)]);
            if change == "target" {
                dispatch(
                    &repo,
                    &id,
                    "work",
                    Some(json!([part("work", "Implementation", "work.txt")])),
                )
                .unwrap();
            } else {
                repo.call(
                    &repo.pm,
                    "task.dispatch",
                    json!({"task_id":id,"to":crate::tasks::caller_holder(&repo.reviewer),"purpose":"review"}),
                )
                .unwrap();
            }
            // Both distinct sessions use the same maker. The admission was at Usual.
            repo.db
                .execute(
                    "UPDATE assignment_generations SET vendors = '[\"openai\"]'
                     WHERE assignment_id IN (SELECT id FROM task_assignments WHERE task_id = ?1)",
                    [&id],
                )
                .unwrap();
            if change == "step" {
                step("careful");
                // The existing assignment can still deliver its verdict.
                submit(&repo, &id, &head, "work.txt", false);
            } else {
                submit(&repo, &id, &head, "work.txt", false);
                let check = repo.check(&[&id]);
                assert_eq!(check["ready"], true, "{change}: {check:#}");
                if change == "kind" {
                    repo.call(
                        &Caller::Owner,
                        "task.update",
                        json!({"task_id":id,"kind":"critical"}),
                    )
                    .unwrap();
                } else {
                    repo.call(
                        &Caller::Owner,
                        "strictness.set",
                        json!({"project_id":repo.project,"branch":"stricter","step":"careful"}),
                    )
                    .unwrap();
                    repo.call(
                        &Caller::Owner,
                        "task.update",
                        json!({"task_id":id,"target":"stricter"}),
                    )
                    .unwrap();
                }
            }
            failure(&repo.check(&[&id]), "review_independent", "same_vendor");
            let refusal = repo.approve(&[(&id, &head)]).unwrap_err();
            assert_eq!(refusal.code, ErrorCode::MergeRefused);
            assert_eq!(
                refusal.message,
                "The task needs a reviewer from a different maker than every author."
            );
        }
    });
}
