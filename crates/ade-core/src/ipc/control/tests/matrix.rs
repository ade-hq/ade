use std::collections::BTreeMap;

use super::*;
use crate::{
    ipc::{Caller, control::grants},
    wire::{
        common::{AuthScheme, ErrorCode, Principal, PrincipalKind},
        control::ControlSet,
        requests::Request,
    },
};

struct Targets {
    project: String,
    role: Value,
    plan: String,
    work: String,
    assignment: String,
    report: String,
    worktree: String,
    mail: String,
    merge: String,
}

fn id() -> String {
    Uuid::now_v7().to_string()
}

impl Targets {
    fn seed(db: &Connection, project: String, role: Value, holder: &Value, assigned: bool) -> Self {
        let plan = id();
        let work = id();
        let assignment = id();
        let report = id();
        let worktree = id();
        let mail = id();
        let merge = id();
        for (task, key) in [(&plan, "MATRIX-1"), (&work, "MATRIX-2")] {
            db.execute(
                "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
                     created_at, opened_at, updated_at)
                 VALUES (?1, ?2, ?3, 'Matrix scope', 'implementation', 'open', 'pm', '{\"kind\":\"owner\"}', 1, 1, 1)",
                params![task, project, key],
            ).unwrap();
        }
        if assigned {
            for (task, assignment, purpose) in
                [(&plan, assignment.clone(), "lead"), (&work, id(), "review")]
            {
                db.execute(
                    "INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor, started_at)
                     VALUES (?1, ?2, ?3, ?4, 1, '{\"kind\":\"owner\"}', 1)",
                    params![assignment, task, holder["role"]["id"].as_str().unwrap(), purpose],
                ).unwrap();
            }
        }
        db.execute(
            "INSERT INTO task_reports VALUES (?1, ?2, ?3, 0, '')",
            params![report, plan, "0".repeat(64)],
        )
        .unwrap();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, location, origin, state, created_at, updated_at)
             VALUES (?1, ?2, '/matrix', 'sibling', 'ade', 'ready', 1, 1)",
            params![worktree, project],
        ).unwrap();
        db.execute(
            "INSERT INTO messages (id, project_id, origin_installation_id, from_actor, to_role_id, kind, text, sent_at, state)
             VALUES (?1, ?2, ?3, '{\"kind\":\"owner\"}', ?4, 'note', 'Example', 1, 'queued')",
            params![mail, project, id(), holder["role"]["id"].as_str().unwrap()],
        ).unwrap();
        db.execute(
            "INSERT INTO merge_receipts VALUES (?1, ?2, 'approved', '{}', 1)",
            params![merge, project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO merge_members VALUES (?1, 1, ?2, 'approved', '{}')",
            params![merge, plan],
        )
        .unwrap();
        Self {
            project,
            role,
            plan,
            work,
            assignment,
            report,
            worktree,
            mail,
            merge,
        }
    }

    fn request(
        &self,
        sample: &Value,
        scope: u8,
        actor: &Value,
        lead: &Value,
        inside: bool,
    ) -> Value {
        let mut message = sample.clone();
        message.as_object_mut().unwrap().remove("approval");
        let op = sample["op"].as_str().unwrap();
        let args = message["args"].as_object_mut().unwrap();
        let task = if scope == b'O' {
            &self.work
        } else {
            &self.plan
        };
        let tab = match (scope, inside) {
            (b'S', true) => actor,
            (b'L', true) => lead,
            _ => &self.role,
        };
        for (key, target) in [
            ("project_id", json!(self.project)),
            ("role_id", self.role["role"]["id"].clone()),
            ("terminal_id", tab["terminal"]["id"].clone()),
            ("task_id", json!(task)),
            ("report_id", json!(self.report)),
            ("worktree_id", json!(self.worktree)),
            ("assignment_id", json!(self.assignment)),
        ] {
            if let Some(value) = args.get_mut(key) {
                *value = target;
            }
        }
        match op {
            "agent.start" => {
                args.insert("role".into(), json!({"key":"child","title":"Child"}));
                args.insert("control".into(), json!({"set":"worker"}));
                args.insert("cwd".into(), json!({"kind":"project"}));
                if args.contains_key("task") {
                    args.insert("task".into(), json!({"task_id":task,"purpose":"work"}));
                }
            }
            "role.reap" => args["role_ids"][0] = self.role["role"]["id"].clone(),
            "terminal.wait" => args["watch"][0]["terminal_id"] = tab["terminal"]["id"].clone(),
            "usage.models" | "usage.spend" => args["filter"]["project_id"] = json!(self.project),
            "task.get" => args["task"] = json!({"task_id":task}),
            "merge.check" => args["task_ids"] = json!([task]),
            "merge.approve" => args["members"][0]["task_id"] = json!(task),
            "merge.record" => args["receipt_id"] = json!(self.merge),
            "task.reassign" => {
                args["task_ids"] = json!([task]);
                let from = if inside { actor } else { &self.role };
                args["from"] = json!({"kind":"role", "role_id":from["role"]["id"]});
            }
            "mail.send" => {
                args["to"] = json!({"kind":"role","role_id":if inside { &lead["role"]["id"] } else { &self.role["role"]["id"] }});
            }
            "mail.ack" => args["message_ids"] = json!([self.mail]),
            "event.wait" => {
                args["for"] =
                    json!([{"kind":"ci","project_id":self.project,"head":"1".repeat(40)}]);
            }
            _ => {}
        }
        message
    }
}

fn request_samples() -> BTreeMap<String, Value> {
    macro_rules! examples {
        ($($family:literal),+ $(,)?) => {
            [$(include_str!(concat!("../../../../../../contracts/core-ipc/", $family, ".valid.json"))),+]
        };
    }
    let mut requests = BTreeMap::new();
    for source in examples!(
        "accounts",
        "agents",
        "control",
        "events",
        "lan",
        "projects",
        "remote",
        "session",
        "tasks",
        "terminals",
        "usage",
        "worktrees",
    ) {
        let cases: Value = serde_json::from_str(source).unwrap();
        for case in cases["cases"].as_array().unwrap() {
            let message = &case["message"];
            if message["t"] != "req" {
                continue;
            }
            let op = message["op"].as_str().unwrap();
            let row = if op == "agent.start" && message["args"].get("task").is_some() {
                "agent.start with task"
            } else {
                op
            };
            requests
                .entry(row.to_owned())
                .or_insert_with(|| message.clone());
        }
    }
    requests
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documented_operation_matrix_checks_in_and_out_of_scope_targets() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut client = core.owner().await;
    let project = core.project("team");
    let foreign = core.project("other");
    let account = core.account(&mut client).await;
    let (lead, _) = core
        .launch(&mut client, &project, &account, "lead", "lead")
        .await;
    let (actor, _) = core
        .launch(&mut client, &project, &account, "actor", "worker")
        .await;
    let (child, _) = core
        .launch(&mut client, &project, &account, "child", "worker")
        .await;
    let (outsider, _) = core
        .launch(&mut client, &foreign, &account, "child", "worker")
        .await;
    let db = core.db();
    db.execute(
        "UPDATE roles SET started_by = ?1 WHERE id = ?2",
        params![
            json!({"kind":"role","role_id":actor["role"]["id"]}).to_string(),
            child["role"]["id"].as_str().unwrap()
        ],
    )
    .unwrap();
    let own = Targets::seed(&db, project.clone(), child, &actor, true);
    let other = Targets::seed(&db, foreign, outsider.clone(), &outsider, false);
    let store = core.service().store_handle().unwrap();
    let rows = grants::tests::contract_rows();
    let samples = request_samples();
    for row in rows.keys() {
        assert!(
            samples.contains_key(row),
            "Missing scoped request for {row}"
        );
    }
    let seats = [
        Some(ControlSet::Pm),
        Some(ControlSet::Lead),
        Some(ControlSet::Duty),
        Some(ControlSet::Worker),
        Some(ControlSet::Reviewer),
        Some(ControlSet::Agent),
        None,
    ];
    let owner = ipc::owner_principal(AuthScheme::Peer);
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        ..owner.clone()
    };
    for (row, sample) in samples {
        let op = sample["op"].as_str().unwrap();
        for (column, seat) in seats.into_iter().enumerate() {
            let expected = rows.get(&row).map_or(b'-', |cells| cells[column]);
            let (caller, principal) = match seat {
                Some(seat) => {
                    let role_id = actor["role"]["id"].as_str().unwrap().to_owned();
                    let terminal_id = actor["terminal"]["id"].as_str().unwrap().to_owned();
                    (
                        Caller::Role {
                            role_id: role_id.clone(),
                            terminal_id,
                            generation: 1,
                            seat,
                        },
                        Principal {
                            kind: PrincipalKind::Role,
                            via: AuthScheme::RoleCapability,
                            role_id: Some(role_id),
                            project_id: Some(project.clone()),
                            set: Some(seat),
                            ..owner.clone()
                        },
                    )
                }
                None => (
                    Caller::Cli {
                        project_id: None,
                        seat: None,
                        session: None,
                    },
                    Principal {
                        kind: PrincipalKind::Cli,
                        via: AuthScheme::CliApproval,
                        ..owner.clone()
                    },
                ),
            };
            let check_colleague = (expected, op) == (b'S', "dialogue.read");
            for (target, inside) in [(&own, true), (&other, false)]
                .into_iter()
                .chain(check_colleague.then_some((&own, false)))
            {
                let message = target.request(&sample, expected, &actor, &lead, inside);
                let request = serde_json::from_value::<Request>(message.clone())
                    .unwrap_or_else(|cause| panic!("{row} request: {cause}"));
                let args = message["args"].as_object().unwrap();
                let result =
                    grants::coarse(&caller, &principal, op, &request, true).and_then(|()| {
                        let store = store.lock().unwrap();
                        grants::scope(&store, &caller, &principal, op, &request, args)
                    });
                if op == "terminal.send" {
                    assert_eq!(result.unwrap_err().code, ErrorCode::Unsupported);
                    for principal in [&owner, &phone] {
                        assert_eq!(
                            grants::coarse(&Caller::Owner, principal, op, &request, true)
                                .unwrap_err()
                                .code,
                            ErrorCode::Unsupported
                        );
                    }
                    continue;
                }
                let code = match expected {
                    b'-' => Some(ErrorCode::PermissionDenied),
                    b'?' => match op {
                        "agent.start"
                        | "agent.relaunch"
                        | "agent.stop"
                        | "role.remove"
                        | "role.keep"
                        | "role.reap"
                        | "worktree.create"
                        | "worktree.remove"
                        | "control.session.open" => None,
                        _ => panic!("Missing approval admission contract for {op}"),
                    },
                    b'a' | b'R' => None, // Receipt ownership is checked before target scope.
                    _ if inside || op == "control.context" => None,
                    _ => Some(ErrorCode::PermissionDenied),
                };
                let refusal = result.err();
                assert_eq!(
                    refusal.as_ref().map(|error| error.code),
                    code,
                    "{row}: {seat:?}, project={}, inside={inside}",
                    target.project
                );
                if !inside && target.project == project {
                    assert_eq!(refusal.unwrap().details["reason"], "outside_scope");
                }
                for principal in [&owner, &phone] {
                    let allowed = op != "mail.inbox"
                        && (ipc::granted(principal, op)
                            || crate::wire::control::PHONE_OPS.contains(&op));
                    let result = grants::coarse(&Caller::Owner, principal, op, &request, true)
                        .and_then(|()| {
                            let store = store.lock().unwrap();
                            grants::scope(&store, &Caller::Owner, principal, op, &request, args)
                        });
                    assert_eq!(
                        result.is_ok(),
                        allowed,
                        "{row}: {:?}, inside={inside}",
                        principal.kind
                    );
                }
            }
        }
    }
}
