use super::*;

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
