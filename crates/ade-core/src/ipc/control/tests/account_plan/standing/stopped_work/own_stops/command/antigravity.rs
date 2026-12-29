//! The same bounds for Antigravity: its own `Stop` ends the turn (docs/contracts/accounts.md 4.4).
use super::*;
mod ended_stop;
mod reading_time;

const USAGE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/antigravity/usage/recorded.json"
));

/// The recorded answer, with 60% of each limit used and an hour until its reset. The core can ask
/// for it again before a check, so nothing else may stand in its place.
fn usage() -> Vec<u8> {
    let mut usage: Value = serde_json::from_slice(USAGE).unwrap();
    let groups = usage["command"]["data"]["groups"].as_array_mut().unwrap();
    for group in groups {
        for bucket in group["buckets"].as_array_mut().unwrap() {
            bucket["remaining_fraction"] = json!(0.4);
            bucket["reset_time"] = json!(timestamp(now() + 60 * MINUTE));
        }
    }
    usage.to_string().into_bytes()
}

/// An agent on a Google subscription, in its first turn.
struct Agy {
    project: String,
    account: Account,
    terminal: Value,
    session: String,
}

impl Agy {
    async fn start(core: &Core, owner: &mut Client) -> Self {
        let program = core.root.path().join("bin/agy");
        fs::write(&program, "").unwrap();
        core.machine.register_program(
            program,
            Arc::new(|ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                } else if args == ["usage", "--json"] {
                    ctx.write_out(&usage()).unwrap();
                } else {
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }),
        );
        let home = core.service().platform.paths.home().to_owned();
        let home = home.join(".gemini/antigravity-cli");
        fs::create_dir_all(&home).unwrap();
        let account = json!({"client": "antigravity", "kind": "subscription", "path": home,
            "label": "agy-one", "overage": "none"});
        let account = owner
            .mutation("account.register", account, Uuid::now_v7())
            .await;
        let account = Account::from_response(&account, AccountClient::Antigravity);
        let project = core.project("team");
        let args = json!({"project_id": project, "role": {"key": "worker", "title": "worker"},
            "client": "antigravity", "account_id": account.id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}, "prompt": "Count the rows"});
        let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let agent = Self {
            project,
            account,
            terminal: ok(&started)["terminal"].clone(),
            session: Uuid::now_v7().to_string(),
        };
        agent.reports(core, "SessionStart", json!({}));
        agent.reports(core, "PreInvocation", json!({}));
        agent
    }

    fn reports(&self, core: &Core, event: &str, mut payload: Value) {
        if event == "statusline" {
            payload["conversation_id"] = json!(self.session);
        } else {
            payload["conversationId"] = json!(self.session);
            payload["rootConversationId"] = json!(self.session);
        }
        let report = json!({"terminal_id": self.terminal["id"],
            "generation": self.terminal["generation"], "source": "antigravity_hook",
            "event": event, "payload_bytes": payload.to_string().len(), "payload": payload,
            "truncated": false});
        let report = serde_json::from_value(report).unwrap();
        let service = core.service();
        let outcome = service.pty.adapter_report(&service, &report, None);
        let accepted = matches!(outcome, crate::agents::ReportOutcome::Accepted);
        assert!(accepted, "{event}");
    }

    fn shows(&self, core: &Core, state: &str) {
        self.reports(core, "statusline", json!({"agent_state": state}));
    }

    fn asks(&self, core: &Core) {
        let dialog = json!({"agent_state": "tool_use", "tool_confirmation_pending": true});
        self.reports(core, "statusline", dialog);
    }

    /// The end of a turn, with nothing left running or with a command of its own.
    fn ends(&self, core: &Core, fully_idle: bool) {
        let end = json!({"terminationReason": "NO_TOOL_CALL", "error": "",
            "fullyIdle": fully_idle});
        self.reports(core, "Stop", end);
    }

    fn types(&self, core: &Core, keys: &[u8]) {
        core.service().pty.test_type(id(&self.terminal), keys);
    }

    fn over_its_ceiling(&self, core: &Core) {
        ceiling(core, &self.account, 50);
    }

    /// A check finds the bound reached and lets the agent run.
    async fn is_not_cut(&self, core: &Core, why: &str) {
        let seen = traced(core, "account.gate_pending");
        check_gates(core, &self.project);
        wait(why, || {
            (traced(core, "account.gate_pending") > seen).then_some(())
        })
        .await;
        let runs = terminal_generation(core, &self.terminal, 1);
        assert!(runs.is_some(), "{why}");
    }

    /// The same once the tab has been quiet for its two seconds.
    async fn is_not_cut_when_quiet(&self, core: &Core, why: &str) {
        tokio::time::sleep(Duration::from_millis(2_200)).await;
        self.is_not_cut(core, why).await;
    }
}

/// Event: the person set a ceiling on the Google subscription, set it to nothing, set the project's
/// limit on it, or gave the account to another project, and the agent ends its turn. Nothing but its
/// `Stop` asks for the check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_stops_an_antigravity_agent_as_soon_as_its_turn_ends() {
    for bound in ["ceiling", "nothing", "share", "zero", "plan"] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let agent = Agy::start(&core, &mut owner).await;
        hear_notices(&core);
        match bound {
            "ceiling" => agent.over_its_ceiling(&core),
            "nothing" => ceiling(&core, &agent.account, 0),
            "share" => {
                let kept = [(&agent.account, Some(50))];
                plan(&core, &agent.project, &kept, &[], false);
            }
            "zero" => {
                let kept = [(&agent.account, Some(0))];
                plan(&core, &agent.project, &kept, &[], false);
            }
            _ => {
                let other = Account {
                    id: core.account(&mut owner).await,
                    home: PathBuf::new(),
                    client: AccountClient::ClaudeCode,
                };
                plan(&core, &agent.project, &[(&other, None)], &[], false);
            }
        }
        agent.is_not_cut(&core, "a turn runs").await;
        agent.ends(&core, true);
        stopped(&core, &agent.terminal).await;
        let told = stop_notice(&core).await;
        assert!(!told.contains("command"), "{told}");
        let why = match bound {
            "ceiling" => "agy-one reached its 50% ceiling. ",
            "share" => "the project reached its 50% limit on agy-one. ",
            "zero" => "the project reached its 0% limit on agy-one. ",
            _ => continue,
        };
        let why = format!("Stopped at the end of its turn: {why}");
        assert!(told.starts_with(&why), "{told}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_tab_says_that_antigravity_needs_a_manual_restart() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    // The person allows extra charges after starting on the subscription.
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":agent.account.id, "overage":"possible"}),
        )
        .await);
    let binding = adapter(&core, &agent.terminal).unwrap();
    let role = &binding["binding"]["role_id"];
    let policy = json!({
        "role_id": role, "on_reboot": false, "on_reset": true, "on_crash": false,
        "authority": "ade", "expect_revision": 0
    });
    ok(&owner.req("role.recovery.set", policy).await);
    plan(&core, &agent.project, &[(&agent.account, None)], &[], true);

    let mut exhausted: Value = serde_json::from_slice(&usage()).unwrap();
    let groups = exhausted["command"]["data"]["groups"]
        .as_array_mut()
        .unwrap();
    for group in groups {
        for bucket in group["buckets"].as_array_mut().unwrap() {
            bucket["remaining_fraction"] = json!(0.0);
        }
    }
    let exhausted = exhausted.to_string();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["usage", "--json"] {
                ctx.write_out(exhausted.as_bytes()).unwrap();
            } else if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            }
        }),
    );
    core.service()
        .check_sign_in(&agent.account.id, None)
        .unwrap();
    check_gates(&core, &agent.project);
    agent.ends(&core, true);
    stopped(&core, &agent.terminal).await;
    wait("the limit stop after looking for a successor", || {
        (traced(&core, "notifications.gate_stop") == 1).then_some(())
    })
    .await;

    let features: Vec<_> = FEATURES.iter().copied().chain(["limit_goes_on"]).collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let listed = window
        .req("terminal.list", json!({"project_id": agent.project}))
        .await;
    let tab = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == agent.terminal["id"])
        .unwrap();
    assert_eq!(tab["agent"]["gate_stop"]["gate"], "vendor_limit", "{tab}");
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_limit_tab_does_not_promise_a_restart_before_proof() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    let transcript =
        crate::agents::antigravity::transcript_path(&agent.account.home, &agent.session);
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(transcript, "").unwrap();
    agent.reports(&core, "SessionStart", json!({}));
    wait("the Antigravity session can be resumed", || {
        (adapter(&core, &agent.terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    let binding = adapter(&core, &agent.terminal).unwrap();
    let policy = json!({"role_id": binding["binding"]["role_id"],
        "on_reboot": false, "on_reset": true, "on_crash": false,
        "authority": "ade", "expect_revision": 0});
    ok(&owner.req("role.recovery.set", policy).await);
    plan(&core, &agent.project, &[(&agent.account, None)], &[], false);

    let mut exhausted: Value = serde_json::from_slice(&usage()).unwrap();
    for group in exhausted["command"]["data"]["groups"]
        .as_array_mut()
        .unwrap()
    {
        for bucket in group["buckets"].as_array_mut().unwrap() {
            bucket["remaining_fraction"] = json!(0.0);
        }
    }
    let exhausted = exhausted.to_string();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["usage", "--json"] {
                ctx.write_out(exhausted.as_bytes()).unwrap();
            } else if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            }
        }),
    );
    core.service()
        .check_sign_in(&agent.account.id, None)
        .unwrap();
    check_gates(&core, &agent.project);
    agent.ends(&core, true);
    stopped(&core, &agent.terminal).await;

    let features: Vec<_> = FEATURES.iter().copied().chain(["limit_goes_on"]).collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let shown = window
        .req("terminal.list", json!({"project_id": agent.project}))
        .await;
    let tab = ok(&shown)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == agent.terminal["id"])
        .unwrap();
    assert_eq!(tab["agent"]["gate_stop"]["gate"], "vendor_limit", "{tab}");
    assert!(
        tab["limit_goes_on"].is_null(),
        "waiting for subscription proof: {tab}"
    );
}

/// Escape is seen in the status line alone, and that line can come late, into the next turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_and_an_open_dialog_are_no_end_of_an_antigravity_turn() {
    let core = looks_often("");
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    agent.over_its_ceiling(&core);
    agent.shows(&core, "idle");
    agent.is_not_cut(&core, "Escape").await;
    agent.reports(&core, "PreInvocation", json!({}));
    agent.shows(&core, "idle");
    agent.is_not_cut(&core, "a late line of the cut turn").await;
    agent.ends(&core, true);
    agent.asks(&core);
    agent.is_not_cut(&core, "a dialog").await;
    agent.shows(&core, "working");
    agent.ends(&core, true);
    check_gates(&core, &agent.project);
    stopped(&core, &agent.terminal).await;
}

/// Event: the person writes the next message as the turn ends, or answers a dialog with a digit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_holds_the_stop_of_an_antigravity_agent_and_an_answer_does_not() {
    let core = looks_often("");
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    agent.over_its_ceiling(&core);
    agent.ends(&core, true);
    agent.types(&core, b"\r");
    agent.is_not_cut_when_quiet(&core, "an Enter").await;
    agent.reports(&core, "PreInvocation", json!({}));
    agent.ends(&core, true);
    agent.types(&core, b"And the ");
    agent.is_not_cut_when_quiet(&core, "a draft").await;
    agent.types(&core, b"columns\r");
    agent.reports(&core, "PreInvocation", json!({}));
    agent.asks(&core);
    agent.types(&core, b"1");
    agent.shows(&core, "working");
    // The turn takes longer than the millisecond in which its Enter was pressed.
    tokio::time::sleep(Duration::from_millis(5)).await;
    agent.ends(&core, true);
    check_gates(&core, &agent.project);
    stopped(&core, &agent.terminal).await;
}

/// Event: the agent asks the person something, and they answer with a digit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_question_holds_no_stop_of_an_antigravity_agent() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    agent.over_its_ceiling(&core);
    let question = json!({"toolCall": {"name": "ask_question"}});
    agent.reports(&core, "PreToolUse", question.clone());
    agent.shows(&core, "tool_use");
    agent.types(&core, b"2");
    agent.is_not_cut(&core, "an answered question").await;
    agent.reports(&core, "PostToolUse", question);
    agent.ends(&core, true);
    stopped(&core, &agent.terminal).await;
}

/// Event: the agent has pushed and waits for its checks, or its command never ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_waits_an_hour_at_most_for_the_command_of_an_antigravity_agent() {
    for ends in [true, false] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let agent = Agy::start(&core, &mut owner).await;
        hear_notices(&core);
        agent.over_its_ceiling(&core);
        agent.ends(&core, false);
        let until = waits_until(&core, &agent.terminal).await;
        let state = adapter(&core, &agent.terminal).unwrap();
        let since = state["turn"]["named"]["tasks"][0]["since"].as_i64();
        assert_eq!(Some(until - 60 * MINUTE), since);
        if ends {
            // What the command brought begins a turn by itself.
            agent.reports(&core, "PreInvocation", json!({}));
            agent.is_not_cut(&core, "the turn after the command").await;
            agent.ends(&core, true);
        } else {
            an_hour_later(&core, &agent.terminal);
            check_gates(&core, &agent.project);
        }
        stopped(&core, &agent.terminal).await;
        let told = stop_notice(&core).await;
        let cut = told.contains(" Its background command had not finished and was ended. ");
        assert_eq!(cut, !ends, "{told}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_with_no_charge_answer_ends_recovery_as_unchecked() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    crate::ipc::control::tests::account_plan::standing::charge_recovery::recovery_repo(&core);
    let logs = agent
        .account
        .home
        .join("brain")
        .join(&agent.session)
        .join(".system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("transcript.jsonl"), "").unwrap();
    agent.reports(&core, "SessionStart", json!({}));
    wait("the Antigravity session can resume", || {
        (adapter(&core, &agent.terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;

    let binding = adapter(&core, &agent.terminal).unwrap();
    let role = binding["binding"]["role_id"].as_str().unwrap();
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":role, "on_reboot":true, "on_reset":false, "on_crash":false,
                "authority":"ade", "expect_revision":0,
            }),
        )
        .await);
    ok(&owner
        .req(
            "account.update",
            json!({
                "account_id":agent.account.id, "overage":"unknown",
            }),
        )
        .await);
    core.restart();
    let _owner = core.owner().await;
    crate::supervisor::duty::tick(&core.service());
    let result = store(&core).lock().unwrap().episode_of(role, 1);
    let result = result
        .unwrap()
        .expect("the resumable role has a recovery episode");
    assert_eq!(
        result.reason.as_deref(),
        Some("extra_charges_unchecked"),
        "a subscription without an answer is unchecked"
    );
    assert!(terminal_generation(&core, &agent.terminal, 2).is_none());
}
