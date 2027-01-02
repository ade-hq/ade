//! The stored introduction of a project's one agent, through real launches (adapters.md 4.6).
use super::{
    unknown_cost::{MODEL, fake_opencode},
    *,
};
use crate::wire::agents::AdapterRole;

mod document_language;
mod steps;
pub(super) mod team_rules;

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
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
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
    let language = tab.join("opencode-language.md");
    assert_eq!(
        fs::read_to_string(&language).unwrap(),
        "Always answer in English.\n"
    );
    assert_eq!(settings["instructions"], json!([language, rule]));
    assert!(!launch.args.iter().any(|arg| arg.contains("единственный")));
    let recorded: String = core
        .db()
        .query_row("SELECT launch FROM generations", [], |row| row.get(0))
        .unwrap();
    assert!(!recorded.contains("единственный"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_keeps_an_english_introduction_for_a_russian_interface() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let service = core.service();
    let state = &service.platform.paths.dirs().state;
    fs::write(state.join("ui-settings.json"), r#"{"language":"ru"}"#).unwrap();
    let (_, launches) = fake_opencode(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Account::register(&core, &mut owner, "opencode", client, true).await;
    waiting_agent_on(&core, &pair.project, client);
    let defaults: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../../../../../ui/src/i18n/introductions/en.json"),
    )
    .unwrap();
    let introduction = defaults["agent"].join("\n");
    core.db()
        .execute(
            "UPDATE roles SET introduction = ?1 WHERE project_id = ?2 AND key = 'agent'",
            rusqlite::params![introduction, pair.project],
        )
        .unwrap();
    let args = json!({"project_id":pair.project, "role":{"key":"agent"}, "client":client,
        "account_id":account.id, "model":MODEL, "cwd":{"kind":"project"}});
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let terminal = ok(&started)["terminal"]["id"].as_str().unwrap();
    let _ = launches.recv_timeout(BOUND).unwrap();

    let tab = state.join("agents").join(terminal);
    let language = tab.join("opencode-language.md");
    let rule = tab.join("opencode-introduction.md");
    assert_eq!(
        fs::read_to_string(&language).unwrap(),
        "Always answer in Russian.\n"
    );
    let actual = fs::read_to_string(&rule).unwrap();
    assert!(actual.starts_with(&introduction), "{actual}");
    let cyrillic = regex::Regex::new(r"\p{Cyrillic}").unwrap();
    assert!(!cyrillic.is_match(&actual), "{actual}");
    let settings: Value =
        serde_json::from_slice(&fs::read(tab.join("1/opencode-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["instructions"], json!([language, rule]));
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

/// What a launch of Claude Code tells its agent beside the person's words.
fn told(launch: &Launch) -> &str {
    let told: Vec<_> = launch
        .args
        .windows(2)
        .filter(|pair| pair[0] == "--append-system-prompt")
        .map(|pair| pair[1].as_str())
        .collect();
    let [told] = told.as_slice() else {
        panic!("told once: {:?}", launch.args);
    };
    told
}

/// Event: a person makes the project of one agent a team's. The agent's session still holds that
/// it is the only one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_introduced_as_the_only_one_is_told_of_the_team() {
    const NOW: &str = "This project has a team now. What you were told earlier about being its \
                       only agent no longer holds.\n\nDo all that was asked, ";
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    waiting_agent(&core, &pair.project);
    let started = start_agent(&mut owner, &pair.project).await;
    assert!(!told(&last_launch(&core)).contains("has a team now"));

    mode(&core, &pair.project, AdapterAgentMode::Team);
    relaunch(&mut owner, &started, "new").await;
    let in_team = last_launch(&core);
    assert!(told(&in_team).starts_with(NOW), "{}", told(&in_team));

    // Nobody told the others that they were alone.
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let pm = last_launch(&core);
    assert!(
        told(&pm).starts_with("Do all that was asked, "),
        "{}",
        told(&pm)
    );
}

async fn start_pm(owner: &mut Client, project: &str, more: Value) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":"pm","title":"PM"},
        "cwd":{"kind":"project"}, "control":{"set":"pm"}});
    for (name, value) in more.as_object().unwrap() {
        args[name] = value.clone();
    }
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

const PM_DECISION_RULE: &str = "When the owner makes or confirms a decision that will still matter after this task (a rule, a choice, scope, money, a priority), record it in their own words with ade decision add before you reply. Do not record a plain go-ahead for the current step, and never a password or key. Say it is recorded only after the command succeeded.";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_pm_is_told_to_record_enduring_decisions() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    assert_eq!(
        told(&last_launch(&core)).matches(PM_DECISION_RULE).count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_pm_is_told_to_record_enduring_decisions() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let first = last_launch(&core);
    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    relaunch(&mut owner, &started, "resume").await;
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &first);
    assert_eq!(told(&resumed).matches(PM_DECISION_RULE).count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_launch_of_a_pm_tells_it_how_to_pass_an_order_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let first = last_launch(&core);
    relaunch(&mut owner, &started, "new").await;
    for launch in [first, last_launch(&core)] {
        let told = told(&launch);
        for line in [
            "Do all that was asked, in its wider reading",
            "Give a task the person's exact words (--words)",
            "Begin your answer to the person with what was not done",
        ] {
            assert!(told.contains(line), "{line}: {told}");
        }
    }
}

/// Codex reads the text from one key, which the person's own unreadable settings keep from adehq.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_whose_launch_cannot_carry_the_lines_finds_them_once_in_its_mailbox() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    fs::write(
        account.home.join("config.toml"),
        "model_catalog_json = 'fixture-models.json'\ndeveloper_instructions = 5\n",
    )
    .unwrap();
    let args = json!({"client":"codex", "account_id":account.id, "model":"gpt-6.2-sol",
        "effort":"high"});
    let started = start_pm(&mut owner, &project, args).await;
    let first = launches.recv_timeout(BOUND).unwrap();
    relaunch(&mut owner, &started, "new").await;
    for launch in [first, launches.recv_timeout(BOUND).unwrap()] {
        assert!(
            !launch.args.iter().any(|arg| arg.contains("Do all that")),
            "{:?}",
            launch.args
        );
    }
    let mail: Vec<String> = core
        .db()
        .prepare("SELECT text FROM messages WHERE to_role_id = ?1")
        .unwrap()
        .query_map([started["role"]["id"].as_str().unwrap()], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let [lines] = mail.as_slice() else {
        panic!("one letter: {mail:?}");
    };
    assert!(lines.contains("Begin your answer to the person"), "{lines}");
}
