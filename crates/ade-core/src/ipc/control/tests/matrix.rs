use std::collections::BTreeMap;

use super::*;
use crate::{
    ipc::{Caller, control::grants},
    supervisor::duty,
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
        "pick",
        // Includes the scoped project.run.show, project.run.set and project.run.clear requests.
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
    db.execute(
        "UPDATE roles SET worktree_id = ?1 WHERE id = ?2",
        params![own.worktree, actor["role"]["id"].as_str().unwrap()],
    )
    .unwrap();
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

fn recovery_request(role: &Value, generation: u64, revision: Option<u64>, extra: Value) -> Value {
    let mut args = json!({"role_id": role, "expect_generation": generation, "session": "resume"});
    if let Some(revision) = revision {
        args["recovery_revision"] = json!(revision);
    }
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    args
}

async fn role_view(owner: &mut Client, project: &str, role: &Value) -> Value {
    let listed = owner.req("role.list", json!({"project_id": project})).await;
    ok(&listed)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["id"] == *role)
        .unwrap()
        .clone()
}

async fn role_until(
    owner: &mut Client,
    project: &str,
    role: &Value,
    what: &str,
    check: impl Fn(&Value) -> bool,
) -> Value {
    let bound = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let view = role_view(owner, project, role).await;
        if check(&view) {
            return view;
        }
        assert!(
            std::time::Instant::now() < bound,
            "timed out waiting for {what}: {view}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn conflict_reason(response: &Value) -> &Value {
    assert_eq!(response["error"]["code"], "conflict", "{response}");
    &response["error"]["details"]["reason"]
}

/// Two passes of ADE's own recovery writer, over when this returns.
fn writer_passes(core: &Core) {
    for _ in 0..2 {
        duty::tick(&core.service());
    }
}

/// recovery.md, one recovery authority: the assigned integrated duty recovers
/// a role only through the recovery admission of its open episode, ADE's own
/// writer launches nothing meanwhile, and taken back the duty is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_assigned_duty_recovers_only_through_the_recovery_admission() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": account, "overage": "none"}),
        )
        .await);
    let (duty, duty_launch) = core
        .launch(&mut owner, &project, &account, "duty", "duty")
        .await;
    let (worker, worker_launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let role = worker["role"]["id"].clone();
    let home = PathBuf::from(
        worker_launch
            .env
            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
            .unwrap(),
    );
    let transcript = home
        .join("projects")
        .join("team-fixture")
        .join(format!("{}.jsonl", worker_launch.session));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, b"").unwrap();
    let (mut peer, _) = core.hello(worker_launch.pid, None, FEATURES).await;
    peer.send(&report(&worker, &worker_launch.session, &transcript))
        .await;
    role_until(
        &mut owner,
        &project,
        &role,
        "the verified binding",
        |view| {
            view["session"]["verification"] == "verified" && view["session"]["resumable"] == true
        },
    )
    .await;
    // A current reading with room, as the account's reader stores it.
    let read_at = chrono::Utc::now();
    let reading = json!({
        "source":"claude_statusline","read_at":read_at.to_rfc3339(),"verdict":"room",
        "windows":[{"name":"five_hour","used_percent":10,
                    "resets_at":(read_at + chrono::TimeDelta::hours(5)).to_rfc3339(),
                    "window_minutes":null,"reached":false}],
    });
    core.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
            params![account, reading.to_string(), read_at.timestamp_millis()],
        )
        .unwrap();

    // The owner gives the role's recovery to the project's duty.
    let saved = owner
        .req(
            "role.recovery.set",
            json!({"role_id": role, "on_reboot": true, "on_reset": false, "on_crash": false,
                   "authority": "duty", "expect_revision": 0}),
        )
        .await;
    let recovery = &ok(&saved)["role"]["recovery"];
    assert_eq!(recovery["authority"], "duty");
    assert_eq!(recovery["duty_role_id"], duty["role"]["id"]);
    assert_eq!(recovery["revision"], 1);
    let (mut desk, _) = core.capability(&duty_launch).await;
    // No qualifying end, no recovery: a revision is no ordinary relaunch.
    let early = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&early), "no_episode");
    let plain = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, None, json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&plain), "revision_required");

    // An orderly restart drains both roles; the worker's end qualifies.
    drop((desk, peer));
    core.restart();
    let mut owner = core.owner().await;
    let relaunched = owner
        .mutation(
            "agent.relaunch",
            json!({"role_id": duty["role"]["id"], "expect_generation": 1, "session": "new"}),
            Uuid::now_v7(),
        )
        .await;
    ok(&relaunched);
    let duty_launch = core.launches.recv_timeout(BOUND).unwrap();
    // The competing writer: ADE's own tick runs and launches nothing.
    writer_passes(&core);
    assert!(
        core.launches.try_recv().is_err(),
        "the native writer launched a role the duty owns"
    );
    let waiting = role_view(&mut owner, &project, &role).await;
    assert_eq!(waiting["recovery"]["state"], "waiting", "{waiting}");
    assert_eq!(waiting["recovery"]["waiting"], "duty");
    assert_eq!(waiting["recovery"]["cause"], "reboot");

    let (mut desk, _) = core.capability(&duty_launch).await;
    // A recovery resumes the session as it was: no prompt.
    let prompted = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({"prompt": "continue"})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(prompted["error"]["code"], "invalid_argument", "{prompted}");
    assert_eq!(prompted["error"]["details"]["reason"], "recovery_plain");
    let stale = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(0), json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&stale), "stale_revision");
    let op = Uuid::now_v7();
    let admitted = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            op,
        )
        .await;
    let resumed = ok(&admitted).clone();
    assert_eq!(resumed["terminal"]["id"], worker["terminal"]["id"]);
    assert_eq!(resumed["terminal"]["generation"], 2);
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.session, worker_launch.session);
    assert!(launch.args.iter().any(|arg| arg == "--resume"));
    // A replay answers from the receipt and launches nothing.
    let replay = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            op,
        )
        .await;
    assert_eq!(ok(&replay)["terminal"]["generation"], 2);
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );

    // The adapter proves the same session; the watch ends recovered.
    let mut proof = report(&resumed, &launch.session, &transcript);
    proof["args"]["payload"]["source"] = json!("resume");
    proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&proof).await;
    let view = role_until(&mut owner, &project, &role, "recovered", |view| {
        view["recovery"]["last"]["outcome"] == "recovered"
    })
    .await;
    assert_eq!(view["recovery"]["last"]["cause"], "reboot");
    let history = owner
        .req("role.recovery.history", json!({"role_id": role}))
        .await;
    let attempt = ok(&history)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "attempt")
        .unwrap()
        .clone();
    assert_eq!(attempt["source"], "duty");
    // The duty speaks for itself: adehq adds no line of its own.
    assert!(!launch.args.iter().any(|arg| arg == "--"));
    let line: Vec<&Value> = ok(&history)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["kind"] == "continuation")
        .map(|entry| &entry["reason"])
        .collect();
    assert_eq!(line, ["duty"]);
    assert_eq!(attempt["op_id"], json!(op));

    // Taken back by ADE, the duty's requests are refused.
    let back = owner
        .req(
            "role.recovery.set",
            json!({"role_id": role, "on_reboot": true, "on_reset": false, "on_crash": false,
                   "authority": "ade", "expect_revision": 1}),
        )
        .await;
    assert_eq!(ok(&back)["role"]["recovery"]["revision"], 2);
    assert!(ok(&back)["role"]["recovery"]["duty_role_id"].is_null());
    let refused = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 2, None, json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&refused), "recovery_authority");
    let old = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 2, Some(1), json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&old), "stale_revision");
    drop(peer);
}

/// recovery.md, reconcile and resume: the duty's requests are transitions of
/// the episode under the writer's fence. A request before the scheduled check
/// waits without probing, the writer keeps that schedule, and of two
/// overlapping requests one starts the resume and the other finds the
/// attempt in flight instead of cancelling it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_duty_requests_start_one_resume_and_cancel_nothing() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": account, "overage": "none"}),
        )
        .await);
    let (duty, _) = core
        .launch(&mut owner, &project, &account, "duty", "duty")
        .await;
    let (worker, worker_launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let role = worker["role"]["id"].clone();
    let home = PathBuf::from(
        worker_launch
            .env
            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
            .unwrap(),
    );
    let transcript = home
        .join("projects")
        .join("team-fixture")
        .join(format!("{}.jsonl", worker_launch.session));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, b"").unwrap();
    let (mut peer, _) = core.hello(worker_launch.pid, None, FEATURES).await;
    peer.send(&report(&worker, &worker_launch.session, &transcript))
        .await;
    role_until(
        &mut owner,
        &project,
        &role,
        "the verified binding",
        |view| {
            view["session"]["verification"] == "verified" && view["session"]["resumable"] == true
        },
    )
    .await;
    // The account's window is full and resets in an hour.
    let plant = |core: &Core, verdict: &str, reached: bool| {
        let read_at = chrono::Utc::now();
        let reading = json!({
            "source":"claude_statusline","read_at":crate::supervisor::timestamp(read_at.timestamp_millis()),"verdict":verdict,
            "windows":[{"name":"five_hour","used_percent":if reached {100} else {10},
                        "resets_at":(read_at + chrono::TimeDelta::hours(1)).to_rfc3339(),
                        "window_minutes":null,"reached":reached}],
        });
        core.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
                params![account, reading.to_string(), read_at.timestamp_millis()],
            )
            .unwrap();
    };
    plant(&core, "full", true);
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id": role, "on_reboot": true, "on_reset": false, "on_crash": false,
                   "authority": "duty", "expect_revision": 0}),
        )
        .await);

    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let mut args = json!({"role_id": duty["role"]["id"], "expect_generation": 1, "session": "new"});
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let details = &refused["error"]["details"];
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(details["account_id"], account, "{refused}");
    let offer = &details["confirm_full_limit"];
    assert!(offer["read_at"].is_string(), "{refused}");
    assert!(
        core.launches.try_recv().is_err(),
        "started before confirmation"
    );
    args["confirm_full_limit"] = json!({"read_at":offer["read_at"]});
    args["expect_account_id"] = details["account_id"].clone();
    ok(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
    let duty_launch = core.launches.recv_timeout(BOUND).unwrap();
    assert!(
        core.launches.try_recv().is_err(),
        "confirmation started twice"
    );
    let (mut desk, _) = core.capability(&duty_launch).await;
    let (mut second, _) = core.capability(&duty_launch).await;

    // The full window holds the first request until its reset.
    let full = desk
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&full), "recovery_waiting");
    assert_eq!(full["error"]["details"]["wait"], "limit");
    // The writer's ticks keep the scheduled check: no later than the dated
    // recheck, well before the episode's deadline.
    writer_passes(&core);
    let waiting = role_view(&mut owner, &project, &role).await;
    assert_eq!(waiting["recovery"]["waiting"], "limit", "{waiting}");
    let next = waiting["recovery"]["next_check_at"].clone();
    let next_at = chrono::DateTime::parse_from_rfc3339(next.as_str().unwrap()).unwrap();
    assert!(
        next_at <= chrono::Utc::now() + chrono::TimeDelta::minutes(16),
        "{waiting}"
    );
    assert_ne!(next, waiting["recovery"]["deadline_at"]);
    // A repeat before that check waits for it without another probe.
    let early = second
        .mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(conflict_reason(&early), "recovery_waiting");
    assert_eq!(early["error"]["details"]["until"], next);
    assert!(core.launches.try_recv().is_err());

    // A newer reading with room wakes the episode; two requests overlap.
    plant(&core, "room", false);
    let (one, two) = tokio::join!(
        desk.mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            Uuid::now_v7(),
        ),
        second.mutation(
            "agent.relaunch",
            recovery_request(&role, 1, Some(1), json!({})),
            Uuid::now_v7(),
        ),
    );
    let (started, refused) = if one["ok"] == true {
        (one, two)
    } else {
        (two, one)
    };
    let resumed = ok(&started).clone();
    assert_eq!(resumed["terminal"]["generation"], 2);
    assert_eq!(conflict_reason(&refused), "attempt_in_flight");
    assert_eq!(refused["error"]["retryable"], true);
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.session, worker_launch.session);
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(300))
            .is_err(),
        "a second resume started"
    );
    let verifying = role_view(&mut owner, &project, &role).await;
    assert_eq!(verifying["recovery"]["state"], "verifying", "{verifying}");

    // The admitted attempt proves itself and ends recovered.
    let mut proof = report(&resumed, &launch.session, &transcript);
    proof["args"]["payload"]["source"] = json!("resume");
    proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&proof).await;
    role_until(&mut owner, &project, &role, "recovered", |view| {
        view["recovery"]["last"]["outcome"] == "recovered"
    })
    .await;
    let history = owner
        .req("role.recovery.history", json!({"role_id": role}))
        .await;
    let kinds: Vec<_> = ok(&history)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["kind"].clone())
        .collect();
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "attempt").count(),
        1,
        "{kinds:?}"
    );
    assert!(!kinds.contains(&json!("cancelled")), "{kinds:?}");
    drop(peer);
}

/// Asks as `ade context` does. The answer: each operation and whether it must be asked for.
async fn told(core: &Core, pid: u32, auth: Option<Value>, features: &[&str]) -> Told {
    let (mut client, _) = core.hello(pid, auth, features).await;
    let answer = client.req("control.context", json!({})).await;
    ok(&answer)["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| (one["op"].as_str().unwrap().into(), one["ask"] == true))
        .collect()
}

type Told = BTreeMap<String, bool>;

/// The features of a client that uses every operation of the table.
fn every_feature() -> Vec<&'static str> {
    let more = [
        "project_run",
        "task_diff",
        "not_done",
        "worktree_cleanup",
        "worktree_changes",
        "worktree_commits",
        "strictness",
    ];
    [FEATURES, &more].concat()
}

/// Event: an agent asked `ade context` what it may do. Its mail, its waits, its return and its
/// review were not named, though it may use them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_names_every_operation_that_the_contracts_give_the_caller() {
    use sha2::{Digest, Sha256};
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let mut rows = grants::tests::contract_rows();
    // Its row is the scope of `agent.start` for a task. It is no operation of its own.
    rows.remove("agent.start with task").unwrap();
    let column = |column: usize| -> Told {
        rows.iter()
            .filter(|(_, cells)| cells[column] != b'-')
            .map(|(op, cells)| (op.clone(), cells[column] == b'?'))
            .collect()
    };
    let features = every_feature();
    let sets = ["pm", "lead", "duty", "worker", "reviewer", "agent"];
    for (at, set) in sets.into_iter().enumerate() {
        let (_, launch) = core.launch(&mut owner, &project, &account, set, set).await;
        let proof = json!({"scheme": "role-capability", "proof": read_proof(&launch)});
        let told = told(&core, launch.pid, Some(proof), &features).await;
        let mut expected = column(at);
        // The row says P, and the person allows every step that a PM names (strictness.md 4).
        if let Some(asks) = expected.get_mut("strictness.set") {
            *asks = true;
        }
        assert_eq!(told, expected, "{set}");
    }

    let proof = "c2Vzc2lvbg==";
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES ('desk', ?1, 'lead', ?2, ?3, ?4)",
            params![
                project,
                Sha256::digest(proof).as_slice(),
                now(),
                now() + 60_000
            ],
        )
        .unwrap();
    let session = json!({"scheme": "cli-approval", "proof": proof});
    let mut lead = column(1);
    // The row says O, and a session holds no work and no review (tasks.md 7.3).
    lead.remove("review.submit").unwrap();
    let pid = core.owner_pid;
    assert_eq!(told(&core, pid, Some(session), &features).await, lead);

    let outside = json!({"scheme": "cli-approval"});
    let answer = told(&core, pid, Some(outside), &features).await;
    assert_eq!(answer, column(6));

    // Everything but a mailbox (tasks.md 7.3), and nobody has to allow it.
    let mut all: Told = rows.keys().map(|op| (op.clone(), false)).collect();
    all.remove("mail.inbox").unwrap();
    assert_eq!(told(&core, pid, None, &features).await, all);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_leaves_out_what_the_connection_has_no_feature_for() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let proof = json!({"scheme": "role-capability", "proof": read_proof(&launch)});
    let told_with = async |features: &[&str]| {
        let told = told(&core, launch.pid, Some(proof.clone()), features).await;
        told.into_keys().collect::<Vec<_>>()
    };
    let whole = told_with(&every_feature()).await;
    let mut fewer = told_with(FEATURES).await;
    fewer.extend(
        [
            "project.run.clear",
            "project.run.set",
            "project.run.show",
            "strictness.get",
            "task.diff",
            "worktree.changes",
            "worktree.cleanup.log",
            "worktree.cleanup.plan",
            "worktree.commits",
        ]
        .map(String::from),
    );
    fewer.sort();
    assert_eq!(fewer, whole);
}

/// Event: a PM that runs in two projects takes the key of the wrong one. The person would get a
/// question about a branch that this PM has nothing to do with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_proposes_a_step_only_in_its_own_project() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let foreign = core.project("other");
    for id in [&project, &foreign] {
        let held = json!({"step":"draft","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
        let held = serde_json::from_value(held).unwrap();
        let store = core.service().store_handle().unwrap();
        let mut store = store.lock().unwrap();
        store
            .apply(&[Change::SetStrictness {
                project: id,
                branch: Some("try"),
                strictness: Some(&held),
            }])
            .unwrap();
    }
    let account = core.account(&mut owner).await;
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let proof = json!({"scheme": "role-capability", "proof": read_proof(&launch)});
    let (mut pm, _) = core.hello(launch.pid, Some(proof), &every_feature()).await;
    let away = |id: &str| json!({"project_id":id,"branch":"try","step":null,"why":"As elsewhere"});

    let refused = pm
        .mutation("strictness.set", away(&foreign), Uuid::now_v7())
        .await;
    reason(&refused, "outside_scope");
    let cards = owner
        .req("control.approval.list", json!({"project_id":foreign}))
        .await;
    assert_eq!(ok(&cards)["approvals"], json!([]));

    let asked = pm
        .mutation("strictness.set", away(&project), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
}
