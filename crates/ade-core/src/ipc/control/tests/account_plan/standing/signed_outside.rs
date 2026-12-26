//! A key that was signed in outside adehq, so that only the client knows of it, on an account that
//! adehq never asks for its limits. The client is asked who is signed in before the core lets an
//! agent go on by itself (docs/contracts/accounts.md 5.3, recovery.md).
use super::{
    goes_on::{comes_back, idle_role, restarts_after, waits_with},
    restart::{ended, has_room, held_back},
    *,
};

/// An organisation's settings in the account's folder: adehq never asks there for the limits.
fn never_asked(account: &Account) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
}

/// What Claude Code answers from here on when it is asked who is signed in. adehq hears nothing of
/// it by itself. `silent`: no answer.
fn client_says(account: &Account, method: &str) {
    fs::write(account.home.join("auth-method"), method).unwrap();
}

/// How often the client was asked since a case first named a method.
fn questions(account: &Account) -> usize {
    fs::read(account.home.join("asked")).map_or(0, |asked| asked.len())
}

/// The stored word of the account still names the plan's own sign-in.
fn stored_as_the_plan(core: &Core, account: &Account) {
    let told = "SELECT kind || ' ' || json_extract(sign_in, '$.method') FROM accounts
                WHERE id = ?1";
    let told: String = (core.db())
        .query_row(told, [&account.id], |row| row.get(0))
        .unwrap();
    assert_eq!(told, "subscription claude.ai");
}

/// A project whose first account is never asked for its limits. Its client answers as the case says.
async fn team() -> (Core, Client, Pair) {
    team_in(looks_often("")).await
}

async fn team_in(core: Core) -> (Core, Client, Pair) {
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    never_asked(&pair.first);
    client_says(&pair.first, "claude.ai");
    (core, owner, pair)
}

/// The next question comes now: neither the last answer nor the wait after it counts any more.
fn asked_anew(core: &Core) {
    let service = core.service();
    service.accounts.signed_in.age(2 * MINUTE);
    service.pty.age_reset_proofs(6 * MINUTE);
}

/// Another start in the folder of this tab was due a moment ago, and the client named the plan for it.
/// The count begins anew after that.
pub(super) fn named_the_plan_before(core: &Core, account: &Account, terminal: &Value) {
    fs::write(account.home.join("auth-method"), "claude.ai").unwrap();
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let (row, tab) = {
        let db = handle.lock().unwrap();
        let row = db.account(&account.id).unwrap().unwrap();
        let tab = db.terminal(terminal["id"].as_str().unwrap()).unwrap();
        (row, tab.unwrap())
    };
    let told = service.plan_pays_now(&row, tab.cwd_canonical.as_path());
    assert_eq!(told, Ok(()), "the plan's own sign-in");
    fs::write(account.home.join("asked"), "").unwrap();
    // The count goes by the time, so that question lies behind this moment.
    let asked = now();
    while now() == asked {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Event: the client named the plan for an earlier start, and the person has put in a key outside
/// adehq since. Then the agent stands at its limit after the reset: that answer restarts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_given_for_an_earlier_start_restarts_no_standing_agent() {
    let (core, mut owner, pair) = team().await;
    let role = Role::limited(&core, &mut owner, &pair, "one").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    named_the_plan_before(&core, &pair.first, &role.terminal);
    client_says(&pair.first, "api_key");
    let since = now();
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    let id = role.terminal["id"].as_str().unwrap();
    let started = wait("the restart or the reason against it", || {
        if core.launches.try_recv().is_ok() {
            return Some(1);
        }
        (!asked_since(&pair.first.home, since).is_empty() && !core.service().pty.restarts(id))
            .then_some(0)
    })
    .await;
    let asked = asked_since(&pair.first.home, since);
    eprintln!("ran: a standing agent after an earlier word: {started} started, asked {asked:?}");
    assert_eq!(started, 0, "started on a key");
    held_back(&core, &mut owner, &pair, &role, "metered").await;
    none_started(&core, "a standing agent after an earlier word", "api_key");
}

/// The same for a word that is not older than the look at the standing agent: it was given for
/// another start. The agent runs on until the client has answered for its own restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_given_for_another_start_restarts_no_standing_agent() {
    for method in ["api_key", "claude.ai"] {
        let (core, mut owner, pair) = team().await;
        let role = Role::limited(&core, &mut owner, &pair, "one").await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        client_says(&pair.first, &format!("claude.ai>{method}"));
        let since = now();
        let anew = &crate::supervisor::duty::DUE_ANEW;
        anew.lock().unwrap().push(pair.first.id.clone());
        has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
        let started = wait("the second question, or the restart", || {
            if core.launches.try_recv().is_ok() {
                return Some(1);
            }
            let asked = asked_since(&pair.first.home, since).len();
            (method == "api_key" && asked > 1).then_some(0)
        })
        .await;
        let asked = asked_since(&pair.first.home, since);
        eprintln!(
            "ran: a word for another start, restart, then {method}: {started} started, \
             asked {asked:?}"
        );
        assert_eq!(started, usize::from(method == "claude.ai"), "{method}");
        if method == "api_key" {
            held_back(&core, &mut owner, &pair, &role, "metered").await;
            assert_eq!(ended(&core, &role, 1), None, "the agent runs on");
            none_started(&core, "a standing agent, a word for another start", method);
        }
        assert_eq!(asked.len(), 2, "{method}");
    }
}

/// Idle agents of the first account, and adehq starts again while the client says `method`.
async fn a_new_core(keys: &[&str], method: &str) -> (Core, Pair, Vec<Role>) {
    let (mut core, mut owner, pair) = team().await;
    let on = (pair.project.as_str(), &pair.first);
    let mut roles = Vec::new();
    for key in keys {
        roles.push(idle_role(&core, &mut owner, on, key, &["reboot"]).await);
    }
    client_says(&pair.first, method);
    let asked = pair.first.home.join("asked");
    let _owner = restarts_after(&mut core, |_| fs::write(asked, "").unwrap()).await;
    stored_as_the_plan(&core, &pair.first);
    (core, pair, roles)
}

/// No agent has been started while the client says `method`. One line for each judgement.
#[track_caller]
pub(super) fn none_started(core: &Core, road: &str, method: &str) {
    let started = core.launches.try_iter().count();
    eprintln!("ran: {road}, the client says {method}: {started} started");
    assert_eq!(started, 0, "{road}, {method}");
}

async fn end_of_the_recovery(core: &Core, role: &Role) -> String {
    let ended = "SELECT reason FROM recovery_episodes WHERE role_id = ?1 AND state = 'failed'";
    wait("the end of the recovery", || {
        (core.db())
            .query_row(ended, [role.id.as_str()], |row| row.get(0))
            .ok()
    })
    .await
}

/// Event: adehq starts again, and the person has signed the account in with a key since. No agent
/// comes back on it, and the recovery ends with the words about money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_brings_no_agent_back_on_a_key_that_only_the_client_knows() {
    let (core, pair, roles) = a_new_core(&["one"], "api_key").await;
    assert_eq!(end_of_the_recovery(&core, &roles[0]).await, "metered");
    none_started(&core, "a restart of adehq", "api_key");
    assert_eq!(questions(&pair.first), 1);
}

/// The same with the plan's own sign-in: every agent of the account comes back, each after a question
/// of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_brings_every_agent_back_after_its_own_question_about_the_sign_in() {
    let (core, pair, roles) = a_new_core(&["one", "two", "three"], "claude.ai").await;
    let mut back = Vec::new();
    for _ in &roles {
        back.push(comes_back(&core, &roles).await.0);
    }
    back.sort_unstable();
    assert_eq!(back, [0, 1, 2]);
    assert_eq!(questions(&pair.first), 3);
}

/// Event: the agent waits for its limit, and then for the repository. A question can cost a sign-in in
/// a folder that is never asked for its limits (accounts.md 1.5), so a look that starts nobody asks
/// nothing, and the start itself asks once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_starts_nobody_does_not_ask_who_is_signed_in() {
    let (mut core, mut owner, pair) = team().await;
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "one", &["reboot"]).await;
    pair.first.reading(&core, 100, now() + 60 * MINUTE);
    let since = now();
    let _owner = restarts_after(&mut core, |_| {}).await;
    waits_with(&core, &role, "limit").await;
    two_looks(&core).await;
    let at_limit = asked_since(&pair.first.home, since);

    let service = core.service();
    let store = service.store_handle().unwrap();
    let project = store.lock().unwrap().project(&pair.project).unwrap();
    let common_dir = project.unwrap().common_dir;
    let turn = service.repositories.enter(&common_dir).unwrap();
    pair.first.reading(&core, 20, now() + 60 * MINUTE);
    let due = "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'";
    core.db().execute(due, []).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let in_the_queue = asked_since(&pair.first.home, since);
    assert_no_launch(&core);
    drop(turn);

    comes_back(&core, &[role]).await;
    let asked = asked_since(&pair.first.home, since);
    eprintln!(
        "ran: a look that starts nobody: asked {at_limit:?} at the limit, {in_the_queue:?} by the end \
         of the wait for the repository, {asked:?} with the start"
    );
    assert_eq!((at_limit.len(), in_the_queue.len()), (0, 0));
    assert_eq!(asked.len(), 1, "{asked:?}");
}

/// Event: the client gives no answer after the restart, and one later. The agent waits, and goes on
/// by that answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_waits_for_a_client_that_does_not_say_who_is_signed_in() {
    let (core, pair, roles) = a_new_core(&["one"], "silent").await;
    waits_with(&core, &roles[0], "sign_in_check").await;
    none_started(&core, "a restart of adehq", "silent");
    assert_eq!(questions(&pair.first), 1);
    client_says(&pair.first, "claude.ai");
    asked_anew(&core);
    under_lock(&core, || {
        let due = "UPDATE recovery_episodes SET due_at = ?1 WHERE state = 'waiting'";
        core.db().execute(due, [now()]).unwrap();
    });
    comes_back(&core, &roles).await;
    assert_eq!(questions(&pair.first), 2);
}

/// Event: the client renews its sign-in for longer than adehq waits for the answer. A client that is
/// cut short there loses the sign-in (accounts.md 1.5), so adehq neither stops it nor starts another
/// one beside it, also when its next question is due. It asks anew once that client has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_still_at_work_is_neither_stopped_nor_asked_a_second_time() {
    let core = looks_often("vendor_command_timeout_ms = 500\n");
    let (mut core, mut owner, pair) = team_in(core).await;
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "one", &["reboot"]).await;
    client_says(&pair.first, "at_work");
    let since = now();
    let _owner = restarts_after(&mut core, |_| {}).await;
    let asks_again = || {
        asked_anew(&core);
        under_lock(&core, || {
            let due = "UPDATE recovery_episodes SET due_at = ?1 WHERE state = 'waiting'";
            core.db().execute(due, [now()]).unwrap();
        });
    };
    waits_with(&core, &role, "sign_in_check").await;
    for _ in 0..3 {
        asks_again();
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    let asked = asked_since(&pair.first.home, since);
    none_started(&core, "a client still at work", "at_work");
    // Before anything can fail: the core cannot stop while its client is at work.
    client_says(&pair.first, "claude.ai");
    eprintln!("ran: a client still at work, asked four times: {asked:?}");
    assert_eq!(asked.len(), 1, "a second client, or a stop: {asked:?}");
    let ended = core.service().accounts.folders.wait_idle(BOUND);
    assert!(ended, "the client has ended by itself");
    asks_again();
    comes_back(&core, &[role]).await;
    let asked = asked_since(&pair.first.home, since);
    let said: Vec<_> = asked.iter().map(|(_, method)| method.as_str()).collect();
    assert_eq!(said, ["at_work", "claude.ai"]);
}

/// Event: the client gave no answer to two agents, and gives one when the first of them asks again.
/// The second one looks at once and does not sleep on. A key ends it without a question of its own;
/// for a start by the plan it asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_one_agent_wakes_every_other_that_waits_for_it() {
    for method in ["api_key", "claude.ai"] {
        let (core, pair, roles) = a_new_core(&["one", "two"], "silent").await;
        for role in &roles {
            waits_with(&core, role, "sign_in_check").await;
        }
        two_looks(&core).await;
        none_started(&core, "a restart of adehq with two agents", "silent");
        assert_eq!(questions(&pair.first), 1);
        client_says(&pair.first, method);
        asked_anew(&core);
        under_lock(&core, || {
            let due = "UPDATE recovery_episodes SET due_at = ?1
                       WHERE state = 'waiting' AND role_id = ?2";
            let first = roles[0].id.as_str().unwrap();
            assert_eq!(core.db().execute(due, params![now(), first]).unwrap(), 1);
        });
        if method == "api_key" {
            for role in &roles {
                assert_eq!(end_of_the_recovery(&core, role).await, "metered");
            }
            two_looks(&core).await;
            none_started(&core, "an answer to one of two agents", method);
        } else {
            let mut back = [
                comes_back(&core, &roles).await.0,
                comes_back(&core, &roles).await.0,
            ];
            back.sort_unstable();
            assert_eq!(back, [0, 1]);
        }
        let asked = if method == "api_key" { 2 } else { 3 };
        assert_eq!(questions(&pair.first), asked, "{method}");
    }
}

/// The same for two agents that stand at their limit after its reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_one_standing_agent_wakes_every_other_that_waits_for_it() {
    for method in ["api_key", "claude.ai"] {
        let (core, mut owner, pair) = team().await;
        let mut roles = Vec::new();
        for key in ["one", "two"] {
            let role = Role::limited(&core, &mut owner, &pair, key).await;
            allow(&mut owner, &role, "ade", &["reset"], 0).await;
            roles.push(role);
        }
        client_says(&pair.first, "silent");
        fs::write(pair.first.home.join("asked"), "").unwrap();
        for role in &roles {
            has_room(&core, &pair, role, now() - 30 * MINUTE).await;
        }
        for role in &roles {
            held_back(&core, &mut owner, &pair, role, "no_reading").await;
        }
        none_started(&core, "the reset of two standing agents", "silent");
        assert_eq!(questions(&pair.first), 1);
        client_says(&pair.first, method);
        let service = core.service();
        service.accounts.signed_in.age(2 * MINUTE);
        (service.pty).payer_question_due(roles[0].terminal["id"].as_str().unwrap());
        if method == "api_key" {
            for role in &roles {
                held_back(&core, &mut owner, &pair, role, "metered").await;
            }
            none_started(&core, "an answer to one of two standing agents", method);
        } else {
            let mut sessions = [last_launch(&core).session, last_launch(&core).session];
            let mut expected = [&roles[0], &roles[1]].map(|role| role.launch.session.clone());
            sessions.sort();
            expected.sort();
            assert_eq!(sessions, expected);
        }
        let asked = if method == "api_key" { 2 } else { 3 };
        assert_eq!(questions(&pair.first), asked, "{method}");
    }
}

/// Event: the client gave two agents at their limit no answer, or said that a key pays. The person
/// signs the plan in and lets adehq check the account. Both agents look at once and go on, after
/// one question for both: they do not sleep until their next look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_by_the_person_wakes_every_standing_agent_of_the_account() {
    for (method, obstacle) in [("silent", "no_reading"), ("api_key", "metered")] {
        let (core, mut owner, pair) = team().await;
        let mut roles = Vec::new();
        for key in ["one", "two"] {
            let role = Role::limited(&core, &mut owner, &pair, key).await;
            allow(&mut owner, &role, "ade", &["reset"], 0).await;
            roles.push(role);
        }
        client_says(&pair.first, method);
        for role in &roles {
            has_room(&core, &pair, role, now() - 30 * MINUTE).await;
        }
        for role in &roles {
            held_back(&core, &mut owner, &pair, role, obstacle).await;
        }
        two_looks(&core).await;
        none_started(&core, "the reset of two standing agents", method);

        client_says(&pair.first, "claude.ai");
        fs::write(pair.first.home.join("asked"), "").unwrap();
        let check = json!({"account_id": pair.first.id});
        ok(&owner.req("account.check_sign_in", check).await);
        assert_eq!(questions(&pair.first), 1, "{method}");
        two_looks(&core).await;
        two_looks(&core).await;
        let mut started: Vec<_> = core.launches.try_iter().map(|one| one.session).collect();
        let asked = questions(&pair.first) - 1;
        eprintln!(
            "ran: a check by the person after {method}: {} started, asked {asked}",
            started.len()
        );
        let mut expected: Vec<_> = roles
            .iter()
            .map(|role| role.launch.session.clone())
            .collect();
        started.sort();
        expected.sort();
        assert_eq!(started, expected, "{method}");
        assert_eq!(asked, 1, "{method}");
    }
}

/// Event: after the restart nobody is signed in any more, as when the status itself has lost a slow
/// renewal. The agent does not come back, and the account says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_that_finds_nobody_signed_in_says_so_on_the_account() {
    let (mut core, mut owner, pair) = team().await;
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "one", &["reboot"]).await;
    let started = Arc::new(AtomicUsize::new(0));
    let starts = started.clone();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let status = json!({"authMethod": "none",
                                    "configDirectory": home.map(PathBuf::from)});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
                ctx.exit(1);
            } else {
                starts.fetch_add(1, Ordering::SeqCst);
            }
        }),
    );
    let _owner = restarts_after(&mut core, |_| {}).await;
    assert_eq!(end_of_the_recovery(&core, &role).await, "sign_in");
    two_looks(&core).await;
    assert_eq!(started.load(Ordering::SeqCst), 0);
    let state = "SELECT json_extract(sign_in, '$.state') FROM accounts WHERE id = ?1";
    let state: String = (core.db())
        .query_row(state, [&pair.first.id], |row| row.get(0))
        .unwrap();
    assert_eq!(state, "signed_out");
}

/// Event: two agents still stand at their limit after its reset, and the person has signed the
/// account in with a key outside adehq. Neither is restarted on the key nor without an answer, and
/// both run on, after one question. By the plan's sign-in both are restarted, each by its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_restarts_no_standing_agent_before_the_client_says_that_the_plan_pays() {
    let (core, mut owner, pair) = team().await;
    let mut roles = Vec::new();
    for key in ["one", "two"] {
        let role = Role::limited(&core, &mut owner, &pair, key).await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        roles.push(role);
    }
    fs::write(pair.first.home.join("asked"), "").unwrap();
    let reset = now() - 30 * MINUTE;
    let answers = [("api_key", "metered"), ("silent", "no_reading")];
    for (at, (method, obstacle)) in answers.into_iter().enumerate() {
        client_says(&pair.first, method);
        if at == 0 {
            has_room(&core, &pair, &roles[0], reset).await;
            has_room(&core, &pair, &roles[1], reset).await;
        } else {
            asked_anew(&core);
        }
        for role in &roles {
            held_back(&core, &mut owner, &pair, role, obstacle).await;
            assert_eq!(ended(&core, role, 1), None, "{method}");
        }
        stored_as_the_plan(&core, &pair.first);
        none_started(&core, "the reset of a standing agent", method);
        assert_eq!(questions(&pair.first), at + 1, "{method}");
    }

    client_says(&pair.first, "claude.ai");
    asked_anew(&core);
    let mut sessions = [last_launch(&core).session, last_launch(&core).session];
    let mut expected = [&roles[0], &roles[1]].map(|role| role.launch.session.clone());
    sessions.sort();
    expected.sort();
    assert_eq!(sessions, expected);
    assert_eq!(questions(&pair.first), 4);
}

/// Event: the restart of an agent that stands after its reset has stopped it, and the stop took ten
/// seconds. The client's word for that start is too old by then, so it is asked once more, and names a
/// key now or gives no answer. Nothing is started on it: the recovery takes the stopped agent over,
/// ends at a key and asks a silent client again, and the person's own button starts it at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_whose_stop_took_long_asks_again_before_its_start() {
    for (method, reason) in [("api_key", "metered"), ("silent", "sign_in_check")] {
        let (core, mut owner, pair) = team().await;
        let role = Role::limited(&core, &mut owner, &pair, "one").await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        client_says(&pair.first, &format!("claude.ai>{method}"));
        let since = now();
        // The look right before the stop is in time, and the one after it is not.
        let later = [0, 10_000].map(|by| (pair.first.id.clone(), by));
        crate::supervisor::duty::LATER.lock().unwrap().extend(later);
        has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
        if method == "api_key" {
            assert_eq!(end_of_the_recovery(&core, &role).await, reason);
        } else {
            waits_with(&core, &role, reason).await;
        }
        two_looks(&core).await;
        let asked = asked_since(&pair.first.home, since);
        eprintln!("ran: a long stop, the client says {method}: asked {asked:?}");
        none_started(&core, "a restart whose stop took long", method);
        assert_eq!(ended(&core, &role, 1).as_deref(), Some("core_stop"));
        let methods: Vec<_> = asked.iter().map(|(_, method)| method.as_str()).collect();
        assert_eq!(methods, ["claude.ai", method]);

        let press = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
                           "grace_ms": 0});
        let pressed = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_eq!(ok(&pressed)["terminal"]["generation"], 2, "{method}");
        assert_eq!(last_launch(&core).session, role.launch.session, "{method}");
    }
}

/// The same in adehq's dialogue: the line waits for the answer, the agent runs on, and the history
/// has one row for the whole wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_before_the_client_says_that_the_plan_pays() {
    for method in ["api_key", "silent"] {
        let (core, mut owner, pair) = team().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            // Windows has no package with adehq's dialogue, so no line is ever written there.
            eprintln!("DID NOTHING: no dialogue on this system");
            return;
        };
        let role = dialogue.limited(&core, &mut owner, &pair).await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        client_says(&pair.first, method);
        fs::write(pair.first.home.join("asked"), "").unwrap();
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        decided(&core, &role, &["account"]).await;
        waits_for(&mut owner, &pair, &role, "limit_reset").await;
        two_looks(&core).await;
        let told = dialogue.told();
        eprintln!("ran: a line in the dialogue, the client says {method}: {told} written");
        assert_eq!(told, 0, "{method}");
        assert_eq!(role.state(&core), "at_limit", "{method}");
        assert_eq!(questions(&pair.first), 1, "{method}");
        if method == "api_key" {
            continue;
        }
        asked_anew(&core);
        wait("the second question", || {
            (questions(&pair.first) == 2).then_some(())
        })
        .await;
        two_looks(&core).await;
        assert_eq!(reasons(&core, &role), ["account"]);
        client_says(&pair.first, "claude.ai");
        asked_anew(&core);
        decided(&core, &role, &["account", "sent", "delivered"]).await;
        assert_eq!(dialogue.told(), 1);
    }
}
