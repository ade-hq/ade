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
        let closed = planned(&mut owner, &project).await;
        let closed_args = json!({"project_id":project, "sprint_id":closed});
        let completed_preview =
            json!({"project_id":project,"sprint_id":closed,"destination_id":null});
        let mut args = completed_preview.clone();
        args["preview_token"] = json!("0".repeat(64));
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
            .request("sprint.preview", completed_preview, None)
            .await;
        args["preview_token"] = result(&preview)["preview_token"].clone();
        result(&write(&mut owner, "sprint.complete", args.clone()).await);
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
        for impossible in [&missing, &foreign, &sprint, &closed] {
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
        let _pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let worker_holder = super::super::caller_holder(&worker).unwrap();
        let sprint = planned(&mut owner, &project).await;
        let start = json!({"project_id":project,"sprint_id":sprint});
        let worker_error = core
            .service
            .dispatch_granted_as(
                &worker,
                &mail::principal(&core, &worker),
                json!({"t":"req","id":1,"op":"sprint.start","op_id":Uuid::now_v7(),"args":start}),
            )
            .unwrap_err();
        assert_eq!(worker_error.code, ErrorCode::PermissionDenied);
        result(&write(&mut owner, "sprint.start", start).await);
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
        let preview = owner.request("sprint.preview", args.clone(), None).await;
        args["preview_token"] = result(&preview)["preview_token"].clone();
        result(&write(&mut owner, "sprint.complete", args).await);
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
