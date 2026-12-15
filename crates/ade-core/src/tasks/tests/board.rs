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
fn board_follows_execution_and_replays_keep_the_current_placement() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "planner", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let call = |caller: &Caller, op, args, op_id: Option<Uuid>| {
            let mut request = json!({"t":"req","id":1,"op":op,"args":args});
            if let Some(id) = op_id {
                request["op_id"] = json!(id);
            }
            core.service
                .dispatch_task_as(caller, &principal, request)
                .unwrap()
        };
        let write = |caller: &Caller, op, args| call(caller, op, args, Some(Uuid::now_v7()));
        let create = |title, status, position| {
            write(
                &Caller::Owner,
                "task.create",
                json!({
                    "project_id":project,"kind":"routine","title":title,
                    "board":{"status":status,"position":position},
                }),
            )["task"]
                .clone()
        };
        let detail = |id: &Value| {
            call(
                &Caller::Owner,
                "task.get",
                json!({"task":{"task_id":id}}),
                None,
            )
        };
        let events = |id: &Value| call(&Caller::Owner, "task.events", json!({"task_id":id}), None);
        let placement = |task: &Value| {
            (
                task["board"]["status"].as_str().unwrap().to_owned(),
                task["board"]["position"].as_u64().unwrap(),
            )
        };
        let fields = json!(["board.status", "board.position"]);
        let in_progress = create("Active anchor", "in_progress", 4096);
        let done = create("Done anchor", "done", 2_147_483_647);
        let task = create("Assigned work", "backlog", 0);
        let id = &task["id"];
        let dispatch = |id: &Value| {
            json!({
                "task_id":id,"to":crate::tasks::caller_holder(&worker),"purpose":"work",
            })
        };

        let operation = Some(Uuid::now_v7());
        let started = call(&lead, "task.dispatch", dispatch(id), operation);
        assert_eq!(
            placement(&started["task"]),
            ("in_progress".to_owned(), 5120)
        );
        let journal = events(id);
        assert_eq!(journal["events"][0]["kind"], "dispatched");
        assert_eq!(journal["events"][0]["data"]["fields"], fields);
        assert_eq!(
            journal["events"][0]["data"]["board"],
            started["task"]["board"]
        );

        let moved = write(
            &Caller::Owner,
            "task.update",
            json!({
                "task_id":id,"board":{"status":"todo"},"board_before_id":null,
            }),
        );
        for field in ["state", "status", "step", "holder"] {
            assert_eq!(moved["task"][field], started["task"][field]);
        }
        let after_move = events(id);
        assert_eq!(
            call(&lead, "task.dispatch", dispatch(id), operation),
            started
        );
        assert_eq!(detail(id)["task"]["board"], moved["task"]["board"]);
        assert_eq!(events(id), after_move);

        let close_operation = Some(Uuid::now_v7());
        let close_args = json!({"task_id":id,"outcome":"abandoned","withdraw":true});
        let closed = call(
            &Caller::Owner,
            "task.close",
            close_args.clone(),
            close_operation,
        );
        assert_eq!(placement(&closed["task"]), ("done".to_owned(), 1024));
        assert_eq!(
            placement(&detail(&done["id"])["task"]),
            ("done".to_owned(), 0)
        );
        assert_eq!(
            events(&done["id"])["events"][0]["data"]["fields"],
            json!(["board.position"])
        );
        assert_eq!(events(id)["events"][0]["kind"], "closed");
        assert_eq!(events(id)["events"][0]["data"]["fields"], fields);

        let reopen_operation = Some(Uuid::now_v7());
        let reopen_args = json!({"task_id":id,"why":"More work"});
        let reopened = call(
            &Caller::Owner,
            "task.reopen",
            reopen_args.clone(),
            reopen_operation,
        );
        assert_eq!(
            placement(&reopened["task"]),
            ("in_progress".to_owned(), 5120)
        );
        assert_eq!(events(id)["events"][0]["kind"], "reopened");
        assert_eq!(events(id)["events"][0]["data"]["fields"], fields);
        assert_eq!(
            detail(&in_progress["id"])["task"]["board"],
            in_progress["board"]
        );
        let current = detail(id);
        let journal = events(id);
        assert_eq!(
            call(&Caller::Owner, "task.close", close_args, close_operation),
            closed,
        );
        assert_eq!(detail(id), current);
        assert_eq!(events(id), journal);

        for (initial, expected, archived) in [
            ("todo", "in_progress", false),
            ("in_progress", "in_progress", false),
            ("done", "done", false),
            ("backlog", "backlog", true),
        ] {
            let task = create("Selected placement", initial, 4);
            let id = &task["id"];
            let task = if archived {
                write(&Caller::Owner, "task.archive", json!({"task_id":id}))["task"].clone()
            } else {
                task.clone()
            };
            let work = write(&lead, "task.dispatch", dispatch(id));
            assert_eq!(work["task"]["board"]["status"], expected);
            if initial == expected {
                assert_eq!(work["task"]["board"], task["board"]);
            } else {
                assert_eq!(work["task"]["board"]["position"], 6144);
            }
            let ended = write(
                &Caller::Owner,
                "task.close",
                json!({
                    "task_id":id,"outcome":"superseded","superseded_by":in_progress["id"],"withdraw":true,
                }),
            );
            if archived || initial == "done" {
                assert_eq!(ended["task"]["board"], work["task"]["board"]);
            } else {
                assert_eq!(ended["task"]["board"]["status"], "done");
            }
            if archived {
                let reopened = write(
                    &Caller::Owner,
                    "task.reopen",
                    json!({"task_id":id,"why":"Keep tracking this archived task"}),
                );
                assert_eq!(reopened["task"]["board"], ended["task"]["board"]);
            }
        }

        write(
            &Caller::Owner,
            "task.close",
            json!({"task_id":id,"outcome":"abandoned","withdraw":true}),
        );
        let moved_closed = write(
            &Caller::Owner,
            "task.update",
            json!({
                "task_id":id,"board":{"status":"backlog"},"board_before_id":null,
            }),
        );
        let current = detail(id);
        let journal = events(id);
        assert_eq!(
            call(&Caller::Owner, "task.reopen", reopen_args, reopen_operation),
            reopened,
        );
        assert_eq!(detail(id), current);
        assert_eq!(events(id), journal);
        let reopened = write(
            &Caller::Owner,
            "task.reopen",
            json!({"task_id":id,"why":"Keep the selected backlog placement"}),
        );
        assert_eq!(reopened["task"]["board"], moved_closed["task"]["board"]);
    });
}

#[test]
fn board_stores_only_canonical_https_pull_request_links() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let created = owner.create(&project, None).await;
        let id = &result(&created)["task"]["id"];
        let op = "task.update";
        for link in [
            "http://example.com/pull/18",
            "javascript:alert(1)",
            "https://user@example.com/pull/18",
        ] {
            let args = json!({"task_id":id,"board":{"pull_request_url":link}});
            let reply = owner.request(op, args, Some(Uuid::now_v7())).await;
            assert_eq!(reply["error"]["code"], "invalid_argument");
            assert_eq!(
                reply["error"]["details"]["pointer"],
                "/args/board/pull_request_url"
            );
        }
        let args =
            json!({"task_id":id,"board":{"pull_request_url":"  HTTPS://EXAMPLE.COM/pull/18  "}});
        let updated = owner.request(op, args, Some(Uuid::now_v7())).await;
        assert_eq!(
            result(&updated)["task"]["board"]["pull_request_url"],
            "https://example.com/pull/18"
        );
        let read = owner
            .request("task.get", json!({"task":{"task_id":id}}), None)
            .await;
        assert_eq!(
            result(&read)["task"]["board"],
            result(&updated)["task"]["board"]
        );
    });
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
