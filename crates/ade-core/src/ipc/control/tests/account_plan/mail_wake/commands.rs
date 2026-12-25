//! Whose the private server of an OpenCode tab is (control.md 3.2 and 3.3): the agent's shell
//! runs in it, so `ade` there has the role's right and no process of it is ever the owner.
use super::*;

/// A read of the server that the core makes during a start.
const ASKED_AT_A_START: &str = "/api/info";
/// The read the core makes a last time, after the tab has ended and before it ends the server.
const ASKED_AT_THE_END: &str = "/api/session/ses_fixture";

impl Server {
    fn holds(&self, route: Option<&'static str>) {
        let mut seen = self.0.lock().unwrap();
        seen.held = route;
        seen.waiting = 0;
    }

    async fn is_asked(&self) {
        wait("the held read", || {
            (self.0.lock().unwrap().waiting > 0).then_some(())
        })
        .await;
    }

    /// The private server of the `n`th start, as a process of it calls the core: what `ade` in
    /// the agent's shell has to go by.
    fn process(&self, n: usize) -> Launch {
        let (pid, env) = self.0.lock().unwrap().servers[n].clone();
        Launch {
            pid,
            env,
            session: SESSION.into(),
            args: Vec::new(),
            input_bytes: Default::default(),
        }
    }
}

fn capability(proof: &str) -> Option<Value> {
    Some(json!({"scheme": "role-capability", "proof": proof}))
}

/// The role a process of the server connects as without a capability: it can send its hook's
/// report and nothing else.
async fn is_no_owner(core: &Core, shell: &Launch) {
    for auth in [None, Some(json!({"scheme": "peer"}))] {
        let (mut peer, welcome) = core.hello(shell.pid, auth, FEATURES).await;
        assert_eq!(welcome["principal"]["kind"], "role", "{welcome}");
        assert_eq!(welcome["principal"]["via"], "peer", "{welcome}");
        assert_eq!(welcome["grants"][0]["ops"], json!(["adapter.report"]));
        for op in ["role.list", "mail.inbox"] {
            reason(&peer.req(op, json!({})).await, "capability_required");
        }
    }
    let (_, bye) = core
        .hello(shell.pid, Some(json!({"scheme": "cli-approval"})), FEATURES)
        .await;
    assert_eq!(bye["details"]["reason"], "capability_required", "{bye}");
}

/// Event: a worker on OpenCode runs `ade mail inbox`, waits for an event and hands its task in,
/// and its agent is stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shell_of_an_opencode_worker_reads_its_mail_waits_and_hands_in() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let shell = lead.server.process(0);
    let env = |name: &str| {
        shell
            .env
            .get(OsStr::new(name))
            .map(|value| value.to_owned())
    };
    assert_eq!(env("ADE_ROLE_ID"), Some(lead.role.clone().into()));
    let proof = read_proof(&shell);
    let (mut ade, welcome) = lead.core.capability(&shell).await;
    let principal = &welcome["principal"];
    assert_eq!(principal["kind"], "role", "{welcome}");
    assert_eq!(principal["via"], "role-capability", "{welcome}");
    assert_eq!(principal["set"], "worker", "{welcome}");
    assert_eq!(principal["role_id"], lead.role, "{welcome}");
    assert_eq!(principal["generation"], 1, "{welcome}");

    lead.letter();
    let inbox = ade.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap().clone();
    assert_eq!(messages[0]["text"], LETTER, "{inbox}");
    let read = json!({"message_ids": [messages[0]["id"]]});
    ok(&ade.req("mail.ack", read).await);

    let (waited, ()) = tokio::join!(
        ade.req(
            "event.wait",
            json!({"for": [{"kind": "mail"}], "wait_ms": 5_000})
        ),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            lead.letter();
        }
    );
    assert_eq!(ok(&waited)["messages"][0]["text"], LETTER, "{waited}");

    let (mut boss_ade, _) = hands_in(&mut lead, &mut ade).await;

    // OpenCode reports no end of a turn (tasks.md 2.2): the lead is told that the worker runs on,
    // and an ordinary stop ends it at once.
    let key = lead.started["role"]["key"].as_str().unwrap().to_owned();
    hears_that_it_runs_on(&mut boss_ade, &key).await;
    // What `ade role list` reads for its line: who runs on, and that it holds no task.
    let roles = boss_ade
        .req("role.list", json!({"project_id": lead.project}))
        .await;
    let named: Vec<_> = crate::cli::run_on(ok(&roles))
        .map(|(role, _)| role["id"].clone())
        .collect();
    assert_eq!(named, [json!(lead.role)], "{roles}");
    let holder = json!({"kind": "role", "role_id": lead.role});
    let held = boss_ade
        .req(
            "task.list",
            json!({"project_id": lead.project, "holder": holder, "limit": 1}),
        )
        .await;
    assert_eq!(ok(&held)["tasks"], json!([]), "{held}");
    let args = stop(&lead.started);
    let stopped = lead
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_ne!(ok(&stopped)["outcome"], "pending", "{stopped}");
    assert_eq!(ade.read().await["code"], "capability_revoked");
    assert!(!control_file(&shell).exists());
    let (_, bye) = lead
        .core
        .hello(lead.core.owner_pid, capability(&proof), FEATURES)
        .await;
    assert_eq!(bye["details"]["reason"], "capability_unknown", "{bye}");
}

/// A lead gives the worker on OpenCode a task, and the worker hands it in. Gives the lead's
/// connection and the task.
async fn hands_in(lead: &mut Lead, ade: &mut Client) -> (Client, Value) {
    let account = lead.core.account(&mut lead.owner).await;
    let (boss, launch) = lead
        .core
        .launch(&mut lead.owner, &lead.project, &account, "lead", "lead")
        .await;
    let mut boss_ade = lead.core.capability(&launch).await.0;
    let task = json!({"project_id": lead.project, "kind": "research", "title": "Report"});
    let created = lead
        .owner
        .mutation("task.create", task, Uuid::now_v7())
        .await;
    // The owner's task goes to the project's live lead by itself (tasks.md, `task.create`).
    let held = &ok(&created)["task"]["holder"];
    assert_eq!(held["holder"]["role_id"], boss["role"]["id"], "{created}");
    assert_eq!(held["purpose"], "lead", "{created}");
    let task = ok(&created)["task"]["id"].clone();
    let to_worker = json!({"task_id": task, "purpose": "work", "note": "Write the report",
        "to": {"kind": "role", "role_id": lead.role}});
    ok(&boss_ade
        .mutation("task.dispatch", to_worker, Uuid::now_v7())
        .await);
    let hand_in = json!({"task_id": task, "result": "ready", "summary": "Ready",
        "report": "Report"});
    ok(&ade.mutation("task.return", hand_in, Uuid::now_v7()).await);
    (boss_ade, task)
}

/// Event: the hand-in has fixes to come. The next dispatch must not wait for a stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_dispatch_reaches_a_worker_on_opencode_that_has_handed_in() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let shell = lead.server.process(0);
    let (mut ade, _) = lead.core.capability(&shell).await;
    let (mut boss_ade, task) = hands_in(&mut lead, &mut ade).await;

    let again = json!({"task_id": task, "purpose": "work", "note": "Once more",
        "to": {"kind": "role", "role_id": lead.role}});
    let again = boss_ade
        .mutation("task.dispatch", again, Uuid::now_v7())
        .await;
    assert!(ok(&again)["queued_dispatch"].is_null(), "{again}");
    let read = boss_ade
        .req("task.get", json!({"task": {"task_id": task}}))
        .await;
    let given = ok(&read)["task"]["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|assignment| assignment["id"] == ok(&again)["assignment_id"])
        .unwrap_or_else(|| panic!("no assignment: {again} {read}"));
    assert_eq!(given["state"], "open", "{read}");
    assert_eq!(given["holder"]["role_id"], lead.role, "{read}");
}

/// The notice of the hand-in, in the mail of whoever gave the task out.
async fn hears_that_it_runs_on(dispatcher: &mut Client, key: &str) {
    let inbox = dispatcher.req("mail.inbox", json!({})).await;
    let line = format!(
        "{key} keeps running: OpenCode 2 does not report the end of a turn. Give it the next task, \
         or stop it with: ade role stop {key}"
    );
    let told = ok(&inbox)["messages"].as_array().unwrap();
    assert!(
        told.iter()
            .any(|message| message["text"].as_str().unwrap().contains(&line)),
        "{inbox}"
    );
}

/// Event: a reviewer on OpenCode gives its verdict. It is the second way a stop after a hand-in is
/// recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_opencode_reviewer_runs_on_after_its_verdict_and_stops_when_asked() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("reviewer").await;
    let shell = lead.server.process(0);
    let (mut ade, _) = lead.core.capability(&shell).await;
    let account = lead.core.account(&mut lead.owner).await;
    let (_, launch) = lead
        .core
        .launch(&mut lead.owner, &lead.project, &account, "lead", "lead")
        .await;
    let mut boss_ade = lead.core.capability(&launch).await.0;
    let (author, launch) = lead
        .core
        .launch(&mut lead.owner, &lead.project, &account, "author", "worker")
        .await;
    let mut author_ade = lead.core.capability(&launch).await.0;
    let policy = lead
        .owner
        .req("task.policy.get", json!({"project_id": lead.project}))
        .await;
    let mut policy = ok(&policy)["policy"].clone();
    policy["independence"] = json!("role");
    ok(&lead
        .owner
        .req(
            "task.policy.set",
            json!({"project_id": lead.project, "policy": policy}),
        )
        .await);
    let task = json!({"project_id": lead.project, "kind": "research", "title": "Count"});
    let created = lead
        .owner
        .mutation("task.create", task, Uuid::now_v7())
        .await;
    let task = ok(&created)["task"]["id"].clone();
    let work = json!({"task_id": task, "purpose": "work", "note": "Count",
        "to": {"kind": "role", "role_id": author["role"]["id"]}});
    ok(&boss_ade
        .mutation("task.dispatch", work, Uuid::now_v7())
        .await);
    let hand_in = json!({"task_id": task, "result": "ready", "summary": "Ready",
        "report": "Two"});
    let returned = author_ade
        .mutation("task.return", hand_in, Uuid::now_v7())
        .await;
    let report = ok(&returned)["task"]["report_id"].clone();
    let review = json!({"task_id": task, "purpose": "review", "note": "Check the count",
        "to": {"kind": "role", "role_id": lead.role}});
    ok(&boss_ade
        .mutation("task.dispatch", review, Uuid::now_v7())
        .await);
    let verdict = json!({"task_id": task, "of": {"kind": "report", "report_id": report},
        "verdict": "approve", "findings": [], "report": "It is two"});
    ok(&ade.mutation("review.submit", verdict, Uuid::now_v7()).await);

    let key = lead.started["role"]["key"].as_str().unwrap().to_owned();
    hears_that_it_runs_on(&mut boss_ade, &key).await;
    let args = stop(&lead.started);
    let stopped = lead
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_ne!(ok(&stopped)["outcome"], "pending", "{stopped}");
    assert_eq!(ade.read().await["code"], "capability_revoked");
}

/// Event: a command of the agent loses its variables, or a script of it opens the socket itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_of_the_server_without_the_capability_is_never_the_owner() {
    if !starts() {
        return;
    }
    let lead = Lead::of("worker").await;
    is_no_owner(&lead.core, &lead.server.process(0)).await;
}

/// Event: the person stops an agent. Its tab is gone and its server still answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn between_the_end_of_the_tab_and_of_the_server_its_processes_stay_the_roles() {
    if !starts() {
        return;
    }
    let lead = Lead::of("worker").await;
    let shell = lead.server.process(0);
    let proof = read_proof(&shell);
    let (mut ade, _) = lead.core.capability(&shell).await;
    lead.server.holds(Some(ASKED_AT_THE_END));
    let mut owner = lead.core.owner().await;
    let args = stop(&lead.started);
    let stopped =
        tokio::spawn(async move { owner.mutation("agent.stop", args, Uuid::now_v7()).await });
    // The file goes with the right, at the tab's end.
    wait("the end of the right", || {
        (!control_file(&shell).exists()).then_some(())
    })
    .await;
    // The core's last read of the server is held, so the server is not ended yet.
    lead.server.is_asked().await;
    // Still the generation's, and its right has ended: refused, where the owner is welcomed.
    let (_, bye) = lead.core.hello(shell.pid, None, FEATURES).await;
    assert_eq!(bye["code"], "capability_revoked", "{bye}");
    for (auth, expected) in [
        (
            Some(json!({"scheme": "cli-approval"})),
            "capability_required",
        ),
        (capability(&proof), "capability_unknown"),
    ] {
        let (_, bye) = lead.core.hello(shell.pid, auth, FEATURES).await;
        assert_eq!(bye["details"]["reason"], expected, "{bye}");
    }
    assert_eq!(ade.read().await["code"], "capability_revoked");
    lead.server.holds(None);
    ok(&stopped.await.unwrap());
}

/// Event: OpenCode's server runs and then does not answer as the pinned versions do, so the start
/// fails. While it was asked, the core answered its processes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_fails_after_the_server_ran_leaves_no_right() {
    if !starts() {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (server, _launches) = opencode(&core);
    server.holds(Some(ASKED_AT_A_START));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let client = AccountClient::OpenCode2;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    let args = json!({"project_id": project, "role": {"key": "worker", "title": "worker"},
        "client": client, "account_id": account.id, "model": MODEL, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let mut asker = core.owner().await;
    let started =
        tokio::spawn(async move { asker.mutation("agent.start", args, Uuid::now_v7()).await });
    server.is_asked().await;

    let shell = server.process(0);
    let proof = read_proof(&shell);
    let (_, welcome) = core.capability(&shell).await;
    assert_eq!(welcome["principal"]["kind"], "role", "{welcome}");
    is_no_owner(&core, &shell).await;

    // Another process than the one the core started.
    server.0.lock().unwrap().info["pid"] = json!(0);
    server.holds(None);
    let response = started.await.unwrap();
    assert_eq!(response["error"]["code"], "spawn_failed", "{response}");
    assert!(!control_file(&shell).exists());
    let (_, bye) = core
        .hello(core.owner_pid, capability(&proof), FEATURES)
        .await;
    assert_eq!(bye["details"]["reason"], "capability_unknown", "{bye}");
}

/// Event: two workers of a team use one OpenCode account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_roles_on_one_account_do_not_get_each_others_right() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let accounts = lead.owner.req("account.list", json!({})).await;
    let account = ok(&accounts)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["client"] == json!(AccountClient::OpenCode2))
        .unwrap()["id"]
        .clone();
    lead.server.0.lock().unwrap().second = true;
    let args = json!({"project_id": lead.project, "role": {"key": "second", "title": "second"},
        "client": AccountClient::OpenCode2, "account_id": account, "model": MODEL,
        "cwd": {"kind": "project"}, "control": {"set": "worker"}});
    let response = lead
        .owner
        .mutation("agent.start", args, Uuid::now_v7())
        .await;
    let second = ok(&response)["role"]["id"].clone();

    let shells = [lead.server.process(0), lead.server.process(1)];
    let roles = [json!(lead.role), second];
    lead.letter();
    for (own, other) in [(0, 1), (1, 0)] {
        let (mut ade, welcome) = lead.core.capability(&shells[own]).await;
        assert_eq!(welcome["principal"]["role_id"], roles[own], "{welcome}");
        let inbox = ade.req("mail.inbox", json!({})).await;
        let letters = ok(&inbox)["messages"].as_array().unwrap().len();
        assert_eq!(letters, usize::from(own == 0), "{inbox}");
        let theirs = capability(&read_proof(&shells[other]));
        let (_, bye) = lead.core.hello(shells[own].pid, theirs, FEATURES).await;
        assert_eq!(bye["details"]["reason"], "capability_unknown", "{bye}");
    }
}

/// Event: the person restarts an agent, and with it its server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_server_has_the_new_right_and_the_old_one_is_worth_nothing() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let first = lead.server.process(0);
    let old = read_proof(&first);
    let (mut ade, _) = lead.core.capability(&first).await;
    let args = json!({"role_id": lead.role, "expect_generation": 1, "session": "new"});
    ok(&lead
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await);
    assert_eq!(ade.read().await["code"], "capability_revoked");

    let second = lead.server.process(1);
    assert_ne!(second.pid, first.pid);
    let (mut ade, welcome) = lead.core.capability(&second).await;
    assert_eq!(welcome["principal"]["generation"], 2, "{welcome}");
    ok(&ade.req("mail.inbox", json!({})).await);
    let (_, bye) = lead
        .core
        .hello(second.pid, capability(&old), FEATURES)
        .await;
    assert_eq!(bye["details"]["reason"], "capability_unknown", "{bye}");
    is_no_owner(&lead.core, &second).await;
}

/// Event: a person works with one agent, on OpenCode, and it runs `ade`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_agent_on_opencode_comes_as_itself_and_is_never_the_owner() {
    if !starts() {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (server, launches) = opencode(&core);
    let mut owner = core.owner().await;
    let project = core.project("alone");
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &project,
            mode: crate::wire::agents::AdapterAgentMode::Single,
        }])
        .unwrap();
    let client = AccountClient::OpenCode2;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    let args = json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": client, "account_id": account.id, "model": MODEL, "cwd": {"kind": "project"}});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    launches.recv_timeout(BOUND).unwrap();

    let shell = server.process(0);
    let (mut ade, welcome) = core.capability(&shell).await;
    assert_eq!(welcome["principal"]["kind"], "role", "{welcome}");
    assert_eq!(welcome["principal"]["set"], "agent", "{welcome}");
    assert_eq!(welcome["principal"]["role_id"], started["role"]["id"]);
    ok(&ade.req("role.list", json!({"project_id": project})).await);
    let stops = ade
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    reason(&stops, "not_in_set");
    is_no_owner(&core, &shell).await;
}
