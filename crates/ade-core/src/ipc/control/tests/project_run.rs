use super::{BOUND, Client, Core, FEATURES, Launch, ok, read_proof, reason, stop};
use crate::{
    store::{Change, tasks::NewMail},
    supervisor::now,
    wire::{
        agents::AdapterAgentMode,
        tasks::{TaskActor, TaskMailKind, TaskMailbox},
    },
};
use ade_platform::fake::{Event, FakeContainment, ProcCtx};
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, atomic::Ordering, mpsc},
    time::Duration,
};
use uuid::Uuid;

const LABEL: &str = "Build";
const FAIL: &str = "exit 7";
const OUTPUT: &str = "build diagnostics";

fn register_shell(core: &Core, program: impl Fn(ProcCtx, Vec<String>) + Send + Sync + 'static) {
    let path = core
        .service()
        .platform
        .shells
        .default_shell()
        .unwrap()
        .program;
    fs::write(&path, "").unwrap();
    core.machine.register_program(path, Arc::new(program));
}

fn register_failing_shell(core: &Core) {
    register_shell(core, |process, args| {
        assert_eq!(args, ["-c", FAIL]);
        process.write_out(OUTPUT.as_bytes()).unwrap();
        process.exit(7);
    });
}

fn features() -> Vec<&'static str> {
    let mut features = FEATURES.to_vec();
    features.push("project_run");
    features
}

async fn owner(core: &Core) -> Client {
    drop(core.owner().await);
    let (client, welcome) = core.hello(core.owner_pid, None, &features()).await;
    assert_eq!(welcome["principal"]["kind"], "owner");
    client
}

async fn role(core: &Core, launch: &Launch) -> Client {
    let (client, welcome) = core
        .hello(
            launch.pid,
            Some(json!({"scheme":"role-capability","proof":read_proof(launch)})),
            &features(),
        )
        .await;
    assert_eq!(welcome["principal"]["kind"], "role");
    client
}

async fn bind(client: &mut Client, project: &str, command: &str) {
    let response = client
        .mutation(
            "project.run.set",
            json!({"project_id":project,"label":LABEL,"command":command,"checkout":{"kind":"main"}}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&response), &json!({}));
}

async fn show(client: &mut Client, project: &str) -> Value {
    let response = client
        .req("project.run.show", json!({"project_id":project}))
        .await;
    ok(&response).clone()
}

async fn start(client: &mut Client, project: &str, confirm: bool) -> Value {
    let state = show(client, project).await;
    let binding = &state["binding"];
    let mut args = json!({"project_id":project,"revision":binding["revision"]});
    if confirm {
        args["confirm"] = binding["terms"].clone();
    }
    client
        .mutation("project.run.start", args, Uuid::now_v7())
        .await
}

async fn run_with_state(client: &mut Client, project: &str, state: &str) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let view = show(client, project).await;
            if view["run"]["state"] == state {
                return view["run"].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("project Run never became {state}"))
}

async fn inbox(client: &mut Client) -> Vec<Value> {
    ok(&client.req("mail.inbox", json!({})).await)["messages"]
        .as_array()
        .unwrap()
        .clone()
}

fn assert_failure_mail(messages: &[Value], project: &str, role: &Value, cwd: &Value) {
    assert_eq!(messages.len(), 1, "{messages:?}");
    let message = &messages[0];
    assert_eq!(message["project_id"], project);
    assert_eq!(message["to"], json!({"kind":"role","role_id":role}));
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(&format!("Command: {FAIL}\n")), "{text}");
    assert!(
        text.contains(&format!("Working directory: {}\n", cwd.as_str().unwrap())),
        "{text}"
    );
    assert!(text.contains("Exit code: 7\n"), "{text}");
    assert!(text.contains(OUTPUT), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_binding_records_the_author_notifies_owner_and_resets_confirmation() {
    let core = Core::start(FakeContainment::Cgroup);
    register_failing_shell(&core);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (worker, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let mut worker_client = role(&core, &launch).await;

    bind(&mut worker_client, &project, FAIL).await;
    let proposed = show(&mut owner, &project).await;
    assert_eq!(
        proposed["binding"]["bound_by"],
        json!({
            "role_id": worker["role"]["id"], "title": "worker", "client": "claude_code"
        })
    );
    assert!(proposed["binding"]["bound_at"].as_i64().is_some());
    assert_eq!(proposed["binding"]["confirmed"], false);
    let notes = owner
        .req("mail.list", json!({"project_id":project,"to_owner":true}))
        .await;
    let messages = ok(&notes)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["to"], json!({"kind":"owner"}));
    assert_eq!(messages[0]["kind"], "note");
    let note = messages[0]["text"].as_str().unwrap();
    for expected in ["worker", LABEL, FAIL] {
        assert!(note.contains(expected), "{note}");
    }

    ok(&start(&mut owner, &project, true).await);
    let previous = run_with_state(&mut owner, &project, "failed").await;
    assert_eq!(
        show(&mut owner, &project).await["binding"]["confirmed"],
        true
    );

    bind(&mut worker_client, &project, "exit 0").await;
    let edited = show(&mut owner, &project).await;
    assert_eq!(edited["binding"]["command"], "exit 0");
    assert_ne!(
        edited["binding"]["revision"],
        proposed["binding"]["revision"]
    );
    assert_eq!(edited["binding"]["confirmed"], false);
    let refusal = start(&mut owner, &project, false).await;
    assert_eq!(refusal["error"]["code"], "conflict", "{refusal}");
    assert_eq!(refusal["error"]["details"]["reason"], "run_confirmation");
    assert_eq!(
        show(&mut owner, &project).await["run"]["id"],
        previous["id"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failure_mail_prefers_the_running_binder_then_falls_back_to_the_pm() {
    let core = Core::start(FakeContainment::Cgroup);
    register_failing_shell(&core);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (worker, worker_launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let (pm, pm_launch) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let mut worker_client = role(&core, &worker_launch).await;
    let mut pm_client = role(&core, &pm_launch).await;
    bind(&mut worker_client, &project, FAIL).await;
    let cwd = show(&mut owner, &project).await["binding"]["terms"]["cwd"].clone();

    ok(&start(&mut owner, &project, true).await);
    let run = run_with_state(&mut owner, &project, "failed").await;
    assert_eq!(run["delivery"], "queued");
    assert_eq!(run["recipient"]["role_id"], worker["role"]["id"]);
    assert_failure_mail(
        &inbox(&mut worker_client).await,
        &project,
        &worker["role"]["id"],
        &cwd,
    );
    assert!(inbox(&mut pm_client).await.is_empty());
    assert_eq!(worker_launch.input_bytes.load(Ordering::Relaxed), 0);

    ok(&owner
        .mutation("agent.stop", stop(&worker), Uuid::now_v7())
        .await);
    ok(&start(&mut owner, &project, false).await);
    let run = run_with_state(&mut owner, &project, "failed").await;
    assert_eq!(run["delivery"], "queued");
    assert_eq!(run["recipient"]["role_id"], pm["role"]["id"]);
    assert_failure_mail(
        &inbox(&mut pm_client).await,
        &project,
        &pm["role"]["id"],
        &cwd,
    );
    assert_eq!(pm_launch.input_bytes.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_failure_is_picked_up_when_an_eligible_role_starts() {
    let core = Core::start(FakeContainment::Cgroup);
    register_failing_shell(&core);
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (worker, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    bind(&mut role(&core, &launch).await, &project, FAIL).await;
    ok(&owner
        .mutation("agent.stop", stop(&worker), Uuid::now_v7())
        .await);

    let started = start(&mut owner, &project, true).await;
    let cwd = &ok(&started)["terminal"]["cwd"];
    let run = run_with_state(&mut owner, &project, "failed").await;
    assert_eq!(run["delivery"], "offline");
    assert_eq!(run["recipient"]["role_id"], worker["role"]["id"]);

    let (_, unrelated) = core
        .launch(&mut owner, &project, &account, "reviewer", "reviewer")
        .await;
    assert!(inbox(&mut role(&core, &unrelated).await).await.is_empty());
    assert_eq!(show(&mut owner, &project).await["run"], run);

    let (pm, pm_launch) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let picked_up = show(&mut owner, &project).await;
    assert_eq!(picked_up["run"]["id"], run["id"]);
    assert_eq!(picked_up["run"]["delivery"], "queued");
    assert_eq!(picked_up["run"]["recipient"]["role_id"], pm["role"]["id"]);
    assert_failure_mail(
        &inbox(&mut role(&core, &pm_launch).await).await,
        &project,
        &pm["role"]["id"],
        cwd,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_agent_can_wait_read_and_ack_run_mail_with_ordinary_mail_excluded() {
    let core = Core::start(FakeContainment::Cgroup);
    register_failing_shell(&core);
    let mut owner = owner(&core).await;
    let project = core.project("solo");
    let account = core.account(&mut owner).await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    store
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &project,
            mode: AdapterAgentMode::Single,
        }])
        .unwrap();
    let (agent, launch) = core
        .launch(&mut owner, &project, &account, "agent", "agent")
        .await;
    let agent_id = &agent["role"]["id"];
    let mut agent_client = role(&core, &launch).await;
    let ordinary = NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: project.clone(),
        task_id: None,
        from: TaskActor::Owner,
        owner_source: None,
        to: TaskMailbox::Role {
            role_id: agent_id.as_str().unwrap().into(),
        },
        kind: TaskMailKind::Note,
        text: "An ordinary note".into(),
        reply_to: None,
        sent_at: now(),
    };
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutMail(&ordinary)])
        .unwrap();
    let wait_args = json!({"for":[{"kind":"mail"}],"wait_ms":25});
    let empty = agent_client.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&empty), &json!({"messages":[],"more":0}));
    let timed_out = agent_client.req("event.wait", wait_args.clone()).await;
    assert_eq!(ok(&timed_out)["state"], "timeout");
    assert_eq!(ok(&timed_out)["messages"], json!([]));

    let ack = agent_client
        .req("mail.ack", json!({"message_ids":[ordinary.id]}))
        .await;
    reason(&ack, "outside_scope");
    for targets in [
        json!([{"kind":"delivered","message_id":ordinary.id}]),
        json!([{"kind":"mail"},{"kind":"delivered","message_id":ordinary.id}]),
    ] {
        let refusal = agent_client
            .req("event.wait", json!({"for":targets,"wait_ms":25}))
            .await;
        assert_eq!(refusal["error"]["code"], "conflict", "{refusal}");
        assert_eq!(
            refusal["error"]["details"]["reason"],
            "single_agent_project"
        );
    }

    bind(&mut owner, &project, FAIL).await;
    let started = start(&mut owner, &project, true).await;
    let cwd = &ok(&started)["terminal"]["cwd"];
    let run = run_with_state(&mut owner, &project, "failed").await;
    assert_eq!(run["delivery"], "queued");
    assert_eq!(&run["recipient"]["role_id"], agent_id);
    let mut held = None;
    let received = tokio::time::timeout(BOUND, async {
        loop {
            let received = agent_client.req("event.wait", wait_args.clone()).await;
            let result = ok(&received);
            if result["state"] != "timeout" || result["held"] != true {
                break received;
            }
            assert_eq!(
                ade_platform::host_os(),
                ade_platform::HostOs::Macos,
                "{received}"
            );
            assert_eq!(result["messages"], json!([]), "{received}");
            held = Some(received);
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the project run mail wait exceeded {BOUND:?}; last hold: {held:?}")
    });
    let result = ok(&received);
    assert_eq!(result["state"], "met", "{received}");
    let mail = result["messages"].as_array().unwrap();
    assert_failure_mail(mail, &project, agent_id, cwd);
    let messages = inbox(&mut agent_client).await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], mail[0]["id"]);
    let ack = agent_client
        .req("mail.ack", json!({"message_ids":[mail[0]["id"]]}))
        .await;
    assert_eq!(ok(&ack)["messages"][0]["delivery"]["state"], "acked");
    assert!(inbox(&mut agent_client).await.is_empty());
    let ordinary_state: String = core
        .db()
        .query_row(
            "SELECT state FROM messages WHERE id = ?1",
            [&ordinary.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ordinary_state, "queued");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_keeps_the_output_and_preserves_an_exit_that_won_the_race() {
    let core = Core::start(FakeContainment::Cgroup);
    let (ready_tx, ready_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::channel();
    let exit_rx = std::sync::Mutex::new(exit_rx);
    let (exited_tx, exited_rx) = mpsc::channel();
    register_shell(&core, move |process, args| {
        process.write_out(OUTPUT.as_bytes()).unwrap();
        ready_tx.send(()).unwrap();
        match args[1].as_str() {
            "wait" => {
                while matches!(
                    process.next_event(true, BOUND),
                    Ok(Event::Resize(_) | Event::Input(_))
                ) {}
            }
            FAIL => {
                exit_rx.lock().unwrap().recv_timeout(BOUND).unwrap();
                process.exit(7);
                exited_tx.send(()).unwrap();
            }
            command => panic!("unexpected test command {command}"),
        }
    });
    let mut owner = owner(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (pm, launch) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let mut pm_client = role(&core, &launch).await;
    for (command, expected_state) in [("wait", "stopped"), (FAIL, "failed")] {
        bind(&mut owner, &project, command).await;
        let started = start(&mut owner, &project, true).await;
        let id = &ok(&started)["terminal"]["id"];
        ready_rx.recv_timeout(BOUND).unwrap();
        let active = show(&mut owner, &project).await;
        assert_eq!(active["run"]["state"], "active");
        if command == FAIL {
            // Leave this generation registered after its process has exited.
            core.service().pty.pause_exit_monitor(id.as_str().unwrap());
            exit_tx.send(()).unwrap();
            exited_rx.recv_timeout(BOUND).unwrap();
        }

        let reply = owner
            .mutation(
                "project.run.stop",
                json!({"project_id":project,"run_id":active["run"]["id"]}),
                Uuid::now_v7(),
            )
            .await;
        let result = ok(&reply);
        if command == FAIL {
            assert_eq!(result["outcome"], "already_exited");
        } else {
            assert_eq!(result["outcome"], "graceful");
        }
        assert_eq!(&result["terminal"]["id"], id);
        assert_eq!(result["terminal"]["state"], "exited");
        assert!(result["terminal"]["seq_head"].as_u64().unwrap() > 0);
        let after = show(&mut owner, &project).await;
        assert_eq!(after["run"]["state"], expected_state);
        let tabs = owner
            .req("terminal.list", json!({"project_id":project}))
            .await;
        assert!(
            ok(&tabs)["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tab| &tab["id"] == id)
        );

        if command == FAIL {
            assert_eq!(after["run"]["exit_code"], 7);
            assert_eq!(after["run"]["delivery"], "queued");
            assert_failure_mail(
                &inbox(&mut pm_client).await,
                &project,
                &pm["role"]["id"],
                &result["terminal"]["cwd"],
            );
        } else {
            assert_eq!(after["run"]["delivery"], "none");
            assert!(inbox(&mut pm_client).await.is_empty());
        }
    }
}
