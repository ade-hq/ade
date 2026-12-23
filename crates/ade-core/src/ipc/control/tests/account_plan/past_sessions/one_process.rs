//! One conversation is never open in two processes (adapters.md I4): an agent does not go on with
//! one that a plain terminal has open, and a plain terminal does not open one that an agent has.
use ade_platform::Signal;

use super::*;
use crate::pty::tests_hook;

/// A project with one saved conversation, and the agent that has it.
struct Saved {
    // Dropped in this order: the connection goes before its core.
    owner: Client,
    core: Core,
    codex: Option<mpsc::Receiver<Launch>>,
    project: String,
    client: AccountClient,
    /// The conversation, as the list of past sessions names it.
    past: Value,
    file: PathBuf,
}

impl Saved {
    async fn claude() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account =
            Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
        account.reading(&core, 20, now() + 3_600_000);
        let (past, file) = past(&core, &account.home, Some(&account.id));
        Self {
            core,
            owner,
            project,
            client: AccountClient::ClaudeCode,
            codex: None,
            past,
            file,
        }
    }

    async fn codex() -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = Account::create_codex(&mut owner, "codex-one").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let id = Uuid::now_v7().to_string();
        let cwd = core.root.path().join("team").canonicalize().unwrap();
        let dir = account.home.join("sessions/2026/12/18");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("rollout-2026-12-18T00-00-00-{id}.jsonl"));
        let meta = json!({"type":"session_meta",
            "payload":{"id":id,"cwd":cwd,"model_provider":"openai"}});
        fs::write(&file, format!("{meta}\n")).unwrap();
        let listed = owner
            .req(
                "terminal.list",
                json!({"project_id":project,"past_sessions":{"client":"codex"}}),
            )
            .await;
        let found = &ok(&listed)["past_sessions"]["sessions"][0];
        assert_eq!(found["session_id"], id, "{listed}");
        let past = json!({
            "client":"codex","session_id":id,"account_id":found["account_id"],
        });
        Self {
            core,
            owner,
            project,
            client: AccountClient::Codex,
            codex: Some(launches),
            past,
            file,
        }
    }

    /// The next client that starts goes on with the conversation.
    fn continued(&self) -> Launch {
        let launches = self.codex.as_ref().unwrap_or(&self.core.launches);
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(self.past["session_id"], launch.session);
        launch
    }

    fn assert_nothing_started(&self) {
        let launches = self.codex.as_ref().unwrap_or(&self.core.launches);
        assert!(launches.try_recv().is_err(), "a second client started");
    }

    async fn start_agent(&mut self, key: &str) -> Value {
        let args = json!({
            "project_id":self.project,"role":{"key":key,"title":key},"client":self.client,
            "resume_past":self.past,
        });
        self.owner
            .mutation("agent.start", args, Uuid::now_v7())
            .await
    }

    /// An agent that has the conversation and has proved it.
    async fn agent(&mut self) -> (Value, Launch) {
        let started = ok(&self.start_agent("worker").await).clone();
        let launch = self.continued();
        let terminal = &started["terminal"];
        if self.client == AccountClient::Codex {
            prove_codex(&self.core, terminal, &launch, true).await;
        } else {
            let (mut peer, _) = self.core.hello(launch.pid, None, FEATURES).await;
            let mut proof = report(&started, &launch.session, &self.file);
            proof["args"]["payload"]["source"] = json!("resume");
            proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
            peer.send(&proof).await;
        }
        wait("the conversation of the agent", || {
            let session = adapter(&self.core, terminal)?["binding"]["session"].clone();
            (session["verification"] == "verified" && session["resumable"] == true).then_some(())
        })
        .await;
        (started, launch)
    }

    async fn stop(&mut self, agent: &Value) {
        ok(&self
            .owner
            .mutation("agent.stop", stop(agent), Uuid::now_v7())
            .await);
    }

    async fn resume(&mut self, agent: &Value) -> Value {
        self.resume_on(agent, None).await
    }

    async fn resume_on(&mut self, agent: &Value, account: Option<&Account>) -> Value {
        let mut args = stop(agent);
        args["session"] = json!("resume");
        if let Some(account) = account {
            args["account_id"] = json!(account.id);
        }
        self.owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await
    }

    async fn open_in_terminal(&mut self) -> Value {
        let args = json!({
            "cwd":{"kind":"project","project_id":self.project},"resume_past":self.past,
        });
        self.owner
            .mutation("terminal.create", args, Uuid::now_v7())
            .await
    }

    async fn start_again(&mut self, tab: &Value) -> Value {
        let args = json!({"terminal_id":tab["id"],"expect_generation":1});
        self.owner
            .mutation("terminal.respawn", args, Uuid::now_v7())
            .await
    }

    fn state(&self, tab: &Value) -> (String, u64) {
        self.core
            .db()
            .query_row(
                "SELECT state, generation FROM terminals WHERE id = ?1",
                [tab["id"].as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)?.unsigned_abs())),
            )
            .unwrap()
    }

    /// The refusal names the terminal that has the conversation open.
    fn assert_open_in(&self, refused: &Value, tab: &Value) {
        assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
        assert_eq!(
            refused["error"]["details"],
            json!({"reason":"lease_held","terminal":{
                "id":tab["id"],"client":self.client,"position":tab["position"],
            }}),
            "{refused}"
        );
        self.assert_nothing_started();
    }

    /// An agent has the conversation, or may have it: no terminal is named.
    fn assert_held_by_an_agent(&self, refused: &Value) {
        assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
        assert_eq!(
            refused["error"]["details"],
            json!({"reason":"lease_held"}),
            "{refused}"
        );
        self.assert_nothing_started();
    }

    async fn an_agent_waits_for_the_terminal(mut self) {
        let (agent, _) = self.agent().await;
        self.stop(&agent).await;
        let opened = self.open_in_terminal().await;
        let tab = &ok(&opened)["terminal"];
        let plain = self.continued();

        let refused = self.resume(&agent).await;
        self.assert_open_in(&refused, tab);
        assert!(self.core.machine.identity_of(plain.pid).is_some());
        assert_eq!(self.state(tab), ("running".into(), 1));
        assert_eq!(self.state(&agent["terminal"]), ("exited".into(), 1));

        // Its client ends by itself, and the agent goes on.
        let id = tab["id"].as_str().unwrap();
        tests_hook::tree(&self.core.service().pty, id)
            .signal(Signal::Terminate)
            .unwrap();
        wait("the end of the terminal", || {
            (self.state(tab).0 == "exited").then_some(())
        })
        .await;
        let resumed = ok(&self.resume(&agent).await).clone();
        let running = self.continued();
        assert_eq!(resumed["terminal"]["generation"], 2);

        // The tab still names the conversation, and it starts again only once the agent stops.
        let refused = self.start_again(tab).await;
        self.assert_held_by_an_agent(&refused);
        assert!(self.core.machine.identity_of(running.pid).is_some());
        assert_eq!(self.state(&resumed["terminal"]), ("running".into(), 2));
        assert_eq!(self.state(tab), ("exited".into(), 1));
        self.stop(&resumed).await;
        ok(&self.start_again(tab).await);
        self.continued();
        self.assert_nothing_started();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_agent_waits_for_the_terminal_that_has_its_conversation() {
    Saved::claude()
        .await
        .an_agent_waits_for_the_terminal()
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_agent_waits_for_the_terminal_that_has_its_conversation() {
    Saved::codex().await.an_agent_waits_for_the_terminal().await;
}

/// Codex reports its session with the first message, and until then only the launch knows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_codex_has_its_conversation_before_the_first_message() {
    let mut saved = Saved::codex().await;
    let (agent, _) = saved.agent().await;
    saved.stop(&agent).await;
    let resumed = ok(&saved.resume(&agent).await).clone();
    let launch = saved.continued();
    let state = adapter(&saved.core, &resumed["terminal"]).unwrap();
    assert_eq!(state["binding"]["session"]["verification"], "pending");

    // Both are asked before either is judged. The agent goes first: a terminal that did start would
    // hold the conversation back from it.
    let other = saved.start_agent("other").await;
    let terminal = saved.open_in_terminal().await;
    let codes = [&other, &terminal].map(|reply| reply["error"]["code"].clone());
    assert_eq!(codes, ["not_resumable"; 2], "{other}\n{terminal}");
    saved.assert_held_by_an_agent(&other);
    saved.assert_held_by_an_agent(&terminal);
    assert!(saved.core.machine.identity_of(launch.pid).is_some());
    assert_eq!(saved.state(&resumed["terminal"]), ("running".into(), 2));
}

/// No way through adehq leads here any more, so the terminal's arguments are set by hand: it has
/// the conversation of an agent that runs.
async fn an_agent_beside_the_terminal_is_not_stopped(change_account: bool) {
    let mut saved = Saved::claude().await;
    let second = Account::register(
        &saved.core,
        &mut saved.owner,
        "second",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    second.reading(&saved.core, 20, now() + 3_600_000);
    let (agent, launch) = saved.agent().await;
    let home = saved.file.ancestors().nth(3).unwrap().to_owned();
    let account = saved.past["account_id"].as_str().unwrap().to_owned();
    let (other, _) = past(&saved.core, &home, Some(&account));
    let args = json!({
        "cwd":{"kind":"project","project_id":saved.project},"resume_past":other,
    });
    let opened = saved
        .owner
        .mutation("terminal.create", args, Uuid::now_v7())
        .await;
    let tab = &ok(&opened)["terminal"];
    let plain = last_launch(&saved.core);
    let changed = saved.core.db().execute(
        "UPDATE terminals SET shell_args = json_array('--resume', ?1) WHERE id = ?2",
        params![launch.session, tab["id"].as_str().unwrap()],
    );
    assert_eq!(changed.unwrap(), 1);

    let refused = saved
        .resume_on(&agent, change_account.then_some(&second))
        .await;
    saved.assert_open_in(&refused, tab);
    for pid in [launch.pid, plain.pid] {
        assert!(saved.core.machine.identity_of(pid).is_some());
    }
    assert_eq!(saved.state(&agent["terminal"]), ("running".into(), 1));
    assert!(move_states(&saved.core, &agent["terminal"]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_is_refused_before_it_stops_the_agent() {
    an_agent_beside_the_terminal_is_not_stopped(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_account_is_refused_before_it_stops_the_agent() {
    an_agent_beside_the_terminal_is_not_stopped(true).await;
}
