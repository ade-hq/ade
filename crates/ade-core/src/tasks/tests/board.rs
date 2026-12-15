use super::{
    mail::{approved_session, cli, principal},
    *,
};

fn welcome_has(client: &Client, op: &str) -> bool {
    client.welcome["grants"]
        .as_array()
        .unwrap()
        .iter()
        .any(|grant| {
            grant["ops"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item == op)
        })
}

fn write_as(
    core: &Core,
    caller: &Caller,
    op: &str,
    args: Value,
) -> Result<JsonObject, crate::tasks::TaskFault> {
    core.service.dispatch_granted_as(
        caller,
        &principal(core, caller),
        json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
    )
}

#[test]
fn solo_board_writes_require_the_owner_or_a_local_planning_session() {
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
        let db = Connection::open(core.database()).unwrap();
        let (_, pm_proof) = approved_session(&db, &project, "solo-pm", "pm");
        let (_, lead_proof) = approved_session(&db, &project, "solo-lead", "lead");
        let (_, duty_proof) = approved_session(&db, &project, "solo-duty", "duty");
        let (_, other_proof) = approved_session(&db, &other, "other-pm", "pm");
        let role = running_role(&db, &project, "planner", "pm");
        let mut pm = cli(&core, &pm_proof).await;
        let mut lead = cli(&core, &lead_proof).await;
        let mut duty = cli(&core, &duty_proof).await;
        let mut other_pm = cli(&core, &other_proof).await;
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
        for planner in [&pm, &lead] {
            assert!(
                planner.welcome["grants"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|grant| {
                        grant["scope"] == json!({"kind":"project","project_id":project})
                            && grant["ops"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|op| op == "task.update")
                    }),
                "{}",
                planner.welcome
            );
            assert!(!welcome_has(planner, "task.dispatch"));
            assert!(!welcome_has(planner, "task.close"));
        }
        for reader in [&outside, &duty, &other_pm] {
            assert!(!welcome_has(reader, "task.update"));
        }

        let created = owner.create(&project, None).await;
        let task = &result(&created)["task"];
        let id = &task["id"];
        assert!(task["holder"].is_null());
        let read = outside
            .request("task.list", json!({"project_id":project}), None)
            .await;
        assert_eq!(&result(&read)["tasks"][0]["id"], id);
        let read = outside
            .request("task.get", json!({"task":{"task_id":id}}), None)
            .await;
        assert_eq!(&result(&read)["task"]["id"], id);
        let read = outside
            .request("task.events", json!({"task_id":id}), None)
            .await;
        assert_eq!(&result(&read)["events"][0]["task_id"], id);

        for (op, args) in [
            (
                "task.create",
                json!({"project_id":project,"kind":"routine","title":"Blocked create"}),
            ),
            (
                "task.update",
                json!({"task_id":id,"board":{"status":"done"}}),
            ),
            (
                "task.comment",
                json!({"task_id":id,"body":"Blocked comment"}),
            ),
            ("task.archive", json!({"task_id":id})),
        ] {
            for (caller, reason) in [
                (&mut outside, "owner_only"),
                (&mut duty, "not_in_set"),
                (&mut other_pm, "outside_scope"),
            ] {
                let response = caller.request(op, args.clone(), Some(Uuid::now_v7())).await;
                assert_eq!(
                    response["error"]["code"], "permission_denied",
                    "{op}: {response}"
                );
                assert_eq!(
                    response["error"]["details"]["reason"], reason,
                    "{op}: {response}"
                );
            }
            let error = write_as(&core, &role, op, args).unwrap_err();
            assert_eq!(error.code, ErrorCode::Conflict, "{op}: {error:?}");
            assert_eq!(
                error.details["reason"], "single_agent_project",
                "{op}: {error:?}"
            );
        }

        let dispatch_target = super::super::caller_holder(&role).unwrap();
        for (op, args) in [
            ("task.update", json!({"task_id":id,"head":"a".repeat(40)})),
            (
                "task.dispatch",
                json!({"task_id":id,"to":dispatch_target,"purpose":"work"}),
            ),
            ("task.close", json!({"task_id":id,"outcome":"abandoned"})),
        ] {
            let response = owner.request(op, args.clone(), Some(Uuid::now_v7())).await;
            assert_eq!(response["error"]["code"], "conflict", "{op}: {response}");
            assert_eq!(
                response["error"]["details"]["reason"], "single_agent_project",
                "{op}: {response}"
            );
            let response = pm.request(op, args, Some(Uuid::now_v7())).await;
            assert_eq!(
                response["error"]["code"], "permission_denied",
                "{op}: {response}"
            );
            assert_eq!(
                response["error"]["details"]["reason"], "outside_scope",
                "{op}: {response}"
            );
        }

        let pm_task = pm.create(&project, None).await;
        let lead_task = lead.create(&project, None).await;
        for (caller, target) in [
            (&mut owner, &result(&pm_task)["task"]["id"]),
            (&mut pm, &result(&lead_task)["task"]["id"]),
            (&mut lead, id),
        ] {
            let update = caller
                .request(
                    "task.update",
                    json!({"task_id":target,"board":{"status":"todo"}}),
                    Some(Uuid::now_v7()),
                )
                .await;
            assert_eq!(result(&update)["task"]["board"]["status"], "todo");
            let comment = caller
                .request(
                    "task.comment",
                    json!({"task_id":target,"body":"Planning note"}),
                    Some(Uuid::now_v7()),
                )
                .await;
            assert_eq!(&result(&comment)["task"]["id"], target);
            let archive = caller
                .request(
                    "task.archive",
                    json!({"task_id":target}),
                    Some(Uuid::now_v7()),
                )
                .await;
            assert!(result(&archive)["task"]["board"]["archived_at"].is_string());
        }
    });
}

#[test]
fn team_board_edits_preserve_the_live_assignment_chain_and_grants() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let _pm = running_role(&db, &project, "planner", "pm");
        let holder = running_role(&db, &project, "builder", "worker");
        let worker = running_role(&db, &project, "other-builder", "worker");
        let lead = running_role(&db, &project, "other-lead", "lead");
        let holder_target = super::super::caller_holder(&holder).unwrap();
        let created = owner.create(&project, None).await;
        let id = &result(&created)["task"]["id"];
        let dispatched = owner
            .request(
                "task.dispatch",
                json!({"task_id":id,"to":holder_target,"purpose":"work"}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(
            result(&dispatched)["task"]["holder"]["holder"],
            json!(holder_target)
        );

        let get = json!({"task":{"task_id":id}});
        let before = owner.request("task.get", get.clone(), None).await;
        let baseline = &result(&before)["task"];
        assert_eq!(baseline["state"], "open");
        assert_eq!(baseline["step"], "worker");
        assert_eq!(baseline["status"], "working");
        assert_eq!(baseline["assignments"].as_array().unwrap().len(), 2);
        assert!(
            baseline["assignments"]
                .as_array()
                .unwrap()
                .iter()
                .all(|a| a["state"] == "open")
        );
        let assert_unchanged = |after: &Value| {
            for field in ["state", "step", "status", "holder", "assignments"] {
                assert_eq!(&after[field], &baseline[field], "{field}");
            }

            for caller in [&worker, &lead] {
                for (op, args) in [
                    (
                        "task.update",
                        json!({"task_id":id,"board":{"status":"todo"}}),
                    ),
                    (
                        "task.return",
                        json!({"task_id":id,"result":"blocked","summary":"Waiting"}),
                    ),
                    (
                        "task.dispatch",
                        json!({"task_id":id,"to":holder_target,"purpose":"work"}),
                    ),
                ] {
                    let error = write_as(&core, caller, op, args).unwrap_err();
                    assert_eq!(error.code, ErrorCode::PermissionDenied, "{op}: {error:?}");
                    let reason = if matches!(
                        caller,
                        Caller::Role {
                            seat: ControlSet::Worker,
                            ..
                        }
                    ) && op != "task.return"
                    {
                        "not_in_set"
                    } else {
                        "outside_scope"
                    };
                    assert_eq!(error.details["reason"], reason, "{op}: {error:?}");
                }
            }
        };

        let moved = owner
            .request(
                "task.update",
                json!({"task_id":id,"board":{"status":"done"}}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(result(&moved)["task"]["board"]["status"], "done");
        assert_unchanged(&result(&owner.request("task.get", get.clone(), None).await)["task"]);

        let assignees: Vec<_> = [&worker, &lead]
            .into_iter()
            .map(|caller| match caller {
                Caller::Role { role_id, .. } => json!({"kind":"role","id":role_id}),
                _ => unreachable!(),
            })
            .collect();
        let assigned = owner
            .request(
                "task.update",
                json!({"task_id":id,"board":{"assignees":assignees}}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(
            result(&assigned)["task"]["board"]["assignees"],
            json!(assignees)
        );
        assert_unchanged(&result(&owner.request("task.get", get.clone(), None).await)["task"]);

        let archived = owner
            .request("task.archive", json!({"task_id":id}), Some(Uuid::now_v7()))
            .await;
        assert!(result(&archived)["task"]["board"]["archived_at"].is_string());
        let after = owner.request("task.get", get, None).await;
        assert_unchanged(&result(&after)["task"]);
        assert_eq!(
            result(&after)["task"]["board"]["assignees"],
            json!(assignees)
        );
    });
}
