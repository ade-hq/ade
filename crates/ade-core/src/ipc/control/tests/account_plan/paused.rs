//! A project on pause (pick.md, calling from role and worker starts): nobody but the person starts
//! an agent there, whatever account the start is on, and an agent that works is not stopped first.
use super::choice::Working;
use super::*;

const RECOVERY: &str =
    "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n";

fn assert_paused(response: &Value) {
    assert_eq!(
        response["error"]["details"]["reason"], "project_paused",
        "{response}"
    );
}

/// The project's PM, connected as the agent that asks.
async fn pm(core: &Core, owner: &mut Client, pair: &Pair) -> Client {
    let (_, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    core.capability(&launch).await.0
}

/// What an agent sends to start a role on an account that it names, or on the role's own.
fn start_args(project: &str, key: &str, account: Option<&Account>) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":key,"title":key},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    if let Some(account) = account {
        args["account_id"] = json!(account.id);
    }
    args
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_nobody_on_the_account_it_names() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    core.pause_project(&pair.project);

    let args = start_args(&pair.project, "worker", Some(&pair.second));
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_paused(&refused);
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_nobody_on_the_account_the_person_chose() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    let stopped = owner
        .mutation("agent.stop", stop(&role.started), Uuid::now_v7())
        .await;
    ok(&stopped);
    core.pause_project(&pair.project);

    let args = start_args(&pair.project, "worker", None);
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_paused(&refused);
    assert_no_launch(&core);
}

/// A new session and the same one, which takes the way of a move to another account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_relaunch_on_a_named_account_leaves_the_agent_running() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    core.pause_project(&pair.project);

    for session in ["new", "resume"] {
        let named = json!({"session":session, "account_id":pair.second.id});
        let refused = role.relaunch(&mut pm, 1, named).await;
        assert_paused(&refused);
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
        role.assert_untouched(&core, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_relaunch_on_the_chosen_account_leaves_the_agent_running() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    core.pause_project(&pair.project);

    for session in ["new", "resume"] {
        let refused = role.relaunch(&mut pm, 1, json!({"session":session})).await;
        assert_paused(&refused);
        role.assert_untouched(&core, 1);
    }
}

/// Event: the owner pauses the project while an admitted relaunch waits for the agent's turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_between_the_check_and_the_stop_leaves_the_agent_running() {
    for session in ["new", "resume"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut pm = pm(&core, &mut owner, &pair).await;
        let mut role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
        let terminal = role.terminal().clone();
        let prompt = json!({"hook_event_name":"UserPromptSubmit",
            "session_id":role.launch.session, "prompt":"Fix the build"});
        hook(&mut role.peer, &terminal, "UserPromptSubmit", prompt).await;
        wait("the turn", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "running").then_some(())
        })
        .await;

        let extra = json!({"session":session, "account_id":pair.second.id, "wait_ms":60_000});
        let args = role.args(1, extra);
        let op = Uuid::now_v7();
        eprintln!("trace request session={session} op={op} first={} second={}", pair.first.id, pair.second.id);
        let press = tokio::spawn(async move {
            let response = pm.mutation("agent.relaunch", args, op).await;
            eprintln!("trace reply session={session} op={op} reason={} code={}", response["error"]["details"]["reason"], response["error"]["code"]);
            response
        });
        wait("the relaunch to be admitted", || {
            core.db()
                .query_row(
                    "SELECT state FROM operations WHERE op_id = ?1",
                    [op.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .is_ok_and(|state| state == "running")
                .then_some(())
        })
        .await;
        core.pause_project(&pair.project);
        eprintln!("trace admitted and paused session={session} op={op}");
        let ended = json!({"hook_event_name":"Stop", "session_id":role.launch.session});
        hook(&mut role.peer, &terminal, "Stop", ended).await;
        idle(&core, &mut role.peer, &terminal, &role.launch).await;
        assert_paused(&press.await.unwrap());
        role.assert_untouched(&core, 1);
    }
}

/// Event: the owner pauses the project in the seconds after a relaunch has stopped its agent. The
/// agent worked before the pause, so its replacement starts, but on no account that can cost money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_after_the_stop_lets_the_replacement_start() {
    for paid in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut pm = pm(&core, &mut owner, &pair).await;
        let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
        let service = core.service();
        let store = service.store_handle().unwrap();
        let project = store.lock().unwrap().project(&pair.project).unwrap();
        let common_dir = project.unwrap().common_dir;

        // A relaunch waits for the repository's turn after the stop and before its launch.
        let turn = service.repositories.enter(&common_dir).unwrap();
        let args = role.args(1, json!({"account_id":pair.second.id}));
        let press =
            tokio::spawn(async move { pm.mutation("agent.relaunch", args, Uuid::now_v7()).await });
        wait("the agent to be stopped", || {
            terminal_generation(&core, role.terminal(), 1)
                .is_none()
                .then_some(())
        })
        .await;
        assert_no_launch(&core);
        core.pause_project(&pair.project);
        if paid {
            let paid = json!({"account_id":pair.second.id, "overage":"possible"});
            ok(&owner.req("account.update", paid).await);
        }
        drop(turn);

        let response = press.await.unwrap();
        if paid {
            assert_eq!(response["error"]["code"], "metered_target", "{response}");
            assert_no_launch(&core);
        } else {
            assert_account(ok(&response), &pair.second);
            assert_home(&last_launch(&core), &pair.second);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_starts_and_restarts_an_agent_in_a_paused_project() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.pause_project(&pair.project);

    let second = &pair.second;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;
    let restarted = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&restarted), second);
    assert_home(&last_launch(&core), second);
}

/// Event: the policy file is damaged, and the person needs an agent before it is repaired. The
/// page tells them that they can start one if they choose the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_starts_an_agent_on_a_chosen_account_while_the_policy_is_damaged() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let without_a_plan = core.project("without-a-plan");
    core.write_pick_policy("{");

    // The plan chooses by the policy.
    let refused = start(&mut owner, &pair.project, "by-plan").await;
    assert_eq!(
        refused["error"]["details"]["reason"], "invalid_pick_policy",
        "{refused}"
    );
    assert_no_launch(&core);

    let second = &pair.second;
    for project in [&pair.project, &without_a_plan] {
        Working::start(&core, &mut owner, project, Some(second), second).await;
    }
}

/// Event: the computer restarted while the project stood on pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_waits_for_the_end_of_the_pause() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let first = &pair.first;
    let role = Working::start(&core, &mut owner, &pair.project, Some(first), first).await;
    reboot_policy(&mut owner, &role.started).await;
    core.pause_project(&pair.project);
    drop((role, owner));
    core.restart();

    let mut owner = core.owner().await;
    recovery_waits(&mut owner, &pair.project, "project_paused").await;
    assert_no_launch(&core);
}

async fn recovery_waits(owner: &mut Client, project: &str, reason: &str) {
    let until = Instant::now() + BOUND;
    loop {
        let response = owner.req("role.list", json!({"project_id":project})).await;
        let role = &ok(&response)["roles"][0];
        if role["recovery"]["waiting"] == reason {
            return;
        }
        assert!(Instant::now() < until, "waiting for {reason}: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Event: the computer restarted after an edit by hand had left the policy file damaged. Nobody
/// can tell then whether a project is paused, with an account plan or without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_waits_for_a_damaged_policy_to_be_repaired() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let first = &pair.first;
    let projects = [pair.project.clone(), core.project("without-a-plan")];
    let mut sessions = Vec::new();
    for project in &projects {
        let role = Working::start(&core, &mut owner, project, Some(first), first).await;
        reboot_policy(&mut owner, &role.started).await;
        sessions.push(role.launch.session.clone());
    }
    core.write_pick_policy("{");
    drop(owner);
    core.restart();

    let mut owner = core.owner().await;
    for project in &projects {
        recovery_waits(&mut owner, project, "invalid_pick_policy").await;
    }
    assert_no_launch(&core);

    let release = crate::pick::ActivePolicy::release();
    core.write_pick_policy(&serde_json::to_string(&*release).unwrap());
    // The next look is a minute away.
    core.db()
        .execute("UPDATE recovery_episodes SET due_at = 0", [])
        .unwrap();
    let mut resumed = [last_launch(&core).session, last_launch(&core).session];
    resumed.sort();
    sessions.sort();
    assert_eq!(resumed.as_slice(), sessions);
}

/// Event: an edit by hand left a comma too many in the policy file, the computer restarted, and
/// the owner corrects the file's own text on the page. The pause in it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_repaired_on_the_page_keeps_its_pause() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let first = &pair.first;
    let [paused, open] = [pair.project.clone(), core.project("open")];
    let mut sessions = Vec::new();
    for project in [&paused, &open] {
        let role = Working::start(&core, &mut owner, project, Some(first), first).await;
        reboot_policy(&mut owner, &role.started).await;
        sessions.push(role.launch.session.clone());
    }
    let damaged = format!(r#"{{"version": 2, "projects": {{"{paused}": {{"paused": true}}}},}}"#);
    core.write_pick_policy(&damaged);
    drop(owner);
    core.restart();

    let mut owner = core.owner().await;
    for project in [&paused, &open] {
        recovery_waits(&mut owner, project, "invalid_pick_policy").await;
    }
    let refused = owner.req("pick.policy.get", json!({})).await;
    let shown = &refused["error"]["details"];
    assert_eq!(shown["text"], json!(damaged), "{refused}");
    let corrected = shown["text"].as_str().unwrap().replace(",}", "}");
    let policy: Value = serde_json::from_str(&corrected).unwrap();
    let args = json!({"policy":policy, "expected_revision":shown["revision"]});
    ok(&owner
        .mutation("pick.policy.replace", args, Uuid::now_v7())
        .await);
    // The next look is a minute away.
    core.db()
        .execute("UPDATE recovery_episodes SET due_at = 0", [])
        .unwrap();
    assert_eq!(last_launch(&core).session, sessions[1]);
    recovery_waits(&mut owner, &paused, "project_paused").await;
    assert_no_launch(&core);
}
