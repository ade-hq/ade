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

fn section(id: &str, scope: &str) -> Value {
    json!({"id": id, "scope": scope, "paths": []})
}

/// A research task of the PM. Its subject is a report and not a commit.
fn report_task(repo: &Repo) -> String {
    let created = repo
        .call(
            &repo.pm,
            "task.create",
            json!({"project_id":repo.project, "kind":"research", "title":"Read the report"}),
        )
        .unwrap();
    repo.no_ci();
    created["task"]["id"].as_str().unwrap().to_owned()
}

/// The worker takes the task and hands in a report with this text.
fn hand_in(repo: &Repo, id: &str, text: &str) -> Value {
    repo.call(
        &repo.pm,
        "task.dispatch",
        json!({"task_id":id, "to":crate::tasks::caller_holder(&repo.worker), "purpose":"work"}),
    )
    .unwrap();
    let handed = repo
        .call(
            &repo.worker,
            "task.return",
            json!({"task_id":id, "result":"ready", "summary":"Hand in", "report":text}),
        )
        .unwrap();
    handed["task"]["report_id"].clone()
}

fn approve_report(repo: &Repo, id: &str, report: &Value) -> String {
    approve_report_as(repo, &repo.reviewer, id, report)
}

/// A review part given out by this caller to this reviewer.
fn dispatch_as(
    repo: &Repo,
    by: &Caller,
    to: &Caller,
    task_id: &str,
    part_id: &str,
    plan: Option<Value>,
) -> Result<JsonObject, crate::tasks::TaskFault> {
    let mut args = json!({
        "task_id": task_id, "to": crate::tasks::caller_holder(to),
        "purpose": "review", "review_part": part_id
    });
    if let Some(plan) = plan {
        args["review_plan"] = plan;
    }
    repo.call(by, "task.dispatch", args)
}

fn approve_report_as(repo: &Repo, reviewer: &Caller, id: &str, report: &Value) -> String {
    let receipt = repo
        .call(
            reviewer,
            "review.submit",
            json!({
                "task_id":id, "of":{"kind":"report","report_id":report},
                "verdict":"approve", "findings":[], "report":"Read the assigned section"
            }),
        )
        .unwrap();
    receipt["receipt_id"].as_str().unwrap().to_owned()
}

/// The person closes the task by hand, and what is still given out is taken back.
fn close(repo: &Repo, id: &str, outcome: &str) -> Result<JsonObject, crate::tasks::TaskFault> {
    let mut args = json!({"task_id":id, "outcome":outcome, "withdraw":true});
    if outcome == "superseded" {
        let next = repo
            .call(
                &repo.pm,
                "task.create",
                json!({"project_id":repo.project, "kind":"research", "title":"Read it again"}),
            )
            .unwrap();
        args["superseded_by"] = next["task"]["id"].clone();
    }
    repo.call(&Caller::Owner, "task.close", args)
}

/// The page of the task, as the person reads it.
fn page(repo: &Repo, id: &str) -> Value {
    repo.call(&Caller::Owner, "task.get", json!({"task":{"task_id":id}}))
        .unwrap()["task"]
        .clone()
}

/// The row of the task in the list of all tasks, as the person reads it.
fn row(repo: &Repo, id: &str) -> Value {
    let args = json!({"project_id":repo.project, "state":"all"});
    let request = json!({"t":"req", "id":1, "op":"task.list", "args":args});
    let listed = repo
        .core
        .service
        .dispatch_task_as(&Caller::Owner, &repo.principal, request)
        .unwrap();
    let mut rows = listed["tasks"].as_array().unwrap().iter();
    rows.find(|task| task["id"] == id).cloned().unwrap()
}

fn review_item(check: &Value) -> Value {
    let mut items = check["members"][0]["items"].as_array().unwrap().iter();
    items
        .find(|item| item["name"] == "review_approved")
        .cloned()
        .unwrap()
}

/// Neither the merge check nor a manual merged close lets the report through: a part is open.
#[track_caller]
fn assert_parts_pending(repo: &Repo, id: &str) {
    assert_refused(repo, id, "parts_pending");
}

/// Neither the merge check nor a manual merged close lets the report through, for this reason.
#[track_caller]
fn assert_refused(repo: &Repo, id: &str, reason: &str) {
    let check = repo.check(&[id]);
    assert_eq!(check["ready"], false, "{check}");
    let item = review_item(&check);
    assert_eq!(item["state"], "fail", "{check}");
    assert_eq!(item["reason"], reason, "{check}");
    let refused = close(repo, id, "merged").unwrap_err();
    assert_eq!(refused.code, ErrorCode::MergeRefused, "{refused:?}");
    assert_eq!(refused.details["items"][0]["reason"], reason);
}

/// Both let it through.
#[track_caller]
fn assert_merges(repo: &Repo, id: &str) {
    let check = repo.check(&[id]);
    let state = review_item(&check)["state"].clone();
    assert!(
        !matches!(state.as_str(), Some("fail" | "pending")),
        "{check}"
    );
    let closed = close(repo, id, "merged").unwrap();
    assert_eq!(closed["task"]["outcome"], "merged");
}

/// The core again over the same store and repository, as after an update. `between` has the
/// store while no core has it open.
async fn reopen(repo: Repo, between: impl FnOnce(&Connection)) -> Repo {
    let Repo {
        core,
        path,
        db,
        project,
        pm,
        worker,
        reviewer,
        base,
        jobs,
        ..
    } = repo;
    drop(db);
    let database = core.database();
    let Core {
        service,
        running,
        root,
        ..
    } = core;
    drop(service);
    drop(running);
    {
        let db = Connection::open(&database).unwrap();
        between(&db);
    }
    let canonical = root.path().canonicalize().unwrap();
    let (mut platform, machine) = fake::platform(FakeConfig::new(&canonical)).unwrap();
    let mut env = platform.shells.base_environment(false).unwrap().env;
    env.set("PATH", canonical.as_os_str());
    let git = canonical.join("git-fixture");
    let fixture_path = path.clone();
    let fixture_config = canonical.join("global.gitconfig");
    machine.register_program(
        &git,
        Arc::new(move |ctx: ProcCtx, args| {
            if args.ends_with(&["remote".into(), "get-url".into(), "origin".into()]) {
                ctx.write_out(format!("{ORIGIN}\n").as_bytes()).unwrap();
                ctx.exit(0);
                return;
            }
            let output = git_command(&fixture_path, &fixture_config, &args);
            ctx.write_out(&output.stdout).unwrap();
            ctx.exit(u32::try_from(output.status.code().unwrap_or(128)).unwrap());
        }),
    );
    machine.register_program(
        canonical.join("gh"),
        Arc::new(|ctx: ProcCtx, args| {
            let response = if args.first().is_some_and(|arg| arg == "auth") {
                "fixture-only\n"
            } else if args.iter().any(|arg| arg.contains("/check-runs?")) {
                "[{\"check_runs\":[]}]"
            } else {
                ctx.exit(2);
                return;
            };
            ctx.write_out(response.as_bytes()).unwrap();
            ctx.exit(0);
        }),
    );
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        git: Some((git, env)),
        refresh_pause: None,
    });
    let lifetime = machine.another_instance().lifetime;
    let (send, receive) = sync_channel(1);
    let thread = thread::spawn(move || {
        run_service(
            platform,
            Options::default(),
            ipc::default_limits(),
            Some(vec![Ipv4Addr::LOCALHOST]),
            |service| send.send(service.clone()).unwrap(),
        )
    });
    let core = Core {
        service: receive.recv_timeout(BOUND).unwrap(),
        running: Running::new(lifetime, thread),
        machine,
        root,
    };
    let mut owner = core.owner(&FEATURES).await;
    owner.ready().await;
    let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
    let db = Connection::open(core.database()).unwrap();
    Repo {
        core,
        path,
        db,
        project,
        principal,
        pm,
        worker,
        reviewer,
        base,
        jobs,
    }
}

/// Event: the first of two sections of a report is approved, nobody has the second one, and the
/// PM asks for another look at the first with a plan that names it alone.
#[test]
fn a_new_plan_for_a_report_cannot_leave_out_a_section_that_nobody_approved() {
    run(async {
        for reopened in [false, true] {
            let repo = Repo::new().await;
            let id = report_task(&repo);
            let report = hand_in(&repo, &id, "Two-part report");
            let first = section("a", "First section");
            let second = section("b", "Second section");
            dispatch(&repo, &id, "a", Some(json!([first, second]))).unwrap();
            approve_report(&repo, &id, &report);

            let refused = dispatch(&repo, &id, "a", Some(json!([first]))).unwrap_err();
            assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
            assert_eq!(refused.details["pointer"], "/args/review_plan");
            assert!(
                refused.message.contains("Second section"),
                "{}",
                refused.message
            );
            assert_parts_pending(&repo, &id);
            if !reopened {
                dispatch(&repo, &id, "b", None).unwrap();
                approve_report(&repo, &id, &report);
                assert_merges(&repo, &id);
                continue;
            }
            // The hold and the plan come from the store and not from the core that wrote them.
            let repo = reopen(repo, |_| {}).await;
            assert_parts_pending(&repo, &id);
            // The roles of before the restart have no running terminal. The person gives the
            // parts out to a reviewer that started after it.
            let owner = Caller::Owner;
            let reader = running_role(&repo.db, &repo.project, "second-reader", "reviewer");
            let refused =
                dispatch_as(&repo, &owner, &reader, &id, "a", Some(json!([first]))).unwrap_err();
            assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
            assert_eq!(refused.details["pointer"], "/args/review_plan");
            assert!(
                refused.message.contains("Second section"),
                "{}",
                refused.message
            );
            assert_parts_pending(&repo, &id);
            dispatch_as(&repo, &owner, &reader, &id, "b", None).unwrap();
            approve_report_as(&repo, &reader, &id, &report);
            assert_merges(&repo, &id);
        }
    });
}

/// Event: the first section is approved, and the next plan keeps the id of the second section
/// for other material, which nobody has read either.
async fn a_part_worded_anew_is_refused(changed: bool) {
    let repo = Repo::new().await;
    let id = report_task(&repo);
    let report = hand_in(&repo, &id, "Two-part report");
    let first = section("a", "First section");
    let second = section("b", "Second section");
    dispatch(&repo, &id, "a", Some(json!([first, second]))).unwrap();
    approve_report(&repo, &id, &report);
    if changed {
        assert_ne!(
            hand_in(&repo, &id, "Two-part report, second version"),
            report
        );
    }

    let appendix = section("b", "Appendix");
    let refused = dispatch(&repo, &id, "a", Some(json!([first, appendix]))).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
    assert_eq!(refused.details["pointer"], "/args/review_plan");
    assert!(
        refused.message.contains("Second section"),
        "{}",
        refused.message
    );
    assert_parts_pending(&repo, &id);
    if !changed {
        // The part is free in the round that stands, and the plan of that round is set.
        let joined = dispatch(&repo, &id, "b", Some(json!([appendix]))).unwrap_err();
        assert_eq!(joined.code, ErrorCode::InvalidArgument, "{joined:?}");
        assert_eq!(joined.details["pointer"], "/args/review_plan");
        assert_parts_pending(&repo, &id);
    }
}

#[test]
fn a_part_of_a_report_is_not_met_by_other_words_under_its_id() {
    run(a_part_worded_anew_is_refused(false));
}

#[test]
fn a_part_of_a_changed_report_is_not_met_by_other_words_under_its_id() {
    run(a_part_worded_anew_is_refused(true));
}

/// Event: both sections are approved, and the worker hands the report in once more with the same
/// text. It is another report with the same digest. The merge asks for a new round, and a close
/// without a merge says the same.
#[test]
fn a_report_handed_in_again_is_not_accepted_by_the_parts_of_the_one_before() {
    run(async {
        let repo = Repo::new().await;
        let id = report_task(&repo);
        let report = hand_in(&repo, &id, "Two-part report");
        let plan = json!([
            section("a", "First section"),
            section("b", "Second section")
        ]);
        dispatch(&repo, &id, "a", Some(plan)).unwrap();
        approve_report(&repo, &id, &report);
        dispatch(&repo, &id, "b", None).unwrap();
        approve_report(&repo, &id, &report);
        assert_ne!(hand_in(&repo, &id, "Two-part report"), report);

        assert_refused(&repo, &id, "stale");
        close(&repo, &id, "abandoned").unwrap();
        assert_accepted(&repo, &id, None, "approve", "handed in again");
    });
}

/// Event: a whole review approves the report, a split follows and is called off, and the worker
/// hands the report in once more with the same text. The whole approval was for the report
/// before it.
#[test]
fn a_report_handed_in_again_is_not_accepted_by_a_whole_approval_before_a_called_off_split() {
    run(async {
        let repo = Repo::new().await;
        let id = report_task(&repo);
        let report = hand_in(&repo, &id, "Two-part report");
        repo.call(
            &repo.pm,
            "task.dispatch",
            json!({
                "task_id":id, "purpose":"review",
                "to":crate::tasks::caller_holder(&repo.reviewer),
            }),
        )
        .unwrap();
        approve_report(&repo, &id, &report);
        let plan = json!([
            section("a", "First section"),
            section("b", "Second section")
        ]);
        let given = dispatch(&repo, &id, "a", Some(plan)).unwrap();
        approve_report(&repo, &id, &report);
        repo.call(
            &Caller::Owner,
            "task.recall",
            json!({
                "assignment_id":given["assignment_id"],
                "why":"No split after all", "split_round":true
            }),
        )
        .unwrap();
        // For the report that was read, the whole approval counts again.
        let check = repo.check(&[&id]);
        let state = review_item(&check)["state"].clone();
        assert!(
            !matches!(state.as_str(), Some("fail" | "pending")),
            "{check}"
        );
        assert_ne!(hand_in(&repo, &id, "Two-part report"), report);

        assert_refused(&repo, &id, "none");
        close(&repo, &id, "abandoned").unwrap();
        assert_accepted(&repo, &id, None, "approve", "handed in again");
    });
}

/// Event: the same, and the worker hands in a second version before the PM asks again. No
/// approval is carried to another version, so the second section would be lost just the same.
#[test]
fn a_changed_report_keeps_every_declared_section_in_the_next_plan() {
    run(async {
        let repo = Repo::new().await;
        let id = report_task(&repo);
        let report = hand_in(&repo, &id, "Two-part report");
        let first = section("a", "First section");
        let second = section("b", "Second section");
        dispatch(&repo, &id, "a", Some(json!([first, second]))).unwrap();
        approve_report(&repo, &id, &report);
        let changed = hand_in(&repo, &id, "Two-part report, second version");
        assert_ne!(changed, report);

        let refused = dispatch(&repo, &id, "a", Some(json!([first]))).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
        assert_eq!(refused.details["pointer"], "/args/review_plan");
        assert!(
            refused.message.contains("Second section"),
            "{}",
            refused.message
        );
        assert_parts_pending(&repo, &id);

        // Both sections are read again in the new version.
        dispatch(&repo, &id, "a", Some(json!([first, second]))).unwrap();
        approve_report(&repo, &id, &changed);
        assert_parts_pending(&repo, &id);
        dispatch(&repo, &id, "b", None).unwrap();
        approve_report(&repo, &id, &changed);
        assert_merges(&repo, &id);
    });
}

/// What a closed task says of who accepted it: in its stored close, and in the review line of
/// its page and of its row. The last verdict stays what it was.
#[track_caller]
fn assert_accepted(repo: &Repo, id: &str, by: Option<&str>, verdict: &str, scene: &str) {
    let closed = page(repo, id);
    assert_eq!(closed["close"]["verdict"], verdict, "{scene}");
    let missing = closed["close"]["missing"].as_array().unwrap();
    assert_eq!(
        missing.contains(&json!("accepted")),
        by.is_none(),
        "{scene}: {missing:?}"
    );
    let stored = &closed["close"]["accepted"];
    match by {
        Some(receipt) => {
            assert_eq!(stored["by"], "review", "{scene}");
            assert_eq!(stored["receipt_id"], receipt, "{scene}");
        }
        None => assert!(stored.is_null(), "{scene}: {stored}"),
    }
    for read in [closed, row(repo, id)] {
        let review = &read["review"];
        assert_eq!(review["covers"], by.is_some(), "{scene}: {review}");
        assert_eq!(review["accepted_by"].is_null(), by.is_none(), "{scene}");
    }
}

/// Event: one of two sections is approved, and the task is given up.
#[test]
fn a_close_without_a_merge_takes_a_report_as_accepted_only_when_every_part_approved() {
    run(async {
        for outcome in ["abandoned", "superseded", "unknown"] {
            for every_part in [false, true] {
                let repo = Repo::new().await;
                let id = report_task(&repo);
                let report = hand_in(&repo, &id, "Two-part report");
                let plan = json!([
                    section("a", "First section"),
                    section("b", "Second section")
                ]);
                dispatch(&repo, &id, "a", Some(plan)).unwrap();
                let mut last = approve_report(&repo, &id, &report);
                if every_part {
                    dispatch(&repo, &id, "b", None).unwrap();
                    last = approve_report(&repo, &id, &report);
                }
                close(&repo, &id, outcome).unwrap();
                let by = every_part.then_some(last.as_str());
                let scene = format!("{outcome}, {every_part}");
                assert_accepted(&repo, &id, by, "approve", &scene);
            }
        }
    });
}

/// The same for a commit. A split that the person called off gives the whole approval from
/// before it back, when there is one for the same head. A close reads no Git files, so parts
/// that stand on a later head only through the lead's verification of a fix accept nothing here,
/// though a merge would take them.
#[test]
fn a_close_without_a_merge_takes_a_commit_as_accepted_only_when_every_part_approved() {
    run(async {
        for scene in [
            "one part",
            "every part",
            "called off",
            "called off after a whole approval",
            "verified on a newer head",
        ] {
            let repo = Repo::new().await;
            repo.commit("a.txt", "a", "Implement part A");
            let head = repo.commit("b.txt", "b", "Implement part B");
            let (id, _) = repo.task(None);
            repo.no_ci();
            let whole = (scene == "called off after a whole approval")
                .then(|| repo.review(&id, &head, "approve", "Read a.txt and b.txt"));
            let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
            let given = dispatch(&repo, &id, "a", Some(plan)).unwrap();
            let mut last = submit(&repo, &id, &head, "a.txt", false);
            let mut verdict = "approve";
            match scene {
                "every part" => {
                    dispatch(&repo, &id, "b", None).unwrap();
                    last = submit(&repo, &id, &head, "b.txt", false);
                }
                "called off" | "called off after a whole approval" => {
                    repo.call(
                        &Caller::Owner,
                        "task.recall",
                        json!({
                            "assignment_id":given["assignment_id"],
                            "why":"No split after all", "split_round":true
                        }),
                    )
                    .unwrap();
                }
                "verified on a newer head" => {
                    dispatch(&repo, &id, "b", None).unwrap();
                    let changes = submit(&repo, &id, &head, "b.txt", true);
                    let fixed = repo.commit("b.txt", "b fixed", "Fix part B");
                    repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":fixed}))
                        .unwrap();
                    repo.call(
                        &repo.pm,
                        "review.resolve",
                        json!({"task_id":id,"finding":"F2.1","action":"fixed","ref":fixed}),
                    )
                    .unwrap();
                    repo.call(
                        &repo.pm,
                        "review.verify_fix",
                        json!({
                            "task_id":id, "review_id":changes,
                            "of":{"kind":"commit","head":fixed},
                            "cause":"findings", "report":"Verified the fix of part B"
                        }),
                    )
                    .unwrap();
                    // The merge check reads the files, and lets it through.
                    let check = repo.check(&[&id]);
                    let state = review_item(&check)["state"].clone();
                    assert!(
                        !matches!(state.as_str(), Some("fail" | "pending")),
                        "{check}"
                    );
                    verdict = "changes";
                }
                _ => {}
            }
            close(&repo, &id, "abandoned").unwrap();
            let by = match scene {
                "every part" => Some(last.as_str()),
                "called off after a whole approval" => whole.as_deref(),
                _ => None,
            };
            assert_accepted(&repo, &id, by, verdict, scene);
        }
    });
}

/// Event: the task is given up while a reviewer has it and has not answered.
#[test]
fn a_close_counts_only_the_review_rounds_that_somebody_answered() {
    run(async {
        for scene in [
            "nobody answered",
            "one answered and one not",
            "one part answered and one not",
        ] {
            let repo = Repo::new().await;
            repo.commit("a.txt", "a", "Implement part A");
            let head = repo.commit("b.txt", "b", "Implement part B");
            let (id, _) = repo.task(None);
            repo.no_ci();
            repo.call(
                &Caller::Owner,
                "task.update",
                json!({"task_id":id,"max_review_rounds":2}),
            )
            .unwrap();
            let ask = || {
                repo.call(
                    &repo.pm,
                    "task.dispatch",
                    json!({
                        "task_id":id, "purpose":"review",
                        "to":crate::tasks::caller_holder(&repo.reviewer),
                    }),
                )
                .unwrap();
            };
            let answered = match scene {
                "nobody answered" => {
                    ask();
                    Value::Null
                }
                "one answered and one not" => {
                    ask();
                    submit(&repo, &id, &head, "a.txt and b.txt", false);
                    ask();
                    json!(1)
                }
                _ => {
                    let plan = json!([part("a", "Part A", "a.txt"), part("b", "Part B", "b.txt")]);
                    dispatch(&repo, &id, "a", Some(plan)).unwrap();
                    submit(&repo, &id, &head, "a.txt", false);
                    dispatch(&repo, &id, "b", None).unwrap();
                    json!(1)
                }
            };
            close(&repo, &id, "abandoned").unwrap();
            let closed = page(&repo, &id);
            assert_eq!(closed["close"]["reviews"], answered, "{scene}");
            if answered.is_null() {
                assert!(closed["review"].is_null(), "{scene}: {}", closed["review"]);
            } else {
                assert_eq!(closed["review"]["rounds_used"], answered, "{scene}");
            }

            repo.call(
                &Caller::Owner,
                "task.reopen",
                json!({"task_id":id,"why":"Taken up again"}),
            )
            .unwrap();
            let earlier = page(&repo, &id)["earlier_closes"][0].clone();
            assert_eq!(earlier["outcome"], "abandoned", "{scene}");
            assert_eq!(earlier["reviews"], answered, "{scene}");
        }
    });
}

/// The list and the page say the same of the task's review and of its step.
#[track_caller]
fn assert_same_in_list_and_page(repo: &Repo, id: &str, stage: &str) -> Value {
    let (listed, opened) = (row(repo, id), page(repo, id));
    assert_eq!(listed["review"], opened["review"], "{stage}");
    assert_eq!(listed["step"], opened["step"], "{stage}");
    opened
}

/// Event: the PM gives the first review of a task out and looks at the board and at the task.
#[test]
fn the_list_and_the_page_agree_on_a_review_from_its_first_minute() {
    run(async {
        let ask = |repo: &Repo, id: &str| {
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
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement work");
        let (id, head) = repo.task(None);
        repo.no_ci();

        let given = ask(&repo, &id);
        let running = assert_same_in_list_and_page(&repo, &id, "before the first answer");
        assert_eq!(running["step"], "review");
        assert_eq!(
            running["review"]["hold"]["reviewer"]["assignment_id"],
            given["assignment_id"]
        );
        repo.call(
            &repo.pm,
            "task.recall",
            json!({"assignment_id":given["assignment_id"],"why":"Review request withdrawn"}),
        )
        .unwrap();
        let recalled = assert_same_in_list_and_page(&repo, &id, "after a recall");
        assert!(recalled["review"].is_null(), "{}", recalled["review"]);
        ask(&repo, &id);
        submit(&repo, &id, &head, "a.txt", false);
        let answered = assert_same_in_list_and_page(&repo, &id, "after an answer");
        assert_eq!(answered["review"]["verdict"], "approve");
        close(&repo, &id, "abandoned").unwrap();
        let closed = assert_same_in_list_and_page(&repo, &id, "closed");
        assert_eq!(closed["review"]["rounds_used"], 1);

        // A review that was running when the store went to step 51 has no slot.
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement work");
        let (id, _) = repo.task(None);
        repo.no_ci();
        let given = ask(&repo, &id);
        repo.db
            .execute(
                "UPDATE task_assignments SET review_slot = NULL WHERE id = ?1",
                [given["assignment_id"].as_str().unwrap()],
            )
            .unwrap();
        let running = assert_same_in_list_and_page(&repo, &id, "a review from before step 51");
        assert_eq!(
            running["review"]["hold"]["reviewer"]["assignment_id"],
            given["assignment_id"]
        );
    });
}

/// Event: a task was approved on the release before review parts, the update installs step 51,
/// and the person merges on that approval.
#[test]
fn an_approval_from_before_step_51_still_merges_the_task() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("a.txt", "a", "Implement work");
        let (id, head) = repo.task(None);
        repo.no_ci();
        let receipt = repo.review(&id, &head, "approve", "Read a.txt");

        let repo = reopen(repo, |db| {
            // The store as step 50 left it: an assignment has no column for its part.
            db.execute_batch(
                "DROP TABLE spending_charges;
                 DROP TABLE spending_holds;
                 DROP TABLE account_spending;
                 ALTER TABLE accounts DROP COLUMN key_binding;
                 ALTER TABLE task_assignments DROP COLUMN review_slot;
                 ALTER TABLE generations DROP COLUMN session_end_proof;
                 PRAGMA user_version = 50;",
            )
            .unwrap();
        })
        .await;
        let read = |sql: &str| -> i64 { repo.db.query_row(sql, [], |row| row.get(0)).unwrap() };
        assert_eq!(read("PRAGMA user_version"), 54);
        assert_eq!(
            read("SELECT count(*) FROM task_assignments WHERE review_slot IS NOT NULL"),
            0
        );

        let check = repo.check(&[&id]);
        assert_eq!(check["ready"], true, "{check}");
        assert_eq!(check["members"][0]["covered_by"][0]["receipt_id"], receipt);
        assert_eq!(page(&repo, &id)["review"]["rounds_used"], 1);
        let approved = repo
            .call(
                &Caller::Owner,
                "merge.approve",
                json!({
                    "project_id":repo.project, "integration_head":head,
                    "members":[{"task_id":id,"head":head}]
                }),
            )
            .unwrap();
        repo.move_target(&head);
        repo.call(
            &Caller::Owner,
            "merge.record",
            json!({
                "project_id":repo.project, "receipt_id":approved["receipt"]["id"],
                "commit":head, "accept_unverified":false
            }),
        )
        .unwrap();
        let merged = page(&repo, &id);
        assert_eq!(merged["close"]["outcome"], "merged");
        assert_eq!(merged["close"]["reviews"], 1);
        assert_eq!(merged["merge"]["commit"], head);
    });
}
