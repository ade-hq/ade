//! The settings that name another payer stand where only the client's own rules lead: in its default
//! folder, or in the main checkout of a linked worktree (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_stays_in};

/// Put together here, as the value of `payer_files`.
fn value() -> String {
    ["https://fixture", "folder.invalid"].join("-")
}

/// A Qwen Code that takes a session and stays in it.
pub(in super::super) fn fake_qwen(core: &Core) -> mpsc::Receiver<Launch> {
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

    /// Both presses start the client. The first one comes right after the settings have changed, so
    /// nothing but them can have held it before.
    async fn both_start(&mut self, session_first: bool) {
        for session in [session_first, !session_first] {
            if session {
                let answer = self.resumes().await;
                println!("its own session: {answer}");
                assert_account(ok(&answer), &self.case.own);
                assert_eq!(self.launched().session, self.session);
            } else {
                let answer = self.names("second").await;
                println!("a new agent: {answer}");
                assert_account(ok(&answer), &self.case.own);
                self.launched();
            }
        }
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
    for (client, session_first) in [
        (AccountClient::Codex, true),
        (AccountClient::Codex, false),
        (AccountClient::QwenCode, true),
        (AccountClient::QwenCode, false),
    ] {
        println!("{client:?}, the session first {session_first}");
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
        made.both_start(session_first).await;
    }
}

/// The person's own Codex often knows other providers. One that no setting selects pays for nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_default_codex_folder_stays_a_plan_beside_a_profile_that_is_not_selected() {
    for session_first in [true, false] {
        println!("the session first {session_first}");
        let mut made = InDefaultFolder::new(AccountClient::Codex).await;
        let file = made.case.own.home.join("config.toml");
        let plain = fs::read_to_string(&file).unwrap();
        let others = format!(
            "\n[profiles.elsewhere]\nmodel_provider = \"gateway\"\n\n[model_providers.gateway]\n\
             name = \"Gateway\"\nbase_url = \"{}\"\n",
            value()
        );
        fs::write(&file, plain + &others).unwrap();
        made.both_start(session_first).await;
    }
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
    /// The account that it leads to.
    fn account(self, case: &Case) -> &Account {
        match self {
            Self::Move => &case.other,
            _ => &case.own,
        }
    }

    /// The press with the card that the person has approved, if any: its answer, and what it has
    /// started by then. A move answers only once the client has reported its session there.
    async fn made(
        self,
        case: &Case,
        lead: &mut Client,
        (cwd, role): &(Value, Working),
        (key, card): (&str, Option<&Value>),
    ) -> (Value, Option<Launch>) {
        let (op, args) = if self == Self::NewAgent {
            let new = json!({"project_id": case.project, "role": {"key": key, "title": key},
                "client": "claude_code", "account_id": case.own.id, "cwd": cwd,
                "control": {"set": "worker"}});
            ("agent.start", new)
        } else {
            let same = json!({"session": "resume"});
            ("agent.relaunch", role.args(1, same))
        };
        lead.id += 1;
        let mut request = json!({"t": "req", "id": lead.id, "op": op, "op_id": Uuid::now_v7(),
            "args": args});
        if let Some(id) = card {
            request["approval"] = json!({"approval_id": id});
        }
        println!("{self:?} {key}: asks, with a card {}", card.is_some());
        lead.send(&request).await;
        let answer = lead.read();
        tokio::pin!(answer);
        let launch = tokio::select! {
            answer = &mut answer => return (answer, None),
            launch = wait("a start or the answer", || case.core.launches.try_recv().ok()) => launch,
        };
        println!("{self:?} {key}: {} has started", launch.session);
        let _proof = if self == Self::Move {
            let current = json!({"id": role.terminal()["id"], "generation": 2});
            let proof = verified_claude(&case.core, &current, &launch, true).await;
            println!("{self:?} {key}: the client has reported its session");
            Some(proof)
        } else {
            None
        };
        (answer.await, Some(launch))
    }

    /// Exactly this has started, and nothing else.
    fn started(self, case: &Case, (answer, launch): (Value, Option<Launch>), role: &Working) {
        let account = self.account(case);
        assert_account(ok(&answer), account);
        let launch = launch.unwrap_or_else(|| case.launched());
        assert_home(&launch, account);
        let same = launch.session == role.launch.session;
        assert_eq!(same, self != Self::NewAgent, "{answer}");
        case.nobody_launched();
    }
}

/// The person has one card about this start: why it waits, the account that it would be on, and the
/// file where that one hides who pays. Gives the card's id.
async fn asks_the_person(
    case: &mut Case,
    answer: &Value,
    (account, reason): (&str, &str),
    file: &Path,
) -> Value {
    assert_eq!(reasons(answer), json!([reason]), "{answer}");
    let listed = case.owner.req("control.approval.list", json!({})).await;
    let listed = ok(&listed)["approvals"].as_array().unwrap();
    let [card] = listed.as_slice() else {
        panic!("one card: {listed:?}");
    };
    assert_eq!(card["id"], answer["error"]["details"]["approval_id"]);
    assert_eq!(card["reasons"], json!([reason]), "{card}");
    let terms = &card["subject"]["terms"];
    assert_eq!(terms["account_id"], json!(account), "{card}");
    let named = &terms["paid_elsewhere"];
    if reason == "api_account" {
        assert!(named.is_null(), "{card}");
    } else {
        Names::Address.is_named(named, file);
    }
    assert_stays_in(&value(), file, &case.core, &[answer, card]);
    card["id"].clone()
}

/// A key, then another address, stands in the main checkout's local settings alone. The press
/// starts nobody. Once the file is gone the same press goes through, and beside the file it does
/// where the person has said yes to the card.
async fn held_in_a_worktree(press: Press) {
    // No card is made about the session's own account: the plan has looked for another one.
    let ways: &[bool] = match press {
        Press::OwnSession => &[false],
        Press::Move | Press::NewAgent => &[false, true],
    };
    for (variable, reason) in [
        ("ANTHROPIC_API_KEY", "api_account"),
        ("ANTHROPIC_BASE_URL", "payer_unknown"),
    ] {
        for &by_the_persons_yes in ways {
            let mut case = Case::new(AccountClient::ClaudeCode).await;
            let mut lead = case.lead().await;
            plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
            let worker = in_a_worktree(&mut case).await;
            let role = &worker.1;
            if press == Press::Move {
                let organization = Uuid::now_v7();
                claude_copy_organizations(&role.launch, &case.other, organization, organization);
                let both = [(&case.own, None), (&case.other, None)];
                plan(&case.core, &case.project, &both, &[], false);
                let id = &role.started["role"]["id"];
                super::super::choice::choose(&case.core, id, &case.other);
            }
            let file = in_the_main_checkout(&case, variable);
            let made = press
                .made(&case, &mut lead, &worker, ("another", None))
                .await;
            println!("{press:?}, {variable}: {}", made.0);
            if !read_from_a_worktree() {
                press.started(&case, made, role);
                continue;
            }
            let (answer, launch) = made;
            let card = if press == Press::OwnSession {
                held_by_the_payer(&answer, &case.own);
                Value::Null
            } else {
                let on = press.account(&case).id.clone();
                asks_the_person(&mut case, &answer, (on.as_str(), reason), &file).await
            };
            assert!(launch.is_none(), "{answer}");
            role.assert_untouched(&case.core, 1);
            case.nobody_launched();

            let again = if by_the_persons_yes {
                let yes = json!({"approval_id": card, "decision": "approve"});
                ok(&case.owner.req("control.approval.decide", yes).await);
                ("another", Some(&card))
            } else {
                fs::remove_file(file).unwrap();
                // The first request still waits for the person, so a new agent has a name of its own.
                ("second", None)
            };
            let made = press.made(&case, &mut lead, &worker, again).await;
            println!(
                "{press:?}, {variable}, again, the person's yes {by_the_persons_yes}: {}",
                made.0
            );
            press.started(&case, made, role);
        }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qwen_names_held_mail_before_bringing_it_on_a_confirmed_resume() {
    use std::io::Write as _;

    let mut made = InDefaultFolder::new(AccountClient::QwenCode).await;
    let core = &made.case.core;
    let account = &made.case.own;
    let tab = &made.role["terminal"];
    core.service().pty.test_queue_turn_gates();
    let record = account
        .home
        .join("projects/-fixture/chats")
        .join(format!("{}.jsonl", made.session));
    let telemetry = json!({"type":"system","subtype":"ui_telemetry","systemPayload":{"uiEvent":{
        "event.name":"qwen-code.api_error","prompt_id":"fixture-limit","status_code":402,
        "auth_type":"qwen-subscription","error_message":"You've used up your test subscription quota",
    }}});
    let mut transcript = fs::OpenOptions::new().append(true).open(record).unwrap();
    writeln!(transcript, "{telemetry}").unwrap();
    drop(transcript);
    for (event, mut payload) in [
        ("UserPromptSubmit", json!({"prompt":"First turn"})),
        ("StopFailure", json!({"error":"billing_error"})),
    ] {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(made.session);
        payload["prompt_id"] = json!("fixture-limit");
        let report = serde_json::from_value(json!({
            "terminal_id":tab["id"],"generation":tab["generation"],"source":"qwen_hook",
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false,
        })).unwrap();
        let service = core.service();
        assert!(matches!(
            service.pty.adapter_report(&service, &report, None),
            crate::agents::ReportOutcome::Accepted
        ));
    }
    wait("Qwen reports its subscription limit", || {
        (adapter(core, tab)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let owner = &mut made.case.owner;
    let terms = json!({"account_id":account.id,"overage":"unknown"});
    ok(&owner.req("account.update", terms).await);
    {
        let shared = store(core);
        let _guard = shared.lock().unwrap();
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
    }
    let created = made
        .lead
        .mutation(
            "task.create",
            json!({"project_id":made.case.project,"title":"Qwen at its limit","kind":"routine"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let args = json!({"task_id":task,"to":{"kind":"role","role_id":made.role["role"]["id"]},"purpose":"work"});
    let dispatched = made
        .lead
        .mutation("task.dispatch", args, Uuid::now_v7())
        .await;
    assert!(ok(&dispatched)["assignment_id"].is_string(), "{dispatched}");
    let tabs = owner.req("terminal.list", json!({})).await;
    let found = ok(&tabs)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == tab["id"])
        .unwrap();
    assert_eq!(found["unread_mail_count"], 1, "{found}");
    assert!(
        found["waits"]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("limit_dispatch:")),
        "the tab omitted its held letter before a personal yes: {found}"
    );
    let mut args = json!({"role_id":made.role["role"]["id"],"expect_generation":1,
        "grace_ms":0,"session":"resume","expect_account_id":account.id});
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = &refused["error"]["details"]["confirm_unknown_limit"];
    assert!(offer["offer_id"].is_string(), "{refused}");
    assert_eq!(offer["may_charge_extra"], true, "{refused}");
    assert!(made.qwen.try_recv().is_err());
    args["confirm_unknown_limit"] =
        json!({"offer_id":offer["offer_id"],"confirm_extra_charge":true});
    let replied = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_account(ok(&replied), account);
    let resumed = made.qwen.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, made.session);
    let inbox = crate::agents::open_wait::read_mail(1);
    let prompt = crate::agents::open_wait::first_message(&inbox);
    assert_eq!(
        resumed
            .args
            .iter()
            .filter(|arg| *arg == &format!("--prompt-interactive={prompt}"))
            .count(),
        1,
        "{:?}",
        resumed.args
    );
    let (mut receiver, _) = core.capability(&resumed).await;
    let inbox = receiver.req("mail.inbox", json!({"task_id":task})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{inbox}");
    ok(&receiver
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await);
    let same = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(same["ok"], false, "a yes started twice: {same}");
    assert!(made.qwen.try_recv().is_err());
}

fn qwen_quota_hook(core: &Core, tab: &Value, session: &str, event: &str, mut payload: Value) {
    payload["hook_event_name"] = json!(event);
    payload["session_id"] = json!(session);
    let report = serde_json::from_value(json!({
        "terminal_id": tab["id"], "generation": tab["generation"], "source": "qwen_hook",
        "event": event, "payload_bytes": payload.to_string().len(), "payload": payload,
        "truncated": false,
    }))
    .unwrap();
    let service = core.service();
    assert!(matches!(
        service.pty.adapter_report(&service, &report, None),
        crate::agents::ReportOutcome::Accepted
    ));
}

fn qwen_quota_event(path: &Path, at: i64, event: Value) {
    use std::io::Write as _;

    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    let row = json!({"type": "system", "subtype": "ui_telemetry", "timestamp": timestamp(at),
        "systemPayload": {"uiEvent": event}});
    writeln!(file, "{row}").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qwen_late_402_respects_its_date_and_subscription_success_on_the_bound_account() {
    let day = 24 * 60 * 60 * 1_000;
    for (aged, auth, other_account, refusal_after_good) in [
        (true, None, false, false),
        (false, Some("qwen-subscription"), false, false),
        (false, Some("openai"), false, false),
        (false, Some("qwen-subscription"), true, false),
        (false, Some("qwen-subscription"), false, true),
    ] {
        let mut made = InDefaultFolder::new(AccountClient::QwenCode).await;
        let core = &made.case.core;
        let tab = &made.role["terminal"];
        let own = &made.case.own;
        let start = now() - 33 * day;
        under_lock(core, || {
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE accounts SET created_at=?1 WHERE id=?2",
                        params![start, own.id],
                    )
                    .unwrap(),
                1
            );
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE generations SET started_at=?2,
                   launch=json_set(launch,'$.adapter.binding.session.bound_at',?3)
                 WHERE terminal_id=?1 AND n=1",
                        params![tab["id"].as_str(), start, timestamp(start)],
                    )
                    .unwrap(),
                1
            );
        });
        let mut failure_at = if aged { start + day } else { now() };
        let record = own
            .home
            .join("projects/-fixture/chats")
            .join(format!("{}.jsonl", made.session));
        qwen_quota_hook(
            core,
            tab,
            &made.session,
            "UserPromptSubmit",
            json!({"prompt_id": "cut"}),
        );
        assert_eq!(adapter(core, tab).unwrap()["binding"]["state"], "running");
        let refuse = || {
            qwen_quota_hook(
                core,
                tab,
                &made.session,
                "StopFailure",
                json!({"prompt_id": "cut", "error": "billing_error"}),
            );
            assert_eq!(
                adapter(core, tab).unwrap()["binding"]["state"],
                "waiting_input"
            );
        };
        if !refusal_after_good {
            refuse();
        }

        if let Some(auth) = auth {
            let other = if other_account {
                Some(
                    Account::register(
                        core,
                        &mut made.case.owner,
                        "other-qwen",
                        AccountClient::QwenCode,
                        false,
                    )
                    .await,
                )
            } else {
                None
            };
            let account = other.as_ref().unwrap_or(own);
            let args = json!({"project_id": made.case.project, "client": "qwen_code",
                "role": {"key": "greeter", "title": "greeter"}, "account_id": account.id,
                "cwd": {"kind": "project"}, "control": {"set": "worker"}});
            let reply = made
                .case
                .owner
                .mutation("agent.start", args, Uuid::now_v7())
                .await;
            let second = &ok(&reply)["terminal"];
            let session = made.qwen.recv_timeout(BOUND).unwrap().session;
            let folder = account.home.join("projects/-fixture/chats");
            fs::create_dir_all(&folder).unwrap();
            let log = folder.join(format!("{session}.jsonl"));
            let first = json!({"uuid": Uuid::now_v7(), "sessionId": session, "type": "user",
                "timestamp": timestamp(now()),
                "message": {"role": "user", "parts": [{"text": "Say hello"}]}});
            fs::write(&log, format!("{first}\n")).unwrap();
            qwen_quota_hook(
                core,
                second,
                &session,
                "SessionStart",
                json!({"source": "startup", "transcript_path": log}),
            );
            qwen_quota_hook(
                core,
                second,
                &session,
                "UserPromptSubmit",
                json!({"prompt_id": "good"}),
            );
            let succeeded_at = wait("a good turn after the first prompt", || {
                let at = now();
                (at > failure_at).then_some(at)
            })
            .await;
            qwen_quota_event(
                &log,
                succeeded_at,
                json!({"event.name": "qwen-code.api_response",
                "prompt_id": "good", "status_code": 200, "auth_type": auth}),
            );
            qwen_quota_hook(core, second, &session, "Stop", json!({"prompt_id": "good"}));
            if refusal_after_good {
                failure_at = wait("a refusal after the good turn", || {
                    let at = now();
                    (at > succeeded_at).then_some(at)
                })
                .await;
                refuse();
            }
        }

        qwen_quota_event(
            &record,
            failure_at,
            json!({"event.name": "qwen-code.api_error",
            "prompt_id": "cut", "status_code": 402, "auth_type": "qwen-subscription",
            "error_message": "You've used up your fixture quota"}),
        );
        qwen_quota_hook(
            core,
            tab,
            &made.session,
            "UserPromptSubmit",
            json!({"prompt_id": "next"}),
        );
        let keep =
            !aged && (other_account || auth != Some("qwen-subscription") || refusal_after_good);
        let store = store(core);
        let guard = store.lock().unwrap();
        let row = guard.account(&own.id).unwrap().unwrap();
        assert_eq!(
            row.account.limits.map(|limit| limit.read_at),
            keep.then(|| timestamp(failure_at)),
            "late evidence must keep its refusal time and account"
        );
        let terminal = tab["id"].as_str().unwrap();
        let state = guard.claude_generation(terminal, 1).unwrap().unwrap();
        assert_eq!(
            state.binding.state,
            crate::wire::agents::AdapterState::Running
        );
        assert_eq!(
            state.left_limit().map(|left| left.since),
            keep.then_some(failure_at)
        );
    }
}
