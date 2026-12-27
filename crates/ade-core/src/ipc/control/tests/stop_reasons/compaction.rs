//! Whether a role got its files back after a compaction (control.md 7.4): the row Claude Code
//! writes into its transcript, against the hook that brings the files.

use std::io::Write;

use super::*;
use crate::claude::compaction::Half;

/// How long the core waits for the hook of a row.
const WAIT: i64 = 10_000;

/// A lead that rereads its files, launched with the hooks.
async fn rereads(core: &Core, team: &mut Team) -> Agent {
    for (file, words) in WHOLE {
        fs::write(checkout(core).join(file), words).unwrap();
    }
    let lead = team.starts(core, "lead", "lead").await;
    let paths = json!({"role_id": lead.started["role"]["id"], "idle_compaction": true,
        "corrections_path": "CORRECTIONS.md", "restart_path": "RESTART.md"});
    ok(&team.owner.req("role.set_control", paths).await);
    lead.comes_back(core, team, "new").await
}

const WHOLE: [(&str, &str); 4] = [
    ("CORRECTIONS.md", "Say the time"),
    ("RESTART.md", "Read the board"),
    ("RULE.md", "Ask first"),
    ("DECISIONS.md", "## Today\nShip it"),
];

/// Files with their new words, or none for a file that is gone.
type Changed<'a> = &'a [(&'a str, Option<&'a str>)];

fn checkout(core: &Core) -> PathBuf {
    core.root.path().canonicalize().unwrap().join("team")
}

/// Lines that Claude Code adds to a session's file.
fn adds(path: &Path, lines: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut text = String::new();
    for line in lines {
        let mut line = line.clone();
        line["timestamp"] = json!(timestamp(now()));
        text += &format!("{line}\n");
    }
    let file = fs::OpenOptions::new().create(true).append(true).open(path);
    file.unwrap().write_all(text.as_bytes()).unwrap();
}

/// The row of a real Claude Code (fixtures/claude/README.md).
fn row() -> Value {
    let recording: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/claude/recorded-compaction.json"
    ))
    .unwrap();
    recording["transcript_auto"][0].clone()
}

/// An answer of the model, by which the case knows that the core has read this far.
fn answer(id: &str) -> Value {
    json!({"type": "assistant", "message": {"id": id, "model": "claude-opus-5-6",
        "usage": {"input_tokens": 3, "output_tokens": 4}}})
}

async fn until_answers(core: &Core, count: i64) {
    let read = "SELECT count(*) FROM usage_records";
    until("the transcript to be read", || {
        let answers: i64 = core.db().query_row(read, [], |row| row.get(0)).unwrap();
        answers == count
    })
    .await;
}

/// The compact hook of a real compaction. Returns how its answer names the files.
fn hook(core: &Core, agent: &Agent) -> Value {
    let args = json!({"terminal_id": agent.terminal(), "generation": agent.generation(),
        "session_id": agent.launch.session, "event": "SessionStart", "source": "compact"});
    let args = serde_json::from_value(args).unwrap();
    let service = core.service();
    let answer = service.pty.compaction_context(&service, &args).unwrap();
    json!(answer)["status"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_is_told_to_record_enduring_decisions_after_compaction() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    fs::write(checkout(&core).join("CORRECTIONS.md"), "Say the time").unwrap();
    fs::write(checkout(&core).join("RESTART.md"), "Read the board").unwrap();
    let pm = team.starts(&core, "pm", "pm").await;
    let paths = json!({"role_id": pm.started["role"]["id"], "idle_compaction": true,
        "corrections_path": "CORRECTIONS.md", "restart_path": "RESTART.md"});
    ok(&team.owner.req("role.set_control", paths).await);
    let pm = pm.comes_back(&core, &mut team, "resume").await;

    let args = json!({"terminal_id": pm.terminal(), "generation": pm.generation(),
        "session_id": pm.launch.session, "event": "SessionStart", "source": "compact"});
    let service = core.service();
    let answer = service
        .pty
        .compaction_context(&service, &serde_json::from_value(args).unwrap())
        .unwrap();
    let answer = json!(answer);
    assert_eq!(answer["status"], "prepared");
    let text = answer["text"].as_str().unwrap();
    assert_eq!(text.matches("When the owner makes or confirms a decision that will still matter after this task (a rule, a choice, scope, money, a priority), record it in their own words with ade decision add before you reply. Do not record a plain go-ahead for the current step, and never a password or key. Say it is recorded only after the command succeeded.").count(), 1, "{text}");
    assert!(text.contains("Say the time"), "{text}");
    assert!(text.contains("Read the board"), "{text}");
}

fn half(core: &Core, agent: &Agent) -> Option<Half> {
    agent.adapter(core).compaction_half
}

async fn until_row(core: &Core, agent: &Agent) {
    until("the compaction to be read", || {
        matches!(half(core, agent), Some(Half::Row { .. }))
    })
    .await;
}

async fn until_paired(core: &Core, agent: &Agent) {
    until("the hook and the row to meet", || {
        half(core, agent).is_none()
    })
    .await;
}

/// Lets the wait for the hook be over. Returns when the core read the row.
fn wait_is_over(core: &Core, agent: &Agent) -> i64 {
    let shared = core.service().store_handle().unwrap();
    let mut store = shared.lock().unwrap();
    let adapter = store.claude_generation(agent.terminal(), agent.generation());
    let mut adapter = adapter.unwrap().unwrap();
    let Some(Half::Row { read_at }) = &mut adapter.compaction_half else {
        panic!("no compaction waits for its hook");
    };
    *read_at -= WAIT;
    let read_at = *read_at;
    store.save_claude(agent.terminal(), &adapter).unwrap();
    read_at
}

/// What every window reads about the role's last compaction.
async fn shown(team: &mut Team, agent: &Agent) -> Value {
    let project = json!({"project_id": team.project});
    let listed = team.owner.req("role.list", project).await;
    let roles = ok(&listed)["roles"].as_array().unwrap();
    let role = roles
        .iter()
        .find(|role| role["id"] == agent.started["role"]["id"]);
    role.unwrap()["control"]["compaction"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_whose_hook_did_not_come_is_told_until_the_files_come_back() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let lead = rereads(&core, &mut team).await;
    let mut window = core.owner().await;
    let topics = json!({"topics": ["roles"]});
    ok(&window.req("events.subscribe", topics).await);

    adds(&lead.transcript(), &[row()]);
    until_row(&core, &lead).await;
    assert_eq!(shown(&mut team, &lead).await, Value::Null, "it still waits");
    let at = wait_is_over(&core, &lead);
    let missed = json!({"reread": "missed", "observed_at": timestamp(at)});
    // An open window hears of it without asking.
    while window.read().await["data"]["role"]["control"]["compaction"] != missed {}
    assert_eq!(shown(&mut team, &lead).await, missed);

    // The next one brings the files, and nothing is left to tell.
    assert_eq!(hook(&core, &lead), "prepared");
    adds(&lead.transcript(), &[row()]);
    until_paired(&core, &lead).await;
    assert_eq!(shown(&mut team, &lead).await["reread"], "prepared");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_came_back_is_told_whichever_of_the_hook_and_the_row_was_first() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let lead = rereads(&core, &mut team).await;
    for (id, value) in [
        ("compaction_rule_paths", json!(["RULE.md"])),
        ("compaction_decisions_path", json!("DECISIONS.md")),
    ] {
        let setting = json!({"id": id, "project_id": team.project, "value": value});
        ok(&team.owner.req("settings.set", setting).await);
    }
    let long = "A line of the file\n".repeat(1_000);
    let long = Some(long.as_str());
    let every: &[_] = &WHOLE.map(|(file, _)| (file, None));
    let changes: [(Changed, &str); 7] = [
        (&[], "prepared"),
        (&[("CORRECTIONS.md", None)], "partial"),
        (every, "unavailable"),
        (&[("CORRECTIONS.md", long)], "partial"),
        (&[("RESTART.md", long)], "partial"),
        (&[("RULE.md", long)], "partial"),
        // The role gets only the latest decisions in any case.
        (&[("DECISIONS.md", long)], "prepared"),
    ];
    for (changed, reread) in changes {
        for (file, words) in WHOLE {
            fs::write(checkout(&core).join(file), words).unwrap();
        }
        for (file, words) in changed {
            let path = checkout(&core).join(file);
            match words {
                Some(words) => fs::write(path, words).unwrap(),
                None => fs::remove_file(path).unwrap(),
            }
        }
        for row_first in [false, true] {
            if row_first {
                adds(&lead.transcript(), &[row()]);
                until_row(&core, &lead).await;
            }
            assert_eq!(hook(&core, &lead), reread, "{changed:?}");
            if !row_first {
                adds(&lead.transcript(), &[row()]);
            }
            until_paired(&core, &lead).await;
            assert_eq!(shown(&mut team, &lead).await["reread"], reread);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_that_brings_no_files_by_right_waits_for_no_hook() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let lead = rereads(&core, &mut team).await;

    // A subagent compacts its own context.
    let session = lead.transcript().with_extension("");
    let subagent = session.join("subagents/agent-1.jsonl");
    adds(&subagent, &[row(), answer("subagent")]);
    until_answers(&core, 1).await;
    assert_eq!(half(&core, &lead), None);

    // The person turned the files off.
    let off = json!({"role_id": lead.started["role"]["id"], "idle_compaction": false});
    ok(&team.owner.req("role.set_control", off).await);
    adds(&lead.transcript(), &[row(), answer("own")]);
    until_answers(&core, 2).await;
    assert_eq!(half(&core, &lead), None);
    assert_eq!(shown(&mut team, &lead).await, Value::Null);
}

/// An account with room beside the team's own.
async fn second_account(core: &Core, team: &mut Team) -> Value {
    let home = core.root.path().join("second");
    fs::create_dir_all(&home).unwrap();
    let new = json!({"client": "claude_code", "kind": "subscription", "path": home,
        "label": "second", "overage": "none"});
    let added = team
        .owner
        .mutation("account.register", new, Uuid::now_v7())
        .await;
    let id = ok(&added)["account"]["id"].clone();
    let at = now();
    let window = json!({"name": "five_hour", "used_percent": 10, "window_minutes": 300,
        "resets_at": timestamp(at + 60 * MINUTE), "reached": false});
    let room = json!({"source": "claude_usage_control", "read_at": timestamp(at),
        "verdict": "room", "windows": [window]});
    core.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
            params![id.as_str(), room.to_string(), at],
        )
        .unwrap();
    id
}

/// The owner starts the agent again on another account, with the session it has.
async fn goes_to(core: &Core, agent: &Agent, account: &Value) -> Agent {
    let mut owner = core.owner().await;
    let args = json!({"role_id": agent.started["role"]["id"], "session": "resume",
        "expect_generation": agent.generation(), "grace_ms": 0, "account_id": account});
    // The answer comes once the agent has shown its session there.
    let moved =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let Ok(launch) = core.launches.recv_timeout(BOUND) else {
        panic!("nothing was started: {:?}", moved.await);
    };
    let terminal = json!({"id": agent.terminal(), "generation": agent.generation() + 1});
    let next = Agent {
        started: json!({"role": agent.started["role"], "terminal": terminal}),
        launch,
    };
    next.begins_session(core, "resume");
    ok(&moved.await.unwrap());
    next
}

/// The compactions that are in the file already tell nothing, and the next one counts.
async fn counts_from_here(core: &Core, team: &mut Team, agent: &Agent, before: i64) {
    let file = fs::read_to_string(agent.transcript()).unwrap();
    let rows = file.matches("compact_boundary").count();
    assert_eq!(i64::try_from(rows), Ok(before));
    adds(
        &agent.transcript(),
        &[answer(&format!("answer after {before}"))],
    );
    until_answers(core, before).await;
    assert_eq!(half(core, agent), None, "after {before}");
    assert_eq!(shown(team, agent).await, Value::Null, "after {before}");

    adds(&agent.transcript(), &[row()]);
    until_row(core, agent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_goes_on_with_its_session_hears_nothing_of_earlier_compactions() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let second = second_account(&core, &mut team).await;
    let lead = rereads(&core, &mut team).await;
    adds(&lead.transcript(), &[row()]);
    until_row(&core, &lead).await;

    let lead = lead.comes_back(&core, &mut team, "resume").await;
    counts_from_here(&core, &mut team, &lead, 1).await;

    core.restart();
    team.owner = core.owner().await;
    let lead = lead.comes_back(&core, &mut team, "resume").await;
    counts_from_here(&core, &mut team, &lead, 2).await;

    let first = lead.transcript();
    let lead = goes_to(&core, &lead, &second).await;
    assert_ne!(lead.transcript(), first, "the other account's folder");
    counts_from_here(&core, &mut team, &lead, 3).await;
}
