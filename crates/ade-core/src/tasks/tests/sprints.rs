use super::*;

async fn write(client: &mut Client, op: &str, args: Value) -> Value {
    client.request(op, args, Some(Uuid::now_v7())).await
}

async fn planned(client: &mut Client, project: &str) -> Value {
    let reply = write(
        client,
        "sprint.create",
        json!({"project_id":project,
        "name":"December work","start_date":"2026-12-15","end_date":"2026-12-22","goal":""}),
    )
    .await;
    result(&reply)["sprint"]["id"].clone()
}

fn rejected(reply: &Value, code: &str, detail: &str, reason: &str) {
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(reply["error"]["code"], code, "{reply}");
    assert_eq!(reply["error"]["details"][detail], reason, "{reply}");
}

fn as_role(
    core: &Core,
    caller: &Caller,
    op: &str,
    args: Value,
) -> Result<JsonObject, super::super::TaskFault> {
    let mut request = json!({"t":"req","id":1,"op":op,"args":args});
    if op != "sprint.preview" {
        request["op_id"] = json!(Uuid::now_v7());
    }
    core.service
        .dispatch_granted_as(caller, &mail::principal(core, caller), request)
}

async fn next_board_change(client: &mut Client) -> Value {
    timeout(BOUND, async {
        loop {
            let event = client.read().await;
            // Creating a task can also notify its planner on this subscription.
            if event["name"] != "mail.updated" {
                return event;
            }
        }
    })
    .await
    .expect("timed out waiting for a board change")
}

#[test]
fn sprint_changes_from_a_cli_planner_reach_the_project_subscriber() {
    run(async {
        let core = Core::start();
        let mut board = core.owner(&FEATURES).await;
        board.ready().await;
        let project = core.seed_project("shop");
        let other = core.seed_project("other");
        let db = Connection::open(core.database()).unwrap();
        let (_, proof) = mail::approved_session(&db, &project, "planner", "pm");
        let mut planner = mail::cli(&core, &proof).await;
        let mut other_owner = core.owner(&FEATURES).await;
        other_owner.ready().await;
        let subscribed = board
            .request(
                "events.subscribe",
                json!({"topics":["tasks"],"project_id":project}),
                None,
            )
            .await;
        planned(&mut other_owner, &other).await;
        let sprint = planned(&mut planner, &project).await;
        let created = next_board_change(&mut board).await;
        assert_eq!(created["name"], "sprint.changed");
        assert_eq!(created["sub"], result(&subscribed)["sub"]);
        assert_eq!(
            created["data"],
            json!({"project_id":project,"sprint_id":sprint,"action":"created"})
        );

        let patch = json!({"project_id":project,"sprint_id":sprint,"patch":{"name":"Release"}});
        let op_id = Uuid::now_v7();
        let updated = planner
            .request("sprint.update", patch.clone(), Some(op_id))
            .await;
        assert_eq!(result(&updated)["sprint"]["name"], "Release");
        let event = next_board_change(&mut board).await;
        assert_eq!(event["name"], "sprint.changed");
        assert_eq!(event["data"]["action"], "updated");
        assert_eq!(event["data"]["sprint_id"], sprint);
        let replay = planner.request("sprint.update", patch, Some(op_id)).await;
        assert_eq!(result(&updated), result(&replay));

        let start = json!({"project_id":project,"sprint_id":sprint});
        result(&write(&mut planner, "sprint.start", start).await);
        let started = next_board_change(&mut board).await;
        assert_eq!(started["name"], "sprint.changed");
        assert_eq!(started["data"]["action"], "started");

        let card = write(
            &mut other_owner,
            "task.create",
            json!({"project_id":project,"title":"Ship the board","kind":"routine","board":{"sprint_id":sprint}}),
        ).await;
        let card_id = &result(&card)["task"]["id"];
        assert_eq!(next_board_change(&mut board).await["name"], "task.updated");
        let assigned = next_board_change(&mut board).await;
        assert_eq!(assigned["name"], "sprint.membership_changed");
        assert_eq!(assigned["data"]["project_id"], project);

        for destination in [Value::Null, sprint.clone()] {
            let updated = write(
                &mut other_owner,
                "task.update",
                json!({"task_id":card_id,"board":{"sprint_id":destination}}),
            )
            .await;
            assert_eq!(result(&updated)["task"]["board"]["sprint_id"], destination);
            assert_eq!(next_board_change(&mut board).await["name"], "task.updated");
            assert_eq!(
                next_board_change(&mut board).await["name"],
                "sprint.membership_changed"
            );
        }

        let mut completion = json!({"project_id":project,"sprint_id":sprint,"destination_id":null});
        let preview = planner
            .request("sprint.preview", completion.clone(), None)
            .await;
        completion["preview_token"] = result(&preview)["preview_token"].clone();
        result(&write(&mut planner, "sprint.complete", completion).await);
        let moved = next_board_change(&mut board).await;
        assert_eq!(moved["name"], "task.updated");
        assert_eq!(&moved["data"]["task"]["id"], card_id);
        assert_eq!(moved["data"]["task"]["board"]["sprint_id"], Value::Null);
        let completed = next_board_change(&mut board).await;
        assert_eq!(completed["name"], "sprint.changed");
        assert_eq!(completed["data"]["action"], "completed");
        assert_eq!(
            next_board_change(&mut board).await["name"],
            "sprint.membership_changed"
        );
    });
}

#[test]
fn sprint_preview_includes_staying_cards_outside_the_task_page() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let sprint = planned(&mut owner, &project).await;
        result(
            &write(
                &mut owner,
                "sprint.start",
                json!({"project_id":project,"sprint_id":sprint}),
            )
            .await,
        );
        let mut expected = Vec::new();
        for (status, reason, title) in [
            ("done", "done", "Published the changelog"),
            ("todo", "archived", "Keep the original draft"),
        ] {
            let reply = write(
                &mut owner,
                "task.create",
                json!({"project_id":project,"title":title,"kind":"routine","board":{"sprint_id":sprint,"status":status}}),
            ).await;
            let task = &result(&reply)["task"];
            if reason == "archived" {
                result(&write(&mut owner, "task.archive", json!({"task_id":task["id"]})).await);
            }
            expected.push(json!({"task_id":task["id"],"key":task["key"],"title":title,"status":status,"reason":reason}));
        }
        let page = owner
            .request(
                "task.list",
                json!({"project_id":project,"limit":1,"board":{"archived":false}}),
                None,
            )
            .await;
        assert_eq!(result(&page)["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(result(&page)["tasks"][0]["id"], expected[0]["task_id"]);
        let preview = owner
            .request(
                "sprint.preview",
                json!({"project_id":project,"sprint_id":sprint,"destination_id":null}),
                None,
            )
            .await;
        let preview = result(&preview);
        assert_eq!(preview["tasks"], json!([]));
        assert_eq!(preview["staying"], json!(expected));
    });
}

#[test]
fn sprint_membership_and_completion_refuse_invalid_sources_and_targets() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let other = core.seed_project("other");
        let sprint = planned(&mut owner, &project).await;
        let foreign = planned(&mut owner, &other).await;
        let foreign_planned = planned(&mut owner, &other).await;
        let closed = planned(&mut owner, &project).await;
        let destination = planned(&mut owner, &project).await;
        let db = Connection::open(core.database()).unwrap();
        let (_, proof) = mail::approved_session(&db, &project, "planner", "pm");
        let mut planner = mail::cli(&core, &proof).await;
        let closed_args = json!({"project_id":project, "sprint_id":closed});
        let completed_preview =
            json!({"project_id":project,"sprint_id":closed,"destination_id":null});
        let mut args = completed_preview.clone();
        args["preview_token"] = json!("0".repeat(64));
        rejected(
            &owner
                .request("sprint.preview", completed_preview.clone(), None)
                .await,
            "conflict",
            "reason",
            "sprint_not_active",
        );
        rejected(
            &write(&mut owner, "sprint.complete", args.clone()).await,
            "conflict",
            "reason",
            "sprint_not_active",
        );
        result(&write(&mut owner, "sprint.start", closed_args.clone()).await);
        // The active-sprint limit is per project.
        result(
            &write(
                &mut owner,
                "sprint.start",
                json!({"project_id":other,"sprint_id":foreign}),
            )
            .await,
        );
        let preview = owner
            .request("sprint.preview", completed_preview.clone(), None)
            .await;
        args["preview_token"] = result(&preview)["preview_token"].clone();
        result(&write(&mut owner, "sprint.complete", args.clone()).await);
        rejected(
            &owner
                .request("sprint.preview", completed_preview, None)
                .await,
            "conflict",
            "reason",
            "sprint_not_active",
        );
        rejected(
            &write(&mut owner, "sprint.complete", args).await,
            "conflict",
            "reason",
            "sprint_not_active",
        );
        let mut edit = closed_args.clone();
        edit["patch"] = json!({"name":"Cannot change history"});
        rejected(
            &write(&mut owner, "sprint.update", edit).await,
            "conflict",
            "reason",
            "sprint_completed",
        );

        let created = owner.create(&project, None).await;
        let task = &result(&created)["task"];
        let missing = json!(Uuid::now_v7());
        for source in [&missing, &foreign] {
            let preview = json!({"project_id":project,"sprint_id":source,"destination_id":null});
            let mut complete = preview.clone();
            complete["preview_token"] = json!("0".repeat(64));
            for (op, args, op_id) in [
                ("sprint.preview", preview, None),
                ("sprint.complete", complete, Some(Uuid::now_v7())),
            ] {
                let response = owner.request(op, args.clone(), op_id).await;
                rejected(&response, "not_found", "kind", "sprint");
                let response = planner.request(op, args, op_id).await;
                rejected(&response, "permission_denied", "reason", "outside_scope");
            }
        }
        for (target, code, detail, reason) in [
            (
                &missing,
                "invalid_argument",
                "pointer",
                "/args/board/sprint_id",
            ),
            (
                &foreign,
                "invalid_argument",
                "pointer",
                "/args/board/sprint_id",
            ),
            (&closed, "conflict", "reason", "sprint_completed"),
        ] {
            for (op, args) in [
                (
                    "task.create",
                    json!({"project_id":project,"title":"Blocked task","kind":"routine","board":{"sprint_id":target}}),
                ),
                (
                    "task.update",
                    json!({"task_id":task["id"],"board":{"sprint_id":target}}),
                ),
            ] {
                rejected(&write(&mut owner, op, args).await, code, detail, reason);
            }
        }

        result(
            &write(
                &mut owner,
                "sprint.start",
                json!({"project_id":project,"sprint_id":sprint}),
            )
            .await,
        );
        let valid_preview = owner
            .request(
                "sprint.preview",
                json!({
                    "project_id":project,"sprint_id":sprint,"destination_id":null
                }),
                None,
            )
            .await;
        for impossible in [&missing, &foreign_planned, &sprint, &closed] {
            let mut rollover =
                json!({"project_id":project,"sprint_id":sprint, "destination_id":impossible});
            let reply = owner
                .request("sprint.preview", rollover.clone(), None)
                .await;
            rejected(
                &reply,
                "invalid_argument",
                "pointer",
                "/args/destination_id",
            );
            rollover["preview_token"] = result(&valid_preview)["preview_token"].clone();
            rejected(
                &write(&mut owner, "sprint.complete", rollover).await,
                "invalid_argument",
                "pointer",
                "/args/destination_id",
            );
        }
        let mut rollover =
            json!({"project_id":project,"sprint_id":sprint,"destination_id":destination});
        let preview = owner
            .request("sprint.preview", rollover.clone(), None)
            .await;
        rollover["preview_token"] = result(&preview)["preview_token"].clone();
        // Starting the destination through IPC would require completing the source first.
        // Change only the destination to isolate the completion-time eligibility check.
        assert_eq!(
            db.execute(
                "UPDATE sprints SET record = json_set(record, '$.state', 'completed') WHERE id = ?1",
                [destination.as_str().unwrap()],
            )
            .unwrap(),
            1
        );
        rejected(
            &write(&mut owner, "sprint.complete", rollover).await,
            "invalid_argument",
            "pointer",
            "/args/destination_id",
        );
        let source = owner
            .request(
                "sprint.get",
                json!({"project_id":project,"sprint_id":sprint}),
                None,
            )
            .await;
        assert_eq!(result(&source)["sprint"]["state"], "active");
        rejected(&write(&mut owner, "sprint.create", json!({
            "project_id":project,"name":"Bad date","start_date":"2026-02-30","end_date":"2026-03-05","goal":""
        })).await, "invalid_argument", "pointer", "/args/start_date");
        let unchanged = owner
            .request("task.get", json!({"task":{"task_id":task["id"]}}), None)
            .await;
        assert_eq!(result(&unchanged)["task"]["board"], task["board"]);
    });
}

#[test]
fn sprint_rollover_leaves_a_working_team_task_and_its_assignments_intact() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "lead", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let worker_holder = super::super::caller_holder(&worker).unwrap();
        let sprint = planned(&mut owner, &project).await;
        let start = json!({"project_id":project,"sprint_id":sprint});
        let worker_error = as_role(&core, &worker, "sprint.start", start.clone()).unwrap_err();
        assert_eq!(worker_error.code, ErrorCode::PermissionDenied);
        as_role(&core, &pm, "sprint.start", start).unwrap();
        let created = write(
            &mut owner,
            "task.create",
            json!({
                "project_id":project,"title":"Work in progress","kind":"routine",
                "board":{"sprint_id":sprint,"status":"in_progress","position":30,
                    "assignees":[{"kind":"person","id":Uuid::now_v7()}]},
            }),
        )
        .await;
        let id = &result(&created)["task"]["id"];
        let dispatched = write(
            &mut owner,
            "task.dispatch",
            json!({"task_id":id,"to":worker_holder,"purpose":"work"}),
        )
        .await;
        assert_eq!(
            result(&dispatched)["task"]["holder"]["holder"],
            json!(worker_holder)
        );
        let get = json!({"task":{"task_id":id}});
        let before = owner.request("task.get", get.clone(), None).await;
        let mut args = json!({"project_id":project,"sprint_id":sprint,"destination_id":null});
        let preview = as_role(&core, &pm, "sprint.preview", args.clone()).unwrap();
        assert_eq!(&preview["tasks"][0]["task_id"], id);
        args["preview_token"] = preview["preview_token"].clone();
        as_role(&core, &lead, "sprint.complete", args).unwrap();
        let after = owner.request("task.get", get, None).await;
        let before = &result(&before)["task"];
        let after = &result(&after)["task"];
        for field in ["holder", "state", "status", "step", "assignments"] {
            assert_eq!(&before[field], &after[field], "{field}");
        }
        let mut board = before["board"].clone();
        board["sprint_id"] = Value::Null;
        assert_eq!(after["board"], board);
    });
}

#[test]
fn sprint_completion_keeps_a_card_closed_by_task_execution() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let worker = running_role(&db, &project, "builder", "worker");
        let worker = super::super::caller_holder(&worker).unwrap();
        let sprint = planned(&mut owner, &project).await;
        result(
            &write(
                &mut owner,
                "sprint.start",
                json!({"project_id":project,"sprint_id":sprint}),
            )
            .await,
        );
        let created = write(
            &mut owner,
            "task.create",
            json!({
                "project_id":project,"title":"Ship the draft","kind":"routine",
                "board":{"sprint_id":sprint,"status":"todo"}
            }),
        )
        .await;
        let id = &result(&created)["task"]["id"];
        let dispatched = write(
            &mut owner,
            "task.dispatch",
            json!({"task_id":id,"to":worker,"purpose":"work"}),
        )
        .await;
        assert_eq!(
            result(&dispatched)["task"]["board"]["status"],
            "in_progress"
        );
        let preview_args = json!({"project_id":project,"sprint_id":sprint,"destination_id":null});
        let preview = owner
            .request("sprint.preview", preview_args.clone(), None)
            .await;
        let preview = result(&preview);
        assert_eq!(preview["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(&preview["tasks"][0]["task_id"], id);
        assert_eq!(preview["tasks"][0]["status"], "in_progress");

        let close = json!({"task_id":id,"outcome":"abandoned","withdraw":true});
        let closed = write(&mut owner, "task.close", close.clone()).await;
        assert_eq!(result(&closed)["task"]["board"]["status"], "done");
        let done_preview = owner
            .request("sprint.preview", preview_args.clone(), None)
            .await;
        assert_eq!(result(&done_preview)["tasks"], json!([]));

        let reopened = write(
            &mut owner,
            "task.reopen",
            json!({"task_id":id,"why":"More work on the draft"}),
        )
        .await;
        assert_eq!(result(&reopened)["task"]["board"]["status"], "in_progress");
        let reopened_preview = owner
            .request("sprint.preview", preview_args.clone(), None)
            .await;
        assert_eq!(result(&reopened_preview), preview);
        let closed = write(&mut owner, "task.close", close).await;
        let closed = &result(&closed)["task"];
        assert_eq!(closed["state"], "closed");
        assert_eq!(closed["board"]["status"], "done");
        assert_eq!(closed["board"]["sprint_id"], sprint);

        let mut complete = preview_args;
        complete["preview_token"] = preview["preview_token"].clone();
        let stale = write(&mut owner, "sprint.complete", complete.clone()).await;
        rejected(&stale, "conflict", "reason", "sprint_preview_changed");
        let refreshed = &stale["error"]["details"]["preview"];
        assert_eq!(refreshed, result(&done_preview));
        complete["preview_token"] = refreshed["preview_token"].clone();
        let completed = write(&mut owner, "sprint.complete", complete).await;
        let completed = &result(&completed)["sprint"];
        assert_eq!(completed["state"], "completed");
        let outcome = &completed["outcome"]["tasks"];
        assert_eq!(
            outcome,
            &json!([{
                "task_id":id,"key":closed["key"],"title":"Ship the draft","status":"done",
                "outcome":{"kind":"done"}
            }])
        );
        let after = owner
            .request("task.get", json!({"task":{"task_id":id}}), None)
            .await;
        assert_eq!(result(&after)["task"]["board"], closed["board"]);
        assert_eq!(result(&after)["task"]["state"], "closed");
    });
}

#[test]
fn concurrent_sprint_starts_admit_one_sprint_per_project() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        let mut other_owner = core.owner(&FEATURES).await;
        owner.ready().await;
        other_owner.ready().await;
        let project = core.seed_project("shop");
        let first = planned(&mut owner, &project).await;
        let second = planned(&mut owner, &project).await;
        let (left, right) = tokio::join!(
            write(
                &mut owner,
                "sprint.start",
                json!({"project_id":project,"sprint_id":first})
            ),
            write(
                &mut other_owner,
                "sprint.start",
                json!({"project_id":project,"sprint_id":second})
            ),
        );
        let (accepted, refused) = if left["ok"] == true {
            (left, right)
        } else {
            (right, left)
        };
        let winner = &result(&accepted)["sprint"]["id"];
        rejected(&refused, "conflict", "reason", "sprint_already_active");
        let list = owner
            .request("sprint.list", json!({"project_id":project}), None)
            .await;
        let sprints = result(&list)["sprints"].as_array().unwrap();
        assert_eq!(sprints.len(), 2);
        for sprint in sprints {
            let expected = if &sprint["id"] == winner {
                "active"
            } else {
                "planned"
            };
            assert_eq!(sprint["state"], expected, "{sprint}");
        }
    });
}

#[test]
fn solo_sprint_planning_refuses_unapproved_callers() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let other = core.seed_project("other");
        core.service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[Change::SetAgentMode {
                project: &project,
                mode: AdapterAgentMode::Single,
            }])
            .unwrap();
        let sprint = planned(&mut owner, &project).await;
        let db = Connection::open(core.database()).unwrap();
        let (_, duty_proof) = mail::approved_session(&db, &project, "solo-duty", "duty");
        let (_, foreign_proof) = mail::approved_session(&db, &other, "other-pm", "pm");
        let role = running_role(&db, &project, "planner", "pm");
        let mut duty = mail::cli(&core, &duty_proof).await;
        let mut foreign = mail::cli(&core, &foreign_proof).await;
        let mut outside = core
            .connect(
                Authentication::LocalPeer {
                    pid: Some(std::process::id()),
                    parent: None,
                },
                Some(json!({"scheme":"cli-approval"})),
                &FEATURES,
            )
            .await;
        for (op, args) in [
            (
                "sprint.create",
                json!({"project_id":project,"name":"Blocked","start_date":"2026-12-15","end_date":"2026-12-22","goal":""}),
            ),
            (
                "sprint.update",
                json!({"project_id":project,"sprint_id":sprint,"patch":{"name":"Blocked"}}),
            ),
            (
                "sprint.start",
                json!({"project_id":project,"sprint_id":sprint}),
            ),
            (
                "sprint.preview",
                json!({"project_id":project,"sprint_id":sprint,"destination_id":null}),
            ),
            (
                "sprint.complete",
                json!({"project_id":project,"sprint_id":sprint,"destination_id":null,"preview_token":"0".repeat(64)}),
            ),
        ] {
            for (caller, reason) in [
                (&mut outside, "owner_only"),
                (&mut duty, "not_in_set"),
                (&mut foreign, "outside_scope"),
            ] {
                let op_id = (op != "sprint.preview").then(Uuid::now_v7);
                let response = caller.request(op, args.clone(), op_id).await;
                rejected(&response, "permission_denied", "reason", reason);
            }
            let error = as_role(&core, &role, op, args).unwrap_err();
            assert_eq!(error.code, ErrorCode::Conflict, "{op}: {error:?}");
            assert_eq!(
                error.details["reason"], "single_agent_project",
                "{op}: {error:?}"
            );
        }
    });
}
