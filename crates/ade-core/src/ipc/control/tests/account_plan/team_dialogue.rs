//! A team role started in "Write in Dialogue": who may ask for it, its restart, its refusal,
//! the approval that names it and the sender its brief carries.
use super::*;
use crate::wire::agents::DialogueSender;

fn writes_in_dialogue(result: &Value) -> bool {
    result["terminal"]["agent"]["notes"]
        .as_array()
        .unwrap()
        .contains(&json!("managed_dialogue"))
}

fn dialogue_start(project: &str, client: &str, key: &str, set: &str) -> Value {
    json!({
        "project_id": project, "client": client, "managed": true,
        "role": {"key": key, "title": key}, "cwd": {"kind": "project"},
        "control": {"set": set},
    })
}

async fn stop_role(client: &mut Client, result: &Value) -> Value {
    let target = json!({
        "role_id": result["role"]["id"],
        "expect_generation": result["terminal"]["generation"],
    });
    let stopped = client
        .mutation("agent.stop", target.clone(), Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    target
}

async fn restart(owner: &mut Client, result: &Value, extra: Value) -> Value {
    let mut args = stop_role(owner, result).await;
    args["session"] = json!("new");
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

/// A core with the managed Claude package installed through the loopback registry. The package
/// is qualified on Linux x64 and arm64 only.
async fn dialogue_core() -> Option<Core> {
    use crate::runtime_packages::{
        NpmPackage,
        tests::{install_npm_fixture, linux_platform},
    };

    let core = Core::start(FakeContainment::Cgroup);
    let platform = linux_platform(&core.root.path().join("native"))?;
    let native = match std::env::consts::ARCH {
        "x86_64" => "@anthropic-ai/claude-code-linux-x64",
        "aarch64" => "@anthropic-ai/claude-code-linux-arm64",
        _ => return None,
    };
    let version = include_str!("../../../../../runtime/claude-managed-version.txt").trim();
    let package = NpmPackage {
        runtime: "claude-code",
        version,
        name: "@anthropic-ai/claude-code",
        native,
        executable: std::path::Path::new("package/claude"),
    };
    let mut installer = core.machine.another_instance();
    installer.machine_load = platform.machine_load;
    let program = install_npm_fixture(&installer, &package).await;
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    Some(core)
}

fn assert_client_refused(response: &Value) {
    assert_eq!(response["error"]["code"], "unsupported", "{response}");
    assert_eq!(response["error"]["admitted"], false);
    assert_eq!(response["error"]["details"]["what"], "managed_dialogue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_without_dialogue_is_refused_before_anything_starts() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    // The plan would pick Claude Code, so only the asked client can refuse it.
    let pair = Pair::claude(&core, &mut owner, false).await;
    for client in ["codex", "qwen_code", "antigravity"] {
        let args = dialogue_start(&pair.project, client, "dev", "worker");
        assert_client_refused(&owner.mutation("agent.start", args, Uuid::now_v7()).await);
    }
    let roles = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    assert_eq!(ok(&roles)["roles"], json!([]));
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_that_picks_another_client_refuses_dialogue_instead_of_a_terminal() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol", "gpt-6.1-terra"]);
    codex.reading(&core, 20, now() + 3_600_000);
    plan(&core, &project, &[(&codex, None)], &[], false);
    let args = dialogue_start(&project, "claude_code", "dev", "worker");
    assert_client_refused(&owner.mutation("agent.start", args, Uuid::now_v7()).await);
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_role_keeps_dialogue_over_a_restart_until_it_is_switched_off() {
    let Some(core) = dialogue_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    assert!(writes_in_dialogue(&started));

    let kept = restart(&mut owner, &started, json!({})).await;
    assert_eq!(kept["terminal"]["generation"], 2);
    assert!(writes_in_dialogue(&kept));
    assert_no_launch(&core);

    let off = restart(&mut owner, &kept, json!({"managed": false})).await;
    assert!(!writes_in_dialogue(&off));
    assert_home(&last_launch(&core), &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_a_worker_in_dialogue_and_cannot_change_the_mode_later() {
    let Some(core) = dialogue_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (lead_role, lead_process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let (mut lead, _) = core.capability(&lead_process).await;
    let mut args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    args["prompt"] = json!("Fix the project build");
    let response = lead.mutation("agent.start", args, Uuid::now_v7()).await;
    let worker = ok(&response).clone();
    assert!(writes_in_dialogue(&worker));

    // The queue keeps the sender of the launch brief.
    let terminal = worker["terminal"]["id"].as_str().unwrap();
    let service = core.service();
    let generation = service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .claude_generation(terminal, 1)
        .unwrap()
        .unwrap();
    let assert_signed_by_the_lead = || {
        let senders = service
            .pty
            .dialogue_senders(&service, terminal, &generation)
            .unwrap();
        assert_eq!(
            senders.into_values().collect::<Vec<_>>(),
            [DialogueSender::Role {
                title: "lead".into()
            }]
        );
    };
    assert_signed_by_the_lead();

    let mut target = stop_role(&mut lead, &worker).await;
    for managed in [true, false] {
        let mut again = dialogue_start(&pair.project, "claude_code", "dev", "worker");
        again["managed"] = json!(managed);
        reason(
            &lead.mutation("agent.start", again, Uuid::now_v7()).await,
            "owner_only",
        );
        target["session"] = json!("new");
        target["managed"] = json!(managed);
        reason(
            &lead
                .mutation("agent.relaunch", target.clone(), Uuid::now_v7())
                .await,
            "owner_only",
        );
    }
    target.as_object_mut().unwrap().remove("managed");
    let response = lead
        .mutation("agent.relaunch", target, Uuid::now_v7())
        .await;
    assert!(writes_in_dialogue(ok(&response)));
    assert_no_launch(&core);

    // The lead keeps its name after it is removed.
    stop_role(&mut owner, &lead_role).await;
    let remove = json!({"role_id": lead_role["role"]["id"]});
    ok(&owner.mutation("role.remove", remove, Uuid::now_v7()).await);
    assert_signed_by_the_lead();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_names_dialogue_and_the_approved_role_opens_in_it() {
    let Some(core) = dialogue_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm_process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&pm_process).await;
    // A new lead always waits for the owner.
    let args = dialogue_start(&pair.project, "claude_code", "lead", "lead");
    let pending = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
    let id = pending["error"]["details"]["approval_id"].clone();
    let listed = owner.req("control.approval.list", json!({})).await;
    let card = ok(&listed)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == id)
        .unwrap();
    assert_eq!(card["subject"]["terms"]["managed"], true);
    ok(&owner
        .req(
            "control.approval.decide",
            json!({"approval_id": id, "decision": "approve"}),
        )
        .await);
    pm.id += 1;
    pm.send(&json!({
        "t": "req", "id": pm.id, "op": "agent.start", "op_id": Uuid::now_v7(),
        "approval": {"approval_id": id}, "args": args,
    }))
    .await;
    let response = pm.read().await;
    assert!(writes_in_dialogue(ok(&response)));
}
