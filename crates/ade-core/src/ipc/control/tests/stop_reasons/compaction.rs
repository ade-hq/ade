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

async fn memory_owner(core: &Core) -> Client {
    let mut features = FEATURES.to_vec();
    features.push("project_memory_discovery");
    let (owner, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("project_memory_discovery"))
    );
    owner
}

fn write_memory(checkout: &Path, name: &str, value: impl AsRef<[u8]>) {
    let file = checkout.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, value).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_discovery_requires_confirmation_and_a_long_correction_reaches_the_hook() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut owner = memory_owner(&core).await;
    let root = checkout(&core);
    let changes = "team/development/CORRECTIONS.md";
    let restart = "team/development/SESSION-STATE.md";
    let tail = "Most recent correction: read the purple board.";
    let omitted = "Read the omitted section of the file above before resuming work.";
    write_memory(&root, "team/TEAM.md", "Weekly review on Tuesday");
    write_memory(&root, "team/pm/CORRECTIONS.md", "Only for the PM");
    write_memory(&root, "team/pm/SESSION-STATE.md", "Only for the PM");
    write_memory(
        &root,
        changes,
        format!(
            "Old instruction\n{}{tail}\n",
            "Earlier correction\n".repeat(6000)
        ),
    );
    write_memory(&root, restart, "Continue on the next page");

    let lead = team.starts(&core, "lead", "lead").await;
    let id = &lead.started["role"]["id"];
    let shared = json!({"project_id": team.project});
    let scope = json!({"project_id": team.project, "role_id": id});
    let (mut caller, _) = core.capability(&lead.launch).await;
    assert_eq!(
        caller.req("project.memory_preview", shared.clone()).await["ok"],
        false
    );

    let codex: crate::wire::agents::AdapterRole = {
        let service = core.service();
        let store = service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        let mut role = store.role(id.as_str().unwrap()).unwrap().unwrap();
        role.id = Uuid::now_v7().to_string();
        role.key = "review-desk".into();
        role.client = crate::wire::agents::AccountClient::Codex;
        store.apply(&[Change::PutRole(&role, now())]).unwrap();
        role
    };
    let unsupported = owner
        .req(
            "project.memory_preview",
            json!({
                "project_id": team.project, "role_id": codex.id
            }),
        )
        .await;
    assert_eq!(
        unsupported["error"]["details"]["reason"],
        "memory_role_unavailable"
    );
    let rules = json!({"project_id": team.project, "id": "compaction_rule_paths"});
    let listed = owner.req("project.memory_preview", shared.clone()).await;
    assert_eq!(
        ok(&listed)["files"],
        json!([
            {"kind":"rules", "path":"team/TEAM.md", "state":"suggested"}
        ])
    );
    assert_eq!(
        ok(&owner.req("settings.get", rules.clone()).await)["value"],
        json!([])
    );

    let listed = owner.req("project.memory_preview", scope.clone()).await;
    assert_eq!(
        ok(&listed)["files"],
        json!([
            {"kind":"corrections", "path":changes, "state":"suggested"},
            {"kind":"restart", "path":restart, "state":"suggested"}
        ])
    );
    write_memory(
        &root,
        ".local/agents/development/STATE.md",
        "An ambiguous role location",
    );
    let ambiguous = owner.req("project.memory_preview", scope.clone()).await;
    assert_eq!(ok(&ambiguous)["files"], json!([]));
    fs::remove_file(root.join(".local/agents/development/STATE.md")).unwrap();
    let roles = owner.req("role.list", shared.clone()).await;
    let lead_settings = ok(&roles)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["id"] == *id)
        .unwrap();
    assert!(
        !lead_settings["control"]["idle_compaction"]
            .as_bool()
            .unwrap_or(false)
    );
    assert!(lead_settings["control"]["restart_path"].is_null());

    let foreign = owner
        .req(
            "project.memory_confirm",
            json!({
                "scope": scope, "paths": ["team/pm/CORRECTIONS.md", restart]
            }),
        )
        .await;
    assert_eq!(
        foreign["error"]["details"]["reason"],
        "memory_selection_changed"
    );
    assert_eq!(
        ok(&owner.req("settings.get", rules.clone()).await)["value"],
        json!([])
    );

    let confirmed = owner
        .req(
            "project.memory_confirm",
            json!({
                "scope": shared, "paths": ["team/TEAM.md"]
            }),
        )
        .await;
    ok(&confirmed);
    assert_eq!(
        ok(&owner.req("settings.get", rules).await)["value"],
        json!(["team/TEAM.md"])
    );
    let confirmed = owner
        .req(
            "project.memory_confirm",
            json!({
                "scope": scope, "paths": [changes, restart]
            }),
        )
        .await;
    ok(&confirmed);

    let lead = lead.comes_back(&core, &mut team, "new").await;
    let service = core.service();
    let args = serde_json::from_value(json!({
        "terminal_id": lead.terminal(), "generation": lead.generation(),
        "session_id": lead.launch.session, "event": "SessionStart", "source": "compact"
    }))
    .unwrap();
    let answer = json!(service.pty.compaction_context(&service, &args).unwrap());
    assert_eq!(answer["status"], "partial");
    let context = answer["text"].as_str().unwrap();
    assert!(context.contains("Old instruction"));
    assert!(
        context.contains(tail),
        "the final correction must reach the hook"
    );
    let (corrections, _) = context.split_once("\n## Restart").unwrap();
    assert!(corrections.contains(&format!("## Corrections ({changes})")));
    assert!(corrections.contains(omitted));
    assert!(context.contains("Continue on the next page"));
    assert!(context.contains("Weekly review on Tuesday"));
    assert!(!context.contains("Only for the PM"));
    assert!(context.encode_utf16().count() <= 9_000);

    write_memory(&root, changes, "A short correction");
    let answer = json!(service.pty.compaction_context(&service, &args).unwrap());
    assert_eq!(answer["status"], "prepared");
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .contains("A short correction")
    );

    fs::remove_file(root.join(restart)).unwrap();
    let preview = owner.req("project.memory_preview", scope.clone()).await;
    assert_eq!(
        ok(&preview)["files"],
        json!([
            {"kind":"corrections", "path":changes, "state":"connected"},
            {"kind":"restart", "path":restart, "state":"unavailable"}
        ])
    );
    // A synthetic credential header after a chunk boundary must also be rechecked
    // on delivery, even though this path was already accepted from the preview.
    let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
    write_memory(&root, changes, format!("{}\n{marker}\n", "x".repeat(8_186)));
    let preview = owner.req("project.memory_preview", scope.clone()).await;
    assert_eq!(
        ok(&preview)["files"],
        json!([
            {"kind":"corrections", "path":changes, "state":"sensitive"},
            {"kind":"restart", "path":restart, "state":"unavailable"}
        ])
    );
    let answer = json!(service.pty.compaction_context(&service, &args).unwrap());
    assert_eq!(answer["status"], "partial");
    let context = answer["text"].as_str().unwrap();
    assert!(!context.contains(&marker));
    assert!(context.contains("Weekly review on Tuesday"));

    let manual = "notes/oversized.md";
    let manual_intro = "Manually approved rule";
    let oversized = format!("{manual_intro}\n{}", "x".repeat(1 << 20));
    write_memory(&root, manual, oversized);
    ok(&owner
        .req(
            "settings.set",
            json!({
                "project_id": team.project,
                "id": "compaction_rule_paths",
                "value": ["team/TEAM.md", manual]
            }),
        )
        .await);
    let answer = json!(service.pty.compaction_context(&service, &args).unwrap());
    assert_eq!(answer["status"], "partial");
    let context = answer["text"].as_str().unwrap();
    let heading = format!("## Supplemental rule ({manual})\n");
    let (_, manual_section) = context.split_once(heading.as_str()).unwrap();
    assert!(manual_section.starts_with(manual_intro));
    assert!(manual_section.contains(omitted));
    assert!(context.encode_utf16().count() <= 9_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_preview_filters_large_credential_and_redirected_candidates() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let team = Team::of(&core).await;
    let mut owner = memory_owner(&core).await;
    let root = checkout(&core);
    let [sensitive, oversized, _] =
        crate::claude::PROJECT_FOLDERS.map(|folder| format!("{folder}TEAM.md"));

    let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
    write_memory(
        &root,
        &sensitive,
        format!("{}\n{marker}\n", "X".repeat(44_100)),
    );
    write_memory(&root, &oversized, vec![b'x'; (1 << 20) + 1]);
    let project = json!({"project_id": team.project});
    write_memory(&root, "safe.md", "An unrelated safe document");
    let outside = core.root.path().join("outside.md");
    fs::write(&outside, "An unrelated file beside the checkout").unwrap();
    ade_platform::fake::fixture_file_symlink(&outside, &root.join("TEAM.md")).unwrap();
    let listed = owner.req("project.memory_preview", project.clone()).await;
    assert_eq!(
        ok(&listed)["files"],
        json!([
            {"kind":"rules", "path":sensitive, "state":"sensitive"},
            {"kind":"rules", "path":oversized, "state":"too_large"}
        ])
    );
    for path in [&sensitive, &oversized] {
        let blocked = owner
            .req(
                "project.memory_confirm",
                json!({
                    "scope": project, "paths": [path]
                }),
            )
            .await;
        assert_eq!(
            blocked["error"]["details"]["reason"], "memory_selection_changed",
            "{path}: {blocked}"
        );
        let rules = owner
            .req(
                "settings.get",
                json!({
                    "project_id": team.project, "id": "compaction_rule_paths"
                }),
            )
            .await;
        assert_eq!(ok(&rules)["value"], json!([]), "{path}");
    }
    let refused = owner
        .req(
            "project.memory_confirm",
            json!({
                "scope": project, "paths": ["safe.md"]
            }),
        )
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"],
        "memory_selection_changed"
    );

    ok(&owner
        .req(
            "settings.set",
            json!({
                "project_id":team.project, "id":"compaction_rule_paths", "value":["safe.md"],
            }),
        )
        .await);
    write_memory(&root, "safe.md", marker);
    let saved = owner.req("project.memory_preview", project).await;
    assert_eq!(
        ok(&saved)["files"][0],
        json!({
            "kind":"rules", "path":"safe.md", "state":"sensitive"
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_cannot_claim_another_roles_corrections_under_a_case_alias() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut owner = memory_owner(&core).await;
    let root = checkout(&core);
    let name = "team/development/CORRECTIONS.md";
    let alias = "team/development/corrections.md";
    let restart = "team/development/SESSION-STATE.md";
    write_memory(&root, name, "Only for the other role");
    write_memory(&root, restart, "Available to the lead");
    // On a case-sensitive checkout give the saved spelling the same target.
    if !root.join(alias).exists() {
        assert!(
            ade_platform::fake::fixture_file_symlink(&root.join(name), &root.join(alias)).unwrap()
        );
    }
    let lead = team.starts(&core, "lead", "lead").await;
    let id = &lead.started["role"]["id"];
    {
        let service = core.service();
        let paths = service.platform.paths.as_ref();
        assert_eq!(
            paths.file_id(&root.join(name)).unwrap(),
            paths.file_id(&root.join(alias)).unwrap()
        );
        let store = service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        let mut other = store.role(id.as_str().unwrap()).unwrap().unwrap();
        other.id = Uuid::now_v7().to_string();
        other.key = "review-desk".into();
        other.control.as_mut().unwrap().corrections_path = Some(alias.into());
        store.apply(&[Change::PutRole(&other, now())]).unwrap();
        store
            .set_role_control(
                &team.project,
                &other.id,
                other.control.as_ref().unwrap(),
                now(),
                &[],
            )
            .unwrap();
        let saved = store.role(&other.id).unwrap().unwrap();
        assert_eq!(
            saved.control.unwrap().corrections_path.as_deref(),
            Some(alias)
        );
    }
    let scope = json!({"project_id": team.project, "role_id": id});
    let preview = owner.req("project.memory_preview", scope.clone()).await;
    assert_eq!(
        ok(&preview)["files"],
        json!([
            {"kind":"restart", "path":restart, "state":"suggested"}
        ])
    );
    let blocked = owner
        .req(
            "project.memory_confirm",
            json!({
                "scope": scope, "paths": [name, restart]
            }),
        )
        .await;
    assert_eq!(
        blocked["error"]["details"]["reason"],
        "memory_selection_changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_memory_confirmation_survives_a_missing_saved_project_rule() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut owner = memory_owner(&core).await;
    let root = checkout(&core);
    let rule = "team/TEAM.md";
    let corrections = "team/lead/CORRECTIONS.md";
    let restart = "team/lead/SESSION-STATE.md";
    write_memory(&root, rule, "Team rules");
    write_memory(&root, corrections, "Recent corrections");
    write_memory(&root, restart, "Current work");
    let lead = team.starts(&core, "lead", "lead").await;
    let id = lead.started["role"]["id"].as_str().unwrap();
    let project = json!({"project_id": team.project});
    ok(&owner
        .req(
            "project.memory_confirm",
            json!({"scope": project, "paths": [rule]}),
        )
        .await);
    fs::remove_file(root.join(rule)).unwrap();
    let preview = owner.req("project.memory_preview", project.clone()).await;
    assert_eq!(
        ok(&preview)["files"],
        json!([{"kind": "rules", "path": rule, "state": "unavailable"}])
    );

    let scope = json!({"project_id": team.project, "role_id": id});
    let one_path = owner
        .req(
            "project.memory_confirm",
            json!({"scope": scope, "paths": [corrections]}),
        )
        .await;
    assert_eq!(
        one_path["error"]["details"]["reason"],
        "both_role_paths_required"
    );
    ok(&owner
        .req(
            "project.memory_confirm",
            json!({"scope": scope, "paths": [corrections, restart]}),
        )
        .await);
    let service = core.service();
    let store = service.store_handle().unwrap();
    {
        let store = store.lock().unwrap();
        let control = store.role(id).unwrap().unwrap().control.unwrap();
        assert!(control.idle_compaction);
        assert_eq!(control.corrections_path.as_deref(), Some(corrections));
        assert_eq!(control.restart_path.as_deref(), Some(restart));
        assert_eq!(store.memory_sources(&team.project, None).unwrap(), [rule]);
        assert_eq!(
            store.memory_sources(&team.project, Some(id)).unwrap(),
            [corrections, restart]
        );
    }

    let manual = "MANUAL-CORRECTIONS.md";
    let missing = owner
        .req(
            "role.set_control",
            json!({"role_id": id, "corrections_path": manual}),
        )
        .await;
    assert_eq!(missing["error"]["code"], "invalid_argument");
    assert_eq!(
        missing["error"]["details"]["reason"],
        "compaction_path_not_allowed"
    );
    assert_eq!(
        store
            .lock()
            .unwrap()
            .memory_sources(&team.project, Some(id))
            .unwrap(),
        [corrections, restart]
    );

    write_memory(&root, manual, "Owner's replacement");
    let saved = owner
        .req(
            "role.set_control",
            json!({"role_id": id, "corrections_path": manual}),
        )
        .await;
    assert_eq!(ok(&saved)["role"]["control"]["corrections_path"], manual);
    assert_eq!(
        store
            .lock()
            .unwrap()
            .memory_sources(&team.project, Some(id))
            .unwrap(),
        [restart]
    );
    let preview = owner.req("project.memory_preview", project).await;
    assert_eq!(
        ok(&preview)["files"],
        json!([{"kind": "rules", "path": rule, "state": "unavailable"}])
    );
    ok(&owner
        .req(
            "settings.set",
            json!({"project_id": team.project, "id": "compaction_rule_paths", "value": []}),
        )
        .await);
    assert!(
        store
            .lock()
            .unwrap()
            .memory_sources(&team.project, None)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_the_records_directory_cannot_cut_off_a_readable_saved_role_path() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let lead = team.starts(&core, "lead", "lead").await;
    let id = &lead.started["role"]["id"];
    let root = core.root.path().canonicalize().unwrap();
    let records = root.join("records");
    let other = root.join("other-records");
    fs::create_dir(&records).unwrap();
    fs::create_dir(&other).unwrap();
    let corrections = records.join("CORRECTIONS.md");
    fs::write(&corrections, "A correction outside the checkout").unwrap();
    write_memory(&checkout(&core), "RESTART.md", "Current work");
    let setting = json!({"project_id": team.project, "id": "compaction_records_directory"});
    let mut choose = setting.clone();
    choose["value"] = json!(records);
    let initial = team.owner.req("settings.set", choose.clone()).await;
    let previous = ok(&initial)["value"].clone();
    ok(&team
        .owner
        .req(
            "role.set_control",
            json!({"role_id": id, "idle_compaction": true,
                "corrections_path": corrections, "restart_path": "RESTART.md"}),
        )
        .await);

    choose["value"] = json!(other);
    let refused = team.owner.req("settings.set", choose.clone()).await;
    assert_eq!(refused["error"]["code"], "invalid_argument");
    assert_eq!(
        refused["error"]["details"]["reason"],
        "compaction_path_not_allowed"
    );
    let saved = team.owner.req("settings.get", setting).await;
    assert_eq!(ok(&saved)["value"], previous);
    assert!(corrections.is_file());

    fs::remove_file(&corrections).unwrap();
    let changed = team.owner.req("settings.set", choose).await;
    assert_ne!(ok(&changed)["value"], previous);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_with_rereading_off_allows_a_new_records_directory() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let lead = team.starts(&core, "lead", "lead").await;
    let id = lead.started["role"]["id"].as_str().unwrap();
    let root = core.root.path().canonicalize().unwrap();
    let records = root.join("records");
    let other = root.join("other-records");
    fs::create_dir(&records).unwrap();
    fs::create_dir(&other).unwrap();
    let corrections = records.join("CORRECTIONS.md");
    fs::write(&corrections, "A correction outside the checkout").unwrap();
    write_memory(&checkout(&core), "RESTART.md", "Current work");
    let mut choose = json!({
        "project_id": team.project, "id": "compaction_records_directory", "value": records
    });
    let previous = ok(&team.owner.req("settings.set", choose.clone()).await)["value"].clone();
    let paths = json!({
        "role_id": id, "idle_compaction": true,
        "corrections_path": corrections, "restart_path": "RESTART.md"
    });
    ok(&team.owner.req("role.set_control", paths).await);
    let off = json!({"role_id": id, "idle_compaction": false});
    ok(&team.owner.req("role.set_control", off).await);

    choose["value"] = json!(other);
    let changed = team.owner.req("settings.set", choose).await;
    assert_ne!(ok(&changed)["value"], previous);
    let store = core.service().store_handle().unwrap();
    let control = store
        .lock()
        .unwrap()
        .role(id)
        .unwrap()
        .unwrap()
        .control
        .unwrap();
    assert!(!control.idle_compaction);
    assert_eq!(control.corrections_path.as_deref(), corrections.to_str());
    assert!(corrections.is_file());
}
