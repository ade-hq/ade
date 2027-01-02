//! A press beside a store that another program holds. The core tries it again by itself, and in the
//! end it has taken place once or the person is told why it has not (core-ipc.md 2.9). Each case
//! takes the lock and lets it go itself.
use super::{account_plan::SAFE_CLAUDE_MANAGED_SETTINGS, *};
use crate::pty::tests_hook;

/// The core has given a refused press back to be tried again.
const REFUSED: &str = "request.store_held";
/// No press goes unanswered for longer than this.
const ANSWERED_WITHIN: Duration = Duration::from_secs(3);

struct Team {
    owner: Client,
    project: String,
    account: String,
    /// Last, so it stops once the connection above has closed.
    core: Core,
}

impl Team {
    async fn new() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let wanted = [FEATURES, &["worktree_cleanup"]].concat();
        drop(core.owner().await);
        let (mut owner, _) = core.hello(core.owner_pid, None, &wanted).await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        Self {
            owner,
            project,
            account,
            core,
        }
    }

    async fn launch(&mut self, project: &str, set: &str) -> (Value, Launch) {
        self.core
            .launch(&mut self.owner, project, &self.account, set, set)
            .await
    }

    fn start(&self, key: &str) -> Value {
        json!({
            "project_id": self.project, "role": {"key": key, "title": key},
            "client": "claude_code", "account_id": self.account, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        })
    }

    fn task(&self) -> Value {
        json!({"project_id": self.project, "title": "Fix the build", "kind": "routine"})
    }

    fn hold(&self) -> Held {
        let state = self.core.service().platform.paths.dirs().state.clone();
        Held(hold_store(&state.join("ade.sqlite3"), WRITING))
    }

    fn refusals(&self) -> usize {
        let trace = self.core.trace.0.lock().unwrap();
        let refused = trace
            .iter()
            .filter(|event| event.stage == Stage::Core(REFUSED));
        refused.count()
    }

    async fn refused(&self, times: usize) {
        until("a refusal of the held store", || self.refusals() >= times).await;
    }

    fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        self.core
            .db()
            .query_row(&sql, [], |row| row.get(0))
            .unwrap()
    }

    fn receipts(&self, id: Uuid) -> i64 {
        self.count(&format!("operations WHERE op_id = '{id}'"))
    }
}

/// Another program in the middle of a write to the store.
struct Held(Connection);

impl Held {
    fn let_go(self) {
        self.0.execute_batch("ROLLBACK;").unwrap();
    }
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    tokio::time::timeout(BOUND, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {what}"));
}

/// Sends the request and waits for nothing.
async fn press(client: &mut Client, op: &str, args: Value, op_id: Option<Uuid>) -> u32 {
    client.id += 1;
    let mut request = json!({"t": "req", "id": client.id, "op": op, "args": args});
    if let Some(op_id) = op_id {
        request["op_id"] = json!(op_id);
    }
    client.send(&request).await;
    client.id
}

/// The next answer, whichever request it is for. The frames of a tab may stand before it.
async fn answer(client: &mut Client) -> (u32, Value) {
    let read = async {
        loop {
            let len = client.stream.read_u32().await.unwrap();
            let kind = client.stream.read_u8().await.unwrap();
            let mut body = vec![0; usize::try_from(len - 1).unwrap()];
            client.stream.read_exact(&mut body).await.unwrap();
            if kind == 0 {
                let frame: Value = serde_json::from_slice(&body).unwrap();
                if frame["t"] == "res" {
                    let id = frame["id"].as_u64().unwrap();
                    return (u32::try_from(id).unwrap(), frame);
                }
            }
        }
    };
    tokio::time::timeout(BOUND, read).await.expect("an answer")
}

fn refused_for_the_lock(answer: &Value) {
    let error = &answer["error"];
    assert_eq!(error["code"], "store_unavailable", "{answer}");
    assert_eq!(error["details"], json!({"state": "locked"}), "{answer}");
    assert_eq!(error["retryable"], true, "{answer}");
    assert_eq!(error["admitted"], false, "{answer}");
}

/// Event: a backup program holds the database for a moment while a person makes a task and starts
/// an agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_beside_a_held_store_takes_place_once_when_it_is_free() {
    let mut team = Team::new().await;
    for (op, args, table) in [
        ("task.create", team.task(), "tasks"),
        ("agent.start", team.start("worker"), "roles"),
    ] {
        let id = Uuid::now_v7();
        let before = team.refusals();
        let held = team.hold();
        let pressed = press(&mut team.owner, op, args, Some(id)).await;
        team.refused(before + 1).await;
        assert_eq!((team.count(table), team.receipts(id)), (0, 0), "{op}");
        held.let_go();

        let (answered, result) = answer(&mut team.owner).await;
        assert_eq!(answered, pressed);
        ok(&result);
        assert_eq!((team.count(table), team.receipts(id)), (1, 1), "{op}");
    }
    team.core.launches.recv_timeout(BOUND).unwrap();
    assert!(team.core.launches.try_recv().is_err(), "a second agent");
}

/// Event: another program stops in the middle of its write and keeps the database.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_beside_a_store_held_throughout_is_told_why_and_works_later() {
    let mut team = Team::new().await;
    let id = Uuid::now_v7();
    let held = team.hold();
    let pressed = std::time::Instant::now();
    let task = team.task();
    press(&mut team.owner, "task.create", task.clone(), Some(id)).await;
    let (_, refused) = answer(&mut team.owner).await;
    let after = pressed.elapsed();
    assert!(after < ANSWERED_WITHIN, "{after:?}");
    refused_for_the_lock(&refused);
    assert!(team.refusals() > 0);
    assert_eq!((team.count("tasks"), team.receipts(id)), (0, 0));

    held.let_go();
    ok(&team.owner.mutation("task.create", task, id).await);
    assert_eq!((team.count("tasks"), team.receipts(id)), (1, 1));
}

/// Event: beside a held database a person makes a task, presses a switch on and off, and types on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_goes_ahead_of_a_refused_press_and_a_switch_pressed_on_and_off_ends_off() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, _launch) = team.launch(&project, "worker").await;
    let attach = json!({"terminal_id": tab["terminal"]["id"], "mode": "control"});
    press(&mut team.owner, "terminal.attach", attach, None).await;
    let (_, attached) = answer(&mut team.owner).await;
    let stream = ok(&attached)["stream"].clone();
    let role = tab["role"]["id"].clone();
    let keep = |keep: bool| json!({"role_id": role, "keep": keep});

    let held = team.hold();
    let task = team.task();
    let task = press(&mut team.owner, "task.create", task, Some(Uuid::now_v7())).await;
    team.refused(1).await;
    let on = press(&mut team.owner, "role.keep", keep(true), None).await;
    let off = press(&mut team.owner, "role.keep", keep(false), None).await;
    let keys = json!({"stream": stream, "expect_generation": 1, "data": "eQ=="});
    let typed = press(&mut team.owner, "terminal.input", keys, None).await;
    let (first, result) = answer(&mut team.owner).await;
    assert_eq!(first, typed, "{result}");
    ok(&result);
    held.let_go();

    let mut answered = Vec::new();
    for _ in 0..3 {
        let (id, result) = answer(&mut team.owner).await;
        ok(&result);
        answered.push(id);
    }
    assert!(answered.contains(&task), "{answered:?}");
    answered.retain(|id| *id != task);
    assert_eq!(answered, [on, off]);
    assert_eq!(team.count("roles WHERE keep IS NOT NULL"), 0);
    assert_eq!(team.count("tasks"), 1);
}

/// Event: a person starts an agent that is slow to come up, and goes on with another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_another_agent_waits_for_no_slow_start() {
    let mut team = Team::new().await;
    // The switches of one project's roles and its starts take turns in the core itself.
    let other = team.core.project("other");
    let (tab, _launch) = team.launch(&other, "worker").await;
    let slow = Duration::from_secs(2);
    team.core
        .machine
        .set_faults(|faults| faults.spawn_delay = Some(slow));
    let id = Uuid::now_v7();
    let args = team.start("slow");
    let start = press(&mut team.owner, "agent.start", args, Some(id)).await;
    until("the start's admission", || team.receipts(id) == 1).await;

    let args = json!({"role_id": tab["role"]["id"], "keep": true});
    let keep = press(&mut team.owner, "role.keep", args, None).await;
    let (first, result) = answer(&mut team.owner).await;
    assert_eq!(first, keep, "{result}");
    ok(&result);
    let (second, result) = answer(&mut team.owner).await;
    assert_eq!(second, start);
    ok(&result);
}

/// Event: another program takes the database while an agent that the core has taken on comes up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_the_store_refuses_after_its_admission_is_not_tried_again() {
    let mut team = Team::new().await;
    let slow = Duration::from_secs(1);
    team.core
        .machine
        .set_faults(|faults| faults.spawn_delay = Some(slow));
    let id = Uuid::now_v7();
    let args = team.start("worker");
    press(&mut team.owner, "agent.start", args, Some(id)).await;
    until("the start's admission", || team.receipts(id) == 1).await;
    let held = team.hold();
    let (_, refused) = answer(&mut team.owner).await;
    assert_eq!(refused["ok"], false, "{refused}");
    held.let_go();

    assert_eq!(team.refusals(), 0);
    assert_eq!(team.receipts(id), 1);
    team.core.launches.recv_timeout(BOUND).unwrap();
    assert!(team.core.launches.try_recv().is_err(), "a second agent");
}

/// A PM of `project` that has asked for a lead and waits for the person's yes or no.
async fn asking(team: &mut Team, project: &str) -> (Value, Value, Client) {
    let (tab, launch) = team.launch(project, "pm").await;
    let (mut pm, _) = team.core.capability(&launch).await;
    let args = json!({
        "project_id": project, "role": {"key": "lead", "title": "Lead"},
        "client": "claude_code", "account_id": team.account, "cwd": {"kind": "project"},
        "control": {"set": "lead"},
    });
    let asked = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    let approval = &asked["error"]["details"]["approval_id"];
    let no = json!({"approval_id": approval, "decision": "deny"});
    (tab, no, pm)
}

/// Event: a person stops an agent beside a held database, and then says no to what it had asked
/// for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_stays_behind_the_refused_stop_of_its_agent() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;

    let held = team.hold();
    let id = Some(Uuid::now_v7());
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), id).await;
    let decided = press(&mut team.owner, "control.approval.decide", no, None).await;
    team.refused(2).await;
    held.let_go();

    let (first, result) = answer(&mut team.owner).await;
    assert_eq!(first, stopped, "{result}");
    ok(&result);
    assert_eq!(answer(&mut team.owner).await.0, decided);
}

/// Event: the core is slow with its database when a person stops an agent and right after that says
/// no to what it had asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_waits_for_the_end_of_a_slow_stop_of_its_agent() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;

    let store = team.core.service().store_handle().unwrap();
    let (taken, busy) = mpsc::channel();
    let slow = std::thread::spawn(move || {
        let _store = store.lock().unwrap();
        taken.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
    });
    busy.recv_timeout(BOUND).unwrap();
    let id = Some(Uuid::now_v7());
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), id).await;
    let decided = press(&mut team.owner, "control.approval.decide", no, None).await;
    let (first, result) = answer(&mut team.owner).await;
    slow.join().unwrap();
    assert_eq!(first, stopped, "{result}");
    ok(&result);
    assert_eq!(answer(&mut team.owner).await.0, decided);
}

/// Event: another program keeps the database while a person stops an agent and says no to what it
/// had asked for. The stop fails: the person is told so, and the agent, which goes on, has its no.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_behind_a_stop_that_fails_takes_place_after_it() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;
    let id = Uuid::now_v7();

    let held = team.hold();
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), Some(id)).await;
    let decided = press(&mut team.owner, "control.approval.decide", no, None).await;
    let (first, refused) = answer(&mut team.owner).await;
    assert_eq!(first, stopped, "{refused}");
    refused_for_the_lock(&refused);
    let (second, result) = answer(&mut team.owner).await;
    assert_eq!(second, decided);
    assert_eq!(ok(&result)["approval"]["state"], "denied");
    held.let_go();

    assert_eq!(team.receipts(id), 0);
    ok(&team.owner.mutation("agent.stop", stop(&tab), id).await);
}

/// Event: a person asks for a restart that waits until the agent rests, stops the agent meanwhile
/// and says no to what it had asked for. The stop has its turn only after the restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_behind_a_stop_that_does_not_end_is_told_so_and_works_later() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;
    let decide = "control.approval.decide";

    let mut args = stop(&tab);
    args["session"] = json!("new");
    // Past the time that a word waits, and then the restart gives up: the agent never rests.
    args["wait_ms"] = json!(22_000);
    let id = Uuid::now_v7();
    let restarted = press(&mut team.owner, "agent.relaunch", args, Some(id)).await;
    until("the restart's admission", || team.receipts(id) == 1).await;
    let id = Some(Uuid::now_v7());
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), id).await;
    let said = std::time::Instant::now();
    let decided = press(&mut team.owner, decide, no.clone(), None).await;
    tokio::time::sleep(Duration::from_secs(12)).await;

    let (first, refused) = answer(&mut team.owner).await;
    let after = said.elapsed();
    assert_eq!(first, decided, "{refused}");
    let error = &refused["error"];
    assert_eq!(error["code"], "timeout", "{refused}");
    assert_eq!(
        error["details"],
        json!({"what": "stop", "after_ms": 15_000})
    );
    assert_eq!(error["retryable"], true, "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");
    assert!(after >= Duration::from_secs(15), "{after:?}");

    let (second, result) = answer(&mut team.owner).await;
    assert_eq!(second, restarted);
    assert_eq!(result["error"]["code"], "not_idle", "{result}");
    let (third, result) = answer(&mut team.owner).await;
    assert_eq!(third, stopped);
    ok(&result);
    let again = team.owner.req(decide, no).await;
    assert_ne!(again["error"]["code"], "timeout", "{again}");
}

/// Event: another program keeps the database while a person stops an agent and says no to what it
/// had asked for. The stop fails, and the busy core knows only after the answer's time for whom it
/// was: the page has said by then that the agent has not heard it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_whose_agent_is_found_only_after_its_time_does_not_reach_it() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;
    let decide = "control.approval.decide";
    let asked = no["approval_id"].as_str().unwrap();
    let look = tests_hook::park_at("the look for the agent of an approval", asked);

    let held = team.hold();
    let id = Some(Uuid::now_v7());
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), id).await;
    let decided = press(&mut team.owner, decide, no.clone(), None).await;
    assert!(look.parks_within(BOUND), "waiting for the look");
    let said = std::time::Instant::now();
    let (first, refused) = answer(&mut team.owner).await;
    assert_eq!(first, stopped, "{refused}");
    refused_for_the_lock(&refused);
    held.let_go();
    tokio::time::sleep(Duration::from_secs(15).saturating_sub(said.elapsed())).await;
    look.open();

    let (second, late) = answer(&mut team.owner).await;
    assert_eq!(second, decided);
    assert_eq!(late["error"]["code"], "timeout", "{late}");
    assert_eq!(late["error"]["details"]["what"], "stop", "{late}");
    let again = team.owner.req(decide, no).await;
    assert_eq!(ok(&again)["approval"]["state"], "denied");
}

/// Event: a person restarts an agent that is slow to come up and says no to what it had asked for,
/// and then to another agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_or_no_waits_for_no_press_on_another_agent() {
    let mut team = Team::new().await;
    let (project, other) = (team.project.clone(), team.core.project("other"));
    let (tab, own, _pm) = asking(&mut team, &project).await;
    let (_, others, _other_pm) = asking(&mut team, &other).await;
    let slow = Duration::from_secs(2);
    team.core
        .machine
        .set_faults(|faults| faults.spawn_delay = Some(slow));

    let mut args = stop(&tab);
    args["session"] = json!("new");
    let id = Some(Uuid::now_v7());
    let restarted = press(&mut team.owner, "agent.relaunch", args, id).await;
    let decide = "control.approval.decide";
    let own = press(&mut team.owner, decide, own, None).await;
    let others = press(&mut team.owner, decide, others, None).await;
    let mut answered = Vec::new();
    for _ in 0..3 {
        answered.push(answer(&mut team.owner).await);
    }
    let order: Vec<_> = answered.iter().map(|(id, _)| *id).collect();
    assert_eq!(order, [others, own, restarted], "{answered:?}");
    for (_, result) in &answered {
        ok(result);
    }
}

/// Event: a person asks for a restart that waits until the agent rests, answers the agent, stops it
/// and answers it again. The first answer has begun a row of its own by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_yes_or_no_stays_behind_the_stop_that_was_pressed_before_it() {
    let mut team = Team::new().await;
    let project = team.project.clone();
    let (tab, no, _pm) = asking(&mut team, &project).await;
    let decide = "control.approval.decide";

    let mut args = stop(&tab);
    args["session"] = json!("new");
    args["wait_ms"] = json!(5_000);
    let id = Uuid::now_v7();
    let restarted = press(&mut team.owner, "agent.relaunch", args, Some(id)).await;
    let first = press(&mut team.owner, decide, no.clone(), None).await;
    until("the restart's admission", || team.receipts(id) == 1).await;
    let id = Some(Uuid::now_v7());
    let stopped = press(&mut team.owner, "agent.stop", stop(&tab), id).await;
    let second = press(&mut team.owner, decide, no, None).await;
    let mut answered = Vec::new();
    for _ in 0..4 {
        answered.push(answer(&mut team.owner).await);
    }
    let order: Vec<_> = answered.iter().map(|(id, _)| *id).collect();
    assert_eq!(order, [first, restarted, stopped, second], "{answered:?}");
    ok(&answered[0].1);
    ok(&answered[2].1);
}

/// Another Claude account beside the first one.
async fn another_account(team: &mut Team, name: &str) -> String {
    let path = team.core.root.path().join(name);
    fs::create_dir_all(&path).unwrap();
    let args = json!({"client": "claude_code", "kind": "subscription", "path": path});
    let registered = team
        .owner
        .mutation("account.register", args, Uuid::now_v7())
        .await;
    ok(&registered)["account"]["id"].as_str().unwrap().into()
}

/// Event: beside a held database a person makes one account the default and right after that
/// another one. The database is free by the second press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_account_chosen_last_stays_the_default() {
    let mut team = Team::new().await;
    let one = another_account(&mut team, "one").await;
    let two = another_account(&mut team, "two").await;
    let op = "account.set_default";

    let held = team.hold();
    let first = press(&mut team.owner, op, json!({"account_id": one}), None).await;
    team.refused(1).await;
    held.let_go();
    let second = press(&mut team.owner, op, json!({"account_id": two}), None).await;
    let mut answered = Vec::new();
    for _ in 0..2 {
        let (id, result) = answer(&mut team.owner).await;
        ok(&result);
        answered.push(id);
    }
    assert_eq!(answered, [first, second]);
    let is_default = |id: &str| team.count(&format!("accounts WHERE is_default AND id = '{id}'"));
    assert_eq!((is_default(&one), is_default(&two)), (0, 1));
}

/// Every request without an operation number that the core tries again, and what it changes.
async fn switches(team: &mut Team) -> Vec<(&'static str, Value, String)> {
    let project = team.project.clone();
    let other = team.core.project("other");
    let (tab, _launch) = team.launch(&project, "worker").await;
    let role = tab["role"]["id"].as_str().unwrap().to_owned();

    let second = another_account(team, "second").await;

    let args = json!({"id": "new_roles_permission", "value": "full"});
    ok(&team.owner.req("settings.set", args).await);
    let args = json!({"project_id": project});
    let read = team.owner.req("task.policy.get", args).await;
    let mut policy = ok(&read)["policy"].clone();
    policy["prefix"] = json!("SHOP");
    policy["ci"] = json!({"mode": "none"});
    policy["handin"]["ci"] = json!({"mode": "none"});

    let folder = Uuid::now_v7().to_string();
    let db = team.core.db();
    db.execute(
        "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, branch,
             state, created_at, updated_at)
         VALUES (?1, ?2, '/fix-login', '/fix-login', 'sibling', 'ade', 'fix-login', 'ready', 1, 1)",
        params![folder, project],
    )
    .unwrap();
    db.execute("UPDATE accounts SET overage = 'possible'", [])
        .unwrap();

    let of_role = |column: &str| format!("quote({column}) FROM roles WHERE id = '{role}'");
    let of_project =
        |column: &str, id: &str| format!("quote({column}) FROM projects WHERE id = '{id}'");
    vec![
        (
            "account.set_default",
            json!({"account_id": second}),
            format!("quote(is_default) FROM accounts WHERE id = '{second}'"),
        ),
        (
            "control.overage.set",
            json!({"project_id": project, "account_id": second, "allowed": true}),
            "quote(COUNT(*)) FROM control_overage".into(),
        ),
        (
            "project.set_agent_mode",
            json!({"project_id": other, "mode": "single"}),
            of_project("agent_mode", &other),
        ),
        (
            "role.apply_permission_default",
            json!({"permission": "full"}),
            "quote(COUNT(*)) FROM role_profiles WHERE permission = 'full'".into(),
        ),
        (
            "role.keep",
            json!({"role_id": role, "keep": true}),
            of_role("keep"),
        ),
        (
            "role.recovery.set",
            json!({
                "role_id": role, "on_reboot": true, "on_reset": false, "on_crash": false,
                "authority": "ade", "expect_revision": 0,
            }),
            "quote(COUNT(*)) FROM role_recovery WHERE on_reboot = 1".into(),
        ),
        (
            "role.set_control",
            json!({"role_id": role, "set": "reviewer"}),
            of_role("seat"),
        ),
        (
            "role.set_profile",
            json!({"role_id": role, "answer_language": "ru"}),
            "quote(COUNT(*)) FROM role_profiles WHERE answer_language = 'ru'".into(),
        ),
        (
            "role.set_sandbox",
            json!({"role_id": role, "sandbox": "worktree"}),
            of_role("sandbox"),
        ),
        (
            "task.policy.set",
            json!({"project_id": project, "policy": policy}),
            of_project("task_policy", &project),
        ),
        (
            "worktree.pin",
            json!({"worktree_id": folder, "pinned": true}),
            format!("quote(pinned_at) FROM worktrees WHERE id = '{folder}'"),
        ),
    ]
}

/// Event: a person goes through the settings of their projects beside a held database. The closed
/// list of `writes_once` in `dispatch.rs` is walked here: a request that joins it joins this case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_switch_beside_a_held_store_is_set_once_it_is_free_and_untouched_after_a_no() {
    let mut team = Team::new().await;
    let switches = switches(&mut team).await;
    let db = team.core.db();
    let values = || {
        let read = |(_, _, value): &(_, _, String)| -> String {
            db.query_row(&format!("SELECT {value}"), [], |row| row.get(0))
                .unwrap()
        };
        switches.iter().map(read).collect::<Vec<_>>()
    };
    let before = values();

    let held = team.hold();
    for (op, args, _) in &switches {
        press(&mut team.owner, op, args.clone(), None).await;
    }
    for _ in &switches {
        refused_for_the_lock(&answer(&mut team.owner).await.1);
    }
    assert_eq!(values(), before);
    held.let_go();

    let refusals = team.refusals();
    let held = team.hold();
    for (op, args, _) in &switches {
        press(&mut team.owner, op, args.clone(), None).await;
    }
    team.refused(refusals + 1).await;
    held.let_go();
    for _ in &switches {
        ok(&answer(&mut team.owner).await.1);
    }
    for ((op, _, _), (before, after)) in switches.iter().zip(before.iter().zip(values())) {
        assert_ne!(*before, after, "{op}");
    }
}

/// Reading the proposed files need not wait for a project write to be admitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_memory_preview_passes_a_refused_press_on_the_same_project() {
    let team = Team::new().await;
    let wanted = [FEATURES, &["project_memory_discovery"]].concat();
    let (mut owner, _) = team.core.hello(team.core.owner_pid, None, &wanted).await;
    let held = team.hold();
    let before = team.refusals();
    let task = press(&mut owner, "task.create", team.task(), Some(Uuid::now_v7())).await;
    team.refused(before + 1).await;

    let scope = json!({"project_id": team.project});
    let preview = press(&mut owner, "project.memory_preview", scope, None).await;
    let (first, result) = answer(&mut owner).await;
    assert_eq!(first, preview, "{result}");
    assert_eq!(ok(&result)["files"], json!([]));

    held.let_go();
    let (second, result) = answer(&mut owner).await;
    assert_eq!(second, task, "{result}");
    ok(&result);
}
