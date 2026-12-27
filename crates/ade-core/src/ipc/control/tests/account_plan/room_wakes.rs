//! A person gives a waiting agent room, and its wait looks at once, not at its next time. Starts on
//! one account go one look apart (docs/contracts/recovery.md, account eligibility).
use ade_platform::Signal;

use super::{
    holds::{hold, lift, store},
    *,
};
use crate::pty::tests_hook;

/// Farther than any case waits: only a look that something brought comes this soon.
const RESET: i64 = 10 * 60 * 1000;

fn core(tick: u32) -> Core {
    let config = format!(
        "recovery_confirm_ms = 60000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n\
         recovery_tick_ms = {tick}\n"
    );
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    // The idle report starts a gate check of its own, and the cases check the gates themselves.
    core.service().pty.test_queue_turn_gates();
    core
}

/// Writes under the store's lock, later than every look made before the call.
fn later<T>(core: &Core, write: impl FnOnce() -> T) -> T {
    std::thread::sleep(Duration::from_millis(2));
    let store = store(core);
    let _held = store.lock().unwrap();
    write()
}

fn read(core: &Core, account: &Account, percent: u8) {
    later(core, || account.reading(core, percent, now() + RESET));
}

/// What its client says about the account.
fn says(core: &Core, account: &Account, state: &str) {
    let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1), updated_at = ?2
                  WHERE id = ?3";
    let changed = later(core, || {
        core.db()
            .execute(stored, params![state, now(), account.id])
            .unwrap()
    });
    assert_eq!(changed, 1);
}

fn ceiling(core: &Core, account: &Account, percent: u8) {
    let set = "UPDATE accounts SET limit_ceiling_percent = ?1 WHERE id = ?2";
    let set = core.db().execute(set, params![percent, account.id]);
    assert_eq!(set.unwrap(), 1);
}

/// An idle agent that goes on after a reset.
struct Agent {
    started: Value,
    launch: Launch,
    _peer: Client,
}

async fn agent(
    core: &Core,
    owner: &mut Client,
    (project, account): (&str, &Account),
    key: &str,
) -> Agent {
    let (started, launch) = core
        .launch(owner, project, &account.id, key, "worker")
        .await;
    counted(&launch);
    let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
    idle(core, &mut peer, &started["terminal"], &launch).await;
    let policy = json!({"role_id":started["role"]["id"], "on_reboot":false, "on_crash":false,
        "on_reset":true, "authority":"ade", "expect_revision":0});
    ok(&owner.req("role.recovery.set", policy).await);
    Agent {
        started,
        launch,
        _peer: peer,
    }
}

/// The session's record says what its answer used, so the project has a share of the account.
fn counted(launch: &Launch) {
    let path = transcript(launch);
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let answer = &mut lines[1]["message"];
    answer["id"] = json!("answer");
    answer["usage"] = json!({"input_tokens": 100, "output_tokens": 100});
    fs::write(path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
}

/// The role's open wait: its reason, what it last judged and the attempts admitted.
type Row = (String, Option<i64>, i64);

fn wait_of(core: &Core, agent: &Agent) -> Option<Row> {
    let row = "SELECT wait_reason, checked_at, attempts FROM recovery_episodes
               WHERE role_id = ?1 AND closed_at IS NULL AND state = 'waiting'
                 AND wait_reason IS NOT NULL";
    let id = agent.started["role"]["id"].as_str().unwrap();
    let read = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
    core.db().query_row(row, [id], read).ok()
}

async fn waits_because(core: &Core, agent: &Agent, reason: &str) -> Row {
    wait(reason, || {
        wait_of(core, agent).filter(|row| row.0 == reason)
    })
    .await
}

/// The account of the agents is used up, the gate stops them, and they wait for its reset.
async fn at_its_limit(core: &Core, project: &str, account: &Account, agents: &[&Agent]) {
    read(core, account, 100);
    check_gates(core, project);
    for agent in agents {
        waits_because(core, agent, "limit").await;
    }
}

/// The agent's conversation goes on on this account.
fn goes_on(core: &Core, agent: &Agent, account: &Account) {
    assert_resume(&last_launch(core), account, &agent.launch);
}

/// The person saves the project's plan on its screen.
async fn save_plan(
    core: &Core,
    project: &str,
    auto_move: bool,
    accounts: &[(&Account, Option<u8>)],
) {
    let mut owner = directory_test_picker(core).await;
    let shown = owner
        .req("account.plan.get", json!({"project_id":project}))
        .await;
    let allowed: Vec<_> = accounts
        .iter()
        .map(|(account, share)| {
            json!({"account_id":account.id, "client":account.client, "spend_cap":null,
                "limit_share_percent":null, "five_hour_share_percent":share})
        })
        .collect();
    let args = json!({"project_id":project, "revision":ok(&shown)["revision"],
        "plan":{"auto_move":auto_move, "allowed":allowed, "overflow":[]}});
    ok(&owner.req("account.plan.set", args).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_a_running_agent_keeps_its_plan_when_an_older_window_saves_it_empty() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = pair.project.as_str();
    let running = agent(&core, &mut owner, (project, &pair.first), "worker").await;
    let mut older_window = directory_test_picker(&core).await;
    let project_args = json!({"project_id": project});
    let before = older_window
        .req("account.plan.get", project_args.clone())
        .await;
    let remove = owner
        .mutation(
            "account.remove",
            json!({"account_id": pair.first.id}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(remove["error"]["details"]["state"], "in_use", "{remove}");
    let empty = json!({"project_id": project, "revision": ok(&before)["revision"],
        "plan": {"auto_move": false, "allowed": [], "overflow": []}});
    let refusal = older_window.req("account.plan.set", empty).await;
    assert_eq!(
        refusal["error"]["details"]["reason"], "account_plan_empty",
        "{refusal}"
    );
    assert_eq!(refusal["error"]["code"], "invalid_argument", "{refusal}");
    assert_eq!(
        refusal["error"]["message"],
        "Add an account to save the plan."
    );
    let after = older_window
        .req("account.plan.get", project_args.clone())
        .await;
    assert_eq!(ok(&after), ok(&before));
    let tabs = owner.req("terminal.list", project_args).await;
    assert!(
        ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tab| tab["id"] == running.started["terminal"]["id"] && tab["state"] == "running"),
        "{tabs}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_an_empty_template_is_refused_but_null_still_clears_it() {
    let core = core(50);
    drop(core.owner().await);
    let mut owner = directory_test_picker(&core).await;
    let before = owner.req("account.plan.get", json!({})).await;
    let revision = ok(&before)["revision"].clone();
    let empty = owner
        .req(
            "account.plan.set",
            json!({"revision":revision,
        "plan": {"auto_move": false, "allowed": [], "overflow": []}}),
        )
        .await;
    assert_eq!(
        empty["error"]["details"]["reason"], "account_plan_empty",
        "{empty}"
    );
    let cleared = owner
        .req(
            "account.plan.set",
            json!({"revision":revision, "plan":null}),
        )
        .await;
    assert!(ok(&cleared)["plan"].is_null(), "{cleared}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_global_removal_keeps_the_managed_plan_and_its_removed_row() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let mut picker = directory_test_picker(&core).await;
    let project = json!({"project_id":pair.project});
    let before = picker.req("account.plan.get", project.clone()).await;
    let removal = owner
        .mutation(
            "account.remove",
            json!({"account_id":pair.first.id}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&removal)["account_id"], pair.first.id);
    let removed = picker.req("account.plan.get", project.clone()).await;
    assert_eq!(ok(&removed)["plan"], ok(&before)["plan"]);
    assert_eq!(ok(&removed)["limits"][0]["unavailable"], "removed");

    plan(&core, &pair.project, &[], &[], false);
    let old = picker.req("account.plan.get", project.clone()).await;
    assert_eq!(ok(&old)["mode"], "managed");
    assert_eq!(ok(&old)["plan"]["allowed"], json!([]));
    let fixed = picker
        .req(
            "account.plan.set",
            json!({"project_id":pair.project,
            "revision":ok(&old)["revision"], "plan":{"auto_move":false,
              "allowed":[{"account_id":pair.second.id,"client":pair.second.client,
                "spend_cap":null,"limit_share_percent":null,"five_hour_share_percent":null}],
              "overflow":[]}}),
        )
        .await;
    assert_eq!(
        ok(&fixed)["plan"]["allowed"][0]["account_id"],
        pair.second.id
    );
}

async fn rejects_only_removed_plan_accounts(template: bool) {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut editor = directory_test_picker(&core).await;
    let fields = if template {
        json!({})
    } else {
        json!({"project_id": pair.project})
    };
    let initial = editor.req("account.plan.get", fields.clone()).await;
    let rows: Vec<_> = [&pair.first, &pair.second]
        .iter()
        .map(|account| {
            json!({"account_id":account.id, "client":account.client,
            "spend_cap":null, "limit_share_percent":null, "five_hour_share_percent":null})
        })
        .collect();
    let mut set = fields.clone();
    set["revision"] = ok(&initial)["revision"].clone();
    set["plan"] = json!({"auto_move":false, "allowed":rows, "overflow":[]});
    let saved = editor.req("account.plan.set", set.clone()).await;
    set["revision"] = ok(&saved)["revision"].clone();
    let retired = owner
        .mutation(
            "account.remove",
            json!({"account_id":pair.first.id}),
            Uuid::now_v7(),
        )
        .await;
    ok(&retired);
    set["plan"]["allowed"].as_array_mut().unwrap().pop();
    let refusal = editor.req("account.plan.set", set.clone()).await;
    assert_eq!(
        refusal["error"]["details"]["reason"], "account_plan_empty",
        "{refusal}"
    );
    let after = editor.req("account.plan.get", fields).await;
    assert_eq!(ok(&after)["revision"], ok(&saved)["revision"]);
    assert_eq!(ok(&after)["plan"], ok(&saved)["plan"]);

    set["plan"]["allowed"][0]["account_id"] = json!(Uuid::now_v7());
    let unknown = editor.req("account.plan.set", set).await;
    assert_eq!(
        unknown["error"]["details"]["reason"], "unknown account in plan",
        "{unknown}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_review_project_save_refuses_a_plan_with_only_removed_accounts() {
    rejects_only_removed_plan_accounts(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_review_template_save_refuses_a_plan_with_only_removed_accounts() {
    rejects_only_removed_plan_accounts(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_945_review_a_new_project_inherits_a_template_with_a_removed_account() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut editor = directory_test_picker(&core).await;
    let initial = editor.req("account.plan.get", json!({})).await;
    let template = json!({"auto_move":false, "allowed":[{
        "account_id":pair.first.id, "client":pair.first.client, "spend_cap":null,
        "limit_share_percent":null, "five_hour_share_percent":null
    }], "overflow":[]});
    let saved = editor
        .req(
            "account.plan.set",
            json!({
                "revision":ok(&initial)["revision"], "plan":template
            }),
        )
        .await;
    assert_eq!(ok(&saved)["plan"], template);
    ok(&owner
        .mutation(
            "account.remove",
            json!({"account_id":pair.first.id}),
            Uuid::now_v7(),
        )
        .await);
    let new_project = core.project("template-project");
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SnapshotAccountPlan(&new_project)])
        .unwrap();
    let inherited = editor
        .req("account.plan.get", json!({"project_id":new_project}))
        .await;
    assert_eq!(ok(&inherited)["mode"], "managed");
    assert_eq!(ok(&inherited)["plan"], template);
    assert_eq!(ok(&inherited)["limits"][0]["unavailable"], "removed");
}

/// Events: another account of the plan is read with room, somebody signs in on it, or the person
/// raises its ceiling.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_goes_on_when_another_account_of_its_plan_gets_room() {
    for event in ["reading", "sign_in", "ceiling"] {
        if std::env::var("ADE_1027_ROOM_WAKE_EVENT").is_ok_and(|selected| selected != event) {
            continue;
        }
        eprintln!("room wake iteration: {event}");
        let core = core(50);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        match event {
            "reading" => read(&core, &pair.second, 100),
            "sign_in" => says(&core, &pair.second, "signed_out"),
            _ => {
                ceiling(&core, &pair.second, 50);
                read(&core, &pair.second, 60);
            }
        }
        let on = (pair.project.as_str(), &pair.first);
        let agent = agent(&core, &mut owner, on, "worker").await;
        at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
        assert_no_launch(&core);

        match event {
            "reading" => read(&core, &pair.second, 20),
            "sign_in" => says(&core, &pair.second, "signed_in"),
            _ => {
                let raised = json!({"account_id":pair.second.id, "limit_ceiling_percent":null});
                ok(&owner.req("account.update", raised).await);
            }
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            goes_on(&core, &agent, &pair.second);
        }));
        if let Err(failure) = result {
            let handle = store(&core);
            let store = handle.lock().unwrap();
            for (side, account) in [("source", &pair.first), ("spare", &pair.second)] {
                let row = store.account(&account.id).unwrap().unwrap();
                eprintln!(
                    "room wake {event} {side}: reading={:?} read_failure={:?} overage={:?} sign_in={:?} changed={}",
                    row.account.limits,
                    row.limit_failure,
                    row.account.overage,
                    row.account.sign_in.state,
                    row.changed_at(),
                );
            }
            drop(store);
            eprintln!("room wake {event} wait: {:?}", wait_of(&core, &agent));
            let mut reasons = std::collections::BTreeMap::new();
            for event in core.trace.0.lock().unwrap().iter() {
                if let Stage::Core(name) = event.stage
                    && (name.starts_with("recovery.") || name.starts_with("account."))
                {
                    *reasons.entry(name).or_insert(0) += 1;
                }
            }
            eprintln!("room wake {event} core stages: {reasons:?}");
            std::panic::resume_unwind(failure);
        }
    }
}

/// Events: the person adds an account with room to the plan, or raises the project's share of the
/// account that the agent stopped on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_goes_on_when_the_person_saves_a_plan_with_room() {
    for event in ["added", "share"] {
        let core = core(50);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let project = pair.project.as_str();
        let (first, second) = (&pair.first, &pair.second);
        let added = event == "added";
        if added {
            plan(&core, project, &[(first, None)], &[], true);
        } else {
            read(&core, second, 100);
            plan(
                &core,
                project,
                &[(first, Some(50)), (second, None)],
                &[],
                true,
            );
        }
        let agent = agent(&core, &mut owner, (project, first), "worker").await;
        if added {
            at_its_limit(&core, project, first, &[&agent]).await;
        } else {
            read(&core, first, 60);
            check_gates(&core, project);
            wait("the wait at the share", || wait_of(&core, &agent)).await;
        }
        assert_no_launch(&core);

        save_plan(&core, project, true, &[(first, None), (second, None)]).await;
        goes_on(&core, &agent, if added { second } else { first });
    }
}

/// Event: the agent's account has room again while the project is paused, and later the person
/// lifts the pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_of_a_paused_project_goes_on_when_the_pause_is_lifted() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    read(&core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
    core.pause_project(&pair.project);
    read(&core, &pair.first, 20);
    waits_because(&core, &agent, "project_paused").await;

    for paused in [true, false] {
        let shown = owner.req("pick.policy.get", json!({})).await;
        let mut policy = ok(&shown)["policy"].clone();
        if !paused {
            let projects = policy["projects"].as_object_mut().unwrap();
            assert!(projects.remove(&pair.project).is_some(), "{shown}");
        }
        let args = json!({"policy":policy, "expected_revision":ok(&shown)["revision"]});
        ok(&owner
            .mutation("pick.policy.replace", args, Uuid::now_v7())
            .await);
        if paused {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_no_launch(&core);
        }
    }
    goes_on(&core, &agent, &pair.first);
}

/// Event: the other account is on hold, and the person lifts the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_goes_on_when_the_hold_of_another_account_is_lifted() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    let held = hold(&core, &pair.project, &pair.second).await;
    at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
    assert_no_launch(&core);

    lift(&core, &pair.project, &held).await;
    goes_on(&core, &agent, &pair.second);
}

/// A program for a plain terminal: it runs until its input closes or it is told to end.
fn plain_program(core: &Core) -> PathBuf {
    let program = core.root.path().canonicalize().unwrap().join("bin/plain");
    fs::write(&program, "").unwrap();
    core.machine.register_program(
        &program,
        Arc::new(|ctx: ProcCtx, _| {
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    program
}

async fn plain_terminal(owner: &mut Client, cwd: Value, program: &Path) -> String {
    let args = json!({"cwd":cwd, "shell":{"program":program}});
    let opened = owner
        .mutation("terminal.create", args, Uuid::now_v7())
        .await;
    ok(&opened)["terminal"]["id"].as_str().unwrap().to_owned()
}

/// Ends the terminal's program and waits until the core has seen it.
async fn ends(core: &Core, tab: &str) {
    tests_hook::tree(&core.service().pty, tab)
        .signal(Signal::Terminate)
        .unwrap();
    let state = "SELECT state FROM terminals WHERE id = ?1";
    wait("the end of the terminal", || {
        let state: String = core.db().query_row(state, [tab], |row| row.get(0)).unwrap();
        (state == "exited").then_some(())
    })
    .await;
}

/// When the role's wait looks next by itself; a look moves it.
fn next_look(core: &Core, agent: &Agent) -> i64 {
    let due = "SELECT due_at FROM recovery_episodes WHERE role_id = ?1 AND closed_at IS NULL";
    let id = agent.started["role"]["id"].as_str().unwrap();
    core.db().query_row(due, [id], |row| row.get(0)).unwrap()
}

/// Event: a plain terminal has the agent's conversation open, and then its program ends. It is
/// a terminal of the agent's project, or one that the person opened without a project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_an_open_conversation_goes_on_when_its_terminal_ends() {
    for of_the_project in [true, false] {
        let core = core(50);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        read(&core, &pair.second, 100);
        let on = (pair.project.as_str(), &pair.first);
        let agent = agent(&core, &mut owner, on, "worker").await;
        at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
        let program = plain_program(&core);
        let cwd = if of_the_project {
            json!({"kind":"project","project_id":pair.project})
        } else {
            json!({"kind":"path","path":core.root.path().canonicalize().unwrap()})
        };
        let tab = plain_terminal(&mut owner, cwd, &program).await;
        let other = core.project("other");
        let cwd = json!({"kind":"project","project_id":other});
        let elsewhere = plain_terminal(&mut owner, cwd, &program).await;
        let changed = core.db().execute(
            "UPDATE terminals SET shell_program = 'claude', shell_args = json_array('--resume', ?1)
             WHERE id = ?2",
            params![agent.launch.session, tab],
        );
        assert_eq!(changed.unwrap(), 1);
        read(&core, &pair.first, 20);
        waits_because(&core, &agent, "session_open").await;
        assert_no_launch(&core);

        // A terminal of another project has nothing to do with this wait.
        let due = next_look(&core, &agent);
        ends(&core, &elsewhere).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(next_look(&core, &agent), due);

        ends(&core, &tab).await;
        goes_on(&core, &agent, &pair.first);
    }
}

/// Event: two projects share a subscription, and it is read with room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waits_of_two_projects_both_go_on_on_their_shared_account() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let other = core.project("other");
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    read(&core, &third, 20);
    let shared = [(&third, None), (&pair.second, None)];
    plan(&core, &other, &shared, &[], true);
    read(&core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let mine = agent(&core, &mut owner, on, "worker").await;
    let theirs = agent(&core, &mut owner, (&other, &third), "worker").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&mine]).await;
    at_its_limit(&core, &other, &third, &[&theirs]).await;

    read(&core, &pair.second, 20);
    let mut sessions = [(); 2].map(|()| {
        let next = last_launch(&core);
        assert_home(&next, &pair.second);
        next.session
    });
    let mut stopped = [mine.launch.session.clone(), theirs.launch.session.clone()];
    sessions.sort();
    stopped.sort();
    assert_eq!(sessions, stopped);
}

/// Events: readings that come by themselves and give the waiting agent nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_that_gives_no_room_brings_no_second_look() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    read(&core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
    let looks = || tokio::time::sleep(Duration::from_secs(1));

    // Full: nothing to look at.
    looks().await;
    let (_, judged, _) = waits_because(&core, &agent, "limit").await;
    read(&core, &pair.second, 100);
    looks().await;
    assert_eq!(wait_of(&core, &agent).unwrap().1, judged);

    // Below its limit and at the person's ceiling: one look finds that out.
    ceiling(&core, &pair.second, 50);
    read(&core, &pair.second, 60);
    let again = wait("the look", || {
        let (_, at, _) = wait_of(&core, &agent)?;
        (at != judged).then_some(at)
    })
    .await;
    looks().await;
    assert_eq!(wait_of(&core, &agent).unwrap().1, again);
    assert_no_launch(&core);
}

/// Event: two agents wait, the person stops one of them, and then an account gets room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_person_stopped_is_not_started_again() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    read(&core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let stopped = agent(&core, &mut owner, on, "stopped").await;
    let waiting = agent(&core, &mut owner, on, "waiting").await;
    let both = [&stopped, &waiting];
    at_its_limit(&core, &pair.project, &pair.first, &both).await;
    let stop = json!({"role_id":stopped.started["role"]["id"], "expect_generation":1,
        "grace_ms":0});
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);

    read(&core, &pair.second, 20);
    goes_on(&core, &waiting, &pair.second);
    let turned = [(&pair.second, None), (&pair.first, None)];
    save_plan(&core, &pair.project, true, &turned).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_no_launch(&core);
}

/// The time between two looks in the cases that count them.
const LOOK: u32 = 3000;

/// Three agents that wait at the limit of the first account while the second is full.
async fn three_at_their_limit(core: &Core, owner: &mut Client) -> (Pair, [Agent; 3]) {
    let pair = Pair::claude(core, owner, false).await;
    read(core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let agents = [
        agent(core, owner, on, "one").await,
        agent(core, owner, on, "two").await,
        agent(core, owner, on, "three").await,
    ];
    let all = agents.each_ref();
    at_its_limit(core, &pair.project, &pair.first, &all).await;
    (pair, agents)
}

/// Event: the account that three agents wait for is read with room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_waiting_on_one_account_start_one_look_apart() {
    let core = core(LOOK);
    let mut owner = core.owner().await;
    let (pair, agents) = three_at_their_limit(&core, &mut owner).await;
    let before = agents.each_ref().map(|agent| wait_of(&core, agent));

    read(&core, &pair.first, 20);
    assert_home(&last_launch(&core), &pair.first);
    // The two that were passed over used no attempt, and their rows stand as they were.
    let unchanged = agents.iter().zip(&before).filter(|(agent, before)| {
        let stands = wait_of(&core, agent);
        stands.is_some() && stands == **before
    });
    assert_eq!(unchanged.count(), 2, "{before:?}");
    for _ in 0..2 {
        assert_home(&last_launch(&core), &pair.first);
    }
    let db = core.db();
    let mut admitted = db
        .prepare("SELECT at FROM recovery_history WHERE kind = 'attempt' ORDER BY at")
        .unwrap();
    let at: Vec<i64> = admitted
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(at.len(), 3, "{at:?}");
    let apart = i64::from(LOOK / 2);
    assert!(at.windows(2).all(|two| two[1] - two[0] >= apart), "{at:?}");
}

/// Event: the same, and the first start fills the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_passed_over_says_why_it_waits_when_nothing_is_left() {
    let core = core(LOOK);
    let mut owner = core.owner().await;
    let (pair, agents) = three_at_their_limit(&core, &mut owner).await;

    read(&core, &pair.first, 20);
    assert_home(&last_launch(&core), &pair.first);
    // Long enough for every start of the same look, and short of the next one.
    tokio::time::sleep(Duration::from_millis(u64::from(LOOK) / 2)).await;
    read(&core, &pair.first, 100);
    tokio::time::sleep(Duration::from_millis(u64::from(LOOK) * 2 + 1000)).await;
    assert_no_launch(&core);
    let waiting = agents.iter().filter_map(|agent| wait_of(&core, agent));
    let why: Vec<_> = waiting.map(|(reason, _, tried)| (reason, tried)).collect();
    assert_eq!(why.len(), 2, "{why:?}");
    assert!(why.iter().all(|one| *one == ("limit".into(), 0)), "{why:?}");
}

/// Event: the recovery finds that nothing allows the agent to go on, and before it writes that, the
/// person gives its account back to the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_saved_while_the_recovery_gives_up_is_heard() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = pair.project.as_str();
    let (first, second) = (&pair.first, &pair.second);
    let both = [(first, None), (second, None)];
    plan(&core, project, &both, &[], false);
    let agent = agent(&core, &mut owner, (project, first), "worker").await;
    at_its_limit(&core, project, first, &[&agent]).await;

    // A later reading brings a look at a plan without the account, held once it has judged.
    plan(&core, project, &[(second, None)], &[], false);
    let role = agent.started["role"]["id"].as_str().unwrap();
    let gate = core.service().pty.park_attempt_of(role);
    read(&core, first, 100);
    assert!(gate.parks_within(BOUND), "waiting for the recovery's look");
    save_plan(&core, project, false, &both).await;
    gate.open();

    waits_because(&core, &agent, "limit").await;
    read(&core, first, 20);
    goes_on(&core, &agent, first);
}

/// The open wait for something that passes: when it looks next, and the attempts admitted.
fn busy_wait(core: &Core) -> Option<(i64, i64)> {
    let row = "SELECT due_at, attempts FROM recovery_episodes
               WHERE closed_at IS NULL AND state = 'waiting' AND wait_reason = 'busy'";
    core.db()
        .query_row(row, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .ok()
}

/// Event: after a reboot the agent's account is full and the Codex of the next one says nothing
/// about its settings. Then another account of the plan is read with room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_a_silent_codex_goes_on_when_another_account_gets_room() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 60000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n\
         recovery_tick_ms = 50\n",
    );
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let launches = fake_codex_with_hooks(&core, |_| {}, {
        let processes = Arc::downgrade(&processes);
        move |pid, _| {
            let processes = processes.upgrade().unwrap();
            let stamp = processes.live_stamp(pid).unwrap();
            let mut interactive = processes.interactive.lock().unwrap();
            interactive.insert(pid, stamp.start);
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let own = Account::create_codex(&mut owner, "codex-own").await;
    let silent = Account::create_codex(&mut owner, "codex-silent").await;
    let third = Account::create_codex(&mut owner, "codex-third").await;
    for account in [&own, &silent, &third] {
        account.catalogue(&["gpt-6.2-sol"]);
        account.reading(&core, 20, now() + RESET);
    }
    let all = [(&own, None), (&silent, None), (&third, None)];
    plan(&core, &project, &all, &[], true);
    let args = json!({"project_id":project, "role":{"key":"worker","title":"Worker"},
        "client":"codex", "cwd":{"kind":"project"}});
    let started = ok(&owner.mutation("agent.start", args, Uuid::now_v7()).await).clone();
    assert_account(&started, &own);
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&own, &launch);
    let terminal = &started["terminal"];
    wait("the running Codex generation", || {
        terminal_generation(&core, terminal, 1)
    })
    .await;
    let host = processes.live_stamp(launch.pid).unwrap();
    report_codex(&core, terminal, &launch, host, false).await;
    wait("a session that can be resumed", || {
        (adapter(&core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    reboot_policy(&mut owner, &started).await;
    read(&core, &own, 100);
    read(&core, &third, 100);
    fs::write(silent.home.join(SAYS_NOTHING), "").unwrap();
    tokio::time::timeout(BOUND, async {
        owner.stream.shutdown().await?;
        tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
    })
    .await
    .expect("the old owner disconnects")
    .unwrap();
    drop(owner);
    core.restart_with_codex_processes(Some(processes.clone()));
    let looks = || tokio::time::sleep(Duration::from_secs(1));

    // The look that found Codex silent brings no other by itself.
    let (first, tried) = wait("a recovery that waits", || busy_wait(&core)).await;
    assert_eq!(tried, 0);
    looks().await;
    assert_eq!(busy_wait(&core), Some((first, 0)));

    // A change that gives nothing is looked at once, and uses no attempt.
    read(&core, &silent, 20);
    let again = wait("the look", || {
        busy_wait(&core).filter(|(due, _)| *due != first)
    })
    .await;
    assert_eq!(again.1, 0);
    looks().await;
    assert_eq!(busy_wait(&core), Some(again));
    assert!(launches.try_recv().is_err());

    read(&core, &third, 20);
    let resumed = launches.recv_timeout(BOUND).expect("the agent goes on");
    assert_eq!(resumed.session, launch.session);
    assert_eq!(
        resumed.env.get(OsStr::new("CODEX_HOME")),
        Some(third.home.as_os_str())
    );
}
