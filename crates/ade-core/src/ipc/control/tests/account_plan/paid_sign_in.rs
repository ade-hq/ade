//! An account of a subscription whose client signs in with a key costs money, and adehq treats it as
//! an account stored as a key (docs/contracts/accounts.md 1.4, control.md 5.1).
use super::{choice::Working, holds::store, *};
use crate::{
    tasks::independence::Pool,
    wire::{
        accounts::{AccountKind, SignInState},
        common::{AuthScheme, Principal, PrincipalKind},
        tasks::{TaskRef, TaskSameMakerPoolItemReason, TaskVendor},
    },
};

mod aged_charge_summary;
mod in_settings;
pub(super) mod other_folders;
mod unpressed;

const HOUR: i64 = 3_600_000;
const SOL: &str = "gpt-6.2-sol";
const CLIENTS: [AccountClient; 2] = [AccountClient::ClaudeCode, AccountClient::Codex];

/// How an account stands: its kind, its overage, and the sign-in its client reported last.
type Stands = (&'static str, &'static str, Option<&'static str>);

/// The sign-in by a plan, and the ones that are paid by use.
fn methods(client: AccountClient) -> (&'static str, &'static [&'static str]) {
    match client {
        AccountClient::Codex => ("chatgpt", &["apiKey", "amazonBedrock"]),
        _ => ("claude.ai", &["api_key", "api_key_helper", "third_party"]),
    }
}

/// adehq's hooks in the account's folder, with the approval that Codex saves when a person trusts
/// them: without it no session is moved there.
pub(super) fn trust_hooks(core: &Core, account: &Account) {
    use crate::homes::{HomeFs, StdFs, codex_hooks};
    // The core compares the paths in its own form, which is not that of `std` on Windows.
    let paths = core.service().platform.paths.clone();
    let files = StdFs::new(paths.clone());
    let data = files.canonicalize(&paths.dirs().data).unwrap();
    let home = files.canonicalize(&account.home).unwrap();
    let hooks = home.join("hooks.json");
    let document = codex_hooks::ade_document(&data);
    fs::write(&hooks, document.to_string()).unwrap();
    let path = account.home.join("config.toml");
    let mut config = fs::read_to_string(&path).unwrap();
    // A string of JSON is one of TOML too.
    let key = json!(format!("{}:session_start:0:0", hooks.display()));
    config += &format!("\n[hooks.state.{key}]\ntrusted_hash = 'sha256:fixture'\n");
    fs::write(path, config).unwrap();
    let approved = codex_hooks::session_start_approved(&files, &home, &data);
    assert_eq!(approved, Some(true), "{}", hooks.display());
}

/// Writes how the account stands. A core that saves a check of its own cannot come between.
fn stands(core: &Core, account: &Account, (kind, overage, method): Stands) {
    let state = match method {
        Some("none") => "signed_out",
        Some(_) => "signed_in",
        None => "unknown",
    };
    let handle = store(core);
    let _held = handle.lock().unwrap();
    let changed = core.db().execute(
        "UPDATE accounts SET kind = ?2, overage = ?3,
             sign_in = json_set(json_remove(sign_in, '$.method'), '$.state', ?4) WHERE id = ?1",
        params![account.id, kind, overage, state],
    );
    assert_eq!(changed.unwrap(), 1);
    if let Some(method) = method {
        let told = "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', ?2) WHERE id = ?1";
        core.db()
            .execute(told, params![account.id, method])
            .unwrap();
    }
}

/// The account as the store has it: its id, kind, overage and reported sign-in.
fn said(core: &Core, account: &Account) -> [Option<String>; 4] {
    let row = "SELECT id, kind, overage, json_extract(sign_in, '$.method')
               FROM accounts WHERE id = ?1";
    (core.db())
        .query_row(row, [&account.id], |row| {
            Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?])
        })
        .unwrap()
}

#[track_caller]
fn assert_said(core: &Core, account: &Account, (kind, overage, method): Stands) {
    let expected = [Some(account.id.as_str()), Some(kind), Some(overage), method];
    let said = said(core, account);
    println!("the account: {said:?}");
    assert_eq!(said.each_ref().map(Option::as_deref), expected);
}

/// The answer of the client to the question who is signed in. `None`: it says nothing.
type Answer = Arc<Mutex<Option<&'static str>>>;

struct Case {
    core: Core,
    owner: Client,
    project: String,
    own: Account,
    other: Account,
    answer: Answer,
    codex: mpsc::Receiver<Launch>,
    /// The process of the agent that asks (`lead`).
    seat: Option<Launch>,
}

impl Case {
    /// Two accounts of the client with room, in a project of their own.
    async fn new(client: AccountClient) -> Self {
        Self::configured(client, "").await
    }

    async fn configured(client: AccountClient, config: &str) -> Self {
        let settings = Some(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut core = Core::start_fixture(FakeContainment::Cgroup, config, settings);
        let answer: Answer = Arc::new(Mutex::new(Some(methods(client).0)));
        if client == AccountClient::ClaudeCode {
            fake_claude(&mut core, answer.clone());
        }
        let codex = codex_that_says(&core, answer.clone());
        let mut owner = core.owner().await;
        let project = core.project("team");
        // A session of Codex goes only between the homes that adehq made.
        let (own, other) = if client == AccountClient::Codex {
            let own = Account::create_codex(&mut owner, "own").await;
            (own, Account::create_codex(&mut owner, "other").await)
        } else {
            let own = Account::register(&core, &mut owner, "own", client, false).await;
            let other = Account::register(&core, &mut owner, "other", client, false).await;
            (own, other)
        };
        for account in [&own, &other] {
            if client == AccountClient::Codex {
                account.catalogue(&[SOL]);
                trust_hooks(&core, account);
            }
            // The check of the registration ends first, or its answer would come over the case's.
            let check = json!({"account_id": account.id});
            ok(&owner.req("account.check_sign_in", check).await);
            account.reading(&core, 20, now() + HOUR);
        }
        plan(&core, &project, &[(&own, None)], &[], false);
        Self {
            core,
            owner,
            project,
            own,
            other,
            answer,
            codex,
            seat: None,
        }
    }

    fn launched(&self) -> Launch {
        match self.own.client {
            AccountClient::Codex => (self.codex.recv_timeout(BOUND)).expect("Codex started"),
            _ => last_launch(&self.core),
        }
    }

    /// The account stands so, no number of it is known, and its client gives this answer from now on.
    async fn without_numbers(&self, row: Stands, answer: Option<&'static str>) {
        *self.answer.lock().unwrap() = answer;
        // A question that is still open had the answer before, and its numbers would come over the
        // case's: a new one waits for its end.
        let (service, id) = (self.core.service(), self.own.id.clone());
        let read = tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).is_ok());
        println!("the open questions are over: {}", read.await.unwrap());
        {
            let handle = store(&self.core);
            let _held = handle.lock().unwrap();
            let forget = "DELETE FROM account_readings WHERE account_id = ?1";
            self.core.db().execute(forget, [&self.own.id]).unwrap();
        }
        // Last, since that question can have told the core who is signed in.
        stands(&self.core, &self.own, row);
    }

    fn nobody_launched(&self) {
        assert_no_launch(&self.core);
        assert!(self.codex.try_recv().is_err());
    }

    /// An agent of the plan with a verified first session on `own`.
    async fn working(&mut self) -> Working {
        if self.own.client == AccountClient::ClaudeCode {
            let (core, owner) = (&self.core, &mut self.owner);
            return Working::start(core, owner, &self.project, None, &self.own).await;
        }
        self.core.service().pty.test_queue_turn_gates();
        let started = start(&mut self.owner, &self.project, "worker").await;
        let started = ok(&started).clone();
        assert_account(&started, &self.own);
        let launch = self.launched();
        write_codex_rollout(&self.own, &launch);
        prove_codex(&self.core, &started["terminal"], &launch, false).await;
        wait("the session that can be resumed", || {
            (adapter(&self.core, &started["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        let session = launch.session.clone();
        codex_notify(&mut self.owner, &started["terminal"], &session).await;
        Working {
            started,
            launch,
            peer: self.core.owner().await,
        }
    }

    /// The second generation runs in the same session. The peer has to stay for as long as the
    /// session is used.
    async fn proves(&self, role: &Working, launch: &Launch) -> Option<Client> {
        let current = json!({"id": role.terminal()["id"], "generation": 2});
        let peer = if self.own.client == AccountClient::Codex {
            prove_codex(&self.core, &current, launch, true).await;
            None
        } else {
            Some(verified_claude(&self.core, &current, launch, true).await)
        };
        wait("the resumed session that can be resumed again", || {
            (adapter(&self.core, &current)?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        peer
    }

    /// Another agent of the project, which can ask for starts.
    async fn lead(&mut self) -> Client {
        let seat = Account::register(
            &self.core,
            &mut self.owner,
            "seat",
            AccountClient::ClaudeCode,
            false,
        )
        .await;
        seat.reading(&self.core, 20, now() + HOUR);
        let own = [(&self.own, None), (&seat, None)];
        plan(&self.core, &self.project, &own, &[], false);
        let (_, process) = (self.core)
            .launch(&mut self.owner, &self.project, &seat.id, "pm", "pm")
            .await;
        let lead = self.core.capability(&process).await.0;
        self.seat = Some(process);
        lead
    }

    /// A new agent on the account that the press names.
    async fn names(&self, by: &mut Client, key: &str, account: &Account) -> Value {
        let mut args = json!({"project_id": self.project, "role": {"key": key, "title": key},
            "client": account.client, "account_id": account.id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}});
        if account.client == AccountClient::Codex {
            args["model"] = json!(SOL);
            args["effort"] = json!("high");
        }
        by.mutation("agent.start", args, Uuid::now_v7()).await
    }

    async fn next(&self) -> Value {
        let mut picker = directory_test_picker(&self.core).await;
        let args = json!({"project_id": self.project, "target": "new_agent",
            "client": self.own.client});
        ok(&picker.req("account.plan.preview", args).await)["next"]["account_id"].clone()
    }
}

/// The account is on a plan of an organisation, for which the service gives no numbers. The stored
/// ones stay only if a session has `told` them by its status line.
pub(super) fn on_a_plan_without_numbers(core: &Core, account: &Account, told: bool) {
    let handle = store(core);
    let mut store = handle.lock().unwrap();
    if told {
        let source = "UPDATE account_readings
                      SET reading = json_remove(json_set(reading, '$.source', 'claude_statusline'), '$.asked_at')
                      WHERE account_id = ?1";
        assert_eq!(core.db().execute(source, [&account.id]).unwrap(), 1);
    }
    let mut row = store.account(&account.id).unwrap().unwrap();
    let why = crate::wire::usage::UsageNoneWhy::ClaudePlanUnsupported;
    (store.save_claude_limit_failure(&mut row, why, now())).unwrap();
    assert_eq!(row.account.limits.is_some(), told);
}

const NO_LIMITS: &str = "no limits";
const UNREAD: &str = "unread ";

/// In the account's folder: this Claude was asked for its limits and gave an answer nobody can read.
const GAVE_UNREAD: &str = "claude-gave-unread-limits";

/// The answer of a client on a plan of an organisation, and the mark that it was given.
const ORGANISATION: &str = "organisation";
const GAVE_AN_ORGANISATION: &str = "claude-named-an-organisation";

/// The client has no new numbers, only those of two hours ago, and does not say who is signed in.
const OLD_NUMBERS: &str = "old numbers";

/// The client names the plan, whose five hours are used up by now.
const USED_UP: &str = "used up";

/// The client does not say who is signed in until the case has another answer.
const HELD: &str = "held";

/// In the account's folder: one byte for each time its client was asked who is signed in.
const ASKED_WHO: &str = "asked-who";

/// In the account's folder: one byte for each time its Claude was asked for the limits.
const ASKED_LIMITS: &str = "asked-limits";

/// In the account's folder: how this one is signed in, whatever the others answer.
const CLAUDE_SIGNED_IN_WITH: &str = "claude-signed-in-with";

/// Counts a question in the folder of the Claude that got it.
fn one_more(ctx: &ProcCtx, questions: &str) {
    if let Some(home) = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR")) {
        let asked = Path::new(home).join(questions);
        let mut all = fs::read(&asked).unwrap_or_default();
        all.push(b'.');
        fs::write(asked, all).unwrap();
    }
}

/// A Claude whose sign-in is `answer`.
fn fake_claude(core: &mut Core, answer: Answer) {
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            let told = *answer.lock().unwrap();
            // A client whose limits nobody can read, and which still says who is signed in.
            let unread = told.is_some_and(|told| told.starts_with(UNREAD));
            let told = told.map(|told| told.trim_start_matches(UNREAD));
            let age = if told == Some(OLD_NUMBERS) {
                2 * HOUR
            } else {
                0
            };
            if words != ["mcp", "serve"] && claude_answers::asked(&args) {
                one_more(&ctx, ASKED_LIMITS);
            }
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap(),
                ["auth", "status"] => {
                    one_more(&ctx, ASKED_WHO);
                    let says = || *answer.lock().unwrap();
                    while says() == Some(HELD)
                        && matches!(ctx.sleep(Duration::from_millis(10)), Ok(None))
                    {
                    }
                    let told = if told == Some(HELD) { says() } else { told };
                    let Some(method) =
                        told.filter(|method| !["silent", OLD_NUMBERS].contains(method))
                    else {
                        ctx.exit(2);
                        return;
                    };
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let of_this = home.and_then(|home| {
                        fs::read_to_string(Path::new(home).join(CLAUDE_SIGNED_IN_WITH)).ok()
                    });
                    let method = of_this.as_deref().unwrap_or(method);
                    let method = match method {
                        ORGANISATION | USED_UP | NO_LIMITS => "claude.ai",
                        NOBODY => "none",
                        method => method,
                    };
                    let mut status = json!({"authMethod": method,
                                            "configDirectory": home.map(PathBuf::from)});
                    add_claude_organization(&mut status, home.map(Path::new));
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    if method == "none" {
                        // So the client says that nobody is signed in.
                        ctx.exit(1);
                    }
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                _ if claude_answers::asked(&args) => match told {
                    Some(NO_LIMITS) => {
                        let _ = claude_answers::request(&ctx);
                    }
                    Some(NOBODY) => claude_answers::nobody(&ctx),
                    Some(ORGANISATION) => {
                        if let Some(request) = claude_answers::request(&ctx) {
                            let (mut plan, _) = claude_answers::Limits::recorded(now()).told();
                            plan["response"]["response"]["subscription_type"] = json!("team");
                            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                            let mark = Path::new(home.unwrap()).join(GAVE_AN_ORGANISATION);
                            fs::write(mark, "").unwrap();
                            claude_answers::reply(&ctx, &request, plan);
                        }
                    }
                    Some(_) if !unread => claude_answers::answer_with(
                        &ctx,
                        claude_answers::Limits {
                            given: now() - age,
                            five_hour: (if told == Some(USED_UP) { 100 } else { 20 }, now() + HOUR),
                            seven_day: None,
                        },
                    ),
                    _ => {
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        fs::write(Path::new(home.unwrap()).join(GAVE_UNREAD), "").unwrap();
                        ctx.write_out(b"unreadable\n").unwrap();
                    }
                },
                _ => {
                    let session = args
                        .windows(2)
                        .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                        .unwrap()[1]
                        .clone();
                    let launch = Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        session,
                        args,
                        input_bytes: Default::default(),
                    };
                    send.send(launch).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }
        }),
    );
}

/// A Codex that says it is signed in with ChatGPT and how much is used, or ends before it says
/// either.
fn codex_that_says(core: &Core, answer: Answer) -> mpsc::Receiver<Launch> {
    fake_codex_with(
        core,
        move |ctx, method| {
            if method == "account/read"
                && let Some(home) = ctx.environment().get(OsStr::new("CODEX_HOME"))
            {
                let asked = Path::new(home).join(ASKED_WHO);
                let mut all = fs::read(&asked).unwrap_or_default();
                all.push(b'.');
                fs::write(asked, all).unwrap();
            }
            let asked = matches!(method, "account/read" | "account/rateLimits/read");
            if asked && answer.lock().unwrap().is_none() {
                ctx.exit(1);
            }
        },
        RebootCodexProcesses::observe(core).on_launch(),
    )
}

fn reasons(response: &Value) -> Value {
    let error = &response["error"];
    assert_eq!(error["code"], "approval_required", "{response}");
    error["details"]["reasons"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migration_53_keeps_the_per_start_payment_question_without_a_limit() {
    for (client, kind) in CLIENTS.into_iter().flat_map(|client| {
        ["api_key", "prepaid"]
            .into_iter()
            .map(move |kind| (client, kind))
    }) {
        let mut case = Case::new(client).await;
        let row = (kind, "none", Some(methods(client).0));
        case.without_numbers(row, None).await;

        // Reopen exactly what a v52 installation had, with the existing account
        // and its payer classification already stored.
        {
            let handle = store(&case.core);
            let _held = handle.lock().unwrap();
            case.core
                .db()
                .execute_batch(
                    "BEGIN;
                     DROP TABLE spending_charges;
                     DROP TABLE spending_holds;
                     DROP TABLE account_spending;
                     ALTER TABLE generations DROP COLUMN session_end_proof;
                     PRAGMA user_version = 52;
                     COMMIT;",
                )
                .unwrap();
        }
        case.core.restart();
        case.codex = codex_that_says(&case.core, case.answer.clone());
        case.owner = case.core.owner().await;
        let db = case.core.db();
        let backups = db
            .prepare("SELECT from_version, to_version FROM backups ORDER BY from_version")
            .unwrap()
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(backups, [(52, 53), (53, 54)]);
        drop(db);
        assert_said(&case.core, &case.own, row);

        let mut lead = case.lead().await;
        let first = case.names(&mut lead, "first-paid", &case.own).await;
        assert_eq!(reasons(&first), json!(["api_account"]));
        case.nobody_launched();
        let mut person = case.core.owner().await;
        let pressed = case.names(&mut person, "person-paid", &case.own).await;
        assert_account(ok(&pressed), &case.own);
        case.launched();
        let again = case.names(&mut lead, "second-paid", &case.own).await;
        assert_eq!(reasons(&again), json!(["api_account"]));
        case.nobody_launched();
        let spending: (i64, i64) = case.core.db().query_row(
            "SELECT (SELECT count(*) FROM account_spending), (SELECT count(*) FROM spending_holds)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(spending, (0, 0));
    }
}

/// Event: a person has put a key into the account's settings, and goes on in the session that lives
/// there. By the plan nobody starts there. The person can name the account, and another agent's
/// press is asked of the person first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_on_an_account_signed_in_with_a_key_goes_on_only_by_the_persons_own_word() {
    for client in CLIENTS {
        let (by_plan, keys) = methods(client);
        let mut rows: Vec<(Stands, bool)> = vec![(("subscription", "none", Some(by_plan)), false)];
        rows.extend(
            keys.iter()
                .map(|&key| (("subscription", "none", Some(key)), true)),
        );
        rows.push((("api_key", "none", Some(by_plan)), true));
        if client == AccountClient::ClaudeCode {
            rows.push((("subscription", "none", Some("oauth_token")), false));
        }
        for (row, paid) in rows {
            let mut case = Case::new(client).await;
            let role = case.working().await;
            stands(&case.core, &case.own, row);
            let shown = role.preview(&case.core, &case.project, "resume").await;
            let named = shown["next"]["account_id"] == json!(case.own.id);
            println!("{client:?}, by the plan: {shown}");
            assert_said(&case.core, &case.own, row);
            assert_eq!(named, !paid, "the plan names it: {shown}");
            let press = json!({"session": "resume"});
            let pressed = role.relaunch(&mut case.owner, 1, press).await;
            println!("a person, by the plan: {pressed}");
            if paid {
                let error = &pressed["error"];
                assert_eq!(error["code"], "no_account", "{pressed}");
                let candidates = error["details"]["candidates"].as_array().unwrap();
                let own: Vec<_> = (candidates.iter())
                    .filter(|one| one["account_id"] == json!(case.own.id))
                    .collect();
                assert!(!own.is_empty(), "{pressed}");
                // «Can spend past its plan» is not true where a key pays by the client's word.
                let key = row.2.is_some_and(|method| keys.contains(&method));
                let word = if key { "billing_unverified" } else { "metered" };
                for one in own {
                    let reasons = one["reasons"].as_array().unwrap();
                    assert!(reasons.contains(&json!(word)), "{pressed}");
                }
                case.nobody_launched();
                assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
            } else {
                assert_account(ok(&pressed), &case.own);
                assert_eq!(case.launched().session, role.launch.session);
            }

            let mut case = Case::new(client).await;
            let mut lead = case.lead().await;
            let role = case.working().await;
            stands(&case.core, &case.own, row);
            let press = json!({"session": "resume", "account_id": case.own.id});
            let asked = role.relaunch(&mut lead, 1, press.clone()).await;
            println!("an agent, the account named: {asked}");
            assert_said(&case.core, &case.own, row);
            let (generation, _proof) = if paid {
                assert_eq!(reasons(&asked), json!(["api_account"]));
                case.nobody_launched();
                (1, None)
            } else {
                assert_account(ok(&asked), &case.own);
                let launch = case.launched();
                (2, case.proves(&role, &launch).await)
            };
            let person = role.relaunch(&mut case.owner, generation, press).await;
            println!("a person, the account named: {person}");
            assert_account(ok(&person), &case.own);
            assert_eq!(case.launched().session, role.launch.session);
        }
    }
}

/// Event: the same key, and the plan has another account with room. A press that names no account
/// takes the session there, for a person and for an agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_on_an_account_signed_in_with_a_key_goes_by_the_plan_to_a_free_one() {
    for client in CLIENTS {
        let (by_plan, keys) = methods(client);
        let rows = (keys.iter().map(|&key| ("subscription", key)))
            .chain(std::iter::once(("api_key", by_plan)));
        for ((kind, method), by_agent) in rows.flat_map(|row| [(row, false), (row, true)]) {
            let mut case = Case::new(client).await;
            let mut presser = if by_agent {
                case.lead().await
            } else {
                case.core.owner().await
            };
            let role = case.working().await;
            let both = [(&case.own, None), (&case.other, None)];
            plan(&case.core, &case.project, &both, &[], false);
            let row = (kind, "none", Some(method));
            stands(&case.core, &case.own, row);
            assert_said(&case.core, &case.own, row);
            println!("{client:?}, by an agent: {by_agent}; the preview is asked");
            if client == AccountClient::ClaudeCode {
                let organization = Uuid::now_v7();
                claude_copy_organizations(&role.launch, &case.other, organization, organization);
            }
            let shown = role.preview(&case.core, &case.project, "resume").await;
            println!("the preview: {shown}");
            let named = shown["next"]["account_id"].clone();

            let args = role.args(1, json!({"session": "resume"}));
            println!("the press is sent");
            if client == AccountClient::Codex {
                // Its accounts share one history: the session starts on the other one at once.
                let answer = presser
                    .mutation("agent.relaunch", args, Uuid::now_v7())
                    .await;
                println!("the answer: {answer}");
                assert_account(ok(&answer), &case.other);
                let launch = case.launched();
                assert_eq!(launch.session, role.launch.session);
                // The session is the same on both, so the folder says who pays.
                let home = launch.env.get(OsStr::new("CODEX_HOME"));
                assert_eq!(home, Some(case.other.home.as_os_str()));
                assert_eq!(named, json!(case.other.id), "{shown}");
                let free = ("subscription", "none", Some(by_plan));
                assert_said(&case.core, &case.other, free);
                continue;
            }
            let pressed = tokio::spawn(async move {
                presser
                    .mutation("agent.relaunch", args, Uuid::now_v7())
                    .await
            });
            // A refusal comes at once, and no client starts then.
            wait("a move or an answer", || {
                let moves = !move_states(&case.core, role.terminal()).is_empty();
                (moves || pressed.is_finished()).then_some(())
            })
            .await;
            if pressed.is_finished() {
                let answer = pressed.await.unwrap();
                println!("the answer before any move: {answer}");
                assert_account(ok(&answer), &case.other);
                panic!("answered before the session was proven there: {answer}");
            }
            let launch = case.launched();
            assert_eq!(launch.session, role.launch.session);
            wait("the move that waits for its session", || {
                (move_states(&case.core, role.terminal()) == ["verifying"]).then_some(())
            })
            .await;
            // The answer comes once the session is proven on the other account.
            assert!(!pressed.is_finished());
            println!("the client runs, the move waits for its session, and the press is open");
            let _proof = case.proves(&role, &launch).await;
            let answer = pressed.await.unwrap();
            println!("the answer: {answer}");
            assert_account(ok(&answer), &case.other);
            assert_eq!(named, json!(case.other.id), "{shown}");
            assert_eq!(move_states(&case.core, role.terminal()), ["done"]);
            let free = ("subscription", "none", Some(by_plan));
            assert_said(&case.core, &case.other, free);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cannot_copy_to_another_organization_with_auto_move_off() {
    use crate::agents::claude::Transcript;

    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    let role = case.working().await;
    let original = case.core.machine.identity_of(role.launch.pid).unwrap();
    claude_copy_organizations(&role.launch, &case.other, Uuid::now_v7(), Uuid::now_v7());
    plan(
        &case.core,
        &case.project,
        &[(&case.other, None)],
        &[],
        false,
    );

    let args = json!({"session": "resume", "by_plan": true, "expect_account_id": case.other.id});
    let answer = role.relaunch(&mut lead, 1, args).await;
    assert_eq!(answer["error"]["code"], "not_ready", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "claude_copy_approval",
        "{answer}"
    );
    assert_eq!(
        answer["error"]["details"]["account_id"], case.other.id,
        "{answer}"
    );
    role.assert_untouched(&case.core, 1);
    assert_eq!(
        case.core.machine.identity_of(role.launch.pid),
        Some(original)
    );
    assert!(
        Transcript::find(&case.other.home, &role.launch.session)
            .unwrap()
            .is_none()
    );
}

/// Every account that can cost money, in both lists of the plan, with a free one behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_names_no_account_that_can_cost_money() {
    for client in CLIENTS {
        let (by_plan, keys) = methods(client);
        let mut rows: Vec<Stands> = vec![("subscription", "none", Some(by_plan))];
        rows.extend(keys.iter().map(|&key| ("subscription", "none", Some(key))));
        rows.extend([
            ("api_key", "none", Some(by_plan)),
            ("prepaid", "none", Some(by_plan)),
            ("subscription", "possible", Some(by_plan)),
            ("subscription", "unknown", Some(by_plan)),
        ]);
        if client == AccountClient::ClaudeCode {
            // It is a plan, but adehq cannot tell whose.
            rows.push(("subscription", "none", Some("oauth_token")));
        }
        for (index, row) in rows.into_iter().enumerate() {
            for overflow in [false, true] {
                let mut case = Case::new(client).await;
                stands(&case.core, &case.own, row);
                let both = [&case.own, &case.other];
                if overflow {
                    let full = Account::register(
                        &case.core,
                        &mut case.owner,
                        "full",
                        AccountClient::ClaudeCode,
                        false,
                    )
                    .await;
                    full.reading(&case.core, 100, now() + HOUR);
                    let first = [(&full, None)];
                    plan(&case.core, &case.project, &first, &both, false);
                } else {
                    let both = both.map(|account| (account, None));
                    plan(&case.core, &case.project, &both, &[], false);
                }
                let expected = if index == 0 { &case.own } else { &case.other };
                let next = case.next().await;
                assert_eq!(next, json!(expected.id), "{client:?} {row:?} {overflow}");
                let started = start(&mut case.owner, &case.project, "new").await;
                assert_account(ok(&started), expected);
                case.launched();
                assert_said(&case.core, &case.own, row);
                let free = ("subscription", "none", Some(by_plan));
                assert_said(&case.core, expected, free);
            }
        }
    }
}

/// Event: no number of the account is known, and its client gives no answer. A plan's own account
/// holds the start until there is one. Where a key pays, an agent's press is asked of the person, and
/// a person's own press goes through: the same for a key that the client reports as for one that the
/// person named. Each case is one row, so that none hides another.
async fn a_start_without_numbers(client: AccountClient, row: Stands) {
    let plan_pays = row == ("subscription", "none", Some(methods(client).0));
    let mut case = Case::new(client).await;
    let mut lead = case.lead().await;
    case.without_numbers(row, None).await;
    let asked = case.names(&mut lead, "asked", &case.own).await;
    println!("{client:?} {row:?}, an agent, the account named: {asked}");
    assert_said(&case.core, &case.own, row);
    if plan_pays {
        assert_no_numbers(&asked);
    } else {
        assert_eq!(reasons(&asked), json!(["api_account"]));
    }
    case.nobody_launched();
    let mut person = case.core.owner().await;
    let started = case.names(&mut person, "person", &case.own).await;
    println!("{client:?} {row:?}, a person, the account named: {started}");
    assert_said(&case.core, &case.own, row);
    if plan_pays {
        assert_no_numbers(&started);
        case.nobody_launched();
    } else {
        assert_account(ok(&started), &case.own);
        case.launched();
    }
    println!("{client:?} {row:?}: the row is over");
}

macro_rules! starts_without_numbers {
    ($($name:ident: $client:ident, $kind:literal, $method:expr;)*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $name() {
            a_start_without_numbers(AccountClient::$client, ($kind, "none", $method)).await;
        }
    )*};
}

starts_without_numbers! {
    a_start_without_numbers_is_asked_where_claude_code_is_stored_with_a_key:
        ClaudeCode, "api_key", Some("claude.ai");
    a_start_without_numbers_is_asked_where_claude_code_reports_a_key:
        ClaudeCode, "subscription", Some("api_key");
    a_start_without_numbers_is_refused_where_codex_goes_by_the_plan:
        Codex, "subscription", Some("chatgpt");
    a_start_without_numbers_is_asked_where_codex_is_stored_with_a_key:
        Codex, "api_key", Some("chatgpt");
    a_start_without_numbers_is_asked_where_codex_reports_a_key:
        Codex, "subscription", Some("apiKey");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_numbers_is_refused_where_claude_code_goes_by_the_plan() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Claude Code is never asked there, so no start waits for its answer.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let by_plan = ("subscription", "none", Some("claude.ai"));
    a_start_without_numbers(AccountClient::ClaudeCode, by_plan).await;
}

/// Event: the client's last word names a key, and the person has set bounds of their own on the
/// account. That word can be an old one, so naming the account answers who pays and lifts no bound:
/// only the limit of the vendor's plan is not asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_by_name_where_a_key_pays_keeps_the_persons_own_bounds() {
    for client in CLIENTS {
        let key = methods(client).1[0];
        let row = ("subscription", "none", Some(key));
        // The ceiling, the project's share in five hours, what is used if it is known, the refusal.
        for (ceiling, share, used, refusal) in [
            (Some(10), None, Some(20), Some("ceiling_reached")),
            (Some(50), None, None, Some("ceiling_unknown")),
            (None, Some(0), Some(20), Some("share_reached")),
            (None, None, Some(100), None),
        ] {
            let case = Case::new(client).await;
            plan(&case.core, &case.project, &[(&case.own, share)], &[], false);
            if let Some(used) = used {
                case.own.reading(&case.core, used, now() + HOUR);
                stands(&case.core, &case.own, row);
            } else {
                case.without_numbers(row, None).await;
            }
            {
                let handle = store(&case.core);
                let _held = handle.lock().unwrap();
                let set = "UPDATE accounts SET limit_ceiling_percent = ?1 WHERE id = ?2";
                let changed = case.core.db().execute(set, params![ceiling, case.own.id]);
                assert_eq!(changed.unwrap(), 1);
            }
            let mut person = case.core.owner().await;
            let started = case.names(&mut person, "person", &case.own).await;
            println!("{client:?}, ceiling {ceiling:?}, share {share:?}, used {used:?}: {started}");
            assert_said(&case.core, &case.own, row);
            let Some(refusal) = refusal else {
                assert_account(ok(&started), &case.own);
                case.launched();
                continue;
            };
            let error = &started["error"];
            assert_eq!(error["code"], "account_unusable", "{started}");
            assert_eq!(error["details"]["reason"], refusal, "{started}");
            // A key brings no numbers, so the window says that the bound has to go.
            let for_good = refusal == "ceiling_unknown";
            assert_eq!(error["details"]["unaskable"] == true, for_good, "{started}");
            case.nobody_launched();
        }
    }
}

/// Event: a person opens the project's accounts, and one is signed in with a token. The plan takes
/// nobody there, since adehq cannot tell whose subscription it is, and its page says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_of_the_plan_shows_that_it_takes_no_account_signed_in_with_a_token() {
    let case = Case::new(AccountClient::ClaudeCode).await;
    let mut window = directory_test_picker(&case.core).await;
    for (method, unavailable) in [
        ("claude.ai", Value::Null),
        ("oauth_token", json!("metered")),
    ] {
        let row = ("subscription", "none", Some(method));
        stands(&case.core, &case.own, row);
        let args = json!({"project_id": case.project});
        let page = window.req("account.plan.get", args).await;
        assert_said(&case.core, &case.own, row);
        let limits = ok(&page)["limits"].as_array().unwrap();
        let own = (limits.iter()).find(|one| one["account_id"] == json!(case.own.id));
        assert_eq!(own.unwrap()["unavailable"], unavailable, "{method}: {page}");
    }
}

#[track_caller]
fn assert_no_numbers(response: &Value) {
    let error = &response["error"];
    assert_eq!(error["code"], "account_unusable", "{response}");
    let reason = &error["details"]["reason"];
    assert_eq!(reason, "vendor_limit_unknown", "{response}");
}

/// What becomes of an agent that ran when the computer restarted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    ComesBack,
    /// The recovery ends at once, and the start is the person's.
    Ends,
}

/// Event: the computer restarts, and nobody presses anything. The core starts the agent only where
/// the plan pays, and does not wait for numbers that a key never brings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_of_the_computer_starts_nobody_where_a_key_pays() {
    let (by_plan, keys) = methods(AccountClient::ClaudeCode);
    let key = keys[0];
    // How the account stands, what its client answers after the restart, and what comes of it.
    for (row, answer, after) in [
        (
            ("subscription", "none", Some(by_plan)),
            Some(by_plan),
            After::ComesBack,
        ),
        // With fresh numbers there is room, so only the question who pays keeps the agent down.
        (("subscription", "none", Some(key)), Some(key), After::Ends),
        (("api_key", "none", Some(by_plan)), None, After::Ends),
        (("subscription", "none", Some(key)), None, After::Ends),
    ] {
        for moves in [false, true] {
            let mut case = Case::new(AccountClient::ClaudeCode).await;
            let role = case.working().await;
            reboot_policy(&mut case.owner, &role.started).await;
            plan(&case.core, &case.project, &[(&case.own, None)], &[], moves);
            if answer.is_some() {
                *case.answer.lock().unwrap() = answer;
                stands(&case.core, &case.own, row);
                let known = "SELECT count(*) FROM account_readings WHERE account_id = ?1";
                let known: i64 = (case.core.db())
                    .query_row(known, [&case.own.id], |row| row.get(0))
                    .unwrap();
                assert_eq!(known, 1, "the numbers of the account are there");
            } else {
                case.without_numbers(row, answer).await;
            }
            let press = role.args(1, json!({"session": "resume"}));
            let Working {
                started,
                launch,
                peer,
            } = role;
            drop(peer);
            case.core.restart();
            println!("{row:?}, the client says {answer:?}, automatic moves {moves}: {after:?}");
            if after == After::ComesBack {
                assert_eq!(case.launched().session, launch.session);
                assert_said(&case.core, &case.own, row);
                case.nobody_launched();
                continue;
            }
            let mut owner = case.core.owner().await;
            let last = tokio::select! {
                biased;
                launch = wait("a start or the end of the recovery", || {
                    case.core.launches.try_recv().ok()
                }) => panic!("the core started {} where a key pays: {row:?}", launch.session),
                last = wait_recovery(&mut owner, &case.project, &started, "failed") => last,
            };
            assert_eq!(last["reason"], "billing_route", "{last}");
            assert_said(&case.core, &case.own, row);
            let args = json!({"project_id": case.project});
            let approvals = owner.req("control.approval.list", args).await;
            assert_eq!(ok(&approvals)["approvals"], json!([]), "{approvals}");
            case.nobody_launched();
            if row != ("subscription", "none", Some(key)) {
                continue;
            }
            // The person signs in with the plan again: the ended recovery stays ended, and the
            // agent comes back by the person's own press.
            let again = ("subscription", "none", Some(by_plan));
            *case.answer.lock().unwrap() = Some(by_plan);
            stands(&case.core, &case.own, again);
            case.own.reading(&case.core, 20, now() + HOUR);
            tokio::time::sleep(Duration::from_millis(2500)).await;
            case.nobody_launched();
            let pressed = owner
                .mutation("agent.relaunch", press, Uuid::now_v7())
                .await;
            println!("a person, by the plan again: {pressed}");
            assert_account(ok(&pressed), &case.own);
            assert_eq!(case.launched().session, launch.session);
            assert_said(&case.core, &case.own, again);
        }
    }
}

/// Nobody is signed in: the refusal is about the sign-in, and no question about money is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_in_which_nobody_is_signed_in_asks_no_question_about_money() {
    for client in CLIENTS {
        let mut case = Case::new(client).await;
        let mut lead = case.lead().await;
        for method in [Some("none"), None] {
            stands(&case.core, &case.own, ("subscription", "none", method));
            let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
                       WHERE id = ?1";
            assert_eq!(case.core.db().execute(out, [&case.own.id]).unwrap(), 1);
            let asked = case.names(&mut lead, "asked", &case.own).await;
            assert_eq!(asked["error"]["code"], "account_unusable", "{asked}");
            assert_eq!(asked["error"]["details"]["reason"], "signed_out", "{asked}");
        }
        case.nobody_launched();
    }
}

/// Qwen Code, Antigravity and OpenCode have no report of who pays: their accounts keep the kind that
/// the person gave them, and nobody is asked because of a missing report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_without_such_a_report_keeps_the_kind_that_the_person_gave() {
    let case = Case::new(AccountClient::ClaudeCode).await;
    let row = {
        let handle = store(&case.core);
        let store = handle.lock().unwrap();
        store.account(&case.own.id).unwrap().unwrap()
    };
    let asks = |row: &crate::store::AccountRecord| {
        let handle = store(&case.core);
        let store = handle.lock().unwrap();
        crate::control::consent::launch_reasons(&store, &case.project, row).unwrap()
    };
    for (client, asked) in [
        (AccountClient::QwenCode, false),
        (AccountClient::Antigravity, false),
        // The plan may not choose OpenCode, which asks as it did.
        (AccountClient::OpenCode2, true),
    ] {
        let mut row = row.clone();
        row.account.client = client;
        for state in [SignInState::Unknown, SignInState::Configured] {
            row.account.sign_in.state = state;
            row.account.sign_in.method = None;
            row.account.kind = AccountKind::Subscription;
            assert!(!row.account.is_metered(), "{client:?} {state:?}");
            assert_eq!(!asks(&row).is_empty(), asked, "{client:?} {state:?}");
            row.account.kind = AccountKind::ApiKey;
            assert!(row.account.is_metered(), "{client:?} {state:?}");
            assert!(!asks(&row).is_empty(), "{client:?} {state:?}");
        }
    }
}

/// Event: the person allowed the project to spend past the account's plan, and signs in with a key
/// afterwards. The consent was for the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_to_overage_is_not_one_to_a_key() {
    for client in CLIENTS {
        let (by_plan, keys) = methods(client);
        let mut case = Case::new(client).await;
        stands(
            &case.core,
            &case.own,
            ("subscription", "possible", Some(by_plan)),
        );
        let args = json!({"project_id": case.project, "account_id": case.own.id, "allowed": true});
        let given = case.owner.req("control.overage.set", args.clone()).await;
        assert_eq!(ok(&given)["consents"][0]["in_force"], true, "{given}");
        for key in keys {
            let row = ("subscription", "possible", Some(*key));
            stands(&case.core, &case.own, row);
            let list = json!({"project_id": case.project});
            let listed = case.owner.req("control.overage.list", list).await;
            assert_eq!(ok(&listed)["consents"][0]["in_force"], false, "{listed}");
            let refused = case.owner.req("control.overage.set", args.clone()).await;
            let reason = &refused["error"]["details"]["reason"];
            assert_eq!(reason, "not_a_subscription", "{refused}");
            assert_said(&case.core, &case.own, row);
        }
        let mut lead = case.lead().await;
        let asked = case.names(&mut lead, "asked", &case.own).await;
        assert_eq!(reasons(&asked), json!(["api_account"]));
        case.nobody_launched();
    }
}

/// Event: a lead looks for a reviewer of another maker. An account that costs money is taken only
/// with the person's word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pool_of_reviewers_takes_no_paid_account_without_the_persons_word() {
    for client in CLIENTS {
        let (by_plan, keys) = methods(client);
        let mut case = Case::new(client).await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        let task = json!({"project_id": case.project, "kind": "research", "title": "Count"});
        let created = (case.owner)
            .mutation("task.create", task, Uuid::now_v7())
            .await;
        let task_id = ok(&created)["task"]["id"].as_str().unwrap().to_owned();
        let service = case.core.service();
        let task = {
            let handle = service.store_handle().unwrap();
            let store = handle.lock().unwrap();
            let reference = TaskRef::Id {
                task_id: task_id.as_str().into(),
            };
            store.task(&reference).unwrap().unwrap()
        };
        let principal = Principal {
            kind: PrincipalKind::Role,
            via: AuthScheme::RoleCapability,
            role_id: None,
            project_id: Some(case.project.clone()),
            generation: None,
            device_id: None,
            set: None,
            session: None,
        };
        let author = match client {
            AccountClient::Codex => TaskVendor::Anthropic,
            _ => TaskVendor::Openai,
        };
        for method in std::iter::once(&by_plan).chain(keys) {
            let row = ("subscription", "none", Some(*method));
            stands(&case.core, &case.own, row);
            let Ok(pool) = Pool::read(&service, &principal, &task, &[author]) else {
                panic!("the pool was not read");
            };
            let left_out = |account: &Account| {
                pool.excluded().iter().any(|item| {
                    item.account_id == account.id
                        && item.reason == TaskSameMakerPoolItemReason::NeedsApproval
                })
            };
            assert_said(&case.core, &case.own, row);
            let excluded = pool.excluded();
            assert_eq!(left_out(&case.own), *method != by_plan, "{excluded:?}");
            assert!(!left_out(&case.other), "{excluded:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_key_report_cannot_be_overridden_by_full_limit_consent() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
    *case.answer.lock().unwrap() = Some("api_key");
    let check = json!({"account_id":case.own.id});
    let observed = case.owner.req("account.check_sign_in", check).await;
    assert_eq!(ok(&observed)["account"]["sign_in"]["method"], "api_key");
    // The row still says subscription. The live report is independently kept in memory.
    let plan = ("subscription", "none", Some("claude.ai"));
    stands(&case.core, &case.own, plan);
    assert_said(&case.core, &case.own, plan);
    let read = now();
    case.own.reading_at(&case.core, 100, read + HOUR, read);
    let refused = case
        .owner
        .mutation(
            "agent.start",
            json!({
                "project_id":case.project, "role":{"key":"worker","title":"Worker"},
                "client":"claude_code", "account_id":case.own.id,
                "cwd":{"kind":"project"}, "control":{"set":"worker"},
                "confirm_full_limit":{"read_at":timestamp(read),"confirm_extra_charge":true}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "billing_unverified",
        "a client-reported key cannot use full-limit consent: {refused}"
    );
    assert!(
        refused["error"]["details"]["confirm_full_limit"].is_null(),
        "{refused}"
    );
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_codex_offer_does_not_authorize_a_key_that_signed_in_afterward() {
    let mut case = Case::new(AccountClient::Codex).await;
    let read = now();
    case.own.reading_at(&case.core, 100, read + HOUR, read);
    let mut press = json!({
        "project_id":case.project,
        "role":{"key":"worker","title":"Worker"},
        "client":"codex",
        "account_id":case.own.id,
        "model":SOL,
        "cwd":{"kind":"project"},
        "control":{"set":"worker"}
    });
    let offered = case
        .owner
        .mutation("agent.start", press.clone(), Uuid::now_v7())
        .await;
    let offer = &offered["error"]["details"]["confirm_full_limit"];
    assert_eq!(offer["read_at"], timestamp(read), "{offered}");
    case.nobody_launched();

    fs::write(case.own.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
    let observed = case
        .owner
        .req("account.check_sign_in", json!({"account_id":case.own.id}))
        .await;
    assert_eq!(ok(&observed)["account"]["sign_in"]["method"], "apiKey");
    for confirm_extra_charge in [false, true] {
        press["confirm_full_limit"] = json!({
            "read_at":offer["read_at"], "confirm_extra_charge":confirm_extra_charge
        });
        let refused = case
            .owner
            .mutation("agent.start", press.clone(), Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(
            details["reason"], "billing_unverified",
            "a full-limit yes cannot authorize a key: {refused}"
        );
        assert!(details["confirm_full_limit"].is_null(), "{refused}");
        case.nobody_launched();
    }
}

fn codex_limit_press(case: &Case) -> Value {
    json!({
        "project_id":case.project,"role":{"key":"worker","title":"Worker"},
        "client":"codex","account_id":case.own.id,"model":SOL,
        "cwd":{"kind":"project"},"control":{"set":"worker"},
    })
}

fn stale_full_codex(case: &Case) -> i64 {
    stands(
        &case.core,
        &case.own,
        ("subscription", "none", Some("chatgpt")),
    );
    let read = now() - 360_000;
    case.own.reading_at(&case.core, 100, read + HOUR, read);
    assert_eq!(
        case.core
            .db()
            .execute(
                r#"UPDATE account_readings SET reading = json_set(reading, '$.codex_credits',
            json('{"balance":0,"unlimited":false}')) WHERE account_id = ?1"#,
                [&case.own.id],
            )
            .unwrap(),
        1
    );
    read
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_full_codex_reading_is_checked_on_offer_and_on_confirmation() {
    for confirming in [false, true] {
        let mut case = Case::new(AccountClient::Codex).await;
        let old = stale_full_codex(&case);
        fs::write(case.own.home.join(CODEX_LIMIT_ANSWER), json!({
            "rateLimits": {
                "limitId":"codex",
                "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":(old+HOUR)/1000},
                "credits":{"balance":"42","unlimited":false},
            }
        }).to_string()).unwrap();
        let mut press = codex_limit_press(&case);
        if confirming {
            press["confirm_full_limit"] = json!({"read_at":timestamp(old)});
        }
        let refused = case
            .owner
            .mutation("agent.start", press.clone(), Uuid::now_v7())
            .await;
        let offer = &refused["error"]["details"]["confirm_full_limit"];
        let reported = offer["read_at"].as_str().unwrap_or_default();
        assert!(
            crate::wire::accounts::parse_limit_timestamp(reported).is_some_and(|at| at > old),
            "a stale full reading needs a live offer on this press: {refused}"
        );
        assert_eq!(offer["fresh"], true, "{refused}");
        assert_eq!(
            offer["may_charge_extra"], true,
            "the new credits must be named: {refused}"
        );
        case.nobody_launched();

        press["confirm_full_limit"] = json!({"read_at":reported,"confirm_extra_charge":true});
        let started = case
            .owner
            .mutation("agent.start", press, Uuid::now_v7())
            .await;
        assert_account(ok(&started), &case.own);
        assert_eq!(
            case.launched().env.get(OsStr::new("CODEX_HOME")),
            Some(case.own.home.as_os_str())
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_probe_without_an_answer_reoffers_the_saved_full_reading() {
    let mut case = Case::new(AccountClient::Codex).await;
    let old = stale_full_codex(&case);
    fs::write(case.own.home.join(TELLS_NO_LIMITS), "").unwrap();
    let args = codex_limit_press(&case);
    let refused = case
        .owner
        .mutation("agent.start", args, Uuid::now_v7())
        .await;
    let offer = &refused["error"]["details"]["confirm_full_limit"];
    assert_eq!(
        offer,
        &json!({"read_at":timestamp(old)}),
        "the unanswered question must leave the saved offer: {refused}"
    );
    case.nobody_launched();
}
