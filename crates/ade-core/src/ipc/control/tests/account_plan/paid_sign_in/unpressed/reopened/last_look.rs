//! A client can name a key after the start that nobody pressed had its own answer. The last look before
//! the process holds that start, and the tab says why (docs/contracts/accounts.md 4.4).
use super::*;
use crate::pty::tests_hook::Gate;

mod known_before;

/// Where the last look stands when the key becomes known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// Before anything of the start is stored.
    AtTheStore,
    /// Right before the process.
    BesideTheProcess,
}

const LOOKS: [Look; 2] = [Look::AtTheStore, Look::BesideTheProcess];

/// A start that is held right before that look. A failed case lets it go.
struct Held(Arc<Gate>);

impl Held {
    async fn stands(&self) {
        let gate = self.0.clone();
        let stands = tokio::task::spawn_blocking(move || gate.parks_within(BOUND)).await;
        assert!(stands.unwrap(), "no start has come to the last look");
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// From here on the client of the account answers so.
fn says(case: &Case, account: &Account, method: &'static str) {
    let named = match account.client {
        AccountClient::ClaudeCode => CLAUDE_SIGNED_IN_WITH,
        _ => SIGNED_IN_WITH,
    };
    fs::write(account.home.join(named), method).unwrap();
    *case.answer.lock().unwrap() = Some(method);
}

impl Case {
    fn holds_at(&self, account: &Account, look: Look) -> Held {
        let beside = look == Look::BesideTheProcess;
        Held(self.core.service().pty.park_look_at(&account.id, beside))
    }

    /// Another question about the account: whether it is refused, and whether the client has named a key.
    async fn another_question(&self, account: &Account) -> (bool, bool) {
        let codex = account.client == AccountClient::Codex;
        self.asks_of(account, move |service, row, cwd, billing| {
            // Without a provider that is known, Codex would be refused before it is asked.
            let billing = crate::accounts::moves::BillingCheck {
                codex_openai_thread: codex,
                ..billing
            };
            let refused = service.check_payer(row, cwd, billing).is_err();
            (refused, service.accounts.proofs.names_a_key(row))
        })
        .await
    }

    async fn hears_a_key(&self, account: &Account) {
        says(self, account, methods(account.client).1[0]);
        let heard = self.another_question(account).await;
        assert_eq!(heard, (true, true), "the client names a key");
    }

    async fn hears_the_plan(&self, account: &Account) {
        says(self, account, methods(account.client).0);
        let heard = self.another_question(account).await;
        assert_eq!(heard, (false, false), "the plan pays again");
    }

    /// The start stands before its last look, hears of the key there and goes on.
    async fn hears_a_key_before(&self, held: &Held, account: &Account) {
        held.stands().await;
        self.hears_a_key(account).await;
        held.0.open();
    }

    /// What the windows get of the tab.
    async fn tab(&self, terminal: &Value) -> Value {
        let mut window = self.core.owner().await;
        let args = json!({"project_id": self.project});
        let listed = window.req("terminal.list", args).await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let own = tabs.iter().find(|tab| tab["id"] == terminal["id"]);
        own.expect("the tab").clone()
    }

    /// The agent comes to the limit of its account and rests there, the one state in which a person's
    /// move is taken. No gate ends the session before that press.
    async fn rests_at_its_limit(&self, role: &mut Working) {
        let terminal = role.started["terminal"].clone();
        let at_limit = || {
            let state = adapter(&self.core, &terminal)?["binding"]["state"].clone();
            (state == "at_limit").then_some(())
        };
        if self.own.client == AccountClient::Codex {
            // The numbers come first. The core asks about an agent at its limit within a second, and
            // the service shows room: with older numbers its answer would replace the full window.
            self.own.reading(&self.core, 100, now() + HOUR);
            // Codex's own record of a turn that ended at the limit, which agrees with them.
            let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", role.launch.session);
            let path = self.own.home.join("sessions/2026/12/18").join(name);
            let limit =
                json!({"message": "Fixture limit", "codex_error_info": "usage_limit_exceeded"});
            for (event, error) in [("task_started", Value::Null), ("task_complete", limit)] {
                let row = json!({"type": "event_msg", "timestamp": timestamp(now()),
                    "payload": {"type": event, "turn_id": "turn", "error": error}});
                let mut record = fs::OpenOptions::new().append(true).open(&path).unwrap();
                std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
            }
            wait("Codex at its limit", at_limit).await;
            let service = self.core.service();
            let look = move || service.pty.look_at_limits(&service);
            tokio::task::spawn_blocking(look).await.unwrap();
            return;
        }
        let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
            "session_id": role.launch.session});
        hook(&mut role.peer, &terminal, "StopFailure", failure).await;
        wait("Claude Code at its limit", at_limit).await;
        // Without a prompt id the line is no new answer, so the account's numbers keep their room.
        let window = json!({"used_percentage": 100, "resets_at": (now() + HOUR) / 1000});
        let line = json!({"session_id": role.launch.session, "rate_limits": {"five_hour": window}});
        let report = json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "source": "claude_statusline", "event": null, "payload": line, "truncated": false,
            "payload_bytes": line.to_string().len()}});
        role.peer.send(&report).await;
        wait("the full window", || {
            let limit = adapter(&self.core, &terminal)?["binding"]["limit"].clone();
            (limit["kind"] == "usage_limit").then_some(())
        })
        .await;
        idle(&self.core, &mut role.peer, &terminal, &role.launch).await;
    }

    /// Nobody was started in generation `next` on `account`, and the tab says that a key held the agent.
    async fn is_held(&self, terminal: &Value, account: &Account, look: Look, next: u64) -> Value {
        let generation = match look {
            Look::AtTheStore => next - 1,
            Look::BesideTheProcess => next,
        };
        let until = Instant::now() + BOUND;
        let tab = loop {
            let tab = self.tab(terminal).await;
            self.nobody_launched();
            if tab["agent"]["last_error"] == "payer_key" {
                break tab;
            }
            assert!(
                Instant::now() < until,
                "the tab does not say that a key held the agent: {tab}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(tab["generation"], generation, "the other look held it");
        assert_ne!(tab["state"], "running", "{tab}");
        assert_eq!(tab["agent"]["key_account_id"], account.id, "{tab}");
        let at = tab["agent"]["key_named_at"].as_str().expect("its time");
        let ago = now() - parse_time(at);
        assert!((0..MINUTE).contains(&ago), "named {ago} ms ago");
        tab
    }
}

fn parse_time(at: &str) -> i64 {
    crate::wire::accounts::parse_limit_timestamp(at).unwrap()
}

/// What the store has as the agent's last error, whatever the tab shows.
fn stored_error(case: &Case, terminal: &Value, generation: u64) -> Value {
    let of = json!({"id": terminal["id"], "generation": generation});
    adapter(&case.core, &of).unwrap()["binding"]["last_error"].clone()
}

/// Event: a lead sends its worker on, and a key becomes known after that start had its answer. The worker
/// has been stopped for it by then. Nobody is started, the lead gets the refusal, and the worker's tab
/// says why it stands. What stood as its last error stays stored. A person's press starts it after that,
/// and the new agent says nothing of the key.
async fn a_relaunch_of_an_agent(client: AccountClient) {
    for look in LOOKS {
        let (mut case, mut lead, role) = chosen(client, Road::Resumed, Now::Plan).await;
        let before = stored_error(&case, role.terminal(), 1);
        let held = case.holds_at(&case.own, look);
        let (answer, ()) = tokio::join!(
            asks_for(&case, &mut lead, &role, Road::Resumed),
            case.hears_a_key_before(&held, &case.own)
        );
        println!("{client:?}, {look:?}: {answer}");
        assert_eq!(answer["error"]["code"], "metered_target", "{answer}");
        case.is_held(role.terminal(), &case.own, look, 2).await;
        assert_eq!(stored_error(&case, role.terminal(), 1), before);

        let next = if look == Look::AtTheStore { 1 } else { 2 };
        let press = json!({"session": "resume", "account_id": case.own.id});
        let pressed = role.relaunch(&mut case.owner, next, press).await;
        assert_account(ok(&pressed), &case.own);
        assert_eq!(case.launched().session, role.launch.session);
        let tab = case.tab(role.terminal()).await;
        assert_eq!(tab["agent"]["last_error"], Value::Null, "{tab}");
        assert_eq!(tab["agent"]["key_named_at"], Value::Null, "{tab}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_relaunch_by_an_agent_claude() {
    a_relaunch_of_an_agent(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_relaunch_by_an_agent_codex() {
    a_relaunch_of_an_agent(AccountClient::Codex).await;
}

/// Event: the same with a new agent that a lead starts. Before anything is stored the person is asked, as
/// for each key that is known at that point. Beside the process nobody can be asked any more.
async fn a_new_agent_of_an_agent(client: AccountClient) {
    for look in LOOKS {
        let (case, mut lead, role) = chosen(client, Road::NamedForANewAgent, Now::Plan).await;
        let held = case.holds_at(&case.other, look);
        let (answer, ()) = tokio::join!(
            asks_for(&case, &mut lead, &role, Road::NamedForANewAgent),
            case.hears_a_key_before(&held, &case.other)
        );
        println!("{client:?}, {look:?}: {answer}");
        case.nobody_launched();
        if look == Look::AtTheStore {
            assert_eq!(reasons(&answer), json!(["api_account"]), "{answer}");
        } else {
            assert_eq!(answer["error"]["code"], "metered_target", "{answer}");
        }
        assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_new_agent_of_an_agent_claude() {
    a_new_agent_of_an_agent(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_new_agent_of_an_agent_codex() {
    a_new_agent_of_an_agent(AccountClient::Codex).await;
}

/// Event: a person moves an agent to another account, the client there never confirms the session, and the
/// move goes back. The person agreed to the other account and not to a key on the first one. The move
/// keeps its own failure.
async fn a_way_back_of_a_move(client: AccountClient) {
    for look in LOOKS {
        let mut case = Case::configured(client, "move_confirm_ms = 2000\n").await;
        let mut role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        case.since_the_reading(&case.own, Now::Plan);
        case.rests_at_its_limit(&mut role).await;
        let held = case.holds_at(&case.own, look);
        let to = json!({"terminal_id": role.terminal()["id"], "expect_generation": 1,
            "to_account_id": case.other.id});
        ok(&(case.owner.mutation("account.move", to, Uuid::now_v7())).await);
        let target = case.launched();
        assert_eq!(target.session, role.launch.session, "the move has begun");
        case.hears_a_key_before(&held, &case.own).await;
        case.is_held(role.terminal(), &case.own, look, 3).await;
        wait("the end of the move", || {
            (move_states(&case.core, role.terminal()) == ["failed"]).then_some(())
        })
        .await;
        let failure = "SELECT failure FROM account_moves WHERE terminal_id = ?1";
        let failure: String = (case.core.db())
            .query_row(failure, [role.terminal()["id"].as_str()], |row| row.get(0))
            .unwrap();
        println!("{client:?}, {look:?}: {failure}");
        assert!(!failure.contains("metered_target"), "the first failure");
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_the_way_back_of_a_move_claude() {
    a_way_back_of_a_move(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_the_way_back_of_a_move_codex() {
    a_way_back_of_a_move(AccountClient::Codex).await;
}

/// Event: the computer restarts, and the core brings an agent back by itself. The recovery ends as it
/// does for a key that is known earlier, and nobody is started.
async fn a_recovery(client: AccountClient) {
    for look in LOOKS {
        let mut case = Case::configured(client, "recovery_retry_ms = 10\n").await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        case.since_the_reading(&case.own, Now::Plan);
        let before = questions(&case.own);
        // Claude Code is asked for its limits first, and they say who pays. Where nobody can ask for
        // them, on Windows, and with Codex the question is who is signed in.
        let hangs = [HANGS, HANGS_AT_LIMITS].map(|mark| case.own.home.join(mark));
        for mark in &hangs {
            fs::write(mark, "").unwrap();
        }
        let Working { started, peer, .. } = role;
        drop(peer);
        case.core.restart();
        wait("the question of the recovery", || {
            let limits = case.own.home.join(STANDS_AT_LIMITS).exists();
            (limits || questions(&case.own) > before).then_some(())
        })
        .await;
        let held = case.holds_at(&case.own, look);
        for mark in &hangs {
            fs::remove_file(mark).unwrap();
        }
        case.hears_a_key_before(&held, &case.own).await;
        let mut owner = case.core.owner().await;
        let last = wait_recovery(&mut owner, &case.project, &started, "failed").await;
        println!("{client:?}, {look:?}: {last}");
        assert_eq!(last["reason"], "billing_route", "{last}");
        case.is_held(&started["terminal"], &case.own, look, 2).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_recovery_claude() {
    a_recovery(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_recovery_codex() {
    a_recovery(AccountClient::Codex).await;
}

/// Event: the same, and the person reads why the agent was not brought back. A press would be paid with the
/// key, so the notice says that and asks for no press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_of_a_recovery_that_a_key_held_says_what_a_start_can_cost() {
    for look in LOOKS {
        let config = "recovery_retry_ms = 10\n";
        let mut case = Case::configured(AccountClient::ClaudeCode, config).await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        case.since_the_reading(&case.own, Now::Plan);
        let before = questions(&case.own);
        let hangs = [HANGS, HANGS_AT_LIMITS].map(|mark| case.own.home.join(mark));
        for mark in &hangs {
            fs::write(mark, "").unwrap();
        }
        let Working { started, peer, .. } = role;
        drop(peer);
        case.core.restart();
        wait("the question of the recovery", || {
            let limits = case.own.home.join(STANDS_AT_LIMITS).exists();
            (limits || questions(&case.own) > before).then_some(())
        })
        .await;
        let held = case.holds_at(&case.own, look);
        for mark in &hangs {
            fs::remove_file(mark).unwrap();
        }
        case.hears_a_key_before(&held, &case.own).await;
        let mut owner = case.core.owner().await;
        let last = wait_recovery(&mut owner, &case.project, &started, "failed").await;
        assert_eq!(last["reason"], "billing_route", "{last}");
        assert_eq!(
            told_of_the_end(&case.core).await,
            [
                "Not recovered: the program reported an API key. A start may be billed to this key.",
                "Не восстановлен: программа сообщила о ключе API. Запуск может оплачиваться по этому ключу.",
            ],
            "{look:?}: the notice says what a start can cost"
        );
        case.nobody_launched();
    }
}

/// Event: an agent comes to the limit of its account, and the plan begins a new session on the other one,
/// where a key becomes known after the question. The agent keeps its session, and one press takes it up
/// where it was. The other account is of the same client, which holds another history there, or of Codex.
async fn a_new_session_after_a_stop(next: AccountClient) {
    for look in LOOKS {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        pack_git(&case.core, true);
        // The agent's own account stays on its plan, whatever the other client names.
        let by_plan = methods(AccountClient::ClaudeCode).0;
        fs::write(case.own.home.join(CLAUDE_SIGNED_IN_WITH), by_plan).unwrap();
        let role = case.working().await;
        if next == AccountClient::Codex {
            case.other = Account::create_codex(&mut case.owner, "next").await;
            case.other.catalogue(&[SOL]);
            trust_hooks(&case.core, &case.other);
            let check = json!({"account_id": case.other.id});
            ok(&case.owner.req("account.check_sign_in", check).await);
        } else {
            let folder = case.other.home.join("projects/team-fixture");
            fs::create_dir_all(&folder).unwrap();
            let history = folder.join(format!("{}.jsonl", role.launch.session));
            fs::write(history, b"another history\n").unwrap();
        }
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        case.since_the_reading(&case.other, Now::Plan);
        let held = case.holds_at(&case.other, look);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);
        case.hears_a_key_before(&held, &case.other).await;
        let tab = case.is_held(role.terminal(), &case.other, look, 2).await;
        let session = &tab["agent"]["session"]["id"];
        assert_eq!(
            *session, role.launch.session,
            "the agent that stands: {tab}"
        );
        assert_eq!(tab["accounts"][0]["account_id"], case.own.id, "{tab}");
        // Time for another try of the plan, which asks first.
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();

        case.own.reading(&case.core, 20, now() + HOUR);
        let stood = tab["generation"].as_u64().unwrap();
        let press = json!({"session": "resume", "account_id": case.own.id});
        let pressed = role.relaunch(&mut case.owner, stood, press).await;
        assert_account(ok(&pressed), &case.own);
        assert_eq!(case.launched().session, role.launch.session);
        let tab = case.tab(role.terminal()).await;
        for word in ["last_error", "key_named_at", "key_account_id"] {
            assert_eq!(tab["agent"][word], Value::Null, "{tab}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_new_session_after_a_stop() {
    a_new_session_after_a_stop(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_new_session_in_codex_after_a_stop() {
    a_new_session_after_a_stop(AccountClient::Codex).await;
}

/// Event: an agent comes to the limit of its account, and the plan takes its session to the other one by
/// itself. A key becomes known there after the question. No person asked for this move, so nobody is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_a_move_by_the_plan() {
    for look in LOOKS {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        case.since_the_reading(&case.other, Now::Plan);
        let held = case.holds_at(&case.other, look);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);
        case.hears_a_key_before(&held, &case.other).await;
        case.is_held(role.terminal(), &case.other, look, 2).await;
        wait("the end of the move", || {
            (move_states(&case.core, role.terminal()) == ["failed"]).then_some(())
        })
        .await;
        // Time for another try of the plan, which asks first.
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
    }
}

/// Event: a lead gives its resting worker a task, and the queue starts the worker for it. Before anything
/// is stored the person is asked, as for a new agent. Beside the process nobody can be asked any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_the_start_for_a_task() {
    for look in LOOKS {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let mut lead = case.lead().await;
        let role = case.working().await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        case.since_the_reading(&case.own, Now::Plan);
        let held = case.holds_at(&case.own, look);
        let task =
            json!({"project_id": case.project, "kind": "research", "title": "Count the rows"});
        let created = lead.mutation("task.create", task, Uuid::now_v7()).await;
        let given = json!({"task_id": ok(&created)["task"]["id"], "purpose": "work",
            "to": {"kind": "role", "role_id": role.started["role"]["id"]}});
        ok(&lead.mutation("task.dispatch", given, Uuid::now_v7()).await);
        case.hears_a_key_before(&held, &case.own).await;
        if look == Look::AtTheStore {
            wait("the question to the person", || {
                let reason = "SELECT reason FROM task_dispatch_queue";
                let reason: Option<String> =
                    (case.core.db().query_row(reason, [], |row| row.get(0))).ok()?;
                (reason.as_deref() == Some("approval_pending")).then_some(())
            })
            .await;
            let args = json!({"project_id": case.project});
            let list = case.owner.req("control.approval.list", args).await;
            let cards = ok(&list)["approvals"].as_array().unwrap().clone();
            let mut tasks = cards.iter().filter(|card| card["op"] == "task.dispatch");
            let card = tasks.next().expect("the question");
            assert_eq!(card["reasons"], json!(["api_account"]), "{card}");
            assert!(tasks.next().is_none(), "asked once: {list}");
        } else {
            case.is_held(role.terminal(), &case.own, look, 2).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
    }
}

/// Event: a person starts an agent, and only then a key becomes known. The start is the person's word.
async fn a_press(client: AccountClient) {
    let mut case = Case::new(client).await;
    let role = case.working().await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], false);
    case.since_the_reading(&case.own, Now::Plan);
    let held = case.holds_at(&case.own, Look::AtTheStore);
    let args = role.args(1, json!({"session": "resume", "account_id": case.own.id}));
    let mut person = case.core.owner().await;
    let (answer, ()) = tokio::join!(
        person.mutation("agent.relaunch", args, Uuid::now_v7()),
        case.hears_a_key_before(&held, &case.own)
    );
    println!("{client:?}: {answer}");
    assert_account(ok(&answer), &case.own);
    assert_eq!(case.launched().session, role.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_no_press_claude() {
    a_press(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_no_press_codex() {
    a_press(AccountClient::Codex).await;
}

/// Event: an agent asks for a start where a key pays, and the person says yes to the key. The start goes
/// on by that yes.
async fn a_yes_to_the_key(client: AccountClient) {
    let (mut case, mut lead, role) = chosen(client, Road::Resumed, Now::Key).await;
    let args = role.args(1, json!({"session": "resume"}));
    let op = Uuid::now_v7();
    let asked = lead.mutation("agent.relaunch", args.clone(), op).await;
    assert_eq!(reasons(&asked), json!(["api_account"]), "{asked}");
    let approval = asked["error"]["details"]["approval_id"].clone();
    let yes = json!({"approval_id": approval, "decision": "approve"});
    ok(&case.owner.req("control.approval.decide", yes).await);
    lead.id += 1;
    let again = json!({"t": "req", "id": lead.id, "op": "agent.relaunch", "op_id": op,
        "approval": {"approval_id": approval}, "args": args});
    lead.send(&again).await;
    let started = lead.read().await;
    println!("{client:?}: {started}");
    assert_account(ok(&started), &case.own);
    assert_eq!(case.launched().session, role.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_look_holds_no_start_whose_key_the_person_allowed_claude() {
    a_yes_to_the_key(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_look_holds_no_start_whose_key_the_person_allowed_codex() {
    a_yes_to_the_key(AccountClient::Codex).await;
}

/// Event: the client says nothing, an agent asks for a start and the person allows it although nobody
/// knows who pays. Then the client names a key. The yes was to no key, so nobody is started, and the
/// agent that has stopped for it says why.
async fn a_yes_to_an_unknown_payer(client: AccountClient) {
    for look in LOOKS {
        let road = Road::InNoPlanResumed;
        let (mut case, mut lead, role) = chosen(client, road, Now::Silent).await;
        let args = role.args(1, json!({"session": "resume"}));
        let op = Uuid::now_v7();
        let asked = lead.mutation("agent.relaunch", args.clone(), op).await;
        assert_eq!(reasons(&asked), json!(["payer_unknown"]), "{asked}");
        let approval = asked["error"]["details"]["approval_id"].clone();
        let yes = json!({"approval_id": approval, "decision": "approve"});
        ok(&case.owner.req("control.approval.decide", yes).await);
        let held = case.holds_at(&case.own, look);
        lead.id += 1;
        let again = json!({"t": "req", "id": lead.id, "op": "agent.relaunch", "op_id": op,
            "approval": {"approval_id": approval}, "args": args});
        lead.send(&again).await;
        case.hears_a_key_before(&held, &case.own).await;
        let answer = lead.read().await;
        println!("{client:?}, {look:?}: {answer}");
        assert_eq!(answer["error"]["code"], "metered_target", "{answer}");
        case.is_held(role.terminal(), &case.own, look, 2).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_claude() {
    a_yes_to_an_unknown_payer(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_codex() {
    a_yes_to_an_unknown_payer(AccountClient::Codex).await;
}

/// The account's sign-in as the windows get it, and when it was checked by what is stored.
async fn checked(case: &Case) -> (Value, i64) {
    let mut window = case.core.owner().await;
    let listed = window.req("account.list", json!({})).await;
    let accounts = ok(&listed)["accounts"].as_array().unwrap();
    let own = accounts.iter().find(|one| one["id"] == json!(case.own.id));
    let stored = "SELECT json_extract(sign_in, '$.checked_at') FROM accounts WHERE id = ?1";
    let stored: String = (case.core.db())
        .query_row(stored, [&case.own.id], |row| row.get(0))
        .unwrap();
    (own.unwrap()["sign_in"].clone(), parse_time(&stored))
}

/// Event: a key held an agent, and then the client names the subscription again. Until that check the
/// account shows none that is newer than the key. After it the account shows its time. What is stored of
/// Claude Code is older all the same, so no start takes the account for one that was just checked.
async fn a_newer_check(client: AccountClient) {
    let (case, mut lead, role) = chosen(client, Road::Resumed, Now::Plan).await;
    let look = Look::AtTheStore;
    let held = case.holds_at(&case.own, look);
    let (_, ()) = tokio::join!(
        asks_for(&case, &mut lead, &role, Road::Resumed),
        case.hears_a_key_before(&held, &case.own)
    );
    let tab = case.is_held(role.terminal(), &case.own, look, 2).await;
    let named = parse_time(tab["agent"]["key_named_at"].as_str().unwrap());
    let (by_plan, keys) = methods(client);
    let (shown, before) = checked(&case).await;
    assert_eq!(shown["method"], keys[0], "{shown}");
    assert!(
        parse_time(shown["checked_at"].as_str().unwrap()) <= named,
        "nothing newer than the key: {shown}"
    );

    case.hears_the_plan(&case.own).await;
    let (shown, stored) = checked(&case).await;
    println!("{client:?}: {shown}, stored {stored}, the key {named}");
    assert_eq!(shown["method"], by_plan, "{shown}");
    assert!(
        parse_time(shown["checked_at"].as_str().unwrap()) > named,
        "the account does not show the newer check: {shown}"
    );
    if client == AccountClient::ClaudeCode {
        assert_eq!(stored, before, "only the view is newer");
    }
    // The tab still tells of the check that named the key.
    let tab = case.tab(role.terminal()).await;
    assert_eq!(tab["agent"]["last_error"], "payer_key", "{tab}");
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_shows_when_its_client_named_the_plan_again_claude() {
    a_newer_check(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_shows_when_its_client_named_the_plan_again_codex() {
    a_newer_check(AccountClient::Codex).await;
}

/// Event: the client has named the plan again after a key, and then the person's settings file cannot be
/// read. The check of the account asks nobody then and says so, though the account shows a newer time
/// than the stored one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_beside_unreadable_settings_says_so_after_the_plan_was_named_again() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    case.since_the_reading(&case.own, Now::Plan);
    case.hears_a_key(&case.own).await;
    case.hears_the_plan(&case.own).await;
    let (shown, stored) = checked(&case).await;
    assert!(parse_time(shown["checked_at"].as_str().unwrap()) > stored);
    fs::write(case.own.home.join("settings.json"), "{").unwrap();
    let args = json!({"account_id": case.own.id});
    let answer = case.owner.req("account.check_sign_in", args).await;
    let settings = &ok(&answer)["settings"];
    assert_eq!(
        settings["reason"], "unreadable",
        "the reason is lost: {answer}"
    );
}

/// Event: a person checks an account, its client names a key, and the settings file becomes unreadable
/// while the client answers. The check has its answer, so it does not say that the file kept it from asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_names_a_key_blames_no_settings_that_became_unreadable_meanwhile() {
    let case = Case::new(AccountClient::ClaudeCode).await;
    let key = methods(AccountClient::ClaudeCode).1[0];
    says(&case, &case.own, key);
    let hangs = case.own.home.join(HANGS);
    fs::write(&hangs, "").unwrap();
    let before = questions(&case.own);
    let mut window = case.core.owner().await;
    let args = json!({"account_id": case.own.id});
    let meanwhile = async {
        wait("the question who is signed in", || {
            (questions(&case.own) > before).then_some(())
        })
        .await;
        fs::write(case.own.home.join("settings.json"), "{").unwrap();
        fs::remove_file(&hangs).unwrap();
    };
    let (answer, ()) = tokio::join!(window.req("account.check_sign_in", args), meanwhile);
    let checked = ok(&answer);
    assert_eq!(checked["account"]["sign_in"]["method"], key, "{answer}");
    assert_eq!(
        checked["settings"],
        Value::Null,
        "the check had its answer: {answer}"
    );
}

/// Event: adehq is opened again, the client names the plan, and a key becomes known before the agent has
/// started. The row says why where it is still there, and the tab says it at both looks.
async fn a_return(client: AccountClient) {
    for look in LOOKS {
        let mut case = Case::of_a_window(client).await;
        let agent = Resting::new(&case, "worker", &case.own).await;
        let _window = case.closes().await;
        case.since_the_reading(&case.own, Now::Plan);
        says(&case, &case.own, methods(client).0);
        let before = questions(&case.own);
        fs::write(case.own.home.join(HANGS), "").unwrap();
        case.core.restart();
        wait("the question at the opening", || {
            (questions(&case.own) > before).then_some(())
        })
        .await;
        let held = case.holds_at(&case.own, look);
        fs::remove_file(case.own.home.join(HANGS)).unwrap();
        case.hears_a_key_before(&held, &case.own).await;
        case.is_held(&agent.started["terminal"], &case.own, look, 2)
            .await;
        let mut owner = case.core.owner().await;
        if look == Look::AtTheStore {
            assert_eq!(agent.line(&case.core).await, "unavailable", "{client:?}");
            let row = agent.row(&mut owner).await.expect("its row");
            assert_eq!(row["reason"], "key", "{row}");
        } else {
            agent.waits_no_more(&mut owner).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_an_agent_of_a_reopened_window_claude() {
    a_return(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_before_the_last_look_holds_an_agent_of_a_reopened_window_codex() {
    a_return(AccountClient::Codex).await;
}

/// Event: an agent works on an account whose client has named a key, the person closes adehq and takes
/// the close back. That is no answer to who pays, so the agent stands and its tab says why. One press
/// starts it.
async fn a_close_taken_back(client: AccountClient) {
    let case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    case.since_the_reading(&case.own, Now::Plan);
    case.hears_a_key(&case.own).await;
    let mut window = case.closes().await;
    ok(&window.req("core.cancel_window_close", json!({})).await);
    let terminal = &agent.started["terminal"];
    case.is_held(terminal, &case.own, Look::AtTheStore, 2).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    case.nobody_launched();
    let press = agent.is_pressed(&case, &case.own, Some("key")).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_taken_back_starts_no_agent_where_a_key_is_named_claude() {
    a_close_taken_back(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_taken_back_starts_no_agent_where_a_key_is_named_codex() {
    a_close_taken_back(AccountClient::Codex).await;
}

/// Event: the same close on an account that costs money by the person's own word. A key says nothing new
/// there, and the agent goes on as before.
async fn a_close_taken_back_where_the_person_pays(client: AccountClient) {
    let key = methods(client).1[0];
    for row in [
        ("api_key", "none", Some(key)),
        ("subscription", "possible", Some(key)),
    ] {
        let case = Case::of_a_window(client).await;
        let agent = Resting::new(&case, "worker", &case.own).await;
        case.since_the_reading(&case.own, Now::Plan);
        case.hears_a_key(&case.own).await;
        stands(&case.core, &case.own, row);
        let mut window = case.closes().await;
        ok(&window.req("core.cancel_window_close", json!({})).await);
        println!("{client:?}, {row:?}");
        case.come_back(&[&agent]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_look_holds_no_agent_where_the_person_pays_claude() {
    a_close_taken_back_where_the_person_pays(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_look_holds_no_agent_where_the_person_pays_codex() {
    a_close_taken_back_where_the_person_pays(AccountClient::Codex).await;
}
