//! The owner's answer reaches a role whose command has already ended (control.md 5.2): as one
//! letter, or as the answer of the command that still waits, and never both.
//!
//! The command is a connection of the role's capability, as `ade` holds one for its whole run.
//! Dropping it is the shell that cuts the command off.

use super::*;

struct Team {
    owner: Client,
    project: String,
    account: String,
    pm: Value,
    launch: Launch,
    peer: Client,
    /// Last, so it stops once the connections above have closed.
    core: Core,
}

impl Team {
    async fn new() -> Self {
        Self::on(Core::start_with_claude_managed_settings(
            SAFE_CLAUDE_MANAGED_SETTINGS,
        ))
        .await
    }

    async fn on(core: Core) -> Self {
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        let (pm, launch) = core
            .launch(&mut owner, &project, &account, "pm", "pm")
            .await;
        let peer = verified_claude(&core, &pm["terminal"], &launch, false).await;
        Self {
            core,
            owner,
            project,
            account,
            pm,
            launch,
            peer,
        }
    }

    fn role(&self) -> &str {
        self.pm["role"]["id"].as_str().unwrap()
    }

    fn lead(&self, key: &str) -> Value {
        lead(&self.project, &self.account, key)
    }

    /// A command of the PM that asked for a new lead and was told that the owner decides.
    async fn asks(&self, key: &str) -> (Client, String) {
        asks(&self.core, &self.launch, &self.lead(key)).await
    }

    async fn decides(&mut self, approval: &str, decision: &str) -> Value {
        decides(&mut self.owner, approval, decision).await
    }

    async fn state(&mut self, event: &str, payload: Value, state: &str) {
        let mut payload = payload;
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        hook(&mut self.peer, &self.pm["terminal"], event, payload).await;
        wait(state, || {
            (adapter(&self.core, &self.pm["terminal"])?["binding"]["state"] == state).then_some(())
        })
        .await;
    }

    async fn works(&mut self) {
        self.state("UserPromptSubmit", json!({"prompt":"go"}), "running")
            .await;
    }

    async fn told(&self, count: usize) -> Vec<String> {
        told(&self.core, self.role(), count).await
    }

    async fn silent(&self) {
        silent(&self.core, self.role()).await;
    }
}

fn lead(project: &str, account: &str, key: &str) -> Value {
    json!({"project_id":project, "role":{"key":key,"title":key}, "client":"claude_code",
        "account_id":account, "cwd":{"kind":"project"}, "control":{"set":"lead"}})
}

async fn asks(core: &Core, launch: &Launch, args: &Value) -> (Client, String) {
    let (mut command, _) = core.capability(launch).await;
    let reply = command
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(reply["error"]["code"], "approval_required", "{reply}");
    let approval = reply["error"]["details"]["approval_id"].as_str().unwrap();
    (command, approval.into())
}

/// The shell cuts off the command that connected last, and the core has let its connection go. A
/// press right after the drop alone may still find it open, and then says nothing of a letter.
async fn cut_off(core: &Core, command: Client) {
    let service = core.service();
    let newest = (0..256).rfind(|id| service.hub.is_open(*id)).unwrap();
    drop(command);
    wait("the core to see the command go", || {
        (!service.hub.is_open(newest)).then_some(())
    })
    .await;
}

async fn decides(owner: &mut Client, approval: &str, decision: &str) -> Value {
    ok(&owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":decision}),
        )
        .await)
    .clone()
}

/// The request once more, with the approval that the command was given.
async fn comes_back(command: &mut Client, args: &Value, approval: &str) -> Value {
    command.id += 1;
    let request = json!({"t":"req","id":command.id,"op":"agent.start","args":args,
        "op_id":Uuid::now_v7(), "approval":{"approval_id":approval}});
    command.send(&request).await;
    command.read().await
}

/// Starts the wait of a command and leaves its answer on the way.
async fn waits(command: &mut Client, approval: &str, line: Option<&str>) {
    command.id += 1;
    let mut args = json!({"approval_id":approval,"wait_ms":60_000});
    if let Some(line) = line {
        args["command"] = json!(line);
    }
    let request = json!({"t":"req","id":command.id,"op":"control.approval.wait","args":args});
    command.send(&request).await;
}

/// The core's own notes to the role, oldest first.
fn letters(core: &Core, role: &str) -> Vec<String> {
    let db = core.db();
    let mut query = db
        .prepare(
            "SELECT text FROM messages WHERE to_role_id = ?1 AND kind = 'note'
             AND json_extract(from_actor, '$.kind') = 'core' ORDER BY id",
        )
        .unwrap();
    let rows = query.query_map([role], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

async fn told(core: &Core, role: &str, count: usize) -> Vec<String> {
    wait("the letter", || {
        let letters = letters(core, role);
        (letters.len() >= count).then_some(())
    })
    .await;
    let letters = letters(core, role);
    assert_eq!(letters.len(), count, "{letters:?}");
    letters
}

async fn silent(core: &Core, role: &str) {
    tokio::time::sleep(Duration::from_millis(500)).await;
    let letters = letters(core, role);
    assert!(letters.is_empty(), "{letters:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_command_is_told_of_the_yes_in_one_letter_and_its_repeat_asks_nothing_again() {
    let mut team = Team::new().await;
    let args = team.lead("lead");
    let (command, approval) = team.asks("lead").await;
    drop(command);
    team.decides(&approval, "approve").await;

    let letter = team.told(1).await.remove(0);
    assert!(
        letter.starts_with("The owner allowed your request: agent.start (lead)."),
        "{letter}"
    );
    assert!(letter.contains("A changed text or brief is a new request"));
    assert!(letter.contains("Run exactly the same command again."));

    let (mut again, same) = team.asks("lead").await;
    assert_eq!(same, approval, "no second card");
    let started = comes_back(&mut again, &args, &approval).await;
    assert_eq!(ok(&started)["role"]["key"], "lead");
    last_launch(&team.core);
    let cards = team.owner.req("control.approval.list", json!({})).await;
    assert_eq!(ok(&cards)["approvals"].as_array().unwrap().len(), 1);
    drop(again);
    tokio::time::sleep(Duration::from_millis(500)).await;
    team.told(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_command_is_told_of_the_no_in_one_letter() {
    let mut team = Team::new().await;
    let (command, approval) = team.asks("lead").await;
    drop(command);
    team.decides(&approval, "deny").await;

    let letter = team.told(1).await.remove(0);
    assert!(
        letter.starts_with("The owner did not allow your request: agent.start (lead)."),
        "{letter}"
    );
    assert!(letter.contains("unless the owner asks you to"), "{letter}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_that_still_waits_gets_the_answer_and_no_letter() {
    let mut team = Team::new().await;
    for (key, decision, state) in [("yes", "approve", "approved"), ("no", "deny", "denied")] {
        let args = team.lead(key);
        let (mut command, approval) = team.asks(key).await;
        waits(&mut command, &approval, None).await;
        let decided = team.decides(&approval, decision).await;
        assert!(decided.get("letter").is_none(), "{decided}");
        assert_eq!(ok(&command.read().await)["approval"]["state"], state);
        team.silent().await;
        let answer = comes_back(&mut command, &args, &approval).await;
        if decision == "approve" {
            ok(&answer);
            last_launch(&team.core);
        } else {
            assert_eq!(answer["error"]["details"]["reason"], "denied", "{answer}");
        }
        drop(command);
        team.silent().await;
    }
}

/// The moment of the press, held still: the answer is there, and the command has not come back for
/// it yet. From here it either dies, and the letter goes, or comes back, and none does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_cut_off_at_the_press_gets_the_letter_or_the_answer_and_never_both() {
    let mut team = Team::new().await;
    let (command, approval) = team.asks("dies").await;
    team.decides(&approval, "approve").await;
    team.silent().await;
    drop(command);
    team.told(1).await;

    let args = team.lead("returns");
    let (mut command, approval) = team.asks("returns").await;
    team.decides(&approval, "approve").await;
    ok(&comes_back(&mut command, &args, &approval).await);
    drop(command);
    tokio::time::sleep(Duration::from_millis(500)).await;
    team.told(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_run_again_before_the_answer_gets_it_and_no_letter() {
    let mut team = Team::new().await;
    let args = team.lead("lead");
    let (first, approval) = team.asks("lead").await;
    drop(first);
    let (mut again, same) = team.asks("lead").await;
    assert_eq!(same, approval);
    waits(&mut again, &approval, None).await;
    let decided = team.decides(&approval, "approve").await;
    assert!(decided.get("letter").is_none(), "{decided}");
    assert_eq!(ok(&again.read().await)["approval"]["state"], "approved");
    ok(&comes_back(&mut again, &args, &approval).await);
    last_launch(&team.core);
    drop(again);
    team.silent().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_expires_unused_is_told_once() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "approval_pending_ms = 4000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::on(core).await;
    let args = team.lead("used");
    let (mut used, approval) = team.asks("used").await;
    team.decides(&approval, "approve").await;
    ok(&comes_back(&mut used, &args, &approval).await);
    let (command, approval) = team.asks("unused").await;
    drop(command);
    team.decides(&approval, "approve").await;

    let letters = team.told(2).await;
    assert!(
        letters[1].starts_with("The owner's yes for agent.start (unused) expired unused."),
        "{letters:?}"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_restart_between_the_answer_and_the_letter_still_tells_once() {
    let mut team = Team::new().await;
    // The command is still there at the press, so the core has not written yet.
    let (_command, approval) = team.asks("lead").await;
    team.decides(&approval, "approve").await;
    team.silent().await;
    let role = team.role().to_owned();
    team.core.restart();
    told(&team.core, &role, 1).await;
    team.core.restart();
    told(&team.core, &role, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_requests_of_one_agent_get_a_letter_each() {
    let mut team = Team::new().await;
    let (first, one) = team.asks("lead-a").await;
    let (second, two) = team.asks("lead-b").await;
    cut_off(&team.core, second).await;
    cut_off(&team.core, first).await;
    team.decides(&one, "approve").await;
    team.decides(&two, "deny").await;

    let letters = team.told(2).await;
    assert!(letters[0].contains("allowed your request: agent.start (lead-a)"));
    assert!(letters[1].contains("did not allow your request: agent.start (lead-b)"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_letter_quotes_the_command_of_the_wait() {
    let mut team = Team::new().await;
    let cut = format!("ade agent start c --why '{}…", "x".repeat(100));
    let lines = [
        "ade agent start a --brief brief.md",
        "ade agent start b --brief -",
        cut.as_str(),
    ];
    for (key, line) in ["a", "b", "c"].into_iter().zip(lines) {
        let (mut command, approval) = team.asks(key).await;
        waits(&mut command, &approval, Some(line)).await;
        // The wait is at the core once a later request of the same connection is answered.
        command.id += 1;
        let after = json!({"t":"req","id":command.id,"op":"control.context","args":{}});
        command.send(&after).await;
        assert_eq!(ok(&command.read().await)["principal"]["kind"], "role");
        cut_off(&team.core, command).await;
        team.decides(&approval, "approve").await;
    }

    let letters = team.told(3).await;
    assert!(letters[0].contains(&format!("Run exactly this command again:\n{}\n", lines[0])));
    assert!(letters[1].contains("with the same brief on standard input"));
    assert!(letters[2].contains("the same command with the same brief"));
    assert!(letters[2].contains(&cut));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_decision_says_how_the_agent_comes_to_read_the_letter() {
    let mut team = Team::new().await;
    let mut asked = Vec::new();
    for key in ["woken", "unwoken", "later", "stopped"] {
        let (command, approval) = team.asks(key).await;
        cut_off(&team.core, command).await;
        asked.push(approval);
    }

    team.works().await;
    let decided = team.decides(&asked[0], "approve").await;
    assert_eq!(decided["letter"], "woken", "{decided}");

    team.state("Stop", json!({}), "waiting_input").await;
    let decided = team.decides(&asked[1], "approve").await;
    assert_eq!(decided["letter"], "unwoken", "{decided}");

    team.works().await;
    team.state(
        "PermissionRequest",
        json!({"tool_name":"Bash","tool_input":{}}),
        "waiting_approval",
    )
    .await;
    let decided = team.decides(&asked[2], "approve").await;
    assert_eq!(decided["letter"], "later", "{decided}");

    let target = stop(&team.pm);
    ok(&team
        .owner
        .mutation("agent.stop", target, Uuid::now_v7())
        .await);
    let decided = team.decides(&asked[3], "approve").await;
    assert_eq!(decided["letter"], "stopped", "{decided}");

    // Told at its next start.
    let again = json!({"project_id":team.project, "role":{"key":"pm","title":"pm"},
        "client":"claude_code", "account_id":team.account, "cwd":{"kind":"project"},
        "control":{"set":"pm"}});
    ok(&team
        .owner
        .mutation("agent.start", again, Uuid::now_v7())
        .await);
    let next = last_launch_of(&team.core, "stopped");
    let (mut role, _) = team.core.capability(&next).await;
    let inbox = role.req("mail.inbox", json!({})).await;
    let texts = ok(&inbox)["messages"].to_string();
    assert!(
        texts.contains("allowed your request: agent.start (stopped)"),
        "{texts}"
    );
}

fn last_launch_of(core: &Core, what: &str) -> Launch {
    core.launches
        .recv_timeout(BOUND)
        .unwrap_or_else(|_| panic!("the {what} agent started again"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_agent_that_stands_idle_is_not_woken_by_the_letter() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = core.account(&mut owner).await;
    let codex = Account::create_codex(&mut owner, "codex-one").await;
    codex.catalogue(&["gpt-6.2-sol"]);
    let started = owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":"pm","title":"pm"}, "client":"codex",
                "account_id":codex.id, "model":"gpt-6.2-sol", "effort":"high",
                "cwd":{"kind":"project"}, "control":{"set":"pm"}, "prompt":"Fixture brief"}),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&started).clone();
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&codex, &launch);
    prove_codex(&core, &started["terminal"], &launch, false).await;
    let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", launch.session);
    let rollout = codex.home.join("sessions/2026/12/18").join(name);
    for (event, state) in [
        ("task_started", "running"),
        ("task_complete", "waiting_input"),
    ] {
        let row = json!({"type": "event_msg", "timestamp": timestamp(now()),
            "payload": {"type": event, "turn_id": "turn"}});
        let text = format!("{}{row}\n", fs::read_to_string(&rollout).unwrap());
        fs::write(&rollout, text).unwrap();
        wait(state, || {
            (adapter(&core, &started["terminal"])?["binding"]["state"] == state).then_some(())
        })
        .await;
    }

    let (command, approval) = asks(&core, &launch, &lead(&project, &claude, "lead")).await;
    cut_off(&core, command).await;
    let decided = decides(&mut owner, &approval, "approve").await;
    assert_eq!(decided["letter"], "unwoken", "{decided}");
    told(&core, started["role"]["id"].as_str().unwrap(), 1).await;
}

/// A second writer holds the database: the core still reads, and its inserts are refused.
fn holds(core: &Core) -> Connection {
    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    held
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_the_store_refuses_is_not_claimed_and_arrives_once_the_store_writes_again() {
    let mut team = Team::new().await;
    let (command, approval) = team.asks("lead").await;
    cut_off(&team.core, command).await;
    let held = holds(&team.core);
    let decided = team.decides(&approval, "approve").await;
    assert!(decided.get("letter").is_none(), "{decided}");
    team.silent().await;
    held.execute_batch("ROLLBACK;").unwrap();
    team.told(1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_whose_letter_was_never_written_is_told_once_that_it_expired() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "approval_pending_ms = 4000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::on(core).await;
    let (command, approval) = team.asks("lead").await;
    cut_off(&team.core, command).await;
    let held = holds(&team.core);
    team.decides(&approval, "approve").await;
    // Past the end of the yes.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    team.silent().await;
    held.execute_batch("ROLLBACK;").unwrap();
    let letter = team.told(1).await.remove(0);
    assert!(
        letter.starts_with("The owner's yes for agent.start (lead) expired unused."),
        "{letter}"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(1).await;
}

/// Event: another program held the database at the press and lets go once the yes has ended, and
/// the mail tick gets the store before the timer of that end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tick_before_the_timer_of_an_ended_yes_tells_only_that_it_expired() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "approval_pending_ms = 4000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::on(core).await;
    let (command, approval) = team.asks("lead").await;
    let held = holds(&team.core);
    drop(command);
    team.decides(&approval, "approve").await;
    wait("the refused letter", || {
        (traced(&team.core, "approval.letter_failed") > 0).then_some(())
    })
    .await;
    let service = team.core.service();
    let seen = {
        let shared = service.store_handle().unwrap();
        // Neither the timer nor the mail tick passes while the core's store is held here.
        let store = shared.lock().unwrap();
        held.execute_batch("ROLLBACK;").unwrap();
        // Past the end of the yes.
        std::thread::sleep(Duration::from_millis(4500));
        service.approvals.retry(&service, &store);
        letters(&team.core, team.role())
    };
    assert_eq!(seen.len(), 1, "{seen:?}");
    let expired = "The owner's yes for agent.start (lead) expired unused.";
    assert!(seen[0].starts_with(expired), "{seen:?}");
    // The timer passes now, and has nothing left to tell.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(1).await;
}

/// How often the core has traced this so far.
fn traced(core: &Core, marker: &str) -> usize {
    let trace = core.trace.0.lock().unwrap();
    let is_it = |stage: &Stage| matches!(stage, Stage::Core(seen) if *seen == marker);
    trace.iter().filter(|event| is_it(&event.stage)).count()
}

/// Event: another program holds the database for seconds while two letters are owed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_store_is_tried_with_one_letter_and_at_the_stop_with_all() {
    let mut team = Team::new().await;
    let (first, one) = team.asks("first").await;
    let (second, two) = team.asks("second").await;
    cut_off(&team.core, second).await;
    cut_off(&team.core, first).await;
    let held = holds(&team.core);
    let shared = team.core.service().store_handle().unwrap();
    let waits = shared.lock().unwrap().note_waits();
    team.decides(&one, "approve").await;
    team.decides(&two, "approve").await;
    say("old case, first", 0, &waits);
    say("old case, second", 1, &waits);
    let service = team.core.service();
    {
        let shared = service.store_handle().unwrap();
        // The mail tick cannot post beside this one while the core's store is held here.
        let store = shared.lock().unwrap();
        let before = traced(&team.core, "approval.letter_failed");
        service.approvals.retry(&service, &store);
        let tried = traced(&team.core, "approval.letter_failed") - before;
        assert_eq!(tried, 1, "the tick");
    }
    // The core's stop takes the store itself. Only its pass traces a letter as lost.
    service.approvals.stopping(&service);
    assert_eq!(traced(&team.core, "approval.letter_lost"), 2, "the stop");
    held.execute_batch("ROLLBACK;").unwrap();
    let letters = team.told(2).await;
    assert!(letters[0].contains("agent.start (first)"), "{letters:?}");
    assert!(letters[1].contains("agent.start (second)"), "{letters:?}");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_that_fails_by_itself_does_not_hold_back_the_next() {
    let mut team = Team::new().await;
    // The store takes every row but the first letter's.
    let changes = |core: &Core, sql: &str| {
        let shared = core.service().store_handle().unwrap();
        let _held = shared.lock().unwrap();
        core.db().execute_batch(sql).unwrap();
    };
    changes(
        &team.core,
        "CREATE TRIGGER refused BEFORE INSERT ON messages WHEN NEW.text LIKE '%(first)%'
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let (first, one) = team.asks("first").await;
    let (second, two) = team.asks("second").await;
    cut_off(&team.core, second).await;
    cut_off(&team.core, first).await;
    team.decides(&one, "approve").await;
    team.decides(&two, "approve").await;

    let letters = team.told(1).await;
    assert!(letters[0].contains("agent.start (second)"), "{letters:?}");
    changes(&team.core, "DROP TRIGGER refused;");
    let letters = team.told(2).await;
    assert!(letters[1].contains("agent.start (first)"), "{letters:?}");
}

/// Six ticks of the mail fall due in it.
const TICKS_FALL_DUE: Duration = Duration::from_secs(3);

/// A tab looks at its agent every 250 ms.
const FOUR_LOOKS: Duration = Duration::from_secs(1);

/// How long a press may take while another program holds the database. Three writes can each wait
/// for that program before the answer, 250 ms at a time: the mail pass that has the core's store,
/// one pass of a tab that owes a write, and the press's own letter. The bound is four times those
/// 750 ms, for a machine that does not run the core's threads at once.
const PRESS_BOUND: Duration = Duration::from_secs(3);

/// Says how long a press took past the harness, which keeps back what the print macros write.
fn say_press(took: Duration) {
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("a press beside a held store took {took:?}\n"),
    );
}

/// When the core has traced this, oldest first.
fn traces(core: &Core, marker: &str) -> Vec<Duration> {
    let trace = core.trace.0.lock().unwrap();
    let is_it = |stage: &Stage| matches!(stage, Stage::Core(seen) if *seen == marker);
    let seen = trace.iter().filter(|event| is_it(&event.stage));
    seen.map(|event| event.at).collect()
}

impl Team {
    /// The tab owes the database nothing: it has stored how far it read, and nobody has written for
    /// four of its looks. That is enough, since a look writes only what has changed. The end of the
    /// transcript is no sign of it: the fixture's second line names no usage, so the reader stops
    /// before it for good.
    async fn tab_is_through(&self) {
        let length = fs::metadata(transcript(&self.launch)).unwrap().len();
        let cursor = "SELECT read_bytes FROM adapter_cursors WHERE terminal_id = ?1";
        let id = self.pm["terminal"]["id"].as_str();
        let db = self.core.db();
        let until = Instant::now() + BOUND;
        let (mut last, mut since) = (None, Instant::now());
        loop {
            let read: rusqlite::Result<i64> = db.query_row(cursor, [id], |row| row.get(0));
            // It changes with each commit of another connection.
            let version: i64 = db
                .query_row("PRAGMA data_version", [], |row| row.get(0))
                .unwrap();
            if last.replace(version) != Some(version) {
                since = Instant::now();
            }
            let quiet = since.elapsed();
            if quiet >= FOUR_LOOKS && read.as_ref().is_ok_and(|read| *read > 0) {
                return;
            }
            assert!(
                Instant::now() < until,
                "the tab stored {read:?} of {length} bytes, and nobody wrote for {quiet:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Both letters were still owed, and come once each, in the order of their requests.
    async fn told_both_once(&self) {
        self.told(2).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let letters = self.told(2).await;
        assert!(letters[0].contains("agent.start (first)"), "{letters:?}");
        assert!(letters[1].contains("agent.start (second)"), "{letters:?}");
    }
}

/// Probe: the press of this number, step by step, and every wait of the core's connection beside it.
fn say(case: &str, press: usize, waits: &crate::store::NotedWaits) {
    let steps = crate::press_log::steps();
    let nth = |name: &str| {
        let mut seen = (0..steps.len()).filter(|at| steps[*at].1 == name);
        seen.nth(press).unwrap()
    };
    let (sent, read) = (nth("sent"), nth("read"));
    let (pressed, answered) = (steps[sent].0, steps[read].0);
    let since = |at: Instant| {
        let early = pressed.saturating_duration_since(at).as_millis();
        i128::try_from(at.saturating_duration_since(pressed).as_millis()).unwrap()
            - i128::try_from(early).unwrap()
    };
    let way: Vec<_> = steps[sent..=read]
        .iter()
        .map(|(at, step)| format!("{step} {}", since(*at)))
        .collect();
    let mut line = format!(
        "\nPROBE {case} press {} ms: {}",
        since(answered),
        way.join(", ")
    );
    for wait in waits.lock().unwrap().iter() {
        if wait.to <= pressed || wait.from >= answered {
            continue;
        }
        let by = wait.by.to_string();
        let has = |part: &str| by.contains(part);
        let who = if has("Approvals::decide") || has("Approvals>::decide") {
            "press"
        } else if has("mail_tick") && has("approvals") {
            "mail pass, letter"
        } else if has("mail_tick") {
            "mail pass"
        } else if has("store_cursor") {
            "tab pass, cursor"
        } else {
            "other"
        };
        let mut names: Vec<&str> = Vec::new();
        for frame in by.lines().filter(|line| line.contains("ade_core::")) {
            let name = frame.rsplit("ade_core::").next().unwrap();
            let own = !name.contains("note_waits")
                && !name.contains("lock_waiter")
                && !name.contains("closure");
            if own && !names.contains(&name) && names.len() < 8 {
                names.push(name);
            }
        }
        let sleeps: Vec<_> = wait
            .sleeps
            .iter()
            .map(|(asked, real)| format!("{asked}:{}", real.as_millis()))
            .collect();
        let asked: u64 = wait.sleeps.iter().map(|(asked, _)| asked).sum();
        let slept: Duration = wait.sleeps.iter().map(|(_, real)| real).sum();
        line += &format!(
            "\nPROBE-WAIT {case} {who} from {} to {}: {} ms for {asked} asked, {} sleeps took {} ms, processor {} us [{}] {}",
            since(wait.from),
            since(wait.to),
            wait.to.duration_since(wait.from).as_millis(),
            wait.sleeps.len(),
            slept.as_millis(),
            wait.cpu.1 - wait.cpu.0,
            sleeps.join(" "),
            names.join(" < "),
        );
    }
    line.push('\n');
    std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes()).unwrap();
}

/// Event: another program holds the database for seconds, and a person presses a button.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_store_gathers_no_mail_passes_before_a_press() {
    let mut team = Team::new().await;
    let (first, one) = team.asks("first").await;
    let (second, two) = team.asks("second").await;
    cut_off(&team.core, second).await;
    cut_off(&team.core, first).await;
    team.tab_is_through().await;
    let held = holds(&team.core);
    let decided = team.decides(&one, "approve").await;
    assert!(decided.get("letter").is_none(), "{decided}");
    let service = team.core.service();
    let shared = service.store_handle().unwrap();
    let waits = shared.lock().unwrap().note_waits();

    // The case has the core's store in the place of a pass that waits for the other program, and
    // counts the passes that queued up behind it. They are told apart from later ones because the
    // letter is refused at once: each needs no more than a moment.
    let before = {
        let _store = shared.lock().unwrap();
        thread::sleep(TICKS_FALL_DUE);
        held.execute_batch(
            "CREATE TRIGGER refused BEFORE INSERT ON messages WHEN NEW.text LIKE '%(first)%'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;
             COMMIT;",
        )
        .unwrap();
        traced(&team.core, "approval.letter_failed")
    };
    wait("the pass that stood before the store", || {
        (traced(&team.core, "approval.letter_failed") > before).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let tries = traces(&team.core, "approval.letter_failed").split_off(before);
    let at_once = |at: &&Duration| **at - tries[0] < Duration::from_millis(250);
    let at_once = tries.iter().filter(at_once).count();
    // The one that waited, and the tick that can fall due beside it.
    assert!(at_once <= 2, "{at_once} passes stood before the store");

    // The other program has the database again, and the press meets the passes that fell due.
    held.execute_batch("BEGIN IMMEDIATE; DROP TRIGGER refused;")
        .unwrap();
    let (locked, has_it) = tokio::sync::oneshot::channel();
    let pass = tokio::task::spawn_blocking(move || {
        let _store = shared.lock().unwrap();
        locked.send(()).unwrap();
        thread::sleep(TICKS_FALL_DUE);
        Instant::now()
    });
    has_it.await.unwrap();
    let decided = team.decides(&two, "approve").await;
    let took = Instant::now().saturating_duration_since(pass.await.unwrap());
    say_press(took);
    say("count", 1, &waits);
    assert!(took < PRESS_BOUND, "the press took {took:?}");
    assert!(decided.get("letter").is_none(), "{decided}");
    team.silent().await;

    held.execute_batch("COMMIT;").unwrap();
    team.told_both_once().await;
}

/// Event: the same, as the person feels it. Only the other program holds the database here, the
/// case takes no lock of the core, and the clock runs from before the press to its answer. This
/// holds the bound of the answer; that passes do not queue up is held by the case above and by the
/// one of the timer, since a fast machine can answer in time in spite of a queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_is_answered_in_time_while_another_program_holds_the_store() {
    let mut team = Team::new().await;
    let (first, one) = team.asks("first").await;
    let (second, two) = team.asks("second").await;
    cut_off(&team.core, second).await;
    cut_off(&team.core, first).await;
    team.tab_is_through().await;
    let held = holds(&team.core);
    let shared = team.core.service().store_handle().unwrap();
    let waits = shared.lock().unwrap().note_waits();
    // Its letter is owed from here on, so each pass of the mail waits for the other program.
    team.decides(&one, "approve").await;
    tokio::time::sleep(TICKS_FALL_DUE).await;
    let pressed = Instant::now();
    let decided = team.decides(&two, "approve").await;
    let took = pressed.elapsed();
    say_press(took);
    say("timed", 1, &waits);
    assert!(took < PRESS_BOUND, "the press took {took:?}");
    assert!(decided.get("letter").is_none(), "{decided}");
    team.silent().await;

    held.execute_batch("ROLLBACK;").unwrap();
    team.told_both_once().await;
}

/// Event: another program holds the database for seconds while an agent works, and a person
/// presses a button.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_that_a_held_store_refused_pauses_and_loses_nothing() {
    let mut team = Team::new().await;
    let (command, approval) = team.asks("lead").await;
    cut_off(&team.core, command).await;
    team.tab_is_through().await;
    let held = holds(&team.core);
    let mut answers = String::new();
    for id in ["answer-one", "answer-two"] {
        let answer = json!({"type":"assistant","timestamp":timestamp(now()),
            "sessionId":team.launch.session,"uuid":Uuid::now_v7(),
            "message":{"role":"assistant","id":id,"model":"claude-opus-5-6",
                "content":[{"type":"text","text":"Done."}],
                "usage":{"input_tokens":3,"output_tokens":4}}});
        answers += &format!("{answer}\n");
    }
    let mut record = fs::OpenOptions::new()
        .append(true)
        .open(transcript(&team.launch))
        .unwrap();
    std::io::Write::write_all(&mut record, answers.as_bytes()).unwrap();

    let refused = wait("the tab to be refused three times", || {
        let refused = traces(&team.core, "adapter.update_failed");
        (refused.len() >= 3).then_some(refused)
    })
    .await;
    for pair in refused.windows(2) {
        let pause = pair[1] - pair[0];
        assert!(pause >= Duration::from_secs(1), "tried after {pause:?}");
    }
    let pressed = Instant::now();
    let decided = team.decides(&approval, "approve").await;
    let took = pressed.elapsed();
    assert!(took < PRESS_BOUND, "the press took {took:?}");
    assert!(decided.get("letter").is_none(), "{decided}");

    // The letter and what the tab read are still owed, each once and in order.
    held.execute_batch("ROLLBACK;").unwrap();
    team.told(1).await;
    team.tab_is_through().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    team.told(1).await;
    let db = team.core.db();
    let mut counted = db
        .prepare("SELECT record_id FROM usage_records ORDER BY rowid")
        .unwrap();
    let counted: Vec<String> = counted
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(counted, ["answer-one", "answer-two"]);
    let sum = "SELECT sum(input_tokens), sum(output_tokens) FROM usage_buckets";
    let sum: (i64, i64) = db
        .query_row(sum, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(sum, (6, 8));
}
