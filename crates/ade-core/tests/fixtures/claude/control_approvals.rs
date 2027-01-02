use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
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

fn enable_natural_exit(fixture: &Fixture) {
    fs::write(fixture._root.path().join("fixture-natural-exit"), b"").unwrap();
}

fn finish_generation(fixture: &mut Fixture, started: &Value) {
    let terminal = &started["terminal"];
    let mut connection = connect_control(fixture, json!({"scheme":"peer"}));
    let attached = ok(move_by_hand::mv_request(
        &fixture.core,
        &mut *connection,
        30,
        "terminal.attach",
        json!({"terminal_id":terminal["id"], "mode":"control"}),
    ));
    assert_eq!(
        move_by_hand::mv_frame(&fixture.core, &mut *connection)["name"],
        "stream.snapshot"
    );
    ok(move_by_hand::mv_request(
        &fixture.core,
        &mut *connection,
        31,
        "terminal.input",
        json!({"stream":attached["stream"], "expect_generation":terminal["generation"],
            "data":STANDARD.encode(b"exit fixture\n")}),
    ));
    let deadline = Instant::now() + BOUND;
    while !fixture.listed().iter().any(|tab| {
        tab["id"] == terminal["id"]
            && tab["generation"] == terminal["generation"]
            && tab["state"] == "exited"
    }) {
        assert!(
            Instant::now() < deadline,
            "fixture generation did not exit: {terminal}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn launch_gate_and_consent_precede_the_owner_card() {
    let mut fixture = Fixture::new(FakeContainment::Cgroup);
    enable_natural_exit(&fixture);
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

    finish_generation(&mut fixture, &started);
    let mut session = open_session(&fixture, &mut *owner, &mut *outside);
    let next = ok(send(&fixture, &mut *session, "agent.start", &args, None));
    assert_eq!(next["terminal"]["generation"], 2);
    finish_generation(&mut fixture, &next);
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
        if changed == "saved" {
            enable_natural_exit(&fixture);
        }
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
            finish_generation(&mut fixture, &started);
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
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    ok(fixture.core.request(
        &mut *owner,
        40,
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    ));
    let mut args = fixture.start_args();
    args["role"] = json!({"key":"worker","title":"Worker"});
    args["control"] = json!({"set":"worker"});
    let started = ok(send(&fixture, &mut *owner, "agent.start", &args, None));
    let role = &started["role"]["id"];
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

fn sandbox_fixture() -> Fixture {
    Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |config| {
            let dir = config.root.join("ade/config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("config.toml"),
                "recovery_confirm_ms = 5000\nrecovery_watch_ms = 300\nrecovery_retry_ms = 10\nmove_confirm_ms = 5000\n",
            ).unwrap();
        },
        None,
        start_simulated,
    )
}

fn start_simulated(mut platform: Platform, machine: &Arc<FakeHandle>, _: &Path) -> Core {
    platform.sandbox = Arc::new(SimulatedWorktreeSandbox);
    Core::start(platform, machine.another_instance())
}

fn sandbox_start(fixture: &mut Fixture) -> Value {
    let mut args = fixture.start_args();
    args["cwd"] = json!({"kind":"worktree","worktree_id":linked_checkout(fixture)});
    args["sandbox"] = json!("worktree");
    ok(fixture.write("agent.start", args))
}

#[test]
fn an_outside_cli_needs_approval_to_launch_and_the_owner_holds_the_approved_mode() {
    let mut fixture = sandbox_fixture();
    let account = fixture.account();
    allowed(&mut fixture, &account);
    let project = fixture.project.clone();
    let mut owner = connect_control(&fixture, json!({"scheme":"peer"}));
    ok(fixture.core.request(
        &mut *owner,
        40,
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    ));
    let mut args = fixture.start_args();
    args["role"] = json!({"key":"worker","title":"Worker"});
    args["control"] = json!({"set":"worker"});
    args["cwd"] = json!({"kind":"worktree","worktree_id":linked_checkout(&fixture)});
    let first = ok(send(&fixture, &mut *owner, "agent.start", &args, None));
    let role = &first["role"]["id"];
    let mut outside = connect_control(&fixture, json!({"scheme":"cli-approval"}));
    let set = json!({"role_id":role,"sandbox":"worktree"});
    assert_eq!(
        failed(
            fixture
                .core
                .request(&mut *outside, 42, "role.set_sandbox", set),
            "permission_denied",
            false
        )["reason"],
        "owner_only"
    );

    let mut replace = target(&first);
    replace["session"] = json!("new");
    replace["sandbox"] = json!("worktree");
    let pending = failed(
        send(&fixture, &mut *outside, "agent.relaunch", &replace, None),
        "approval_required",
        false,
    );
    decide(&fixture, &mut *owner, &pending["approval_id"]);
    let launched = ok(send(
        &fixture,
        &mut *outside,
        "agent.relaunch",
        &replace,
        Some(&pending["approval_id"]),
    ));
    assert_eq!(launched["terminal"]["agent"]["sandbox"], "worktree");
    let mut delegate = open_session(&fixture, &mut *owner, &mut *outside);
    let clear = fixture.core.request(
        &mut *delegate,
        43,
        "role.set_sandbox",
        json!({"role_id":role,"sandbox":"off"}),
    );
    assert_eq!(
        failed(clear, "permission_denied", false)["reason"],
        "sandbox_set_by_owner"
    );
}

#[cfg(feature = "test-loopback")]
#[test]
fn ade_cli_parses_each_sandbox_command_and_rejects_invalid_values() {
    let root = tempfile::tempdir().unwrap();
    let brief = root.path().join("brief.txt");
    fs::write(&brief, "Run the fixture role.\n").unwrap();
    let run = |args: &[&str], exit, codes: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--ade-cli", "--json", "--project", "fixture"])
            .args(args)
            .env_remove("ADE_CONTROL_FILE")
            .env_remove("ADE_ROLE_ID")
            .env("ADE_TEST_HOOK_ROOT", root.path())
            .env("ADE_TEST_HOOK_INSTANCE", "sandboxcli")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(exit), "{args:?}: {stderr}");
        let error: Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
        assert!(
            codes.contains(&error["code"].as_str().unwrap()),
            "{args:?}: {error}"
        );
    };
    for (base, flag) in [
        (&["role", "set-sandbox", "worker"][..], false),
        (
            &[
                "role",
                "start",
                "worker",
                "--main",
                "--client",
                "claude_code",
                "--brief",
                brief.to_str().unwrap(),
            ][..],
            true,
        ),
        (&["role", "relaunch", "worker", "--new"][..], true),
    ] {
        let mut args = base.to_vec();
        if flag {
            args.push("--sandbox");
        }
        let unreachable = &["core_not_running", "core_unreachable"];
        for (mode, exit, codes) in [
            ("off", 7, &unreachable[..]),
            ("worktree", 7, &unreachable[..]),
            ("strict", 2, &["usage"][..]),
        ] {
            args.push(mode);
            run(&args, exit, codes);
            args.pop();
        }
    }
    run(&["role", "set-sandbox", "--bad", "worktree"], 2, &["usage"]);
}

fn until<T>(what: &str, mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn sandbox_reading(fixture: &Fixture, account: &Value, full: bool, source: &str) {
    let now = chrono::Utc::now();
    let reading = json!({
        "source":source,"read_at":now.to_rfc3339(),
        "verdict":if full {"full"} else {"room"},
        "windows":[{"name":"five_hour","used_percent":if full {100} else {10},
            "reached":full,"window_minutes":300,
            "resets_at":(now + chrono::TimeDelta::seconds(if full {6} else {3600})).to_rfc3339()}],
    });
    fixture.db().execute(
        "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
        params![account.as_str().unwrap(), reading.to_string(), now.timestamp_millis()],
    ).unwrap();
}

fn sandbox_fixture_client(fixture: &Fixture, crash: Arc<AtomicBool>) {
    let default_home = fixture.account_home.clone();
    fixture.machine.register_program(
        fixture.bin.join("claude"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let config = process
                    .environment()
                    .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map_or_else(|| default_home.clone(), PathBuf::from);
                let status = json!({"configDirectory":config,"authMethod":"claude.ai"});
                process.write_out(status.to_string().as_bytes()).unwrap();
            } else if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
            } else {
                process.write_out(b"ADE role fixture\n").unwrap();
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(60) {
                    if crash.swap(false, Ordering::AcqRel) {
                        process.exit(1);
                        return;
                    }
                    if !matches!(process.sleep(Duration::from_millis(20)), Ok(None)) {
                        return;
                    }
                }
            }
        }),
    );
}

fn sandbox_report(fixture: &mut Fixture, tab: &Value, event: &str, payload: Value) {
    fixture.core.write(&mut *fixture.connection, &json!({
        "t":"ntf","op":"adapter.report","args":{
            "terminal_id":tab["id"],"generation":tab["generation"],"source":"claude_hook",
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false,
        }
    }));
}

fn assert_sandbox_recovery(cause: &str) {
    let mut fixture = sandbox_fixture();
    let crash = Arc::new(AtomicBool::new(false));
    if cause == "crash" {
        sandbox_fixture_client(&fixture, crash.clone());
    }
    let account = fixture.account();
    ok(fixture.read(
        "account.update",
        json!({"account_id":account,"overage":"none"}),
    ));
    let first = sandbox_start(&mut fixture);
    fixture.verify(&first, "startup");
    let role = &first["role"]["id"];
    let mut policy = json!({"role_id":role,"on_reboot":cause == "reboot","on_reset":cause == "reset",
        "on_crash":cause == "crash","authority":"ade","expect_revision":0});
    if cause == "crash" {
        policy["pm_role_id"] = role.clone();
    }
    ok(fixture.read("role.recovery.set", policy));
    if cause == "reset" {
        let tab = &first["terminal"];
        sandbox_report(
            &mut fixture,
            tab,
            "StopFailure",
            json!({
                "hook_event_name":"StopFailure","error":"rate_limit","session_id":tab["agent"]["session"]["id"],
            }),
        );
        until("generation 1 at its limit", || {
            (fixture.listed()[0]["agent"]["state"] == "at_limit").then_some(())
        });
    }
    sandbox_reading(&fixture, &account, cause == "reset", "claude_statusline");
    if cause == "crash" {
        crash.store(true, Ordering::Release);
    } else {
        fixture.core.stop(&mut *fixture.connection);
        (fixture.core, fixture.connection) = connect_with_core(
            fixture.machine.another_instance(),
            &fixture.machine,
            &fixture.bin,
            None,
            start_simulated,
        );
        if cause == "reset" {
            until("reset recovery waiting for room", || {
                let view = ok(fixture.read("role.list", json!({})))["roles"][0].clone();
                (view["recovery"]["waiting"] == "limit").then_some(())
            });
            assert_eq!(fixture.listed()[0]["generation"], 1);
            sandbox_reading(&fixture, &account, false, "claude_statusline");
        }
    }

    let tab = until("recovered generation 2", || {
        fixture
            .listed()
            .into_iter()
            .find(|tab| tab["generation"] == 2 && tab["state"] == "running")
    });
    assert_eq!(tab["id"], first["terminal"]["id"]);
    assert_eq!(tab["agent"]["sandbox"], "worktree");
    fixture.verify(&json!({"terminal":tab}), "resume");
    let view = until("confirmed recovery", || {
        let role = ok(fixture.read("role.list", json!({})))["roles"][0].clone();
        (role["recovery"]["last"]["outcome"] == "recovered").then_some(role)
    });
    assert_eq!(view["recovery"]["last"]["cause"], cause);
    assert_eq!(view["sandbox"], "worktree");
}

#[test]
fn crash_recovery_launches_generation_two_in_the_worktree_sandbox() {
    assert_sandbox_recovery("crash");
}

#[test]
fn restart_recovery_launches_generation_two_in_the_worktree_sandbox() {
    assert_sandbox_recovery("reboot");
}

#[test]
fn limit_recovery_launches_generation_two_in_the_worktree_sandbox() {
    assert_sandbox_recovery("reset");
}

#[test]
fn an_account_move_from_worktree_to_off_restores_worktree_after_rollback() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no Claude probe, and the native fixture is qualified only on Linux",
        );
        return; // This flow exercises the native Linux Claude usage reader.
    }
    let mut fixture = sandbox_fixture();
    sandbox_fixture_client(&fixture, Arc::new(AtomicBool::new(false)));
    let source = fixture.account();
    let other_home = fixture.account_home.with_file_name("move-target");
    fs::create_dir_all(&other_home).unwrap();
    let target = ok(fixture.write("account.register", json!({
        "client":"claude_code","kind":"subscription","label":"Move target","path":other_home,"overage":"none",
    })))["account"]["id"].clone();
    let sign_in = ok(fixture.read("account.check_sign_in", json!({"account_id":target})));
    assert_eq!(sign_in["account"]["sign_in"]["state"], "signed_in");
    sandbox_reading(&fixture, &target, false, "claude_usage_command");
    let first = sandbox_start(&mut fixture);
    fixture.verify(&first, "startup");
    let transcript = fixture.transcript(&first);
    fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
    let session_id = &first["terminal"]["agent"]["session"]["id"];
    let mut sender = connect_control(&fixture, json!({"scheme":"peer"}));
    write(
        &fixture,
        &mut *sender,
        "agent.relaunch",
        &json!({
            "role_id":first["role"]["id"],"expect_generation":1,"session":"resume","account_id":target,"sandbox":"off",
        }),
        None,
        Uuid::now_v7(),
    );

    for (generation, mode, account) in [(2, "off", &target), (3, "worktree", &source)] {
        let tab = until("the move generation", || {
            fixture
                .listed()
                .into_iter()
                .find(|tab| tab["generation"] == generation && tab["state"] == "running")
        });
        assert_eq!(tab["id"], first["terminal"]["id"]);
        assert_eq!(tab["agent"]["sandbox"], mode);
        assert_eq!(&tab["accounts"][0]["account_id"], account);
        // Reporting the source transcript is wrong for the target and right for the rollback.
        sandbox_report(
            &mut fixture,
            &tab,
            "SessionStart",
            json!({
                "session_id":session_id,"source":"resume","transcript_path":transcript,
            }),
        );
    }
    let reply = fixture.core.read(&mut *sender);
    assert_eq!(
        failed(reply, "not_resumable", true)["outcome"],
        "rolled_back"
    );
    assert_eq!(
        ok(fixture.read("role.list", json!({})))["roles"][0]["sandbox"],
        "worktree"
    );
}

/// A sandbox the core takes for a real one, so that it builds the mounts. Nothing is contained: the
/// wrapper hands back the simulated client's own launch and keeps what was mounted for writing.
#[derive(Default)]
struct MountingSandbox {
    launches: Mutex<Vec<Vec<PathBuf>>>,
}

impl ade_platform::Sandbox for MountingSandbox {
    fn capability(&self) -> ade_platform::SandboxCapability {
        ade_platform::SandboxCapability::Bubblewrap {
            program: PathBuf::from("fixture-bwrap"),
            version: "fixture".into(),
        }
    }

    fn worktree_unavailable(
        &self,
        _: &dyn ade_platform::PtySystem,
        _: bool,
    ) -> Option<&'static str> {
        None
    }

    fn is_socket(&self, _: &Path) -> bool {
        true
    }

    fn wrap(
        &self,
        spec: &ade_platform::LaunchSpec,
        profile: &ade_platform::SandboxProfile,
    ) -> Result<ade_platform::LaunchSpec, PlatformError> {
        let writable = profile.mounts.iter().filter_map(|mount| match mount {
            ade_platform::SandboxMount::Bind {
                source,
                access: ade_platform::MountAccess::ReadWrite,
                ..
            } => Some(source.clone()),
            _ => None,
        });
        self.launches.lock().unwrap().push(writable.collect());
        Ok(spec.clone())
    }

    fn confirm(
        &self,
        _: &ade_platform::LaunchSpec,
        _: &dyn ade_platform::ProcessTree,
    ) -> Result<Option<u32>, PlatformError> {
        Ok(None)
    }
}

const GIT_FOLDER: &str = "ADE_FIXTURE_GIT_FOLDER";

/// A fake program is not told its working folder, and Git answers by it.
struct GitFolder(Arc<dyn ade_platform::ProcessSupervisor>);

impl ade_platform::ProcessSupervisor for GitFolder {
    fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
        self.0.recorded_cgroup_contains(path, pid)
    }

    fn spawn_piped(
        &self,
        spec: &ade_platform::LaunchSpec,
        stdio: ade_platform::PipedStdio,
    ) -> Result<ade_platform::PipedChild, PlatformError> {
        let mut spec = spec.clone();
        spec.env.set(GIT_FOLDER, &spec.cwd);
        self.0.spawn_piped(&spec, stdio)
    }

    fn find_survivors(
        &self,
        recorded: &[ade_platform::RecordedTree],
    ) -> Result<Vec<ade_platform::Survivors>, PlatformError> {
        self.0.find_survivors(recorded)
    }

    fn kill_survivor(
        &self,
        survivor: &ade_platform::ExactSurvivor,
    ) -> Result<ade_platform::KillOutcome, PlatformError> {
        self.0.kill_survivor(survivor)
    }

    fn current(&self) -> Result<ade_platform::ProcessIdentity, PlatformError> {
        self.0.current()
    }

    fn boot_id(&self) -> BootId {
        self.0.boot_id()
    }

    fn current_user(&self) -> ade_platform::UserId {
        self.0.current_user()
    }

    fn processes_in(
        &self,
        dir: &ade_platform::CanonicalPath,
    ) -> Option<Vec<ade_platform::ProcessIn>> {
        self.0.processes_in(dir)
    }
}

fn host_git(folder: &Path, args: &[&str]) {
    let output = std::process::Command::new("/usr/bin/git")
        .current_dir(folder)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "Git fixture failed at {args:?}");
}

struct MountingRestart {
    fixture: Fixture,
    sandbox: Arc<MountingSandbox>,
    /// The repository's common directory and the role's linked worktree.
    common: PathBuf,
    work: PathBuf,
    /// Generation 1, working, with the sandbox off.
    first: Value,
}

/// A working role in a real linked worktree, under `MountingSandbox`, with its sandbox still off.
fn mounting_restart() -> MountingRestart {
    let sandbox = Arc::new(MountingSandbox::default());
    let mut checkout = None;
    let mut fixture = Fixture::with_core(
        FakeContainment::Cgroup,
        None,
        |_| {},
        None,
        |mut platform, machine, bin| {
            let paths = platform.paths.clone();
            let db = Connection::open(paths.dirs().state.join("ade.sqlite3")).unwrap();
            let (project, main): (String, String) = db
                .query_row("SELECT id, canonical_path FROM projects", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .unwrap();
            let main = PathBuf::from(main);
            let work = main.with_file_name(".worktrees").join("fixture/sandbox");
            host_git(&main, &["init", "-b", "main"]);
            host_git(&main, &["commit", "--allow-empty", "-m", "fixture"]);
            host_git(
                &main,
                &[
                    "worktree",
                    "add",
                    "-b",
                    "sandbox-fixture",
                    work.to_str().unwrap(),
                ],
            );
            let canonical = paths.canonicalize(&work).unwrap();
            let common = paths.canonicalize(&main.join(".git")).unwrap();
            let admin = paths
                .canonicalize(&common.as_path().join("worktrees/sandbox"))
                .unwrap();
            let tree = Uuid::now_v7().to_string();
            // Seen after `git worktree add`: an older time makes reconciliation replace the row.
            let seen = chrono::Utc::now().timestamp_millis();
            db.execute(
                "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, admin_dir, location, origin, branch, state, created_at, updated_at, seen_at)
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5, 'sibling', 'ade', 'sandbox-fixture', 'ready', 1, ?6, ?6)",
                params![
                    tree,
                    project,
                    canonical.as_str(),
                    paths.file_id(canonical.as_path()).unwrap().as_str(),
                    admin.as_str(),
                    seen,
                ],
            )
            .unwrap();
            // The mounts name real files: the client, and the endpoint's socket below.
            fs::create_dir_all(bin).unwrap();
            for name in ["claude", "git"] {
                fs::write(bin.join(name), b"").unwrap();
            }
            machine.register_program(
                bin.join("git"),
                Arc::new(|process, args| {
                    let env = process.environment();
                    let output = std::process::Command::new("/usr/bin/git")
                        .current_dir(env.get(OsStr::new(GIT_FOLDER)).unwrap())
                        .env_clear()
                        .envs(env.iter())
                        .env("PATH", "/usr/bin:/bin")
                        .args(args)
                        .output()
                        .unwrap();
                    let _ = process.write_out(&output.stdout);
                    process.exit(output.status.code().unwrap_or(1) as u32);
                }),
            );
            let ade_platform::EndpointAddress::UnixSocket(socket) = platform.ipc.address().unwrap()
            else {
                panic!("the Linux fixture listens on a Unix socket");
            };
            checkout = Some((
                tree,
                common.as_path().to_owned(),
                canonical.as_path().to_owned(),
                socket,
            ));
            platform.processes = Arc::new(GitFolder(platform.processes));
            platform.sandbox = sandbox.clone();
            Core::start(platform, machine.another_instance())
        },
    );
    let (tree, common, work, socket) = checkout.unwrap();
    // The fake listener holds its address in memory; the sandbox mounts the path.
    fs::write(socket, b"").unwrap();
    fixture.account();
    let mut args = fixture.start_args();
    args["cwd"] = json!({"kind":"worktree","worktree_id":tree});
    let first = ok(fixture.write("agent.start", args));
    assert_eq!(first["terminal"]["agent"]["sandbox"], "off");
    fixture.verify(&first, "startup");
    let session = &first["terminal"]["agent"]["session"]["id"];
    sandbox_report(
        &mut fixture,
        &first["terminal"],
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":session}),
    );
    until("generation 1 at work", || {
        (fixture.listed()[0]["agent"]["state"] == "running").then_some(())
    });
    MountingRestart {
        fixture,
        sandbox,
        common,
        work,
        first,
    }
}

#[test]
fn a_restart_into_the_sandbox_mounts_the_linked_worktree_in_generation_two() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return; // The mounts are Bubblewrap's.
    }
    let MountingRestart {
        mut fixture,
        sandbox,
        common,
        work,
        first,
    } = mounting_restart();
    let restarted = ok(fixture.relaunch(&first, "new", json!({"sandbox":"worktree"})));
    assert_eq!(restarted["terminal"]["generation"], 2);
    assert_eq!(restarted["terminal"]["agent"]["sandbox"], "worktree");
    assert_eq!(restarted["role"]["sandbox"], "worktree");
    assert_eq!(fixture.listed()[0]["state"], "running");
    let launches = sandbox.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    for source in [work, common.join("logs/refs/remotes")] {
        assert!(launches[0].contains(&source), "{source:?}: {launches:?}");
    }
}

#[test]
fn a_restart_into_the_sandbox_refuses_a_linked_mount_source_and_keeps_the_role_working() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return; // The mounts are Bubblewrap's.
    }
    let MountingRestart {
        mut fixture,
        sandbox,
        common,
        first,
        ..
    } = mounting_restart();
    let elsewhere = fixture.account_home.with_file_name("redirected-remotes");
    fs::create_dir(&elsewhere).unwrap();
    ade_platform::fixture_fs::link_directory(&elsewhere, &common.join("logs/refs/remotes"))
        .unwrap();

    let refused = fixture.relaunch(&first, "new", json!({"sandbox":"worktree"}));
    assert_eq!(
        refused["error"]["message"],
        "A sandbox path was moved or redirected"
    );
    failed(refused, "spawn_failed", false);
    fixture.assert_identity(&first, &first);
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["state"], "running");
    assert_eq!(tab["process"], first["terminal"]["process"]);
    assert_eq!(tab["agent"]["state"], "running");
    assert_eq!(tab["agent"]["sandbox"], "off");
    assert_eq!(
        ok(fixture.read("role.list", json!({})))["roles"][0]["sandbox"],
        "off"
    );
    assert!(sandbox.launches.lock().unwrap().is_empty());
}

#[test]
fn a_restart_within_the_sandbox_rebuilds_mounts_in_generation_three() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return; // The mounts are Bubblewrap's.
    }
    let MountingRestart {
        mut fixture,
        sandbox,
        common,
        work,
        first,
    } = mounting_restart();
    let second = ok(fixture.relaunch(&first, "new", json!({"sandbox":"worktree"})));
    assert_eq!(second["terminal"]["generation"], 2);
    assert_eq!(second["terminal"]["agent"]["sandbox"], "worktree");
    assert_eq!(second["role"]["sandbox"], "worktree");
    fixture.verify(&second, "startup");
    let session = &second["terminal"]["agent"]["session"]["id"];
    sandbox_report(
        &mut fixture,
        &second["terminal"],
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":session}),
    );
    until("generation 2 at work in the sandbox", || {
        let tab = &fixture.listed()[0];
        (tab["generation"] == 2
            && tab["state"] == "running"
            && tab["agent"]["state"] == "running"
            && tab["agent"]["sandbox"] == "worktree")
            .then_some(())
    });
    assert_eq!(sandbox.launches.lock().unwrap().len(), 1);
    let remotes = common.join("logs/refs/remotes");
    fs::remove_dir(&remotes).unwrap();

    let third = ok(fixture.relaunch(&second, "new", json!({})));
    assert_eq!(third["terminal"]["generation"], 3);
    assert_eq!(third["terminal"]["agent"]["sandbox"], "worktree");
    assert_eq!(third["role"]["sandbox"], "worktree");
    assert_eq!(fixture.listed()[0]["state"], "running");
    fixture.assert_identity(&second, &third);
    let launches = sandbox.launches.lock().unwrap();
    assert_eq!(launches.len(), 2);
    assert!(remotes.is_dir());
    for mounted in launches.iter() {
        for source in [&work, &remotes] {
            assert!(mounted.contains(source), "{source:?}: {mounted:?}");
        }
    }
}

const HANDOVER_TRANSCRIPT: &str = "Continue with the work already in this checkout.";

fn mounting_handover() -> MountingRestart {
    let case = mounting_restart();
    let account = &case.first["terminal"]["accounts"][0]["account_id"];
    sandbox_reading(&case.fixture, account, false, "claude_statusline");
    let line = json!({"type":"user","message":{"content":HANDOVER_TRANSCRIPT}});
    fs::write(case.fixture.transcript(&case.first), format!("{line}\n")).unwrap();
    case
}

fn sandbox_handover_args(first: &Value) -> Value {
    json!({
        "role_id": first["role"]["id"],
        "expect_generation": first["terminal"]["generation"],
        "session": "new",
        "sandbox": "worktree",
        "handover": {"note":"skip","confirm":false},
    })
}

fn redirect_handover_mount(case: &MountingRestart) {
    let elsewhere = case
        .fixture
        ._root
        .path()
        .join("handover-redirected-remotes");
    fs::create_dir(&elsewhere).unwrap();
    ade_platform::fixture_fs::link_directory(&elsewhere, &case.common.join("logs/refs/remotes"))
        .unwrap();
}

fn assert_handover_mount_failure(reply: Value, admitted: bool) {
    assert_eq!(
        reply["error"]["details"]["platform_code"], "sandbox_launch_failed",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["message"], "A sandbox path was moved or redirected",
        "{reply}"
    );
    failed(reply, "spawn_failed", admitted);
}

fn handover_generations_after(case: &MountingRestart, generation: i64) -> i64 {
    let terminal = case.first["terminal"]["id"].as_str().unwrap();
    case.fixture
        .db()
        .query_row(
            "SELECT count(*) FROM generations WHERE terminal_id = ?1 AND n > ?2",
            params![terminal, generation],
            |row| row.get(0),
        )
        .unwrap()
}

fn assert_handover_source_running(case: &mut MountingRestart) {
    case.fixture.assert_identity(&case.first, &case.first);
    let source = &case.first["terminal"];
    let tab = case.fixture.listed().remove(0);
    assert_eq!(tab["state"], "running", "{tab}");
    assert_eq!(tab["process"], source["process"], "{tab}");
    let pid = source["process"]["pid"]
        .as_u64()
        .unwrap()
        .try_into()
        .unwrap();
    assert!(case.fixture.machine.identity_of(pid).is_some());
    assert_eq!(
        tab["agent"]["session"]["id"],
        source["agent"]["session"]["id"]
    );
    assert_eq!(tab["agent"]["session"]["verification"], "verified");
    assert_eq!(tab["agent"]["sandbox"], "off");
    assert_eq!(handover_generations_after(case, 1), 0);
    assert!(case.sandbox.launches.lock().unwrap().is_empty());
}

#[test]
fn a_handover_into_the_sandbox_refuses_a_redirected_mount_before_admission() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return;
    }
    let mut case = mounting_handover();
    redirect_handover_mount(&case);
    let reply = case
        .fixture
        .write("agent.relaunch", sandbox_handover_args(&case.first));

    assert_handover_mount_failure(reply, false);
    assert_handover_source_running(&mut case);
    let role = case.first["role"]["id"].as_str().unwrap();
    let handovers: i64 = case
        .fixture
        .db()
        .query_row(
            "SELECT count(*) FROM role_handovers WHERE role_id = ?1",
            [role],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(handovers, 0);
    let roles = ok(case.fixture.read("role.list", json!({})));
    assert_eq!(roles["roles"][0]["sandbox"], "off");
    assert!(roles["roles"][0]["handover"].is_null());
}

#[test]
fn a_handover_into_the_sandbox_starts_one_successor_when_mounts_are_intact() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return;
    }
    let mut case = mounting_handover();
    let result = ok(case
        .fixture
        .write("agent.relaunch", sandbox_handover_args(&case.first)));

    let handover = &result["handover"];
    assert_eq!(handover["phase"], "done", "{result}");
    assert_eq!(handover["from"]["generation"], 1);
    assert_eq!(handover["to"]["generation"], 2);
    assert_eq!(handover["pack_kept"], true);
    let id = handover["id"].as_str().unwrap();
    let pack = case.work.join(".adehq/handover").join(id);
    let transcript = fs::read_to_string(pack.join("transcript.md")).unwrap();
    assert!(transcript.contains(HANDOVER_TRANSCRIPT), "{transcript}");

    case.fixture.assert_identity(&case.first, &result);
    let tab = case.fixture.listed().remove(0);
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["state"], "running");
    assert_ne!(tab["process"], case.first["terminal"]["process"]);
    assert!(tab["agent"]["session"]["id"].is_string(), "{tab}");
    assert_ne!(
        tab["agent"]["session"]["id"],
        case.first["terminal"]["agent"]["session"]["id"]
    );
    assert_eq!(tab["agent"]["sandbox"], "worktree");
    assert_eq!(result["role"]["sandbox"], "worktree");
    assert_eq!(handover_generations_after(&case, 2), 0);

    let launches = case.sandbox.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    for source in [case.work, case.common.join("logs/refs/remotes")] {
        assert!(launches[0].contains(&source), "{source:?}: {launches:?}");
    }
}

#[cfg(feature = "test-loopback")]
struct ReleaseHandoverStop(PathBuf);

#[cfg(feature = "test-loopback")]
impl Drop for ReleaseHandoverStop {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, b"");
    }
}

#[cfg(feature = "test-loopback")]
#[test]
fn a_handover_into_the_sandbox_keeps_the_source_if_a_mount_changes_after_admission() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return;
    }
    const PAUSE: &str = "ADE_HANDOVER_MOUNT_PAUSE";
    let point = "handover_stopping";
    let Some(pause) = std::env::var_os(PAUSE) else {
        let pause = tempfile::tempdir().unwrap();
        let test = format!(
            "{}::a_handover_into_the_sandbox_keeps_the_source_if_a_mount_changes_after_admission",
            module_path!().split_once("::").unwrap().1,
        );
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env(PAUSE, pause.path())
            .env(
                "ADE_TEST_CREATE_FAULT",
                format!("{point}=pause:{}", pause.path().display()),
            )
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{stderr}"
        );
        return;
    };
    let pause = PathBuf::from(pause);
    let mut case = mounting_handover();
    let mut sender = connect_control(&case.fixture, json!({"scheme":"peer"}));
    let release = ReleaseHandoverStop(pause.join(format!("{point}.go")));
    write(
        &case.fixture,
        &mut *sender,
        "agent.relaunch",
        &sandbox_handover_args(&case.first),
        None,
        Uuid::now_v7(),
    );
    until("the handover stop fence", || {
        pause
            .join(format!("{point}.reached"))
            .is_file()
            .then_some(())
    });
    assert_handover_source_running(&mut case);
    let roles = ok(case.fixture.read("role.list", json!({})));
    let held = &roles["roles"][0]["handover"];
    assert_eq!(held["phase"], "stopping", "{held}");
    assert_eq!(held["running"], "outgoing", "{held}");
    assert_eq!(held["input_held"], true, "{held}");
    redirect_handover_mount(&case);
    drop(release);

    let reply = case.fixture.core.read(&mut *sender);
    assert_handover_mount_failure(reply, true);
    let roles = ok(case.fixture.read("role.list", json!({})));
    let failed = &roles["roles"][0]["handover"];
    assert_eq!(failed["phase"], "failed", "{failed}");
    assert_eq!(failed["failure"]["phase"], "stopping", "{failed}");
    assert_eq!(failed["failure"]["code"], "spawn_failed", "{failed}");
    assert_eq!(
        failed["failure"]["reason"], "sandbox_launch_failed",
        "{failed}"
    );
    assert_eq!(failed["running"], "outgoing", "{failed}");
    assert_eq!(failed["input_held"], false, "{failed}");
    assert!(failed["to"]["generation"].is_null(), "{failed}");
    assert_eq!(roles["roles"][0]["sandbox"], "off");
    assert_handover_source_running(&mut case);
}
