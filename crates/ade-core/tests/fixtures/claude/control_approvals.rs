use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

fn connect_control(fixture: &Fixture, auth: Value) -> Box<dyn IpcStream> {
    let mut connection = fixture.core.connect();
    let mut hello = hello();
    hello["features"] = json!(["agents", "accounts", "control"]);
    hello["auth"] = auth;
    fixture.core.write(&mut *connection, &hello);
    assert_eq!(fixture.core.read(&mut *connection)["t"], "welcome");
    connection
}

fn write(
    fixture: &Fixture,
    connection: &mut dyn IpcStream,
    op: &str,
    args: &Value,
    approval: Option<&Value>,
    op_id: Uuid,
) {
    let mut request = json!({"t":"req","id":11,"op":op,"op_id":op_id,"args":args});
    if let Some(id) = approval {
        request["approval"] = json!({"approval_id":id});
    }
    fixture.core.write(connection, &request);
}

fn send(
    fixture: &Fixture,
    client: &mut dyn IpcStream,
    op: &str,
    args: &Value,
    approval: Option<&Value>,
) -> Value {
    write(fixture, client, op, args, approval, Uuid::now_v7());
    fixture.core.read(client)
}

fn decide(fixture: &Fixture, owner: &mut dyn IpcStream, id: &Value) {
    ok(fixture.core.request(
        owner,
        41,
        "control.approval.decide",
        json!({"approval_id":id,"decision":"approve"}),
    ));
}

fn allowed(fixture: &mut Fixture, account: &Value) {
    let project = fixture.project.clone();
    ok(fixture.read("account.project.set", json!({
        "project_id":project,"auto_move":false,"allowed":[{"account_id":account,"spend_cap":null}]
    })));
}

fn open_session(
    fixture: &Fixture,
    owner: &mut dyn IpcStream,
    outside: &mut dyn IpcStream,
) -> Box<dyn IpcStream> {
    let mut request = json!({
        "t":"req","id":11,"op":"control.session.open",
        "args":{"name":"desk","project_id":fixture.project,"set":"pm"}
    });
    fixture.core.write(outside, &request);
    let approval = failed(fixture.core.read(outside), "approval_required", false);
    decide(fixture, owner, &approval["approval_id"]);
    request["approval"] = json!({"approval_id":approval["approval_id"]});
    fixture.core.write(outside, &request);
    let session = fixture.core.read(outside);
    assert_eq!(session["ok"], true, "session open failed");
    let proof = session["result"]["proof"].as_str().unwrap();
    connect_control(fixture, json!({"scheme":"cli-approval","proof":proof}))
}

#[test]
fn launch_gate_and_consent_precede_the_owner_card() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let account = fixture.account();
    allowed(&mut fixture, &account);
    let project = fixture.project.clone();
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let mut args = fixture.start_args();
    args["control"] = json!({"set":"agent"});

    ok(fixture.read(
        "account.update",
        json!({"account_id":account,"limit_ceiling_percent":0}),
    ));
    let refused = send(&fixture, &mut *outside, "agent.start", &args, None);
    assert_ne!(refused["error"]["code"], "approval_required");
    assert_eq!(
        ok(fixture
            .core
            .request(&mut *owner, 40, "control.approval.list", json!({})))["approvals"],
        json!([])
    );
    ok(fixture.read(
        "account.update",
        json!({"account_id":account,"limit_ceiling_percent":null}),
    ));

    let approval = failed(
        send(&fixture, &mut *outside, "agent.start", &args, None),
        "approval_required",
        false,
    );
    assert!(
        approval["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("overage_account"))
    );
    ok(fixture.core.request(
        &mut *owner,
        40,
        "control.overage.set",
        json!({
            "project_id":project,"account_id":account,"allowed":true
        }),
    ));
    decide(&fixture, &mut *owner, &approval["approval_id"]);
    let started = ok(send(
        &fixture,
        &mut *outside,
        "agent.start",
        &args,
        Some(&approval["approval_id"]),
    ));
    assert_eq!(started["terminal"]["generation"], 1);
    assert_eq!(
        failed(
            send(
                &fixture,
                &mut *outside,
                "agent.start",
                &args,
                Some(&approval["approval_id"])
            ),
            "approval_invalid",
            false
        )["reason"],
        "used"
    );
    assert_eq!(fixture.listed().len(), 1);

    ok(fixture.write("agent.stop", target(&started)));
    let mut session = open_session(&fixture, &mut *owner, &mut *outside);
    let next = ok(send(&fixture, &mut *session, "agent.start", &args, None));
    assert_eq!(next["terminal"]["generation"], 2);
    ok(fixture.write("agent.stop", target(&next)));
    ok(fixture.read(
        "account.update",
        json!({"account_id":account,"overage":"possible"}),
    ));
    let approval = failed(
        send(&fixture, &mut *session, "agent.start", &args, None),
        "approval_required",
        false,
    );
    assert!(
        approval["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("overage_account"))
    );
    let owner_start = ok(send(&fixture, &mut *owner, "agent.start", &args, None));
    assert_eq!(owner_start["terminal"]["generation"], 3);
}

#[test]
fn a_pending_card_does_not_block_start_when_its_only_reason_goes_away() {
    for consent in [true, false] {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        let account = fixture.account();
        let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
        let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
        let mut session = open_session(&fixture, &mut *owner, &mut *outside);
        let mut args = fixture.start_args();
        args["control"] = json!({"set":"agent"});

        let pending = failed(
            send(&fixture, &mut *session, "agent.start", &args, None),
            "approval_required",
            false,
        );
        assert_eq!(pending["reasons"], json!(["overage_account"]));
        if consent {
            ok(fixture.core.request(
                &mut *owner,
                40,
                "control.overage.set",
                json!({"project_id":fixture.project,"account_id":account,"allowed":true}),
            ));
        } else {
            ok(fixture.read(
                "account.update",
                json!({"account_id":account,"overage":"none"}),
            ));
        }

        let started = ok(send(&fixture, &mut *session, "agent.start", &args, None));
        assert_eq!(started["terminal"]["generation"], 1);
    }
}

#[test]
fn every_account_resolution_input_is_bound_to_the_launch_approval() {
    for changed in ["saved", "project", "default", "overage"] {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        let initial = fixture.account();
        let alternative_home = fixture.account_home.with_file_name("alternative");
        fs::create_dir(&alternative_home).unwrap();
        let alternative = ok(fixture.write("account.register", json!({
            "client":"claude_code","path":alternative_home,"kind":"subscription","label":"Alternative"
        })))["account"]["id"].clone();
        let mut args = fixture.start_args();
        args["control"] = json!({"set":"agent"});
        let saved = if changed == "saved" {
            let mut explicit = fixture.start_args();
            explicit["account_id"] = initial.clone();
            let started = ok(fixture.write("agent.start", explicit));
            ok(fixture.write("agent.stop", target(&started)));
            Some(started["role"]["id"].clone())
        } else {
            None
        };
        let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
        let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
        let approval = failed(
            send(&fixture, &mut *outside, "agent.start", &args, None),
            "approval_required",
            false,
        );
        let id = &approval["approval_id"];
        decide(&fixture, &mut *owner, id);
        match changed {
            "saved" => {
                // Other role operations are serialized by the same project lock.
                // Change only the saved binding to cover that input independently.
                let db = Connection::open(fixture.state.join("ade.sqlite3")).unwrap();
                assert_eq!(
                    db.execute(
                        "UPDATE role_accounts SET account_id = ?1 WHERE role_id = ?2",
                        params![alternative.as_str(), saved.as_ref().and_then(Value::as_str)]
                    )
                    .unwrap(),
                    1
                );
            }
            "project" => allowed(&mut fixture, &alternative),
            "default" => {
                ok(fixture.read("account.set_default", json!({"account_id":alternative})));
            }
            "overage" => {
                ok(fixture.read(
                    "account.update",
                    json!({"account_id":initial,"overage":"possible"}),
                ));
            }
            _ => unreachable!(),
        }
        let refused = failed(
            send(&fixture, &mut *outside, "agent.start", &args, Some(id)),
            "approval_invalid",
            false,
        );
        assert_eq!(refused["reason"], "terms_changed", "{changed}");
        assert!(
            refused["changed"]
                .as_array()
                .unwrap()
                .contains(&json!(if changed == "overage" {
                    "overage"
                } else {
                    "account_id"
                }))
        );
        assert!(fixture.listed().iter().all(|tab| tab["state"] != "running"));
    }
}

#[test]
fn relaunch_rechecks_the_account_before_stopping_the_old_generation() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let account = fixture.account();
    let started = fixture.start();
    fixture.verify(&started, "startup");
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let mut args = target(&started);
    args["session"] = json!("new");
    args["wait_ms"] = json!(3000);
    let approval = failed(
        send(&fixture, &mut *outside, "agent.relaunch", &args, None),
        "approval_required",
        false,
    );
    decide(&fixture, &mut *owner, &approval["approval_id"]);
    let op_id = Uuid::now_v7();
    write(
        &fixture,
        &mut *outside,
        "agent.relaunch",
        &args,
        Some(&approval["approval_id"]),
        op_id,
    );
    let deadline = Instant::now() + BOUND;
    loop {
        let reply = fixture
            .core
            .request(&mut *owner, 42, "operation.get", json!({"op_id":op_id}));
        if reply["ok"] == true {
            assert_eq!(reply["result"]["operation"]["state"], "running");
            break;
        }
        assert!(Instant::now() < deadline, "relaunch did not admit");
        std::thread::sleep(Duration::from_millis(10));
    }
    ok(fixture.read(
        "account.update",
        json!({"account_id":account,"overage":"possible"}),
    ));
    let payload = json!({
        "hook_event_name":"Notification","notification_type":"idle_prompt",
        "session_id":started["terminal"]["agent"]["session"]["id"]
    });
    fixture.core.write(
        &mut *fixture.connection,
        &json!({
            "t":"ntf","op":"adapter.report","args":{
                "terminal_id":started["terminal"]["id"],"generation":1,
                "source":"claude_hook","event":"Notification",
                "payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
            }
        }),
    );
    let refused = failed(fixture.core.read(&mut *outside), "approval_invalid", true);
    assert_eq!(refused["reason"], "terms_changed");
    assert_eq!(fixture.listed()[0]["state"], "running");
    assert_eq!(fixture.listed()[0]["generation"], 1);
}

#[test]
fn a_new_standing_role_and_api_account_ask_but_a_metered_resume_move_is_refused() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let subscription = fixture.account();
    let home = fixture.account_home.with_file_name("metered");
    fs::create_dir(&home).unwrap();
    let metered = ok(fixture.write(
        "account.register",
        json!({
            "client":"claude_code","path":home,"kind":"api_key","label":"Metered"
        }),
    ))["account"]["id"]
        .clone();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let mut resume = target(&first);
    resume["session"] = json!("resume");
    resume["account_id"] = metered.clone();
    let refused = failed(
        send(&fixture, &mut *outside, "agent.relaunch", &resume, None),
        "metered_target",
        false,
    );
    assert_eq!(refused["account_id"], metered);
    assert_eq!(
        ok(fixture
            .core
            .request(&mut *owner, 40, "control.approval.list", json!({})))["approvals"],
        json!([])
    );

    ok(fixture.core.request(
        &mut *owner,
        40,
        "project.set_agent_mode",
        json!({
            "project_id":fixture.project,"mode":"team"
        }),
    ));
    let args = json!({"project_id":fixture.project,"role":{"key":"extra-lead","title":"Extra lead"},
        "client":"claude_code","account_id":metered,"control":{"set":"lead"}});
    let approval = failed(
        send(&fixture, &mut *outside, "agent.start", &args, None),
        "approval_required",
        false,
    );
    for reason in ["api_account", "standing_role", "cli_write"] {
        assert!(
            approval["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!(reason))
        );
    }
    let mut owner_args = args.clone();
    owner_args["account_id"] = subscription;
    let started = ok(send(
        &fixture,
        &mut *owner,
        "agent.start",
        &owner_args,
        None,
    ));
    assert_eq!(started["role"]["control"]["set"], "lead");
}

#[test]
fn unavailable_worktree_sandbox_leaves_the_old_generation_running() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let capability = ok(fixture.read("core.status", json!({})))["sandbox"]["worktree"].clone();
    assert_eq!(capability["available"], false);
    assert!(
        capability["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );
    assert_eq!(
        capability["reason"],
        ade_platform::worktree_sandbox_unavailable_reason()
    );
    let code = if capability["reason"] == "sandbox_launcher_pending" {
        "spawn_failed"
    } else {
        "unsupported"
    };
    let mut start = fixture.start_args();
    start["sandbox"] = json!("worktree");
    let details = failed(fixture.write("agent.start", start), code, false);
    if code == "spawn_failed" {
        assert_eq!(details["platform_code"], capability["reason"]);
    } else {
        assert_eq!(details["what"], "sandbox_platform_unavailable");
    }
    assert!(fixture.listed().is_empty());
    let first = fixture.start();
    failed(
        fixture.relaunch(&first, "new", json!({"sandbox":"worktree"})),
        code,
        false,
    );
    fixture.assert_identity(&first, &first);
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["state"], "running");
    assert_eq!(tab["agent"]["sandbox"], "off");
    assert_eq!(tab["process"], first["terminal"]["process"]);
    let role = ok(fixture.read("role.list", json!({})))["roles"][0].clone();
    assert_eq!(role["sandbox"], "off");
}

#[test]
fn outside_approval_is_invalidated_when_the_saved_launch_mode_changes() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    let account = fixture.account();
    allowed(&mut fixture, &account);
    let first = fixture.start();
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let mut args = target(&first);
    args["session"] = json!("new");
    let details = failed(
        send(&fixture, &mut *outside, "agent.relaunch", &args, None),
        "approval_required",
        false,
    );
    let approvals = ok(fixture
        .core
        .request(&mut *owner, 40, "control.approval.list", json!({})));
    assert_eq!(
        approvals["approvals"][0]["subject"]["terms"]["sandbox"],
        "off"
    );
    decide(&fixture, &mut *owner, &details["approval_id"]);
    let set = json!({"role_id":first["role"]["id"],"sandbox":"worktree"});
    let saved = ok(fixture
        .core
        .request(&mut *owner, 42, "role.set_sandbox", set));
    assert_eq!(saved["role"]["sandbox"], "worktree");
    let refusal = failed(
        send(
            &fixture,
            &mut *outside,
            "agent.relaunch",
            &args,
            Some(&details["approval_id"]),
        ),
        "approval_invalid",
        false,
    );
    assert_eq!(refusal["reason"], "terms_changed");
    assert!(
        refusal["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("sandbox"))
    );
    assert_eq!(fixture.listed()[0]["agent"]["sandbox"], "off");
    assert_eq!(fixture.listed()[0]["state"], "running");
}

#[test]
fn a_named_cli_session_cannot_clear_an_owner_sandbox() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    fixture.account();
    let project = fixture.project.clone();
    ok(fixture.read(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    ));
    let mut args = fixture.start_args();
    args["role"] = json!({"key":"worker","title":"Worker"});
    args["control"] = json!({"set":"worker"});
    let started = ok(fixture.write("agent.start", args));
    let role = &started["role"]["id"];
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let mut session = open_session(&fixture, &mut *owner, &mut *outside);
    let call = |connection: &mut dyn IpcStream, mode| {
        fixture.core.request(
            connection,
            42,
            "role.set_sandbox",
            json!({"role_id":role,"sandbox":mode}),
        )
    };
    assert_eq!(
        ok(call(&mut *session, "worktree"))["role"]["sandbox"],
        "worktree"
    );
    assert_eq!(ok(call(&mut *session, "off"))["role"]["sandbox"], "off");
    ok(call(&mut *owner, "worktree"));
    ok(call(&mut *session, "worktree"));
    let refused = failed(call(&mut *session, "off"), "permission_denied", false);
    assert_eq!(refused["reason"], "sandbox_set_by_owner");
    let mut replace = target(&started);
    replace["session"] = json!("new");
    replace["sandbox"] = json!("off");
    let refused = failed(
        send(&fixture, &mut *session, "agent.relaunch", &replace, None),
        "permission_denied",
        false,
    );
    assert_eq!(refused["reason"], "sandbox_set_by_owner");
}

struct SimulatedWorktreeSandbox;

impl ade_platform::Sandbox for SimulatedWorktreeSandbox {
    fn capability(&self) -> ade_platform::SandboxCapability {
        ade_platform::SandboxCapability::Simulated
    }

    fn wrap(
        &self,
        _: &ade_platform::LaunchSpec,
        _: &ade_platform::SandboxProfile,
    ) -> Result<ade_platform::LaunchSpec, ade_platform::PlatformError> {
        panic!("the fake PTY needs no sandbox wrapper");
    }
}

fn linked_checkout(fixture: &Fixture) -> String {
    let tree = Uuid::now_v7().to_string();
    let folder = fixture.account_home.with_file_name("linked-checkout");
    fs::create_dir_all(&folder).unwrap();
    let canonical = fixture
        .machine
        .another_instance()
        .paths
        .canonicalize(&folder)
        .unwrap();
    fixture.db().execute(
        "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, branch, state, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?3, 'sibling', 'ade', 'sandbox-fixture', 'ready', 1, 1)",
        params![tree, fixture.project, canonical.as_str()],
    ).unwrap();
    tree
}

#[test]
fn simulated_worktree_launch_keeps_generation_mode_across_limit_and_core_recovery() {
    let mut fixture = Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |_| {},
        None,
        |mut platform, machine, _| {
            platform.sandbox = Arc::new(SimulatedWorktreeSandbox);
            Core::start(platform, machine.another_instance())
        },
    );
    fixture.account();
    assert_eq!(
        ok(fixture.read("core.status", json!({})))["sandbox"]["worktree"]["available"],
        true
    );
    let tree = linked_checkout(&fixture);
    let mut args = fixture.start_args();
    args["sandbox"] = json!("worktree");
    let no_link = failed(
        fixture.write("agent.start", args.clone()),
        "spawn_failed",
        false,
    );
    assert_eq!(no_link["platform_code"], "sandbox_linked_worktree_required");
    args["cwd"] = json!({"kind":"worktree","worktree_id":tree});
    let first = ok(fixture.write("agent.start", args));
    assert_eq!(first["role"]["sandbox"], "worktree");
    assert_eq!(first["terminal"]["agent"]["sandbox"], "worktree");
    fixture.verify(&first, "startup");
    let terminal = &first["terminal"];
    let payload = json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":terminal["agent"]["session"]["id"]});
    fixture.core.write(&mut *fixture.connection, &json!({
        "t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"claude_hook",
            "event":"StopFailure","payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false
        }
    }));
    let deadline = Instant::now() + BOUND;
    let limited = loop {
        let tab = fixture.listed().remove(0);
        if tab["agent"]["state"] == "at_limit" {
            break tab;
        }
        assert!(Instant::now() < deadline, "limit report did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(limited["agent"]["sandbox"], "worktree");

    fixture.recover(&first, false, || {});
    let recovered = fixture.listed().remove(0);
    assert_eq!(recovered["id"], terminal["id"]);
    assert_eq!(recovered["generation"], terminal["generation"]);
    assert_eq!(recovered["agent"]["sandbox"], "worktree");
    let role = ok(fixture.read("role.list", json!({})))["roles"][0].clone();
    assert_eq!(role["sandbox"], "worktree");
}

struct FailingSpawn {
    pty: Arc<dyn ade_platform::PtySystem>,
    next: Arc<AtomicBool>,
}

impl ade_platform::PtySystem for FailingSpawn {
    fn has_cgroup_containment(&self) -> bool {
        self.pty.has_cgroup_containment()
    }

    fn spawn(
        &self,
        spec: &ade_platform::LaunchSpec,
        size: ade_platform::PtySize,
        output: Arc<dyn ade_platform::PtyOutput>,
    ) -> Result<ade_platform::PtyChild, PlatformError> {
        if self.next.swap(false, Ordering::SeqCst) {
            return Err(PlatformError::Containment {
                reason: "fixture refusal".into(),
            });
        }
        self.pty.spawn(spec, size, output)
    }
}

#[test]
fn admitted_relaunch_spawn_failure_rolls_back_the_explicit_preference() {
    let fail = Arc::new(AtomicBool::new(false));
    let mut fixture = Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |_| {},
        None,
        |mut platform, machine, _| {
            platform.sandbox = Arc::new(SimulatedWorktreeSandbox);
            platform.pty = Arc::new(FailingSpawn {
                pty: platform.pty,
                next: fail.clone(),
            });
            Core::start(platform, machine.another_instance())
        },
    );
    fixture.account();
    let tree = linked_checkout(&fixture);
    let mut args = fixture.start_args();
    args["cwd"] = json!({"kind":"worktree","worktree_id":tree});
    args["sandbox"] = json!("worktree");
    let first = ok(fixture.write("agent.start", args));

    fail.store(true, Ordering::SeqCst);
    failed(
        fixture.relaunch(&first, "new", json!({"sandbox":"off"})),
        "spawn_failed",
        true,
    );
    assert!(!fail.load(Ordering::SeqCst));
    let role = ok(fixture.read("role.list", json!({})))["roles"][0].clone();
    assert_eq!(role["sandbox"], "worktree");
    let latest = fixture.listed().remove(0);
    let restored = ok(fixture.relaunch(&json!({"role":role,"terminal":latest}), "new", json!({})));
    assert_eq!(restored["role"]["sandbox"], "worktree");
    assert_eq!(restored["terminal"]["agent"]["sandbox"], "worktree");
    let off = ok(fixture.relaunch(&restored, "new", json!({"sandbox":"off"})));
    assert_eq!(off["role"]["sandbox"], "off");
    assert_eq!(off["terminal"]["agent"]["sandbox"], "off");
}
