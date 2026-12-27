//! Accounts that have given no number of their limits yet, in a project on all accounts
//! (accounts.md 3.4).
use super::{
    all_accounts::{person_choice, shown, works_on_all},
    choice::Working,
    *,
};
use crate::{store::account_plan::AccountPlanAccounts, wire::usage::UsageNoneWhy};

const HOUR: i64 = 60 * 60 * 1000;

/// What Claude Code says when it is asked for the limits.
#[derive(Clone, Copy)]
enum Says {
    NoNumbers,
    Used(u64),
    /// Numbers without the time at which the service gave them.
    Undated(u64),
}

/// In the account's folder: the used percentage that Claude Code names there, whatever it says of
/// the others.
const USED_HERE: &str = "used-here";

/// In the account's folder: one byte for each question about the limits.
const QUESTIONS: &str = "questions";

struct Case {
    core: Core,
    owner: Client,
    project: String,
    says: Arc<Mutex<Says>>,
}

impl Case {
    /// The core asks at every look. `None` on Windows, where it never asks Claude Code without a
    /// session and so has a rule of its own (accounts.md 4.4).
    async fn new() -> Option<Self> {
        Self::with("reading_min_interval_ms = 1\n").await
    }

    async fn with(config: &str) -> Option<Self> {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            return None;
        }
        let mut core = Core::start_with_config(FakeContainment::Cgroup, config);
        let says = Arc::new(Mutex::new(Says::NoNumbers));
        core.launches = claude_that(&core, says.clone());
        let owner = core.owner().await;
        let project = core.project("team");
        Some(Self {
            core,
            owner,
            project,
            says,
        })
    }

    /// A subscription without extra charges by the person's word, after its first check.
    async fn account(&mut self, name: &str) -> Account {
        let claude = AccountClient::ClaudeCode;
        let account = Account::register(&self.core, &mut self.owner, name, claude, false).await;
        self.checked(&account).await;
        account
    }

    /// The same of Codex, whose program says who is signed in and nothing of the limits.
    async fn codex(&mut self, name: &str) -> Account {
        let account = Account::create_codex(&mut self.owner, name).await;
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
        account.catalogue(&["gpt-6.2-sol"]);
        // The check of its registration can have had numbers before the line above.
        self.checked(&account).await;
        let forget = "DELETE FROM account_readings WHERE account_id = ?1";
        let store = self.core.service().store_handle().unwrap();
        let _held = store.lock().unwrap();
        self.core.db().execute(forget, [&account.id]).unwrap();
        account
    }

    async fn checked(&mut self, account: &Account) {
        let check = json!({"account_id": account.id});
        ok(&self.owner.req("account.check_sign_in", check).await);
    }

    fn numbered(&self, account: &Account) -> bool {
        let store = self.core.service().store_handle().unwrap();
        let store = store.lock().unwrap();
        store.has_given_numbers(&account.id).unwrap()
    }

    /// The client names this way of signing in from here on, and the account is stored with it.
    fn signed_in_with(&self, account: &Account, method: Option<&str>) {
        fs::write(account.home.join("auth-method"), method.unwrap_or("untold")).unwrap();
        let store = self.core.service().store_handle().unwrap();
        let _held = store.lock().unwrap();
        let told = "UPDATE accounts SET sign_in = json_patch(sign_in,
                    json_object('state', 'signed_in', 'method', ?2)) WHERE id = ?1";
        let changed = (self.core.db()).execute(told, params![account.id, method]);
        assert_eq!(changed.unwrap(), 1);
    }

    /// The client gives this number of the account from here on.
    fn used(&self, account: &Account, percent: u8) {
        fs::write(account.home.join(USED_HERE), percent.to_string()).unwrap();
    }

    /// How often Claude Code has been asked for the limits in the account's folder.
    fn questions(&self, account: &Account) -> u64 {
        fs::metadata(account.home.join(QUESTIONS)).map_or(0, |file| file.len())
    }

    /// An agent on the account that may start others.
    async fn pm(&mut self, account: &Account) -> Client {
        let (_, process) = (self.core)
            .launch(&mut self.owner, &self.project, &account.id, "pm", "pm")
            .await;
        self.core.capability(&process).await.0
    }

    #[track_caller]
    fn nobody_started(&self, response: &Value, reason: &str) {
        let error = &response["error"];
        assert_eq!(error["code"], "account_unusable", "{response}");
        assert_eq!(error["details"]["reason"], reason, "{response}");
        assert_no_launch(&self.core);
    }

    #[track_caller]
    fn started_on(&self, response: &Value, account: &Account) -> Value {
        let started = ok(response).clone();
        assert_account(&started, account);
        assert_home(&last_launch(&self.core), account);
        started
    }
}

fn claude_that(core: &Core, says: Arc<Mutex<Says>>) -> mpsc::Receiver<Launch> {
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let home = PathBuf::from(home.unwrap());
                    let method = fs::read_to_string(home.join("auth-method"));
                    if method.as_deref().is_ok_and(|method| method == "silent") {
                        ctx.exit(2);
                        return;
                    }
                    let status = match method.as_deref().unwrap_or("claude.ai") {
                        "untold" => json!({"configDirectory": home}),
                        method => json!({"authMethod": method, "configDirectory": home}),
                    };
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                _ if claude_answers::asked(&args) => {
                    let limits = |used| claude_answers::Limits {
                        given: now(),
                        five_hour: (used, now() + HOUR),
                        seven_day: None,
                    };
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let home = Path::new(home.unwrap());
                    let mut questions = fs::read(home.join(QUESTIONS)).unwrap_or_default();
                    questions.push(b'.');
                    fs::write(home.join(QUESTIONS), questions).unwrap();
                    let here = fs::read_to_string(home.join(USED_HERE));
                    let here = here.ok().map(|used| Says::Used(used.parse().unwrap()));
                    let says = here.unwrap_or(*says.lock().unwrap());
                    match says {
                        Says::NoNumbers => claude_answers::without_numbers(&ctx),
                        Says::Used(used) => claude_answers::answer_with(&ctx, limits(used)),
                        Says::Undated(used) => {
                            if let Some(request) = claude_answers::request(&ctx) {
                                claude_answers::reply(&ctx, &request, limits(used).told().0);
                            }
                        }
                    }
                }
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
                        input_bytes: Arc::default(),
                    };
                    send.send(launch).unwrap();
                    while let Ok(event) = ctx.next_event(true, BOUND) {
                        if matches!(event, Event::Eof | Event::Signal(_)) {
                            break;
                        }
                    }
                }
            }
        }),
    );
    launches
}

/// A new agent on the account that the press names.
async fn names(caller: &mut Client, project: &str, key: &str, account: &Account) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":key,"title":key},
        "client":account.client, "account_id":account.id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}});
    if account.client == AccountClient::Codex {
        args["model"] = json!("gpt-6.2-sol");
        args["effort"] = json!("high");
    }
    caller.mutation("agent.start", args, Uuid::now_v7()).await
}

/// The same without an account.
async fn unnamed(caller: &mut Client, project: &str, key: &str) -> Value {
    let args = json!({"project_id":project, "role":{"key":key,"title":key},
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    caller.mutation("agent.start", args, Uuid::now_v7()).await
}

const UNKNOWN: &str = "vendor_limit_unknown";

/// The client names no reset here.
async fn comes_to_its_limit(core: &Core, role: &mut Working) {
    let terminal = role.terminal().clone();
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":role.launch.session});
    hook(&mut role.peer, &terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
}

/// The person stops the agent.
async fn ends(case: &mut Case, role: &Working) {
    let stopped = (case.owner)
        .mutation("agent.stop", stop(&role.started), Uuid::now_v7())
        .await;
    ok(&stopped);
    wait("the agent to end", || {
        terminal_generation(&case.core, role.terminal(), 1)
            .is_none()
            .then_some(())
    })
    .await;
}

/// Event: a person connects a subscription to which the vendor's service gives no numbers yet, says
/// that it has no extra charges, and names it for their first agent. That agent names it for another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_account_that_never_gave_a_number_starts_for_a_person_and_an_agent() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (first, other) = (case.account("first").await, case.account("other").await);
    assert!(!case.numbered(&first) && !case.numbered(&other));

    // A project with a list of its own keeps its strict check.
    plan(&case.core, &case.project, &[(&first, None)], &[], true);
    let refused = names(&mut case.owner, &case.project, "listed", &first).await;
    case.nobody_started(&refused, UNKNOWN);

    works_on_all(&case.core, &case.project);
    let started = names(&mut case.owner, &case.project, "by-person", &first).await;
    case.started_on(&started, &first);
    let mut pm = case.pm(&first).await;
    let started = names(&mut pm, &case.project, "by-agent", &other).await;
    case.started_on(&started, &other);

    // A maximum that the person has set cannot be checked, and holds.
    let ceiling = json!({"account_id":other.id, "limit_ceiling_percent":80});
    ok(&case.owner.req("account.update", ceiling).await);
    let refused = names(&mut case.owner, &case.project, "ceiling", &other).await;
    case.nobody_started(&refused, "ceiling_unknown");
}

/// Event: a person names an account whose last question about its limits was two minutes ago and
/// brought no number. The client is asked again before the agent starts, and only once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_is_asked_once_between_the_press_and_the_start() {
    // The time between two questions is the one of the product.
    let Some(mut case) = Case::with("").await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    {
        let store = case.core.service().store_handle().unwrap();
        let _held = store.lock().unwrap();
        let earlier = "UPDATE account_readings SET read_at = read_at - 120000
                       WHERE account_id = ?1";
        assert_eq!(case.core.db().execute(earlier, [&only.id]).unwrap(), 1);
    }
    let before = case.questions(&only);
    assert!(before > 0, "the check of the account asked nothing");
    let started = names(&mut case.owner, &case.project, "worker", &only).await;
    case.started_on(&started, &only);
    assert_eq!(case.questions(&only) - before, 1);
    assert!(!case.numbered(&only));
}

/// Event: a person names an account whose client does not say who pays, and it has given no number.
/// Nobody starts there, though the same account starts once its client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_starts_nobody_by_name_without_a_number_where_no_payer_is_known() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (good, named) = (case.account("good").await, case.account("named").await);
    works_on_all(&case.core, &case.project);
    case.signed_in_with(&named, None);
    let refused = names(&mut case.owner, &case.project, "untold", &named).await;
    println!("no payer known: {refused}");
    case.nobody_started(&refused, UNKNOWN);
    let started = names(&mut case.owner, &case.project, "beside", &good).await;
    case.started_on(&started, &good);

    case.signed_in_with(&named, Some("claude.ai"));
    let started = names(&mut case.owner, &case.project, "told", &named).await;
    println!("the plan named: {started}");
    case.started_on(&started, &named);
    assert!(!case.numbered(&named));
}

/// Event: the account gave numbers some time ago, and the service refuses them now. They say
/// nothing of today, and the account is not a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_with_an_old_number_is_refused_as_before() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    only.reading_at(&case.core, 20, now() + HOUR, now() - 10 * 60_000);
    let refused = names(&mut case.owner, &case.project, "named", &only).await;
    case.nobody_started(&refused, UNKNOWN);
    let refused = unnamed(&mut case.owner, &case.project, "worker").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert_no_launch(&case.core);
}

/// Event: Claude Code is found too old for the question, or answered it with a call of a model. The
/// core drops the numbers it had, and the account must not look like one that never gave any.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn numbers_that_a_later_failure_takes_away_were_given_all_the_same() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    for why in [
        UsageNoneWhy::ClaudeVersionUnsupported,
        UsageNoneWhy::ProbeBlocked,
    ] {
        *case.says.lock().unwrap() = Says::Used(20);
        case.checked(&only).await;
        *case.says.lock().unwrap() = Says::NoNumbers;
        {
            let store = case.core.service().store_handle().unwrap();
            let mut db = store.lock().unwrap();
            let mut row = db.account(&only.id).unwrap().unwrap();
            assert!(row.account.limits.is_some(), "the client gave numbers");
            db.save_claude_limit_failure(&mut row, why, now()).unwrap();
            // A day later the samples of the forecast are gone too.
            let forget = "UPDATE account_readings SET reading = json_remove(reading, '$.history')
                          WHERE account_id = ?1";
            assert_eq!(case.core.db().execute(forget, [&only.id]).unwrap(), 1);
            let row = db.account(&only.id).unwrap().unwrap();
            let left = row.account.limits.map(|reading| reading.windows.len());
            assert_eq!(left.unwrap_or_default(), 0, "{why:?} left numbers");
        }
        assert!(case.numbered(&only), "{why:?}");
        let refused = names(&mut case.owner, &case.project, "named", &only).await;
        case.nobody_started(&refused, UNKNOWN);
    }
}

/// Event: an agent on the account comes to its limit before any number of it was read. While that
/// limit stands nobody else starts there, also after the agent has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_on_which_an_agent_stands_at_its_limit_is_refused() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    let mut role = {
        let named = Some(&only);
        Working::start(&case.core, &mut case.owner, &case.project, named, &only).await
    };
    comes_to_its_limit(&case.core, &mut role).await;
    assert!(!case.numbered(&only));
    let refused = names(&mut case.owner, &case.project, "beside", &only).await;
    case.nobody_started(&refused, UNKNOWN);

    ends(&mut case, &role).await;
    let refused = names(&mut case.owner, &case.project, "after", &only).await;
    case.nobody_started(&refused, UNKNOWN);
}

/// Event: the subscription has a window of a month, as OpenCode Go has one. An agent used it up and
/// ended eight days ago. The limit stands until the reset that was told, and no longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_month_is_used_up_is_refused_until_the_reset_that_was_told() {
    const DAY: i64 = 24 * HOUR;
    let Some(mut case) = Case::new().await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    let mut role = {
        let named = Some(&only);
        Working::start(&case.core, &mut case.owner, &case.project, named, &only).await
    };
    comes_to_its_limit(&case.core, &mut role).await;
    ends(&mut case, &role).await;
    let ended_with = |reset: i64| {
        let store = case.core.service().store_handle().unwrap();
        let _held = store.lock().unwrap();
        let (db, terminal) = (case.core.db(), role.terminal()["id"].as_str());
        let ended = "UPDATE generations SET ended_at = ?2 WHERE terminal_id = ?1 AND n = 1";
        let ended = db.execute(ended, params![terminal, now() - 8 * DAY]);
        assert_eq!(ended.unwrap(), 1);
        let marked = "UPDATE recovery_marks SET resets_at = ?2
                      WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1";
        assert_eq!(db.execute(marked, params![terminal, reset]).unwrap(), 1);
    };

    ended_with(now() + 22 * DAY);
    let refused = names(&mut case.owner, &case.project, "before-the-reset", &only).await;
    println!("the reset lies ahead: {refused}");
    case.nobody_started(&refused, UNKNOWN);

    ended_with(now() - HOUR);
    let started = names(&mut case.owner, &case.project, "after-the-reset", &only).await;
    println!("the reset has passed: {started}");
    case.started_on(&started, &only);
    assert!(!case.numbered(&only));
}

/// Event: the client gives numbers and not their time. They cannot be stored, but they say that the
/// window is full.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_client_calls_the_window_full_is_refused() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let only = case.account("only").await;
    works_on_all(&case.core, &case.project);
    *case.says.lock().unwrap() = Says::Undated(100);
    let refused = names(&mut case.owner, &case.project, "named", &only).await;
    let error = &refused["error"];
    assert_eq!(error["code"], "account_unusable", "{refused}");
    assert_no_launch(&case.core);
    assert!(!case.numbered(&only));
}

/// Event: the subscription is signed in with a token of `claude setup-token`. adehq cannot tell whose
/// subscription it is, so only a person who names it starts there. Where a key pays, or nobody said
/// who does, not having a number starts nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_subscription_starts_without_a_number_and_a_token_only_by_its_name() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (seat, only) = (case.account("seat").await, case.account("only").await);
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&seat).await;
    // The account of the agent itself has no room, so nothing but the other one is left.
    seat.reading(&case.core, 100, now() + HOUR);

    for method in [Some("oauth_token"), Some("api_key"), None] {
        case.signed_in_with(&only, method);
        let next = shown(&case.core, &case.project).await;
        assert!(next["next"].is_null(), "{method:?}: {next}");
        for caller in [&mut case.owner, &mut pm] {
            let refused = unnamed(caller, &case.project, "worker").await;
            println!("{method:?}, without a name: {refused}");
            assert_eq!(refused["error"]["code"], "no_account", "{refused}");
        }
        let refused = names(&mut pm, &case.project, "by-agent", &only).await;
        println!("{method:?}, an agent names it: {refused}");
        assert_eq!(refused["ok"], false, "{method:?}: {refused}");
        assert_no_launch(&case.core);
    }

    case.signed_in_with(&only, Some("oauth_token"));
    let refused = unnamed(&mut case.owner, &case.project, "worker").await;
    let details = &refused["error"]["details"];
    assert_eq!(details["by_hand"], json!(only.id), "{refused}");
    let started = names(&mut case.owner, &case.project, "by-person", &only).await;
    let started = case.started_on(&started, &only);
    assert_eq!(person_choice(&case.core, &started), Some(only.id.clone()));

    case.signed_in_with(&only, Some("api_key"));
    let refused = unnamed(&mut case.owner, &case.project, "worker").await;
    let details = &refused["error"]["details"];
    assert!(details["by_hand"].is_null(), "a key is named: {refused}");
    assert_no_launch(&case.core);
}

/// Event: a new person has Claude and Codex, the vendors gave no numbers of either yet, and the
/// person presses Start. The agent goes where the form said, and the person can name the other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_without_a_name_goes_to_the_account_that_the_preview_named() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let launches = fake_codex(&case.core);
    let claude = case.account("claude").await;
    let codex = case.codex("codex").await;
    works_on_all(&case.core, &case.project);
    assert!(!case.numbered(&claude) && !case.numbered(&codex));

    let next = shown(&case.core, &case.project).await;
    assert_eq!(next["next"]["account_id"], claude.id, "{next}");
    let started = unnamed(&mut case.owner, &case.project, "worker").await;
    let started = case.started_on(&started, &claude);
    assert_eq!(person_choice(&case.core, &started), None);
    assert!(launches.try_recv().is_err());

    let started = names(&mut case.owner, &case.project, "named", &codex).await;
    assert_account(ok(&started), &codex);
    launches.recv_timeout(BOUND).expect("Codex started");
    assert_no_launch(&case.core);
}

/// Event: one subscription has shown room and an older one has given no number yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_with_known_room_comes_before_one_without_a_number() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (silent, roomy) = (case.account("silent").await, case.account("roomy").await);
    works_on_all(&case.core, &case.project);
    let next = shown(&case.core, &case.project).await;
    assert_eq!(next["next"]["account_id"], silent.id, "{next}");

    roomy.reading(&case.core, 20, now() + HOUR);
    let next = shown(&case.core, &case.project).await;
    assert_eq!(next["next"]["account_id"], roomy.id, "{next}");
    let started = unnamed(&mut case.owner, &case.project, "worker").await;
    case.started_on(&started, &roomy);
}

/// Event: an agent starts another without naming an account. It may take the account that it works
/// on itself, and no other one without a known room. The person's press takes that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_a_name_starts_only_on_its_own_account_without_a_number() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (other, own) = (case.account("other").await, case.account("own").await);
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&own).await;
    let started = unnamed(&mut pm, &case.project, "worker").await;
    case.started_on(&started, &own);

    own.reading(&case.core, 100, now() + HOUR);
    let refused = unnamed(&mut pm, &case.project, "second").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert!(
        refused["error"]["details"]["by_hand"].is_null(),
        "{refused}"
    );
    assert_no_launch(&case.core);
    let started = unnamed(&mut case.owner, &case.project, "second").await;
    case.started_on(&started, &other);
}

/// Event: the same agent starts others while its client says nothing of who is signed in, and then
/// names a key. Nobody starts there until the client names the plan again, which it does without a
/// number as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_on_its_account_without_a_number_only_while_the_client_names_the_plan() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let own = case.account("own").await;
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&own).await;
    let names_now = |method: &str| fs::write(own.home.join("auth-method"), method).unwrap();

    for (method, code, after) in [
        ("silent", "conflict", "after-silence"),
        ("api_key", "no_account", "after-a-key"),
    ] {
        names_now(method);
        let refused = unnamed(&mut pm, &case.project, "worker").await;
        println!("{method}: {refused}");
        let error = &refused["error"];
        assert_eq!(error["code"], code, "{method}: {refused}");
        if method == "silent" {
            let reason = &error["details"]["reason"];
            assert_eq!(reason, "sign_in_unanswered", "{refused}");
        }
        assert_no_launch(&case.core);

        names_now("claude.ai");
        let started = unnamed(&mut pm, &case.project, after).await;
        println!("the plan after {method}: {started}");
        case.started_on(&started, &own);
        assert!(!case.numbered(&own));
    }
}

/// Event: the same agent, and the person has signed its account in with the token of their
/// subscription outside adehq, so only the client knows of it. The agent's start goes there while the
/// client names the token, and a key or no answer refuses it as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_on_its_account_without_a_number_where_only_the_client_knows_of_the_token()
{
    let Some(mut case) = Case::new().await else {
        return;
    };
    let own = case.account("own").await;
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&own).await;
    for (key, method, code) in [
        ("first", "oauth_token", None),
        ("on-a-key", "api_key", Some("no_account")),
        ("after-a-key", "oauth_token", None),
        ("on-silence", "silent", Some("conflict")),
        ("after-silence", "oauth_token", None),
    ] {
        fs::write(own.home.join("auth-method"), method).unwrap();
        let answer = unnamed(&mut pm, &case.project, key).await;
        println!("{key}, {method}: {answer}");
        if let Some(code) = code {
            assert_eq!(answer["error"]["code"], code, "{key}: {answer}");
            assert_no_launch(&case.core);
        } else {
            case.started_on(&answer, &own);
        }
        assert!(!case.numbered(&own), "{key}");
    }
}

/// Event: the same agent names its own account. The token passes only for a start that names none, so
/// this one is refused while no number is known, and starts by a number with room as any named one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_its_own_account_with_a_token_needs_a_number_with_room() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let own = case.account("own").await;
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&own).await;
    case.signed_in_with(&own, Some("oauth_token"));

    let refused = names(&mut pm, &case.project, "named", &own).await;
    println!("named, without a number: {refused}");
    case.nobody_started(&refused, UNKNOWN);
    let started = unnamed(&mut pm, &case.project, "unnamed").await;
    println!("not named, without a number: {started}");
    case.started_on(&started, &own);
    assert!(!case.numbered(&own));

    // adehq asks for no numbers where a token is stored, so a stored reading stands here.
    own.reading(&case.core, 20, now() + HOUR);
    let started = names(&mut pm, &case.project, "named-with-room", &own).await;
    println!("named, with room: {started}");
    case.started_on(&started, &own);
    assert!(case.numbered(&own));
}

/// Event: the same agent, and its client answers the question who is signed in without naming a way.
/// That is no answer: nobody starts, and the start can be tried again once the client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_nobody_on_its_account_while_the_client_names_no_way_of_signing_in() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let own = case.account("own").await;
    works_on_all(&case.core, &case.project);
    let mut pm = case.pm(&own).await;

    fs::write(own.home.join("auth-method"), "untold").unwrap();
    let refused = unnamed(&mut pm, &case.project, "worker").await;
    println!("no way named: {refused}");
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    let reason = &refused["error"]["details"]["reason"];
    assert_eq!(reason, "sign_in_unanswered", "{refused}");
    assert_no_launch(&case.core);

    fs::write(own.home.join("auth-method"), "claude.ai").unwrap();
    let started = unnamed(&mut pm, &case.project, "after").await;
    println!("the plan after it: {started}");
    case.started_on(&started, &own);
    assert!(!case.numbered(&own));
}

/// Event: the account of a working agent is used up, and the only other one has given no number.
/// Nobody pressed anything, so the agent stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_move_goes_to_no_account_without_a_number() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    // The conversation could be handed to a new session here, so nothing but the rule holds it.
    pack_git(&case.core, true);
    let (own, other) = (case.account("own").await, case.account("other").await);
    works_on_all(&case.core, &case.project);
    case.used(&own, 20);
    let role = {
        let named = Some(&own);
        Working::start(&case.core, &mut case.owner, &case.project, named, &own).await
    };
    case.used(&own, 100);
    own.reading(&case.core, 100, now() + HOUR);
    let traced = |stage: &'static str| {
        let trace = case.core.trace.0.lock().unwrap();
        (trace.iter())
            .filter(|event| event.stage == Stage::Core(stage))
            .count()
    };
    check_gates(&case.core, &case.project);
    let (mut launched, mut before) = (Vec::new(), String::new());
    wait("the notice of the stop, or a move", || {
        let row = |sql: &str, id: &str| {
            let row = (case.core.db()).query_row(sql, [id], |row| row.get::<_, String>(0));
            row.unwrap_or_else(|cause| cause.to_string())
        };
        let id = role.terminal()["id"].as_str().unwrap();
        let terminal = "SELECT generation || ' ' || state FROM terminals WHERE id = ?1";
        let end = "SELECT COALESCE(end_reason, 'none') FROM generations
                   WHERE terminal_id = ?1 AND n = 1";
        let reading = "SELECT reading FROM account_readings WHERE account_id = ?1";
        while let Ok(launch) = case.core.launches.try_recv() {
            let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
            launched.push(home.map(OsStr::to_owned));
        }
        let notices = traced("notifications.gate_stop");
        let seen = format!(
            "notices {notices}, terminal {}, end {}, launched {launched:?}, own has read {}",
            row(terminal, id),
            row(end, id),
            row(reading, &own.id)
        );
        if seen != before {
            println!("{seen}");
            before = seen;
        }
        (notices > 0 || !launched.is_empty()).then_some(())
    })
    .await;
    assert!(launched.is_empty(), "{launched:?}");
    let handed_over = "SELECT COUNT(*) FROM role_handovers";
    let handed_over = (case.core.db()).query_row(handed_over, [], |row| row.get::<_, i64>(0));
    assert_eq!(handed_over.unwrap(), 0);
    assert!(terminal_generation(&case.core, role.terminal(), 2).is_none());
    // The core stopped the agent at its limit, asked for another account and got none.
    let ended = adapter(&case.core, role.terminal()).unwrap();
    assert_eq!(ended["binding"]["gate_stop"]["gate"], "vendor_limit");
    assert_eq!(traced("account.managed_successor_failed"), 1);
    // The choice itself left the other account out for having no number. One that was taken first and
    // refused later carries `source_account` here too.
    let args = json!({"project_id": case.project, "limit": 50});
    let history = case.owner.req("pick.history", args).await;
    let entries = ok(&history)["entries"].as_array().unwrap();
    let refused: Vec<_> = (entries.iter())
        .map(|entry| &entry["record"])
        .filter(|record| record["result"]["kind"] == "refused")
        .collect();
    let [choice] = refused.as_slice() else {
        panic!("one refused choice, got {}: {history}", refused.len());
    };
    println!("the refused choice: {}", choice["considered"]);
    assert_eq!(choice["actor"], json!({"kind": "core"}), "{choice}");
    assert_eq!(choice["role_id"], role.started["role"]["id"], "{choice}");
    let left_out: Vec<_> = (choice["considered"].as_array().unwrap().iter())
        .filter(|row| row["account_id"] == json!(other.id))
        .collect();
    assert!(!left_out.is_empty(), "it was chosen first: {choice}");
    for row in left_out {
        let blockers = row["blockers"].as_array().unwrap();
        let blocked = |reason: &str| blockers.iter().any(|by| by["reason"] == reason);
        assert!(blocked(UNKNOWN) && !blocked("source_account"), "{row}");
    }
    assert_no_launch(&case.core);
}

/// Event: an agent stands at its limit and the person moves it by hand to an account that has given
/// no number. A move needs known room, also when a person asks for it, so the agent stays. Once the
/// client gives a number with room, the same press moves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_goes_to_no_account_without_a_number() {
    let Some(mut case) = Case::new().await else {
        return;
    };
    let (own, other) = (case.account("own").await, case.account("other").await);
    {
        // All accounts, and adehq moves nobody by itself.
        let store = case.core.service().store_handle().unwrap();
        let mut db = store.lock().unwrap();
        let revision = db.project_account_plan(&case.project).unwrap().revision;
        let all = AccountPlan {
            accounts: Some(AccountPlanAccounts::All),
            ..AccountPlan::default()
        };
        db.replace_account_plan(&case.project, revision, all)
            .unwrap();
    }
    let mut role = {
        let named = Some(&own);
        Working::start(&case.core, &mut case.owner, &case.project, named, &own).await
    };
    comes_to_its_limit(&case.core, &mut role).await;
    let terminal = role.terminal().clone();
    let window = json!({"used_percentage":100, "resets_at":(now() + HOUR) / 1000});
    let payload = json!({"session_id":role.launch.session, "rate_limits":{"five_hour":window}});
    let line = json!({"t":"ntf", "op":"adapter.report", "args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    role.peer.send(&line).await;
    wait("the full window", || {
        let limit = adapter(&case.core, &terminal)?["binding"]["limit"].clone();
        (limit["kind"] == "usage_limit").then_some(())
    })
    .await;
    idle(&case.core, &mut role.peer, &terminal, &role.launch).await;

    let to_the_other = json!({"terminal_id":terminal["id"], "expect_generation":1,
        "to_account_id":other.id});
    let refused = (case.owner)
        .mutation("account.move", to_the_other.clone(), Uuid::now_v7())
        .await;
    println!("without a number: {refused}");
    let error = &refused["error"];
    assert_eq!(error["code"], "no_move_target", "{refused}");
    let skipped = json!({"account_id":other.id, "reason":"reading_unknown"});
    assert_eq!(error["details"]["skipped"], skipped, "{refused}");
    assert!(!case.numbered(&other));
    assert!(move_states(&case.core, &terminal).is_empty());
    assert!(terminal_generation(&case.core, &terminal, 1).is_some());
    assert_no_launch(&case.core);

    case.used(&other, 20);
    let moved = (case.owner)
        .mutation("account.move", to_the_other, Uuid::now_v7())
        .await;
    println!("with room: {moved}");
    assert_eq!(ok(&moved)["move"]["trigger"], "manual", "{moved}");
    assert_resume(&last_launch(&case.core), &other, &role.launch);
}

/// Event: the computer restarts while the account of an agent is used up, and the only other one has
/// given no number. The recovery waits, and goes on there once the client gives a number with room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_goes_to_no_account_without_a_number() {
    let quick = "reading_min_interval_ms = 1\nrecovery_retry_ms = 10\nrecovery_tick_ms = 50\n";
    let Some(mut case) = Case::with(quick).await else {
        return;
    };
    let (own, other) = (case.account("own").await, case.account("other").await);
    works_on_all(&case.core, &case.project);
    let role = {
        let named = Some(&own);
        Working::start(&case.core, &mut case.owner, &case.project, named, &own).await
    };
    reboot_policy(&mut case.owner, &role.started).await;
    case.used(&own, 100);
    own.reading(&case.core, 100, now() + HOUR);
    let terminal = role.terminal().clone();
    let Working {
        started,
        launch,
        peer,
    } = role;
    drop(peer);
    case.core.restart();
    case.owner = case.core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let args = json!({"project_id":case.project});
        let listed = case.owner.req("role.list", args).await;
        let roles = ok(&listed)["roles"].as_array().unwrap();
        let role = (roles.iter())
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        // The other account has been looked at before the recovery says that it waits.
        if role["recovery"]["waiting"] == "limit" {
            break;
        }
        assert!(Instant::now() < until, "waiting for the recovery: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!case.numbered(&other));
    assert_no_launch(&case.core);
    assert!(terminal_generation(&case.core, &terminal, 2).is_none());

    case.used(&other, 20);
    case.checked(&other).await;
    assert_resume(&last_launch(&case.core), &other, &launch);
}
