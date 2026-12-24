//! The stored introduction of a project's one agent, through real launches (adapters.md 4.6).
use super::{
    unknown_cost::{MODEL, fake_opencode},
    *,
};
use crate::wire::agents::AdapterRole;

const TEXT: &str = "Ты единственный агент \"проекта\".\nВторая строка";

/// How agents work follows it (strictness.md 5).
fn introduced() -> String {
    format!("{TEXT}\n\nDo all that was asked, ")
}

fn mode(core: &Core, project: &str, mode: AdapterAgentMode) {
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode { project, mode }])
        .unwrap();
}

/// The one agent as a creation leaves it: written with its introduction and not started.
fn waiting_agent(core: &Core, project: &str) {
    waiting_agent_on(core, project, AccountClient::ClaudeCode);
}

fn waiting_agent_on(core: &Core, project: &str, client: AccountClient) {
    mode(core, project, AdapterAgentMode::Single);
    let role: AdapterRole = serde_json::from_value(json!({
        "id": Uuid::now_v7(), "project_id": project, "key": "agent", "title": "Agent",
        "client": client, "model": null, "effort": null, "worktree_id": null,
        "terminal_id": null, "session": null, "history": [], "state": "never_started",
        "created_at": timestamp(now()), "updated_at": timestamp(now()), "removed_at": null,
    }))
    .unwrap();
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[
            Change::PutWaitingRole {
                role: &role,
                standing: None,
                first_prompt: None,
                at: now(),
            },
            Change::PutRoleIntroduction {
                role: &role.id,
                text: TEXT,
            },
        ])
        .unwrap();
}

async fn start_agent(owner: &mut Client, project: &str) -> Value {
    let response = owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":"agent","title":"Agent"},
               "client":"claude_code", "cwd":{"kind":"project"}}),
            Uuid::now_v7(),
        )
        .await;
    ok(&response).clone()
}

async fn relaunch(owner: &mut Client, launch: &Value, session: &str) -> Value {
    ok(&owner
        .mutation("agent.stop", stop(launch), Uuid::now_v7())
        .await);
    let mut args = stop(launch);
    args["session"] = json!(session);
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

/// The text is there `times` times, as the value of its option, and nothing was typed or sent as
/// a prompt.
fn assert_introduced(launch: &Launch, times: usize) {
    let passed = launch
        .args
        .windows(2)
        .filter(|pair| pair[0] == "--append-system-prompt" && pair[1].starts_with(&introduced()))
        .count();
    assert_eq!(passed, times, "{:?}", launch.args);
    let whole = launch.args.iter().filter(|arg| arg.contains(TEXT)).count();
    assert_eq!(whole, times, "{:?}", launch.args);
    assert!(!launch.args.iter().any(|arg| arg == "--"));
    assert_eq!(launch.input_bytes.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_launch_of_the_one_agent_has_the_introduction_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    waiting_agent(&core, &pair.project);

    let started = start_agent(&mut owner, &pair.project).await;
    let first = last_launch(&core);
    assert_introduced(&first, 1);
    let recorded: String = core
        .db()
        .query_row("SELECT launch FROM generations", [], |row| row.get(0))
        .unwrap();
    assert!(recorded.contains("<introduction>"));
    assert!(!recorded.contains("единственный"));

    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    let resumed = relaunch(&mut owner, &started, "resume").await;
    let second = last_launch(&core);
    assert_resume(&second, &pair.first, &first);
    assert_introduced(&second, 1);

    // A team's agent is not the only one, so it is not told so.
    mode(&core, &pair.project, AdapterAgentMode::Team);
    let in_team = relaunch(&mut owner, &resumed, "new").await;
    assert_introduced(&last_launch(&core), 0);

    mode(&core, &pair.project, AdapterAgentMode::Single);
    relaunch(&mut owner, &in_team, "new").await;
    assert_introduced(&last_launch(&core), 1);
    assert_no_launch(&core);
}

/// OpenCode reads it from a file that ADE's settings name, so neither the client's arguments nor
/// the launch record has the text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_finds_the_introduction_beside_the_folders_of_its_launches() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (_, launches) = fake_opencode(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    waiting_agent_on(&core, &pair.project, client);
    let args = json!({"project_id":pair.project, "role":{"key":"agent","title":"Agent"},
        "client":client, "account_id":account.id, "model":MODEL, "cwd":{"kind":"project"}});
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let terminal = ok(&started)["terminal"]["id"].as_str().unwrap().to_owned();
    let launch = launches.recv_timeout(BOUND).unwrap();

    let service = core.service();
    let tab = service
        .platform
        .paths
        .dirs()
        .state
        .join("agents")
        .join(terminal);
    let rule = tab.join("opencode-introduction.md");
    assert!(
        fs::read_to_string(&rule)
            .unwrap()
            .starts_with(&introduced())
    );
    let settings = fs::read(tab.join("1/opencode-settings.json")).unwrap();
    let settings: Value = serde_json::from_slice(&settings).unwrap();
    assert_eq!(settings["instructions"], json!([rule]));
    assert!(!launch.args.iter().any(|arg| arg.contains("единственный")));
    let recorded: String = core
        .db()
        .query_row("SELECT launch FROM generations", [], |row| row.get(0))
        .unwrap();
    assert!(!recorded.contains("единственный"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_new_session_of_a_handover_has_the_introduction_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    waiting_agent(&core, &pair.project);
    let started = start_agent(&mut owner, &pair.project).await;
    assert_account(&started, &pair.first);
    let first = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &first, false).await;
    // The second account has another history under this session, so it cannot be resumed there.
    let conflicting = pair
        .second
        .home
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", first.session));
    fs::create_dir_all(conflicting.parent().unwrap()).unwrap();
    fs::write(conflicting, b"another history\n").unwrap();
    idle(&core, &mut peer, terminal, &first).await;
    pair.first.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &pair.project);

    let next = last_launch(&core);
    assert_home(&next, &pair.second);
    assert_ne!(next.session, first.session);
    let passed = next
        .args
        .windows(2)
        .filter(|pair| pair[0] == "--append-system-prompt" && pair[1].starts_with(&introduced()))
        .count();
    assert_eq!(passed, 1, "{:?}", next.args);
}
