//! A team role started in "Write in Dialogue": the choice, its restart and its refusal.
use super::*;

fn writes_in_dialogue(result: &Value) -> bool {
    result["terminal"]["agent"]["notes"]
        .as_array()
        .unwrap()
        .contains(&json!("managed_dialogue"))
}

async fn restart(owner: &mut Client, result: &Value, extra: Value) -> Value {
    let mut args = json!({
        "role_id": result["role"]["id"],
        "expect_generation": result["terminal"]["generation"],
    });
    let stopped = owner
        .mutation("agent.stop", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    args["session"] = json!("new");
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_without_dialogue_is_refused_before_anything_starts() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    // The plan would pick Claude Code, so only the asked client can refuse it.
    let pair = Pair::claude(&core, &mut owner, false).await;
    for client in ["codex", "qwen_code", "antigravity"] {
        let response = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id": pair.project, "client": client, "managed": true,
                    "role": {"key": "dev", "title": "Developer"}, "cwd": {"kind": "project"},
                }),
                Uuid::now_v7(),
            )
            .await;
        assert_eq!(response["error"]["code"], "unsupported", "{response}");
        assert_eq!(response["error"]["admitted"], false);
        assert_eq!(response["error"]["details"]["what"], "managed_dialogue");
    }
    let roles = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    assert_eq!(ok(&roles)["roles"], json!([]));
    assert_no_launch(&core);
}

// The managed Claude package is qualified on Linux x64 and arm64 only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_role_keeps_dialogue_over_a_restart_until_it_is_switched_off() {
    use crate::runtime_packages::{
        NpmPackage,
        tests::{install_npm_fixture, linux_platform},
    };

    let core = Core::start(FakeContainment::Cgroup);
    let Some(platform) = linux_platform(&core.root.path().join("native")) else {
        return;
    };
    let native = match std::env::consts::ARCH {
        "x86_64" => "@anthropic-ai/claude-code-linux-x64",
        "aarch64" => "@anthropic-ai/claude-code-linux-arm64",
        _ => return,
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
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

    let response = owner
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project, "client": "claude_code", "managed": true,
                "role": {"key": "dev", "title": "Developer"}, "cwd": {"kind": "project"},
            }),
            Uuid::now_v7(),
        )
        .await;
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
