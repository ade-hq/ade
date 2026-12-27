//! The settings that name another payer stand where only the client's own rules lead: in its default
//! folder, or in the main checkout of a linked worktree (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_stays_in};

/// Put together here, as the value of `payer_files`.
fn value() -> String {
    ["https://fixture", "folder.invalid"].join("-")
}

/// A Qwen Code that takes a session and stays in it.
fn fake_qwen(core: &Core) -> mpsc::Receiver<Launch> {
    let program = core.root.path().canonicalize().unwrap().join("bin/qwen");
    fs::write(&program, "").unwrap();
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"0.31.1\n").unwrap();
                return;
            }
            let session = (args.windows(2))
                .find(|pair| matches!(pair[0].as_str(), "--session-id" | "--resume"));
            let launch = Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session: session.unwrap()[1].clone(),
                args,
                input_bytes: Default::default(),
            };
            send.send(launch).unwrap();
            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    launches
}

impl Account {
    /// A subscription in the folder that the client takes by itself.
    pub(in super::super) async fn in_the_default_folder(
        core: &Core,
        owner: &mut Client,
        client: AccountClient,
    ) -> Self {
        let home = core.root.path().join("home").join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        let args = json!({"client": client, "kind": "subscription", "path": home,
            "label": "default", "overage": "none"});
        let registered = owner
            .mutation("account.register", args, Uuid::now_v7())
            .await;
        let location = &ok(&registered)["account"]["home"]["location"];
        assert_eq!(*location, "client_default", "{registered}");
        Self::from_response(&registered, client)
    }
}

/// An agent of the plan on the account in the client's default folder, and a lead beside it.
struct InDefaultFolder {
    case: Case,
    lead: Client,
    role: Value,
    session: String,
    qwen: mpsc::Receiver<Launch>,
}

impl InDefaultFolder {
    async fn new(client: AccountClient) -> Self {
        // Codex has its stand-in in either case.
        let mut case = Case::new(AccountClient::Codex).await;
        let qwen = fake_qwen(&case.core);
        case.own = Account::in_the_default_folder(&case.core, &mut case.owner, client).await;
        if client == AccountClient::Codex {
            case.own.catalogue(&[SOL]);
            trust_hooks(&case.core, &case.own);
            let check = json!({"account_id": case.own.id});
            ok(&case.owner.req("account.check_sign_in", check).await);
            case.own.reading(&case.core, 20, now() + HOUR);
        }
        let lead = case.lead().await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        let mut made = Self {
            case,
            lead,
            role: Value::Null,
            session: String::new(),
            qwen,
        };
        if client == AccountClient::Codex {
            let working = made.case.working().await;
            (made.role, made.session) = (working.started, working.launch.session);
        } else {
            made.qwen_works().await;
        }
        made
    }

    async fn qwen_works(&mut self) {
        let args = json!({"project_id": self.case.project, "client": "qwen_code",
            "role": {"key": "worker", "title": "worker"}, "account_id": self.case.own.id,
            "cwd": {"kind": "project"}, "control": {"set": "worker"}});
        let started = (self.case.owner)
            .mutation("agent.start", args, Uuid::now_v7())
            .await;
        self.role = ok(&started).clone();
        self.session = self.launched().session;
        let folder = self.case.own.home.join("projects/-fixture/chats");
        fs::create_dir_all(&folder).unwrap();
        let record = folder.join(format!("{}.jsonl", self.session));
        let line = json!({"uuid": Uuid::now_v7(), "sessionId": self.session, "type": "user",
            "timestamp": timestamp(now()),
            "message": {"role": "user", "parts": [{"text": "Fix it"}]}});
        fs::write(&record, format!("{line}\n")).unwrap();
        let payload = json!({"hook_event_name": "SessionStart", "session_id": self.session,
            "source": "startup", "transcript_path": record});
        let terminal = &self.role["terminal"];
        let report = serde_json::from_value(json!({
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "source": "qwen_hook", "event": "SessionStart",
            "payload_bytes": payload.to_string().len(), "payload": payload, "truncated": false,
        }))
        .unwrap();
        let service = self.case.core.service();
        service.pty.adapter_report(&service, &report, None);
        wait("the session that can be resumed", || {
            (adapter(&self.case.core, terminal)?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        // The account was named for the first start. From here on the plan decides.
        let handle = store(&self.case.core);
        let _held = handle.lock().unwrap();
        let forget = "DELETE FROM role_accounts WHERE role_id = ?1";
        let role = self.role["role"]["id"].as_str();
        assert_eq!(self.case.core.db().execute(forget, [role]).unwrap(), 1);
    }

    /// The process that has started, in the client's default folder.
    fn launched(&self) -> Launch {
        let client = self.case.own.client;
        let started = match client {
            AccountClient::QwenCode => &self.qwen,
            _ => &self.case.codex,
        };
        let launch = started.recv_timeout(BOUND).expect("the agent started");
        let variable = client.home_variable().unwrap();
        assert_eq!(launch.env.get(OsStr::new(variable)), None);
        launch
    }

    fn nobody_launched(&self) {
        self.case.nobody_launched();
        assert!(self.qwen.try_recv().is_err());
    }

    /// The lead starts another agent on the account by its name.
    async fn names(&mut self, key: &str) -> Value {
        let account = &self.case.own;
        self.case.names(&mut self.lead, key, account).await
    }

    /// The lead sends the worker on in the session that it has.
    async fn resumes(&mut self) -> Value {
        let args = json!({"role_id": self.role["role"]["id"], "expect_generation": 1,
            "grace_ms": 0, "session": "resume"});
        let press = self.lead.mutation("agent.relaunch", args, Uuid::now_v7());
        press.await
    }

    /// Both presses start the client.
    async fn both_start(&mut self) {
        let answer = self.names("second").await;
        println!("a new agent: {answer}");
        assert_account(ok(&answer), &self.case.own);
        self.launched();
        let answer = self.resumes().await;
        println!("its own session: {answer}");
        assert_account(ok(&answer), &self.case.own);
        assert_eq!(self.launched().session, self.session);
        self.nobody_launched();
    }
}

/// The payer holds the session's own account, so the plan has looked for another one and has none.
/// Each row of the own account says why it is out. The plan's table has no model of Qwen Code, and
/// so no row for such an account.
#[track_caller]
fn held_by_the_payer(answer: &Value, own: &Account) {
    assert_eq!(answer["error"]["code"], "no_account", "{answer}");
    let rows = answer["error"]["details"]["candidates"].as_array().unwrap();
    let mut rows = rows.iter().filter(|row| row["account_id"] == json!(own.id));
    if own.client == AccountClient::QwenCode {
        assert!(rows.next().is_none(), "{answer}");
        return;
    }
    let unpaid = |row: &Value| {
        let mut reasons = row["reasons"].as_array().unwrap().iter();
        reasons.any(|reason| reason == "billing_unverified")
    };
    assert!(rows.next().is_some_and(unpaid), "{answer}");
    assert!(rows.all(unpaid), "{answer}");
}

/// One card, which names this file as the one that sends the work to another payer.
async fn names_the_file(case: &mut Case, answer: &Value, file: &Path) {
    assert_eq!(reasons(answer), json!(["payer_unknown"]), "{answer}");
    let listed = case.owner.req("control.approval.list", json!({})).await;
    let listed = &ok(&listed)["approvals"];
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    let named = &listed[0]["subject"]["terms"]["paid_elsewhere"];
    let path = named["path"].as_str();
    let path = path.unwrap_or_else(|| panic!("no file is named: {listed}"));
    assert_eq!(
        fs::canonicalize(path).unwrap(),
        fs::canonicalize(file).unwrap()
    );
    assert_stays_in(&value(), file, &case.core, &[answer, listed]);
}

/// Event: the person's own folder of Codex or Qwen Code is the account, and its settings choose a
/// provider that is paid by use. No agent starts one there or sends one on, until the settings name
/// nobody again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_in_the_settings_of_the_default_folder_holds_an_agents_start() {
    for client in [AccountClient::Codex, AccountClient::QwenCode] {
        let mut made = InDefaultFolder::new(client).await;
        let home = &made.case.own.home;
        let (file, text) = if client == AccountClient::Codex {
            let file = home.join("config.toml");
            let plain = fs::read_to_string(&file).unwrap();
            (file, format!("openai_base_url = \"{}\"\n{plain}", value()))
        } else {
            let chooses = json!({"security": {"auth":
                {"selectedType": "openai", "baseUrl": value()}}});
            (home.join("settings.json"), chooses.to_string())
        };
        let before = fs::read_to_string(&file).ok();
        fs::write(&file, text).unwrap();

        let answer = made.resumes().await;
        println!("{client:?}, its own session: {answer}");
        held_by_the_payer(&answer, &made.case.own);
        assert!(terminal_generation(&made.case.core, &made.role["terminal"], 1).is_some());
        made.nobody_launched();
        let answer = made.names("another").await;
        println!("{client:?}, a new agent: {answer}");
        names_the_file(&mut made.case, &answer, &file).await;
        made.nobody_launched();

        match before {
            Some(text) => fs::write(&file, text).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        made.both_start().await;
    }
}

/// The person's own Codex often knows other providers. One that no setting selects pays for nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_default_codex_folder_stays_a_plan_beside_a_profile_that_is_not_selected() {
    let mut made = InDefaultFolder::new(AccountClient::Codex).await;
    let file = made.case.own.home.join("config.toml");
    let plain = fs::read_to_string(&file).unwrap();
    let others = format!(
        "\n[profiles.elsewhere]\nmodel_provider = \"gateway\"\n\n[model_providers.gateway]\n\
         name = \"Gateway\"\nbase_url = \"{}\"\n",
        value()
    );
    fs::write(&file, plain + &others).unwrap();
    made.both_start().await;
}

/// Writes into the main checkout's own local settings, and gives the file.
fn in_the_main_checkout(case: &Case, variable: &str) -> PathBuf {
    let folder = case.core.root.path().join("team/.claude");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.local.json");
    let settings = json!({"env": {variable: value()}});
    fs::write(&file, settings.to_string()).unwrap();
    file
}

/// Claude Code reads the main checkout's local settings for a linked worktree, but not on Windows.
fn read_from_a_worktree() -> bool {
    ade_platform::host_os() != ade_platform::HostOs::Windows
}

/// An agent at work in a linked worktree of the project.
async fn in_a_worktree(case: &mut Case) -> (Value, Working) {
    let (tree, linked) = linked_checkout(&case.core, &case.project);
    assert!(!linked.join(".claude").exists());
    let cwd = json!({"kind": "worktree", "worktree_id": tree});
    case.core.service().pty.test_queue_turn_gates();
    let args = json!({"project_id": case.project, "role": {"key": "worker", "title": "worker"},
        "client": "claude_code", "cwd": cwd, "control": {"set": "worker"}});
    let started = (case.owner)
        .mutation("agent.start", args, Uuid::now_v7())
        .await;
    let started = ok(&started).clone();
    assert_eq!(started["terminal"]["worktree_id"], tree);
    let launch = case.launched();
    assert_home(&launch, &case.own);
    let mut peer = verified_claude(&case.core, &started["terminal"], &launch, false).await;
    idle(&case.core, &mut peer, &started["terminal"], &launch).await;
    let role = Working {
        started,
        launch,
        peer,
    };
    (cwd, role)
}

/// What a lead asks for in a linked worktree.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    OwnSession,
    /// The same session on the account that the person has chosen since.
    Move,
    NewAgent,
}

impl Press {
    async fn made(
        self,
        case: &Case,
        lead: &mut Client,
        (cwd, role): &(Value, Working),
        key: &str,
    ) -> Value {
        if self != Self::NewAgent {
            return role.relaunch(lead, 1, json!({"session": "resume"})).await;
        }
        let new = json!({"project_id": case.project, "role": {"key": key, "title": key},
            "client": "claude_code", "account_id": case.own.id, "cwd": cwd,
            "control": {"set": "worker"}});
        lead.mutation("agent.start", new, Uuid::now_v7()).await
    }

    /// Exactly this has started, and nothing else.
    fn started(self, case: &Case, answer: &Value, role: &Working) {
        let account = match self {
            Self::Move => &case.other,
            _ => &case.own,
        };
        assert_account(ok(answer), account);
        let launch = case.launched();
        assert_home(&launch, account);
        let same = launch.session == role.launch.session;
        assert_eq!(same, self != Self::NewAgent, "{answer}");
        case.nobody_launched();
    }
}

/// A key, then another address, stands in the main checkout's local settings alone. The press
/// starts nobody, and once the file is gone the same press goes through.
async fn held_in_a_worktree(press: Press) {
    for (variable, reason) in [
        ("ANTHROPIC_API_KEY", "api_account"),
        ("ANTHROPIC_BASE_URL", "payer_unknown"),
    ] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let mut lead = case.lead().await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        let worker = in_a_worktree(&mut case).await;
        let role = &worker.1;
        if press == Press::Move {
            let both = [(&case.own, None), (&case.other, None)];
            plan(&case.core, &case.project, &both, &[], false);
            let id = &role.started["role"]["id"];
            super::super::choice::choose(&case.core, id, &case.other);
        }
        let file = in_the_main_checkout(&case, variable);
        let answer = press.made(&case, &mut lead, &worker, "another").await;
        println!("{press:?}, {variable}: {answer}");
        if !read_from_a_worktree() {
            press.started(&case, &answer, role);
            continue;
        }
        match press {
            Press::OwnSession => held_by_the_payer(&answer, &case.own),
            Press::Move => {
                let details = &answer["error"]["details"];
                assert_eq!(details["account_id"], json!(case.other.id), "{answer}");
                assert_eq!(details["reason"], "billing_unverified", "{answer}");
            }
            Press::NewAgent => {
                assert_eq!(reasons(&answer), json!([reason]), "{answer}");
                if reason == "payer_unknown" {
                    names_the_file(&mut case, &answer, &file).await;
                    let listed = case.owner.req("control.approval.list", json!({})).await;
                    let terms = &ok(&listed)["approvals"][0]["subject"]["terms"];
                    Names::Address.is_named(&terms["paid_elsewhere"], &file);
                }
            }
        }
        role.assert_untouched(&case.core, 1);
        case.nobody_launched();

        fs::remove_file(file).unwrap();
        // The first request still waits for the person, so a new agent has a name of its own.
        let answer = press.made(&case, &mut lead, &worker, "second").await;
        println!("{press:?}, {variable} is gone: {answer}");
        press.started(&case, &answer, role);
    }
}

/// Event: a lead sends a worker on in its own session, in a linked worktree.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_in_the_main_checkouts_local_settings_holds_a_session_in_a_linked_worktree() {
    held_in_a_worktree(Press::OwnSession).await;
}

/// Event: the same, and the session would go to the account that the person has chosen since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_in_the_main_checkouts_local_settings_holds_a_move_in_a_linked_worktree() {
    held_in_a_worktree(Press::Move).await;
}

/// Event: a lead asks for a new agent in a linked worktree, on an account that it names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_in_the_main_checkouts_local_settings_holds_a_new_agent_in_a_linked_worktree() {
    held_in_a_worktree(Press::NewAgent).await;
}

/// Event: the computer restarts, and the agent worked in a linked worktree. Nobody presses anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_starts_nobody_in_a_linked_worktree_where_the_main_checkout_names_a_key() {
    for key in [true, false] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let (_, role) = in_a_worktree(&mut case).await;
        reboot_policy(&mut case.owner, &role.started).await;
        if key {
            in_the_main_checkout(&case, "ANTHROPIC_API_KEY");
        }
        let Working {
            started,
            launch,
            peer,
        } = role;
        drop(peer);
        case.core.restart();
        if !(key && read_from_a_worktree()) {
            assert_eq!(case.launched().session, launch.session, "a key {key}");
            case.nobody_launched();
            continue;
        }
        let mut owner = case.core.owner().await;
        let last = tokio::select! {
            biased;
            launch = wait("a start or the end of the recovery", || {
                case.core.launches.try_recv().ok()
            }) => panic!("the core started {} where a key pays", launch.session),
            last = wait_recovery(&mut owner, &case.project, &started, "failed") => last,
        };
        assert_eq!(last["reason"], "billing_route", "{last}");
        case.nobody_launched();
    }
}
