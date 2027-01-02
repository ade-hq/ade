//! A team role started in "Write in Dialogue": who may ask for it, its restart, its refusal,
//! the approval that names it, the sender its brief carries and its limit.
use super::*;
use crate::{
    runtime_packages::NpmPackage,
    wire::agents::{AdapterReportSource, DialogueSender, ReportArgs},
};

mod owed_switch;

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

/// A core whose dialogue starts and says nothing.
async fn dialogue_core() -> Option<Core> {
    with_dialogue(Core::start(FakeContainment::Cgroup)).await
}

/// The managed Claude package of this computer. It is qualified on Linux and macOS, x64 and arm64
/// (adapters.md 13.6).
pub(super) fn dialogue_pin() -> Option<NpmPackage<'static>> {
    Some(NpmPackage {
        runtime: "claude-code",
        version: include_str!("../../../../../runtime/claude-managed-version.txt").trim(),
        name: "@anthropic-ai/claude-code",
        native: crate::claude::managed_package::tests::qualified_native()?,
        executable: std::path::Path::new("package/claude"),
    })
}

/// The program of that package, installed through the loopback registry, and its version.
pub(super) async fn dialogue_package(core: &Core) -> Option<(PathBuf, &'static str)> {
    use crate::runtime_packages::tests::{install_npm_fixture, npm_platform};

    let Some(platform) = npm_platform(&core.root.path().join("native")) else {
        ade_platform::fixture_fs::left_out(
            "ADE-903: no qualified managed Claude package on this host",
        );
        return None;
    };
    let Some(package) = dialogue_pin() else {
        ade_platform::fixture_fs::left_out(
            "ADE-903: no qualified managed Claude executable for this architecture",
        );
        return None;
    };
    let mut installer = core.machine.another_instance();
    installer.machine_load = platform.machine_load;
    let program = install_npm_fixture(&installer, &package).await;
    Some((program, package.version))
}

pub(super) async fn with_dialogue(core: Core) -> Option<Core> {
    let (program, version) = dialogue_package(&core).await?;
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

async fn mode_switch_core() -> Option<(Core, mpsc::Receiver<Launch>, mpsc::Receiver<Value>)> {
    mode_switch_core_with_reply(false).await
}

async fn mode_switch_core_with_reply(
    complete_first_turn: bool,
) -> Option<(Core, mpsc::Receiver<Launch>, mpsc::Receiver<Value>)> {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let package = dialogue_package(&core).await;
    assert!(
        package.is_some() || ade_platform::host_os() != ade_platform::HostOs::Linux,
        "ADE-1171 managed Claude probe must run on Linux"
    );
    let (program, version) = package?;
    let (send, launches) = mpsc::channel();
    let (messages, received) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            let session = args
                .windows(2)
                .find(|pair| matches!(pair[0].as_str(), "--session-id" | "--resume"))
                .expect("managed Claude launch names its session")[1]
                .clone();
            let mut input = Vec::new();
            let init = protocol_line(&ctx, &mut input).expect("managed initialization");
            let ready = json!({"type":"control_response","response":{"subtype":"success",
                "request_id":init["request_id"],"response":{"session_state":"idle"}}});
            ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
            send.send(Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session: session.clone(),
                args,
                input_bytes: Default::default(),
            })
            .unwrap();
            if let Some(message) = protocol_line(&ctx, &mut input) {
                if complete_first_turn {
                    let result = json!({"type":"result", "subtype":"success",
                        "session_id":session, "user_message_uuid":message["uuid"]});
                    ctx.write_out(format!("{result}\n").as_bytes()).unwrap();
                }
                messages.send(message).unwrap();
            }
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );

    Some((core, launches, received))
}

async fn wait_for_managed_turn(
    client: &mut Client,
    tab: &Value,
    id: Option<&Value>,
    ready: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + BOUND;
    let mut action = json!({"kind":"status"});
    if let Some(id) = id {
        action["id"] = id.clone();
    }
    loop {
        let response = client
            .req(
                "dialogue.turn",
                json!({"terminal_id":tab["id"], "expect_generation":tab["generation"],
                       "action":action}),
            )
            .await;
        let status = ok(&response);
        if ready(status) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "managed status did not settle: {status}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn switch_managed_without_idle_prompt(name: &str, at_limit: bool) {
    let Some((core, launches, _messages)) = mode_switch_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = owner
        .mutation(
            "agent.start",
            dialogue_start(&pair.project, "claude_code", "dev", "worker"),
            Uuid::now_v7(),
        )
        .await;
    let role = ok(&started);
    let tab = &role["terminal"];
    let source = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    assert!(source.args.iter().any(|arg| arg == "--print"));
    assert_account(role, &pair.first);
    let mut peer = verified_claude(&core, tab, &source, false).await;
    if at_limit {
        let accounts = [(&pair.first, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], false);
        hook(
            &mut peer,
            tab,
            "StopFailure",
            json!({"hook_event_name":"StopFailure", "error":"rate_limit",
                   "session_id":source.session}),
        )
        .await;
    }
    let state = if at_limit {
        "at_limit"
    } else {
        "waiting_input"
    };
    wait("verified managed source state", || {
        (adapter(&core, tab)?["binding"]["state"] == state).then_some(())
    })
    .await;
    wait_for_managed_turn(&mut owner, tab, None, |status| {
        status["online"] == true && status["current"].is_null() && status["queued"] == 0
    })
    .await;
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());

    if at_limit {
        let stopped = adapter(&core, tab).unwrap();
        let since = parse_limit_timestamp(stopped["binding"]["state_since"].as_str().unwrap())
            .expect("the managed adapter recorded the stop time");
        let read_at = wait("a quota reading newer than the stop", || {
            let at = now();
            (at > since).then_some(at)
        })
        .await;
        // A later account answer clears the quota hold while the adapter still reports its stop.
        pair.first
            .reading_at(&core, 20, read_at + 3_600_000, read_at);
        assert_eq!(adapter(&core, tab).unwrap()["binding"]["state"], "at_limit");
    }

    let switched = owner
        .mutation(
            "agent.relaunch",
            json!({"role_id":role["role"]["id"], "expect_generation":tab["generation"],
                   "session":"resume", "managed":false, "wait_ms":1000}),
            Uuid::now_v7(),
        )
        .await;
    eprintln!("RAN ADE-1171 {name}");
    let successor = ok(&switched);
    assert_eq!(successor["terminal"]["id"], tab["id"]);
    assert_eq!(successor["terminal"]["generation"], 2);
    assert_account(successor, &pair.first);
    assert!(!writes_in_dialogue(successor));
    let launched = last_launch(&core);
    assert_resume(&launched, &pair.first, &source);
    let _peer = verified_claude(&core, &successor["terminal"], &launched, true).await;
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ready_managed_dialogue_switches_without_an_idle_prompt() {
    switch_managed_without_idle_prompt(
        "a_ready_managed_dialogue_switches_without_an_idle_prompt",
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_parked_managed_dialogue_switches_without_an_idle_prompt() {
    switch_managed_without_idle_prompt(
        "a_limit_parked_managed_dialogue_switches_without_an_idle_prompt",
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_limit_offer_allows_an_idle_dialogue_to_resume_in_the_terminal() {
    let Some((core, launches, messages)) = mode_switch_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = owner
        .mutation(
            "agent.start",
            dialogue_start(&pair.project, "claude_code", "dev", "worker"),
            Uuid::now_v7(),
        )
        .await;
    let role = ok(&started);
    let tab = &role["terminal"];
    let source = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    assert!(source.args.iter().any(|arg| arg == "--print"));
    assert_account(role, &pair.first);
    let source_process = core
        .machine
        .identity_of(source.pid)
        .expect("source is live");
    let mut peer = verified_claude(&core, tab, &source, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    hook(
        &mut peer,
        tab,
        "StopFailure",
        json!({"hook_event_name":"StopFailure", "error":"rate_limit",
               "session_id":source.session}),
    )
    .await;
    wait("the managed adapter reports an undated limit", || {
        let adapter = adapter(&core, tab)?;
        let binding = &adapter["binding"];
        (binding["state"] == "at_limit" && binding["limit"]["resets_at"].is_null()).then_some(())
    })
    .await;
    wait_for_managed_turn(&mut owner, tab, None, |status| {
        status["online"] == true
            && status["current"].is_null()
            && status["approval"].is_null()
            && status["queued"] == 0
    })
    .await;
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());

    let mut switch = json!({
        "role_id": role["role"]["id"], "expect_generation": tab["generation"],
        "session": "resume", "managed": false, "wait_ms": 1000,
    });
    let refused = owner
        .mutation("agent.relaunch", switch.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{refused}");
    assert_eq!(details["account_id"], pair.first.id, "{refused}");
    let offer = &details["confirm_unknown_limit"];
    let offer_id = offer["offer_id"].as_str().expect("unknown-limit offer");
    assert_eq!(offer["may_charge_extra"], false, "{refused}");
    assert_eq!(
        core.machine.identity_of(source.pid).as_ref(),
        Some(&source_process)
    );
    assert!(terminal_generation(&core, tab, 1).is_some());
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);

    switch["expect_account_id"] = details["account_id"].clone();
    switch["confirm_unknown_limit"] = json!({"offer_id": offer_id});
    let resumed = owner
        .mutation("agent.relaunch", switch, Uuid::now_v7())
        .await;
    eprintln!(
        "RAN ADE-1171 an_unknown_limit_offer_allows_an_idle_dialogue_to_resume_in_the_terminal"
    );
    let successor = ok(&resumed);
    assert_eq!(successor["terminal"]["id"], tab["id"]);
    assert_eq!(successor["terminal"]["generation"], 2);
    assert!(!writes_in_dialogue(successor));
    assert_account(successor, &pair.first);
    let launched = last_launch(&core);
    assert_resume(&launched, &pair.first, &source);
    assert!(
        !launched
            .args
            .iter()
            .any(|arg| arg == "--print" || arg == "--"),
        "the interactive successor starts without a prompt"
    );
    let _peer = verified_claude(&core, &successor["terminal"], &launched, true).await;
    assert!(terminal_generation(&core, tab, 2).is_some());
    assert!(messages.try_recv().is_err());
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_switch_keeps_unread_dispatch_without_prompting_but_a_stopped_resume_reads_it() {
    let Some((core, launches, messages)) = mode_switch_core_with_reply(true).await else {
        ade_platform::fixture_fs::left_out(
            "ADE-903: no qualified managed Claude package on this host",
        );
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = owner
        .mutation(
            "agent.start",
            dialogue_start(&pair.project, "claude_code", "dev", "worker"),
            Uuid::now_v7(),
        )
        .await;
    let role = ok(&started);
    let tab = &role["terminal"];
    let role_id = role["role"]["id"].as_str().unwrap();
    let source = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    let _peer = verified_claude(&core, tab, &source, false).await;
    wait_for_managed_turn(&mut owner, tab, None, |status| status["online"] == true).await;
    let task = owner
        .mutation(
            "task.create",
            json!({"project_id":pair.project, "title":"Unread dispatch", "kind":"research"}),
            Uuid::now_v7(),
        )
        .await;
    let dispatch = owner
        .mutation(
            "task.dispatch",
            json!({"task_id":ok(&task)["task"]["id"],
                   "to":{"kind":"role", "role_id":role_id}, "purpose":"work"}),
            Uuid::now_v7(),
        )
        .await;
    assert!(ok(&dispatch)["assignment_id"].is_string(), "{dispatch}");
    // Claude answers the notice without reading its inbox. The same notice will
    // not produce a second managed turn, but the dispatch is still unread.
    let notice = messages
        .recv_timeout(BOUND)
        .expect("Claude got the mail notice");
    assert!(
        notice["message"]["content"]
            .as_str()
            .unwrap()
            .contains("ADE inbox notice")
    );
    wait_for_managed_turn(&mut owner, tab, Some(&notice["uuid"]), |status| {
        status["submission"]["state"] == "complete"
            && status["submission"]["mail"] == true
            && status["queued"] == 0
    })
    .await;
    let store = core.service().store_handle().unwrap();
    let unread = || store.lock().unwrap().has_unread_dispatch(role_id).unwrap();
    assert!(unread());
    payer_files::only_brought_back(&core, tab);
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());

    let switched = owner
        .mutation(
            "agent.relaunch",
            json!({"role_id":role_id, "expect_generation":tab["generation"],
                   "session":"resume", "managed":false, "wait_ms":1000}),
            Uuid::now_v7(),
        )
        .await;
    eprintln!(
        "RAN ADE-1171 a_running_switch_keeps_unread_dispatch_without_prompting_but_a_stopped_resume_reads_it"
    );
    let switched = ok(&switched);
    let terminal = last_launch(&core);
    assert_resume(&terminal, &pair.first, &source);
    assert!(
        !terminal.args.iter().any(|arg| arg == "--"),
        "mode switch passed a prompt"
    );
    let _peer = verified_claude(&core, &switched["terminal"], &terminal, true).await;
    assert!(unread());
    assert!(payer_files::is_only_brought_back(
        &core,
        &switched["terminal"]
    ));
    assert_no_launch(&core);

    let queued = store
        .lock()
        .unwrap()
        .role_queued_mail(role_id)
        .unwrap()
        .len() as u64;
    let mut resume = stop_role(&mut owner, switched).await;
    resume["session"] = json!("resume");
    resume["managed"] = json!(false);
    let resumed = owner
        .mutation("agent.relaunch", resume, Uuid::now_v7())
        .await;
    ok(&resumed);
    let continued = last_launch(&core);
    assert_resume(&continued, &pair.first, &source);
    let mail = crate::agents::open_wait::read_mail(queued);
    assert!(
        continued
            .args
            .windows(2)
            .any(|pair| pair[0] == "--" && pair[1].contains(&mail)),
        "stopped resume did not carry the unread dispatch notice"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_dialogue_mode_keeps_the_verified_conversation_on_its_account() {
    let Some((core, launches, _messages)) = mode_switch_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = core.project("same-conversation");
    let model = "claude-sonnet-5-5";
    pair.first.catalogue(&[model]);
    ok(&owner
        .req("account.set_default", json!({"account_id": pair.first.id}))
        .await);
    let mut args = dialogue_start(&project, "claude_code", "dev", "worker");
    args["model"] = json!(model);
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let mut role = ok(&started).clone();
    let original = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    assert_account(&role, &pair.first);
    assert_home(&original, &pair.first);
    assert_model(&original, model);
    assert!(writes_in_dialogue(&role));
    let _peer = verified_claude(&core, &role["terminal"], &original, false).await;
    wait_for_managed_turn(&mut owner, &role["terminal"], None, |status| {
        status["online"] == true
    })
    .await;
    let id = role["role"]["id"].as_str().unwrap().to_owned();
    let store = core.service().store_handle().unwrap();
    let saved_account = || {
        store
            .lock()
            .unwrap()
            .role_account(&id, AccountClient::ClaudeCode)
            .unwrap()
    };
    assert!(saved_account().is_none());

    ok(&owner
        .req("account.set_default", json!({"account_id": pair.second.id}))
        .await);

    for (index, managed) in [false, true, false, true].into_iter().enumerate() {
        let tab = role["terminal"]["id"].clone();
        let response = owner
            .mutation(
                "agent.relaunch",
                json!({
                    "role_id": id, "expect_generation": role["terminal"]["generation"],
                    "session": "resume", "managed": managed, "wait_ms": 1000,
                    "account_id": pair.first.id, "expect_account_id": pair.first.id,
                }),
                Uuid::now_v7(),
            )
            .await;
        role = ok(&response).clone();
        assert_eq!(role["terminal"]["id"], tab);
        assert_eq!(role["terminal"]["generation"], index + 2);
        assert_account(&role, &pair.first);
        assert_eq!(writes_in_dialogue(&role), managed);
        let next = if managed {
            launches
                .recv_timeout(BOUND)
                .expect("managed Claude resumed")
        } else {
            last_launch(&core)
        };
        assert_resume(&next, &pair.first, &original);
        assert_model(&next, model);
        let mut peer = verified_claude(&core, &role["terminal"], &next, true).await;
        if managed {
            wait_for_managed_turn(&mut owner, &role["terminal"], None, |status| {
                status["online"] == true
            })
            .await;
        } else {
            idle(&core, &mut peer, &role["terminal"], &next).await;
        }
        assert_eq!(
            adapter(&core, &role["terminal"]).unwrap()["binding"]["session"]["id"],
            original.session
        );
    }
    eprintln!("RAN ADE-1171 changing_dialogue_mode_keeps_the_verified_conversation_on_its_account");
    assert!(
        saved_account().is_none(),
        "switching modes saved the source account as a role preference"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_switch_refuses_a_busy_dialogue_even_with_idle_pty_evidence() {
    let Some((core, launches, messages)) = mode_switch_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let role = ok(&started);
    let tab = &role["terminal"];
    let source = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    assert_account(role, &pair.first);
    let mut peer = verified_claude(&core, tab, &source, false).await;
    wait_for_managed_turn(&mut owner, tab, None, |status| status["online"] == true).await;
    let source_process = core
        .machine
        .identity_of(source.pid)
        .expect("source is live");
    let turn = "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f";
    let result = owner
        .req(
            "dialogue.turn",
            json!({
                "terminal_id": tab["id"], "expect_generation": tab["generation"],
                "action": {"kind": "submit", "id": turn, "text": "Hold the active turn."},
            }),
        )
        .await;
    ok(&result);
    let message = messages
        .recv_timeout(BOUND)
        .expect("Claude got the managed turn");
    assert_eq!(message["uuid"], turn);
    let switch = json!({
        "role_id": role["role"]["id"], "expect_generation": tab["generation"],
        "session": "resume", "managed": false, "wait_ms": 1000,
        "account_id": pair.first.id, "expect_account_id": pair.first.id,
    });
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());
    wait_for_managed_turn(&mut owner, tab, Some(&json!(turn)), |status| {
        matches!(
            status["current"]["state"].as_str(),
            Some("submitting" | "running")
        )
    })
    .await;

    let ordinary = owner
        .mutation("agent.relaunch", switch.clone(), Uuid::now_v7())
        .await;
    assert_eq!(ordinary["error"]["code"], "not_idle", "{ordinary}");
    assert_eq!(
        core.machine.identity_of(source.pid).as_ref(),
        Some(&source_process)
    );
    assert!(terminal_generation(&core, tab, 1).is_some());
    assert_no_launch(&core);

    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    hook(
        &mut peer,
        tab,
        "StopFailure",
        json!({"hook_event_name":"StopFailure", "error":"rate_limit",
               "session_id":source.session}),
    )
    .await;
    wait(
        "the adapter reports a limit while the managed transport is busy",
        || (adapter(&core, tab)?["binding"]["state"] == "at_limit").then_some(()),
    )
    .await;
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());
    wait_for_managed_turn(&mut owner, tab, Some(&json!(turn)), |status| {
        matches!(
            status["current"]["state"].as_str(),
            Some("submitting" | "running")
        )
    })
    .await;

    let answer = owner
        .mutation("agent.relaunch", switch, Uuid::now_v7())
        .await;
    eprintln!("RAN ADE-1171 a_mode_switch_refuses_a_busy_dialogue_even_with_idle_pty_evidence");
    assert_eq!(answer["error"]["code"], "not_idle", "{answer}");
    assert_eq!(core.machine.identity_of(source.pid), Some(source_process));
    assert!(terminal_generation(&core, tab, 1).is_some());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_on_the_client_it_names_keeps_the_mode_it_names() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some(core) = with_dialogue(core).await else {
        return;
    };
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol"]);
    codex.reading(&core, 20, now() + 3_600_000);
    let accounts = [(&codex, None), (&pair.first, None)];
    plan(&core, &pair.project, &accounts, &[], false);

    for (key, managed) in [("dialogue", true), ("terminal", false)] {
        let started = start_codex(&mut owner, &pair.project, &codex, key).await;
        launches.recv_timeout(BOUND).expect("Codex started");
        let named = json!({"client": "claude_code", "managed": managed});
        let next = restart(&mut owner, &started, named).await;
        assert_account(&next, &pair.first);
        assert_eq!(writes_in_dialogue(&next), managed, "{next}");
    }
    assert_home(&last_launch(&core), &pair.first);
    assert_no_launch(&core);

    // A client that has no dialogue is refused before the agent stops.
    let started = start_codex(&mut owner, &pair.project, &codex, "refused").await;
    launches.recv_timeout(BOUND).expect("Codex started");
    let mut args = stop(&started);
    args["session"] = json!("new");
    args["client"] = json!("codex");
    args["managed"] = json!(true);
    assert_client_refused(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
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
async fn an_agents_server_request_needs_approval_before_discovery() {
    if crate::agents::opencode::local::available().is_err() {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
        return;
    }
    let Some(core) = dialogue_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let local = json!({"address": "http://127.0.0.1:1/v1", "model": "work"});
    let args = json!({
        "project_id": pair.project, "client": "open_code2", "local": local,
        "role": {"key": "worker", "title": "Worker"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}
    });
    let pending = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
    let id = &pending["error"]["details"]["approval_id"];
    let listed = owner.req("control.approval.list", json!({})).await;
    let card = ok(&listed)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == *id)
        .unwrap();
    assert_eq!(card["subject"]["terms"]["local"], local);
    assert!(card["subject"]["terms"]["account_id"].is_null());
    assert!(
        card["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("local_server"))
    );
}

/// Event: a PM asks to restart a worker that runs on the person's server. Nothing reads the key or
/// asks the server before the person answers, and a server that is down does not take the question
/// away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_relaunch_on_a_server_needs_approval_before_the_key_and_the_server() {
    if crate::agents::opencode::local::available().is_err() {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
        return;
    }
    let Some(core) = dialogue_core().await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let (worker, _) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.second.id,
            "worker",
            "worker",
        )
        .await;
    ok(&pm
        .mutation("agent.stop", stop(&worker), Uuid::now_v7())
        .await);
    // A start of the role would find its client here, and go on to the key and the server.
    let _opencode = super::unknown_cost::fake_opencode(&core);
    let server = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    server.set_nonblocking(true).unwrap();
    let address = format!("http://{}/v1", server.local_addr().unwrap());
    // No store holds this key, so reading it would refuse the request.
    let local = json!({"address":address, "model":"work", "key_id":Uuid::now_v7()});
    kept_on_server(&core, &worker, &local);
    let args = json!({"role_id":worker["role"]["id"],
        "expect_generation":worker["terminal"]["generation"], "session":"new"});

    let pending = pm
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
    let asked = server.accept().map(|_| ());
    assert_eq!(
        asked.unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the server was asked"
    );
    drop(server);
    let pending = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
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

fn claude_reports(core: &Core, terminal: &Value, event: &str, mut payload: Value) {
    payload["hook_event_name"] = json!(event);
    payload["session_id"] = terminal["agent"]["session"]["id"].clone();
    let service = core.service();
    let report = ReportArgs {
        terminal_id: terminal["id"].as_str().unwrap().into(),
        generation: terminal["generation"].as_u64().unwrap(),
        source: AdapterReportSource::ClaudeHook,
        event: Some(event.into()),
        payload_bytes: payload.to_string().len() as u64,
        payload: ipc::object(payload),
        truncated: false,
        host: None,
    };
    service.pty.adapter_report(&service, &report, None);
}

/// The state and the wait every window reads for a tab.
async fn shown(owner: &mut Client, project: &str, terminal: &Value) -> (Value, Value) {
    let listed = owner
        .req("terminal.list", json!({"project_id": project}))
        .await;
    let tab = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
    (
        tab["agent"]["state"].clone(),
        tab["waits"]["reason"].clone(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_in_dialogue_waits_at_once_and_is_told_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some(core) = with_dialogue(core).await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    assert!(writes_in_dialogue(&started));
    let dialogue = &started["terminal"];
    let (raw, _) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "raw", "worker")
        .await;
    let raw = &raw["terminal"];
    let told = || {
        let trace = core.trace.0.lock().unwrap();
        trace
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.owner_limit"))
            .count()
    };

    for terminal in [raw, dialogue] {
        claude_reports(
            &core,
            terminal,
            "SessionStart",
            json!({"source": "startup"}),
        );
        claude_reports(
            &core,
            terminal,
            "UserPromptSubmit",
            json!({"prompt": "Go on"}),
        );
        claude_reports(
            &core,
            terminal,
            "StopFailure",
            json!({"error": "rate_limit"}),
        );
    }
    let limited = json!("at_limit");
    assert_eq!(
        shown(&mut owner, &pair.project, dialogue).await,
        (limited.clone(), json!("limit"))
    );
    // Claude Code may go on by itself in a terminal.
    assert_eq!(
        shown(&mut owner, &pair.project, raw).await,
        (limited.clone(), Value::Null)
    );
    wait("the notice of the limit", || (told() > 0).then_some(())).await;

    // While ADE tries its own move first, the same limit is no wait.
    plan(&core, &pair.project, &accounts, &[], true);
    assert_eq!(
        shown(&mut owner, &pair.project, dialogue).await,
        (limited.clone(), Value::Null)
    );
    // The tab is looked at once a second: let a look see that, and one see the wait again.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    plan(&core, &pair.project, &accounts, &[], false);
    assert_eq!(
        shown(&mut owner, &pair.project, dialogue).await,
        (limited, json!("limit"))
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(told(), 1);

    claude_reports(
        &core,
        dialogue,
        "UserPromptSubmit",
        json!({"prompt": "Try again"}),
    );
    assert_eq!(
        shown(&mut owner, &pair.project, dialogue).await,
        (json!("running"), Value::Null)
    );
    assert_eq!(told(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_worker_under_a_pm_tells_the_person_at_its_undated_limit() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let Some(core) = with_dialogue(core).await else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let _pm = core
        .launch(&mut owner, &pair.project, &pair.second.id, "pm", "pm")
        .await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let args = dialogue_start(&pair.project, "claude_code", "developer", "worker");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response);
    assert!(writes_in_dialogue(started));
    let terminal = &started["terminal"];
    for (event, payload) in [
        ("SessionStart", json!({"source": "startup"})),
        ("UserPromptSubmit", json!({"prompt": "Go on"})),
        ("StopFailure", json!({"error": "rate_limit"})),
    ] {
        claude_reports(&core, terminal, event, payload);
    }
    assert_eq!(
        shown(&mut owner, &pair.project, terminal).await,
        (json!("at_limit"), json!("limit"))
    );
    wait("the dialogue worker's immediate limit notice", || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.stage == Stage::Core("notifications.owner_limit"))
            .then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_claude_began_in_dialogue_is_not_the_persons_answer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some((program, version)) = dialogue_package(&core).await else {
        return;
    };
    let (send, sent) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            let mut input = Vec::new();
            let init = protocol_line(&ctx, &mut input).expect("managed initialization");
            let ready = json!({"type":"control_response","response":{"subtype":"success",
                "request_id":init["request_id"],"response":{"session_state":"idle"}}});
            ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
            if let Some(message) = protocol_line(&ctx, &mut input) {
                send.send(message).unwrap();
            }
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &pair.project,
            mode: AdapterAgentMode::Single,
        }])
        .unwrap();
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "agent", "title": "Agent"}, "cwd": {"kind": "project"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let terminal = ok(&response)["terminal"].clone();
    let told = || {
        let trace = core.trace.0.lock().unwrap();
        trace
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.turn_ended"))
            .count()
    };
    let turn = |message: &str| {
        claude_reports(
            &core,
            &terminal,
            "UserPromptSubmit",
            json!({"prompt": message}),
        );
        claude_reports(&core, &terminal, "Stop", json!({}));
    };

    claude_reports(
        &core,
        &terminal,
        "SessionStart",
        json!({"source": "startup"}),
    );
    let id = "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f";
    let action = json!({"kind": "submit", "id": id, "text": "How is it going?"});
    let args = json!({"terminal_id": terminal["id"], "expect_generation": 1, "action": action});
    ok(&owner.req("dialogue.turn", args).await);
    wait("the message to reach Claude", || sent.try_recv().ok()).await;
    turn("How is it going?");
    assert_eq!(told(), 1);
    turn("<task-notification>\n<status>completed</status>\n</task-notification>");
    assert_eq!(told(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_in_dialogue_returns_the_files_and_the_person_can_ask_for_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some((program, version)) = dialogue_package(&core).await else {
        return;
    };
    let (send, sent) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            send.send(json!(args)).unwrap();
            let mut input = Vec::new();
            let init = protocol_line(&ctx, &mut input).expect("managed initialization");
            let ready = json!({"type":"control_response","response":{"subtype":"success",
                "request_id":init["request_id"],"response":{"session_state":"idle"}}});
            ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
            let Some(message) = protocol_line(&ctx, &mut input) else {
                return;
            };
            send.send(message).unwrap();
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let checkout = core.root.path().join("team");
    let files = [
        ("CORRECTIONS.md", "Corrections v"),
        ("RESTART.md", "State v"),
    ];
    let write = |version: usize| {
        for (file, name) in files {
            fs::write(checkout.join(file), format!("{name}{version}\n")).unwrap();
        }
    };
    write(1);
    let args = dialogue_start(&pair.project, "claude_code", "lead", "lead");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    wait("the first launch", || sent.try_recv().ok()).await;
    let policy = json!({
        "role_id": started["role"]["id"], "idle_compaction": true,
        "corrections_path": "CORRECTIONS.md", "restart_path": "RESTART.md",
    });
    ok(&owner.req("role.set_control", policy).await);
    let started = restart(&mut owner, &started, json!({})).await;
    assert!(writes_in_dialogue(&started));
    let launch = wait("the second launch", || sent.try_recv().ok()).await;
    let launch = launch.as_array().unwrap();
    let settings = launch.iter().position(|arg| arg == "--settings").unwrap() + 1;
    let settings = fs::read(launch[settings].as_str().unwrap()).unwrap();
    let settings: Value = serde_json::from_slice(&settings).unwrap();
    assert!(settings["hooks"]["PreCompact"].is_array(), "{settings}");

    // The hook calls a real Claude Code made in this mode, in their order.
    let terminal = &started["terminal"];
    let recording: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/claude/recorded-compaction.json"
    ))
    .unwrap();
    let service = core.service();
    let mut version = 1;
    for call in recording["dialogue"].as_array().unwrap() {
        let payload = &call["stdin"];
        let event = payload["hook_event_name"].as_str().unwrap();
        if call["answer"].is_null() {
            claude_reports(&core, terminal, event, payload.clone());
            continue;
        }
        let mut args = json!({
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "session_id": terminal["agent"]["session"]["id"], "event": event,
        });
        for field in ["trigger", "source"] {
            if let Some(value) = payload.get(field) {
                args[field] = value.clone();
            }
        }
        let args = serde_json::from_value(args).unwrap();
        let answer = service.pty.compaction_context(&service, &args).unwrap();
        let text = json!(answer)["text"].as_str().unwrap().to_owned();
        if event == "PreCompact" {
            version += 1;
            write(version);
            continue;
        }
        for (_, name) in files {
            assert_eq!(text.matches(name).count(), 1, "{text}");
            assert!(text.contains(&format!("{name}{version}\n")), "{text}");
        }
    }
    assert_eq!(version, 4);

    let action =
        json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f", "text": "/compact"});
    let args = json!({"terminal_id": terminal["id"],
        "expect_generation": terminal["generation"], "action": action});
    ok(&owner.req("dialogue.turn", args).await);
    let message = wait("the command to reach Claude", || sent.try_recv().ok()).await;
    assert_eq!(message["message"]["content"], "/compact");
    assert!(message.get("client_composed").is_none(), "{message}");
}

/// Event: an update of ADE asks for a newer Claude Code package, the person hands the dialogue over
/// to another account, and the package cannot be downloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_whose_package_cannot_be_downloaded_leaves_the_dialogue_working() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some((program, version)) = dialogue_package(&core).await else {
        return;
    };
    let (send, sent) = mpsc::channel();
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            let mut input = Vec::new();
            let init = protocol_line(&ctx, &mut input).expect("managed initialization");
            let ready = json!({"type":"control_response","response":{"subtype":"success",
                "request_id":init["request_id"],"response":{"session_state":"idle"}}});
            ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
            while let Ok(event @ (Event::Input(_) | Event::Tick | Event::Resize(_))) =
                ctx.next_event(true, BOUND)
            {
                if let Event::Input(bytes) = event {
                    input.extend(bytes);
                }
                while let Some(end) = input.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<_> = input.drain(..=end).collect();
                    send.send(serde_json::from_slice::<Value>(&line).unwrap())
                        .unwrap();
                }
            }
        }),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    assert!(writes_in_dialogue(&started));
    let terminal = &started["terminal"];
    claude_reports(
        &core,
        terminal,
        "SessionStart",
        json!({"source": "startup"}),
    );

    // The package is not there any more, and nobody answers at the registry's address.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap();
    let registry = format!("http://{closed}/").parse().unwrap();
    core.service().claude_test_registry.set(registry).unwrap();
    fs::remove_file(&program).unwrap();
    let press = json!({
        "role_id": started["role"]["id"], "expect_generation": 1, "session": "new",
        "account_id": pair.second.id, "handover": {"note": "skip", "confirm": true},
    });
    let refused = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let error = &refused["error"];
    assert_eq!(error["code"], "unavailable", "{refused}");
    assert_eq!(
        error["details"]["reason"], "package_unavailable",
        "{refused}"
    );
    assert_eq!(error["details"]["failure"]["code"], "download", "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");

    // The same process takes the next message in the same session.
    let action = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f",
        "text": "Fix the build"});
    let args = json!({"terminal_id": terminal["id"], "expect_generation": 1, "action": action});
    ok(&owner.req("dialogue.turn", args).await);
    let message = wait("the message to reach Claude", || sent.try_recv().ok()).await;
    assert_eq!(message["message"]["content"], "Fix the build", "{message}");
    let project = json!({"project_id": pair.project});
    let listed = owner.req("terminal.list", project).await;
    let tab = &ok(&listed)["terminals"][0];
    assert_eq!(tab["generation"], 1, "{tab}");
    assert_eq!(tab["state"], "running", "{tab}");
    let session = &terminal["agent"]["session"]["id"];
    assert_eq!(&tab["agent"]["session"]["id"], session, "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_dialogue_takes_a_dispatch_without_an_unread_warning() {
    let Some(core) = with_dialogue(Core::start_with_claude_managed_settings(
        SAFE_CLAUDE_MANAGED_SETTINGS,
    ))
    .await
    else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut args = dialogue_start(&pair.project, "claude_code", "dev", "worker");
    args["account_id"] = json!(pair.first.id);
    let start = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let worker = ok(&start);
    assert!(writes_in_dialogue(worker));
    let terminal = &worker["terminal"];
    claude_reports(&core, terminal, "SessionStart", json!({"source":"startup"}));
    assert_eq!(
        shown(&mut owner, &pair.project, terminal).await.0,
        "waiting_input"
    );
    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":pair.project,"title":"A task in Dialogue","kind":"research"}),
            Uuid::now_v7(),
        )
        .await;
    let assigned = owner
        .mutation(
            "task.dispatch",
            json!({"task_id":ok(&created)["task"]["id"],
                "to":{"kind":"role","role_id":worker["role"]["id"]},"purpose":"work"}),
            Uuid::now_v7(),
        )
        .await;
    let result = ok(&assigned);
    assert!(result["assignment_id"].is_string());
    assert!(result["unread_dispatch"].is_null(), "{assigned}");
}
